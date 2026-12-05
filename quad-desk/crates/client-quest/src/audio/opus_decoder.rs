//! Opus 48 kHz Stereo UDP Packet Decoder with Packet Loss Concealment (PLC).
//!
//! Decodes UDP `:9942` audio datagrams (`MediaPacketHeader` with `stream_type == 1` /
//! `monitor_id == 255`) stamped with the host `QueryPerformanceCounter` timestamp and pushes
//! the decoded PCM directly into the 20–40 ms `AudioJitterBuffer`.

use opus::{Channels, Decoder};
use quad_desk_protocol::{MediaPacketHeader, MEDIA_HEADER_BYTES};

use crate::audio::jitter_buffer::AudioJitterBuffer;
use crate::error::ClientError;

/// Maximum samples per channel in a single Opus packet (40 ms @ 48 kHz = 1920 frames).
const MAX_OPUS_FRAMES_PER_PACKET: usize = 1920;

/// Decoded stereo `f32` PCM chunk produced from one incoming UDP Opus datagram.
#[derive(Clone, Debug)]
pub struct DecodedAudioChunk {
    pub frame_id: u32,
    pub timestamp_us: u64,
    pub plc_packets_synthesized: u32,
    pub pcm_stereo_f32: Vec<f32>,
}

/// Stateful Opus stereo decoder with automatic sequence-gap PLC.
pub struct OpusUdpDecoder {
    decoder: Decoder,
    scratch_pcm: Vec<f32>,
    last_frame_id: Option<u32>,
    last_packet_frames: usize,
    sample_rate_hz: u32,
}

impl OpusUdpDecoder {
    pub fn new(sample_rate_hz: u32) -> Result<Self, ClientError> {
        let decoder = Decoder::new(sample_rate_hz, Channels::Stereo)
            .map_err(|e| ClientError::Audio(format!("opus::Decoder::new: {e}")))?;

        Ok(Self {
            decoder,
            scratch_pcm: vec![0.0f32; MAX_OPUS_FRAMES_PER_PACKET * 2],
            last_frame_id: None,
            last_packet_frames: 480, // default 10 ms @ 48 kHz
            sample_rate_hz,
        })
    }

    /// Parses a raw UDP `:9942` datagram (`[20-byte MediaPacketHeader][Opus payload]`),
    /// decodes it to stereo `f32` PCM (synthesizing up to 2 PLC frames if a packet dropped),
    /// and pushes the result into `jitter_buffer`.
    ///
    /// Returns `Ok(true)` if an audio datagram was decoded, or `Ok(false)` if the datagram was
    /// non-audio or malformed.
    pub fn decode_udp_into_jitter_buffer(
        &mut self,
        datagram: &[u8],
        jitter_buffer: &mut AudioJitterBuffer,
    ) -> Result<bool, ClientError> {
        let Ok(header) = MediaPacketHeader::from_le_bytes(datagram) else {
            return Ok(false);
        };
        if !header.is_audio() {
            return Ok(false);
        }
        let opus_payload = &datagram[MEDIA_HEADER_BYTES..];
        if opus_payload.is_empty() {
            return Ok(false);
        }

        // Synthesize up to 2 lost consecutive packets using Opus built-in PLC
        if let Some(prev_id) = self.last_frame_id {
            let gap = header.frame_id.wrapping_sub(prev_id);
            if gap > 1 && gap <= 3 {
                let missing = (gap - 1) as usize;
                let frame_us =
                    (self.last_packet_frames as u64 * 1_000_000) / (self.sample_rate_hz as u64);
                for m in 0..missing {
                    let plc_samples = self.last_packet_frames * 2;
                    if let Ok(decoded_frames) = self.decoder.decode_float(
                        &[],
                        &mut self.scratch_pcm[..plc_samples],
                        false,
                    ) {
                        let backdated_ts = header
                            .timestamp_us
                            .saturating_sub(frame_us * ((missing - m) as u64));
                        jitter_buffer
                            .push_pcm_stereo(&self.scratch_pcm[..decoded_frames * 2], backdated_ts);
                        jitter_buffer.record_plc_packet();
                    }
                }
            }
        }

        let decoded_frames = self
            .decoder
            .decode_float(opus_payload, &mut self.scratch_pcm, false)
            .map_err(|e| ClientError::Audio(format!("opus decode_float: {e}")))?;

        if decoded_frames > 0 {
            self.last_packet_frames = decoded_frames;
            self.last_frame_id = Some(header.frame_id);
            jitter_buffer.push_pcm_stereo(
                &self.scratch_pcm[..decoded_frames * 2],
                header.timestamp_us,
            );
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::config::AudioPlaybackConfig;
    use opus::{Application, Bitrate, Encoder};
    use quad_desk_protocol::pack_audio_opus;

    #[test]
    fn opus_udp_decoder_roundtrips_10ms_packets_and_conceals_packet_loss() {
        let mut enc = Encoder::new(48_000, Channels::Stereo, Application::Audio).unwrap();
        enc.set_bitrate(Bitrate::Bits(128_000)).unwrap();

        let mut dec = OpusUdpDecoder::new(48_000).unwrap();
        let mut jb = AudioJitterBuffer::new(AudioPlaybackConfig::default());

        let mut sine = Vec::with_capacity(480 * 2);
        for n in 0..480 {
            let v = (2.0 * core::f32::consts::PI * 440.0 * n as f32 / 48_000.0).sin() * 0.4;
            sine.push(v);
            sine.push(v);
        }

        let mut opus_buf = [0u8; 1200];
        let len1 = enc.encode_float(&sine, &mut opus_buf).unwrap();
        let pkt1 = pack_audio_opus(1, 2_000_000, &opus_buf[..len1]);
        assert!(dec.decode_udp_into_jitter_buffer(&pkt1, &mut jb).unwrap());

        // Drop frame_id 2, send frame_id 3 -> PLC synthesizes frame 2 + decodes frame 3 -> 30 ms primed!
        let len3 = enc.encode_float(&sine, &mut opus_buf).unwrap();
        let pkt3 = pack_audio_opus(3, 2_020_000, &opus_buf[..len3]);
        assert!(dec.decode_udp_into_jitter_buffer(&pkt3, &mut jb).unwrap());

        assert!(jb.is_primed());
        assert_eq!(jb.metrics().plc_packets_synthesized, 1);
        assert!((jb.buffered_ms() - 30.0).abs() < 0.2);
    }
}
