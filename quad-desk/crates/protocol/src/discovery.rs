//! LAN Discovery protocol on UDP port `9940` (`QUAD_DESK_HELLO` broadcast + mDNS constants).

use serde::{Deserialize, Serialize};

use crate::{ProtocolError, VideoCodec, CONTROL_TCP_PORT, DISCOVERY_MAGIC, DISCOVERY_PROBE, MEDIA_UDP_PORT};

/// Standard mDNS / DNS-SD service type for optional zero-conf discovery alongside UDP broadcast.
pub const MDNS_SERVICE_TYPE: &str = "_quaddesk._udp.local.";

/// Discovery beacon broadcast by `host-windows` on UDP port `9940` and sent in response to
/// `QUAD_DESK_PROBE`.
///
/// Wire format (UTF-8 pipe-delimited for easy inspection & cross-language parsing):
/// `QUAD_DESK_HELLO|<hostname>|<control_port>|<media_port>|<monitor_count>|<codecs>[|<host_ip>]`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryBeacon {
    pub hostname: String,
    pub host_ip: Option<String>,
    pub control_port: u16,
    pub media_port: u16,
    pub monitor_count: u8,
    pub codecs: Vec<VideoCodec>,
}

impl DiscoveryBeacon {
    pub fn format_wire(&self) -> String {
        let codec_list = self
            .codecs
            .iter()
            .map(|c| match c {
                VideoCodec::Hevc => "HEVC",
                VideoCodec::Av1 => "AV1",
            })
            .collect::<Vec<_>>()
            .join(",");

        match self.host_ip.as_deref().filter(|ip| !ip.is_empty()) {
            Some(ip) => format!(
                "{}|{}|{}|{}|{}|{}|{}",
                DISCOVERY_MAGIC,
                self.hostname,
                self.control_port,
                self.media_port,
                self.monitor_count,
                codec_list,
                ip
            ),
            None => format!(
                "{}|{}|{}|{}|{}|{}",
                DISCOVERY_MAGIC,
                self.hostname,
                self.control_port,
                self.media_port,
                self.monitor_count,
                codec_list
            ),
        }
    }

    pub fn parse_wire(text: &str, fallback_sender_ip: Option<&str>) -> Result<Self, ProtocolError> {
        let parts: Vec<&str> = text.trim().split('|').collect();
        if parts.first().copied() != Some(DISCOVERY_MAGIC) || parts.len() < 6 {
            return Err(ProtocolError::InvalidBeacon);
        }

        let codecs: Vec<VideoCodec> = parts[5]
            .split(',')
            .filter_map(|t| match t.trim().to_ascii_uppercase().as_str() {
                "HEVC" | "H265" | "H.265" => Some(VideoCodec::Hevc),
                "AV1" | "AV01" => Some(VideoCodec::Av1),
                _ => None,
            })
            .collect();

        let explicit_ip = parts
            .get(6)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        Ok(Self {
            hostname: parts[1].trim().to_string(),
            host_ip: explicit_ip.or_else(|| fallback_sender_ip.map(ToOwned::to_owned)),
            control_port: parts[2].parse().unwrap_or(CONTROL_TCP_PORT),
            media_port: parts[3].parse().unwrap_or(MEDIA_UDP_PORT),
            monitor_count: parts[4].parse().unwrap_or(1),
            codecs: if codecs.is_empty() {
                vec![VideoCodec::Hevc]
            } else {
                codecs
            },
        })
    }

    pub fn is_probe(payload: &[u8]) -> bool {
        core::str::from_utf8(payload)
            .map(|s| s.trim().starts_with(DISCOVERY_PROBE))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_beacon_round_trips_with_hostname_ip_and_monitor_count() {
        let beacon = DiscoveryBeacon {
            hostname: "WIN11-STUDIO".into(),
            host_ip: Some("192.168.1.42".into()),
            control_port: CONTROL_TCP_PORT,
            media_port: MEDIA_UDP_PORT,
            monitor_count: 4,
            codecs: vec![VideoCodec::Hevc, VideoCodec::Av1],
        };
        let wire = beacon.format_wire();
        assert!(wire.starts_with("QUAD_DESK_HELLO|WIN11-STUDIO|9941|9942|4|HEVC,AV1|192.168.1.42"));
        let parsed = DiscoveryBeacon::parse_wire(&wire, None).unwrap();
        assert_eq!(parsed, beacon);
    }

    #[test]
    fn discovery_beacon_falls_back_to_udp_sender_ip() {
        let wire = "QUAD_DESK_HELLO|DESK-PC|9941|9942|3|HEVC";
        let parsed = DiscoveryBeacon::parse_wire(wire, Some("10.0.0.15")).unwrap();
        assert_eq!(parsed.host_ip.as_deref(), Some("10.0.0.15"));
        assert_eq!(parsed.monitor_count, 3);
    }
}
