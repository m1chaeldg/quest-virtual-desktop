package com.example.quaddesk.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Router
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material.icons.outlined.Router
import androidx.compose.material.icons.outlined.SystemUpdateAlt
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import com.example.R
import com.example.quaddesk.network.ConnectionState
import com.example.quaddesk.ui.screens.HardwareDiagnosticsScreen
import com.example.quaddesk.ui.screens.HostsScreen
import com.example.quaddesk.ui.screens.ProtocolSpecScreen
import com.example.quaddesk.ui.screens.SpatialDeskScreen
import com.example.quaddesk.ui.screens.UpdatesBottomSheet
import com.example.quaddesk.update.UpdateCheckState
import com.example.ui.theme.QuadDeskTheme

enum class QuadDeskDestination(
    val route: String,
    val labelRes: Int,
    val selectedIcon: ImageVector,
    val unselectedIcon: ImageVector,
) {
    HOSTS("hosts", R.string.nav_hosts, Icons.Filled.Router, Icons.Outlined.Router),
    DESK("spatial_desk", R.string.nav_desk, Icons.Filled.DesktopWindows, Icons.Outlined.DesktopWindows),
    HARDWARE("hardware", R.string.nav_telemetry, Icons.Filled.Memory, Icons.Outlined.Memory),
    PROTOCOL("protocol", R.string.nav_protocol, Icons.Filled.Code, Icons.Outlined.Code),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuadDeskApp(
    viewModel: QuadDeskViewModel = viewModel(),
) {
    val preferences by viewModel.preferences.collectAsStateWithLifecycle()
    val connectionState by viewModel.connectionState.collectAsStateWithLifecycle()
    val discoveredHosts by viewModel.discoveredHosts.collectAsStateWithLifecycle()
    val isScanningLan by viewModel.isScanningLan.collectAsStateWithLifecycle()
    val localNetwork by viewModel.localNetwork.collectAsStateWithLifecycle()
    val telemetry by viewModel.telemetry.collectAsStateWithLifecycle()
    val activeArcPreset by viewModel.activeArcPreset.collectAsStateWithLifecycle()
    val monitorPoses by viewModel.monitorPoses.collectAsStateWithLifecycle()
    val selectedMonitorId by viewModel.selectedMonitorId.collectAsStateWithLifecycle()
    val pointerOverlay by viewModel.pointerOverlay.collectAsStateWithLifecycle()
    val clipboardSync by viewModel.clipboardSync.collectAsStateWithLifecycle()
    val audioMuted by viewModel.audioMuted.collectAsStateWithLifecycle()
    val statusBanner by viewModel.statusBanner.collectAsStateWithLifecycle()
    val updateCheckState by viewModel.updateCheckState.collectAsStateWithLifecycle()
    var showUpdatesSheet by rememberSaveable { mutableStateOf(false) }

    val snackbarHostState = remember { SnackbarHostState() }
    val navController = rememberNavController()
    val backStackEntry by navController.currentBackStackEntryAsState()
    val currentRoute = backStackEntry?.destination?.route ?: QuadDeskDestination.HOSTS.route

    LaunchedEffect(statusBanner) {
        val message = statusBanner
        if (!message.isNullOrBlank()) {
            snackbarHostState.showSnackbar(message)
            viewModel.clearBanner()
        }
    }

    fun navigateTo(route: String) {
        navController.navigate(route) {
            popUpTo(navController.graph.findStartDestination().id) {
                saveState = true
            }
            launchSingleTop = true
            restoreState = true
        }
    }

    QuadDeskTheme(darkTheme = preferences.darkThemeEnabled) {
        BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
            val useNavigationRail = maxWidth >= 700.dp

            Scaffold(
                modifier = Modifier.fillMaxSize(),
                contentWindowInsets = WindowInsets.safeDrawing,
                snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
                topBar = {
                    TopAppBar(
                        title = {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(
                                    text = stringResource(R.string.app_name),
                                    style = MaterialTheme.typography.titleLarge,
                                )
                                Spacer(modifier = Modifier.width(8.dp))
                                Text(
                                    text = "MR",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                        },
                        actions = {
                            val hasUpdate = updateCheckState is UpdateCheckState.UpdateAvailable
                            IconButton(
                                onClick = { showUpdatesSheet = true },
                                modifier = Modifier.testTag("open_updates_button"),
                            ) {
                                BadgedBox(
                                    badge = {
                                        if (hasUpdate) {
                                            Badge(containerColor = MaterialTheme.colorScheme.primary)
                                        }
                                    },
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.SystemUpdateAlt,
                                        contentDescription = stringResource(R.string.updates_cd_toolbar),
                                        tint = if (hasUpdate) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.onBackground
                                        },
                                        modifier = Modifier.size(22.dp),
                                    )
                                }
                            }
                            IconButton(
                                onClick = { viewModel.toggleDarkTheme() },
                                modifier = Modifier.testTag("toggle_theme_button"),
                            ) {
                                Icon(
                                    imageVector = if (preferences.darkThemeEnabled) {
                                        Icons.Outlined.LightMode
                                    } else {
                                        Icons.Outlined.DarkMode
                                    },
                                    contentDescription = "Switch color theme",
                                    modifier = Modifier.size(22.dp),
                                )
                            }
                        },
                        colors = TopAppBarDefaults.topAppBarColors(
                            containerColor = MaterialTheme.colorScheme.background,
                            titleContentColor = MaterialTheme.colorScheme.onBackground,
                        ),
                    )
                },
                bottomBar = {
                    if (!useNavigationRail) {
                        NavigationBar(
                            containerColor = MaterialTheme.colorScheme.surface,
                        ) {
                            QuadDeskDestination.entries.forEach { dest ->
                                val selected = currentRoute == dest.route
                                NavigationBarItem(
                                    selected = selected,
                                    onClick = { navigateTo(dest.route) },
                                    modifier = Modifier.testTag("nav_${dest.route}"),
                                    icon = {
                                        Icon(
                                            imageVector = if (selected) dest.selectedIcon else dest.unselectedIcon,
                                            contentDescription = stringResource(dest.labelRes),
                                        )
                                    },
                                    label = { Text(stringResource(dest.labelRes)) },
                                )
                            }
                        }
                    }
                },
            ) { innerPadding ->
                Row(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(innerPadding),
                ) {
                    if (useNavigationRail) {
                        NavigationRail(
                            containerColor = MaterialTheme.colorScheme.surface,
                        ) {
                            QuadDeskDestination.entries.forEach { dest ->
                                val selected = currentRoute == dest.route
                                NavigationRailItem(
                                    selected = selected,
                                    onClick = { navigateTo(dest.route) },
                                    modifier = Modifier.testTag("rail_${dest.route}"),
                                    icon = {
                                        Icon(
                                            imageVector = if (selected) dest.selectedIcon else dest.unselectedIcon,
                                            contentDescription = stringResource(dest.labelRes),
                                        )
                                    },
                                    label = { Text(stringResource(dest.labelRes)) },
                                )
                            }
                        }
                    }

                    NavHost(
                        navController = navController,
                        startDestination = QuadDeskDestination.HOSTS.route,
                        modifier = Modifier.weight(1f),
                    ) {
                        composable(QuadDeskDestination.HOSTS.route) {
                            HostsScreen(
                                preferences = preferences,
                                connectionState = connectionState,
                                discoveredHosts = discoveredHosts,
                                isScanningLan = isScanningLan,
                                localNetwork = localNetwork,
                                onConnect = { ip, cPort, mPort, codec ->
                                    viewModel.connectToHost(ip, cPort, mPort, codec)
                                },
                                onConnectUsbC = viewModel::connectViaUsbC,
                                onDisconnect = viewModel::disconnect,
                                onSaveHost = viewModel::saveHostProfile,
                                onDeleteSavedHost = viewModel::deleteHostProfile,
                                onForgetPairing = viewModel::forgetPairingForHost,
                                onToggleScan = viewModel::toggleLanScanning,
                                onProbeLan = viewModel::refreshLanProbe,
                                onOpenSpatialDesk = { navigateTo(QuadDeskDestination.DESK.route) },
                            )
                        }
                        composable(QuadDeskDestination.DESK.route) {
                            SpatialDeskScreen(
                                connectionState = connectionState,
                                preferences = preferences,
                                telemetry = telemetry,
                                activeArcPreset = activeArcPreset,
                                monitorPoses = monitorPoses,
                                selectedMonitorId = selectedMonitorId,
                                pointerOverlay = pointerOverlay,
                                clipboardSync = clipboardSync,
                                audioMuted = audioMuted,
                                onSelectMonitor = viewModel::selectMonitor,
                                onApplyArcPreset = viewModel::applyArcPreset,
                                onUpdateMonitorPose = viewModel::updateMonitorPose,
                                onToggleProjectionMode = viewModel::toggleMonitorProjectionMode,
                                onSurfaceAvailable = viewModel::onMonitorSurfaceAvailable,
                                onSurfaceDestroyed = viewModel::onMonitorSurfaceDestroyed,
                                onPointerEvent = { monId, u, v, buttons, active ->
                                    viewModel.onMonitorPointer(monId, u, v, buttons, active = active)
                                },
                                onSendTextKeys = viewModel::sendTextKeystrokes,
                                onSendSpecialKey = viewModel::sendSpecialKey,
                                onRequestKeyframe = viewModel::requestKeyframe,
                                onSaveLayout = viewModel::saveCurrentHostLayout,
                                onRecenterArc = viewModel::recenterArc,
                                onResetLayout = viewModel::resetCurrentHostLayout,
                                onPushClipboard = viewModel::pushClipboardToHost,
                                onToggleAudioMute = viewModel::toggleAudioMute,
                                onTogglePassthroughGrid = viewModel::togglePassthroughGrid,
                                onToggleTelemetryHud = viewModel::toggleTelemetryHud,
                            )
                        }
                        composable(QuadDeskDestination.HARDWARE.route) {
                            HardwareDiagnosticsScreen(
                                profile = viewModel.hardwareProfile,
                                localNetwork = localNetwork,
                                telemetry = telemetry,
                                pairedHostCount = preferences.savedHosts.count { it.isPaired },
                                onCopyCommand = viewModel::copyCommandToClipboard,
                            )
                        }
                        composable(QuadDeskDestination.PROTOCOL.route) {
                            ProtocolSpecScreen(
                                onFeedbackMessage = viewModel::showMessage,
                            )
                        }
                    }
                }
            }

            val awaitingPin = connectionState as? ConnectionState.AwaitingPin
            if (awaitingPin != null) {
                PinPairingDialog(
                    state = awaitingPin,
                    onSubmitPin = viewModel::submitPairingPin,
                    onCancel = viewModel::disconnect,
                )
            }

            if (showUpdatesSheet) {
                UpdatesBottomSheet(
                    preferences = preferences,
                    updateState = updateCheckState,
                    onSelectChannel = viewModel::selectUpdateChannel,
                    onToggleAutoCheck = viewModel::toggleAutoCheckUpdates,
                    onSaveAndCheck = viewModel::saveUpdateConfigAndCheck,
                    onCheckNow = viewModel::checkForUpdatesNow,
                    onFeedbackMessage = viewModel::showMessage,
                    onDismiss = { showUpdatesSheet = false },
                )
            }
        }
    }
}

