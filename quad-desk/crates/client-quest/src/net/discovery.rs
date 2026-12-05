//! UDP Port `9940` LAN Host Discovery (`QUAD_DESK_PROBE` → `QUAD_DESK_HELLO`) for `client-quest`.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use quad_desk_protocol::{
    DiscoveryBeacon, VideoCodec, DISCOVERY_PROBE, DISCOVERY_UDP_PORT,
};

use crate::error::ClientError;

/// Resolved Windows 11 host endpoint discovered over local 5 GHz / 6 GHz Wi-Fi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredHostEndpoint {
    pub hostname: String,
    pub control_addr: SocketAddr,
    pub media_port: u16,
    pub monitor_count: u8,
    pub codecs: Vec<VideoCodec>,
}

/// Broadcasts `QUAD_DESK_PROBE` on UDP `9940` and collects all unique `QUAD_DESK_HELLO`
/// beacons received within `timeout` so a rogue LAN beacon cannot shadow a paired host.
pub fn discover_windows_hosts(timeout: Duration) -> Result<Vec<DiscoveredHostEndpoint>, ClientError> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|e| ClientError::Android(format!("bind UDP discovery probe socket: {e}")))?;
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(120)));

    let broadcast_addr = SocketAddr::from(([255, 255, 255, 255], DISCOVERY_UDP_PORT));
    let deadline = Instant::now() + timeout;
    let mut last_probe = Instant::now() - Duration::from_secs(2);
    let mut buf = [0u8; 512];
    let mut endpoints: Vec<DiscoveredHostEndpoint> = Vec::new();

    while Instant::now() < deadline {
        if last_probe.elapsed() >= Duration::from_millis(600) {
            let _ = socket.send_to(DISCOVERY_PROBE.as_bytes(), broadcast_addr);
            last_probe = Instant::now();
        }

        if let Ok((len, peer)) = socket.recv_from(&mut buf) {
            if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                if let Some(endpoint) = parse_beacon_to_endpoint(text, peer.ip()) {
                    if !endpoints
                        .iter()
                        .any(|e| e.control_addr == endpoint.control_addr && e.hostname == endpoint.hostname)
                    {
                        endpoints.push(endpoint);
                    }
                }
            }
        }
    }

    Ok(endpoints)
}

/// Broadcasts `QUAD_DESK_PROBE` on UDP `9940` and returns the first `QUAD_DESK_HELLO` beacon.
pub fn discover_windows_host(timeout: Duration) -> Result<Option<DiscoveredHostEndpoint>, ClientError> {
    Ok(discover_windows_hosts(timeout)?.into_iter().next())
}

pub fn parse_beacon_to_endpoint(text: &str, sender_ip: IpAddr) -> Option<DiscoveredHostEndpoint> {
    let fallback = sender_ip.to_string();
    let beacon = DiscoveryBeacon::parse_wire(text, Some(&fallback)).ok()?;
    let resolved_ip: IpAddr = beacon
        .host_ip
        .as_deref()
        .and_then(|s| s.parse().ok())
        .unwrap_or(sender_ip);
    Some(DiscoveredHostEndpoint {
        hostname: beacon.hostname,
        control_addr: SocketAddr::new(resolved_ip, beacon.control_port),
        media_port: beacon.media_port,
        monitor_count: beacon.monitor_count,
        codecs: beacon.codecs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn parses_windows_host_beacon_with_explicit_lan_ip() {
        let wire = "QUAD_DESK_HELLO|WIN11-QUADDESK|9941|9942|1|HEVC,AV1|192.168.1.42";
        let ep = parse_beacon_to_endpoint(wire, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))).unwrap();
        assert_eq!(ep.hostname, "WIN11-QUADDESK");
        assert_eq!(ep.control_addr, "192.168.1.42:9941".parse().unwrap());
        assert_eq!(ep.media_port, 9942);
        assert_eq!(ep.monitor_count, 1);
    }
}
