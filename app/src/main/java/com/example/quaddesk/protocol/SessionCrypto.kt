package com.example.quaddesk.protocol

import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Per-session transport encryption shared identically with `quad-desk-protocol` (Rust):
 * - Ephemeral ECDH over NIST P-256 (`secp256r1`) exchanging 65-byte uncompressed SEC1 public keys + 16-byte salts
 * - RFC 5869 HKDF-SHA256 deriving independent 256-bit keys for C2S control, S2C control, and S2C UDP media
 * - AES-256-GCM authenticated encryption with monotonic TCP sequence checks and 64-packet UDP anti-replay window
 */
object SessionCrypto {
    const val PUBKEY_SEC1_BYTES = 65
    const val SALT_BYTES = 16
    const val KEY_EXCHANGE_BODY_BYTES = 1 + PUBKEY_SEC1_BYTES + SALT_BYTES // 82
    const val GCM_TAG_BYTES = 16
    const val CONTROL_ENCRYPTED_HEADER_BYTES = 1 + 8 // opcode(0x7E) + seq(u64 LE)
    const val MEDIA_ENCRYPTED_HEADER_BYTES = 4 + 8 // "QDE1" + seq(u64 LE)

    val MEDIA_ENCRYPTED_MAGIC: ByteArray = byteArrayOf(0x51, 0x44, 0x45, 0x31) // "QDE1"

    private const val DIR_C2S_CONTROL: Byte = 0x01
    private const val DIR_S2C_CONTROL: Byte = 0x02
    private const val DIR_S2C_MEDIA: Byte = 0x03

    private val INFO_C2S_CTRL = "quaddesk-v1-c2s-ctrl".toByteArray(Charsets.UTF_8)
    private val INFO_S2C_CTRL = "quaddesk-v1-s2c-ctrl".toByteArray(Charsets.UTF_8)
    private val INFO_S2C_MEDIA = "quaddesk-v1-s2c-media".toByteArray(Charsets.UTF_8)

    private val secureRandom = SecureRandom()

    data class EphemeralKeyPair(
        val privateKey: PrivateKey,
        val publicKeySec1: ByteArray,
        val salt: ByteArray,
    )

    data class KeyExchangePayload(
        val publicKeySec1: ByteArray,
        val salt: ByteArray,
    )

