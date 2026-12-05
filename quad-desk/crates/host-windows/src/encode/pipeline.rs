//! Per-Monitor Zero-Copy VRAM Encode Pipeline Manager (`EncodePipelineManager`).
//!
//! Coordinates per-monitor `VramBgraToNv12Converter` (`ID3D11VideoProcessor`) +
//! `AsicHardwareEncoder` (NVENC / AMF / QuickSync) instances on each monitor's own
//! `ID3D11Device`, keeping 3D shaders near 0% and exposing instant per-monitor
//! Keyframe-on-Demand triggers (`request_keyframe(monitor_id)`).

use std::collections::HashMap;

use quad_desk_protocol::{MonitorDescriptor, VideoCodec};
use tracing::info;

use crate::capture::duplicator::GpuCapturedFrame;
use crate::encode::asic_encoder::{AsicHardwareEncoder, EncodedAccessUnit, KeyframeTrigger};
use crate::encode::color_convert::VramBgraToNv12Converter;
use crate::encode::config::{GpuVendor, MonitorEncoderConfig};
use crate::encode::packetizer::packetize_video_access_unit;
use crate::error::HostError;

#[derive(Copy, Clone, Debug, Default)]
pub struct MonitorEncodeTelemetry {
    pub monitor_id: u8,
    pub frames_encoded: u64,
    pub idr_keyframes: u64,
    pub bytes_encoded: u64,
    pub udp_packets_emitted: u64,
    pub last_encode_time_us: u64,
}

#[cfg(windows)]
struct MonitorEncodeSlot {
    converter: VramBgraToNv12Converter,
    encoder: AsicHardwareEncoder,
    telemetry: MonitorEncodeTelemetry,
}

#[cfg(not(windows))]
struct MonitorEncodeSlot {
    _converter: VramBgraToNv12Converter,
    _encoder: AsicHardwareEncoder,
    telemetry: MonitorEncodeTelemetry,
}

pub struct EncodePipelineManager {
    codec: VideoCodec,
    fps: u32,
    override_bitrate_mbps: Option<u32>,
    monitor_meta: HashMap<u8, MonitorDescriptor>,
    triggers: HashMap<u8, KeyframeTrigger>,
    slots: HashMap<u8, MonitorEncodeSlot>,
}

impl EncodePipelineManager {
    pub fn new(codec: VideoCodec, fps: u32, override_bitrate_mbps: Option<u32>) -> Self {
        Self {
            codec,
            fps,
            override_bitrate_mbps,
            monitor_meta: HashMap::new(),
            triggers: HashMap::new(),
            slots: HashMap::new(),
        }
    }

    pub fn register_monitors(&mut self, monitors: &[MonitorDescriptor]) {
        for mon in monitors {
            self.monitor_meta.insert(mon.monitor_id, mon.clone());
            self.triggers
                .entry(mon.monitor_id)
                .or_insert_with(|| KeyframeTrigger::new(true));
        }
    }

    /// Returns a lock-free `KeyframeTrigger` handle that the TCP control channel can invoke
    /// whenever the Quest 3 client sends `ControlMessage::RequestKeyframe { monitor_id }`.
    pub fn keyframe_trigger(&mut self, monitor_id: u8) -> KeyframeTrigger {
        self.triggers
            .entry(monitor_id)
            .or_insert_with(|| KeyframeTrigger::new(true))
            .clone()
    }

    /// Immediately flags the given monitor to emit an IDR keyframe on the next encoded frame.
    pub fn request_keyframe(&mut self, monitor_id: u8) {
        self.keyframe_trigger(monitor_id).request_idr();
    }

    /// Releases a monitor's converter & ASIC encoder (e.g. when removed or resized).
    pub fn drop_monitor(&mut self, monitor_id: u8) {
        self.slots.remove(&monitor_id);
    }

    pub fn telemetry_snapshot(&self) -> Vec<MonitorEncodeTelemetry> {
        let mut out: Vec<_> = self.slots.values().map(|s| s.telemetry).collect();
        out.sort_by_key(|t| t.monitor_id);
        out
    }

    /// Runs the full zero-copy Section C pipeline for one captured VRAM frame:
    /// `BGRA8 (VRAM)` → `ID3D11VideoProcessor NV12 (VRAM)` → `NVENC/AMF/QSV ASIC` → MTU UDP chunks.
    #[cfg(windows)]
    pub fn encode_and_packetize(
        &mut self,
        captured: &GpuCapturedFrame,
        force_idr: bool,
    ) -> Result<Option<(EncodedAccessUnit, Vec<Vec<u8>>)>, HostError> {
        let monitor_id = captured.meta.monitor_id;
        let trigger = self.keyframe_trigger(monitor_id);

        if !self.slots.contains_key(&monitor_id) {
            let vendor = self
                .monitor_meta
                .get(&monitor_id)
                .map(|m| GpuVendor::from_adapter_name(&m.adapter_name))
                .unwrap_or(GpuVendor::Unknown);

            let cfg = MonitorEncoderConfig::recommended(
                monitor_id,
                self.codec,
                captured.meta.width,
                captured.meta.height,
                self.fps,
                vendor,
                self.override_bitrate_mbps,
            );

            let context = unsafe { captured.device.GetImmediateContext() }
                .map_err(|e| HostError::D3d11(format!("GetImmediateContext: {e}")))?;

            let converter = VramBgraToNv12Converter::new(
                &captured.device,
                &context,
                cfg.width,
                cfg.height,
                cfg.fps,
            )?;

            let encoder = AsicHardwareEncoder::new(cfg.clone(), &captured.device, trigger)?;

            info!(
                monitor_id,
                codec = ?cfg.codec,
                asic = cfg.vendor.asic_name(),
                tuning = cfg.vendor.ultra_low_latency_profile_label(),
                bitrate_mbps = cfg.bitrate_bps / 1_000_000,
                b_frames = cfg.b_frames,
                intra_refresh = cfg.intra_refresh_enabled,
                "Initialized zero-copy VRAM BGRA->NV12 + ASIC encoder"
            );

            self.slots.insert(
                monitor_id,
                MonitorEncodeSlot {
                    converter,
                    encoder,
                    telemetry: MonitorEncodeTelemetry {
                        monitor_id,
                        ..Default::default()
                    },
                },
            );
        }

        let slot = self.slots.get_mut(&monitor_id).unwrap();
        let nv12_tex = slot.converter.convert_bgra_to_nv12(&captured.texture)?;

        let Some(unit) = slot
            .encoder
            .encode_vram_nv12(&nv12_tex, captured.meta.timestamp_us, force_idr)?
        else {
            return Ok(None);
        };

        let packets = packetize_video_access_unit(&unit);
        slot.telemetry.frames_encoded += 1;
        if unit.is_idr_keyframe {
            slot.telemetry.idr_keyframes += 1;
        }
        slot.telemetry.bytes_encoded += unit.nal_bytes.len() as u64;
        slot.telemetry.udp_packets_emitted += packets.len() as u64;
        slot.telemetry.last_encode_time_us = unit.encode_time_us;

        Ok(Some((unit, packets)))
    }

    #[cfg(not(windows))]
    pub fn encode_and_packetize(
        &mut self,
        _captured: &GpuCapturedFrame,
        _force_idr: bool,
    ) -> Result<Option<(EncodedAccessUnit, Vec<Vec<u8>>)>, HostError> {
        Err(HostError::UnsupportedPlatform)
    }
}
