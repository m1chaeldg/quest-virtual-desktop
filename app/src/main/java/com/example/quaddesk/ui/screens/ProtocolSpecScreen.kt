package com.example.quaddesk.ui.screens

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.example.R
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.QuadDeskReferenceSpec

@Composable
fun ProtocolSpecScreen(
    onFeedbackMessage: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var vddMonitorCount by rememberSaveable { mutableIntStateOf(3) }
    var vddIs1440p by rememberSaveable { mutableStateOf(true) }
    var vddIsHdr10 by rememberSaveable { mutableStateOf(false) }

    val vddWidth = if (vddIs1440p) 2560 else 1920
    val vddHeight = if (vddIs1440p) 1440 else 1080
    val vddXmlPreview = buildMttVddXml(vddMonitorCount, vddWidth, vddHeight, vddIsHdr10)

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
            item(key = "proto_header") {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "Windows 11 Host & Wire Protocol",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    Text(
                        text = "Cargo workspace (quad-desk/) • MttVDD virtual displays + DXGI IDXGIOutput + WM_DISPLAYCHANGE",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            item(key = "mttvdd_generator") {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    shape = MaterialTheme.shapes.large,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text(
                            text = "Host Virtual Display Layer (MttVDD)",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Generate vdd_settings.xml for MikeTheTech Virtual Display Driver, then run `cargo run -p quad-desk-host-windows -- watch` to enumerate IDXGIOutput rects and track WM_DISPLAYCHANGE.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )

                        Row(
                            modifier = Modifier.horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            listOf(3, 4).forEach { count ->
                                FilterChip(
                                    selected = vddMonitorCount == count,
                                    onClick = { vddMonitorCount = count },
                                    modifier = Modifier.testTag("vdd_count_$count"),
                                    label = { Text("$count Virtual Displays") },
                                )
                            }
                            FilterChip(
                                selected = !vddIs1440p,
                                onClick = { vddIs1440p = false },
                                modifier = Modifier.testTag("vdd_res_1080p"),
                                label = { Text("1920×1080@60") },
                            )
                            FilterChip(
                                selected = vddIs1440p,
                                onClick = { vddIs1440p = true },
                                modifier = Modifier.testTag("vdd_res_1440p"),
                                label = { Text("2560×1440@60") },
                            )
                            FilterChip(
                                selected = vddIsHdr10,
                                onClick = { vddIsHdr10 = !vddIsHdr10 },
                                modifier = Modifier.testTag("vdd_hdr_toggle"),
                                label = { Text(if (vddIsHdr10) "HDR 10-bit" else "SDR 8-bit") },
                            )
                        }

                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .background(MaterialTheme.colorScheme.background)
                                .horizontalScroll(rememberScrollState())
                                .padding(12.dp),
                        ) {
                            Text(
                                text = vddXmlPreview,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.secondary,
                            )
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Button(
                                onClick = {
                                    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    clipboard.setPrimaryClip(ClipData.newPlainText("vdd_settings.xml", vddXmlPreview))
                                    onFeedbackMessage("Copied MttVDD vdd_settings.xml ($vddMonitorCount× ${vddWidth}×${vddHeight}@60)")
                                },
                                modifier = Modifier
                                    .weight(1f)
                                    .testTag("copy_vdd_xml_button"),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.ContentCopy,
                                    contentDescription = "Copy MttVDD XML",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text("Copy vdd_settings.xml")
                            }
                            OutlinedButton(
                                onClick = {
                                    val shareIntent = Intent(Intent.ACTION_SEND).apply {
                                        type = "text/plain"
                                        putExtra(Intent.EXTRA_SUBJECT, "vdd_settings.xml")
                                        putExtra(Intent.EXTRA_TEXT, vddXmlPreview)
                                    }
                                    context.startActivity(Intent.createChooser(shareIntent, "Share vdd_settings.xml"))
                                },
                                modifier = Modifier.testTag("share_vdd_xml_button"),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.Share,
                                    contentDescription = "Share MttVDD XML",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text("Share XML")
                            }
                        }
                    }
                }
            }

            item(key = "port_map") {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    shape = MaterialTheme.shapes.large,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text(text = "LAN Transport Ports", style = MaterialTheme.typography.titleMedium)
                        PortSpecRow(
                            port = "UDP ${ProtocolConstants.DISCOVERY_UDP_PORT}",
                            role = "Discovery Beacon",
                            detail = "QUAD_DESK_HELLO broadcast + active client probe",
                        )
                        PortSpecRow(
                            port = "TCP ${ProtocolConstants.CONTROL_TCP_PORT}",
                            role = "Control & Input",
                            detail = "Handshake, PointerEvent UV, KeyEvent, RequestKeyframe, RTT Ping",
                        )
                        PortSpecRow(
                            port = "UDP ${ProtocolConstants.MEDIA_UDP_PORT}",
                            role = "Zero-Copy Media",
                            detail = "MTU-safe <= ${ProtocolConstants.MTU_SAFE_PAYLOAD_BYTES}B chunks (HEVC/AV1 video + 48kHz Opus)",
                        )
                    }
                }
            }

            item(key = "header_layout") {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    shape = MaterialTheme.shapes.large,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text(
                            text = "20-Byte Packed MediaPacketHeader (LE)",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        val fields = listOf(
                            Triple("0", "u8", "stream_type (0=Video, 1=Audio)"),
                            Triple("1", "u8", "monitor_id (0..5, 255=Audio)"),
                            Triple("2", "u8", "flags (bit0=IDR, bit1=EOF)"),
                            Triple("3", "u8", "reserved"),
                            Triple("4..7", "u32", "frame_id (monotonic)"),
                            Triple("8..9", "u16", "chunk_idx"),
                            Triple("10..11", "u16", "chunk_total"),
                            Triple("12..19", "u64", "timestamp_us (Host QPC)"),
                        )
                        fields.forEach { (offset, type, desc) ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Surface(
                                    shape = RoundedCornerShape(6.dp),
                                    color = MaterialTheme.colorScheme.primaryContainer,
                                ) {
                                    Text(
                                        text = "@$offset",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                    )
                                }
                                Text(
                                    text = type,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.secondary,
                                    modifier = Modifier.width(36.dp),
                                )
                                Text(
                                    text = desc,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            }

            item(key = "rust_snippet_card") {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    shape = MaterialTheme.shapes.large,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = "Rust Wire Contract (crates/protocol)",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .background(MaterialTheme.colorScheme.background)
                                .horizontalScroll(rememberScrollState())
                                .padding(12.dp),
                        ) {
                            Text(
                                text = QuadDeskReferenceSpec.rustWireProtocolSnippet,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Button(
                                onClick = {
                                    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    clipboard.setPrimaryClip(
                                        ClipData.newPlainText(
                                            "QuadDesk Rust Protocol",
                                            QuadDeskReferenceSpec.rustWireProtocolSnippet,
                                        ),
                                    )
                                    onFeedbackMessage("Copied Rust wire protocol contract to clipboard")
                                },
                                modifier = Modifier
                                    .weight(1f)
                                    .testTag("copy_rust_spec_button"),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.ContentCopy,
                                    contentDescription = "Copy Rust protocol",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text(stringResource(R.string.action_copy_spec))
                            }
                            OutlinedButton(
                                onClick = {
                                    val shareIntent = Intent(Intent.ACTION_SEND).apply {
                                        type = "text/plain"
                                        putExtra(Intent.EXTRA_SUBJECT, "QuadDesk Rust Wire Protocol")
                                        putExtra(Intent.EXTRA_TEXT, QuadDeskReferenceSpec.rustWireProtocolSnippet)
                                    }
                                    context.startActivity(Intent.createChooser(shareIntent, "Share QuadDesk Spec"))
                                },
                                modifier = Modifier.testTag("share_rust_spec_button"),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.Share,
                                    contentDescription = "Share wire spec",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text(stringResource(R.string.action_share_spec))
                            }
                        }
                    }
                }
            }

            item(key = "milestones_header") {
                Text(
                    text = "5-Milestone Implementation Coverage",
                    style = MaterialTheme.typography.titleLarge,
                )
            }

            items(QuadDeskReferenceSpec.milestones, key = { "ms_${it.number}" }) { item ->
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    shape = MaterialTheme.shapes.medium,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.CheckCircle,
                            contentDescription = "Milestone ${item.number} client implemented",
                            tint = MaterialTheme.colorScheme.secondary,
                            modifier = Modifier.size(22.dp),
                        )
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "M${item.number} • ${item.title}",
                                style = MaterialTheme.typography.titleSmall,
                            )
                            Text(
                                text = "Client: ${item.clientSummary}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            Text(
                                text = "Host: ${item.hostSummary}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PortSpecRow(port: String, role: String, detail: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.primaryContainer,
        ) {
            Text(
                text = port,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onPrimaryContainer,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
        Column(modifier = Modifier.weight(1f)) {
            Text(text = role, style = MaterialTheme.typography.titleSmall)
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

private fun buildMttVddXml(
    monitorCount: Int,
    width: Int,
    height: Int,
    isHdr10: Boolean,
): String = """
<?xml version="1.0" encoding="utf-8"?>
<vdd_settings>
    <monitors><count>$monitorCount</count></monitors>
    <global><g_refresh_rate>60</g_refresh_rate></global>
    <resolutions>
        <resolution><width>$width</width><height>$height</height><refresh_rate>60</refresh_rate></resolution>
        <resolution><width>1920</width><height>1080</height><refresh_rate>60</refresh_rate></resolution>
        <resolution><width>2560</width><height>1440</height><refresh_rate>60</refresh_rate></resolution>
    </resolutions>
    <options>
        <HardwareCursor>true</HardwareCursor>
        <SDR10bit>$isHdr10</SDR10bit>
        <HDRPlus>$isHdr10</HDRPlus>
    </options>
</vdd_settings>
""".trimIndent()
