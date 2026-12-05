//! Windows 11 WASAPI Loopback Audio Capture (`IAudioClient` + `AUDCLNT_STREAMFLAGS_LOOPBACK`).
//!
//! Captures YouTube / browser / system audio directly from the default playback device at
//! 48 kHz stereo IEEE float (with automatic WASAPI system SRC if Windows is set to another rate),
//! stamps every buffer using the Windows `QueryPerformanceCounter` microsecond clock, encodes
//! 10 ms or 20 ms Opus frames at 128 kbps, and recovers automatically on default device changes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::audio::config::AudioCaptureConfig;
use crate::audio::opus_encoder::EncodedAudioPacket;
use crate::error::HostError;

#[derive(Default)]
pub struct AudioCaptureStats {
    pub packets_encoded: AtomicU64,
    pub bytes_encoded: AtomicU64,
    pub silent_buffers: AtomicU64,
    pub device_recoveries: AtomicU64,
    pub last_qpc_us: AtomicU64,
}

#[derive(Copy, Clone, Debug)]
pub struct AudioStatsSnapshot {
    pub packets_encoded: u64,
    pub bytes_encoded: u64,
    pub silent_buffers: u64,
    pub device_recoveries: u64,
    pub last_qpc_us: u64,
}

pub struct WasapiLoopbackWorker {
    stop_flag: Arc<AtomicBool>,
    stats: Arc<AudioCaptureStats>,
    join_handle: Option<JoinHandle<()>>,
}

impl WasapiLoopbackWorker {
    pub fn spawn(
        config: AudioCaptureConfig,
    ) -> Result<(Self, Receiver<EncodedAudioPacket>), HostError> {
        config.validate()?;

        #[cfg(not(windows))]
        {
            return Err(HostError::UnsupportedPlatform);
        }

        #[cfg(windows)]
        {
            let (tx, rx) = mpsc::sync_channel::<EncodedAudioPacket>(64);
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stats = Arc::new(AudioCaptureStats::default());

            let worker_stop = Arc::clone(&stop_flag);
            let worker_stats = Arc::clone(&stats);

            let join_handle = std::thread::Builder::new()
                .name("quaddesk-wasapi-loopback".to_string())
                .spawn(move || {
                    win32_wasapi::run_loopback_thread(config, worker_stop, worker_stats, tx);
                })
                .map_err(|e| HostError::Audio(format!("spawn WASAPI thread: {e}")))?;

            Ok((
                Self {
                    stop_flag,
                    stats,
                    join_handle: Some(join_handle),
                },
                rx,
            ))
        }
    }

