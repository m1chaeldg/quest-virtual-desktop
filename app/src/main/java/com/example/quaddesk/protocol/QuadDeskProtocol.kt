package com.example.quaddesk.protocol

import java.nio.ByteBuffer
import java.nio.ByteOrder

object ProtocolConstants {
    const val DISCOVERY_UDP_PORT = 9940
    const val CONTROL_TCP_PORT = 9941
    const val MEDIA_UDP_PORT = 9942
    const val MTU_SAFE_PAYLOAD_BYTES = 1200
    const val MEDIA_HEADER_BYTES = 20

    const val DISCOVERY_MAGIC = "QUAD_DESK_HELLO"
    const val DISCOVERY_PROBE = "QUAD_DESK_PROBE"
    const val MDNS_SERVICE_TYPE = "_quaddesk._udp.local."

    const val STREAM_TYPE_VIDEO: Int = 0
    const val STREAM_TYPE_AUDIO: Int = 1
    const val AUDIO_MONITOR_ID: Int = 255

    const val FLAG_IDR_KEYFRAME: Int = 1 shl 0
    const val FLAG_END_OF_FRAME: Int = 1 shl 1

    const val PROTOCOL_VERSION: Byte = 1

    // Control TCP opcodes
    const val OP_HANDSHAKE_REQ: Byte = 0x01
    const val OP_HANDSHAKE_RESP: Byte = 0x02
    const val OP_PAIR_CHALLENGE: Byte = 0x03
    const val OP_PAIR_AUTH: Byte = 0x04
    const val OP_PAIR_RESULT: Byte = 0x05
    const val OP_KEY_EXCHANGE: Byte = 0x06
    const val OP_POINTER_EVENT: Byte = 0x10
    const val OP_KEY_EVENT: Byte = 0x11
    const val OP_REQUEST_KEYFRAME: Byte = 0x12
    const val OP_LAYOUT_UPDATE: Byte = 0x13
    const val OP_CLIPBOARD_UPDATE: Byte = 0x14
    const val OP_PING: Byte = 0x20
    const val OP_PONG: Byte = 0x21
    const val OP_ENCRYPTED_FRAME: Byte = 0x7E

    const val MAX_CLIPBOARD_BYTES = 64 * 1024
    const val USB_LOOPBACK_IP = "127.0.0.1"
}

enum class PairStatus(val wireId: Byte) {
    OK(0),
    INVALID_PIN(1),
    INVALID_TOKEN(2),
    LOCKED_OUT(3),
    ;

    companion object {
        fun fromWireId(id: Byte): PairStatus = entries.firstOrNull { it.wireId == id } ?: LOCKED_OUT
    }
}

object PairingCrypto {
    private val PIN_SECRET_PREFIX = "QUADDESK-PIN:".toByteArray(Charsets.UTF_8)

    fun computePinProof(pin: String, nonce: ByteArray, clientId: String): ByteArray {
        val pinBytes = pin.trim().toByteArray(Charsets.UTF_8)
        val key = ByteArray(PIN_SECRET_PREFIX.size + pinBytes.size)
        System.arraycopy(PIN_SECRET_PREFIX, 0, key, 0, PIN_SECRET_PREFIX.size)
        System.arraycopy(pinBytes, 0, key, PIN_SECRET_PREFIX.size, pinBytes.size)
        return hmacSha256(key, nonce + clientId.toByteArray(Charsets.UTF_8))
    }

    fun computeTokenProof(tokenBytes: ByteArray, nonce: ByteArray, clientId: String): ByteArray {
        return hmacSha256(tokenBytes, nonce + clientId.toByteArray(Charsets.UTF_8))
    }

