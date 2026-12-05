//! Configuration for Windows WASAPI Loopback capture & Opus low-latency audio encoding.

use crate::error::HostError;

pub const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const DEFAULT_OPUS_BITRATE_BPS: i32 = 128_000;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OpusFrameDurationMs {
    /// 10 ms frames = 480 samples/channel @ 48 kHz (recommended for tightest A/V lipsync).
    Ms10,
    /// 20 ms frames = 960 samples/channel @ 48 kHz (lower packet rate over Wi-Fi).
    Ms20,
}

impl OpusFrameDurationMs {
    pub fn as_ms(self) -> u32 {
        match self {
            Self::Ms10 => 10,
            Self::Ms20 => 20,
        }
    }

    pub fn as_us(self) -> u64 {
        (self.as_ms() as u64) * 1_000
    }

    pub fn samples_per_channel(self, sample_rate_hz: u32) -> usize {
        ((sample_rate_hz as u64 * self.as_ms() as u64) / 1_000) as usize
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AudioCaptureConfig {
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub bitrate_bps: i32,
    pub frame_duration: OpusFrameDurationMs,
}

impl Default for AudioCaptureConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
            channels: AUDIO_CHANNELS,
            bitrate_bps: DEFAULT_OPUS_BITRATE_BPS,
            frame_duration: OpusFrameDurationMs::Ms10,
        }
    }
}

impl AudioCaptureConfig {
    pub fn validate(&self) -> Result<(), HostError> {
        if self.sample_rate_hz != 48_000 {
            return Err(HostError::InvalidConfig(format!(
                "QuadDesk WASAPI/Opus audio requires 48000 Hz, got {} Hz",
                self.sample_rate_hz
            )));
        }
        if self.channels != 2 {
            return Err(HostError::InvalidConfig(format!(
                "QuadDesk audio requires stereo (2 channels), got {}",
                self.channels
            )));
        }
        if !(32_000..=256_000).contains(&self.bitrate_bps) {
            return Err(HostError::InvalidConfig(format!(
                "Opus bitrate {} bps out of range 32_000..=256_000",
                self.bitrate_bps
            )));
        }
        Ok(())
    }

    pub fn samples_per_channel(&self) -> usize {
        self.frame_duration.samples_per_channel(self.sample_rate_hz)
    }

    pub fn interleaved_samples_per_frame(&self) -> usize {
        self.samples_per_channel() * (self.channels as usize)
    }
}