    pub fn stats_snapshot(&self) -> AudioStatsSnapshot {
        AudioStatsSnapshot {
            packets_encoded: self.stats.packets_encoded.load(Ordering::Relaxed),
            bytes_encoded: self.stats.bytes_encoded.load(Ordering::Relaxed),
            silent_buffers: self.stats.silent_buffers.load(Ordering::Relaxed),
            device_recoveries: self.stats.device_recoveries.load(Ordering::Relaxed),
            last_qpc_us: self.stats.last_qpc_us.load(Ordering::Relaxed),
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WasapiLoopbackWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod win32_wasapi {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::SyncSender;
    use std::sync::Arc;
    use std::time::Duration;

    use tracing::{error, info, warn};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
    };
    use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    use crate::audio::config::AudioCaptureConfig;
    use crate::audio::opus_encoder::{EncodedAudioPacket, OpusAudioEncoder};
    use crate::audio::wasapi::AudioCaptureStats;
    use crate::clock::qpc_now_us;
    use crate::error::HostError;

    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub fn run_loopback_thread(
        config: AudioCaptureConfig,
        stop_flag: Arc<AtomicBool>,
        stats: Arc<AudioCaptureStats>,
        tx: SyncSender<EncodedAudioPacket>,
    ) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let mut opus_encoder = match OpusAudioEncoder::new(config) {
            Ok(enc) => enc,
            Err(e) => {
                error!("Failed to initialize Opus encoder: {e}");
                unsafe { CoUninitialize() };
                return;
            }
        };

        while !stop_flag.load(Ordering::Acquire) {
            match run_single_device_session(config, &stop_flag, &stats, &mut opus_encoder, &tx) {
                Ok(()) => break,
                Err(DeviceSessionExit::DeviceInvalidated) => {
                    stats.device_recoveries.fetch_add(1, Ordering::Relaxed);
                    opus_encoder.reset_fifo();
                    warn!("Default Windows playback device changed (AUDCLNT_E_DEVICE_INVALIDATED); re-opening WASAPI loopback");
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(DeviceSessionExit::Fatal(err)) => {
                    error!("WASAPI loopback capture error: {err}; retrying in 500 ms");
                    opus_encoder.reset_fifo();
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }

        unsafe {
            CoUninitialize();
        }
        info!("WASAPI loopback audio thread exited cleanly");
    }

    enum DeviceSessionExit {
        DeviceInvalidated,
        Fatal(HostError),
    }

    fn run_single_device_session(
        config: AudioCaptureConfig,
        stop_flag: &Arc<AtomicBool>,
        stats: &Arc<AudioCaptureStats>,
        opus_encoder: &mut OpusAudioEncoder,
        tx: &SyncSender<EncodedAudioPacket>,
    ) -> Result<(), DeviceSessionExit> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;

        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;

        let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;

        // Request 48 kHz, stereo, 32-bit IEEE float PCM with WASAPI loopback + auto-SRC
        let channels = config.channels;
        let sample_rate = config.sample_rate_hz;
        let bits_per_sample = 32u16;
        let block_align = channels * (bits_per_sample / 8);
        let wave_fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * (block_align as u32),
            nBlockAlign: block_align,
            wBitsPerSample: bits_per_sample,
            cbSize: 0,
        };

        let stream_flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        // 20 ms shared-mode buffer (in 100-ns ReferenceTime units)
        let buffer_duration_100ns = 200_000i64;
        unsafe {
            audio_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    stream_flags,
                    buffer_duration_100ns,
                    0,
                    &wave_fmt,
                    None,
                )
                .map_err(|e| {
                    DeviceSessionExit::Fatal(HostError::Audio(format!(
                        "IAudioClient::Initialize(LOOPBACK): {e}"
                    )))
                })?;
        }

        let event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;
        let _event_guard = EventGuard(event);

        unsafe {
            audio_client
                .SetEventHandle(event)
                .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;
        }

        let capture_client: IAudioCaptureClient = unsafe { audio_client.GetService() }
            .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;

        unsafe {
            audio_client
                .Start()
                .map_err(|e| DeviceSessionExit::Fatal(HostError::Audio(e.to_string())))?;
        }

        info!(
            sample_rate_hz = config.sample_rate_hz,
            channels = config.channels,
            frame_ms = config.frame_duration.as_ms(),
            bitrate_kbps = config.bitrate_bps / 1000,
            "WASAPI Loopback audio capture started on default Windows playback device"
        );

        let mut silence_scratch: Vec<f32> = Vec::new();

        while !stop_flag.load(Ordering::Acquire) {
            // Wake immediately on WASAPI event or fall back to 10 ms poll for drivers that don't
            // always signal loopback events during initial stream startup.
            let wait_res = unsafe { WaitForSingleObject(event, 10) };
            if wait_res != WAIT_OBJECT_0 && wait_res.0 != 0x0000_0102 {
                continue;
            }

            loop {
                let next_packet_frames = match unsafe { capture_client.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                        let _ = unsafe { audio_client.Stop() };
                        return Err(DeviceSessionExit::DeviceInvalidated);
                    }
                    Err(e) => {
                        let _ = unsafe { audio_client.Stop() };
                        return Err(DeviceSessionExit::Fatal(HostError::Audio(e.to_string())));
                    }
                };

                if next_packet_frames == 0 {
                    break;
                }

                let mut data_ptr: *mut u8 = core::ptr::null_mut();
                let mut frames_available: u32 = 0;
                let mut flags: u32 = 0;
                let mut qpc_position_100ns: u64 = 0;

                match unsafe {
                    capture_client.GetBuffer(
                        &mut data_ptr,
                        &mut frames_available,
                        &mut flags,
                        None,
                        Some(&mut qpc_position_100ns),
                    )
                } {
                    Ok(()) => {}
                    Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                        let _ = unsafe { audio_client.Stop() };
                        return Err(DeviceSessionExit::DeviceInvalidated);
                    }
                    Err(e) => {
                        let _ = unsafe { audio_client.Stop() };
                        return Err(DeviceSessionExit::Fatal(HostError::Audio(e.to_string())));
                    }
                }

                // Convert WASAPI QPC position (100-ns units) to shared QPC microseconds
                let batch_qpc_us = if qpc_position_100ns > 0 {
                    qpc_position_100ns / 10
                } else {
                    qpc_now_us()
                };

                let total_samples = (frames_available as usize) * (channels as usize);
                let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;

                let encode_res = if is_silent || data_ptr.is_null() {
                    stats.silent_buffers.fetch_add(1, Ordering::Relaxed);
                    if silence_scratch.len() < total_samples {
                        silence_scratch.resize(total_samples, 0.0);
                    }
                    opus_encoder.push_pcm_f32(&silence_scratch[..total_samples], batch_qpc_us)
                } else {
                    let samples = unsafe {
                        core::slice::from_raw_parts(data_ptr as *const f32, total_samples)
                    };
                    opus_encoder.push_pcm_f32(samples, batch_qpc_us)
                };

                let _ = unsafe { capture_client.ReleaseBuffer(frames_available) };

                match encode_res {
                    Ok(packets) => {
                        for pkt in packets {
                            stats.packets_encoded.fetch_add(1, Ordering::Relaxed);
                            stats
                                .bytes_encoded
                                .fetch_add(pkt.opus_bytes_len as u64, Ordering::Relaxed);
                            stats.last_qpc_us.store(pkt.timestamp_us, Ordering::Relaxed);
                            let _ = tx.try_send(pkt);
                        }
                    }
                    Err(e) => {
                        warn!("Opus frame encode warning: {e}");
                    }
                }
            }
        }

        let _ = unsafe { audio_client.Stop() };
        Ok(())
    }
}
