package com.example.quaddesk.network

import com.example.quaddesk.protocol.ControlMessage
import com.example.quaddesk.protocol.ControlWireCodec
import com.example.quaddesk.protocol.MediaPacketHeader
import com.example.quaddesk.protocol.MonitorDescriptor
import com.example.quaddesk.protocol.MonitorFrameReassembler
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.ReassembledFrame
import com.example.quaddesk.protocol.ReassemblyOutcome
import com.example.quaddesk.protocol.SpatialMonitorPose
import com.example.quaddesk.protocol.VideoCodec
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

sealed interface ConnectionState {
    data object Disconnected : ConnectionState
    data class Connecting(val hostIp: String, val controlPort: Int) : ConnectionState
    data class Connected(
        val hostIp: String,
        val controlPort: Int,
        val mediaPort: Int,
        val negotiatedCodec: VideoCodec,
        val monitors: List<MonitorDescriptor>,
    ) : ConnectionState
    data class Error(val hostIp: String, val message: String) : ConnectionState
}

data class MonitorTelemetry(
    val monitorId: Int,
    val fps: Float = 0f,
    val bitrateMbps: Float = 0f,
    val packetsReceived: Long = 0L,
    val framesDecoded: Long = 0L,
    val framesDropped: Long = 0L,
    val idrRequestsSent: Long = 0L,
    val lastQpcTimestampUs: Long = 0L,
)

data class SessionTelemetry(
    val rttMs: Float = 0f,
    val aggregateMbps: Float = 0f,
    val totalUdpPackets: Long = 0L,
    val audioPacketsReceived: Long = 0L,
    val audioDriftMs: Float = 0f,
    val perMonitor: Map<Int, MonitorTelemetry> = emptyMap(),
)

/**
 * Manages the live TCP control channel (port 9941) and UDP media stream receiver (port 9942)
 * per the QuadDesk wire protocol.
 */
