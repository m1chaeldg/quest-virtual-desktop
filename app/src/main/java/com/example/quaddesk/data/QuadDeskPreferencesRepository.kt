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
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map

private val Context.quadDeskDataStore: DataStore<Preferences> by preferencesDataStore(name = "quaddesk_prefs")

data class QuadDeskUserPreferences(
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
)

class QuadDeskPreferencesRepository(private val context: Context) {

    private object Keys {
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

        QuadDeskUserPreferences(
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
        )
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
            list.removeAll { it.ipAddress == profile.ipAddress }
            list.add(0, profile)
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list.take(8))
        }
    }

    suspend fun removeHostProfile(ipAddress: String) {
        context.quadDeskDataStore.edit { prefs ->
            val list = deserializeHosts(prefs[Keys.SAVED_HOSTS].orEmpty())
                .filterNot { it.ipAddress == ipAddress }
            prefs[Keys.SAVED_HOSTS] = serializeHosts(list)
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

    private fun serializeHosts(hosts: List<SavedHostProfile>): String =
        hosts.joinToString("\n") { h ->
            val safeName = h.name.replace("|", " ").replace("\n", " ")
            "$safeName|${h.ipAddress}|${h.controlPort}|${h.mediaPort}|${h.preferredCodec.name}"
        }

    private fun deserializeHosts(raw: String): List<SavedHostProfile> {
        if (raw.isBlank()) return emptyList()
        return raw.lines().mapNotNull { line ->
            val parts = line.split("|")
            if (parts.size < 5) return@mapNotNull null
            val ip = parts[1].trim()
            if (ip.isEmpty()) return@mapNotNull null
            val codec = runCatching { VideoCodec.valueOf(parts[4]) }.getOrDefault(VideoCodec.HEVC)
            SavedHostProfile(
                name = parts[0].ifBlank { ip },
                ipAddress = ip,
                controlPort = parts[2].toIntOrNull() ?: ProtocolConstants.CONTROL_TCP_PORT,
                mediaPort = parts[3].toIntOrNull() ?: ProtocolConstants.MEDIA_UDP_PORT,
                preferredCodec = codec,
            )
        }
    }
}
