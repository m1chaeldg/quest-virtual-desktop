pub mod config;
#[cfg(target_os = "android")]
pub mod mediacodec_decoder;
pub mod pipeline;
#[cfg(target_os = "android")]
pub mod surface_swapchain;

pub use config::{codec_mime_type, MonitorDecodeMetrics, MonitorDecodeSpec};
#[cfg(target_os = "android")]
pub use mediacodec_decoder::{DecodeDrainResult, ZeroCopyMediaCodecDecoder};
pub use pipeline::{
    MonitorVideoPipeline, MultiMonitorDecodeManager, VideoDecodeSink, VideoIngressAction,
};
#[cfg(target_os = "android")]
pub use pipeline::ZeroCopyMonitorSurface;
#[cfg(target_os = "android")]
pub use surface_swapchain::AndroidSurfaceSwapchain;
