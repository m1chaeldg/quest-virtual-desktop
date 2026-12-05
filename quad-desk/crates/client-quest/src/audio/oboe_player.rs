//! Section 4D — Dedicated Android `AAudio` / `oboe` Low-Latency Audio Playback Thread.
//!
//! Opens an `oboe` output stream in `PerformanceMode::LowLatency` + `SharingMode::Exclusive`
//! (48 kHz stereo `f32`), decodes incoming Opus UDP packets on a dedicated thread into the
//! 20–40 ms `AudioJitterBuffer`, and drift-corrects playback whenever audio drifts more than
//! `±25 ms` from the latest rendered video frame timestamp (`AvClockAnchor`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use oboe::{
    AudioOutputCallback, AudioOutputStreamSafe, AudioStream, AudioStreamBuilder, ContentType,
    DataCallbackResult, PerformanceMode, SharingMode, Stereo, Usage,
};
use tracing::{info, warn};

use crate::audio::config::{AudioPlaybackConfig, AudioSyncMetrics};
use crate::audio::jitter_buffer::{AudioJitterBuffer, AvClockAnchor};
use crate::audio::opus_decoder::OpusUdpDecoder;
use crate::error::ClientError;

/// Real-time `AAudio` / `oboe` callback — strictly zero allocations and non-blocking (`try_lock`).
struct QuadDeskOboeCallback {
    jitter_buffer: Arc<Mutex<AudioJitterBuffer>>,
    av_clock: Arc<AvClockAnchor>,
}

impl AudioOutputCallback for QuadDeskOboeCallback {
    type FrameType = (f32, Stereo);

    fn on_audio_ready(
        &mut self,
        _stream: &mut dyn AudioOutputStreamSafe,
        audio_data: &mut [(f32, f32)],
    ) -> DataCallbackResult {
        let video_pts_us = self.av_clock.latest_video_pts_us();
        if let Ok(mut jb) = self.jitter_buffer.try_lock() {
            jb.pop_output_pairs(audio_data, video_pts_us);
        } else {
            // Never block the real-time AAudio thread if the Opus decode thread briefly holds the lock
            for pair in audio_data.iter_mut() {
                *pair = (0.0, 0.0);
            }
        }
        DataCallbackResult::Continue
    }
}

/// Dedicated Quest 3 low-latency Opus → `oboe` (`AAudio`) audio player.
pub struct OboeAudioPlayer {
    stop_flag: Arc<AtomicBool>,
    packet_tx: SyncSender<Vec<u8>>,
    jitter_buffer: Arc<Mutex<AudioJitterBuffer>>,
    av_clock: Arc<AvClockAnchor>,
    audio_thread: Option<JoinHandle<()>>,
}

impl OboeAudioPlayer {
    /// Spawns the dedicated audio thread (`quaddesk-oboe-audio`), starts `oboe` in
    /// `PerformanceMode::LowLatency`, and begins decoding queued Opus UDP packets.
    pub fn start(
        config: AudioPlaybackConfig,
        av_clock: Arc<AvClockAnchor>,
    ) -> Result<Self, ClientError> {
        config.validate()?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let jitter_buffer = Arc::new(Mutex::new(AudioJitterBuffer::new(config)));
        // Bounded queue (64 packets ≈ 640 ms max burst) prevents unbounded memory growth on stalls.
        let (packet_tx, packet_rx) = mpsc::sync_channel::<Vec<u8>>(64);

        let thread_stop = Arc::clone(&stop_flag);
        let thread_jb = Arc::clone(&jitter_buffer);
        let thread_clock = Arc::clone(&av_clock);

        let audio_thread = std::thread::Builder::new()
            .name("quaddesk-oboe-audio".to_string())
            .spawn(move || {
                if let Err(err) =
                    run_oboe_audio_thread(config, packet_rx, thread_jb, thread_clock, thread_stop)
                {
                    warn!(error = %err, "Dedicated Oboe audio thread exited with error");
                }
            })
            .map_err(|e| ClientError::Audio(format!("spawn oboe audio thread: {e}")))?;

        Ok(Self {
            stop_flag,
            packet_tx,
            jitter_buffer,
            av_clock,
            audio_thread: Some(audio_thread),
        })
    }

    /// Enqueues a raw UDP `:9942` Opus audio datagram for non-blocking decode on the audio thread.
    pub fn push_udp_audio_datagram(&self, datagram: Vec<u8>) {
        // Non-blocking try_send so UDP network ingress never stalls on audio
        let _ = self.packet_tx.try_send(datagram);
    }

    /// Returns a lock-free cloned channel handle for the UDP `:9942` ingress thread.
    pub fn clone_packet_sender(&self) -> SyncSender<Vec<u8>> {
        self.packet_tx.clone()
    }

    /// Shared lock-free A/V clock anchor to update whenever `AMediaCodec` renders a video frame.
    pub fn av_clock(&self) -> Arc<AvClockAnchor> {
        Arc::clone(&self.av_clock)
    }

    /// Snapshot of current jitter buffer depth, A/V drift (`µs`), and playback rate.
    pub fn metrics(&self) -> AudioSyncMetrics {
        self.jitter_buffer
            .lock()
            .map(|jb| jb.metrics())
            .unwrap_or_default()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.audio_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OboeAudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_oboe_audio_thread(
    config: AudioPlaybackConfig,
    packet_rx: mpsc::Receiver<Vec<u8>>,
    jitter_buffer: Arc<Mutex<AudioJitterBuffer>>,
    av_clock: Arc<AvClockAnchor>,
    stop_flag: Arc<AtomicBool>,
) -> Result<(), ClientError> {
    let mut decoder = OpusUdpDecoder::new(config.sample_rate_hz)?;

    let callback = QuadDeskOboeCallback {
        jitter_buffer: Arc::clone(&jitter_buffer),
        av_clock: Arc::clone(&av_clock),
    };

    let mut stream = AudioStreamBuilder::default()
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sharing_mode(SharingMode::Exclusive)
        .set_usage(Usage::Media)
        .set_content_type(ContentType::Music)
        .set_format::<f32>()
        .set_channel_count::<Stereo>()
        .set_sample_rate(config.sample_rate_hz as i32)
        .set_callback(callback)
        .open_stream()
        .map_err(|e| ClientError::Audio(format!("oboe open_stream: {e:?}")))?;

    stream
        .start()
        .map_err(|e| ClientError::Audio(format!("oboe stream.start: {e:?}")))?;

    info!(
        sample_rate_hz = config.sample_rate_hz,
        target_jitter_ms = config.target_jitter_buffer_ms,
        drift_threshold_us = config.drift_threshold_us,
        "Started dedicated Oboe PerformanceMode::LowLatency audio output thread"
    );

    while !stop_flag.load(Ordering::Acquire) {
        match packet_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(datagram) => {
                if let Ok(mut jb) = jitter_buffer.lock() {
                    if let Err(err) = decoder.decode_udp_into_jitter_buffer(&datagram, &mut jb) {
                        warn!(error = %err, "Opus UDP packet decode error");
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = stream.stop();
    let _ = stream.close();
    info!("Stopped dedicated Oboe low-latency audio thread");
    Ok(())
}
