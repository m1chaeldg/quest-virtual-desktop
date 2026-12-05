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
    const val OP_POINTER_EVENT: Byte = 0x10
    const val OP_KEY_EVENT: Byte = 0x11
    const val OP_REQUEST_KEYFRAME: Byte = 0x12
    const val OP_LAYOUT_UPDATE: Byte = 0x13
    const val OP_PING: Byte = 0x20
    const val OP_PONG: Byte = 0x21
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
)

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
}

object ControlWireCodec {
    fun encodeFrame(msg: ControlMessage): ByteArray {
        val body = when (msg) {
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
        }

        return ByteBuffer.allocate(4 + body.size).order(ByteOrder.LITTLE_ENDIAN).apply {
            putInt(body.size)
            put(body)
        }.array()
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

            else -> null
        }
    }

    /**
     * Parses `QUAD_DESK_HELLO|hostname|controlPort|mediaPort|monitorCount|HEVC,AV1[|hostIp]`
     * UDP broadcast beacons.
     */
    fun parseDiscoveryBeacon(payload: ByteArray, length: Int, senderIp: String): DiscoveredHost? {
        if (length <= 0 || length > payload.size) return null
        val text = String(payload, 0, length, Charsets.UTF_8).trim()
        if (!text.startsWith(ProtocolConstants.DISCOVERY_MAGIC)) return null
        val parts = text.split("|")
        val hostname = parts.getOrNull(1)?.takeIf { it.isNotBlank() } ?: "Windows-Host"
        val controlPort = parts.getOrNull(2)?.toIntOrNull() ?: ProtocolConstants.CONTROL_TCP_PORT
        val mediaPort = parts.getOrNull(3)?.toIntOrNull() ?: ProtocolConstants.MEDIA_UDP_PORT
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

        return DiscoveredHost(
            hostname = hostname,
            ipAddress = explicitHostIp ?: senderIp,
            controlPort = controlPort,
            mediaPort = mediaPort,
            monitorCount = monitorCount,
            supportedCodecs = codecs,
            lastSeenEpochMs = System.currentTimeMillis(),
        )
    }
}
