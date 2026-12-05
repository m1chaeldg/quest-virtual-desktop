//! Fixed-Function ASIC Hardware Video Encoder (`NVENC` / `AMF` / `QuickSync`).
//!
//! Uses Windows Media Foundation Hardware Transforms (`MFT_ENUM_FLAG_HARDWARE`) backed by
//! `IMFDXGIDeviceManager` so `NV12` `ID3D11Texture2D` surfaces stay in GPU VRAM all the way
//! into the hardware video encoder silicon (0% 3D shader usage, zero CPU pixel copies).
//!
//! Configured per monitor via `ICodecAPI`:
//! - Codec: `HEVC (H.265)` or `AV1`
//! - Tuning: Ultra-Low Latency (`CODECAPI_AVLowLatencyMode = true`), 0 B-frames, Intra-Refresh
//! - Bitrate: 15–25 Mbps CBR
//! - Keyframe-on-Demand: thread-safe `KeyframeTrigger` sets `CODECAPI_AVEncVideoForceKeyFrame`

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use quad_desk_protocol::VideoCodec;

use crate::encode::config::MonitorEncoderConfig;
use crate::error::HostError;

/// Lock-free Keyframe-on-Demand trigger shared with the TCP `:9941` control channel.
/// Calling `request_idr()` forces the very next frame on this monitor to emit an IDR keyframe
/// (e.g. immediately after a UDP packet drops on Wi-Fi).
#[derive(Clone, Debug)]
pub struct KeyframeTrigger {
    flag: Arc<AtomicBool>,
}

impl KeyframeTrigger {
    pub fn new(start_with_idr: bool) -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(start_with_idr)),
        }
    }

    pub fn request_idr(&self) {
        self.flag.store(true, Ordering::Release);
    }

    pub fn take_pending(&self) -> bool {
        self.flag.swap(false, Ordering::AcqRel)
    }
}

#[derive(Clone, Debug)]
pub struct EncodedAccessUnit {
    pub monitor_id: u8,
    pub frame_id: u32,
    pub timestamp_us: u64,
    pub is_idr_keyframe: bool,
    pub codec: VideoCodec,
    pub encode_time_us: u64,
    pub nal_bytes: Vec<u8>,
}

#[cfg(windows)]
pub struct AsicHardwareEncoder {
    config: MonitorEncoderConfig,
    mft: windows::Win32::Media::MediaFoundation::IMFTransform,
    codec_api: Option<windows::Win32::Media::MediaFoundation::ICodecAPI>,
    _dxgi_manager: windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager,
    keyframe_trigger: KeyframeTrigger,
    next_frame_id: u32,
    sample_duration_100ns: i64,
}

#[cfg(windows)]
impl AsicHardwareEncoder {
    pub fn new(
        config: MonitorEncoderConfig,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        keyframe_trigger: KeyframeTrigger,
    ) -> Result<Self, HostError> {
        use std::sync::OnceLock;

        use windows::core::{Interface, GUID};
        use windows::Win32::Media::MediaFoundation::{
            ICodecAPI, IMFActivate, IMFDXGIDeviceManager, IMFMediaType, IMFTransform,
            MFCreateDXGIDeviceManager, MFCreateMediaType, MFStartup, MFTEnumEx,
            MFVideoFormat_AV1, MFVideoFormat_HEVC, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, MFMediaType_Video, MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_REGISTER_TYPE_INFO,
            MFSTARTUP_NOSOCKET, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
            MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

        config.validate()?;

        static MF_INIT: OnceLock<Result<(), String>> = OnceLock::new();
        let init_res = MF_INIT.get_or_init(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| e.to_string())
        });
        if let Err(err) = init_res {
            return Err(HostError::Encoder(format!("MFStartup failed: {err}")));
        }

        let output_subtype: GUID = match config.codec {
            VideoCodec::Hevc => MFVideoFormat_HEVC,
            VideoCodec::Av1 => MFVideoFormat_AV1,
        };

