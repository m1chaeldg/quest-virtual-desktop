//! Per-session authenticated transport encryption (`quad-desk-protocol`).
//!
//! Wire-identical with Android's `SessionCrypto.kt`:
//! - Ephemeral ECDH over NIST P-256 (`secp256r1`) exchanging 65-byte uncompressed SEC1 public keys + 16-byte salts
//! - RFC 5869 HKDF-SHA256 deriving independent 256-bit keys for C2S control, S2C control, and S2C UDP media
//! - AES-256-GCM authenticated encryption with monotonic TCP sequence validation and a 64-packet UDP anti-replay window

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use p256::{
    ecdh::diffie_hellman,
    elliptic_curve::sec1::ToEncodedPoint,
    PublicKey, SecretKey,
};

use crate::auth::{hmac_sha256, sha256};

pub const OP_KEY_EXCHANGE: u8 = 0x06;
pub const OP_ENCRYPTED_FRAME: u8 = 0x7E;

pub const PUBKEY_SEC1_BYTES: usize = 65;
pub const SALT_BYTES: usize = 16;
pub const KEY_EXCHANGE_BODY_BYTES: usize = 1 + PUBKEY_SEC1_BYTES + SALT_BYTES; // 82
pub const GCM_TAG_BYTES: usize = 16;
pub const CONTROL_ENCRYPTED_HEADER_BYTES: usize = 1 + 8; // opcode(0x7E) + seq(u64 LE)
pub const MEDIA_ENCRYPTED_HEADER_BYTES: usize = 4 + 8; // "QDE1" + seq(u64 LE)
pub const MEDIA_ENCRYPTED_MAGIC: [u8; 4] = *b"QDE1";

const DIR_C2S_CONTROL: u8 = 0x01;
const DIR_S2C_CONTROL: u8 = 0x02;
const DIR_S2C_MEDIA: u8 = 0x03;

const INFO_C2S_CTRL: &[u8] = b"quaddesk-v1-c2s-ctrl";
const INFO_S2C_CTRL: &[u8] = b"quaddesk-v1-s2c-ctrl";
const INFO_S2C_MEDIA: &[u8] = b"quaddesk-v1-s2c-media";

/// Fills `buf` using the operating system's cryptographically secure RNG.
pub fn fill_os_random(buf: &mut [u8]) {
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                core::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        assert_eq!(status, 0, "OS CSPRNG (BCryptGenRandom) failed");
    }

    #[cfg(unix)]
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom")
            .expect("OS CSPRNG (/dev/urandom) must be readable");
        f.read_exact(buf)
            .expect("OS CSPRNG (/dev/urandom) failed to fill buffer");
    }
}

/// RFC 5869 HKDF-Extract using HMAC-SHA256.
pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    if salt.is_empty() {
        hmac_sha256(&[0u8; 32], ikm)
    } else {
        hmac_sha256(salt, ikm)
    }
}

/// RFC 5869 HKDF-Expand using HMAC-SHA256.
pub fn hkdf_expand(prk: &[u8; 32], info: &[u8], output_len: usize) -> Vec<u8> {
    assert!(output_len > 0 && output_len <= 255 * 32);
    let mut out = Vec::with_capacity(output_len);
    let mut prev: Vec<u8> = Vec::new();
    let mut counter: u8 = 1;
    while out.len() < output_len {
        let mut input = Vec::with_capacity(prev.len() + info.len() + 1);
        input.extend_from_slice(&prev);
        input.extend_from_slice(info);
        input.push(counter);
        let t = hmac_sha256(prk, &input);
        let take = (output_len - out.len()).min(t.len());
        out.extend_from_slice(&t[..take]);
        prev = t.to_vec();
        counter = counter.wrapping_add(1);
    }
    out
}

/// Ephemeral P-256 keypair and random salt generated once per TCP session.
pub struct EphemeralP256KeyPair {
    secret: SecretKey,
    pub public_sec1: [u8; PUBKEY_SEC1_BYTES],
    pub salt: [u8; SALT_BYTES],
}

