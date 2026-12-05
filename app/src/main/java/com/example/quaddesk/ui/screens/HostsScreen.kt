package com.example.quaddesk.ui.screens

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.BookmarkAdd
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.Lan
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Radar
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Usb
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.CastConnected
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.example.R
import com.example.quaddesk.data.QuadDeskUserPreferences
import com.example.quaddesk.network.ConnectionState
import com.example.quaddesk.network.LocalNetworkInfo
import com.example.quaddesk.protocol.DiscoveredHost
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.SavedHostProfile
import com.example.quaddesk.protocol.VideoCodec

@Composable
fun HostsScreen(
    preferences: QuadDeskUserPreferences,
    connectionState: ConnectionState,
    discoveredHosts: List<DiscoveredHost>,
    isScanningLan: Boolean,
    localNetwork: LocalNetworkInfo,
    onConnect: (ip: String, controlPort: Int, mediaPort: Int, codec: VideoCodec) -> Unit,
    onConnectUsbC: () -> Unit,
    onDisconnect: () -> Unit,
    onSaveHost: (name: String, ip: String, controlPort: Int, mediaPort: Int, codec: VideoCodec) -> Unit,
    onDeleteSavedHost: (ip: String) -> Unit,
    onForgetPairing: (ip: String) -> Unit,
    onToggleScan: () -> Unit,
    onProbeLan: () -> Unit,
    onOpenSpatialDesk: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var hostIpInput by rememberSaveable { mutableStateOf(preferences.lastHostIp) }
    var hostLabelInput by rememberSaveable { mutableStateOf("") }
    var controlPortInput by rememberSaveable { mutableStateOf(preferences.controlPort.toString()) }
    var mediaPortInput by rememberSaveable { mutableStateOf(preferences.mediaPort.toString()) }
    var selectedCodec by rememberSaveable { mutableStateOf(preferences.preferredCodec) }

    LaunchedEffect(preferences.lastHostIp) {
        if (hostIpInput.isBlank() && preferences.lastHostIp.isNotBlank()) {
            hostIpInput = preferences.lastHostIp
        }
    }

    Box(
        modifier = modifier.fillMaxSize(),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .widthIn(max = 760.dp),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            item(key = "hero_banner") {
                SpatialHeroCard(
                    connectionState = connectionState,
                    localNetwork = localNetwork,
                    onDisconnect = onDisconnect,
                    onOpenSpatialDesk = onOpenSpatialDesk,
                )
            }

            item(key = "lan_discovery_header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "LAN Discovery",
                            style = MaterialTheme.typography.titleLarge,
                        )
                        Text(
                            text = if (isScanningLan) {
                                stringResource(R.string.scan_lan_active)
                            } else {
                                stringResource(R.string.scan_lan_paused)
                            },
                            style = MaterialTheme.typography.labelMedium,
                            color = if (isScanningLan) {
                                MaterialTheme.colorScheme.secondary
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = onProbeLan,
                            modifier = Modifier.testTag("lan_probe_button"),
                            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Refresh,
                                contentDescription = "Broadcast LAN probe",
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            Text("Probe")
                        }
                        FilterChip(
                            selected = isScanningLan,
                            onClick = onToggleScan,
                            modifier = Modifier.testTag("lan_scan_toggle"),
                            label = { Text(if (isScanningLan) "Live" else "Paused") },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.Radar,
                                    contentDescription = "Toggle LAN scanner",
                                    modifier = Modifier.size(16.dp),
                                )
                            },
                        )
                    }
                }
            }

            if (discoveredHosts.isEmpty()) {
                item(key = "empty_discovered") {
                    EmptyDiscoveryCard()
                }
            } else {
                items(discoveredHosts, key = { "disc_${it.ipAddress}" }) { host ->
                    val isPaired = preferences.savedHosts.any { it.ipAddress == host.ipAddress && it.isPaired }
                    DiscoveredHostCard(
                        host = host,
                        isPaired = isPaired,
                        isConnectedToThis = (connectionState as? ConnectionState.Connected)?.hostIp == host.ipAddress,
                        onConnect = {
                            hostIpInput = host.ipAddress
                            controlPortInput = host.controlPort.toString()
                            mediaPortInput = host.mediaPort.toString()
                            val preferred = if (selectedCodec in host.supportedCodecs) {
                                selectedCodec
                            } else {
                                host.supportedCodecs.firstOrNull() ?: VideoCodec.HEVC
                            }
                            onConnect(host.ipAddress, host.controlPort, host.mediaPort, preferred)
                        },
                    )
                }
            }

            item(key = "usbc_quick_connect") {
                UsbCQuickConnectCard(
                    isConnecting = connectionState is ConnectionState.Connecting,
                    onConnectUsbC = onConnectUsbC,
                )
            }

            item(key = "manual_connect_card") {
                ManualConnectCard(
                    hostIp = hostIpInput,
                    onHostIpChange = { hostIpInput = it },
                    hostLabel = hostLabelInput,
                    onHostLabelChange = { hostLabelInput = it },
                    controlPort = controlPortInput,
                    onControlPortChange = { controlPortInput = it.filter { ch -> ch.isDigit() } },
                    mediaPort = mediaPortInput,
                    onMediaPortChange = { mediaPortInput = it.filter { ch -> ch.isDigit() } },
                    selectedCodec = selectedCodec,
                    onCodecSelected = { selectedCodec = it },
                    connectionState = connectionState,
                    onConnect = {
                        val cPort = controlPortInput.toIntOrNull() ?: ProtocolConstants.CONTROL_TCP_PORT
                        val mPort = mediaPortInput.toIntOrNull() ?: ProtocolConstants.MEDIA_UDP_PORT
                        onConnect(hostIpInput, cPort, mPort, selectedCodec)
                    },
                    onSaveProfile = {
                        val cPort = controlPortInput.toIntOrNull() ?: ProtocolConstants.CONTROL_TCP_PORT
                        val mPort = mediaPortInput.toIntOrNull() ?: ProtocolConstants.MEDIA_UDP_PORT
                        onSaveHost(hostLabelInput, hostIpInput, cPort, mPort, selectedCodec)
                    },
                )
            }

            if (preferences.savedHosts.isNotEmpty()) {
                item(key = "saved_hosts_title") {
                    Text(
                        text = "Saved Windows Hosts",
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                items(preferences.savedHosts, key = { "saved_${it.ipAddress}" }) { saved ->
                    SavedHostCard(
                        profile = saved,
                        hasSavedLayout = preferences.savedHostLayouts.containsKey(saved.ipAddress),
                        onConnect = {
                            hostIpInput = saved.ipAddress
                            controlPortInput = saved.controlPort.toString()
                            mediaPortInput = saved.mediaPort.toString()
                            selectedCodec = saved.preferredCodec
                            onConnect(saved.ipAddress, saved.controlPort, saved.mediaPort, saved.preferredCodec)
                        },
                        onForgetPairing = { onForgetPairing(saved.ipAddress) },
                        onDelete = { onDeleteSavedHost(saved.ipAddress) },
                    )
                }
            }
        }
    }
}

