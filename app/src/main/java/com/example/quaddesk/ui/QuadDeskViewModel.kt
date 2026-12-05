package com.example.quaddesk.ui

import android.app.Application
import android.view.Surface
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.example.quaddesk.data.QuadDeskPreferencesRepository
import com.example.quaddesk.data.QuadDeskUserPreferences
import com.example.quaddesk.media.DeviceCapabilitiesInspector
import com.example.quaddesk.media.DeviceHardwareProfile
import com.example.quaddesk.media.LowLatencyAudioEngine
import com.example.quaddesk.media.MultiMonitorDecoderPool
import com.example.quaddesk.network.ConnectionState
import com.example.quaddesk.network.HostDiscoveryClient
import com.example.quaddesk.network.LocalNetworkInfo
import com.example.quaddesk.network.QuadDeskSessionClient
import com.example.quaddesk.network.SessionTelemetry
import com.example.quaddesk.protocol.DiscoveredHost
import com.example.quaddesk.protocol.LayerProjectionMode
import com.example.quaddesk.protocol.MonitorDescriptor
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.SavedHostProfile
import com.example.quaddesk.protocol.SpatialMonitorPose
import com.example.quaddesk.protocol.VideoCodec
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class PointerOverlayState(
    val monitorId: Int = 0,
    val u: Float = 0.5f,
    val v: Float = 0.5f,
    val active: Boolean = false,
)

enum class DeskArcPreset(val label: String, val monitorCount: Int) {
    SINGLE("Single 16:9", 1),
    DUAL("Dual Arc", 2),
    TRIPLE("Triple Ergonomic", 3),
    QUAD("Quad Desk", 4),
}

class QuadDeskViewModel(application: Application) : AndroidViewModel(application) {

    private val prefsRepo = QuadDeskPreferencesRepository(application)
    val decoderPool = MultiMonitorDecoderPool()

    private val discoveryClient = HostDiscoveryClient(application, viewModelScope)

    private lateinit var audioEngine: LowLatencyAudioEngine
    private val sessionClient: QuadDeskSessionClient

    val preferences: StateFlow<QuadDeskUserPreferences> = prefsRepo.preferencesFlow.stateIn(
        scope = viewModelScope,
        started = SharingStarted.Eagerly,
        initialValue = QuadDeskUserPreferences(),
    )

    val discoveredHosts: StateFlow<List<DiscoveredHost>> = discoveryClient.discoveredHosts
    val isScanningLan: StateFlow<Boolean> = discoveryClient.isScanning
    val localNetwork: StateFlow<LocalNetworkInfo> = discoveryClient.localNetwork

    val hardwareProfile: DeviceHardwareProfile = DeviceCapabilitiesInspector.inspect(application)

    private val _selectedMonitorId = MutableStateFlow(0)
    val selectedMonitorId: StateFlow<Int> = _selectedMonitorId.asStateFlow()

    private val _activeArcPreset = MutableStateFlow(DeskArcPreset.TRIPLE)
    val activeArcPreset: StateFlow<DeskArcPreset> = _activeArcPreset.asStateFlow()

    private val _monitorPoses = MutableStateFlow(buildDefaultPoses(3))
    val monitorPoses: StateFlow<Map<Int, SpatialMonitorPose>> = _monitorPoses.asStateFlow()

    private val _pointerOverlay = MutableStateFlow(PointerOverlayState())
    val pointerOverlay: StateFlow<PointerOverlayState> = _pointerOverlay.asStateFlow()

    private val _audioMuted = MutableStateFlow(false)
    val audioMuted: StateFlow<Boolean> = _audioMuted.asStateFlow()

    private val _statusBanner = MutableStateFlow<String?>(null)
    val statusBanner: StateFlow<String?> = _statusBanner.asStateFlow()

    val connectionState: StateFlow<ConnectionState>
    val telemetry: StateFlow<SessionTelemetry>