impl EphemeralP256KeyPair {
    pub fn generate() -> Self {
        let secret = loop {
            let mut raw = [0u8; 32];
            fill_os_random(&mut raw);
            if let Ok(sk) = SecretKey::from_slice(&raw) {
                break sk;
            }
        };
        let encoded = secret.public_key().to_encoded_point(false);
        let mut public_sec1 = [0u8; PUBKEY_SEC1_BYTES];
        public_sec1.copy_from_slice(encoded.as_bytes());

        let mut salt = [0u8; SALT_BYTES];
        fill_os_random(&mut salt);

        Self {
            secret,
            public_sec1,
            salt,
        }
    }

    pub fn encode_key_exchange_frame(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(KEY_EXCHANGE_BODY_BYTES);
        body.push(OP_KEY_EXCHANGE);
        body.extend_from_slice(&self.public_sec1);
        body.extend_from_slice(&self.salt);

        let mut framed = Vec::with_capacity(4 + body.len());
        framed.extend_from_slice(&(body.len() as u32).to_le_bytes());
        framed.extend_from_slice(&body);
        framed
    }

    pub fn derive_session(
        &self,
        peer: &KeyExchangePayload,
        is_server: bool,
    ) -> Result<SessionCipher, &'static str> {
        let peer_pub =
            PublicKey::from_sec1_bytes(&peer.public_sec1).map_err(|_| "invalid peer P-256 public key")?;
        let shared = diffie_hellman(self.secret.to_nonzero_scalar(), peer_pub.as_affine());
        let shared_bytes = shared.raw_secret_bytes();

        let (client_pub, host_pub, client_salt, host_salt) = if is_server {
            (&peer.public_sec1, &self.public_sec1, &peer.salt, &self.salt)
        } else {
            (&self.public_sec1, &peer.public_sec1, &self.salt, &peer.salt)
        };

        let mut combined_salt = [0u8; SALT_BYTES * 2];
        combined_salt[..SALT_BYTES].copy_from_slice(client_salt);
        combined_salt[SALT_BYTES..].copy_from_slice(host_salt);

        let mut transcript_input = Vec::with_capacity(PUBKEY_SEC1_BYTES * 2 + SALT_BYTES * 2);
        transcript_input.extend_from_slice(client_pub);
        transcript_input.extend_from_slice(host_pub);
        transcript_input.extend_from_slice(client_salt);
        transcript_input.extend_from_slice(host_salt);
        let transcript = sha256(&transcript_input);

        let prk = hkdf_extract(&combined_salt, shared_bytes.as_slice());

        let derive_key = |label: &[u8]| -> [u8; 32] {
            let mut info = Vec::with_capacity(label.len() + transcript.len());
            info.extend_from_slice(label);
            info.extend_from_slice(&transcript);
            let expanded = hkdf_expand(&prk, &info, 32);
            let mut key = [0u8; 32];
            key.copy_from_slice(&expanded);
            key
        };

        let c2s_ctrl = derive_key(INFO_C2S_CTRL);
        let s2c_ctrl = derive_key(INFO_S2C_CTRL);
        let s2c_media = derive_key(INFO_S2C_MEDIA);

        let (tx_ctrl_key, rx_ctrl_key, tx_ctrl_dir, rx_ctrl_dir) = if is_server {
            (s2c_ctrl, c2s_ctrl, DIR_S2C_CONTROL, DIR_C2S_CONTROL)
        } else {
            (c2s_ctrl, s2c_ctrl, DIR_C2S_CONTROL, DIR_S2C_CONTROL)
        };

