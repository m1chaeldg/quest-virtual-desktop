//! Local Per-Host Spatial Layout & Pairing Token Persistence for Meta Quest 3.
//!
//! Uses a lightweight line-based format (zero extra crate dependencies) to save and restore
//! per-host monitor arc layouts (distance, yaw, width, height, curved toggle) and paired 32-byte
//! host authentication tokens across sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use quad_desk_protocol::{from_hex, to_hex, SpatialQuadLayout, PAIR_TOKEN_BYTES};

#[derive(Clone, Debug, Default)]
pub struct SavedHostRecord {
    pub pairing_token: Option<[u8; PAIR_TOKEN_BYTES]>,
    pub layouts: Vec<SpatialQuadLayout>,
}

/// Persistent per-host spatial layout & pairing token store on Quest 3 internal storage.
#[derive(Clone, Debug)]
pub struct HostLayoutStore {
    path: PathBuf,
    records: HashMap<String, SavedHostRecord>,
}

impl HostLayoutStore {
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let mut records: HashMap<String, SavedHostRecord> = HashMap::new();

        if let Ok(raw) = std::fs::read_to_string(&path) {
            for line in raw.lines() {
                let parts: Vec<&str> = line.split('|').collect();
                match parts.as_slice() {
                    ["TOKEN", host_id, hex] => {
                        if let Some(bytes) = from_hex(hex) {
                            if bytes.len() == PAIR_TOKEN_BYTES {
                                let mut arr = [0u8; PAIR_TOKEN_BYTES];
                                arr.copy_from_slice(&bytes);
                                records.entry((*host_id).to_string()).or_default().pairing_token =
                                    Some(arr);
                            }
                        }
                    }
                    ["LAYOUT", host_id, mon_id, dist, yaw, w, h, curved] => {
                        if let (Ok(id), Ok(d), Ok(y), Ok(wm), Ok(hm)) = (
                            mon_id.parse::<u8>(),
                            dist.parse::<f32>(),
                            yaw.parse::<f32>(),
                            w.parse::<f32>(),
                            h.parse::<f32>(),
                        ) {
                            let entry = records.entry((*host_id).to_string()).or_default();
                            entry.layouts.retain(|l| l.monitor_id != id);
                            entry.layouts.push(SpatialQuadLayout {
                                monitor_id: id,
                                distance_m: d,
                                yaw_deg: y,
                                width_m: wm,
                                height_m: hm,
                                curved_cylinder: *curved == "1",
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        Self { path, records }
    }

    pub fn pairing_token(&self, host_id: &str) -> Option<[u8; PAIR_TOKEN_BYTES]> {
        self.records.get(host_id).and_then(|r| r.pairing_token)
    }

    pub fn is_trusted_host(&self, host_id: &str) -> bool {
        self.pairing_token(host_id).is_some()
    }

    pub fn trusted_host_count(&self) -> usize {
        self.records
            .values()
            .filter(|r| r.pairing_token.is_some())
            .count()
    }

    /// Evaluates whether the Quest 3 client may auto-connect to a discovered endpoint.
    ///
    /// Permits automatic connections ONLY to:
    /// 1. Local USB-C ADB loopback (`127.0.0.1` / `::1`), OR
    /// 2. A LAN host that was previously paired and has a saved 32-byte token in `HostLayoutStore`.
    ///
    /// Unpaired LAN UDP broadcast beacons are strictly rejected so a rogue device on shared Wi-Fi
    /// cannot hijack the Quest 3 client.
    pub fn auto_connect_credentials_for(
        &self,
        control_addr: std::net::SocketAddr,
        hostname: &str,
    ) -> Option<crate::interaction::PairingCredentials> {
        let saved_token = self.pairing_token(hostname);
        if control_addr.ip().is_loopback() {
            return Some(crate::interaction::PairingCredentials {
                client_id: "quest3-openxr".to_string(),
                saved_token,
                pin_code: None,
                expected_host_id: saved_token.map(|_| hostname.to_string()),
            });
        }
        saved_token.map(|token| crate::interaction::PairingCredentials {
            client_id: "quest3-openxr".to_string(),
            saved_token: Some(token),
            pin_code: None,
            expected_host_id: Some(hostname.to_string()),
        })
    }

    pub fn saved_layouts(&self, host_id: &str) -> Option<&[SpatialQuadLayout]> {
        self.records
            .get(host_id)
            .filter(|r| !r.layouts.is_empty())
            .map(|r| r.layouts.as_slice())
    }

    pub fn save_pairing_token(&mut self, host_id: &str, token: [u8; PAIR_TOKEN_BYTES]) {
        self.records
            .entry(host_id.to_string())
            .or_default()
            .pairing_token = Some(token);
        let _ = self.flush();
    }

    pub fn save_layouts(&mut self, host_id: &str, layouts: Vec<SpatialQuadLayout>) {
        self.records
            .entry(host_id.to_string())
            .or_default()
            .layouts = layouts;
        let _ = self.flush();
    }

    pub fn flush(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for (host_id, rec) in &self.records {
            let safe_host = host_id.replace(['|', '\n', '\r'], "_");
            if let Some(tok) = rec.pairing_token {
                out.push_str(&format!("TOKEN|{}|{}\n", safe_host, to_hex(&tok)));
            }
            for l in &rec.layouts {
                out.push_str(&format!(
                    "LAYOUT|{}|{}|{:.4}|{:.4}|{:.4}|{:.4}|{}\n",
                    safe_host,
                    l.monitor_id,
                    l.distance_m,
                    l.yaw_deg,
                    l.width_m,
                    l.height_m,
                    if l.curved_cylinder { 1 } else { 0 }
                ));
            }
        }
        std::fs::write(&self.path, out)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_token_store_round_trips() {
        let tmp = std::env::temp_dir().join("quaddesk_layout_store_test.txt");
        let _ = std::fs::remove_file(&tmp);

        let mut store = HostLayoutStore::load(&tmp);
        store.save_pairing_token("WIN11-MAIN", [0x5Au8; 32]);
        store.save_layouts(
            "WIN11-MAIN",
            vec![SpatialQuadLayout {
                monitor_id: 0,
                distance_m: 1.45,
                yaw_deg: -12.5,
                width_m: 1.35,
                height_m: 0.76,
                curved_cylinder: true,
            }],
        );

        let reloaded = HostLayoutStore::load(&tmp);
        assert_eq!(reloaded.pairing_token("WIN11-MAIN"), Some([0x5Au8; 32]));
        assert!(reloaded.is_trusted_host("WIN11-MAIN"));
        assert!(!reloaded.is_trusted_host("ROGUE-LAPTOP"));

        // Auto-connect policy: reject unpaired LAN beacons, allow paired LAN host and USB loopback
        let lan_rogue: std::net::SocketAddr = "192.168.1.99:9941".parse().unwrap();
        assert!(reloaded
            .auto_connect_credentials_for(lan_rogue, "ROGUE-LAPTOP")
            .is_none());

        let lan_trusted: std::net::SocketAddr = "192.168.1.42:9941".parse().unwrap();
        let trusted_creds = reloaded
            .auto_connect_credentials_for(lan_trusted, "WIN11-MAIN")
            .expect("previously paired LAN host must be allowed");
        assert_eq!(trusted_creds.saved_token, Some([0x5Au8; 32]));
        assert_eq!(
            trusted_creds.expected_host_id.as_deref(),
            Some("WIN11-MAIN")
        );

        let usb_loopback: std::net::SocketAddr = "127.0.0.1:9941".parse().unwrap();
        assert!(reloaded
            .auto_connect_credentials_for(usb_loopback, "WIN11-USB")
            .is_some());

        let layouts = reloaded.saved_layouts("WIN11-MAIN").unwrap();
        assert_eq!(layouts.len(), 1);
        assert!(layouts[0].curved_cylinder);
        assert!((layouts[0].distance_m - 1.45).abs() < 0.001);

        let _ = std::fs::remove_file(&tmp);
    }
}