        let input_reg = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output_reg = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: output_subtype,
        };

        // Strictly enumerate FIXED-FUNCTION HARDWARE ASIC MFTs only (NVENC / AMF / QuickSync)
        let mut activates_ptr: *mut Option<IMFActivate> = core::ptr::null_mut();
        let mut activate_count: u32 = 0;
        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&input_reg),
                Some(&output_reg),
                &mut activates_ptr,
                &mut activate_count,
            )
        }
        .map_err(|e| HostError::Encoder(format!("MFTEnumEx(HARDWARE): {e}")))?;

        if activate_count == 0 || activates_ptr.is_null() {
            return Err(HostError::NoHardwareEncoder {
                codec: format!("{:?}", config.codec),
                vendor: config.vendor.asic_name().to_string(),
            });
        }

        let activates_slice =
            unsafe { core::slice::from_raw_parts(activates_ptr, activate_count as usize) };
        let mft: IMFTransform = activates_slice[0]
            .as_ref()
            .ok_or_else(|| HostError::Encoder("null IMFActivate entry".into()))?
            .ActivateObject()
            .map_err(|e| HostError::Encoder(format!("ActivateObject(IMFTransform): {e}")))?;

        // Free COM array allocated by MFTEnumEx
        unsafe {
            for item in activates_slice {
                let _ = item;
            }
            CoTaskMemFree(Some(activates_ptr as *const core::ffi::c_void));
        }

        // Bind monitor's ID3D11Device so the ASIC reads NV12 VRAM textures directly (zero-copy)
        let mut reset_token = 0u32;
        let mut dxgi_manager: Option<IMFDXGIDeviceManager> = None;
        unsafe {
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager)
                .map_err(|e| HostError::Encoder(format!("MFCreateDXGIDeviceManager: {e}")))?;
        }
        let dxgi_manager =
            dxgi_manager.ok_or_else(|| HostError::Encoder("null IMFDXGIDeviceManager".into()))?;
        unsafe {
            dxgi_manager
                .ResetDevice(device, reset_token)
                .map_err(|e| HostError::Encoder(format!("IMFDXGIDeviceManager::ResetDevice: {e}")))?;
            mft.ProcessMessage(
                MFT_MESSAGE_SET_D3D_MANAGER,
                dxgi_manager.as_raw() as usize,
            )
            .map_err(|e| HostError::Encoder(format!("MFT_MESSAGE_SET_D3D_MANAGER: {e}")))?;
        }

        // Configure low-latency ASIC parameters via ICodecAPI
        let codec_api = mft.cast::<ICodecAPI>().ok();
        if let Some(ref api) = codec_api {
            apply_ultra_low_latency_codec_api(api, &config);
        }

        // Configure Output Media Type (HEVC / AV1)
        let out_type: IMFMediaType = unsafe { MFCreateMediaType() }
            .map_err(|e| HostError::Encoder(format!("MFCreateMediaType(out): {e}")))?;
        let packed_size = ((config.width as u64) << 32) | (config.height as u64);
        let packed_fps = ((config.fps as u64) << 32) | 1u64;
        unsafe {
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &output_subtype)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate_bps)?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size)?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps)?;
            mft.SetOutputType(0, &out_type, 0)
                .map_err(|e| HostError::Encoder(format!("SetOutputType: {e}")))?;
        }

        // Configure Input Media Type (NV12 VRAM)
        let in_type: IMFMediaType = unsafe { MFCreateMediaType() }
            .map_err(|e| HostError::Encoder(format!("MFCreateMediaType(in): {e}")))?;
        unsafe {
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size)?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps)?;
            mft.SetInputType(0, &in_type, 0)
                .map_err(|e| HostError::Encoder(format!("SetInputType(NV12): {e}")))?;

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }

        let sample_duration_100ns = 10_000_000i64 / (config.fps.max(1) as i64);

        Ok(Self {
            config,
            mft,
            codec_api,
            _dxgi_manager: dxgi_manager,
            keyframe_trigger,
            next_frame_id: 1,
            sample_duration_100ns,
        })
    }

    pub fn config(&self) -> &MonitorEncoderConfig {
        &self.config
    }

    pub fn keyframe_trigger(&self) -> KeyframeTrigger {
        self.keyframe_trigger.clone()
    }

    /// Submits a VRAM `NV12` `ID3D11Texture2D` directly to the ASIC encoder and returns the
    /// encoded HEVC/AV1 NAL access unit (or `Ok(None)` if hardware pipeline needs another input).
    pub fn encode_vram_nv12(
        &mut self,
        nv12_texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        timestamp_us: u64,
        force_idr: bool,
    ) -> Result<Option<EncodedAccessUnit>, HostError> {
        use std::time::Instant;

        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
        use windows::Win32::Media::MediaFoundation::{
            MFCreateDXGISurfaceBuffer, MFCreateMemoryBuffer, MFCreateSample,
            MFSampleExtension_CleanPoint, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
            MF_E_TRANSFORM_NEED_MORE_INPUT,
        };

        let start = Instant::now();
        let should_force_idr = force_idr || self.keyframe_trigger.take_pending();
        if should_force_idr {
            if let Some(ref api) = self.codec_api {
                force_next_idr_keyframe(api);
            }
        }

        // Wrap VRAM NV12 ID3D11Texture2D directly in an IMFMediaBuffer (zero CPU copy)
        let surface_buf = unsafe {
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12_texture, 0, false)
                .map_err(|e| HostError::Encoder(format!("MFCreateDXGISurfaceBuffer: {e}")))?
        };
        let input_sample = unsafe { MFCreateSample() }
            .map_err(|e| HostError::Encoder(format!("MFCreateSample(in): {e}")))?;
        unsafe {
            input_sample.AddBuffer(&surface_buf)?;
            input_sample.SetSampleTime((timestamp_us * 10) as i64)?;
            input_sample.SetSampleDuration(self.sample_duration_100ns)?;
            self.mft
                .ProcessInput(0, &input_sample, 0)
                .map_err(|e| HostError::Encoder(format!("ProcessInput: {e}")))?;
        }

        // Check whether hardware MFT allocates its own output samples
        let out_info = unsafe { self.mft.GetOutputStreamInfo(0) }
            .map_err(|e| HostError::Encoder(format!("GetOutputStreamInfo: {e}")))?;
        let mft_provides_sample =
            (out_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;

        let allocated_sample = if mft_provides_sample {
            None
        } else {
            let sample = unsafe { MFCreateSample() }
                .map_err(|e| HostError::Encoder(format!("MFCreateSample(out): {e}")))?;
            let buf_size = out_info.cbSize.max(512 * 1024);
            let mem_buf = unsafe { MFCreateMemoryBuffer(buf_size) }
                .map_err(|e| HostError::Encoder(format!("MFCreateMemoryBuffer: {e}")))?;
            unsafe {
                sample.AddBuffer(&mem_buf)?;
            }
            Some(sample)
        };

        let mut output_buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: core::mem::ManuallyDrop::new(allocated_sample),
            dwStatus: 0,
            pEvents: core::mem::ManuallyDrop::new(None),
        }];
        let mut status = 0u32;

        let proc_res = unsafe { self.mft.ProcessOutput(0, &mut output_buffers, &mut status) };

        let out_sample = unsafe { core::mem::ManuallyDrop::take(&mut output_buffers[0].pSample) };
        unsafe {
            let _ = core::mem::ManuallyDrop::take(&mut output_buffers[0].pEvents);
        }

        match proc_res {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) => return Err(HostError::Encoder(format!("ProcessOutput: {e}"))),
        }

        let Some(sample) = out_sample else {
            return Ok(None);
        };

        let is_idr = unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0 }
            || should_force_idr;

        let contiguous = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|e| HostError::Encoder(format!("ConvertToContiguousBuffer: {e}")))?;

        let mut data_ptr: *mut u8 = core::ptr::null_mut();
        let mut current_len = 0u32;
        unsafe {
            contiguous
                .Lock(&mut data_ptr, None, Some(&mut current_len))
                .map_err(|e| HostError::Encoder(format!("IMFMediaBuffer::Lock: {e}")))?;
        }
        let nal_bytes = if !data_ptr.is_null() && current_len > 0 {
            unsafe { core::slice::from_raw_parts(data_ptr, current_len as usize).to_vec() }
        } else {
            Vec::new()
        };
        unsafe {
            let _ = contiguous.Unlock();
        }

        let frame_id = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.wrapping_add(1).max(1);

        Ok(Some(EncodedAccessUnit {
            monitor_id: self.config.monitor_id,
            frame_id,
            timestamp_us,
            is_idr_keyframe: is_idr,
            codec: self.config.codec,
            encode_time_us: start.elapsed().as_micros() as u64,
            nal_bytes,
        }))
    }
}

