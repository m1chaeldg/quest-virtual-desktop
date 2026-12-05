//! Opus 128 kbps low-delay (`OPUS_APPLICATION_AUDIO`) encoder with unified QPC clock sync
//! and 20-byte `MediaPacketHeader` UDP audio datagram framing.

use opus::{Application, Bitrate, Channels, Encoder};
use quad_desk_protocol::{
    MediaPacketHeader, AUDIO_MONITOR_ID, FLAG_END_OF_FRAME, MEDIA_HEADER_BYTES,
    MTU_SAFE_PAYLOAD_BYTES, STREAM_TYPE_AUDIO,
};

use crate::audio::config::AudioCaptureConfig;
use crate::error::HostError;

#[derive(Clone, Debug)]
pub struct EncodedAudioPacket {
    pub frame_id: u32,
    /// Host `QueryPerformanceCounter` microsecond timestamp matching video frames for A/V sync.
    pub timestamp_us: u64,
    pub duration_ms: u32,
    pub opus_bytes_len: usize,
    /// Ready-to-send UDP datagram: `[20-byte MediaPacketHeader][Opus payload]`.
    pub udp_datagram: Vec<u8>,
}

/// Accumulates arbitrary WASAPI PCM chunks into exact 10 ms (480 samples/ch) or 20 ms
/// (960 samples/ch) frames, encodes them with Opus at 128 kbps, and stamps each packet
/// with the exact first-sample `QueryPerformanceCounter` microsecond timestamp.
pub struct OpusAudioEncoder {
    config: AudioCaptureConfig,
    encoder: Encoder,
    pcm_fifo: Vec<f32>,
    /// QPC microsecond timestamp corresponding to `pcm_fifo[0]`.
    fifo_head_qpc_us: Option<u64>,
    scratch_opus: Vec<u8>,
    next_frame_id: u32,
}

impl OpusAudioEncoder {
    pub fn new(config: AudioCaptureConfig) -> Result<Self, HostError> {
        config.validate()?;

        let mut encoder = Encoder::new(
            config.sample_rate_hz,
            Channels::Stereo,
            Application::Audio, // OPUS_APPLICATION_AUDIO
        )
        .map_err(|e| HostError::Audio(format!("opus::Encoder::new: {e}")))?;

        encoder
            .set_bitrate(Bitrate::Bits(config.bitrate_bps))
            .map_err(|e| HostError::Audio(format!("opus set_bitrate: {e}")))?;

        let frame_samples = config.interleaved_samples_per_frame();
        Ok(Self {
            config,
            encoder,
            pcm_fifo: Vec::with_capacity(frame_samples * 4),
            fifo_head_qpc_us: None,
            scratch_opus: vec![0u8; MTU_SAFE_PAYLOAD_BYTES],
            next_frame_id: 1,
        })
    }

    pub fn config(&self) -> AudioCaptureConfig {
        self.config
    }

