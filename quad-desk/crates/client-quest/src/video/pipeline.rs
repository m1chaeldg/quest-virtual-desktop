//! Section 4B Multi-Monitor Zero-Copy Decode Pipeline.
//!
//! Connects UDP `:9942` `MediaPacketHeader` video chunks → `quad_desk_protocol::FrameReassembler`
//! → `ZeroCopyMediaCodecDecoder` → `AndroidSurfaceSwapchain` (`XrSwapchain`) with zero shader
//! copies, automatic IDR keyframe-on-demand recovery, and strict drop-order safety.

use std::collections::BTreeMap;

use quad_desk_protocol::{
    FrameReassembler, MediaPacketHeader, ReassembledFrame, ReassemblyOutcome, MEDIA_HEADER_BYTES,
};

use crate::error::ClientError;
use crate::video::config::{MonitorDecodeMetrics, MonitorDecodeSpec};

#[cfg(target_os = "android")]
use {
    crate::video::mediacodec_decoder::ZeroCopyMediaCodecDecoder,
    crate::video::surface_swapchain::AndroidSurfaceSwapchain,
    crate::xr::QuestXrInstance,
    openxr as xr,
    quad_desk_protocol::{HandshakeMonitorInfo, VideoCodec},
};

/// Result of pushing a single UDP `:9942` video datagram into `MultiMonitorDecodeManager`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VideoIngressAction {
    /// Chunk buffered; waiting for remaining fragments of the frame.
    Pending,
    /// Complete frame decoded and released (`render = true`) directly into the OpenXR `XrSwapchain`.
    DecodedAndRendered { monitor_id: u8, pts_us: u64 },
    /// Complete frame queued into `AMediaCodec`; output surface will update on next drain.
    DecodedQueued { monitor_id: u8, pts_us: u64 },
    /// Fragment loss detected: send `CompactControlPacket::RequestKeyframe { monitor_id }` over TCP `:9941`.
    RequestIdrKeyframe { monitor_id: u8 },
    /// Packet was non-video, malformed, stale while waiting for IDR, or for an unknown monitor.
    Ignored,
}

/// Abstract hardware decode sink so the multi-monitor UDP reassembly & IDR state machine can be
/// unit-tested on any host OS while binding directly to `AMediaCodec` + `XrSwapchain` on Quest 3.
pub trait VideoDecodeSink {
    /// Submits a reassembled NAL access unit and drains/renders the latest decoded surface frame.
    /// Returns `Ok(Some(rendered_pts_us))` if a frame was rendered to the swapchain Surface.
    fn submit_and_render(&mut self, frame: &ReassembledFrame) -> Result<Option<u64>, ClientError>;

    /// Called when UDP packet loss requires an IDR keyframe so the decoder can flush stale refs.
    fn on_packet_loss_flush(&mut self) -> Result<(), ClientError> {
        Ok(())
    }
}

/// Android Quest 3 zero-copy surface + hardware decoder pair for a single `monitor_id`.
///
/// Field declaration order is **security/safety-critical**:
/// Rust drops struct fields in declaration order, so `decoder` (`AMediaCodec_stop` + `delete`)
/// is ALWAYS torn down BEFORE `swapchain` (`ANativeWindow_release` + `xrDestroySwapchain`).
#[cfg(target_os = "android")]
pub struct ZeroCopyMonitorSurface {
    decoder: ZeroCopyMediaCodecDecoder,
    swapchain: AndroidSurfaceSwapchain,
}

#[cfg(target_os = "android")]
impl ZeroCopyMonitorSurface {
    /// Runs the full Section 4B initialization sequence for one `monitor_id`:
    /// 1. `xrCreateSwapchainAndroidSurfaceKHR` → `(XrSwapchain, jobject Surface)`
    /// 2. `ANativeWindow_fromSurface` → `ANativeWindow`
    /// 3. `AMediaCodec_configure(..., native_window, ...)` + `AMediaCodec_start`
    pub fn create(
        xr_instance: &QuestXrInstance,
        session: xr::sys::Session,
        spec: MonitorDecodeSpec,
    ) -> Result<Self, ClientError> {
        let swapchain = AndroidSurfaceSwapchain::create(xr_instance, session, spec)?;
        let decoder = unsafe { ZeroCopyMediaCodecDecoder::new(spec, swapchain.native_window_ptr())? };
        Ok(Self { decoder, swapchain })
    }

