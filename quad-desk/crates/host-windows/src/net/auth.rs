//! 6-Digit PIN Pairing & Trusted Device Token Manager for the Windows 11 Host.
//!
//! Protects TCP `:9941` (`SendInput` / Clipboard) and UDP `:9942` (Display Stream) from
//! unauthorized LAN devices via HMAC-SHA256 challenge-response authentication.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use quad_desk_protocol::{
    compute_pin_proof, compute_token_proof, constant_time_eq_32, from_hex, sha256, to_hex,
    PairStatus, PAIR_NONCE_BYTES, PAIR_TOKEN_BYTES,
};
use serde::{Deserialize, Serialize};

pub const MAX_PAIR_ATTEMPTS_PER_CONN: u8 = 5;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct TrustedStoreFile {
    trusted_clients: HashMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct PairVerificationOutcome {
    pub status: PairStatus,
    pub issued_token: Option<[u8; PAIR_TOKEN_BYTES]>,
    pub message: String,
}

/// Manages the active 6-digit Pairing PIN and persisted trusted-client tokens.
pub struct HostPairingManager {
    host_id: String,
    require_pairing: bool,
    active_pin: String,
    store_path: PathBuf,
    trusted_tokens: Mutex<HashMap<String, [u8; PAIR_TOKEN_BYTES]>>,
    entropy_counter: Mutex<u64>,
}

impl HostPairingManager {
    pub fn new(host_id: String, require_pairing: bool, custom_pin: Option<String>) -> Self {
        let store_path = default_trusted_store_path();
        let trusted_tokens = load_trusted_tokens(&store_path);
        let active_pin = custom_pin
            .map(|p| sanitize_pin(&p))
            .filter(|p| p.len() == 6)
            .unwrap_or_else(generate_six_digit_pin);

        Self {
            host_id,
            require_pairing,
            active_pin,
            store_path,
            trusted_tokens: Mutex::new(trusted_tokens),
            entropy_counter: Mutex::new(1),
        }
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub fn require_pairing(&self) -> bool {
        self.require_pairing
    }

    pub fn active_pin(&self) -> &str {
        &self.active_pin
    }

    pub fn trusted_client_count(&self) -> usize {
        self.trusted_tokens.lock().map(|m| m.len()).unwrap_or(0)
    }

    /// Generates a fresh 16-byte nonce for each incoming TCP connection.
    pub fn generate_nonce(&self) -> [u8; PAIR_NONCE_BYTES] {
        let bytes = self.mix_entropy(b"quaddesk-nonce");
        let mut nonce = [0u8; PAIR_NONCE_BYTES];
        nonce.copy_from_slice(&bytes[..PAIR_NONCE_BYTES]);
        nonce
    }

    /// Verifies an incoming `PairAuth` HMAC-SHA256 proof against either:
    /// 1. A previously persisted trusted-client token for `client_id`, or
    /// 2. The active 6-digit PIN (which mints and persists a reusable 32-byte token on success).
    pub fn verify_auth(
        &self,
        nonce: &[u8; PAIR_NONCE_BYTES],
        client_id: &str,
        hmac_proof: &[u8; 32],
    ) -> PairVerificationOutcome {
        let clean_client = client_id.trim();
        if clean_client.is_empty() {
            return PairVerificationOutcome {
                status: PairStatus::InvalidToken,
                issued_token: None,
                message: "Client identifier is required".to_string(),
            };
        }

        // 1. Check trusted client token first for seamless 1-tap reconnects
        if let Ok(guard) = self.trusted_tokens.lock() {
            if let Some(existing_token) = guard.get(clean_client) {
                let expected = compute_token_proof(existing_token, nonce, clean_client);
                if constant_time_eq_32(&expected, hmac_proof) {
                    return PairVerificationOutcome {
                        status: PairStatus::Ok,
                        issued_token: Some(*existing_token),
                        message: "Trusted device authenticated".to_string(),
                    };
                }
            }
        }

        // 2. Fall back to active 6-digit PIN verification
        let expected_pin = compute_pin_proof(&self.active_pin, nonce, clean_client);
        if constant_time_eq_32(&expected_pin, hmac_proof) {
            let new_token = self.mix_entropy(clean_client.as_bytes());
            if let Ok(mut guard) = self.trusted_tokens.lock() {
                guard.insert(clean_client.to_string(), new_token);
                save_trusted_tokens(&self.store_path, &guard);
            }
            return PairVerificationOutcome {
                status: PairStatus::Ok,
                issued_token: Some(new_token),
                message: "PIN verified and device paired".to_string(),
            };
        }

        PairVerificationOutcome {
            status: PairStatus::InvalidPin,
            issued_token: None,
            message: "Invalid 6-digit PIN or expired pairing token".to_string(),
        }
    }

    fn mix_entropy(&self, domain: &[u8]) -> [u8; 32] {
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = self
            .entropy_counter
            .lock()
            .map(|mut c| {
                *c = c.wrapping_add(1);
                *c
            })
            .unwrap_or(1);
        let pid = std::process::id();

        let mut seed = Vec::with_capacity(64 + domain.len());
        seed.extend_from_slice(domain);
        seed.extend_from_slice(&now_nanos.to_le_bytes());
        seed.extend_from_slice(&seq.to_le_bytes());
        seed.extend_from_slice(&pid.to_le_bytes());
        seed.extend_from_slice(self.host_id.as_bytes());
        seed.extend_from_slice(self.active_pin.as_bytes());
        sha256(&seed)
    }
}

fn sanitize_pin(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_digit()).take(6).collect()
}

fn generate_six_digit_pin() -> String {
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let mut seed = Vec::with_capacity(24);
    seed.extend_from_slice(&now_nanos.to_le_bytes());
    seed.extend_from_slice(&pid.to_le_bytes());
    seed.extend_from_slice(b"quaddesk-pin");
    let digest = sha256(&seed);
    let val = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{val:06}")
}

fn default_trusted_store_path() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local_app_data)
            .join("QuadDesk")
            .join("trusted_clients.json")
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".config")
            .join("quaddesk")
            .join("trusted_clients.json")
    } else {
        PathBuf::from("quaddesk_trusted_clients.json")
    }
}

