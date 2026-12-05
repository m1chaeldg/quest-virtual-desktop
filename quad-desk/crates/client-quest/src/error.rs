//! Error types for the native Meta Quest 3 OpenXR client (`quad-desk-client-quest`).

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("failed to load OpenXR loader library (libopenxr_loader.so): {0}")]
    LoaderUnavailable(String),

    #[error("failed to initialize Android OpenXR loader (xrInitializeLoaderKHR): {0}")]
    AndroidLoaderInit(String),

    #[error("required OpenXR extension missing on this runtime: {0}")]
    MissingRequiredExtension(&'static str),

    #[error("no supported OpenXR graphics binding extension available (need XR_KHR_vulkan_enable2 or XR_KHR_opengl_es_enable)")]
    NoSupportedGraphicsExtension,

    #[error("OpenXR call failed: {0}")]
    OpenXr(#[from] openxr::sys::Result),

    #[error("OpenXR entry point `{0}` could not be resolved via xrGetInstanceProcAddr")]
    MissingProcAddr(&'static str),

    #[error("JNI bridge error: {0}")]
    Jni(String),

    #[error("Android surface swapchain creation failed: {0}")]
    SurfaceSwapchain(String),

    #[error("AMediaCodec hardware decoder error: {0}")]
    MediaCodec(String),

    #[error("monitor {0} is not registered in the active decode pipeline")]
    MonitorNotFound(u8),

    #[error("low-latency audio playback error: {0}")]
    Audio(String),

    #[error("Android native runtime error: {0}")]
    Android(String),
}