        Ok(SessionCipher::from_keys(
            tx_ctrl_key,
            rx_ctrl_key,
            tx_ctrl_dir,
            rx_ctrl_dir,
            s2c_media,
            transcript,
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyExchangePayload {
    pub public_sec1: [u8; PUBKEY_SEC1_BYTES],
    pub salt: [u8; SALT_BYTES],
}

impl KeyExchangePayload {
    pub fn decode_body(body: &[u8]) -> Option<Self> {
        if body.len() != KEY_EXCHANGE_BODY_BYTES || body[0] != OP_KEY_EXCHANGE || body[1] != 0x04 {
            return None;
        }
        let mut public_sec1 = [0u8; PUBKEY_SEC1_BYTES];
        public_sec1.copy_from_slice(&body[1..1 + PUBKEY_SEC1_BYTES]);
        let mut salt = [0u8; SALT_BYTES];
        salt.copy_from_slice(&body[1 + PUBKEY_SEC1_BYTES..KEY_EXCHANGE_BODY_BYTES]);
        Some(Self { public_sec1, salt })
    }
}

/// 64-packet sliding anti-replay window for out-of-order UDP datagrams.
#[derive(Clone, Debug, Default)]
pub struct UdpReplayWindow {
    initialized: bool,
    max_seq: u64,
    seen_mask: u64,
}

impl UdpReplayWindow {
    pub fn check_and_accept(&mut self, seq: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.max_seq = seq;
            self.seen_mask = 1u64;
            return true;
        }
        if seq > self.max_seq {
            let shift = seq - self.max_seq;
            self.seen_mask = if shift >= 64 {
                1u64
            } else {
                (self.seen_mask << shift) | 1u64
            };
            self.max_seq = seq;
            return true;
        }
        let diff = self.max_seq - seq;
        if diff >= 64 {
            return false;
        }
        let bit = 1u64 << diff;
        if (self.seen_mask & bit) != 0 {
            return false;
        }
        self.seen_mask |= bit;
        true
    }
}

/// Stateful per-session AES-256-GCM cipher for TCP `:9941` control frames and UDP `:9942` media datagrams.
pub struct SessionCipher {
    tx_ctrl: Aes256Gcm,
    rx_ctrl: Aes256Gcm,
    media: Aes256Gcm,
    media_key: [u8; 32],
    tx_ctrl_dir: u8,
    rx_ctrl_dir: u8,
    tx_ctrl_seq: u64,
    expected_rx_ctrl_seq: u64,
    tx_media_seq: u64,
    media_replay: UdpReplayWindow,
    channel_binding: [u8; 32],
}

impl SessionCipher {
    fn from_keys(
        tx_ctrl_key: [u8; 32],
        rx_ctrl_key: [u8; 32],
        tx_ctrl_dir: u8,
        rx_ctrl_dir: u8,
        media_key: [u8; 32],
        channel_binding: [u8; 32],
    ) -> Self {
        Self {
            tx_ctrl: Aes256Gcm::new_from_slice(&tx_ctrl_key).expect("32-byte AES-256 key"),
            rx_ctrl: Aes256Gcm::new_from_slice(&rx_ctrl_key).expect("32-byte AES-256 key"),
            media: Aes256Gcm::new_from_slice(&media_key).expect("32-byte AES-256 key"),
            media_key,
            tx_ctrl_dir,
            rx_ctrl_dir,
            tx_ctrl_seq: 1,
            expected_rx_ctrl_seq: 1,
            tx_media_seq: 1,
            media_replay: UdpReplayWindow::default(),
            channel_binding,
        }
    }

    pub fn channel_binding(&self) -> &[u8; 32] {
        &self.channel_binding
    }

    /// Creates an independent media-only cipher handle sharing the derived S2C media key
    /// so the UDP media thread never contends with the TCP control mutex.
    pub fn clone_media_cipher(&self) -> MediaCipher {
        MediaCipher {
            media: Aes256Gcm::new_from_slice(&self.media_key).expect("32-byte AES-256 key"),
            tx_media_seq: 1,
            media_replay: UdpReplayWindow::default(),
        }
    }

    /// Encrypts a plaintext control body into a length-prefixed `[u32 LE len][0x7E][seq][ct || tag]` TCP frame.
    pub fn encrypt_control_frame(&mut self, plain_body: &[u8]) -> Result<Vec<u8>, &'static str> {
        let body = self.encrypt_control_body(plain_body)?;
        let mut framed = Vec::with_capacity(4 + body.len());
        framed.extend_from_slice(&(body.len() as u32).to_le_bytes());
        framed.extend_from_slice(&body);
        Ok(framed)
    }

    pub fn encrypt_control_body(&mut self, plain_body: &[u8]) -> Result<Vec<u8>, &'static str> {
        let seq = self.tx_ctrl_seq;
        self.tx_ctrl_seq = self.tx_ctrl_seq.checked_add(1).ok_or("control seq overflow")?;

        let mut aad = [0u8; CONTROL_ENCRYPTED_HEADER_BYTES];
        aad[0] = OP_ENCRYPTED_FRAME;
        aad[1..9].copy_from_slice(&seq.to_le_bytes());

        let nonce_bytes = build_nonce(self.tx_ctrl_dir, seq);
        let ct = self
            .tx_ctrl
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plain_body,
                    aad: &aad,
                },
            )
            .map_err(|_| "AES-256-GCM control encryption failed")?;

        let mut out = Vec::with_capacity(aad.len() + ct.len());
        out.extend_from_slice(&aad);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decrypts an inbound `OP_ENCRYPTED_FRAME` control body and enforces strictly monotonic sequence numbers.
    pub fn decrypt_control_body(&mut self, encrypted_body: &[u8]) -> Option<Vec<u8>> {
        if encrypted_body.len() < CONTROL_ENCRYPTED_HEADER_BYTES + GCM_TAG_BYTES {
            return None;
        }
        if encrypted_body[0] != OP_ENCRYPTED_FRAME {
            return None;
        }
        let seq = u64::from_le_bytes(encrypted_body[1..9].try_into().ok()?);
        if seq < self.expected_rx_ctrl_seq {
            return None;
        }
        let aad = &encrypted_body[..CONTROL_ENCRYPTED_HEADER_BYTES];
        let ct = &encrypted_body[CONTROL_ENCRYPTED_HEADER_BYTES..];
        let nonce_bytes = build_nonce(self.rx_ctrl_dir, seq);
        let plain = self
            .rx_ctrl
            .decrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: ct, aad })
            .ok()?;
        self.expected_rx_ctrl_seq = seq.saturating_add(1);
        Some(plain)
    }

    pub fn encrypt_media_datagram(&mut self, plain_datagram: &[u8]) -> Option<Vec<u8>> {
        let seq = self.tx_media_seq;
        self.tx_media_seq = self.tx_media_seq.checked_add(1)?;
        encrypt_media_with(&self.media, seq, plain_datagram)
    }

    pub fn decrypt_media_datagram(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        decrypt_media_with(&self.media, &mut self.media_replay, datagram)
    }
}