#[cfg(windows)]
fn apply_ultra_low_latency_codec_api(
    api: &windows::Win32::Media::MediaFoundation::ICodecAPI,
    config: &MonitorEncoderConfig,
) {
    use windows::core::GUID;
    use windows::Win32::System::Variant::VARIANT;

    // Standard Windows CodecAPI GUIDs honored by NVIDIA NVENC, AMD AMF, and Intel QuickSync MFTs
    const CODECAPI_AV_LOW_LATENCY_MODE: GUID =
        GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
    const CODECAPI_AV_ENC_COMMON_RATE_CONTROL_MODE: GUID =
        GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);
    const CODECAPI_AV_ENC_COMMON_MEAN_BIT_RATE: GUID =
        GUID::from_u128(0xf7222374_2144_4815_b550_a37f8e12ee52);
    const CODECAPI_AV_ENC_MPV_DEFAULT_B_PICTURE_COUNT: GUID =
        GUID::from_u128(0x8d390aac_dc5c_4200_b57f_814d04babab2);
    const CODECAPI_AV_ENC_VIDEO_INTRA_REFRESH: GUID =
        GUID::from_u128(0x5215d236_f6bc_4a12_a61d_4e6292588c5d);
    const CODECAPI_AV_ENC_VIDEO_MAX_KEYFRAME_DISTANCE: GUID =
        GUID::from_u128(0x2987123a_ba93_4704_b489_ec1e5f25292c);

    const RATE_CONTROL_CBR: u32 = 0;

    unsafe {
        if config.ultra_low_latency {
            let v = VARIANT::from(true);
            let _ = api.SetValue(&CODECAPI_AV_LOW_LATENCY_MODE, &v);
        }
        let cbr = VARIANT::from(RATE_CONTROL_CBR);
        let _ = api.SetValue(&CODECAPI_AV_ENC_COMMON_RATE_CONTROL_MODE, &cbr);

        let bitrate = VARIANT::from(config.bitrate_bps);
        let _ = api.SetValue(&CODECAPI_AV_ENC_COMMON_MEAN_BIT_RATE, &bitrate);

        // Strictly 0 B-frames for zero frame reordering latency
        let b_frames = VARIANT::from(config.b_frames);
        let _ = api.SetValue(&CODECAPI_AV_ENC_MPV_DEFAULT_B_PICTURE_COUNT, &b_frames);

        if config.intra_refresh_enabled {
            let ir = VARIANT::from(true);
            let _ = api.SetValue(&CODECAPI_AV_ENC_VIDEO_INTRA_REFRESH, &ir);
            let gop = VARIANT::from(config.intra_refresh_period_frames);
            let _ = api.SetValue(&CODECAPI_AV_ENC_VIDEO_MAX_KEYFRAME_DISTANCE, &gop);
        }
    }
}

#[cfg(windows)]
fn force_next_idr_keyframe(api: &windows::Win32::Media::MediaFoundation::ICodecAPI) {
    use windows::core::GUID;
    use windows::Win32::System::Variant::VARIANT;

    const CODECAPI_AV_ENC_VIDEO_FORCE_KEY_FRAME: GUID =
        GUID::from_u128(0x398c1b98_8353_475a_9ef2_8f265d260345);

    unsafe {
        let one = VARIANT::from(1u32);
        let _ = api.SetValue(&CODECAPI_AV_ENC_VIDEO_FORCE_KEY_FRAME, &one);
    }
}

#[cfg(not(windows))]
pub struct AsicHardwareEncoder {
    config: MonitorEncoderConfig,
    keyframe_trigger: KeyframeTrigger,
}

#[cfg(not(windows))]
impl AsicHardwareEncoder {
    pub fn config(&self) -> &MonitorEncoderConfig {
        &self.config
    }

    pub fn keyframe_trigger(&self) -> KeyframeTrigger {
        self.keyframe_trigger.clone()
    }
}