    init {
        sessionClient = QuadDeskSessionClient(
            scope = viewModelScope,
            onVideoFrame = { frame -> decoderPool.submitFrame(frame) },
            onAudioPacket = { tsUs, opusBytes ->
                if (::audioEngine.isInitialized) {
                    audioEngine.enqueueOpusPacket(tsUs, opusBytes)
                }
            },
        )
        audioEngine = LowLatencyAudioEngine(
            scope = viewModelScope,
            latestVideoQpcProvider = { decoderPool.latestVideoQpcUs() },
            onDriftMeasuredMs = { driftMs -> sessionClient.updateAudioDriftMs(driftMs) },
        )

        connectionState = sessionClient.connectionState
        telemetry = sessionClient.telemetry

        discoveryClient.startScanning()

        viewModelScope.launch {
            connectionState.collect { state ->
                when (state) {
                    is ConnectionState.Connected -> {
                        val sizeMap = state.monitors.associate { it.monitorId to (it.width to it.height) }
                        decoderPool.configureMonitors(state.negotiatedCodec, sizeMap)
                        syncPosesForMonitors(state.monitors)
                        audioEngine.start(sampleRateHz = 48_000, channelCount = 2)
                        _statusBanner.value = "Connected to ${state.hostIp} (${state.negotiatedCodec.displayName})"
                    }

                    is ConnectionState.Disconnected -> {
                        audioEngine.stop()
                    }

                    is ConnectionState.Error -> {
                        audioEngine.stop()
                        _statusBanner.value = state.message
                    }

                    is ConnectionState.Connecting -> {
                        _statusBanner.value = "Opening TCP :${state.controlPort} to ${state.hostIp}…"
                    }
                }
            }
        }
    }

    fun toggleLanScanning() {
        if (isScanningLan.value) {
            discoveryClient.stopScanning()
        } else {
            discoveryClient.startScanning()
        }
    }

    fun refreshLanProbe() {
        if (!isScanningLan.value) {
            discoveryClient.startScanning()
        } else {
            discoveryClient.triggerProbe()
        }
        _statusBanner.value = "Broadcasted QUAD_DESK_PROBE on UDP :${ProtocolConstants.DISCOVERY_UDP_PORT}"
    }

    fun connectToHost(
        hostIp: String,
        controlPort: Int = ProtocolConstants.CONTROL_TCP_PORT,
        mediaPort: Int = ProtocolConstants.MEDIA_UDP_PORT,
        codec: VideoCodec = preferences.value.preferredCodec,
    ) {
        viewModelScope.launch {
            prefsRepo.saveLastConnection(hostIp.trim(), controlPort, mediaPort, codec)
        }
        sessionClient.connect(
            hostIp = hostIp.trim(),
            controlPort = controlPort,
            mediaPort = mediaPort,
            preferredCodec = codec,
        )
    }

    fun disconnect() {
        sessionClient.disconnect()
        _statusBanner.value = "Session disconnected"
    }

    fun saveHostProfile(
        name: String,
        ipAddress: String,
        controlPort: Int,
        mediaPort: Int,
        codec: VideoCodec,
    ) {
        val cleanIp = ipAddress.trim()
        if (cleanIp.isEmpty()) return
        viewModelScope.launch {
            prefsRepo.saveHostProfile(
                SavedHostProfile(
                    name = name.ifBlank { cleanIp },
                    ipAddress = cleanIp,
                    controlPort = controlPort,
                    mediaPort = mediaPort,
                    preferredCodec = codec,
                ),
            )
            _statusBanner.value = "Saved host profile $cleanIp"
        }
    }

    fun deleteHostProfile(ipAddress: String) {
        viewModelScope.launch {
            prefsRepo.removeHostProfile(ipAddress)
        }
    }

    fun selectMonitor(monitorId: Int) {
        _selectedMonitorId.value = monitorId
    }

    fun applyArcPreset(preset: DeskArcPreset) {
        _activeArcPreset.value = preset
        val currentMode = preferences.value.globalProjectionMode
        val currentDist = preferences.value.globalDistanceMeters
        val currentWidth = preferences.value.globalScaleMeters
        _monitorPoses.value = buildDefaultPoses(
            count = preset.monitorCount,
            distanceMeters = currentDist,
            widthMeters = currentWidth,
            mode = currentMode,
        )
        _selectedMonitorId.value = 0
    }

    fun updateMonitorPose(monitorId: Int, transform: (SpatialMonitorPose) -> SpatialMonitorPose) {
        _monitorPoses.update { map ->
            val existing = map[monitorId] ?: SpatialMonitorPose(monitorId)
            val updated = transform(existing)
            sessionClient.sendLayoutUpdate(updated)
            viewModelScope.launch { prefsRepo.saveSpatialDefaults(updated) }
            map + (monitorId to updated)
        }
    }

    fun toggleMonitorProjectionMode(monitorId: Int) {
        updateMonitorPose(monitorId) { pose ->
            val next = if (pose.projectionMode == LayerProjectionMode.FLAT_QUAD) {
                LayerProjectionMode.CURVED_CYLINDER
            } else {
                LayerProjectionMode.FLAT_QUAD
            }
            pose.copy(projectionMode = next)
        }
    }

