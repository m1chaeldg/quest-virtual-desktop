package com.example.quaddesk.ui.screens

import android.graphics.SurfaceTexture
import android.view.Surface
import android.view.TextureView
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.CenterFocusStrong
import androidx.compose.material.icons.outlined.ContentPasteGo
import androidx.compose.material.icons.outlined.GridOn
import androidx.compose.material.icons.outlined.Insights
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.PanoramaHorizontal
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.RestartAlt
import androidx.compose.material.icons.outlined.Save
import androidx.compose.material.icons.outlined.ViewQuilt
import androidx.compose.material.icons.outlined.VolumeOff
import androidx.compose.material.icons.outlined.VolumeUp
import androidx.compose.material.icons.rounded.CropLandscape
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import com.example.R
import com.example.quaddesk.data.QuadDeskUserPreferences
import com.example.quaddesk.network.ConnectionState
import com.example.quaddesk.network.MonitorTelemetry
import com.example.quaddesk.network.SessionTelemetry
import com.example.quaddesk.protocol.LayerProjectionMode
import com.example.quaddesk.protocol.MonitorDescriptor
import com.example.quaddesk.protocol.SpatialMonitorPose
import com.example.quaddesk.ui.ClipboardSyncState
import com.example.quaddesk.ui.DeskArcPreset
import com.example.quaddesk.ui.PointerOverlayState
import java.util.Locale

