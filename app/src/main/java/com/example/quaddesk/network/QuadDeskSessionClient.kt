package com.example.quaddesk.network

import com.example.quaddesk.protocol.ControlMessage
import com.example.quaddesk.protocol.ControlWireCodec
import com.example.quaddesk.protocol.MediaPacketHeader
import com.example.quaddesk.protocol.MonitorDescriptor
import com.example.quaddesk.protocol.MonitorFrameReassembler
import com.example.quaddesk.protocol.PairStatus
import com.example.quaddesk.protocol.PairingCrypto
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.ReassembledFrame
import com.example.quaddesk.protocol.ReassemblyOutcome
import com.example.quaddesk.protocol.SessionCipher
import com.example.quaddesk.protocol.SessionCrypto
import com.example.quaddesk.protocol.SpatialMonitorPose
import com.example.quaddesk.protocol.VideoCodec
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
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
    data class AwaitingPin(
        val hostIp: String,
        val hostId: String,
        val controlPort: Int,
        val isVerifying: Boolean = false,
        val errorMessage: String? = null,
    ) : ConnectionState

    data class Connected(
        val hostIp: String,
        val hostId: String,
        val controlPort: Int,
        val mediaPort: Int,
        val negotiatedCodec: VideoCodec,
        val monitors: List<MonitorDescriptor>,
        val isAuthenticated: Boolean = true,
        val isUsbTunnel: Boolean = false,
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
 * Manages the encrypted TCP control channel (port 9941) with ephemeral P-256 ECDH + AES-256-GCM,
 * HMAC-SHA256 PIN/token pairing, bidirectional clipboard sync, and encrypted UDP media receiver (port 9942).
 */
class QuadDeskSessionClient(
    private val scope: CoroutineScope,
    private val onVideoFrame: (ReassembledFrame) -> Unit,
    private val onAudioPacket: (timestampUs: Long, opusBytes: ByteArray) -> Unit,
    private val onClipboardReceived: (text: String) -> Unit = {},
    private val onPairingTokenIssued: (hostIp: String, hostId: String, tokenHex: String) -> Unit = { _, _, _ -> },
) {
    private val _connectionState = MutableStateFlow<ConnectionState>(ConnectionState.Disconnected)
    val connectionState: StateFlow<ConnectionState> = _connectionState.asStateFlow()

    private val _telemetry = MutableStateFlow(SessionTelemetry())
    val telemetry: StateFlow<SessionTelemetry> = _telemetry.asStateFlow()

    private var sessionJob: Job? = null
    private var outboundQueue = Channel<ControlMessage>(capacity = 128)
    private var pinInputChannel = Channel<String>(capacity = 4)
    private val reassemblers = ConcurrentHashMap<Int, MonitorFrameReassembler>()
    private val clipboardSeq = AtomicInteger(1)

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
        clientId: String = "android-quaddesk",
        savedPairingTokenHex: String? = null,
    ) {
        disconnect()
        val cleanIp = hostIp.trim()
        if (cleanIp.isEmpty()) {
            _connectionState.value = ConnectionState.Error("", "Enter a valid host IPv4 address.")
            return
        }
        if (controlPort !in 1..65535 || mediaPort !in 1..65535) {
            _connectionState.value = ConnectionState.Error(cleanIp, "Control and media ports must be between 1 and 65535.")
            return
        }

        _connectionState.value = ConnectionState.Connecting(cleanIp, controlPort)
        outboundQueue = Channel(capacity = 128)
        pinInputChannel = Channel(capacity = 4)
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
                    soTimeout = 10_000
                    connect(InetSocketAddress(cleanIp, controlPort), 4000)
                }

                val dataOut = DataOutputStream(tcpSocket.getOutputStream())
                val dataIn = DataInputStream(tcpSocket.getInputStream())

                // 1. Ephemeral P-256 ECDH key exchange + HKDF-SHA256 AES-256-GCM session derivation
                val clientKeys = SessionCrypto.generateEphemeralKeyPair()
                dataOut.write(SessionCrypto.encodeKeyExchangeFrame(clientKeys.publicKeySec1, clientKeys.salt))
                dataOut.flush()

                val hostKexBody = readRawFrameBody(dataIn)
                    ?: throw IllegalStateException("Host closed connection during encryption key exchange")
                val hostKex = SessionCrypto.decodeKeyExchangeBody(hostKexBody)
                    ?: throw IllegalStateException("Host sent an invalid encryption key exchange frame")
                val sessionCipher = SessionCrypto.deriveClientSession(clientKeys, hostKex)

                // 2. Send encrypted HandshakeRequest
                val req = ControlMessage.HandshakeRequest(
                    preferredCodec = preferredCodec,
                    clientUdpPort = udpSocket.localPort,
                    maxMonitors = 4,
                    audioOpusEnabled = true,
                )
                writeEncryptedControlFrame(dataOut, sessionCipher, req)

                // 3. Negotiate HMAC-SHA256 PIN/token pairing over the encrypted channel before HandshakeResponse
                var authenticated = false
                var resolvedHostId = cleanIp
                var handshakeResp: ControlMessage.HandshakeResponse? = null
                var triedSavedToken = false

                while (isActive && handshakeResp == null) {
                    val inbound = readEncryptedControlFrame(dataIn, sessionCipher)
                        ?: throw IllegalStateException("Host closed connection during handshake")

                    when (inbound) {
                        is ControlMessage.PairChallenge -> {
                            resolvedHostId = inbound.hostId.ifBlank { cleanIp }
                            val savedTokenBytes = savedPairingTokenHex
                                ?.takeIf { !triedSavedToken }
                                ?.let { PairingCrypto.fromHex(it) }
                                ?.takeIf { it.size == 32 }

                            if (savedTokenBytes != null) {
                                triedSavedToken = true
                                val proof = PairingCrypto.computeTokenProof(
                                    savedTokenBytes,
                                    inbound.nonce,
                                    clientId,
                                )
                                writeEncryptedControlFrame(
                                    dataOut,
                                    sessionCipher,
                                    ControlMessage.PairAuth(clientId, proof),
                                )
                            } else {
                                // Interactive 6-digit PIN loop until host accepts or locks out
                                var lastError: String? = null
                                var paired = false
                                while (isActive && !paired) {
                                    _connectionState.value = ConnectionState.AwaitingPin(
                                        hostIp = cleanIp,
                                        hostId = resolvedHostId,
                                        controlPort = controlPort,
                                        isVerifying = false,
                                        errorMessage = lastError,
                                    )
                                    val pin = pinInputChannel.receive()
                                    _connectionState.value = ConnectionState.AwaitingPin(
                                        hostIp = cleanIp,
                                        hostId = resolvedHostId,
                                        controlPort = controlPort,
                                        isVerifying = true,
                                        errorMessage = null,
                                    )
                                    val proof = PairingCrypto.computePinProof(
                                        pin = pin,
                                        nonce = inbound.nonce,
                                        clientId = clientId,
                                    )
                                    writeEncryptedControlFrame(
                                        dataOut,
                                        sessionCipher,
                                        ControlMessage.PairAuth(clientId, proof),
                                    )

                                    val resultMsg = readEncryptedControlFrame(dataIn, sessionCipher) as? ControlMessage.PairResult
                                        ?: throw IllegalStateException("Host closed connection during PIN verification")
                                    when (resultMsg.status) {
                                        PairStatus.OK -> {
                                            authenticated = true
                                            paired = true
                                            resultMsg.issuedToken?.let { tok ->
                                                onPairingTokenIssued(
                                                    cleanIp,
                                                    resolvedHostId,
                                                    PairingCrypto.toHex(tok),
                                                )
                                            }
                                        }

                                        PairStatus.LOCKED_OUT -> {
                                            throw IllegalStateException(
                                                resultMsg.message.ifBlank { "Too many failed PIN attempts." },
                                            )
                                        }

                                        PairStatus.INVALID_PIN, PairStatus.INVALID_TOKEN -> {
                                            lastError = resultMsg.message.ifBlank {
                                                "Incorrect 6-digit PIN. Check the Windows 11 host console."
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        is ControlMessage.PairResult -> {
                            if (inbound.status == PairStatus.OK) {
                                authenticated = true
                                inbound.issuedToken?.let { tok ->
                                    onPairingTokenIssued(
                                        cleanIp,
                                        resolvedHostId,
                                        PairingCrypto.toHex(tok),
                                    )
                                }
                            } else {
                                // Saved token was stale or revoked -> reconnect cleanly without token
                                throw IllegalStateException(
                                    "Saved pairing expired on $resolvedHostId. Reconnect to enter the 6-digit PIN.",
                                )
                            }
                        }

                        is ControlMessage.HandshakeResponse -> {
                            handshakeResp = inbound
                        }

                        else -> Unit
                    }
                }

                val negotiatedCodec = handshakeResp?.negotiatedCodec ?: preferredCodec
                val monitors = handshakeResp?.monitors?.ifEmpty { defaultFallbackMonitors() }
                    ?: defaultFallbackMonitors()

                tcpSocket.soTimeout = 0 // Blocking reads inside reader coroutine

                _connectionState.value = ConnectionState.Connected(
                    hostIp = cleanIp,
                    hostId = resolvedHostId,
                    controlPort = controlPort,
                    mediaPort = udpSocket.localPort,
                    negotiatedCodec = negotiatedCodec,
                    monitors = monitors,
                    isAuthenticated = authenticated,
                    isUsbTunnel = cleanIp == ProtocolConstants.USB_LOOPBACK_IP,
                )

                val expectedHostAddress = tcpSocket.inetAddress
                val udpJob = launch(Dispatchers.IO) {
                    runUdpMediaLoop(udpSocket, expectedHostAddress, sessionCipher)
                }
                val writerJob = launch(Dispatchers.IO) { runTcpWriterLoop(dataOut, sessionCipher) }
                val pingJob = launch(Dispatchers.IO) { runPingLoop() }
                val statsJob = launch(Dispatchers.Default) { runTelemetryLoop(monitors) }

                // Encrypted TCP control reader loop
                while (isActive) {
                    val msg = readEncryptedControlFrame(dataIn, sessionCipher) ?: break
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

    fun submitPairingPin(pin: String) {
        pinInputChannel.trySend(pin.trim())
    }

    fun disconnect() {
        sessionJob?.cancel()
        sessionJob = null
        outboundQueue.close()
        pinInputChannel.close()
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

    fun sendClipboardUpdate(text: String) {
        if (_connectionState.value !is ConnectionState.Connected) return
        if (text.isEmpty()) return
        val seq = clipboardSeq.getAndIncrement()
        outboundQueue.trySend(ControlMessage.ClipboardUpdate(seq, text))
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

    private fun readRawFrameBody(dataIn: DataInputStream): ByteArray? {
        val lenBytes = ByteArray(4)
        dataIn.readFully(lenBytes)
        val length = ByteBuffer.wrap(lenBytes).order(ByteOrder.LITTLE_ENDIAN).int
        if (length <= 0 || length > 98_304) return null
        val body = ByteArray(length)
        dataIn.readFully(body)
        return body
    }

    private fun writeEncryptedControlFrame(
        dataOut: DataOutputStream,
        cipher: SessionCipher,
        msg: ControlMessage,
    ) {
        val frame = cipher.encryptControlFrame(ControlWireCodec.encodeBody(msg))
        dataOut.write(frame)
        dataOut.flush()
    }

    private fun readEncryptedControlFrame(
        dataIn: DataInputStream,
        cipher: SessionCipher,
    ): ControlMessage? {
        val rawBody = readRawFrameBody(dataIn) ?: return null
        val plainBody = cipher.decryptControlBody(rawBody)
            ?: throw SecurityException("Rejected unencrypted, tampered, or replayed control frame")
        return ControlWireCodec.decodeBody(plainBody)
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

            is ControlMessage.ClipboardUpdate -> {
                if (msg.text.isNotEmpty()) {
                    onClipboardReceived(msg.text)
                }
            }

            else -> Unit
        }
    }

    private suspend fun runTcpWriterLoop(dataOut: DataOutputStream, cipher: SessionCipher) {
        for (msg in outboundQueue) {
            writeEncryptedControlFrame(dataOut, cipher, msg)
        }
    }

    private suspend fun runPingLoop() {
        while (true) {
            delay(1000)
            val nowUs = System.nanoTime() / 1000L
            outboundQueue.trySend(ControlMessage.Ping(nowUs))
        }
    }

    private fun runUdpMediaLoop(
        udpSocket: DatagramSocket,
        expectedHostAddress: InetAddress?,
        sessionCipher: SessionCipher,
    ) {
        val buffer = ByteArray(2048)
        while (!udpSocket.isClosed) {
            try {
                val packet = DatagramPacket(buffer, buffer.size)
                udpSocket.receive(packet)
                if (expectedHostAddress != null && packet.address != expectedHostAddress) {
                    continue
                }
                // Strictly require authenticated AES-256-GCM "QDE1" encryption + anti-replay
                val plain = sessionCipher.decryptMediaDatagram(packet.data, packet.length) ?: continue
                totalUdpPackets.incrementAndGet()

                val header = MediaPacketHeader.decode(plain, 0, plain.size) ?: continue
                val payloadLen = plain.size - ProtocolConstants.MEDIA_HEADER_BYTES
                if (payloadLen <= 0) continue

                if (header.isAudio || header.monitorId == ProtocolConstants.AUDIO_MONITOR_ID) {
                    audioPacketsCount.incrementAndGet()
                    val opus = plain.copyOfRange(
                        ProtocolConstants.MEDIA_HEADER_BYTES,
                        ProtocolConstants.MEDIA_HEADER_BYTES + payloadLen,
                    )
                    onAudioPacket(header.timestampUs, opus)
                } else if (header.isVideo) {
                    val monId = header.monitorId
                    if (monId !in 0 until MAX_TRACKED_MONITORS) continue
                    monitorBytesWindow.getOrPut(monId) { AtomicLong(0L) }.addAndGet(payloadLen.toLong())
                    val reassembler = reassemblers.getOrPut(monId) { MonitorFrameReassembler(monId) }
                    when (val outcome = reassembler.pushChunk(header, plain, ProtocolConstants.MEDIA_HEADER_BYTES, payloadLen)) {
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

    companion object {
        private const val MAX_TRACKED_MONITORS = 8
    }
}
