//! Section 4B (Steps 3–4): Zero-copy Android NDK `AMediaCodec` (`video/hevc` / `video/av01`)
//! configured directly against an `ANativeWindow` backed by `XR_KHR_android_surface_swapchain`.
//!
//! When a decoded frame is ready, `AMediaCodec_releaseOutputBuffer(codec, idx, true)` hands the
//! hardware-decoded buffer directly to the OpenXR compositor swapchain with zero Adreno GPU
//! shader copies.

use std::ffi::CString;

use ndk_sys as media;
use tracing::{debug, info, warn};

use crate::error::ClientError;
use crate::video::config::{MonitorDecodeMetrics, MonitorDecodeSpec};

const INFO_TRY_AGAIN_LATER: isize = -1;
const INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;

/// Outcome of draining ready output buffers from `AMediaCodec`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodeDrainResult {
    /// Host QPC presentation timestamp (`timestamp_us`) of the frame rendered to the OpenXR Surface.
    pub rendered_pts_us: Option<u64>,
    /// Number of older queued frames skipped (`render = false`) to stay at minimum latency.
    pub dropped_stale_frames: u32,
}

/// Hardware `AMediaCodec` decoder bound directly to an OpenXR `ANativeWindow` Surface.
pub struct ZeroCopyMediaCodecDecoder {
    spec: MonitorDecodeSpec,
    codec: *mut media::AMediaCodec,
    started: bool,
    metrics: MonitorDecodeMetrics,
}

// SAFETY: Access to `ZeroCopyMediaCodecDecoder` is serialized by its owning monitor pipeline thread
// or mutex; NDK `AMediaCodec*` handles are thread-safe to move across threads.
unsafe impl Send for ZeroCopyMediaCodecDecoder {}

impl ZeroCopyMediaCodecDecoder {
    /// Creates, configures (`AMediaCodec_configure(..., native_window, ...)`), and starts an
    /// Android hardware HEVC or AV1 decoder targeting `native_window_ptr` directly.
    ///
    /// # Safety
    /// `native_window_ptr` must be a valid `ANativeWindow*` that outlives this decoder instance.
    pub unsafe fn new(
        spec: MonitorDecodeSpec,
        native_window_ptr: *mut media::ANativeWindow,
    ) -> Result<Self, ClientError> {
        if native_window_ptr.is_null() {
            return Err(ClientError::MediaCodec(
                "native_window_ptr is null".to_string(),
            ));
        }

        let mime = CString::new(spec.mime_type())
            .map_err(|e| ClientError::MediaCodec(format!("invalid mime: {e}")))?;

        let codec = media::AMediaCodec_createDecoderByType(mime.as_ptr());
        if codec.is_null() {
            return Err(ClientError::MediaCodec(format!(
                "AMediaCodec_createDecoderByType({}) returned null",
                spec.mime_type()
            )));
        }

        let format = media::AMediaFormat_new();
        if format.is_null() {
            media::AMediaCodec_delete(codec);
            return Err(ClientError::MediaCodec(
                "AMediaFormat_new returned null".to_string(),
            ));
        }

        // Standard required video format keys
        set_format_string(format, c"mime", &mime);
        set_format_i32(format, c"width", spec.width as i32);
        set_format_i32(format, c"height", spec.height as i32);
        set_format_i32(format, c"frame-rate", spec.refresh_hz as i32);

        // Low-latency Snapdragon XR2 Gen 2 (Quest 3) hints
        if spec.low_latency {
            set_format_i32(format, c"low-latency", 1);
            set_format_i32(format, c"priority", 0); // 0 = realtime priority
            set_format_i32(format, c"operating-rate", spec.refresh_hz as i32);
            set_format_i32(format, c"vendor.qti-ext-dec-low-latency.enable", 1);
        }

        // Bind decoder directly to the OpenXR swapchain's ANativeWindow (zero-copy output!)
        let cfg_status = media::AMediaCodec_configure(
            codec,
            format,
            native_window_ptr,
            core::ptr::null_mut(),
            0,
        );
        media::AMediaFormat_delete(format);

        if cfg_status != media::media_status_t::AMEDIA_OK {
            media::AMediaCodec_delete(codec);
            return Err(ClientError::MediaCodec(format!(
                "AMediaCodec_configure failed with status {:?} for monitor {} ({} {}x{})",
                cfg_status, spec.monitor_id, spec.mime_type(), spec.width, spec.height
            )));
        }

        let start_status = media::AMediaCodec_start(codec);
        if start_status != media::media_status_t::AMEDIA_OK {
            media::AMediaCodec_delete(codec);
            return Err(ClientError::MediaCodec(format!(
                "AMediaCodec_start failed with status {:?} for monitor {}",
                start_status, spec.monitor_id
            )));
        }

        info!(
            monitor_id = spec.monitor_id,
            mime = spec.mime_type(),
            width = spec.width,
            height = spec.height,
            refresh_hz = spec.refresh_hz,
            low_latency = spec.low_latency,
            "AMediaCodec zero-copy hardware decoder started against OpenXR Surface"
        );

        Ok(Self {
            spec,
            codec,
            started: true,
            metrics: MonitorDecodeMetrics::default(),
        })
    }

