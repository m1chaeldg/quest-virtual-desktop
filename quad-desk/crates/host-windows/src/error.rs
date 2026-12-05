use thiserror::Error;

#[derive(Debug, Error)]
pub enum HostError {
    #[error("DXGI error: {0}")]
    Dxgi(String),

    #[error("Direct3D 11 error: {0}")]
    D3d11(String),

    #[error("hardware video encoder error: {0}")]
    Encoder(String),

    #[error("WASAPI / Opus audio error: {0}")]
    Audio(String),

    #[error("no fixed-function ASIC hardware encoder available for {codec} on {vendor}")]
    NoHardwareEncoder { codec: String, vendor: String },

    #[error("DXGI output duplication access lost (fast recovery candidate)")]
    AccessLost,

    #[error("DXGI output geometry or format changed ({old_w}x{old_h} -> {new_w}x{new_h})")]
    GeometryChanged {
        old_w: u32,
        old_h: u32,
        new_w: u32,
        new_h: u32,
    },

    #[error("Win32 error: {0}")]
    Win32(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("no active desktop monitors were returned by IDXGIOutput enumeration")]
    NoActiveMonitors,

    #[error("invalid virtual display configuration: {0}")]
    InvalidConfig(String),

    #[error("host-windows DXGI & WM_DISPLAYCHANGE APIs require Windows 11")]
    UnsupportedPlatform,
}