@Composable
fun SpatialDeskScreen(
    connectionState: ConnectionState,
    preferences: QuadDeskUserPreferences,
    telemetry: SessionTelemetry,
    activeArcPreset: DeskArcPreset,
    monitorPoses: Map<Int, SpatialMonitorPose>,
    selectedMonitorId: Int,
    pointerOverlay: PointerOverlayState,
    clipboardSync: ClipboardSyncState,
    audioMuted: Boolean,
    onSelectMonitor: (Int) -> Unit,
    onApplyArcPreset: (DeskArcPreset) -> Unit,
    onUpdateMonitorPose: (Int, (SpatialMonitorPose) -> SpatialMonitorPose) -> Unit,
    onToggleProjectionMode: (Int) -> Unit,
    onSurfaceAvailable: (monitorId: Int, surface: Surface, width: Int, height: Int) -> Unit,
    onSurfaceDestroyed: (monitorId: Int) -> Unit,
    onPointerEvent: (monitorId: Int, u: Float, v: Float, buttonsMask: Int, active: Boolean) -> Unit,
    onSendTextKeys: (String) -> Unit,
    onSendSpecialKey: (vk: Int, label: String) -> Unit,
    onRequestKeyframe: (Int) -> Unit,
    onSaveLayout: () -> Unit,
    onRecenterArc: () -> Unit,
    onResetLayout: () -> Unit,
    onPushClipboard: () -> Unit,
    onToggleAudioMute: () -> Unit,
    onTogglePassthroughGrid: () -> Unit,
    onToggleTelemetryHud: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val connected = connectionState as? ConnectionState.Connected
    val monitors: List<MonitorDescriptor> = connected?.monitors ?: monitorPoses.keys.sorted().map { id ->
        MonitorDescriptor(
            monitorId = id,
            label = "Display ${id + 1}",
            width = if (id == 0) 2560 else 1920,
            height = if (id == 0) 1440 else 1080,
            refreshHz = 60,
            virtualX = id * 1920,
            virtualY = 0,
            isPrimary = id == 0,
        )
    }

    val activePose = monitorPoses[selectedMonitorId] ?: SpatialMonitorPose(selectedMonitorId)
    var keyInputText by rememberSaveable { mutableStateOf("") }

    Box(modifier = modifier.fillMaxSize()) {
        // Mixed-reality passthrough spatial backdrop
        if (preferences.passthroughGridEnabled) {
            SpatialPassthroughGridCanvas(
                modifier = Modifier.fillMaxSize(),
                accentColor = MaterialTheme.colorScheme.primary,
            )
        }

        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp)
                .widthIn(max = 960.dp)
                .align(Alignment.TopCenter),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // Top Spatial Toolbar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = preferences.passthroughGridEnabled,
                    onClick = onTogglePassthroughGrid,
                    modifier = Modifier.testTag("toggle_passthrough_grid"),
                    label = { Text(stringResource(R.string.passthrough_backdrop)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.GridOn,
                            contentDescription = "Toggle MR passthrough grid",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                FilterChip(
                    selected = preferences.telemetryHudVisible,
                    onClick = onToggleTelemetryHud,
                    modifier = Modifier.testTag("toggle_telemetry_hud"),
                    label = { Text(stringResource(R.string.telemetry_hud_toggle)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Insights,
                            contentDescription = "Toggle live telemetry HUD",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                FilterChip(
                    selected = !audioMuted,
                    onClick = onToggleAudioMute,
                    modifier = Modifier.testTag("toggle_audio_mute"),
                    label = { Text(if (audioMuted) "Audio Muted" else "48kHz Opus") },
                    leadingIcon = {
                        Icon(
                            imageVector = if (audioMuted) Icons.Outlined.VolumeOff else Icons.Outlined.VolumeUp,
                            contentDescription = "Toggle low-latency audio mute",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                AssistChip(
                    onClick = { onRequestKeyframe(selectedMonitorId) },
                    modifier = Modifier.testTag("toolbar_request_idr"),
                    label = { Text("${stringResource(R.string.action_request_idr)} #${selectedMonitorId + 1}") },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = "Request IDR keyframe",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                AssistChip(
                    onClick = onSaveLayout,
                    modifier = Modifier.testTag("toolbar_save_layout"),
                    label = { Text(stringResource(R.string.action_save_layout)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Save,
                            contentDescription = "Save per-host monitor arc layout",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                AssistChip(
                    onClick = onRecenterArc,
                    modifier = Modifier.testTag("toolbar_recenter_arc"),
                    label = { Text(stringResource(R.string.action_recenter_arc)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.CenterFocusStrong,
                            contentDescription = "Recenter spatial monitor arc",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
                AssistChip(
                    onClick = onResetLayout,
                    modifier = Modifier.testTag("toolbar_reset_layout"),
                    label = { Text(stringResource(R.string.action_reset_layout)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.RestartAlt,
                            contentDescription = "Reset saved monitor layout",
                            modifier = Modifier.size(16.dp),
                        )
                    },
                )
            }

            // Live Telemetry HUD Strip
            AnimatedVisibility(visible = preferences.telemetryHudVisible) {
                TelemetryHudStrip(
                    connectionState = connectionState,
                    telemetry = telemetry,
                    pointerOverlay = pointerOverlay,
                )
            }

            // Arc Layout Presets (when not locked to host topology, or to preview arc layout)
            if (connected == null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    DeskArcPreset.entries.forEach { preset ->
                        FilterChip(
                            selected = activeArcPreset == preset,
                            onClick = { onApplyArcPreset(preset) },
                            modifier = Modifier.testTag("arc_preset_${preset.name.lowercase()}"),
                            label = { Text(preset.label) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.ViewQuilt,
                                    contentDescription = "Apply ${preset.label} preset",
                                    modifier = Modifier.size(16.dp),
                                )
                            },
                        )
                    }
                }
            }

            // Multi-Monitor Spatial Arc Viewport (real zero-copy TextureView surfaces bound to MediaCodec)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                monitors.forEach { monitor ->
                    val pose = monitorPoses[monitor.monitorId] ?: SpatialMonitorPose(monitor.monitorId)
                    val monTelemetry = telemetry.perMonitor[monitor.monitorId]
                    SpatialMonitorSurfacePanel(
                        monitor = monitor,
                        pose = pose,
                        telemetry = monTelemetry,
                        isSelected = monitor.monitorId == selectedMonitorId,
                        isLiveConnected = connected != null,
                        pointerOverlay = if (pointerOverlay.monitorId == monitor.monitorId) pointerOverlay else null,
                        onSelect = { onSelectMonitor(monitor.monitorId) },
                        onSurfaceAvailable = onSurfaceAvailable,
                        onSurfaceDestroyed = onSurfaceDestroyed,
                        onPointerEvent = onPointerEvent,
                    )
                }
            }

            // Selected Monitor Spatial Pose & Layer Inspector
            MonitorSpatialControlsCard(
                monitorId = selectedMonitorId,
                pose = activePose,
                onToggleProjection = { onToggleProjectionMode(selectedMonitorId) },
                onDistanceChange = { dist ->
                    onUpdateMonitorPose(selectedMonitorId) { it.copy(distanceMeters = dist) }
                },
                onWidthChange = { w ->
                    onUpdateMonitorPose(selectedMonitorId) {
                        it.copy(widthMeters = w, heightMeters = w * (9f / 16f))
                    }
                },
                onYawChange = { yaw ->
                    onUpdateMonitorPose(selectedMonitorId) { it.copy(yawDegrees = yaw) }
                },
            )

            // Win32 SendInput Keyboard Injection Console
            Card(
                modifier = Modifier.fillMaxWidth(),
                shape = MaterialTheme.shapes.large,
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f)),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Keyboard,
                            contentDescription = "Win32 keyboard injection",
                            tint = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = "Win32 SendInput Keyboard Bridge",
                            style = MaterialTheme.typography.titleMedium,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedTextField(
                            value = keyInputText,
                            onValueChange = { keyInputText = it },
                            modifier = Modifier
                                .weight(1f)
                                .testTag("keyboard_inject_input"),
                            placeholder = { Text(stringResource(R.string.keyboard_input_hint)) },
                            singleLine = true,
                        )
                        FilledTonalButton(
                            onClick = {
                                if (keyInputText.isNotEmpty()) {
                                    onSendTextKeys(keyInputText)
                                    keyInputText = ""
                                }
                            },
                            modifier = Modifier
                                .height(52.dp)
                                .testTag("keyboard_send_button"),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.Send,
                                contentDescription = "Send keystrokes to host",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val shortcuts = listOf(
                            0x5B to "Win",
                            0x1B to "Esc",
                            0x09 to "Tab",
                            0x0D to "Enter",
                            0x20 to "Space",
                            0x74 to "F5",
                        )
                        shortcuts.forEach { (vk, label) ->
                            AssistChip(
                                onClick = { onSendSpecialKey(vk, label) },
                                modifier = Modifier.testTag("vk_chip_${label.lowercase()}"),
                                label = { Text(label, style = MaterialTheme.typography.labelMedium) },
                            )
                        }
                    }
                }
            }

            // Bidirectional Clipboard Sync Card (TCP :9941 OP_CLIPBOARD_UPDATE)
            Card(
                modifier = Modifier.fillMaxWidth(),
                shape = MaterialTheme.shapes.large,
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f)),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.ContentPasteGo,
                                contentDescription = "Bidirectional clipboard sync",
                                tint = MaterialTheme.colorScheme.secondary,
                            )
                            Text(
                                text = stringResource(R.string.clipboard_sync_title),
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }
                        if (clipboardSync.directionLabel.isNotBlank()) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = MaterialTheme.colorScheme.secondaryContainer,
                            ) {
                                Text(
                                    text = clipboardSync.directionLabel,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                )
                            }
                        }
                    }

                    Text(
                        text = clipboardSync.lastSyncedText.ifBlank {
                            stringResource(R.string.clipboard_empty_hint)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                    )

                    FilledTonalButton(
                        onClick = onPushClipboard,
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("push_clipboard_button"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ContentPasteGo,
                            contentDescription = "Push Android clipboard to Windows 11",
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text(stringResource(R.string.action_push_clipboard))
                    }
                }
            }

            Spacer(modifier = Modifier.height(8.dp))
        }
    }
}