class QuadDeskSessionClient(
    private val scope: CoroutineScope,
    private val onVideoFrame: (ReassembledFrame) -> Unit,
    private val onAudioPacket: (timestampUs: Long, opusBytes: ByteArray) -> Unit,
) {
    private val _connectionState = MutableStateFlow<ConnectionState>(ConnectionState.Disconnected)
    val connectionState: StateFlow<ConnectionState> = _connectionState.asStateFlow()

    private val _telemetry = MutableStateFlow(SessionTelemetry())
    val telemetry: StateFlow<SessionTelemetry> = _telemetry.asStateFlow()

    private var sessionJob: Job? = null
    private var outboundQueue = Channel<ControlMessage>(capacity = 128)
    private val reassemblers = ConcurrentHashMap<Int, MonitorFrameReassembler>()

    private val monitorBytesWindow = ConcurrentHashMap<Int, AtomicLong>()
    private val monitorFramesWindow = ConcurrentHashMap<Int, AtomicLong>()
    private val monitorIdrCounts = ConcurrentHashMap<Int, AtomicLong>()
    private val monitorLastQpc = ConcurrentHashMap<Int, AtomicLong>()
    private val totalUdpPackets = AtomicLong(0L)
    private val audioPacketsCount = AtomicLong(0L)
    @Volatile private var latestRttMs: Float = 0f
    @Volatile private var latestAudioDriftMs: Float = 0f

    fun connect(
        hostIp: String,
        controlPort: Int = ProtocolConstants.CONTROL_TCP_PORT,
        mediaPort: Int = ProtocolConstants.MEDIA_UDP_PORT,
        preferredCodec: VideoCodec = VideoCodec.HEVC,
    ) {
        disconnect()
        val cleanIp = hostIp.trim()
        if (cleanIp.isEmpty()) {
            _connectionState.value = ConnectionState.Error("", "Enter a valid host IPv4 address.")
            return
        }

        _connectionState.value = ConnectionState.Connecting(cleanIp, controlPort)
        outboundQueue = Channel(capacity = 128)
        resetCounters()

        sessionJob = scope.launch(Dispatchers.IO) {
            var tcpSocket: Socket? = null
            var udpSocket: DatagramSocket? = null
            try {
                // Bind UDP media receiver first so we know our local media receive port
                udpSocket = DatagramSocket(null).apply {
                    reuseAddress = true
                    receiveBufferSize = 4 * 1024 * 1024
                    soTimeout = 500
                    bind(InetSocketAddress(mediaPort))
                }

                tcpSocket = Socket().apply {
                    tcpNoDelay = true
                    soTimeout = 5000
                    connect(InetSocketAddress(cleanIp, controlPort), 4000)
                }

                val dataOut = DataOutputStream(tcpSocket.getOutputStream())
                val dataIn = DataInputStream(tcpSocket.getInputStream())

                // Send HandshakeRequest
                val req = ControlMessage.HandshakeRequest(
                    preferredCodec = preferredCodec,
                    clientUdpPort = udpSocket.localPort,
                    maxMonitors = 4,
                    audioOpusEnabled = true,
                )
                dataOut.write(ControlWireCodec.encodeFrame(req))
                dataOut.flush()

                // Read HandshakeResponse (or fall back to default monitor 0 if host streams raw)
                val handshakeResp = readControlFrame(dataIn) as? ControlMessage.HandshakeResponse
                val negotiatedCodec = handshakeResp?.negotiatedCodec ?: preferredCodec
                val monitors = handshakeResp?.monitors?.ifEmpty { defaultFallbackMonitors() }
                    ?: defaultFallbackMonitors()

                tcpSocket.soTimeout = 0 // Blocking reads inside reader coroutine

                _connectionState.value = ConnectionState.Connected(
                    hostIp = cleanIp,
                    controlPort = controlPort,
                    mediaPort = udpSocket.localPort,
                    negotiatedCodec = negotiatedCodec,
                    monitors = monitors,
                )

                val udpJob = launch(Dispatchers.IO) { runUdpMediaLoop(udpSocket) }
                val writerJob = launch(Dispatchers.IO) { runTcpWriterLoop(dataOut) }
                val pingJob = launch(Dispatchers.IO) { runPingLoop() }
                val statsJob = launch(Dispatchers.Default) { runTelemetryLoop(monitors) }

                // TCP control reader loop
                while (isActive) {
                    val msg = readControlFrame(dataIn) ?: break
                    handleInboundControlMessage(msg)
                }

                udpJob.cancel()
                writerJob.cancel()
                pingJob.cancel()
                statsJob.cancel()

                if (isActive) {
                    _connectionState.value = ConnectionState.Disconnected
                }
            } catch (e: Exception) {
                if (isActive) {
                    val reason = e.localizedMessage?.takeIf { it.isNotBlank() }
                        ?: "Could not reach $cleanIp:$controlPort"
                    _connectionState.value = ConnectionState.Error(cleanIp, reason)
                }
            } finally {
                runCatching { tcpSocket?.close() }
                runCatching { udpSocket?.close() }
            }
        }
    }

    fun disconnect() {
        sessionJob?.cancel()
        sessionJob = null
        outboundQueue.close()
        reassemblers.values.forEach { it.reset() }
        reassemblers.clear()
        _connectionState.value = ConnectionState.Disconnected
        _telemetry.value = SessionTelemetry()
    }

    fun sendPointerEvent(monitorId: Int, u: Float, v: Float, buttonsMask: Int, scrollDeltaY: Float = 0f) {
        if (_connectionState.value !is ConnectionState.Connected) return
        outboundQueue.trySend(
            ControlMessage.PointerEvent(
                monitorId = monitorId,
                u = u.coerceIn(0f, 1f),
                v = v.coerceIn(0f, 1f),
                buttonsMask = buttonsMask,
                scrollDeltaY = scrollDeltaY,
            ),
        )
    }

    fun sendKeyEvent(keyCode: Int, isDown: Boolean, modifiersMask: Int = 0) {
        if (_connectionState.value !is ConnectionState.Connected) return
        outboundQueue.trySend(ControlMessage.KeyEvent(keyCode, isDown, modifiersMask))
    }

    fun requestKeyframe(monitorId: Int) {
        monitorIdrCounts.getOrPut(monitorId) { AtomicLong(0L) }.incrementAndGet()
        if (_connectionState.value !is ConnectionState.Connected) return
        outboundQueue.trySend(ControlMessage.RequestKeyframe(monitorId))
    }

    fun sendLayoutUpdate(pose: SpatialMonitorPose) {
        if (_connectionState.value !is ConnectionState.Connected) return
        outboundQueue.trySend(ControlMessage.LayoutUpdate(pose))
    }

    fun updateAudioDriftMs(driftMs: Float) {
        latestAudioDriftMs = driftMs
    }

    private fun readControlFrame(dataIn: DataInputStream): ControlMessage? {
        val lenBytes = ByteArray(4)
        dataIn.readFully(lenBytes)
        val length = ByteBuffer.wrap(lenBytes).order(ByteOrder.LITTLE_ENDIAN).int
        if (length <= 0 || length > 65_536) return null
        val body = ByteArray(length)
        dataIn.readFully(body)
        return ControlWireCodec.decodeBody(body)
    }

    private fun handleInboundControlMessage(msg: ControlMessage) {
        when (msg) {
            is ControlMessage.Pong -> {
                val nowUs = System.nanoTime() / 1000L
                val rttUs = (nowUs - msg.clientTimestampUs).coerceAtLeast(0L)
                latestRttMs = rttUs / 1000f
            }

            is ControlMessage.HandshakeResponse -> {
                val current = _connectionState.value as? ConnectionState.Connected ?: return
                _connectionState.value = current.copy(
                    negotiatedCodec = msg.negotiatedCodec,
                    monitors = msg.monitors.ifEmpty { current.monitors },
                )
            }

            else -> Unit
        }
    }

    private suspend fun runTcpWriterLoop(dataOut: DataOutputStream) {
        for (msg in outboundQueue) {
            val frame = ControlWireCodec.encodeFrame(msg)
            dataOut.write(frame)
            dataOut.flush()
        }
    }

    private suspend fun runPingLoop() {
        while (true) {
            delay(1000)
            val nowUs = System.nanoTime() / 1000L
            outboundQueue.trySend(ControlMessage.Ping(nowUs))
        }
    }

    private fun runUdpMediaLoop(udpSocket: DatagramSocket) {
        val buffer = ByteArray(2048)
        while (!udpSocket.isClosed) {
            try {
                val packet = DatagramPacket(buffer, buffer.size)
                udpSocket.receive(packet)
                totalUdpPackets.incrementAndGet()

                val header = MediaPacketHeader.decode(packet.data, 0, packet.length) ?: continue
                val payloadLen = packet.length - ProtocolConstants.MEDIA_HEADER_BYTES
                if (payloadLen <= 0) continue

                if (header.isAudio || header.monitorId == ProtocolConstants.AUDIO_MONITOR_ID) {
                    audioPacketsCount.incrementAndGet()
                    val opus = packet.data.copyOfRange(
                        ProtocolConstants.MEDIA_HEADER_BYTES,
                        ProtocolConstants.MEDIA_HEADER_BYTES + payloadLen,
                    )
                    onAudioPacket(header.timestampUs, opus)
                } else if (header.isVideo) {
                    val monId = header.monitorId
                    monitorBytesWindow.getOrPut(monId) { AtomicLong(0L) }.addAndGet(payloadLen.toLong())
                    val reassembler = reassemblers.getOrPut(monId) { MonitorFrameReassembler(monId) }
                    when (val outcome = reassembler.pushChunk(header, packet.data, ProtocolConstants.MEDIA_HEADER_BYTES, payloadLen)) {
                        is ReassemblyOutcome.Complete -> {
                            monitorFramesWindow.getOrPut(monId) { AtomicLong(0L) }.incrementAndGet()
                            monitorLastQpc.getOrPut(monId) { AtomicLong(0L) }.set(outcome.frame.timestampUs)
                            onVideoFrame(outcome.frame)
                        }

                        is ReassemblyOutcome.DroppedAndNeedsIdr -> {
                            requestKeyframe(monId)
                        }

                        ReassemblyOutcome.Pending -> Unit
                    }
                }
            } catch (_: SocketTimeoutException) {
                // Keep loop responsive for cancellation
            } catch (_: Exception) {
                if (udpSocket.isClosed) break
            }
        }
    }

    private suspend fun runTelemetryLoop(monitors: List<MonitorDescriptor>) {
        while (true) {
            delay(1000)
            var aggMbps = 0f
            val perMonitor = buildMap {
                val allIds = (monitors.map { it.monitorId } + reassemblers.keys).distinct().sorted()
                for (monId in allIds) {
                    val bytesInSec = monitorBytesWindow[monId]?.getAndSet(0L) ?: 0L
                    val framesInSec = monitorFramesWindow[monId]?.getAndSet(0L) ?: 0L
                    val mbps = (bytesInSec * 8f) / 1_000_000f
                    aggMbps += mbps
                    val reassembler = reassemblers[monId]
                    put(
                        monId,
                        MonitorTelemetry(
                            monitorId = monId,
                            fps = framesInSec.toFloat(),
                            bitrateMbps = mbps,
                            packetsReceived = reassembler?.packetsReceived ?: 0L,
                            framesDecoded = reassembler?.framesCompleted ?: 0L,
                            framesDropped = reassembler?.framesDropped ?: 0L,
                            idrRequestsSent = monitorIdrCounts[monId]?.get() ?: 0L,
                            lastQpcTimestampUs = monitorLastQpc[monId]?.get() ?: 0L,
                        ),
                    )
                }
            }

            _telemetry.value = SessionTelemetry(
                rttMs = latestRttMs,
                aggregateMbps = aggMbps,
                totalUdpPackets = totalUdpPackets.get(),
                audioPacketsReceived = audioPacketsCount.get(),
                audioDriftMs = latestAudioDriftMs,
                perMonitor = perMonitor,
            )
        }
    }

    private fun resetCounters() {
        reassemblers.clear()
        monitorBytesWindow.clear()
        monitorFramesWindow.clear()
        monitorIdrCounts.clear()
        monitorLastQpc.clear()
        totalUdpPackets.set(0L)
        audioPacketsCount.set(0L)
        latestRttMs = 0f
        latestAudioDriftMs = 0f
    }

    private fun defaultFallbackMonitors(): List<MonitorDescriptor> = listOf(
        MonitorDescriptor(0, "Display 1", 1920, 1080, 60, 0, 0, true),
    )
}