    fun generateEphemeralKeyPair(): EphemeralKeyPair {
        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec("secp256r1"), secureRandom)
        val kp = kpg.generateKeyPair()
        val ecPub = kp.public as ECPublicKey
        val sec1 = encodeUncompressedSec1(ecPub.w)
        val salt = ByteArray(SALT_BYTES).also { secureRandom.nextBytes(it) }
        return EphemeralKeyPair(
            privateKey = kp.private,
            publicKeySec1 = sec1,
            salt = salt,
        )
    }

    fun encodeKeyExchangeBody(publicKeySec1: ByteArray, salt: ByteArray): ByteArray {
        require(publicKeySec1.size == PUBKEY_SEC1_BYTES) { "Expected 65-byte SEC1 P-256 public key" }
        require(salt.size == SALT_BYTES) { "Expected 16-byte salt" }
        val body = ByteArray(KEY_EXCHANGE_BODY_BYTES)
        body[0] = ProtocolConstants.OP_KEY_EXCHANGE
        System.arraycopy(publicKeySec1, 0, body, 1, PUBKEY_SEC1_BYTES)
        System.arraycopy(salt, 0, body, 1 + PUBKEY_SEC1_BYTES, SALT_BYTES)
        return body
    }

    fun encodeKeyExchangeFrame(publicKeySec1: ByteArray, salt: ByteArray): ByteArray {
        val body = encodeKeyExchangeBody(publicKeySec1, salt)
        val framed = ByteBuffer.allocate(4 + body.size).order(ByteOrder.LITTLE_ENDIAN)
        framed.putInt(body.size)
        framed.put(body)
        return framed.array()
    }

    fun decodeKeyExchangeBody(body: ByteArray): KeyExchangePayload? {
        if (body.size != KEY_EXCHANGE_BODY_BYTES) return null
        if (body[0] != ProtocolConstants.OP_KEY_EXCHANGE) return null
        if (body[1] != 0x04.toByte()) return null
        val pub = body.copyOfRange(1, 1 + PUBKEY_SEC1_BYTES)
        val salt = body.copyOfRange(1 + PUBKEY_SEC1_BYTES, KEY_EXCHANGE_BODY_BYTES)
        return KeyExchangePayload(publicKeySec1 = pub, salt = salt)
    }

    /**
     * Derives bidirectional AES-256-GCM session keys from ECDH P-256 + HKDF-SHA256.
     */
    fun deriveClientSession(
        clientKeys: EphemeralKeyPair,
        hostPayload: KeyExchangePayload,
    ): SessionCipher {
        val sharedSecret = computeEcdhSharedSecret(clientKeys.privateKey, hostPayload.publicKeySec1)
        return deriveSessionFromSharedSecret(
            sharedSecret = sharedSecret,
            clientPubSec1 = clientKeys.publicKeySec1,
            hostPubSec1 = hostPayload.publicKeySec1,
            clientSalt = clientKeys.salt,
            hostSalt = hostPayload.salt,
            isServer = false,
        )
    }

    internal fun deriveServerSession(
        hostKeys: EphemeralKeyPair,
        clientPayload: KeyExchangePayload,
    ): SessionCipher {
        val sharedSecret = computeEcdhSharedSecret(hostKeys.privateKey, clientPayload.publicKeySec1)
        return deriveSessionFromSharedSecret(
            sharedSecret = sharedSecret,
            clientPubSec1 = clientPayload.publicKeySec1,
            hostPubSec1 = hostKeys.publicKeySec1,
            clientSalt = clientPayload.salt,
            hostSalt = hostKeys.salt,
            isServer = true,
        )
    }

    internal fun deriveSessionFromSharedSecret(
        sharedSecret: ByteArray,
        clientPubSec1: ByteArray,
        hostPubSec1: ByteArray,
        clientSalt: ByteArray,
        hostSalt: ByteArray,
        isServer: Boolean,
    ): SessionCipher {
        val combinedSalt = ByteArray(SALT_BYTES * 2)
        System.arraycopy(clientSalt, 0, combinedSalt, 0, SALT_BYTES)
        System.arraycopy(hostSalt, 0, combinedSalt, SALT_BYTES, SALT_BYTES)

        val transcript = sha256(clientPubSec1 + hostPubSec1 + clientSalt + hostSalt)
        val prk = hkdfExtract(combinedSalt, sharedSecret)

        val c2sCtrlKey = hkdfExpand(prk, INFO_C2S_CTRL + transcript, 32)
        val s2cCtrlKey = hkdfExpand(prk, INFO_S2C_CTRL + transcript, 32)
        val s2cMediaKey = hkdfExpand(prk, INFO_S2C_MEDIA + transcript, 32)

        return SessionCipher(
            txControlKey = if (isServer) s2cCtrlKey else c2sCtrlKey,
            rxControlKey = if (isServer) c2sCtrlKey else s2cCtrlKey,
            txControlDir = if (isServer) DIR_S2C_CONTROL else DIR_C2S_CONTROL,
            rxControlDir = if (isServer) DIR_C2S_CONTROL else DIR_S2C_CONTROL,
            mediaKey = s2cMediaKey,
            channelBinding = transcript,
        )
    }

    /** RFC 5869 HKDF-Extract using HMAC-SHA256. */
    fun hkdfExtract(salt: ByteArray, ikm: ByteArray): ByteArray {
        val effectiveSalt = if (salt.isEmpty()) ByteArray(32) else salt
        return PairingCrypto.hmacSha256(effectiveSalt, ikm)
    }

    /** RFC 5869 HKDF-Expand using HMAC-SHA256. */
    fun hkdfExpand(prk: ByteArray, info: ByteArray, outputLen: Int): ByteArray {
        require(outputLen in 1..(255 * 32)) { "Invalid HKDF output length: $outputLen" }
        val result = ByteArray(outputLen)
        var t = ByteArray(0)
        var offset = 0
        var counter = 1
        while (offset < outputLen) {
            val input = ByteArray(t.size + info.size + 1)
            System.arraycopy(t, 0, input, 0, t.size)
            System.arraycopy(info, 0, input, t.size, info.size)
            input[input.size - 1] = counter.toByte()
            t = PairingCrypto.hmacSha256(prk, input)
            val copyLen = minOf(t.size, outputLen - offset)
            System.arraycopy(t, 0, result, offset, copyLen)
            offset += copyLen
            counter++
        }
        return result
    }

    private fun sha256(data: ByteArray): ByteArray =
        MessageDigest.getInstance("SHA-256").digest(data)

    private fun computeEcdhSharedSecret(privateKey: PrivateKey, peerPubSec1: ByteArray): ByteArray {
        val peerKey = decodeUncompressedSec1(peerPubSec1)
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(privateKey)
        ka.doPhase(peerKey, true)
        val raw = ka.generateSecret()
        return padTo32Bytes(raw)
    }

    private fun encodeUncompressedSec1(point: ECPoint): ByteArray {
        val x = padTo32Bytes(point.affineX.toByteArray())
        val y = padTo32Bytes(point.affineY.toByteArray())
        val out = ByteArray(PUBKEY_SEC1_BYTES)
        out[0] = 0x04
        System.arraycopy(x, 0, out, 1, 32)
        System.arraycopy(y, 0, out, 33, 32)
        return out
    }

    private fun decodeUncompressedSec1(sec1: ByteArray): ECPublicKey {
        require(sec1.size == PUBKEY_SEC1_BYTES && sec1[0] == 0x04.toByte()) {
            "Invalid uncompressed SEC1 P-256 public key"
        }
        val x = BigInteger(1, sec1.copyOfRange(1, 33))
        val y = BigInteger(1, sec1.copyOfRange(33, 65))
        val params = AlgorithmParameters.getInstance("EC").apply {
            init(ECGenParameterSpec("secp256r1"))
        }.getParameterSpec(ECParameterSpec::class.java)
        val spec = ECPublicKeySpec(ECPoint(x, y), params)
        return KeyFactory.getInstance("EC").generatePublic(spec) as ECPublicKey
    }

    private fun padTo32Bytes(src: ByteArray): ByteArray {
        if (src.size == 32) return src
        if (src.size > 32) {
            return src.copyOfRange(src.size - 32, src.size)
        }
        val padded = ByteArray(32)
        System.arraycopy(src, 0, padded, 32 - src.size, src.size)
        return padded
    }

    internal fun buildNonce(direction: Byte, seq: Long): ByteArray {
        val buf = ByteBuffer.allocate(12).order(ByteOrder.LITTLE_ENDIAN)
        buf.put(direction)
        buf.put(0)
        buf.put(0)
        buf.put(0)
        buf.putLong(seq)
        return buf.array()
    }
}