@Composable
private fun SpatialHeroCard(
    connectionState: ConnectionState,
    localNetwork: LocalNetworkInfo,
    onDisconnect: () -> Unit,
    onOpenSpatialDesk: () -> Unit,
) {
    val isConnected = connectionState is ConnectionState.Connected
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        border = BorderStroke(
            width = 1.dp,
            color = if (isConnected) {
                MaterialTheme.colorScheme.secondary.copy(alpha = 0.7f)
            } else {
                MaterialTheme.colorScheme.outline
            },
        ),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(210.dp),
        ) {
            Image(
                painter = painterResource(id = R.drawable.img_spatial_desk_hero_1796475717817),
                contentDescription = "QuadDesk mixed-reality triple virtual monitor workspace",
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.verticalGradient(
                            colors = listOf(
                                Color(0x66090D12),
                                Color(0xCC090D12),
                                Color(0xF5090D12),
                            ),
                        ),
                    ),
            )

            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(16.dp),
                verticalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    StatusBadgePill(connectionState = connectionState)
                    Surface(
                        shape = RoundedCornerShape(50),
                        color = Color(0xB3101620),
                        border = BorderStroke(1.dp, Color(0xFF263447)),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Wifi,
                                contentDescription = "Device local IP",
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = localNetwork.ipv4Address,
                                style = MaterialTheme.typography.labelMedium,
                                color = Color(0xFFF1F5F9),
                            )
                        }
                    }
                }

                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.hero_title),
                        style = MaterialTheme.typography.headlineSmall,
                        color = Color(0xFFF8FAFC),
                    )
                    Text(
                        text = stringResource(R.string.hero_subtitle),
                        style = MaterialTheme.typography.bodySmall,
                        color = Color(0xFFCBD5E1),
                    )
                    AnimatedVisibility(visible = isConnected) {
                        val connected = connectionState as? ConnectionState.Connected
                        Row(
                            modifier = Modifier.padding(top = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Button(
                                onClick = onOpenSpatialDesk,
                                modifier = Modifier.testTag("open_spatial_desk_cta"),
                                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.CastConnected,
                                    contentDescription = "Open active spatial desk",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text("Open Desk (${connected?.monitors?.size ?: 1})")
                            }
                            OutlinedButton(
                                onClick = onDisconnect,
                                modifier = Modifier.testTag("hero_disconnect_button"),
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.error),
                                colors = ButtonDefaults.outlinedButtonColors(
                                    contentColor = MaterialTheme.colorScheme.error,
                                ),
                                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.LinkOff,
                                    contentDescription = "Disconnect stream",
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text(stringResource(R.string.action_disconnect))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusBadgePill(connectionState: ConnectionState) {
    val (label, dotColor) = when (connectionState) {
        is ConnectionState.Connected -> {
            val mode = if (connectionState.isUsbTunnel) "USB-C" else "LIVE"
            "$mode • ${connectionState.hostIp}" to MaterialTheme.colorScheme.secondary
        }
        is ConnectionState.AwaitingPin -> "ENTER 6-DIGIT PIN" to MaterialTheme.colorScheme.tertiary
        is ConnectionState.Connecting -> "CONNECTING" to MaterialTheme.colorScheme.tertiary
        is ConnectionState.Error -> "OFFLINE • RETRY" to MaterialTheme.colorScheme.error
        ConnectionState.Disconnected -> "STANDBY" to MaterialTheme.colorScheme.primary
    }
    Surface(
        shape = RoundedCornerShape(50),
        color = Color(0xCC0B1220),
        border = BorderStroke(1.dp, dotColor.copy(alpha = 0.6f)),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = Color(0xFFF8FAFC),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun EmptyDiscoveryCard() {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
        ),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.primaryContainer),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Lan,
                    contentDescription = "LAN host discovery listening",
                    tint = MaterialTheme.colorScheme.primary,
                )
            }
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = stringResource(R.string.empty_discovered_title),
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    text = stringResource(R.string.empty_discovered_body),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun DiscoveredHostCard(
    host: DiscoveredHost,
    isPaired: Boolean,
    isConnectedToThis: Boolean,
    onConnect: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        border = BorderStroke(
            1.dp,
            if (isConnectedToThis) MaterialTheme.colorScheme.secondary else MaterialTheme.colorScheme.outline,
        ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.secondaryContainer),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.DesktopWindows,
                    contentDescription = "Discovered Windows host",
                    tint = MaterialTheme.colorScheme.secondary,
                )
            }
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = host.hostname,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    PairingTrustBadge(isPaired = isPaired)
                }
                Text(
                    text = "${host.ipAddress}:${host.controlPort} • ${host.monitorCount} Display(s)",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = host.supportedCodecs.joinToString(" / ") { it.displayName },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            Button(
                onClick = onConnect,
                modifier = Modifier.testTag("connect_discovered_${host.ipAddress}"),
            ) {
                Text(if (isConnectedToThis) "Active" else if (isPaired) "Connect" else "Pair")
            }
        }
    }
}

