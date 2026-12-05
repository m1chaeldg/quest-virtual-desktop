//! Configuration, MIME mapping, `XrSwapchainCreateInfo` builder, and telemetry types
//! for zero-copy `AMediaCodec` → `XR_KHR_android_surface_swapchain` decoding.

use openxr::sys as xr_sys;
use quad_desk_protocol::{HandshakeMonitorInfo, VideoCodec};

/// Per-monitor hardware video decode specification negotiated via TCP `:9941` handshake.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MonitorDecodeSpec {
    pub monitor_id: u8,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u16,
    pub codec: VideoCodec,
    /// Requests Android API 30+ `low-latency` and Qualcomm XR2 low-latency decoder flags.
    pub low_latency: bool,
}

impl MonitorDecodeSpec {
    pub fn from_handshake(info: HandshakeMonitorInfo, codec: VideoCodec) -> Self {
        Self {
            monitor_id: info.monitor_id,
            width: info.width as u32,
            height: info.height as u32,
            refresh_hz: info.refresh_hz.max(60),
            codec,
            low_latency: true,
        }
    }

    pub fn mime_type(self) -> &'static str {
        codec_mime_type(self.codec)
    }

    /// Builds the OpenXR `XrSwapchainCreateInfo` required by `xrCreateSwapchainAndroidSurfaceKHR`.
    ///
    /// Per the Khronos `XR_KHR_android_surface_swapchain` specification:
    /// - `format` MUST be `0` (Android `Surface` negotiates its own hardware buffer format)
    /// - `sample_count`, `face_count`, `array_size`, and `mip_count` are `1`
    /// - `usage_flags` includes `SAMPLED_BIT` so the OpenXR compositor can sample the decoded frame
    pub fn to_android_surface_swapchain_create_info(self) -> xr_sys::SwapchainCreateInfo {
        xr_sys::SwapchainCreateInfo {
            ty: xr_sys::SwapchainCreateInfo::TYPE,
            next: core::ptr::null(),
            create_flags: xr_sys::SwapchainCreateFlags::EMPTY,
            usage_flags: xr_sys::SwapchainUsageFlags::SAMPLED
                | xr_sys::SwapchainUsageFlags::COLOR_ATTACHMENT,
            format: 0,
            sample_count: 1,
            width: self.width.max(16),
            height: self.height.max(16),
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        }
    }
}

/// Maps QuadDesk wire codec enum to Android NDK `AMediaCodec` MIME type string.
pub fn codec_mime_type(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::Hevc => "video/hevc",
        VideoCodec::Av1 => "video/av01",
    }
}

/// Live decode & presentation telemetry per monitor.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorDecodeMetrics {
    pub frames_submitted: u64,
    pub frames_rendered_to_surface: u64,
    pub stale_frames_dropped: u64,
    pub idr_requests_triggered: u64,
    pub last_submitted_pts_us: u64,
    pub last_rendered_pts_us: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_surface_swapchain_create_info_follows_khronos_spec() {
        let spec = MonitorDecodeSpec {
            monitor_id: 0,
            width: 2560,
            height: 1440,
            refresh_hz: 60,
            codec: VideoCodec::Hevc,
            low_latency: true,
        };
        let info = spec.to_android_surface_swapchain_create_info();
        assert_eq!(info.format, 0);
        assert_eq!(info.width, 2560);
        assert_eq!(info.height, 1440);
        assert_eq!(info.sample_count, 1);
        assert_eq!(info.face_count, 1);
        assert_eq!(info.array_size, 1);
        assert_eq!(info.mip_count, 1);
        assert!(info.usage_flags.contains(xr_sys::SwapchainUsageFlags::SAMPLED));
        assert_eq!(spec.mime_type(), "video/hevc");
        assert_eq!(codec_mime_type(VideoCodec::Av1), "video/av01");
    }
}