    fun hmacSha256(key: ByteArray, message: ByteArray): ByteArray {
        val mac = javax.crypto.Mac.getInstance("HmacSHA256")
        mac.init(javax.crypto.spec.SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(message)
    }

    fun toHex(bytes: ByteArray): String = buildString(bytes.size * 2) {
        bytes.forEach { b ->
            val v = b.toInt() and 0xFF
            append("0123456789abcdef"[v ushr 4])
            append("0123456789abcdef"[v and 0x0F])
        }
    }

    fun fromHex(hex: String): ByteArray? {
        val clean = hex.trim()
        if (clean.length % 2 != 0 || clean.isEmpty()) return null
        val out = ByteArray(clean.length / 2)
        for (i in out.indices) {
            val hi = clean[i * 2].digitToIntOrNull(16) ?: return null
            val lo = clean[i * 2 + 1].digitToIntOrNull(16) ?: return null
            out[i] = ((hi shl 4) or lo).toByte()
        }
        return out
    }
}

enum class VideoCodec(
    val wireId: Byte,
    val mimeType: String,
    val displayName: String,
) {
    HEVC(0, "video/hevc", "HEVC (H.265)"),
    AV1(1, "video/av01", "AV1"),
    ;

    companion object {
        fun fromWireId(id: Byte): VideoCodec = entries.firstOrNull { it.wireId == id } ?: HEVC
    }
}

/**
 * Exact 20-byte packed little-endian wire representation matching Rust `#[repr(C, packed)]`:
 * - stream_type: u8   (0 = Video, 1 = Audio)
 * - monitor_id:  u8   (0..5 for monitors, 255 for audio)
 * - flags:       u8   (bit 0: IDR keyframe, bit 1: end-of-frame)
 * - reserved:    u8
 * - frame_id:    u32
 * - chunk_idx:   u16
 * - chunk_total: u16
 * - timestamp_us: u64
 */
data class MediaPacketHeader(
    val streamType: Int,
    val monitorId: Int,
    val flags: Int,
    val reserved: Int = 0,
    val frameId: Long,
    val chunkIdx: Int,
    val chunkTotal: Int,
    val timestampUs: Long,
) {
    val isVideo: Boolean get() = streamType == ProtocolConstants.STREAM_TYPE_VIDEO
    val isAudio: Boolean get() = streamType == ProtocolConstants.STREAM_TYPE_AUDIO
    val isIdrKeyframe: Boolean get() = (flags and ProtocolConstants.FLAG_IDR_KEYFRAME) != 0
    val isEndOfFrame: Boolean get() = (flags and ProtocolConstants.FLAG_END_OF_FRAME) != 0

    fun encode(): ByteArray {
        val buf = ByteBuffer.allocate(ProtocolConstants.MEDIA_HEADER_BYTES).order(ByteOrder.LITTLE_ENDIAN)
        buf.put((streamType and 0xFF).toByte())
        buf.put((monitorId and 0xFF).toByte())
        buf.put((flags and 0xFF).toByte())
        buf.put((reserved and 0xFF).toByte())
        buf.putInt((frameId and 0xFFFFFFFFL).toInt())
        buf.putShort((chunkIdx and 0xFFFF).toShort())
        buf.putShort((chunkTotal and 0xFFFF).toShort())
        buf.putLong(timestampUs)
        return buf.array()
    }

    companion object {
        fun decode(data: ByteArray, offset: Int = 0, length: Int = data.size - offset): MediaPacketHeader? {
            if (length < ProtocolConstants.MEDIA_HEADER_BYTES || offset + ProtocolConstants.MEDIA_HEADER_BYTES > data.size) {
                return null
            }
            val buf = ByteBuffer.wrap(data, offset, ProtocolConstants.MEDIA_HEADER_BYTES)
                .order(ByteOrder.LITTLE_ENDIAN)
            val streamType = buf.get().toInt() and 0xFF
            val monitorId = buf.get().toInt() and 0xFF
            val flags = buf.get().toInt() and 0xFF
            val reserved = buf.get().toInt() and 0xFF
            val frameId = buf.int.toLong() and 0xFFFFFFFFL
            val chunkIdx = buf.short.toInt() and 0xFFFF
            val chunkTotal = buf.short.toInt() and 0xFFFF
            val timestampUs = buf.long
            return MediaPacketHeader(
                streamType = streamType,
                monitorId = monitorId,
                flags = flags,
                reserved = reserved,
                frameId = frameId,
                chunkIdx = chunkIdx,
                chunkTotal = chunkTotal,
                timestampUs = timestampUs,
            )
        }
    }
}

data class MonitorDescriptor(
    val monitorId: Int,
    val label: String,
    val width: Int,
    val height: Int,
    val refreshHz: Int,
    val virtualX: Int = 0,
    val virtualY: Int = 0,
    val isPrimary: Boolean = monitorId == 0,
)

enum class LayerProjectionMode {
    FLAT_QUAD,
    CURVED_CYLINDER,
}

data class SpatialMonitorPose(
    val monitorId: Int,
    val distanceMeters: Float = 1.30f,
    val yawDegrees: Float = 0f,
    val widthMeters: Float = 1.20f,
    val heightMeters: Float = 0.675f,
    val projectionMode: LayerProjectionMode = LayerProjectionMode.FLAT_QUAD,
    val enabled: Boolean = true,
)

data class DiscoveredHost(
    val hostname: String,
    val ipAddress: String,
    val controlPort: Int = ProtocolConstants.CONTROL_TCP_PORT,
    val mediaPort: Int = ProtocolConstants.MEDIA_UDP_PORT,
    val monitorCount: Int = 1,
    val supportedCodecs: List<VideoCodec> = listOf(VideoCodec.HEVC),
    val lastSeenEpochMs: Long = System.currentTimeMillis(),
)

data class SavedHostProfile(
    val name: String,
    val ipAddress: String,
    val controlPort: Int = ProtocolConstants.CONTROL_TCP_PORT,
    val mediaPort: Int = ProtocolConstants.MEDIA_UDP_PORT,
    val preferredCodec: VideoCodec = VideoCodec.HEVC,
    val pairingTokenHex: String = "",
    val lastPairedEpochMs: Long = 0L,
) {
    val isPaired: Boolean get() = pairingTokenHex.length == 64
}

sealed interface ControlMessage {
    data class HandshakeRequest(
        val preferredCodec: VideoCodec,
        val clientUdpPort: Int,
        val maxMonitors: Int = 4,
        val audioOpusEnabled: Boolean = true,
    ) : ControlMessage

