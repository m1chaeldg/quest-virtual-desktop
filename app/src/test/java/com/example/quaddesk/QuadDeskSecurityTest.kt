package com.example.quaddesk

import com.example.quaddesk.protocol.ControlWireCodec
import com.example.quaddesk.protocol.MediaPacketHeader
import com.example.quaddesk.protocol.MonitorFrameReassembler
import com.example.quaddesk.protocol.PairingCrypto
import com.example.quaddesk.protocol.ProtocolConstants
import com.example.quaddesk.protocol.ReassemblyOutcome
import com.example.quaddesk.update.GitHubReleaseUpdater
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Security verification tests covering network input validation, memory exhaustion defenses,
 * trusted URL enforcement, and pairing cryptographic invariants.
 */
class QuadDeskSecurityTest {

    @Test
    fun frameReassembler_rejectsOversizedChunkTotalAndMismatchedChunks() {
        val reassembler = MonitorFrameReassembler(monitorId = 0)

        // Attempt to trigger large allocation with chunkTotal = 65535
        val hugeHeader = MediaPacketHeader(
            streamType = ProtocolConstants.STREAM_TYPE_VIDEO,
            monitorId = 0,
            flags = ProtocolConstants.FLAG_IDR_KEYFRAME,
            reserved = 0,
            frameId = 100L,
            chunkIdx = 0,
            chunkTotal = 65535,
            timestampUs = 1000L,
        )
        val hugePkt = hugeHeader.encode() + byteArrayOf(1, 2, 3, 4)
        val hugeResult = reassembler.pushChunk(hugeHeader, hugePkt, 20, 4)
        assertTrue(hugeResult is ReassemblyOutcome.Pending)
        assertEquals(0L, reassembler.framesCompleted)

        // Start a legitimate 2-chunk frame, then inject a forged chunk with mismatched chunkTotal
        val chunk0 = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 101L, 0, 2, 2000L)
        val pkt0 = chunk0.encode() + byteArrayOf(10, 20)
        assertTrue(reassembler.pushChunk(chunk0, pkt0, 20, 2) is ReassemblyOutcome.Pending)

