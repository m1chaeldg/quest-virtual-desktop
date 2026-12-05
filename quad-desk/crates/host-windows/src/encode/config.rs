//! Per-monitor ASIC-only hardware video encoder configuration.
//!
//! Enforces QuadDesk's zero-3D-shader, ultra-low-latency streaming settings:
//! - Fixed-function encoder silicon only: NVENC (NVIDIA), AMF (AMD), QuickSync (Intel)
//! - Codec: HEVC (H.265) or AV1 (both hardware-decoded by Quest 3 Snapdragon XR2 Gen 2)
//! - Tuning: Ultra-Low Latency / Zero-Latency, 0 B-frames, Intra-Refresh enabled
//! - Bitrate: 15–25 Mbps per 1080p/1440p @ 60 Hz monitor (~50–75 Mbps for 3 monitors)

use quad_desk_protocol::VideoCodec;

use crate::error::HostError;

pub const MIN_BITRATE_MBPS: u32 = 15;
pub const MAX_BITRATE_MBPS: u32 = 25;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GpuVendor {
    NvidiaNvenc,
    AmdAmf,
    IntelQuickSync,
    Unknown,
}

impl GpuVendor {
    pub fn from_pci_vendor_id(vendor_id: u32) -> Self {
        match vendor_id {
            0x10DE => Self::NvidiaNvenc,
            0x1002 | 0x1022 => Self::AmdAmf,
            0x8086 => Self::IntelQuickSync,
            _ => Self::Unknown,
        }
    }

    pub fn from_adapter_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("rtx") || lower.contains("quadro") {
            Self::NvidiaNvenc
        } else if lower.contains("amd") || lower.contains("radeon") {
            Self::AmdAmf
        } else if lower.contains("intel") || lower.contains("arc") || lower.contains("uhd") || lower.contains("iris") {
            Self::IntelQuickSync
        } else {
            Self::Unknown
        }
    }

    pub fn asic_name(self) -> &'static str {
        match self {
            Self::NvidiaNvenc => "NVIDIA NVENC",
            Self::AmdAmf => "AMD AMF",
            Self::IntelQuickSync => "Intel QuickSync",
            Self::Unknown => "Hardware MFT ASIC",
        }
    }

    pub fn ultra_low_latency_profile_label(self) -> &'static str {
        match self {
            Self::NvidiaNvenc => "NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY",
            Self::AmdAmf => "AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY",
            Self::IntelQuickSync => "MFX_TARGETUSAGE_BEST_SPEED + LowDelay",
            Self::Unknown => "CODECAPI_AVLowLatencyMode",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorEncoderConfig {
    pub monitor_id: u8,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Target bitrate in bits/sec (default 18 Mbps @ 1080p, 24 Mbps @ 1440p).
    pub bitrate_bps: u32,
    /// Strictly 0 B-frames for zero reordering latency.
    pub b_frames: u32,
    /// Rolling Intra-Refresh enabled for smooth Wi-Fi packet-loss recovery.
    pub intra_refresh_enabled: bool,
    /// Period in frames for rolling intra-refresh wave (default 120 = 2s @ 60 Hz).
    pub intra_refresh_period_frames: u32,
    /// Ultra-Low Latency / Zero-Latency tuning.
    pub ultra_low_latency: bool,
    pub vendor: GpuVendor,
}

impl MonitorEncoderConfig {
    pub fn recommended(
        monitor_id: u8,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        vendor: GpuVendor,
        override_bitrate_mbps: Option<u32>,
    ) -> Self {
        let default_mbps = if width >= 2560 || height >= 1440 {
            24
        } else {
            18
        };
        let mbps = override_bitrate_mbps
            .unwrap_or(default_mbps)
            .clamp(MIN_BITRATE_MBPS, MAX_BITRATE_MBPS);

        Self {
            monitor_id,
            codec,
            width,
            height,
            fps: fps.clamp(30, 120),
            bitrate_bps: mbps * 1_000_000,
            b_frames: 0,
            intra_refresh_enabled: true,
            intra_refresh_period_frames: fps.clamp(30, 120) * 2,
            ultra_low_latency: true,
            vendor,
        }
    }

    pub fn validate(&self) -> Result<(), HostError> {
        if self.b_frames != 0 {
            return Err(HostError::InvalidConfig(
                "QuadDesk requires 0 B-frames for ultra-low-latency streaming".into(),
            ));
        }
        if self.width < 320 || self.height < 240 || (self.width % 2 != 0) || (self.height % 2 != 0) {
            return Err(HostError::InvalidConfig(format!(
                "NV12 hardware encode requires even dimensions >= 320x240, got {}x{}",
                self.width, self.height
            )));
        }
        if self.bitrate_bps < 5_000_000 || self.bitrate_bps > 100_000_000 {
            return Err(HostError::InvalidConfig(format!(
                "bitrate {} bps out of supported range",
                self.bitrate_bps
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_15_to_25_mbps_and_zero_b_frames() {
        let fhd = MonitorEncoderConfig::recommended(
            0,
            VideoCodec::Hevc,
            1920,
            1080,
            60,
            GpuVendor::NvidiaNvenc,
            None,
        );
        assert_eq!(fhd.bitrate_bps, 18_000_000);
        assert_eq!(fhd.b_frames, 0);
        assert!(fhd.ultra_low_latency);
        assert!(fhd.intra_refresh_enabled);
        assert!(fhd.validate().is_ok());

        let qhd = MonitorEncoderConfig::recommended(
            1,
            VideoCodec::Av1,
            2560,
            1440,
            60,
            GpuVendor::AmdAmf,
            None,
        );
        assert_eq!(qhd.bitrate_bps, 24_000_000);
        // 3 monitors @ 24 Mbps = 72 Mbps (inside 50–75 Mbps 5/6 GHz Wi-Fi budget)
        assert_eq!(qhd.bitrate_bps * 3, 72_000_000);
    }

    #[test]
    fn detects_gpu_vendors_from_pci_ids_and_names() {
        assert_eq!(GpuVendor::from_pci_vendor_id(0x10DE), GpuVendor::NvidiaNvenc);
        assert_eq!(GpuVendor::from_pci_vendor_id(0x1002), GpuVendor::AmdAmf);
        assert_eq!(GpuVendor::from_pci_vendor_id(0x8086), GpuVendor::IntelQuickSync);
        assert_eq!(
            GpuVendor::from_adapter_name("NVIDIA GeForce RTX 4090"),
            GpuVendor::NvidiaNvenc
        );
    }
}