    /// Raw OpenXR `XrSwapchain` handle to reference directly in `XrCompositionLayerQuad` /
    /// `XrCompositionLayerCylinderKHR`.
    pub fn raw_swapchain(&self) -> xr::sys::Swapchain {
        self.swapchain.raw_swapchain()
    }

    pub fn resolution(&self) -> (u32, u32) {
        self.swapchain.resolution()
    }

    /// Drains any decoded output buffers ready from `AMediaCodec` right before `xrEndFrame`
    /// without needing a new input frame (useful on frame-paced compositor ticks).
    pub fn poll_render_latest(&mut self) -> Result<Option<u64>, ClientError> {
        let res = self.decoder.drain_and_render_latest(0)?;
        Ok(res.rendered_pts_us)
    }
}

#[cfg(target_os = "android")]
impl VideoDecodeSink for ZeroCopyMonitorSurface {
    fn submit_and_render(&mut self, frame: &ReassembledFrame) -> Result<Option<u64>, ClientError> {
        let queued = self.decoder.submit_access_unit(
            &frame.payload,
            frame.timestamp_us,
            frame.is_idr_keyframe,
            4_000,
        )?;
        // Drain decoded output immediately; AMediaCodec_releaseOutputBuffer(..., true) writes
        // directly into the XrSwapchain Surface with zero Adreno GPU copies.
        let drain_timeout = if queued { 1_000 } else { 0 };
        let res = self.decoder.drain_and_render_latest(drain_timeout)?;
        Ok(res.rendered_pts_us)
    }

    fn on_packet_loss_flush(&mut self) -> Result<(), ClientError> {
        self.decoder.flush()
    }
}

/// Per-monitor UDP reassembler + zero-copy hardware decode sink + IDR recovery state.
pub struct MonitorVideoPipeline<S: VideoDecodeSink> {
    spec: MonitorDecodeSpec,
    reassembler: FrameReassembler,
    sink: S,
    awaiting_idr: bool,
    metrics: MonitorDecodeMetrics,
}

impl<S: VideoDecodeSink> MonitorVideoPipeline<S> {
    pub fn new(spec: MonitorDecodeSpec, sink: S) -> Self {
        Self {
            spec,
            reassembler: FrameReassembler::new(spec.monitor_id),
            sink,
            awaiting_idr: true,
            metrics: MonitorDecodeMetrics::default(),
        }
    }