@Composable
private fun PinPairingDialog(
    state: ConnectionState.AwaitingPin,
    onSubmitPin: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var pinText by rememberSaveable(state.hostIp) { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onCancel,
        icon = {
            Icon(
                imageVector = Icons.Outlined.Lock,
                contentDescription = "PIN authentication required",
                tint = MaterialTheme.colorScheme.primary,
            )
        },
        title = {
            Text(
                text = stringResource(R.string.pin_dialog_title),
                style = MaterialTheme.typography.titleLarge,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text = "${state.hostId} (${state.hostIp}:${state.controlPort})",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = stringResource(R.string.pin_dialog_subtitle),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = pinText,
                    onValueChange = { input ->
                        pinText = input.filter { it.isDigit() }.take(6)
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("pairing_pin_input"),
                    label = { Text(stringResource(R.string.pin_input_label)) },
                    placeholder = { Text("482910") },
                    singleLine = true,
                    enabled = !state.isVerifying,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                    textStyle = MaterialTheme.typography.headlineSmall,
                )
                if (!state.errorMessage.isNullOrBlank()) {
                    Text(
                        text = state.errorMessage,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onSubmitPin(pinText) },
                enabled = pinText.length == 6 && !state.isVerifying,
                modifier = Modifier.testTag("verify_pin_button"),
            ) {
                if (state.isVerifying) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                }
                Text(stringResource(R.string.action_verify_pin))
            }
        },
        dismissButton = {
            OutlinedButton(
                onClick = onCancel,
                modifier = Modifier.testTag("cancel_pin_button"),
            ) {
                Text(stringResource(R.string.action_cancel_pairing))
            }
        },
    )
}
