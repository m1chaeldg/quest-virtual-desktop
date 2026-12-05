package com.example.quaddesk.network

import android.content.Context
import android.net.wifi.WifiManager
import com.example.quaddesk.protocol.ControlWireCodec
import com.example.quaddesk.protocol.DiscoveredHost
import com.example.quaddesk.protocol.ProtocolConstants
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

data class LocalNetworkInfo(
    val ipv4Address: String,
    val interfaceName: String,
    val isWifiUp: Boolean,
)

/**
 * Listens on UDP port 9940 for `QUAD_DESK_HELLO` LAN broadcasts from `host-windows` daemons
 * and sends active `QUAD_DESK_PROBE` broadcasts when requested.
 */
class HostDiscoveryClient(
    private val context: Context,
    private val scope: CoroutineScope,
) {
    private val _discoveredHosts = MutableStateFlow<List<DiscoveredHost>>(emptyList())
    val discoveredHosts: StateFlow<List<DiscoveredHost>> = _discoveredHosts.asStateFlow()

    private val _isScanning = MutableStateFlow(false)
    val isScanning: StateFlow<Boolean> = _isScanning.asStateFlow()

    private val _localNetwork = MutableStateFlow(queryLocalNetworkInfo())
    val localNetwork: StateFlow<LocalNetworkInfo> = _localNetwork.asStateFlow()

    private var scanJob: Job? = null
    private var pruneJob: Job? = null
    private var multicastLock: WifiManager.MulticastLock? = null

    fun startScanning() {
        if (scanJob?.isActive == true) return
        _isScanning.value = true
        _localNetwork.value = queryLocalNetworkInfo()

        acquireMulticastLock()

        scanJob = scope.launch(Dispatchers.IO) {
            var socket: DatagramSocket? = null
            try {
                socket = DatagramSocket(null).apply {
                    reuseAddress = true
                    broadcast = true
                    soTimeout = 1000
                    bind(InetSocketAddress(ProtocolConstants.DISCOVERY_UDP_PORT))
                }
                sendProbePacket(socket)
                val buffer = ByteArray(1024)
                while (isActive) {
                    try {
                        val packet = DatagramPacket(buffer, buffer.size)
                        socket.receive(packet)
                        val senderIp = packet.address?.hostAddress ?: continue
                        val host = ControlWireCodec.parseDiscoveryBeacon(
                            payload = packet.data,
                            length = packet.length,
                            senderIp = senderIp,
                        )
                        if (host != null) {
                            upsertHost(host)
                        }
                    } catch (_: SocketTimeoutException) {
                        // Expected poll timeout so coroutine checks cancellation cleanly
                    }
                }
            } catch (_: Exception) {
                // Socket bind may fail if another app holds port 9940; keep UI responsive
            } finally {
                socket?.close()
                _isScanning.value = false
                releaseMulticastLock()
            }
        }

        pruneJob = scope.launch(Dispatchers.Default) {
            while (isActive) {
                delay(4000)
                val cutoff = System.currentTimeMillis() - 15_000L
                _discoveredHosts.value = _discoveredHosts.value.filter { it.lastSeenEpochMs >= cutoff }
            }
        }
    }

    fun triggerProbe() {
        _localNetwork.value = queryLocalNetworkInfo()
        scope.launch(Dispatchers.IO) {
            runCatching {
                DatagramSocket().use { sock ->
                    sock.broadcast = true
                    sendProbePacket(sock)
                }
            }
        }
    }

    fun stopScanning() {
        scanJob?.cancel()
        pruneJob?.cancel()
        scanJob = null
        pruneJob = null
        _isScanning.value = false
        releaseMulticastLock()
    }

    private fun sendProbePacket(socket: DatagramSocket) {
        runCatching {
            val probeBytes = ProtocolConstants.DISCOVERY_PROBE.toByteArray(Charsets.UTF_8)
            val broadcastAddr = InetAddress.getByName("255.255.255.255")
            val packet = DatagramPacket(
                probeBytes,
                probeBytes.size,
                broadcastAddr,
                ProtocolConstants.DISCOVERY_UDP_PORT,
            )
            socket.send(packet)
        }
    }

    private fun upsertHost(host: DiscoveredHost) {
        val current = _discoveredHosts.value.toMutableList()
        val existingIdx = current.indexOfFirst { it.ipAddress == host.ipAddress }
        if (existingIdx >= 0) {
            current[existingIdx] = host
        } else {
            if (current.size >= MAX_DISCOVERED_HOSTS) {
                val oldestIdx = current.indices.minByOrNull { current[it].lastSeenEpochMs }
                if (oldestIdx != null) {
                    current.removeAt(oldestIdx)
                }
            }
            current.add(host)
        }
        _discoveredHosts.value = current.sortedBy { it.hostname.lowercase() }
    }

    companion object {
        private const val MAX_DISCOVERED_HOSTS = 32
    }

    private fun acquireMulticastLock() {
        runCatching {
            val wifiManager = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            if (multicastLock == null && wifiManager != null) {
                multicastLock = wifiManager.createMulticastLock("QuadDeskDiscoveryLock").apply {
                    setReferenceCounted(false)
                }
            }
            if (multicastLock?.isHeld == false) {
                multicastLock?.acquire()
            }
        }
    }

    private fun releaseMulticastLock() {
        runCatching {
            if (multicastLock?.isHeld == true) {
                multicastLock?.release()
            }
        }
    }

    private fun queryLocalNetworkInfo(): LocalNetworkInfo {
        return runCatching {
            val interfaces = NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
            for (iface in interfaces) {
                if (!iface.isUp || iface.isLoopback) continue
                val ipv4 = iface.inetAddresses.toList()
                    .filterIsInstance<Inet4Address>()
                    .firstOrNull { !it.isLoopbackAddress }
                if (ipv4 != null) {
                    return LocalNetworkInfo(
                        ipv4Address = ipv4.hostAddress ?: "0.0.0.0",
                        interfaceName = iface.name,
                        isWifiUp = true,
                    )
                }
            }
            LocalNetworkInfo("Unavailable", "none", false)
        }.getOrDefault(LocalNetworkInfo("Unavailable", "none", false))
    }
}
