pub mod discovery;

pub use discovery::{
    discover_windows_host, discover_windows_hosts, parse_beacon_to_endpoint,
    DiscoveredHostEndpoint,
};