fn load_trusted_tokens(path: &PathBuf) -> HashMap<String, [u8; PAIR_TOKEN_BYTES]> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<TrustedStoreFile>(&raw) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (client_id, hex) in parsed.trusted_clients {
        if let Some(bytes) = from_hex(&hex) {
            if bytes.len() == PAIR_TOKEN_BYTES {
                let mut arr = [0u8; PAIR_TOKEN_BYTES];
                arr.copy_from_slice(&bytes);
                out.insert(client_id, arr);
            }
        }
    }
    out
}

fn save_trusted_tokens(path: &PathBuf, map: &HashMap<String, [u8; PAIR_TOKEN_BYTES]>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = TrustedStoreFile {
        trusted_clients: map
            .iter()
            .map(|(k, v)| (k.clone(), to_hex(v)))
            .collect(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&file) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_pairing_issues_token_and_allows_trusted_reconnect() {
        let mgr = HostPairingManager::new(
            "WIN11-TEST".to_string(),
            true,
            Some("654321".to_string()),
        );
        let nonce1 = mgr.generate_nonce();

        // Wrong PIN rejected
        let bad_proof = compute_pin_proof("000000", &nonce1, "quest3-unit-test");
        let bad_res = mgr.verify_auth(&nonce1, "quest3-unit-test", &bad_proof);
        assert_eq!(bad_res.status, PairStatus::InvalidPin);
        assert!(bad_res.issued_token.is_none());

        // Correct PIN accepted and issues 32-byte token
        let good_proof = compute_pin_proof("654321", &nonce1, "quest3-unit-test");
        let good_res = mgr.verify_auth(&nonce1, "quest3-unit-test", &good_proof);
        assert_eq!(good_res.status, PairStatus::Ok);
        let token = good_res.issued_token.expect("token issued");

        // Subsequent reconnect using token succeeds on a new nonce
        let nonce2 = mgr.generate_nonce();
        let tok_proof = compute_token_proof(&token, &nonce2, "quest3-unit-test");
        let reconnect_res = mgr.verify_auth(&nonce2, "quest3-unit-test", &tok_proof);
        assert_eq!(reconnect_res.status, PairStatus::Ok);
    }
}