    /// Pushes interleaved 48 kHz stereo `f32` PCM samples tagged with the QPC microsecond
    /// timestamp of the first frame in `interleaved_f32`, returning 0 or more encoded Opus packets.
    pub fn push_pcm_f32(
        &mut self,
        interleaved_f32: &[f32],
        batch_start_qpc_us: u64,
    ) -> Result<Vec<EncodedAudioPacket>, HostError> {
        if interleaved_f32.is_empty() {
            return Ok(Vec::new());
        }

        // If FIFO was empty, anchor its head to the exact WASAPI hardware QPC timestamp
        if self.pcm_fifo.is_empty() {
            self.fifo_head_qpc_us = Some(batch_start_qpc_us);
        } else if let Some(head_ts) = self.fifo_head_qpc_us {
            // Re-anchor smoothly if Windows audio had a silence gap (> 50 ms jump)
            let buffered_frames = (self.pcm_fifo.len() / self.config.channels as usize) as u64;
            let expected_batch_ts =
                head_ts + (buffered_frames * 1_000_000) / (self.config.sample_rate_hz as u64);
            let drift = batch_start_qpc_us.abs_diff(expected_batch_ts);
            if drift > 50_000 {
                let backdated_head = batch_start_qpc_us.saturating_sub(
                    (buffered_frames * 1_000_000) / (self.config.sample_rate_hz as u64),
                );
                self.fifo_head_qpc_us = Some(backdated_head);
            }
        }

        self.pcm_fifo.extend_from_slice(interleaved_f32);

        let needed = self.config.interleaved_samples_per_frame();
        let frame_us = self.config.frame_duration.as_us();
        let mut out_packets = Vec::new();

        while self.pcm_fifo.len() >= needed {
            let timestamp_us = self.fifo_head_qpc_us.unwrap_or(batch_start_qpc_us);
            let encoded_len = self
                .encoder
                .encode_float(&self.pcm_fifo[..needed], &mut self.scratch_opus)
                .map_err(|e| HostError::Audio(format!("opus encode_float: {e}")))?;

            self.pcm_fifo.drain(..needed);
            self.fifo_head_qpc_us = if self.pcm_fifo.is_empty() {
                None
            } else {
                Some(timestamp_us.saturating_add(frame_us))
            };

            let frame_id = self.next_frame_id;
            self.next_frame_id = self.next_frame_id.wrapping_add(1).max(1);

            let header = MediaPacketHeader {
                stream_type: STREAM_TYPE_AUDIO,
                monitor_id: AUDIO_MONITOR_ID,
                flags: FLAG_END_OF_FRAME,
                reserved: 0,
                frame_id,
                chunk_idx: 0,
                chunk_total: 1,
                timestamp_us,
            };

            let mut udp_datagram = Vec::with_capacity(MEDIA_HEADER_BYTES + encoded_len);
            udp_datagram.extend_from_slice(&header.to_le_bytes());
            udp_datagram.extend_from_slice(&self.scratch_opus[..encoded_len]);

            out_packets.push(EncodedAudioPacket {
                frame_id,
                timestamp_us,
                duration_ms: self.config.frame_duration.as_ms(),
                opus_bytes_len: encoded_len,
                udp_datagram,
            });
        }

        Ok(out_packets)
    }

    /// Convenience adapter for 16-bit PCM (`i16`) interleaved stereo input.
    pub fn push_pcm_i16(
        &mut self,
        interleaved_i16: &[i16],
        batch_start_qpc_us: u64,
    ) -> Result<Vec<EncodedAudioPacket>, HostError> {
        let converted: Vec<f32> = interleaved_i16
            .iter()
            .map(|&s| (s as f32) / 32768.0)
            .collect();
        self.push_pcm_f32(&converted, batch_start_qpc_us)
    }

    pub fn reset_fifo(&mut self) {
        self.pcm_fifo.clear();
        self.fifo_head_qpc_us = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::config::OpusFrameDurationMs;

    #[test]
    fn encodes_10ms_stereo_frames_with_exact_qpc_header_timestamps() {
        let cfg = AudioCaptureConfig {
            frame_duration: OpusFrameDurationMs::Ms10,
            ..Default::default()
        };
        let mut enc = OpusAudioEncoder::new(cfg).unwrap();

        // Feed 25 ms of stereo sine wave (1200 frames = 2400 interleaved f32 samples)
        // Expect exactly 2 x 10 ms Opus packets and 5 ms left buffered in FIFO
        let mut pcm = Vec::with_capacity(1200 * 2);
        for n in 0..1200 {
            let sample = (2.0 * std::f32::consts::PI * 440.0 * (n as f32) / 48_000.0).sin() * 0.25;
            pcm.push(sample);
            pcm.push(sample);
        }

        let pkts = enc.push_pcm_f32(&pcm, 1_000_000).unwrap();
        assert_eq!(pkts.len(), 2);
        assert_eq!(pkts[0].timestamp_us, 1_000_000);
        assert_eq!(pkts[1].timestamp_us, 1_010_000);

        let hdr0 = MediaPacketHeader::from_le_bytes(&pkts[0].udp_datagram).unwrap();
        assert_eq!(hdr0.stream_type, STREAM_TYPE_AUDIO);
        assert_eq!(hdr0.monitor_id, AUDIO_MONITOR_ID);
        assert_eq!(hdr0.timestamp_us, 1_000_000);
        assert_eq!(hdr0.chunk_total, 1);
        assert!(hdr0.is_end_of_frame());
        assert!(pkts[0].opus_bytes_len > 0);
        assert!(pkts[0].udp_datagram.len() <= MEDIA_HEADER_BYTES + MTU_SAFE_PAYLOAD_BYTES);
    }
}