    /// Feeds a reassembled HEVC/AV1 NAL access unit into an `AMediaCodec` input buffer.
    ///
    /// Returns `Ok(true)` if queued, or `Ok(false)` if no input buffer was available within
    /// `timeout_us` (non-fatal backpressure).
    pub fn submit_access_unit(
        &mut self,
        nal_bytes: &[u8],
        timestamp_us: u64,
        is_idr_keyframe: bool,
        timeout_us: i64,
    ) -> Result<bool, ClientError> {
        if nal_bytes.is_empty() {
            return Ok(false);
        }

        let idx = unsafe { media::AMediaCodec_dequeueInputBuffer(self.codec, timeout_us) };
        if idx < 0 {
            return Ok(false);
        }

        let mut capacity: usize = 0;
        let buf_ptr =
            unsafe { media::AMediaCodec_getInputBuffer(self.codec, idx as usize, &mut capacity) };
        if buf_ptr.is_null() {
            return Err(ClientError::MediaCodec(
                "AMediaCodec_getInputBuffer returned null".to_string(),
            ));
        }

        if nal_bytes.len() > capacity {
            warn!(
                monitor_id = self.spec.monitor_id,
                nal_len = nal_bytes.len(),
                capacity,
                "NAL access unit exceeds AMediaCodec input buffer capacity; dropping frame"
            );
            // Return buffer empty so it is not leaked.
            unsafe {
                let _ = media::AMediaCodec_queueInputBuffer(
                    self.codec,
                    idx as usize,
                    0,
                    0,
                    timestamp_us,
                    0,
                );
            }
            return Ok(false);
        }

        unsafe {
            core::ptr::copy_nonoverlapping(nal_bytes.as_ptr(), buf_ptr, nal_bytes.len());
            let flags = if is_idr_keyframe {
                BUFFER_FLAG_KEY_FRAME
            } else {
                0
            };
            let status = media::AMediaCodec_queueInputBuffer(
                self.codec,
                idx as usize,
                0,
                nal_bytes.len(),
                timestamp_us,
                flags,
            );
            if status != media::media_status_t::AMEDIA_OK {
                return Err(ClientError::MediaCodec(format!(
                    "AMediaCodec_queueInputBuffer failed: {:?}",
                    status
                )));
            }
        }

        self.metrics.frames_submitted += 1;
        self.metrics.last_submitted_pts_us = timestamp_us;
        Ok(true)
    }