    data class HandshakeResponse(
        val negotiatedCodec: VideoCodec,
        val audioSampleRateHz: Int,
        val audioChannels: Int,
        val monitors: List<MonitorDescriptor>,
        val initialLayout: List<SpatialMonitorPose> = emptyList(),
    ) : ControlMessage

    data class PointerEvent(
        val monitorId: Int,
        val u: Float,
        val v: Float,
        val buttonsMask: Int,
        val scrollDeltaY: Float = 0f,
    ) : ControlMessage

    data class KeyEvent(
        val keyCode: Int,
        val isDown: Boolean,
        val modifiersMask: Int = 0,
    ) : ControlMessage

    data class RequestKeyframe(
        val monitorId: Int,
    ) : ControlMessage

    data class LayoutUpdate(
        val pose: SpatialMonitorPose,
    ) : ControlMessage

    data class Ping(val clientTimestampUs: Long) : ControlMessage
    data class Pong(val clientTimestampUs: Long, val hostQpcUs: Long) : ControlMessage

    data class PairChallenge(
        val nonce: ByteArray,
        val requiresPin: Boolean,
        val hostId: String,
    ) : ControlMessage

    data class PairAuth(
        val clientId: String,
        val hmacProof: ByteArray,
    ) : ControlMessage

    data class PairResult(
        val status: PairStatus,
        val issuedToken: ByteArray?,
        val message: String,
    ) : ControlMessage

    data class ClipboardUpdate(
        val sequence: Int,
        val text: String,
    ) : ControlMessage
}

object ControlWireCodec {
    fun encodeFrame(msg: ControlMessage): ByteArray {
        val body = encodeBody(msg)
        return ByteBuffer.allocate(4 + body.size).order(ByteOrder.LITTLE_ENDIAN).apply {
            putInt(body.size)
            put(body)
        }.array()
    }

    fun encodeBody(msg: ControlMessage): ByteArray = when (msg) {
            is ControlMessage.HandshakeRequest -> {
                ByteBuffer.allocate(7).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_HANDSHAKE_REQ)
                    put(ProtocolConstants.PROTOCOL_VERSION)
                    put(msg.preferredCodec.wireId)
                    putShort(msg.clientUdpPort.toShort())
                    put(msg.maxMonitors.toByte())
                    put(if (msg.audioOpusEnabled) 1 else 0)
                }.array()
            }