/**
 * Sliding 64-packet anti-replay window for UDP media streams.
 * Accepts out-of-order datagrams within 64 packets of the highest seen sequence number
 * while strictly rejecting duplicate or ancient replayed sequence numbers.
 */
class UdpReplayWindow {
    private var initialized = false
    private var maxSeq: Long = 0L
    private var seenMask: Long = 0L

    @Synchronized
    fun checkAndAccept(seq: Long): Boolean {
        if (seq < 0L) return false
        if (!initialized) {
            initialized = true
            maxSeq = seq
            seenMask = 1L
            return true
        }
        if (seq > maxSeq) {
            val shift = seq - maxSeq
            seenMask = if (shift >= 64L) {
                1L
            } else {
                (seenMask shl shift.toInt()) or 1L
            }
            maxSeq = seq
            return true
        }
        val diff = maxSeq - seq
        if (diff >= 64L) return false
        val bit = 1L shl diff.toInt()
        if ((seenMask and bit) != 0L) return false
        seenMask = seenMask or bit
        return true
    }
}

/**
 * Stateful per-session AES-256-GCM cipher for TCP `:9941` control frames and UDP `:9942` media datagrams.
 */
class SessionCipher(
    txControlKey: ByteArray,
    rxControlKey: ByteArray,
    private val txControlDir: Byte,
    private val rxControlDir: Byte,
    mediaKey: ByteArray,
    val channelBinding: ByteArray,
) {
    private val txControlKeySpec = SecretKeySpec(txControlKey.copyOf(), "AES")
    private val rxControlKeySpec = SecretKeySpec(rxControlKey.copyOf(), "AES")
    private val mediaKeySpec = SecretKeySpec(mediaKey.copyOf(), "AES")

    private val txLock = Any()
    private val rxLock = Any()
    private val mediaTxLock = Any()

    private var txControlSeq: Long = 1L
    private var expectedRxControlSeq: Long = 1L
    private var txMediaSeq: Long = 1L
    private val mediaReplayWindow = UdpReplayWindow()

    /**
     * Encrypts a raw control packet body into `[u32 LE body_len][0x7E][seq: u64 LE][ciphertext || tag(16)]`.
     */
    fun encryptControlFrame(plainBody: ByteArray): ByteArray {
        val encryptedBody = encryptControlBody(plainBody)
        val framed = ByteBuffer.allocate(4 + encryptedBody.size).order(ByteOrder.LITTLE_ENDIAN)
        framed.putInt(encryptedBody.size)
        framed.put(encryptedBody)
        return framed.array()
    }

    fun encryptControlBody(plainBody: ByteArray): ByteArray = synchronized(txLock) {
        val seq = txControlSeq++
        val aad = ByteBuffer.allocate(SessionCrypto.CONTROL_ENCRYPTED_HEADER_BYTES)
            .order(ByteOrder.LITTLE_ENDIAN)
            .put(ProtocolConstants.OP_ENCRYPTED_FRAME)
            .putLong(seq)
            .array()
        val nonce = SessionCrypto.buildNonce(txControlDir, seq)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, txControlKeySpec, GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        val ct = cipher.doFinal(plainBody)
        ByteArray(aad.size + ct.size).apply {
            System.arraycopy(aad, 0, this, 0, aad.size)
            System.arraycopy(ct, 0, this, aad.size, ct.size)
        }
    }

    /**
     * Decrypts an inbound `OP_ENCRYPTED_FRAME` control body and enforces monotonic sequence progression.
     */
    fun decryptControlBody(encryptedBody: ByteArray): ByteArray? = synchronized(rxLock) {
        val minLen = SessionCrypto.CONTROL_ENCRYPTED_HEADER_BYTES + SessionCrypto.GCM_TAG_BYTES
        if (encryptedBody.size < minLen) return null
        if (encryptedBody[0] != ProtocolConstants.OP_ENCRYPTED_FRAME) return null

        val seq = ByteBuffer.wrap(encryptedBody, 1, 8).order(ByteOrder.LITTLE_ENDIAN).long
        if (seq < expectedRxControlSeq) return null

        val aad = encryptedBody.copyOfRange(0, SessionCrypto.CONTROL_ENCRYPTED_HEADER_BYTES)
        val ct = encryptedBody.copyOfRange(SessionCrypto.CONTROL_ENCRYPTED_HEADER_BYTES, encryptedBody.size)
        val nonce = SessionCrypto.buildNonce(rxControlDir, seq)

        val plain = runCatching {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, rxControlKeySpec, GCMParameterSpec(128, nonce))
            cipher.updateAAD(aad)
            cipher.doFinal(ct)
        }.getOrNull() ?: return null

        expectedRxControlSeq = seq + 1L
        plain
    }

    /**
     * Encrypts a media datagram (`20-byte MediaPacketHeader + payload`) into `"QDE1" || seq || ciphertext || tag`.
     */
    fun encryptMediaDatagram(plainDatagram: ByteArray): ByteArray = synchronized(mediaTxLock) {
        val seq = txMediaSeq++
        val aad = ByteBuffer.allocate(SessionCrypto.MEDIA_ENCRYPTED_HEADER_BYTES)
            .order(ByteOrder.LITTLE_ENDIAN)
            .put(SessionCrypto.MEDIA_ENCRYPTED_MAGIC)
            .putLong(seq)
            .array()
        val nonce = SessionCrypto.buildNonce(0x03, seq)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, mediaKeySpec, GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        val ct = cipher.doFinal(plainDatagram)
        ByteArray(aad.size + ct.size).apply {
            System.arraycopy(aad, 0, this, 0, aad.size)
            System.arraycopy(ct, 0, this, aad.size, ct.size)
        }
    }

    /**
     * Authenticates and decrypts an inbound `"QDE1"` UDP media datagram with 64-packet anti-replay protection.
     */
    fun decryptMediaDatagram(datagram: ByteArray, length: Int = datagram.size): ByteArray? {
        val minLen = SessionCrypto.MEDIA_ENCRYPTED_HEADER_BYTES + SessionCrypto.GCM_TAG_BYTES
        if (length < minLen || length > datagram.size) return null
        for (i in 0..3) {
            if (datagram[i] != SessionCrypto.MEDIA_ENCRYPTED_MAGIC[i]) return null
        }
        val seq = ByteBuffer.wrap(datagram, 4, 8).order(ByteOrder.LITTLE_ENDIAN).long
        val aad = datagram.copyOfRange(0, SessionCrypto.MEDIA_ENCRYPTED_HEADER_BYTES)
        val ct = datagram.copyOfRange(SessionCrypto.MEDIA_ENCRYPTED_HEADER_BYTES, length)
        val nonce = SessionCrypto.buildNonce(0x03, seq)

        val plain = runCatching {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, mediaKeySpec, GCMParameterSpec(128, nonce))
            cipher.updateAAD(aad)
            cipher.doFinal(ct)
        }.getOrNull() ?: return null

        // Only advance the replay window after GCM authentication succeeds
        if (!mediaReplayWindow.checkAndAccept(seq)) return null
        return plain
    }
}