    /// Drains all ready decoded frames from `AMediaCodec` and renders ONLY the latest frame
    /// directly into the OpenXR swapchain surface via `AMediaCodec_releaseOutputBuffer(codec, idx, true)`.
    ///
    /// Older queued frames (if a Wi-Fi burst arrived) are released with `render = false` so glass-to-glass
    /// latency stays tightly locked without building a decode queue.
    pub fn drain_and_render_latest(&mut self, first_timeout_us: i64) -> Result<DecodeDrainResult, ClientError> {
        let mut latest_ready: Option<(usize, u64)> = None;
        let mut dropped_stale: u32 = 0;
        let mut timeout = first_timeout_us;

        loop {
            let mut info = media::AMediaCodecBufferInfo {
                offset: 0,
                size: 0,
                presentationTimeUs: 0,
                flags: 0,
            };
            let out_idx =
                unsafe { media::AMediaCodec_dequeueOutputBuffer(self.codec, &mut info, timeout) };
            timeout = 0; // Subsequent iterations are strictly non-blocking

            if out_idx >= 0 {
                if let Some((prev_idx, _)) = latest_ready.replace((
                    out_idx as usize,
                    info.presentationTimeUs.max(0) as u64,
                )) {
                    // Drop older queued buffer without rendering to keep latency minimal
                    unsafe {
                        let _ = media::AMediaCodec_releaseOutputBuffer(self.codec, prev_idx, false);
                    }
                    dropped_stale += 1;
                }
            } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED {
                debug!(
                    monitor_id = self.spec.monitor_id,
                    "AMediaCodec output format changed (hardware surface format negotiated)"
                );
            } else if out_idx == INFO_OUTPUT_BUFFERS_CHANGED {
                debug!(
                    monitor_id = self.spec.monitor_id,
                    "AMediaCodec output buffers changed"
                );
            } else if out_idx == INFO_TRY_AGAIN_LATER {
                break;
            } else {
                warn!(
                    monitor_id = self.spec.monitor_id,
                    code = out_idx,
                    "Unexpected AMediaCodec_dequeueOutputBuffer return code"
                );
                break;
            }
        }

        let mut rendered_pts_us = None;
        if let Some((render_idx, pts_us)) = latest_ready {
            // Zero-copy presentation: hardware decoder writes directly to the XrSwapchain Surface!
            let status = unsafe {
                media::AMediaCodec_releaseOutputBuffer(self.codec, render_idx, true)
            };
            if status != media::media_status_t::AMEDIA_OK {
                return Err(ClientError::MediaCodec(format!(
                    "AMediaCodec_releaseOutputBuffer(render=true) failed: {:?}",
                    status
                )));
            }
            self.metrics.frames_rendered_to_surface += 1;
            self.metrics.last_rendered_pts_us = pts_us;
            rendered_pts_us = Some(pts_us);
        }

        self.metrics.stale_frames_dropped += dropped_stale as u64;

        Ok(DecodeDrainResult {
            rendered_pts_us,
            dropped_stale_frames: dropped_stale,
        })
    }

    /// Flushes internal decoder queues (e.g. after severe UDP loss when requesting a fresh IDR).
    pub fn flush(&mut self) -> Result<(), ClientError> {
        let status = unsafe { media::AMediaCodec_flush(self.codec) };
        if status != media::media_status_t::AMEDIA_OK {
            return Err(ClientError::MediaCodec(format!(
                "AMediaCodec_flush failed: {:?}",
                status
            )));
        }
        Ok(())
    }

    pub fn spec(&self) -> MonitorDecodeSpec {
        self.spec
    }

    pub fn metrics(&self) -> MonitorDecodeMetrics {
        self.metrics
    }
}

impl Drop for ZeroCopyMediaCodecDecoder {
    fn drop(&mut self) {
        if !self.codec.is_null() {
            unsafe {
                if self.started {
                    let _ = media::AMediaCodec_stop(self.codec);
                    self.started = false;
                }
                let _ = media::AMediaCodec_delete(self.codec);
            }
            self.codec = core::ptr::null_mut();
        }
    }
}

unsafe fn set_format_string(
    format: *mut media::AMediaFormat,
    key: &core::ffi::CStr,
    value: &CString,
) {
    media::AMediaFormat_setString(format, key.as_ptr(), value.as_ptr());
}

unsafe fn set_format_i32(format: *mut media::AMediaFormat, key: &core::ffi::CStr, value: i32) {
    media::AMediaFormat_setInt32(format, key.as_ptr(), value);
}
