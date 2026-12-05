//! 6-Digit PIN Pairing & Trusted Device Token Manager for the Windows 11 Host.
//!
//! Protects TCP `:9941` (`SendInput` / Clipboard) and UDP `:9942` (Display Stream) from
//! unauthorized LAN devices via HMAC-SHA256 challenge-response authentication with
//! OS CSPRNG entropy and cross-connection per-IP brute-force lockout.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use quad_desk_protocol::{
    compute_pin_proof, compute_token_proof, constant_time_eq_32, from_hex, to_hex, PairStatus,
    PAIR_NONCE_BYTES, PAIR_TOKEN_BYTES,
};
use serde::{Deserialize, Serialize};

pub const MAX_PAIR_ATTEMPTS_PER_CONN: u8 = 5;
pub const MAX_FAILED_ATTEMPTS_PER_IP: u8 = 5;
pub const IP_LOCKOUT_DURATION: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct TrustedStoreFile {
    trusted_clients: HashMap<String, String>,
}

#[derive(Clone, Debug)]
struct IpFailureRecord {
    failures: u8,
    locked_until: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct PairVerificationOutcome {
    pub status: PairStatus,
    pub issued_token: Option<[u8; PAIR_TOKEN_BYTES]>,
    pub message: String,
}

/// Manages the active 6-digit Pairing PIN, OS CSPRNG nonces/tokens, and cross-connection IP lockout.
pub struct HostPairingManager {
    host_id: String,
    require_pairing: bool,
    active_pin: String,
    store_path: PathBuf,
    trusted_tokens: Mutex<HashMap<String, [u8; PAIR_TOKEN_BYTES]>>,
    ip_failures: Mutex<HashMap<IpAddr, IpFailureRecord>>,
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
            ip_failures: Mutex::new(HashMap::new()),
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

    /// Returns true if `peer_ip` is currently under brute-force lockout across reconnects.
    pub fn is_peer_locked_out(&self, peer_ip: IpAddr) -> bool {
        let Ok(mut guard) = self.ip_failures.lock() else {
            return false;
        };
        let now = Instant::now();
        if let Some(rec) = guard.get_mut(&peer_ip) {
            if let Some(until) = rec.locked_until {
                if now < until {
                    return true;
                }
                rec.failures = 0;
                rec.locked_until = None;
            }
        }
        false
    }

    /// Generates a fresh cryptographically random 16-byte nonce for each incoming TCP connection.
    pub fn generate_nonce(&self) -> [u8; PAIR_NONCE_BYTES] {
        let mut nonce = [0u8; PAIR_NONCE_BYTES];
        fill_os_random(&mut nonce);
        nonce
    }

    /// Verifies an incoming `PairAuth` proof without peer IP tracking (defaults to loopback).
    pub fn verify_auth(
        &self,
        nonce: &[u8; PAIR_NONCE_BYTES],
        client_id: &str,
        hmac_proof: &[u8; 32],
    ) -> PairVerificationOutcome {
        self.verify_auth_for_peer(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            nonce,
            client_id,
            hmac_proof,
        )
    }

    /// Verifies an incoming `PairAuth` HMAC-SHA256 proof with persistent cross-connection
    /// per-IP brute-force lockout protection.
    pub fn verify_auth_for_peer(
        &self,
        peer_ip: IpAddr,
        nonce: &[u8; PAIR_NONCE_BYTES],
        client_id: &str,
        hmac_proof: &[u8; 32],
    ) -> PairVerificationOutcome {
        if self.is_peer_locked_out(peer_ip) {
            return PairVerificationOutcome {
                status: PairStatus::LockedOut,
                issued_token: None,
                message: "Too many failed pairing attempts from this address; try again later."
                    .to_string(),
            };
        }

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
                    self.clear_peer_failures(peer_ip);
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
            self.clear_peer_failures(peer_ip);
            let mut new_token = [0u8; PAIR_TOKEN_BYTES];
            fill_os_random(&mut new_token);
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

        let now_locked = self.record_peer_failure(peer_ip);
        if now_locked {
            PairVerificationOutcome {
                status: PairStatus::LockedOut,
                issued_token: None,
                message: "Too many failed pairing attempts; temporarily locked out.".to_string(),
            }
        } else {
            PairVerificationOutcome {
                status: PairStatus::InvalidPin,
                issued_token: None,
                message: "Invalid 6-digit PIN or expired pairing token".to_string(),
            }
        }
    }

    fn record_peer_failure(&self, peer_ip: IpAddr) -> bool {
        let Ok(mut guard) = self.ip_failures.lock() else {
            return false;
        };
        // Bound map growth under spoofed/many-IP scans
        if guard.len() >= 1024 && !guard.contains_key(&peer_ip) {
            let now = Instant::now();
            guard.retain(|_, v| v.locked_until.map(|t| t > now).unwrap_or(false));
        }
        let rec = guard.entry(peer_ip).or_insert(IpFailureRecord {
            failures: 0,
            locked_until: None,
        });
        rec.failures = rec.failures.saturating_add(1);
        if rec.failures >= MAX_FAILED_ATTEMPTS_PER_IP {
            rec.locked_until = Some(Instant::now() + IP_LOCKOUT_DURATION);
            return true;
        }
        false
    }

    fn clear_peer_failures(&self, peer_ip: IpAddr) {
        if let Ok(mut guard) = self.ip_failures.lock() {
            guard.remove(&peer_ip);
        }
    }
}

fn sanitize_pin(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_digit()).take(6).collect()
}

/// Fills `buf` using the operating system's cryptographically secure random number generator.
fn fill_os_random(buf: &mut [u8]) {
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

fn generate_six_digit_pin() -> String {
    // Rejection sampling avoids modulo bias across 000000..=999999
    let threshold = u32::MAX - (u32::MAX % 1_000_000);
    loop {
        let mut raw = [0u8; 4];
        fill_os_random(&mut raw);
        let v = u32::from_le_bytes(raw);
        if v < threshold {
            let pin = v % 1_000_000;
            return format!("{pin:06}");
        }
    }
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
        if std::fs::write(path, json).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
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

    #[test]
    fn cross_connection_ip_lockout_blocks_pin_bruteforce() {
        let mgr = HostPairingManager::new(
            "WIN11-LOCKOUT".to_string(),
            true,
            Some("123456".to_string()),
        );
        let attacker_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 99));
        for attempt in 1..=MAX_FAILED_ATTEMPTS_PER_IP {
            let nonce = mgr.generate_nonce();
            let bad = compute_pin_proof("999999", &nonce, "attacker");
            let res = mgr.verify_auth_for_peer(attacker_ip, &nonce, "attacker", &bad);
            if attempt < MAX_FAILED_ATTEMPTS_PER_IP {
                assert_eq!(res.status, PairStatus::InvalidPin);
            } else {
                assert_eq!(res.status, PairStatus::LockedOut);
            }
        }
        // Even the valid PIN is rejected while locked out
        let nonce = mgr.generate_nonce();
        let valid = compute_pin_proof("123456", &nonce, "attacker");
        let locked_res = mgr.verify_auth_for_peer(attacker_ip, &nonce, "attacker", &valid);
        assert_eq!(locked_res.status, PairStatus::LockedOut);
    }
}