    pub fn spec(&self) -> MonitorDecodeSpec {
        self.spec
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    pub fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    pub fn metrics(&self) -> MonitorDecodeMetrics {
        self.metrics
    }

    pub fn is_awaiting_idr(&self) -> bool {
        self.awaiting_idr
    }

    /// Feeds one parsed UDP video packet (`MediaPacketHeader` + chunk payload) into the monitor
    /// reassembler and immediately decodes/renders completed frames into the swapchain Surface.
    pub fn push_packet(
        &mut self,
        header: MediaPacketHeader,
        payload: &[u8],
    ) -> Result<VideoIngressAction, ClientError> {
        match self.reassembler.push_packet(header, payload) {
            ReassemblyOutcome::Pending => Ok(VideoIngressAction::Pending),

            ReassemblyOutcome::DroppedAndNeedsIdr { monitor_id, .. } => {
                self.awaiting_idr = true;
                self.metrics.idr_requests_triggered += 1;
                let _ = self.sink.on_packet_loss_flush();
                Ok(VideoIngressAction::RequestIdrKeyframe { monitor_id })
            }

            ReassemblyOutcome::Complete(frame) => {
                // While recovering from packet loss or cold start, skip P-frames until a clean IDR arrives.
                if self.awaiting_idr && !frame.is_idr_keyframe {
                    self.metrics.stale_frames_dropped += 1;
                    return Ok(VideoIngressAction::Ignored);
                }
                self.awaiting_idr = false;
                self.metrics.frames_submitted += 1;
                self.metrics.last_submitted_pts_us = frame.timestamp_us;

                match self.sink.submit_and_render(&frame)? {
                    Some(rendered_pts_us) => {
                        self.metrics.frames_rendered_to_surface += 1;
                        self.metrics.last_rendered_pts_us = rendered_pts_us;
                        Ok(VideoIngressAction::DecodedAndRendered {
                            monitor_id: self.spec.monitor_id,
                            pts_us: rendered_pts_us,
                        })
                    }
                    None => Ok(VideoIngressAction::DecodedQueued {
                        monitor_id: self.spec.monitor_id,
                        pts_us: frame.timestamp_us,
                    }),
                }
            }
        }
    }
}

/// Manages all active virtual monitor zero-copy decode pipelines (e.g. 3–4 monitors on Quest 3).
pub struct MultiMonitorDecodeManager<S: VideoDecodeSink> {
    monitors: BTreeMap<u8, MonitorVideoPipeline<S>>,
}

impl<S: VideoDecodeSink> Default for MultiMonitorDecodeManager<S> {
    fn default() -> Self {
        Self {
            monitors: BTreeMap::new(),
        }
    }
}

impl<S: VideoDecodeSink> MultiMonitorDecodeManager<S> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_monitor(&mut self, spec: MonitorDecodeSpec, sink: S) {
        self.monitors
            .insert(spec.monitor_id, MonitorVideoPipeline::new(spec, sink));
    }

    pub fn remove_monitor(&mut self, monitor_id: u8) -> Option<MonitorVideoPipeline<S>> {
        self.monitors.remove(&monitor_id)
    }

    pub fn monitor(&self, monitor_id: u8) -> Option<&MonitorVideoPipeline<S>> {
        self.monitors.get(&monitor_id)
    }

    pub fn monitor_mut(&mut self, monitor_id: u8) -> Option<&mut MonitorVideoPipeline<S>> {
        self.monitors.get_mut(&monitor_id)
    }

    pub fn monitor_ids(&self) -> Vec<u8> {
        self.monitors.keys().copied().collect()
    }

    /// Parses a raw UDP `:9942` datagram (`[20-byte MediaPacketHeader][payload]`) and routes it
    /// to the matching `monitor_id` zero-copy decoder.
    pub fn push_udp_datagram(&mut self, datagram: &[u8]) -> Result<VideoIngressAction, ClientError> {
        let Ok(header) = MediaPacketHeader::from_le_bytes(datagram) else {
            return Ok(VideoIngressAction::Ignored);
        };
        if !header.is_video() {
            return Ok(VideoIngressAction::Ignored);
        }
        let payload = &datagram[MEDIA_HEADER_BYTES..];
        let Some(pipeline) = self.monitors.get_mut(&header.monitor_id) else {
            return Ok(VideoIngressAction::Ignored);
        };
        pipeline.push_packet(header, payload)
    }
}

#[cfg(target_os = "android")]
impl MultiMonitorDecodeManager<ZeroCopyMonitorSurface> {
    /// Creates one zero-copy `(XrSwapchain, ANativeWindow, AMediaCodec)` pipeline for every active
    /// monitor advertised by the Windows 11 host during the TCP `:9941` handshake.
    pub fn create_for_quest_session(
        xr_instance: &QuestXrInstance,
        session: xr::sys::Session,
        handshake_monitors: &[HandshakeMonitorInfo],
        negotiated_codec: VideoCodec,
    ) -> Result<Self, ClientError> {
        let mut manager = Self::new();
        for &mon in handshake_monitors {
            let spec = MonitorDecodeSpec::from_handshake(mon, negotiated_codec);
            let surface_pipeline = ZeroCopyMonitorSurface::create(xr_instance, session, spec)?;
            manager.register_monitor(spec, surface_pipeline);
        }
        Ok(manager)
    }

