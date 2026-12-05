package com.example.quaddesk

import com.example.quaddesk.protocol.ControlMessage
import com.example.quaddesk.protocol.ControlWireCodec
import com.example.quaddesk.protocol.MediaPacketHeader
import com.example.quaddesk.protocol.MonitorDescriptor
import com.example.quaddesk.protocol.MonitorFrameReassembler
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.ReassemblyOutcome
import com.example.quaddesk.protocol.VideoCodec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class QuadDeskProtocolTest {

    @Test
    fun mediaPacketHeader_encodesExact20BytePackedLayout() {
        val header = MediaPacketHeader(
            streamType = ProtocolConstants.STREAM_TYPE_VIDEO,
            monitorId = 2,
            flags = ProtocolConstants.FLAG_IDR_KEYFRAME or ProtocolConstants.FLAG_END_OF_FRAME,
            reserved = 0,
            frameId = 42_000L,
            chunkIdx = 3,
            chunkTotal = 5,
            timestampUs = 987_654_321_000L,
        )
        val encoded = header.encode()
        assertEquals(20, encoded.size)

        val decoded = MediaPacketHeader.decode(encoded)
        assertNotNull(decoded)
        assertEquals(header, decoded)
        assertTrue(decoded!!.isVideo)
        assertTrue(decoded.isIdrKeyframe)
        assertTrue(decoded.isEndOfFrame)
    }

    @Test
    fun discoveryBeacon_parsesHostMetadata() {
        val beacon = "QUAD_DESK_HELLO|WORKSTATION-PC|9941|9942|3|HEVC,AV1".toByteArray()
        val parsed = ControlWireCodec.parseDiscoveryBeacon(beacon, beacon.size, "192.168.1.50")
        assertNotNull(parsed)
        assertEquals("WORKSTATION-PC", parsed!!.hostname)
        assertEquals("192.168.1.50", parsed.ipAddress)
        assertEquals(9941, parsed.controlPort)
        assertEquals(9942, parsed.mediaPort)
        assertEquals(3, parsed.monitorCount)
        assertEquals(listOf(VideoCodec.HEVC, VideoCodec.AV1), parsed.supportedCodecs)

        val beaconWithIp =
            "QUAD_DESK_HELLO|WIN11-STUDIO|9941|9942|4|HEVC,AV1|192.168.1.42".toByteArray()
        val parsedWithIp =
            ControlWireCodec.parseDiscoveryBeacon(beaconWithIp, beaconWithIp.size, "10.0.0.1")
        assertNotNull(parsedWithIp)
        assertEquals("192.168.1.42", parsedWithIp!!.ipAddress)
        assertEquals(4, parsedWithIp.monitorCount)
    }

    @Test
    fun handshakeResponse_roundTripsMonitorsAndInitialLayout() {
        val original = ControlMessage.HandshakeResponse(
            negotiatedCodec = VideoCodec.AV1,
            audioSampleRateHz = 48_000,
            audioChannels = 2,
            monitors = listOf(
                MonitorDescriptor(0, "Display 1", 2560, 1440, 60, 0, 0, true),
                MonitorDescriptor(1, "Display 2", 1920, 1080, 60, 2560, 0, false),
            ),
            initialLayout = listOf(
                com.example.quaddesk.protocol.SpatialMonitorPose(
                    monitorId = 0,
                    distanceMeters = 1.30f,
                    yawDegrees = -22f,
                    widthMeters = 1.20f,
                    heightMeters = 0.675f,
                ),
                com.example.quaddesk.protocol.SpatialMonitorPose(
                    monitorId = 1,
                    distanceMeters = 1.30f,
                    yawDegrees = 22f,
                    widthMeters = 1.20f,
                    heightMeters = 0.675f,
                ),
            ),
        )
        val frame = ControlWireCodec.encodeFrame(original)
        val bodyLen = ByteBuffer.wrap(frame, 0, 4).order(ByteOrder.LITTLE_ENDIAN).int
        assertEquals(frame.size - 4, bodyLen)
        val decoded = ControlWireCodec.decodeBody(frame.copyOfRange(4, frame.size)) as? ControlMessage.HandshakeResponse
        assertNotNull(decoded)
        assertEquals(VideoCodec.AV1, decoded!!.negotiatedCodec)
        assertEquals(48_000, decoded.audioSampleRateHz)
        assertEquals(2, decoded.monitors.size)
        assertEquals(2560, decoded.monitors[0].width)
        assertEquals(1920, decoded.monitors[1].width)
        assertEquals(2, decoded.initialLayout.size)
        assertEquals(-22f, decoded.initialLayout[0].yawDegrees, 0.001f)
        assertEquals(22f, decoded.initialLayout[1].yawDegrees, 0.001f)
    }

    @Test
    fun frameReassembler_assemblesOutOfOrderChunksAndTriggersIdrOnLoss() {
        val reassembler = MonitorFrameReassembler(monitorId = 0)
        val chunk1Header = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 10L, 1, 2, 1000L)
        val chunk0Header = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 10L, 0, 2, 1000L)

        val pkt1 = chunk1Header.encode() + byteArrayOf(4, 5, 6)
        val pkt0 = chunk0Header.encode() + byteArrayOf(1, 2, 3)

        val first = reassembler.pushChunk(chunk1Header, pkt1, 20, 3)
        assertTrue(first is ReassemblyOutcome.Pending)

        val second = reassembler.pushChunk(chunk0Header, pkt0, 20, 3)
        assertTrue(second is ReassemblyOutcome.Complete)
        val complete = second as ReassemblyOutcome.Complete
        assertArrayEquals(byteArrayOf(1, 2, 3, 4, 5, 6), complete.frame.payload)

        // Skip frame 11 and receive non-IDR frame 12 -> should trigger IDR keyframe request
        val skippedHeader = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_END_OF_FRAME, 0, 12L, 0, 1, 2000L)
        val skippedPkt = skippedHeader.encode() + byteArrayOf(9, 9)
        val lossOutcome = reassembler.pushChunk(skippedHeader, skippedPkt, 20, 2)
        assertTrue(lossOutcome is ReassemblyOutcome.DroppedAndNeedsIdr)
    }
}
