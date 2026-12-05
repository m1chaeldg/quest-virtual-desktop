package com.example.quaddesk.ui

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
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
import com.example.BuildConfig
import com.example.quaddesk.protocol.VideoCodec
import com.example.quaddesk.update.GitHubReleaseUpdater
import com.example.quaddesk.update.UpdateChannel
import com.example.quaddesk.update.UpdateCheckState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class PointerOverlayState(
    val monitorId: Int = 0,
    val u: Float = 0.5f,
    val v: Float = 0.5f,
    val active: Boolean = false,
)

data class ClipboardSyncState(
    val lastSyncedText: String = "",
    val directionLabel: String = "",
    val updatedAtMs: Long = 0L,
)

enum class DeskArcPreset(val label: String, val monitorCount: Int) {
    SINGLE("Single 16:9", 1),
    DUAL("Dual Arc", 2),
    TRIPLE("Triple Ergonomic", 3),
    QUAD("Quad Desk", 4),
}

class QuadDeskViewModel(application: Application) : AndroidViewModel(application) {

    private val appContext: Context = application.applicationContext
    private val prefsRepo = QuadDeskPreferencesRepository(application)
    private val releaseUpdater = GitHubReleaseUpdater()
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

    private val _clipboardSync = MutableStateFlow(ClipboardSyncState())
    val clipboardSync: StateFlow<ClipboardSyncState> = _clipboardSync.asStateFlow()

    private val _audioMuted = MutableStateFlow(false)
    val audioMuted: StateFlow<Boolean> = _audioMuted.asStateFlow()

    private val _statusBanner = MutableStateFlow<String?>(null)
    val statusBanner: StateFlow<String?> = _statusBanner.asStateFlow()

    private val _updateCheckState = MutableStateFlow<UpdateCheckState>(UpdateCheckState.Idle)
    val updateCheckState: StateFlow<UpdateCheckState> = _updateCheckState.asStateFlow()

