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
        std::fs::write(&self.path, out)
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
        let layouts = reloaded.saved_layouts("WIN11-MAIN").unwrap();
        assert_eq!(layouts.len(), 1);
        assert!(layouts[0].curved_cylinder);
        assert!((layouts[0].distance_m - 1.45).abs() < 0.001);

        let _ = std::fs::remove_file(&tmp);
    }
}
