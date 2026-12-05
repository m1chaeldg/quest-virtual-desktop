package com.example.quaddesk.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.GraphicEq
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material.icons.outlined.Speed
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.ViewInAr
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.example.R
import com.example.quaddesk.media.DecoderCapabilityInfo
import com.example.quaddesk.media.DeviceHardwareProfile
import com.example.quaddesk.network.LocalNetworkInfo
import com.example.quaddesk.network.SessionTelemetry
import com.example.quaddesk.protocol.QuadDeskReferenceSpec
import java.util.Locale

@Composable
fun HardwareDiagnosticsScreen(
    profile: DeviceHardwareProfile,
    localNetwork: LocalNetworkInfo,
    telemetry: SessionTelemetry,
    pairedHostCount: Int = 0,
    onCopyCommand: (label: String, command: String) -> Unit = { _, _ -> },
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier.fillMaxSize(),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .widthIn(max = 760.dp),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item(key = "hw_header") {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "Hardware & Decoder Telemetry",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    Text(
                        text = "${profile.deviceModel} • ${profile.androidVersion} • ${profile.primaryAbi}",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            item(key = "setup_readiness_checklist") {
                SectionCard(
                    title = stringResource(R.string.setup_checklist_title),
                    icon = Icons.Outlined.Terminal,
                ) {
                    val hasHwVideoDecode =
                        profile.hevcDecoder?.isHardwareAccelerated == true ||
                            profile.av1Decoder?.isHardwareAccelerated == true
                    KeyValueMetricRow(
                        "Hardware HEVC/AV1 Decode",
                        if (hasHwVideoDecode) {
                            "Ready (Zero-Copy Surface)"
                        } else {
                            "Software Fallback"
                        },
                        positive = hasHwVideoDecode,
                    )
                    KeyValueMetricRow(
                        "LAN / Wi-Fi Transport",
                        if (localNetwork.isWifiUp) "Ready (${localNetwork.ipv4Address})" else "Offline (Use USB-C Mode)",
                        positive = localNetwork.isWifiUp,
                    )
                    KeyValueMetricRow(
                        "Paired Windows 11 Workstations",
                        if (pairedHostCount > 0) "$pairedHostCount Trusted Host(s)" else "Enter 6-Digit PIN on First Connect",
                        positive = pairedHostCount > 0,
                    )
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    CopyableCommandRow(
                        title = "1. Windows 11 Firewall + MttVDD Setup (Admin PowerShell)",
                        command = ".\\quad-desk\\scripts\\setup-windows11-host.ps1 -Monitors 3 -Width 2560 -Height 1440",
                        testTag = "copy_win11_setup_cmd",
                        onCopy = { onCopyCommand("Windows 11 setup script", it) },
                    )
                    CopyableCommandRow(
                        title = "2. Launch PIN-Protected Host Daemon",
                        command = "cargo run --release -p quad-desk-host-windows -- serve --codec hevc --fps 60",
                        testTag = "copy_host_serve_cmd",
                        onCopy = { onCopyCommand("Host serve command", it) },
                    )
                    CopyableCommandRow(
                        title = "3. Optional Wired USB-C Tunnel (ADB Reverse)",
                        command = ".\\quad-desk\\scripts\\start-usbc-tunnel.ps1",
                        testTag = "copy_usbc_tunnel_cmd",
                        onCopy = { onCopyCommand("USB-C tunnel script", it) },
                    )
                }
            }

            item(key = "video_decoders") {
                SectionCard(
                    title = "Zero-Copy Video Decoders (MediaCodecList)",
                    icon = Icons.Outlined.Memory,
                ) {
                    DecoderRow(label = "HEVC (H.265)", info = profile.hevcDecoder)
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    DecoderRow(label = "AV1 (video/av01)", info = profile.av1Decoder)
                }
            }

            item(key = "audio_pipeline") {
                SectionCard(
                    title = "Low-Latency Audio Pipeline (AAudio / AudioTrack)",
                    icon = Icons.Outlined.GraphicEq,
                ) {
                    KeyValueMetricRow("Native Output Sample Rate", "${profile.nativeAudioSampleRateHz} Hz")
                    KeyValueMetricRow("Frames / Hardware Buffer", "${profile.nativeAudioFramesPerBuffer} frames")
                    KeyValueMetricRow(
                        "FEATURE_AUDIO_LOW_LATENCY",
                        if (profile.hasLowLatencyAudio) "Supported" else "Standard Mode",
                        positive = profile.hasLowLatencyAudio,
                    )
                    KeyValueMetricRow(
                        "FEATURE_AUDIO_PRO",
                        if (profile.hasProAudio) "Supported" else "Unavailable",
                        positive = profile.hasProAudio,
                    )
                    KeyValueMetricRow(
                        "Opus Decoder (audio/opus)",
                        if (profile.hasOpusDecoder) "Ready (48 kHz Stereo)" else "Missing",
                        positive = profile.hasOpusDecoder,
                    )
                }
            }

            item(key = "xr_readiness") {
                SectionCard(
                    title = "Quest 3 / OpenXR Runtime Readiness",
                    icon = Icons.Outlined.ViewInAr,
                ) {
                    KeyValueMetricRow(
                        "Device LAN Interface",
                        "${localNetwork.interfaceName} (${localNetwork.ipv4Address})",
                        positive = localNetwork.isWifiUp,
                    )
                    KeyValueMetricRow(
                        "com.oculus.feature.PASSTHROUGH",
                        if (profile.hasQuestPassthroughFeature) "Hardware Present" else "2D Preview Mode",
                        positive = profile.hasQuestPassthroughFeature,
                    )
                    KeyValueMetricRow(
                        "android.hardware.vr.headtracking",
                        if (profile.hasVrHeadtrackingFeature) "6DoF Ready" else "Touch / Pointer Mode",
                        positive = profile.hasVrHeadtrackingFeature,
                    )
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    Text(
                        text = "Required OpenXR Extensions",
                        style = MaterialTheme.typography.titleSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    QuadDeskReferenceSpec.openXrExtensions.forEach { ext ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.Top,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = ext.extensionName,
                                    style = MaterialTheme.typography.labelMedium,
                                )
                                Text(
                                    text = ext.purpose,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            StatusTag(
                                text = if (ext.required) "REQ" else "OPT",
                                color = if (ext.required) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.tertiary
                                },
                            )
                        }
                    }
                }
            }

            item(key = "live_counters") {
                SectionCard(
                    title = "Live Session Counters",
                    icon = Icons.Outlined.Speed,
                ) {
                    KeyValueMetricRow("UDP Media Packets Received", telemetry.totalUdpPackets.toString())
                    KeyValueMetricRow("Opus Audio Packets Received", telemetry.audioPacketsReceived.toString())
                    KeyValueMetricRow(
                        "Aggregate Stream Bitrate",
                        String.format(Locale.US, "%.2f Mbps", telemetry.aggregateMbps),
                    )
                    KeyValueMetricRow(
                        "Control Channel RTT",
                        String.format(Locale.US, "%.1f ms", telemetry.rttMs),
                    )
                }
            }

            if (telemetry.perMonitor.isNotEmpty()) {
                items(telemetry.perMonitor.values.sortedBy { it.monitorId }, key = { "mon_stat_${it.monitorId}" }) { stat ->
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        shape = MaterialTheme.shapes.medium,
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    ) {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = "Monitor ${stat.monitorId} Stream",
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                            Text(
                                text = String.format(
                                    Locale.US,
                                    "%.1f FPS • %.2f Mbps • Decoded: %d • Dropped: %d • IDR Req: %d",
                                    stat.fps,
                                    stat.bitrateMbps,
                                    stat.framesDecoded,
                                    stat.framesDropped,
                                    stat.idrRequestsSent,
                                ),
                                style = MaterialTheme.typography.labelMedium,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SectionCard(
    title: String,
    icon: ImageVector,
    content: @Composable () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = title,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(20.dp),
                )
                Text(text = title, style = MaterialTheme.typography.titleMedium)
            }
            content()
        }
    }
}

@Composable
private fun DecoderRow(label: String, info: DecoderCapabilityInfo?) {
    if (info == null) {
        KeyValueMetricRow(label, "Not available on this device", positive = false)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(text = label, style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StatusTag(
                    text = if (info.isHardwareAccelerated) "HW ASIC" else "SW",
                    color = if (info.isHardwareAccelerated) {
                        MaterialTheme.colorScheme.secondary
                    } else {
                        MaterialTheme.colorScheme.tertiary
                    },
                )
                if (info.supportsLowLatency) {
                    StatusTag(text = "LOW-LATENCY", color = MaterialTheme.colorScheme.primary)
                }
            }
        }
        Text(
            text = info.decoderName,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(
            text = "Max ${info.maxWidth}×${info.maxHeight} • Up to ${info.maxFrameRateAt1080p} FPS @ 1080p",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun KeyValueMetricRow(
    key: String,
    value: String,
    positive: Boolean? = null,
) {
    val valueColor = when (positive) {
        true -> MaterialTheme.colorScheme.secondary
        false -> MaterialTheme.colorScheme.tertiary
        null -> MaterialTheme.colorScheme.onSurface
    }
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = key,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = value,
            style = MaterialTheme.typography.labelMedium,
            color = valueColor,
        )
    }
}

@Composable
private fun StatusTag(text: String, color: Color) {
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = color.copy(alpha = 0.16f),
        border = BorderStroke(1.dp, color.copy(alpha = 0.5f)),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            color = color,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@Composable
private fun CopyableCommandRow(
    title: String,
    command: String,
    testTag: String,
    onCopy: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall,
        )
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = command,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                OutlinedButton(
                    onClick = { onCopy(command) },
                    modifier = Modifier.testTag(testTag),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ContentCopy,
                        contentDescription = "Copy $title",
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}