@Composable
private fun UsbCQuickConnectCard(
    isConnecting: Boolean,
    onConnectUsbC: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.primaryContainer),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Usb,
                    contentDescription = "USB-C wired tunnel mode",
                    tint = MaterialTheme.colorScheme.primary,
                )
            }
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = stringResource(R.string.usbc_card_title),
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    text = stringResource(R.string.usbc_card_body),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            OutlinedButton(
                onClick = onConnectUsbC,
                enabled = !isConnecting,
                modifier = Modifier.testTag("connect_usbc_button"),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
            ) {
                Text(stringResource(R.string.action_connect_usbc))
            }
        }
    }
}

@Composable
private fun PairingTrustBadge(isPaired: Boolean) {
    val badgeColor = if (isPaired) {
        MaterialTheme.colorScheme.secondary
    } else {
        MaterialTheme.colorScheme.tertiary
    }
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = badgeColor.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, badgeColor.copy(alpha = 0.5f)),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = if (isPaired) Icons.Outlined.VerifiedUser else Icons.Outlined.Lock,
                contentDescription = if (isPaired) "Paired host" else "PIN required",
                tint = badgeColor,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = stringResource(if (isPaired) R.string.badge_paired else R.string.badge_pin_required),
                style = MaterialTheme.typography.labelSmall,
                color = badgeColor,
            )
        }
    }
}

