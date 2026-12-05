package com.example.quaddesk.data

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.floatPreferencesKey
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import com.example.quaddesk.protocol.LayerProjectionMode
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.SavedHostProfile
import com.example.quaddesk.protocol.SpatialMonitorPose
import com.example.quaddesk.protocol.VideoCodec
import com.example.quaddesk.update.UpdateChannel
import java.util.UUID
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map

private val Context.quadDeskDataStore: DataStore<Preferences> by preferencesDataStore(name = "quaddesk_prefs")

data class QuadDeskUserPreferences(
    val clientDeviceId: String = "",
    val lastHostIp: String = "",
    val controlPort: Int = ProtocolConstants.CONTROL_TCP_PORT,
    val mediaPort: Int = ProtocolConstants.MEDIA_UDP_PORT,
    val preferredCodec: VideoCodec = VideoCodec.HEVC,
    val passthroughGridEnabled: Boolean = true,
    val telemetryHudVisible: Boolean = true,
    val darkThemeEnabled: Boolean = true,
    val globalDistanceMeters: Float = 1.30f,
    val globalScaleMeters: Float = 1.20f,
    val globalProjectionMode: LayerProjectionMode = LayerProjectionMode.FLAT_QUAD,
    val savedHosts: List<SavedHostProfile> = emptyList(),
    val savedHostLayouts: Map<String, List<SpatialMonitorPose>> = emptyMap(),
    val updateChannel: UpdateChannel = UpdateChannel.STABLE,
    val autoCheckUpdates: Boolean = true,
    val updateRepoSlug: String = "",
    val githubAuthToken: String = "",
)

class QuadDeskPreferencesRepository(private val context: Context) {

    private object Keys {
        val CLIENT_DEVICE_ID = stringPreferencesKey("client_device_id")
        val LAST_HOST_IP = stringPreferencesKey("last_host_ip")
        val CONTROL_PORT = intPreferencesKey("control_port")
        val MEDIA_PORT = intPreferencesKey("media_port")
        val PREFERRED_CODEC = stringPreferencesKey("preferred_codec")
        val PASSTHROUGH_GRID = booleanPreferencesKey("passthrough_grid")
        val TELEMETRY_HUD = booleanPreferencesKey("telemetry_hud")
        val DARK_THEME = booleanPreferencesKey("dark_theme")
        val GLOBAL_DISTANCE = floatPreferencesKey("global_distance_m")
        val GLOBAL_SCALE = floatPreferencesKey("global_scale_m")
        val GLOBAL_CURVED = booleanPreferencesKey("global_curved")
        val SAVED_HOSTS = stringPreferencesKey("saved_hosts_serialized")
        val SAVED_HOST_LAYOUTS = stringPreferencesKey("saved_host_layouts_v1")
        val UPDATE_CHANNEL = stringPreferencesKey("update_channel")
        val AUTO_CHECK_UPDATES = booleanPreferencesKey("auto_check_updates")
        val UPDATE_REPO_SLUG = stringPreferencesKey("update_repo_slug")
        val GITHUB_AUTH_TOKEN = stringPreferencesKey("github_auth_token")
    }