@Composable
private fun SpatialPassthroughGridCanvas(
    modifier: Modifier = Modifier,
    accentColor: Color,
) {
    Canvas(modifier = modifier) {
        val horizonY = size.height * 0.42f
        val lineCount = 10
        for (i in 0..lineCount) {
            val fraction = i / lineCount.toFloat()
            val y = horizonY + (size.height - horizonY) * (fraction * fraction)
            drawLine(
                color = accentColor.copy(alpha = 0.08f + fraction * 0.08f),
                start = Offset(0f, y),
                end = Offset(size.width, y),
                strokeWidth = 1.2f,
            )
        }
        val centerX = size.width / 2f
        for (i in -6..6) {
            val spread = i * (size.width / 8f)
            drawLine(
                color = accentColor.copy(alpha = 0.09f),
                start = Offset(centerX + spread * 0.25f, horizonY),
                end = Offset(centerX + spread * 2.2f, size.height),
                strokeWidth = 1.2f,
            )
        }
    }
}

@Composable
private fun TelemetryHudStrip(
    connectionState: ConnectionState,
    telemetry: SessionTelemetry,
    pointerOverlay: PointerOverlayState,
) {
    val codecText = (connectionState as? ConnectionState.Connected)?.negotiatedCodec?.displayName ?: "Idle"
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.9f)),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            HudMetric(
                label = "CODEC",
                value = codecText,
                accent = MaterialTheme.colorScheme.primary,
            )
            HudMetric(
                label = "BITRATE",
                value = String.format(Locale.US, "%.1f Mbps", telemetry.aggregateMbps),
                accent = MaterialTheme.colorScheme.secondary,
            )
            HudMetric(
                label = "RTT",
                value = String.format(Locale.US, "%.1f ms", telemetry.rttMs),
                accent = MaterialTheme.colorScheme.primary,
            )
            HudMetric(
                label = "A/V DRIFT",
                value = String.format(Locale.US, "%+.1f ms", telemetry.audioDriftMs),
                accent = if (kotlin.math.abs(telemetry.audioDriftMs) > 25f) {
                    MaterialTheme.colorScheme.error
                } else {
                    MaterialTheme.colorScheme.secondary
                },
            )
            HudMetric(
                label = "RAY UV",
                value = String.format(Locale.US, "%.2f,%.2f", pointerOverlay.u, pointerOverlay.v),
                accent = MaterialTheme.colorScheme.tertiary,
            )
        }
    }
}