    fun onMonitorSurfaceAvailable(monitorId: Int, surface: Surface, width: Int, height: Int) {
        val activeState = connectionState.value as? ConnectionState.Connected
        val codec = activeState?.negotiatedCodec ?: preferences.value.preferredCodec
        val desc = activeState?.monitors?.firstOrNull { it.monitorId == monitorId }
        decoderPool.attachSurface(
            monitorId = monitorId,
            surface = surface,
            codec = codec,
            width = desc?.width ?: width.coerceAtLeast(1280),
            height = desc?.height ?: height.coerceAtLeast(720),
        )
    }

    fun onMonitorSurfaceDestroyed(monitorId: Int) {
        decoderPool.detachSurface(monitorId)
    }

    fun onMonitorPointer(
        monitorId: Int,
        u: Float,
        v: Float,
        buttonsMask: Int,
        scrollDeltaY: Float = 0f,
        active: Boolean = true,
    ) {
        _selectedMonitorId.value = monitorId
        _pointerOverlay.value = PointerOverlayState(
            monitorId = monitorId,
            u = u.coerceIn(0f, 1f),
            v = v.coerceIn(0f, 1f),
            active = active,
        )
        sessionClient.sendPointerEvent(monitorId, u, v, buttonsMask, scrollDeltaY)
    }

    fun sendTextKeystrokes(text: String) {
        text.forEach { ch ->
            val code = ch.code
            sessionClient.sendKeyEvent(code, isDown = true)
            sessionClient.sendKeyEvent(code, isDown = false)
        }
        _statusBanner.value = "Sent ${text.length} key event(s) over TCP :${ProtocolConstants.CONTROL_TCP_PORT}"
    }

    fun sendSpecialKey(virtualKeyCode: Int, label: String) {
        sessionClient.sendKeyEvent(virtualKeyCode, isDown = true)
        sessionClient.sendKeyEvent(virtualKeyCode, isDown = false)
        _statusBanner.value = "Injected $label (VK 0x${virtualKeyCode.toString(16).uppercase()})"
    }

    fun requestKeyframe(monitorId: Int) {
        sessionClient.requestKeyframe(monitorId)
        _statusBanner.value = "Requested IDR keyframe for Display ${monitorId + 1}"
    }

    fun toggleAudioMute() {
        val next = !_audioMuted.value
        _audioMuted.value = next
        audioEngine.setMuted(next)
    }

    fun togglePassthroughGrid() {
        viewModelScope.launch {
            prefsRepo.setPassthroughGrid(!preferences.value.passthroughGridEnabled)
        }
    }

    fun toggleTelemetryHud() {
        viewModelScope.launch {
            prefsRepo.setTelemetryHud(!preferences.value.telemetryHudVisible)
        }
    }

    fun toggleDarkTheme() {
        viewModelScope.launch {
            prefsRepo.setDarkTheme(!preferences.value.darkThemeEnabled)
        }
    }

    fun showMessage(message: String) {
        _statusBanner.value = message
    }

    fun clearBanner() {
        _statusBanner.value = null
    }

    private fun syncPosesForMonitors(monitors: List<MonitorDescriptor>) {
        val existing = _monitorPoses.value
        val defaults = buildDefaultPoses(monitors.size.coerceIn(1, 4))
        _monitorPoses.value = monitors.associate { m ->
            m.monitorId to (existing[m.monitorId] ?: defaults[m.monitorId] ?: SpatialMonitorPose(m.monitorId))
        }
    }

    private fun buildDefaultPoses(
        count: Int,
        distanceMeters: Float = 1.30f,
        widthMeters: Float = 1.20f,
        mode: LayerProjectionMode = LayerProjectionMode.FLAT_QUAD,
    ): Map<Int, SpatialMonitorPose> {
        val yaws = when (count) {
            1 -> listOf(0f)
            2 -> listOf(-22f, 22f)
            3 -> listOf(-34f, 0f, 34f)
            else -> listOf(-46f, -15f, 15f, 46f)
        }
        val heightMeters = widthMeters * (9f / 16f)
        return yaws.mapIndexed { idx, yaw ->
            idx to SpatialMonitorPose(
                monitorId = idx,
                distanceMeters = distanceMeters,
                yawDegrees = yaw,
                widthMeters = widthMeters,
                heightMeters = heightMeters,
                projectionMode = mode,
                enabled = true,
            )
        }.toMap()
    }

    override fun onCleared() {
        super.onCleared()
        discoveryClient.stopScanning()
        sessionClient.disconnect()
        audioEngine.stop()
        decoderPool.releaseAll()
    }
}