/// Dedicated UDP `:9942` AES-256-GCM media cipher for lock-free separation from TCP control.
pub struct MediaCipher {
    media: Aes256Gcm,
    tx_media_seq: u64,
    media_replay: UdpReplayWindow,
}

impl MediaCipher {
    pub fn encrypt_datagram(&mut self, plain_datagram: &[u8]) -> Option<Vec<u8>> {
        let seq = self.tx_media_seq;
        self.tx_media_seq = self.tx_media_seq.checked_add(1)?;
        encrypt_media_with(&self.media, seq, plain_datagram)
    }

    pub fn decrypt_datagram(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        decrypt_media_with(&self.media, &mut self.media_replay, datagram)
    }
}

fn build_nonce(direction: u8, seq: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[0] = direction;
    nonce[4..12].copy_from_slice(&seq.to_le_bytes());
    nonce
}

fn encrypt_media_with(cipher: &Aes256Gcm, seq: u64, plain_datagram: &[u8]) -> Option<Vec<u8>> {
    let mut aad = [0u8; MEDIA_ENCRYPTED_HEADER_BYTES];
    aad[..4].copy_from_slice(&MEDIA_ENCRYPTED_MAGIC);
    aad[4..12].copy_from_slice(&seq.to_le_bytes());

    let nonce_bytes = build_nonce(DIR_S2C_MEDIA, seq);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plain_datagram,
                aad: &aad,
            },
        )
        .ok()?;
    let mut out = Vec::with_capacity(aad.len() + ct.len());
    out.extend_from_slice(&aad);
    out.extend_from_slice(&ct);
    Some(out)
}