@Composable
private fun HudMetric(label: String, value: String, accent: Color) {
    Column(horizontalAlignment = Alignment.Start) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.labelMedium,
            color = accent,
        )
    }
}

@Composable
private fun SpatialMonitorSurfacePanel(
    monitor: MonitorDescriptor,
    pose: SpatialMonitorPose,
    telemetry: MonitorTelemetry?,
    isSelected: Boolean,
    isLiveConnected: Boolean,
    pointerOverlay: PointerOverlayState?,
    onSelect: () -> Unit,
    onSurfaceAvailable: (monitorId: Int, surface: Surface, width: Int, height: Int) -> Unit,
    onSurfaceDestroyed: (monitorId: Int) -> Unit,
    onPointerEvent: (monitorId: Int, u: Float, v: Float, buttonsMask: Int, active: Boolean) -> Unit,
) {
    val isCurved = pose.projectionMode == LayerProjectionMode.CURVED_CYLINDER
    val panelWidth = (240f + (pose.widthMeters - 0.8f) * 85f).coerceIn(240f, 340f).dp
    val borderColor = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline
    val cornerRadius = if (isCurved) 24.dp else 10.dp

    Column(
        modifier = Modifier
            .width(panelWidth)
            .graphicsLayer {
                rotationY = pose.yawDegrees * 0.25f
                cameraDistance = 18f * density
            }
            .testTag("monitor_panel_${monitor.monitorId}"),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        // Monitor header badge
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(
                            if (isLiveConnected && (telemetry?.fps ?: 0f) > 0f) {
                                MaterialTheme.colorScheme.secondary
                            } else if (isSelected) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.outline
                            },
                        ),
                )
                Text(
                    text = "${monitor.label} • ${monitor.width}×${monitor.height}@${monitor.refreshHz}",
                    style = MaterialTheme.typography.labelMedium,
                    color = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                )
            }
            Text(
                text = if (isCurved) "CYL" else "QUAD",
                style = MaterialTheme.typography.labelSmall,
                color = if (isCurved) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        // Zero-copy Hardware Decoder Surface + Raycast UV Pointer Plane
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(16f / 9f)
                .clip(RoundedCornerShape(cornerRadius))
                .background(
                    Brush.linearGradient(
                        colors = listOf(Color(0xFF0C1421), Color(0xFF132236)),
                    ),
                )
                .border(
                    width = if (isSelected) 2.dp else 1.dp,
                    color = borderColor,
                    shape = RoundedCornerShape(cornerRadius),
                )
                .clickable(onClick = onSelect)
                .pointerInput(monitor.monitorId) {
                    detectTapGestures { offset ->
                        val u = (offset.x / size.width.toFloat()).coerceIn(0f, 1f)
                        val v = (offset.y / size.height.toFloat()).coerceIn(0f, 1f)
                        onPointerEvent(monitor.monitorId, u, v, 1, true)
                        onPointerEvent(monitor.monitorId, u, v, 0, true)
                    }
                }
                .pointerInput(monitor.monitorId) {
                    detectDragGestures(
                        onDragEnd = {
                            val current = pointerOverlay
                            if (current != null) {
                                onPointerEvent(monitor.monitorId, current.u, current.v, 0, false)
                            }
                        },
                    ) { change, _ ->
                        change.consume()
                        val u = (change.position.x / size.width.toFloat()).coerceIn(0f, 1f)
                        val v = (change.position.y / size.height.toFloat()).coerceIn(0f, 1f)
                        onPointerEvent(monitor.monitorId, u, v, 1, true)
                    }
                },
        ) {
            // Live MediaCodec Surface target
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    TextureView(ctx).apply {
                        isOpaque = false
                        surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                            private var surface: Surface? = null

                            override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) {
                                val s = Surface(st)
                                surface = s
                                onSurfaceAvailable(monitor.monitorId, s, w, h)
                            }

                            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) = Unit

                            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                                onSurfaceDestroyed(monitor.monitorId)
                                surface?.release()
                                surface = null
                                return true
                            }

                            override fun onSurfaceTextureUpdated(st: SurfaceTexture) = Unit
                        }
                    }
                },
            )

            // Standby overlay when awaiting incoming UDP video frames
            if (!isLiveConnected || (telemetry?.framesDecoded ?: 0L) == 0L) {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(12.dp),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.TouchApp,
                        contentDescription = "Interactive monitor raycast surface",
                        tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.8f),
                        modifier = Modifier.size(26.dp),
                    )
                    Spacer(modifier = Modifier.height(6.dp))
                    Text(
                        text = if (isLiveConnected) {
                            "Surface Bound • Awaiting IDR"
                        } else {
                            "Zero-Copy MediaCodec Surface"
                        },
                        style = MaterialTheme.typography.labelMedium,
                        color = Color(0xFFE2E8F0),
                    )
                    Text(
                        text = String.format(
                            Locale.US,
                            "%.2fm dist • %.2fm×%.2fm • %+.0f°",
                            pose.distanceMeters,
                            pose.widthMeters,
                            pose.heightMeters,
                            pose.yawDegrees,
                        ),
                        style = MaterialTheme.typography.labelSmall,
                        color = Color(0xFF94A3B8),
                    )
                }
            }

            // Laser pointer UV reticle overlay
            if (pointerOverlay != null && pointerOverlay.active) {
                val cyan = MaterialTheme.colorScheme.primary
                Canvas(modifier = Modifier.fillMaxSize()) {
                    val cx = pointerOverlay.u * size.width
                    val cy = pointerOverlay.v * size.height
                    drawCircle(color = cyan.copy(alpha = 0.28f), radius = 18f, center = Offset(cx, cy))
                    drawCircle(color = cyan, radius = 6f, center = Offset(cx, cy))
                }
            }

            // Per-monitor live FPS badge in corner
            if (telemetry != null && telemetry.fps > 0f) {
                Surface(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(8.dp),
                    shape = RoundedCornerShape(6.dp),
                    color = Color(0xCC090D12),
                ) {
                    Text(
                        text = String.format(Locale.US, "%.0f FPS • %.1f Mbps", telemetry.fps, telemetry.bitrateMbps),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.secondary,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 3.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun MonitorSpatialControlsCard(
    monitorId: Int,
    pose: SpatialMonitorPose,
    onToggleProjection: () -> Unit,
    onDistanceChange: (Float) -> Unit,
    onWidthChange: (Float) -> Unit,
    onYawChange: (Float) -> Unit,
) {
    val isCurved = pose.projectionMode == LayerProjectionMode.CURVED_CYLINDER

    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f)),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column {
                    Text(
                        text = "Display ${monitorId + 1} Spatial Layer",
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Text(
                        text = if (isCurved) "XrCompositionLayerCylinderKHR" else "XrCompositionLayerQuad",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                FilledTonalButton(
                    onClick = onToggleProjection,
                    modifier = Modifier.testTag("toggle_layer_projection_button"),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Icon(
                        imageVector = if (isCurved) Icons.Outlined.PanoramaHorizontal else Icons.Rounded.CropLandscape,
                        contentDescription = "Switch between flat quad and curved cylinder",
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(6.dp))
                    Text(
                        if (isCurved) stringResource(R.string.layer_mode_cylinder)
                        else stringResource(R.string.layer_mode_quad),
                    )
                }
            }

            SpatialSliderRow(
                label = "Distance (XrPosef Z)",
                valueText = String.format(Locale.US, "%.2f m", pose.distanceMeters),
                value = pose.distanceMeters,
                valueRange = 0.80f..2.40f,
                onValueChange = onDistanceChange,
                testTag = "slider_distance",
            )
            SpatialSliderRow(
                label = "Physical Width (XrExtent2Df)",
                valueText = String.format(Locale.US, "%.2f m × %.2f m", pose.widthMeters, pose.heightMeters),
                value = pose.widthMeters,
                valueRange = 0.75f..2.10f,
                onValueChange = onWidthChange,
                testTag = "slider_width",
            )
            SpatialSliderRow(
                label = "Arc Yaw Angle",
                valueText = String.format(Locale.US, "%+.0f°", pose.yawDegrees),
                value = pose.yawDegrees,
                valueRange = -55f..55f,
                onValueChange = onYawChange,
                testTag = "slider_yaw",
            )
        }
    }
}

@Composable
private fun SpatialSliderRow(
    label: String,
    valueText: String,
    value: Float,
    valueRange: ClosedFloatingPointRange<Float>,
    onValueChange: (Float) -> Unit,
    testTag: String,
) {
    Column {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(text = label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(text = valueText, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
        }
        Slider(
            value = value,
            onValueChange = onValueChange,
            valueRange = valueRange,
            modifier = Modifier.testTag(testTag),
        )
    }
}