    val preferencesFlow: Flow<QuadDeskUserPreferences> = context.quadDeskDataStore.data.map { prefs ->
        val codec = runCatching {
            VideoCodec.valueOf(prefs[Keys.PREFERRED_CODEC] ?: VideoCodec.HEVC.name)
        }.getOrDefault(VideoCodec.HEVC)

        val projectionMode = if (prefs[Keys.GLOBAL_CURVED] == true) {
            LayerProjectionMode.CURVED_CYLINDER
        } else {
            LayerProjectionMode.FLAT_QUAD
        }

        val updateChannel = runCatching {
            UpdateChannel.valueOf(prefs[Keys.UPDATE_CHANNEL] ?: UpdateChannel.STABLE.name)
        }.getOrDefault(UpdateChannel.STABLE)

        QuadDeskUserPreferences(
            clientDeviceId = prefs[Keys.CLIENT_DEVICE_ID].orEmpty(),
            lastHostIp = prefs[Keys.LAST_HOST_IP].orEmpty(),
            controlPort = prefs[Keys.CONTROL_PORT] ?: ProtocolConstants.CONTROL_TCP_PORT,
            mediaPort = prefs[Keys.MEDIA_PORT] ?: ProtocolConstants.MEDIA_UDP_PORT,
            preferredCodec = codec,
            passthroughGridEnabled = prefs[Keys.PASSTHROUGH_GRID] ?: true,
            telemetryHudVisible = prefs[Keys.TELEMETRY_HUD] ?: true,
            darkThemeEnabled = prefs[Keys.DARK_THEME] ?: true,
            globalDistanceMeters = prefs[Keys.GLOBAL_DISTANCE] ?: 1.30f,
            globalScaleMeters = prefs[Keys.GLOBAL_SCALE] ?: 1.20f,
            globalProjectionMode = projectionMode,
            savedHosts = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty()),
            savedHostLayouts = deserializeHostLayouts(prefs[Keys.SAVED_HOST_LAYOUTS].orEmpty()),
            updateChannel = updateChannel,
            autoCheckUpdates = prefs[Keys.AUTO_CHECK_UPDATES] ?: true,
            updateRepoSlug = prefs[Keys.UPDATE_REPO_SLUG].orEmpty(),
            githubAuthToken = SecureTokenCipher.decrypt(prefs[Keys.GITHUB_AUTH_TOKEN].orEmpty()),
        )
    }

    suspend fun getOrCreateClientDeviceId(): String {
        val current = context.quadDeskDataStore.data.first()[Keys.CLIENT_DEVICE_ID].orEmpty()
        if (current.isNotBlank()) return current
        val created = "android-" + UUID.randomUUID().toString().replace("-", "").take(12)
        context.quadDeskDataStore.edit { it[Keys.CLIENT_DEVICE_ID] = created }
        return created
    }

    suspend fun saveLastConnection(
        hostIp: String,
        controlPort: Int,
        mediaPort: Int,
        codec: VideoCodec,
    ) {
        context.quadDeskDataStore.edit { prefs ->
            prefs[Keys.LAST_HOST_IP] = hostIp
            prefs[Keys.CONTROL_PORT] = controlPort
            prefs[Keys.MEDIA_PORT] = mediaPort
            prefs[Keys.PREFERRED_CODEC] = codec.name
        }
    }

    suspend fun saveHostProfile(profile: SavedHostProfile) {
        context.quadDeskDataStore.edit { prefs ->
            val list = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty()).toMutableList()
            val existing = list.firstOrNull { it.ipAddress == profile.ipAddress }
            list.removeAll { it.ipAddress == profile.ipAddress }
            val merged = if (profile.pairingTokenHex.isEmpty() && existing != null) {
                profile.copy(
                    pairingTokenHex = existing.pairingTokenHex,
                    lastPairedEpochMs = existing.lastPairedEpochMs,
                )
            } else {
                profile
            }
            list.add(0, merged)
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list.take(10))
        }
    }

    suspend fun savePairingToken(
        hostIp: String,
        hostName: String,
        controlPort: Int,
        mediaPort: Int,
        codec: VideoCodec,
        tokenHex: String,
    ) {
        context.quadDeskDataStore.edit { prefs ->
            val list = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty()).toMutableList()
            val existing = list.firstOrNull { it.ipAddress == hostIp }
            list.removeAll { it.ipAddress == hostIp }
            val updated = SavedHostProfile(
                name = existing?.name?.ifBlank { hostName } ?: hostName.ifBlank { hostIp },
                ipAddress = hostIp,
                controlPort = controlPort,
                mediaPort = mediaPort,
                preferredCodec = codec,
                pairingTokenHex = tokenHex,
                lastPairedEpochMs = System.currentTimeMillis(),
            )
            list.add(0, updated)
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list.take(10))
        }
    }

    suspend fun clearPairingToken(ipAddress: String) {
        context.quadDeskDataStore.edit { prefs ->
            val list = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty()).map { h ->
                if (h.ipAddress == ipAddress) {
                    h.copy(pairingTokenHex = "", lastPairedEpochMs = 0L)
                } else {
                    h
                }
            }
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list)
        }
    }

    suspend fun removeHostProfile(ipAddress: String) {
        context.quadDeskDataStore.edit { prefs ->
            val list = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty())
                .filterNot { it.ipAddress == ipAddress }
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list)

            val layouts = deserializeHostLayouts(prefs[Keys.SAVED_HOST_LAYOUTS].orEmpty()) - ipAddress
            prefs[Keys.SAVED_HOST_LAYOUTS] = serializeHostLayouts(layouts)
        }
    }

    suspend fun saveHostLayout(hostIp: String, poses: List<SpatialMonitorPose>) {
        if (hostIp.isBlank() || poses.isEmpty()) return
        context.quadDeskDataStore.edit { prefs ->
            val map = deserializeHostLayouts(prefs[Keys.SAVED_HOST_LAYOUTS].orEmpty()).toMutableMap()
            map[hostIp] = poses
            prefs[Keys.SAVED_HOST_LAYOUTS] = serializeHostLayouts(map)
        }
    }

    suspend fun clearHostLayout(hostIp: String) {
        if (hostIp.isBlank()) return
        context.quadDeskDataStore.edit { prefs ->
            val map = deserializeHostLayouts(prefs[Keys.SAVED_HOST_LAYOUTS].orEmpty()) - hostIp
            prefs[Keys.SAVED_HOST_LAYOUTS] = serializeHostLayouts(map)
        }
    }

    suspend fun setPassthroughGrid(enabled: Boolean) {
        context.quadDeskDataStore.edit { it[Keys.PASSTHROUGH_GRID] = enabled }
    }

    suspend fun setTelemetryHud(visible: Boolean) {
        context.quadDeskDataStore.edit { it[Keys.TELEMETRY_HUD] = visible }
    }

    suspend fun setDarkTheme(enabled: Boolean) {
        context.quadDeskDataStore.edit { it[Keys.DARK_THEME] = enabled }
    }

    suspend fun saveSpatialDefaults(pose: SpatialMonitorPose) {
        context.quadDeskDataStore.edit { prefs ->
            prefs[Keys.GLOBAL_DISTANCE] = pose.distanceMeters
            prefs[Keys.GLOBAL_SCALE] = pose.widthMeters
            prefs[Keys.GLOBAL_CURVED] = pose.projectionMode == LayerProjectionMode.CURVED_CYLINDER
        }
    }

    suspend fun setUpdateChannel(channel: UpdateChannel) {
        context.quadDeskDataStore.edit { it[Keys.UPDATE_CHANNEL] = channel.name }
    }

    suspend fun setAutoCheckUpdates(enabled: Boolean) {
        context.quadDeskDataStore.edit { it[Keys.AUTO_CHECK_UPDATES] = enabled }
    }

    suspend fun saveUpdateConfig(repoSlug: String, token: String) {
        context.quadDeskDataStore.edit { prefs ->
            prefs[Keys.UPDATE_REPO_SLUG] = repoSlug.trim()
            val cleanToken = token.trim()
            prefs[Keys.GITHUB_AUTH_TOKEN] = if (cleanToken.isEmpty()) "" else SecureTokenCipher.encrypt(cleanToken)
        }
    }

    private fun serializeHosts(hosts: List<SavedHostProfile>): String =
        hosts.joinToString("\n") { h ->
            val safeName = h.name.replace("|", " ").replace("\n", " ").replace("\r", " ")
            val safeIp = h.ipAddress.replace("|", "").replace("\n", "").replace("\r", "").trim()
            val storedToken = if (h.pairingTokenHex.isBlank()) "" else SecureTokenCipher.encrypt(h.pairingTokenHex)
            "$safeName|$safeIp|${h.controlPort}|${h.mediaPort}|${h.preferredCodec.name}|$storedToken|${h.lastPairedEpochMs}"
        }

    private fun deserializeHosts(raw: String): List<SavedHostProfile> {
        if (raw.isBlank()) return emptyList()
        return raw.lines().mapNotNull { line ->
            val parts = line.split("|")
            if (parts.size < 5) return@mapNotNull null
            val ip = parts[1].trim()
            if (ip.isEmpty()) return@mapNotNull null
            val codec = runCatching { VideoCodec.valueOf(parts[4]) }.getOrDefault(VideoCodec.HEVC)
            val tokenHex = SecureTokenCipher.decrypt(parts.getOrNull(5)?.trim().orEmpty())
            val pairedAt = parts.getOrNull(6)?.toLongOrNull() ?: 0L
            SavedHostProfile(
                name = parts[0].ifBlank { ip },
                ipAddress = ip,
                controlPort = parts[2].toIntOrNull() ?: ProtocolConstants.CONTROL_TCP_PORT,
                mediaPort = parts[3].toIntOrNull() ?: ProtocolConstants.MEDIA_UDP_PORT,
                preferredCodec = codec,
                pairingTokenHex = tokenHex,
                lastPairedEpochMs = pairedAt,
            )
        }
    }

    private fun serializeHostLayouts(layouts: Map<String, List<SpatialMonitorPose>>): String =
        layouts.entries.joinToString("\n") { (hostIp, poses) ->
            val encodedPoses = poses.joinToString(";") { p ->
                val curved = if (p.projectionMode == LayerProjectionMode.CURVED_CYLINDER) 1 else 0
                val enabled = if (p.enabled) 1 else 0
                "${p.monitorId},${p.distanceMeters},${p.yawDegrees},${p.widthMeters},${p.heightMeters},$curved,$enabled"
            }
            "${hostIp.replace("|", "")}|$encodedPoses"
        }

    private fun deserializeHostLayouts(raw: String): Map<String, List<SpatialMonitorPose>> {
        if (raw.isBlank()) return emptyMap()
        val result = LinkedHashMap<String, List<SpatialMonitorPose>>()
        raw.lines().forEach { line ->
            val sep = line.indexOf('|')
            if (sep <= 0) return@forEach
            val hostIp = line.substring(0, sep).trim()
            val payload = line.substring(sep + 1)
            val poses = payload.split(";").mapNotNull { token ->
                val f = token.split(",")
                if (f.size < 7) return@mapNotNull null
                val monId = f[0].toIntOrNull() ?: return@mapNotNull null
                val dist = f[1].toFloatOrNull() ?: return@mapNotNull null
                val yaw = f[2].toFloatOrNull() ?: return@mapNotNull null
                val width = f[3].toFloatOrNull() ?: return@mapNotNull null
                val height = f[4].toFloatOrNull() ?: return@mapNotNull null
                val mode = if (f[5] == "1") LayerProjectionMode.CURVED_CYLINDER else LayerProjectionMode.FLAT_QUAD
                val enabled = f[6] != "0"
                SpatialMonitorPose(
                    monitorId = monId,
                    distanceMeters = dist,
                    yawDegrees = yaw,
                    widthMeters = width,
                    heightMeters = height,
                    projectionMode = mode,
                    enabled = enabled,
                )
            }
            if (hostIp.isNotEmpty() && poses.isNotEmpty()) {
                result[hostIp] = poses
            }
        }
        return result
    }
}