    private var activeConnectMeta: Triple<Int, Int, VideoCodec> = Triple(
        ProtocolConstants.CONTROL_TCP_PORT,
        ProtocolConstants.MEDIA_UDP_PORT,
        VideoCodec.HEVC,
    )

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
            onClipboardReceived = { remoteText ->
                viewModelScope.launch(Dispatchers.Main) {
                    applyRemoteClipboard(remoteText)
                }
            },
            onPairingTokenIssued = { hostIp, hostId, tokenHex ->
                val (ctrlPort, mediaPort, codec) = activeConnectMeta
                viewModelScope.launch {
                    prefsRepo.savePairingToken(
                        hostIp = hostIp,
                        hostName = hostId,
                        controlPort = ctrlPort,
                        mediaPort = mediaPort,
                        codec = codec,
                        tokenHex = tokenHex,
                    )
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
                        restoreOrSyncPosesForHost(state.hostIp, state.monitors)
                        audioEngine.start(sampleRateHz = 48_000, channelCount = 2)
                        val transportLabel = if (state.isUsbTunnel) "USB-C" else "LAN"
                        val trustLabel = if (state.isAuthenticated) "Paired" else "Open"
                        _statusBanner.value =
                            "Connected to ${state.hostId} ($transportLabel • $trustLabel • ${state.negotiatedCodec.displayName})"
                    }

                    is ConnectionState.AwaitingPin -> {
                        _statusBanner.value = state.errorMessage
                            ?: "Enter the 6-digit Pairing PIN shown on ${state.hostId}"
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

        // Background startup update check when enabled and repository is configured
        viewModelScope.launch {
            val initialPrefs = prefsRepo.preferencesFlow.first()
            if (initialPrefs.autoCheckUpdates && initialPrefs.updateRepoSlug.isNotBlank()) {
                runUpdateCheck(
                    repoSlug = initialPrefs.updateRepoSlug,
                    channel = initialPrefs.updateChannel,
                    token = initialPrefs.githubAuthToken,
                    notifyOnAvailable = true,
                )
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
        forcePinPrompt: Boolean = false,
    ) {
        val cleanIp = hostIp.trim()
        activeConnectMeta = Triple(controlPort, mediaPort, codec)
        viewModelScope.launch {
            prefsRepo.saveLastConnection(cleanIp, controlPort, mediaPort, codec)
            val clientId = prefsRepo.getOrCreateClientDeviceId()
            val savedToken = if (forcePinPrompt) {
                null
            } else {
                preferences.value.savedHosts
                    .firstOrNull { it.ipAddress == cleanIp }
                    ?.pairingTokenHex
                    ?.takeIf { it.length == 64 }
            }
            sessionClient.connect(
                hostIp = cleanIp,
                controlPort = controlPort,
                mediaPort = mediaPort,
                preferredCodec = codec,
                clientId = clientId,
                savedPairingTokenHex = savedToken,
            )
        }
    }

    fun connectViaUsbC() {
        connectToHost(
            hostIp = ProtocolConstants.USB_LOOPBACK_IP,
            controlPort = ProtocolConstants.CONTROL_TCP_PORT,
            mediaPort = ProtocolConstants.MEDIA_UDP_PORT,
            codec = preferences.value.preferredCodec,
        )
    }

    fun submitPairingPin(pin: String) {
        val digits = pin.filter { it.isDigit() }
        if (digits.length != 6) {
            _statusBanner.value = "Enter all 6 digits displayed on the Windows 11 host."
            return
        }
        sessionClient.submitPairingPin(digits)
    }

    fun forgetPairingForHost(ipAddress: String) {
        viewModelScope.launch {
            prefsRepo.clearPairingToken(ipAddress)
            _statusBanner.value = "Cleared saved pairing token for $ipAddress"
        }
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

    fun recenterArc() {
        val activeIds = _monitorPoses.value.keys.sorted().ifEmpty { listOf(0) }
        val defaults = buildDefaultPoses(
            count = activeIds.size.coerceIn(1, 4),
            distanceMeters = 1.30f,
            widthMeters = 1.20f,
            mode = preferences.value.globalProjectionMode,
        )
        val recentered = activeIds.mapIndexed { idx, monId ->
            val template = defaults[idx] ?: SpatialMonitorPose(monId)
            val updated = template.copy(monitorId = monId)
            sessionClient.sendLayoutUpdate(updated)
            monId to updated
        }.toMap()
        _monitorPoses.value = recentered
        _statusBanner.value = "Recentered ${recentered.size}-monitor arc"
    }

    fun saveCurrentHostLayout() {
        val hostKey = (connectionState.value as? ConnectionState.Connected)?.hostIp
            ?: preferences.value.lastHostIp.ifBlank { "default-desk" }
        val poses = _monitorPoses.value.values.sortedBy { it.monitorId }
        viewModelScope.launch {
            prefsRepo.saveHostLayout(hostKey, poses)
            _statusBanner.value = "Saved ${poses.size}-monitor layout for $hostKey"
        }
    }

    fun resetCurrentHostLayout() {
        val hostKey = (connectionState.value as? ConnectionState.Connected)?.hostIp
            ?: preferences.value.lastHostIp.ifBlank { "default-desk" }
        viewModelScope.launch {
            prefsRepo.clearHostLayout(hostKey)
        }
        recenterArc()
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

    fun pushClipboardToHost() {
        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        val text = cm?.primaryClip?.getItemAt(0)?.coerceToText(appContext)?.toString().orEmpty()
        if (text.isBlank()) {
            _statusBanner.value = "Android clipboard is empty."
            return
        }
        if (connectionState.value !is ConnectionState.Connected) {
            _statusBanner.value = "Connect to a Windows 11 host before syncing clipboard."
            return
        }
        sessionClient.sendClipboardUpdate(text)
        _clipboardSync.value = ClipboardSyncState(
            lastSyncedText = text,
            directionLabel = "Sent to PC",
            updatedAtMs = System.currentTimeMillis(),
        )
        _statusBanner.value = "Pushed ${text.length} chars to Windows 11 clipboard"
    }

    fun copyCommandToClipboard(label: String, command: String) {
        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        cm?.setPrimaryClip(ClipData.newPlainText(label, command))
        _statusBanner.value = "Copied $label to clipboard"
    }

    private fun applyRemoteClipboard(text: String) {
        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        cm?.setPrimaryClip(ClipData.newPlainText("QuadDesk Host Clipboard", text))
        _clipboardSync.value = ClipboardSyncState(
            lastSyncedText = text,
            directionLabel = "From Windows 11",
            updatedAtMs = System.currentTimeMillis(),
        )
        _statusBanner.value = "Synced ${text.length} chars from Windows 11 clipboard"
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

    fun selectUpdateChannel(channel: UpdateChannel) {
        viewModelScope.launch {
            prefsRepo.setUpdateChannel(channel)
            val currentPrefs = preferences.value
            if (currentPrefs.updateRepoSlug.isNotBlank()) {
                runUpdateCheck(
                    repoSlug = currentPrefs.updateRepoSlug,
                    channel = channel,
                    token = currentPrefs.githubAuthToken,
                    notifyOnAvailable = false,
                )
            } else {
                _updateCheckState.value = UpdateCheckState.NeedsRepository(channel)
            }
        }
    }

    fun toggleAutoCheckUpdates(enabled: Boolean) {
        viewModelScope.launch {
            prefsRepo.setAutoCheckUpdates(enabled)
        }
    }

    fun saveUpdateConfigAndCheck(repoSlug: String, token: String) {
        viewModelScope.launch {
            prefsRepo.saveUpdateConfig(repoSlug, token)
            runUpdateCheck(
                repoSlug = repoSlug,
                channel = preferences.value.updateChannel,
                token = token,
                notifyOnAvailable = true,
            )
        }
    }

    fun checkForUpdatesNow() {
        viewModelScope.launch {
            val currentPrefs = preferences.value
            runUpdateCheck(
                repoSlug = currentPrefs.updateRepoSlug,
                channel = currentPrefs.updateChannel,
                token = currentPrefs.githubAuthToken,
                notifyOnAvailable = true,
            )
        }
    }

    private suspend fun runUpdateCheck(
        repoSlug: String,
        channel: UpdateChannel,
        token: String,
        notifyOnAvailable: Boolean,
    ) {
        _updateCheckState.value = UpdateCheckState.Checking
        val result = releaseUpdater.checkForUpdates(
            repoSlug = repoSlug,
            channel = channel,
            currentVersion = BuildConfig.VERSION_NAME,
            authToken = token,
        )
        _updateCheckState.value = result
        if (notifyOnAvailable && result is UpdateCheckState.UpdateAvailable) {
            _statusBanner.value =
                "Update available (${result.latestRelease.channelBadge}): ${result.latestRelease.tagName}"
        }
    }

    fun showMessage(message: String) {
        _statusBanner.value = message
    }

    fun clearBanner() {
        _statusBanner.value = null
    }

    private fun restoreOrSyncPosesForHost(hostIp: String, monitors: List<MonitorDescriptor>) {
        val savedList = preferences.value.savedHostLayouts[hostIp].orEmpty()
        val savedById = savedList.associateBy { it.monitorId }
        val existing = _monitorPoses.value
        val defaults = buildDefaultPoses(monitors.size.coerceIn(1, 4))
        val merged = monitors.associate { m ->
            val pose = savedById[m.monitorId]
                ?: existing[m.monitorId]
                ?: defaults[m.monitorId]
                ?: SpatialMonitorPose(m.monitorId)
            m.monitorId to pose
        }
        _monitorPoses.value = merged
        merged.values.forEach { sessionClient.sendLayoutUpdate(it) }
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