            is ControlMessage.HandshakeResponse -> {
                val layoutSectionBytes = if (msg.initialLayout.isNotEmpty()) {
                    2 + msg.initialLayout.size * 18
                } else {
                    0
                }
                val capacity = 9 + msg.monitors.size * 17 + layoutSectionBytes
                ByteBuffer.allocate(capacity).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_HANDSHAKE_RESP)
                    put(msg.negotiatedCodec.wireId)
                    putInt(msg.audioSampleRateHz)
                    put(msg.audioChannels.toByte())
                    putShort(msg.monitors.size.toShort())
                    msg.monitors.forEach { m ->
                        put(m.monitorId.toByte())
                        putShort(m.width.toShort())
                        putShort(m.height.toShort())
                        putShort(m.refreshHz.toShort())
                        putInt(m.virtualX)
                        putInt(m.virtualY)
                        put(if (m.isPrimary) 1 else 0)
                        put(0)
                    }
                    if (msg.initialLayout.isNotEmpty()) {
                        putShort(msg.initialLayout.size.toShort())
                        msg.initialLayout.forEach { pose ->
                            put(pose.monitorId.toByte())
                            putFloat(pose.distanceMeters)
                            putFloat(pose.yawDegrees)
                            putFloat(pose.widthMeters)
                            putFloat(pose.heightMeters)
                            put(if (pose.projectionMode == LayerProjectionMode.CURVED_CYLINDER) 1 else 0)
                        }
                    }
                }.array()
            }

            is ControlMessage.PointerEvent -> {
                ByteBuffer.allocate(18).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_POINTER_EVENT)
                    put(msg.monitorId.toByte())
                    putFloat(msg.u.coerceIn(0f, 1f))
                    putFloat(msg.v.coerceIn(0f, 1f))
                    putInt(msg.buttonsMask)
                    putFloat(msg.scrollDeltaY)
                }.array()
            }

            is ControlMessage.KeyEvent -> {
                ByteBuffer.allocate(10).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_KEY_EVENT)
                    putInt(msg.keyCode)
                    put(if (msg.isDown) 1 else 0)
                    putInt(msg.modifiersMask)
                }.array()
            }

            is ControlMessage.RequestKeyframe -> {
                byteArrayOf(ProtocolConstants.OP_REQUEST_KEYFRAME, (msg.monitorId and 0xFF).toByte())
            }

            is ControlMessage.LayoutUpdate -> {
                ByteBuffer.allocate(20).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_LAYOUT_UPDATE)
                    put(msg.pose.monitorId.toByte())
                    putFloat(msg.pose.distanceMeters)
                    putFloat(msg.pose.yawDegrees)
                    putFloat(msg.pose.widthMeters)
                    putFloat(msg.pose.heightMeters)
                    put(if (msg.pose.projectionMode == LayerProjectionMode.CURVED_CYLINDER) 1 else 0)
                    put(if (msg.pose.enabled) 1 else 0)
                }.array()
            }

            is ControlMessage.Ping -> {
                ByteBuffer.allocate(9).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_PING)
                    putLong(msg.clientTimestampUs)
                }.array()
            }

            is ControlMessage.Pong -> {
                ByteBuffer.allocate(17).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_PONG)
                    putLong(msg.clientTimestampUs)
                    putLong(msg.hostQpcUs)
                }.array()
            }

            is ControlMessage.PairChallenge -> {
                val idBytes = msg.hostId.toByteArray(Charsets.UTF_8).take(128).toByteArray()
                ByteBuffer.allocate(19 + idBytes.size).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_PAIR_CHALLENGE)
                    put(msg.nonce.copyOf(16))
                    put(if (msg.requiresPin) 1 else 0)
                    put(idBytes.size.toByte())
                    put(idBytes)
                }.array()
            }

            is ControlMessage.PairAuth -> {
                val idBytes = msg.clientId.toByteArray(Charsets.UTF_8).take(128).toByteArray()
                ByteBuffer.allocate(2 + idBytes.size + 32).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_PAIR_AUTH)
                    put(idBytes.size.toByte())
                    put(idBytes)
                    put(msg.hmacProof.copyOf(32))
                }.array()
            }

            is ControlMessage.PairResult -> {
                val tok = msg.issuedToken?.takeIf { it.size == 32 }
                val msgBytes = msg.message.toByteArray(Charsets.UTF_8).take(512).toByteArray()
                ByteBuffer.allocate(5 + (tok?.size ?: 0) + msgBytes.size).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_PAIR_RESULT)
                    put(msg.status.wireId)
                    put((tok?.size ?: 0).toByte())
                    if (tok != null) put(tok)
                    putShort(msgBytes.size.toShort())
                    put(msgBytes)
                }.array()
            }

            is ControlMessage.ClipboardUpdate -> {
                val raw = msg.text.toByteArray(Charsets.UTF_8)
                val safeBytes = if (raw.size <= ProtocolConstants.MAX_CLIPBOARD_BYTES) {
                    raw
                } else {
                    raw.copyOf(ProtocolConstants.MAX_CLIPBOARD_BYTES)
                }
                ByteBuffer.allocate(9 + safeBytes.size).order(ByteOrder.LITTLE_ENDIAN).apply {
                    put(ProtocolConstants.OP_CLIPBOARD_UPDATE)
                    putInt(msg.sequence)
                    putInt(safeBytes.size)
                    put(safeBytes)
                }.array()
            }
        }

    fun decodeBody(body: ByteArray): ControlMessage? {
        if (body.isEmpty()) return null
        val buf = ByteBuffer.wrap(body).order(ByteOrder.LITTLE_ENDIAN)
        return when (buf.get()) {
            ProtocolConstants.OP_HANDSHAKE_RESP -> {
                if (body.size < 9) return null
                val codec = VideoCodec.fromWireId(buf.get())
                val sampleRate = buf.int
                val channels = buf.get().toInt() and 0xFF
                val count = (buf.short.toInt() and 0xFFFF).coerceAtMost(8)
                val monitors = buildList {
                    repeat(count) { idx ->
                        if (buf.remaining() >= 17) {
                            val id = buf.get().toInt() and 0xFF
                            val w = buf.short.toInt() and 0xFFFF
                            val h = buf.short.toInt() and 0xFFFF
                            val hz = buf.short.toInt() and 0xFFFF
                            val vx = buf.int
                            val vy = buf.int
                            val primary = buf.get().toInt() != 0
                            buf.get() // reserved
                            add(
                                MonitorDescriptor(
                                    monitorId = id,
                                    label = "Display ${idx + 1}",
                                    width = w,
                                    height = h,
                                    refreshHz = hz,
                                    virtualX = vx,
                                    virtualY = vy,
                                    isPrimary = primary,
                                ),
                            )
                        }
                    }
                }
                val initialLayout = if (buf.remaining() >= 2) {
                    val layoutCount = (buf.short.toInt() and 0xFFFF).coerceAtMost(8)
                    buildList {
                        repeat(layoutCount) {
                            if (buf.remaining() >= 18) {
                                val monId = buf.get().toInt() and 0xFF
                                val dist = buf.float
                                val yaw = buf.float
                                val widthM = buf.float
                                val heightM = buf.float
                                val curved = buf.get().toInt() != 0
                                add(
                                    SpatialMonitorPose(
                                        monitorId = monId,
                                        distanceMeters = dist,
                                        yawDegrees = yaw,
                                        widthMeters = widthM,
                                        heightMeters = heightM,
                                        projectionMode = if (curved) {
                                            LayerProjectionMode.CURVED_CYLINDER
                                        } else {
                                            LayerProjectionMode.FLAT_QUAD
                                        },
                                    ),
                                )
                            }
                        }
                    }
                } else {
                    emptyList()
                }
                ControlMessage.HandshakeResponse(codec, sampleRate, channels, monitors, initialLayout)
            }

            ProtocolConstants.OP_PONG -> {
                if (body.size < 17) return null
                ControlMessage.Pong(
                    clientTimestampUs = buf.long,
                    hostQpcUs = buf.long,
                )
            }

            ProtocolConstants.OP_PING -> {
                if (body.size < 9) return null
                ControlMessage.Ping(buf.long)
            }

            ProtocolConstants.OP_REQUEST_KEYFRAME -> {
                if (body.size < 2) return null
                ControlMessage.RequestKeyframe(buf.get().toInt() and 0xFF)
            }

            ProtocolConstants.OP_PAIR_CHALLENGE -> {
                if (body.size < 19) return null
                val nonce = ByteArray(16)
                buf.get(nonce)
                val requiresPin = buf.get().toInt() != 0
                val idLen = buf.get().toInt() and 0xFF
                if (buf.remaining() < idLen) return null
                val idBytes = ByteArray(idLen)
                buf.get(idBytes)
                ControlMessage.PairChallenge(
                    nonce = nonce,
                    requiresPin = requiresPin,
                    hostId = String(idBytes, Charsets.UTF_8),
                )
            }

            ProtocolConstants.OP_PAIR_RESULT -> {
                if (body.size < 5) return null
                val status = PairStatus.fromWireId(buf.get())
                val tokLen = buf.get().toInt() and 0xFF
                if (buf.remaining() < tokLen + 2) return null
                val issuedToken = if (tokLen == 32) {
                    ByteArray(32).also { buf.get(it) }
                } else {
                    if (tokLen > 0) buf.position(buf.position() + tokLen)
                    null
                }
                val msgLen = buf.short.toInt() and 0xFFFF
                if (buf.remaining() < msgLen) return null
                val msgBytes = ByteArray(msgLen)
                buf.get(msgBytes)
                ControlMessage.PairResult(
                    status = status,
                    issuedToken = issuedToken,
                    message = String(msgBytes, Charsets.UTF_8),
                )
            }

            ProtocolConstants.OP_CLIPBOARD_UPDATE -> {
                if (body.size < 9) return null
                val seq = buf.int
                val textLen = buf.int
                if (textLen < 0 || textLen > ProtocolConstants.MAX_CLIPBOARD_BYTES || buf.remaining() < textLen) {
                    return null
                }
                val textBytes = ByteArray(textLen)
                buf.get(textBytes)
                ControlMessage.ClipboardUpdate(
                    sequence = seq,
                    text = String(textBytes, Charsets.UTF_8),
                )
            }

            else -> null
        }
    }

    /**
     * Parses `QUAD_DESK_HELLO|hostname|controlPort|mediaPort|monitorCount|HEVC,AV1[|hostIp]`
     * UDP broadcast beacons.
     */
    fun parseDiscoveryBeacon(payload: ByteArray, length: Int, senderIp: String): DiscoveredHost? {
        if (length <= 0 || length > payload.size || length > 512) return null
        val text = String(payload, 0, length, Charsets.UTF_8).trim()
        if (!text.startsWith(ProtocolConstants.DISCOVERY_MAGIC)) return null
        val parts = text.split("|")
        val rawHostname = parts.getOrNull(1)
            ?.filter { !it.isISOControl() }
            ?.trim()
            ?.take(64)
            ?.takeIf { it.isNotBlank() }
            ?: "Windows-Host"

        val controlPortRaw = parts.getOrNull(2)?.trim()
        val controlPort = if (controlPortRaw.isNullOrEmpty()) {
            ProtocolConstants.CONTROL_TCP_PORT
        } else {
            controlPortRaw.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
        }

        val mediaPortRaw = parts.getOrNull(3)?.trim()
        val mediaPort = if (mediaPortRaw.isNullOrEmpty()) {
            ProtocolConstants.MEDIA_UDP_PORT
        } else {
            mediaPortRaw.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
        }

        val monitorCount = (parts.getOrNull(4)?.toIntOrNull() ?: 1).coerceIn(1, 6)
        val codecs = parts.getOrNull(5)
            ?.split(",")
            ?.mapNotNull { token ->
                when (token.trim().uppercase()) {
                    "HEVC", "H265", "H.265" -> VideoCodec.HEVC
                    "AV1", "AV01" -> VideoCodec.AV1
                    else -> null
                }
            }
            ?.ifEmpty { listOf(VideoCodec.HEVC) }
            ?: listOf(VideoCodec.HEVC)

        val explicitHostIp = parts.getOrNull(6)?.trim()?.takeIf { it.isNotBlank() }
        val resolvedIp = if (explicitHostIp != null && isValidUnicastIpv4(explicitHostIp)) {
            explicitHostIp
        } else if (isValidUnicastIpv4(senderIp.trim())) {
            senderIp.trim()
        } else {
            return null
        }

        return DiscoveredHost(
            hostname = rawHostname,
            ipAddress = resolvedIp,
            controlPort = controlPort,
            mediaPort = mediaPort,
            monitorCount = monitorCount,
            supportedCodecs = codecs,
            lastSeenEpochMs = System.currentTimeMillis(),
        )
    }

    private fun isValidUnicastIpv4(ip: String): Boolean {
        val segments = ip.split(".")
        if (segments.size != 4) return false
        val octets = IntArray(4)
        for (i in 0..3) {
            val s = segments[i]
            if (s.isEmpty() || s.length > 3 || !s.all { it.isDigit() }) return false
            val value = s.toIntOrNull() ?: return false
            if (value !in 0..255) return false
            octets[i] = value
        }
        // Reject unspecified (0.x.x.x), multicast (224-239), and reserved/broadcast (240-255)
        if (octets[0] == 0 || octets[0] >= 224) return false
        return true
    }
}