@Composable
private fun ManualConnectCard(
    hostIp: String,
    onHostIpChange: (String) -> Unit,
    hostLabel: String,
    onHostLabelChange: (String) -> Unit,
    controlPort: String,
    onControlPortChange: (String) -> Unit,
    mediaPort: String,
    onMediaPortChange: (String) -> Unit,
    selectedCodec: VideoCodec,
    onCodecSelected: (VideoCodec) -> Unit,
    connectionState: ConnectionState,
    onConnect: () -> Unit,
    onSaveProfile: () -> Unit,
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
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Bolt,
                    contentDescription = "Direct connection",
                    tint = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = stringResource(R.string.manual_connect_title),
                    style = MaterialTheme.typography.titleLarge,
                )
            }

            OutlinedTextField(
                value = hostIp,
                onValueChange = onHostIpChange,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("host_ip_input"),
                label = { Text(stringResource(R.string.host_ip_label)) },
                placeholder = { Text("192.168.1.42") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedTextField(
                    value = controlPort,
                    onValueChange = onControlPortChange,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("control_port_input"),
                    label = { Text(stringResource(R.string.control_port_label)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                )
                OutlinedTextField(
                    value = mediaPort,
                    onValueChange = onMediaPortChange,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("media_port_input"),
                    label = { Text(stringResource(R.string.media_port_label)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                )
            }

            OutlinedTextField(
                value = hostLabel,
                onValueChange = onHostLabelChange,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("host_label_input"),
                label = { Text("Profile Label (optional)") },
                placeholder = { Text("Workstation RTX 4090") },
                singleLine = true,
            )

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = stringResource(R.string.preferred_codec_label),
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    VideoCodec.entries.forEach { codec ->
                        FilterChip(
                            selected = selectedCodec == codec,
                            onClick = { onCodecSelected(codec) },
                            modifier = Modifier.testTag("codec_chip_${codec.name.lowercase()}"),
                            label = { Text(codec.displayName) },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = MaterialTheme.colorScheme.primaryContainer,
                                selectedLabelColor = MaterialTheme.colorScheme.onPrimaryContainer,
                            ),
                        )
                    }
                }
            }

            if (connectionState is ConnectionState.Error) {
                Text(
                    text = connectionState.message,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .background(MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.45f))
                        .border(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.5f), RoundedCornerShape(10.dp))
                        .padding(10.dp),
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Button(
                    onClick = onConnect,
                    enabled = hostIp.isNotBlank() && connectionState !is ConnectionState.Connecting,
                    modifier = Modifier
                        .weight(1f)
                        .height(48.dp)
                        .testTag("connect_stream_button"),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PlayArrow,
                        contentDescription = "Connect stream",
                        modifier = Modifier.size(20.dp),
                    )
                    Spacer(modifier = Modifier.width(6.dp))
                    Text(
                        text = if (connectionState is ConnectionState.Connecting) {
                            "Connecting…"
                        } else {
                            stringResource(R.string.action_connect)
                        },
                    )
                }
                OutlinedButton(
                    onClick = onSaveProfile,
                    enabled = hostIp.isNotBlank(),
                    modifier = Modifier
                        .height(48.dp)
                        .testTag("save_host_button"),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.BookmarkAdd,
                        contentDescription = "Save host profile",
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(6.dp))
                    Text(stringResource(R.string.action_save_host))
                }
            }
        }
    }
}

@Composable
private fun SavedHostCard(
    profile: SavedHostProfile,
    hasSavedLayout: Boolean,
    onConnect: () -> Unit,
    onForgetPairing: () -> Unit,
    onDelete: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = profile.name,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    PairingTrustBadge(isPaired = profile.isPaired)
                }
                Text(
                    text = buildString {
                        append("${profile.ipAddress} • ${profile.preferredCodec.displayName}")
                        if (hasSavedLayout) append(" • Saved Arc")
                    },
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            OutlinedButton(
                onClick = onConnect,
                modifier = Modifier.testTag("connect_saved_${profile.ipAddress}"),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            ) {
                Text(if (profile.isPaired) "Connect" else "Pair")
            }
            if (profile.isPaired) {
                IconButton(
                    onClick = onForgetPairing,
                    modifier = Modifier.testTag("forget_pair_${profile.ipAddress}"),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.LinkOff,
                        contentDescription = "Forget saved pairing token for ${profile.name}",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            IconButton(
                onClick = onDelete,
                modifier = Modifier.testTag("delete_saved_${profile.ipAddress}"),
            ) {
                Icon(
                    imageVector = Icons.Outlined.DeleteOutline,
                    contentDescription = "Delete saved host ${profile.name}",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