    /// Non-blocking drain across all active monitor decoders right before submitting OpenXR layers.
    pub fn poll_render_all(&mut self) -> Result<Vec<(u8, u64)>, ClientError> {
        let mut updated = Vec::new();
        for (&monitor_id, pipeline) in &mut self.monitors {
            if let Some(pts_us) = pipeline.sink_mut().poll_render_latest()? {
                pipeline.metrics.frames_rendered_to_surface += 1;
                pipeline.metrics.last_rendered_pts_us = pts_us;
                updated.push((monitor_id, pts_us));
            }
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::{fragment_video_nal, VideoCodec};

    #[derive(Default)]
    struct MockZeroCopySink {
        rendered_frames: Vec<(u32, u64, usize, bool)>,
        flushes: u32,
    }

    impl VideoDecodeSink for MockZeroCopySink {
        fn submit_and_render(&mut self, frame: &ReassembledFrame) -> Result<Option<u64>, ClientError> {
            self.rendered_frames.push((
                frame.frame_id,
                frame.timestamp_us,
                frame.payload.len(),
                frame.is_idr_keyframe,
            ));
            Ok(Some(frame.timestamp_us))
        }

        fn on_packet_loss_flush(&mut self) -> Result<(), ClientError> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn multi_monitor_pipeline_reassembles_out_of_order_and_recovers_with_idr() {
        let mut mgr = MultiMonitorDecodeManager::new();
        mgr.register_monitor(
            MonitorDecodeSpec {
                monitor_id: 0,
                width: 2560,
                height: 1440,
                refresh_hz: 60,
                codec: VideoCodec::Hevc,
                low_latency: true,
            },
            MockZeroCopySink::default(),
        );
        mgr.register_monitor(
            MonitorDecodeSpec {
                monitor_id: 1,
                width: 1920,
                height: 1080,
                refresh_hz: 60,
                codec: VideoCodec::Hevc,
                low_latency: true,
            },
            MockZeroCopySink::default(),
        );

        // Cold start: non-IDR P-frame on monitor 0 should be ignored until first IDR arrives
        let p_frame_before_idr = fragment_video_nal(0, 1, 10_000, false, &[0xAA; 400]);
        assert_eq!(
            mgr.push_udp_datagram(&p_frame_before_idr[0]).unwrap(),
            VideoIngressAction::Ignored
        );

        // Multi-chunk IDR keyframe on monitor 0 arriving out of order
        let idr_payload: Vec<u8> = (0..2600).map(|i| (i % 251) as u8).collect();
        let idr_chunks = fragment_video_nal(0, 2, 26_666, true, &idr_payload);
        assert_eq!(idr_chunks.len(), 3);
        assert_eq!(
            mgr.push_udp_datagram(&idr_chunks[2]).unwrap(),
            VideoIngressAction::Pending
        );
        assert_eq!(
            mgr.push_udp_datagram(&idr_chunks[0]).unwrap(),
            VideoIngressAction::Pending
        );
        assert_eq!(
            mgr.push_udp_datagram(&idr_chunks[1]).unwrap(),
            VideoIngressAction::DecodedAndRendered {
                monitor_id: 0,
                pts_us: 26_666
            }
        );

        // Skip frame 3 and deliver non-IDR frame 4 -> triggers flush + RequestIdrKeyframe
        let skipped = fragment_video_nal(0, 4, 60_000, false, &[0xBB; 300]);
        assert_eq!(
            mgr.push_udp_datagram(&skipped[0]).unwrap(),
            VideoIngressAction::RequestIdrKeyframe { monitor_id: 0 }
        );

        let mon0 = mgr.monitor(0).unwrap();
        assert_eq!(mon0.sink().flushes, 1);
        assert_eq!(mon0.sink().rendered_frames, vec![(2, 26_666, 2600, true)]);
        assert!(mon0.is_awaiting_idr());
    }
}