        val forgedChunk = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 101L, 3, 4, 2000L)
        val forgedPkt = forgedChunk.encode() + byteArrayOf(99, 99)
        assertTrue(reassembler.pushChunk(forgedChunk, forgedPkt, 20, 2) is ReassemblyOutcome.Pending)

        // Legitimate chunk 1 should still complete the frame cleanly
        val chunk1 = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 101L, 1, 2, 2000L)
        val pkt1 = chunk1.encode() + byteArrayOf(30, 40)
        val completed = reassembler.pushChunk(chunk1, pkt1, 20, 2)
        assertTrue(completed is ReassemblyOutcome.Complete)
        assertArrayEquals(byteArrayOf(10, 20, 30, 40), (completed as ReassemblyOutcome.Complete).frame.payload)
    }

    @Test
    fun frameReassembler_rejectsOutOfBoundsPayloadSlice() {
        val reassembler = MonitorFrameReassembler(monitorId = 0)
        val hdr = MediaPacketHeader(0, 0, ProtocolConstants.FLAG_IDR_KEYFRAME, 0, 200L, 0, 1, 3000L)
        val shortBuf = hdr.encode() + byteArrayOf(1, 2)
        // Claims payloadLength = 100 when only 2 bytes exist after offset 20
        val outcome = reassembler.pushChunk(hdr, shortBuf, 20, 100)
        assertTrue(outcome is ReassemblyOutcome.Pending)
        assertEquals(0L, reassembler.framesCompleted)
    }

    @Test
    fun discoveryBeacon_rejectsInvalidPortsAndSpoofedNonIpValues() {
        // Out-of-range TCP control port
        val badPort = "QUAD_DESK_HELLO|HOST|99999|9942|2|HEVC".toByteArray()
        assertNull(ControlWireCodec.parseDiscoveryBeacon(badPort, badPort.size, "192.168.1.10"))

        // Negative or zero UDP port
        val zeroPort = "QUAD_DESK_HELLO|HOST|9941|0|2|HEVC".toByteArray()
        assertNull(ControlWireCodec.parseDiscoveryBeacon(zeroPort, zeroPort.size, "192.168.1.10"))

        // Malicious explicit IP (hostname / multicast / injection) falls back to validated senderIp
        val badExplicit = "QUAD_DESK_HELLO|HOST|9941|9942|2|HEVC|evil.example.com".toByteArray()
        val parsedFallback = ControlWireCodec.parseDiscoveryBeacon(badExplicit, badExplicit.size, "192.168.1.25")
        assertNotNull(parsedFallback)
        assertEquals("192.168.1.25", parsedFallback!!.ipAddress)

        // Multicast address in explicit IP rejected in favor of senderIp
        val multicastExplicit = "QUAD_DESK_HELLO|HOST|9941|9942|2|HEVC|239.255.0.1".toByteArray()
        val parsedMulticast = ControlWireCodec.parseDiscoveryBeacon(multicastExplicit, multicastExplicit.size, "192.168.1.26")
        assertNotNull(parsedMulticast)
        assertEquals("192.168.1.26", parsedMulticast!!.ipAddress)

        // Control characters in hostname stripped and length capped
        val longName = "A".repeat(120) + "\n\r\u0007"
        val longBeacon = "QUAD_DESK_HELLO|$longName|9941|9942|2|HEVC".toByteArray()
        val parsedLong = ControlWireCodec.parseDiscoveryBeacon(longBeacon, longBeacon.size, "192.168.1.30")
        assertNotNull(parsedLong)
        assertEquals(64, parsedLong!!.hostname.length)
    }

    @Test
    fun gitHubReleaseUpdater_enforcesTrustedHttpsHostsAndSafeRepoSlugs() {
        val updater = GitHubReleaseUpdater()

        // Repo slug validation blocks path traversal and injection
        assertEquals("myorg/quaddesk", updater.normalizeRepoSlug("https://github.com/myorg/quaddesk.git"))
        assertNull(updater.normalizeRepoSlug("../etc/passwd"))
        assertNull(updater.normalizeRepoSlug("org/repo/../../evil"))
        assertNull(updater.normalizeRepoSlug("org/repo?foo=bar"))

        // Trusted GitHub HTTPS URLs allowed
        assertTrue(GitHubReleaseUpdater.isTrustedGitHubUrl("https://github.com/myorg/quaddesk/releases/tag/v1.0.0"))
        assertTrue(GitHubReleaseUpdater.isTrustedGitHubUrl("https://objects.githubusercontent.com/github-production-release-asset/123"))
        assertTrue(GitHubReleaseUpdater.isTrustedGitHubUrl("https://release-assets.githubusercontent.com/asset.apk"))

        // Untrusted, cleartext, or userinfo-spoofed URLs blocked
        assertFalse(GitHubReleaseUpdater.isTrustedGitHubUrl("http://github.com/myorg/quaddesk"))
        assertFalse(GitHubReleaseUpdater.isTrustedGitHubUrl("https://evil.example.com/quaddesk.apk"))
        assertFalse(GitHubReleaseUpdater.isTrustedGitHubUrl("https://github.com.evil.com/quaddesk.apk"))
        assertFalse(GitHubReleaseUpdater.isTrustedGitHubUrl("https://github.com@evil.com/quaddesk.apk"))
        assertFalse(GitHubReleaseUpdater.isTrustedGitHubUrl("javascript:alert(1)"))
    }

    @Test
    fun pairingCrypto_producesDeterministic32ByteHmacAndDetectsTampering() {
        val nonce = ByteArray(16) { it.toByte() }
        val proofA = PairingCrypto.computePinProof("654321", nonce, "android-client-1")
        val proofB = PairingCrypto.computePinProof("654321", nonce, "android-client-1")
        val wrongPin = PairingCrypto.computePinProof("654320", nonce, "android-client-1")
        val wrongClient = PairingCrypto.computePinProof("654321", nonce, "android-client-2")

        assertEquals(32, proofA.size)
        assertArrayEquals(proofA, proofB)
        assertFalse(proofA.contentEquals(wrongPin))
        assertFalse(proofA.contentEquals(wrongClient))
    }
}