fn decrypt_media_with(
    cipher: &Aes256Gcm,
    replay: &mut UdpReplayWindow,
    datagram: &[u8],
) -> Option<Vec<u8>> {
    if datagram.len() < MEDIA_ENCRYPTED_HEADER_BYTES + GCM_TAG_BYTES {
        return None;
    }
    if datagram[..4] != MEDIA_ENCRYPTED_MAGIC {
        return None;
    }
    let seq = u64::from_le_bytes(datagram[4..12].try_into().ok()?);
    let aad = &datagram[..MEDIA_ENCRYPTED_HEADER_BYTES];
    let ct = &datagram[MEDIA_ENCRYPTED_HEADER_BYTES..];
    let nonce_bytes = build_nonce(DIR_S2C_MEDIA, seq);

    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: ct, aad })
        .ok()?;
    if !replay.check_and_accept(seq) {
        return None;
    }
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::to_hex;

    #[test]
    fn rfc5869_hkdf_sha256_test_case_1() {
        let ikm = [0x0bu8; 22];
        let salt: [u8; 13] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let info: [u8; 10] = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9];
        let prk = hkdf_extract(&salt, &ikm);
        assert_eq!(
            to_hex(&prk),
            "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"
        );
        let okm = hkdf_expand(&prk, &info, 42);
        assert_eq!(
            to_hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn ecdh_p256_and_aead_control_and_media_round_trip() {
        let client_kp = EphemeralP256KeyPair::generate();
        let host_kp = EphemeralP256KeyPair::generate();

        let client_frame = client_kp.encode_key_exchange_frame();
        let host_frame = host_kp.encode_key_exchange_frame();

        let client_payload = KeyExchangePayload::decode_body(&client_frame[4..]).unwrap();
        let host_payload = KeyExchangePayload::decode_body(&host_frame[4..]).unwrap();

        let mut client_cipher = client_kp.derive_session(&host_payload, false).unwrap();
        let mut host_cipher = host_kp.derive_session(&client_payload, true).unwrap();
        assert_eq!(client_cipher.channel_binding(), host_cipher.channel_binding());

        // C2S control frame round-trip + tamper & replay rejection
        let enc_c2s = client_cipher.encrypt_control_body(b"secret-keystroke").unwrap();
        assert_eq!(host_cipher.decrypt_control_body(&enc_c2s).unwrap(), b"secret-keystroke");
        assert!(host_cipher.decrypt_control_body(&enc_c2s).is_none()); // replay rejected

        let mut tampered = enc_c2s.clone();
        tampered[12] ^= 0xFF;
        assert!(host_cipher.decrypt_control_body(&tampered).is_none());

        // S2C media datagram out-of-order acceptance + replay rejection
        let mut host_media = host_cipher.clone_media_cipher();
        let mut client_media = client_cipher.clone_media_cipher();
        let pkt1 = host_media.encrypt_datagram(b"video-chunk-1").unwrap();
        let pkt2 = host_media.encrypt_datagram(b"video-chunk-2").unwrap();
        assert_eq!(client_media.decrypt_datagram(&pkt2).unwrap(), b"video-chunk-2");
        assert_eq!(client_media.decrypt_datagram(&pkt1).unwrap(), b"video-chunk-1");
        assert!(client_media.decrypt_datagram(&pkt1).is_none()); // duplicate rejected
    }
}
