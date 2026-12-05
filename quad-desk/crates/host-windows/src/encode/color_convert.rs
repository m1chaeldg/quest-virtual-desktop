//! Zero-Copy VRAM Color Conversion: `BGRA8` (`DXGI_FORMAT_B8G8R8A8_UNORM`) → `NV12` (`DXGI_FORMAT_NV12`).
//!
//! Uses Direct3D 11 fixed-function `ID3D11VideoProcessor` on the capture monitor's existing
//! `ID3D11Device`, keeping 3D shader cores near 0% and keeping every pixel strictly inside GPU VRAM.

use crate::error::HostError;

#[cfg(windows)]
pub struct VramBgraToNv12Converter {
    video_device: windows::Win32::Graphics::Direct3D11::ID3D11VideoDevice,
    video_context: windows::Win32::Graphics::Direct3D11::ID3D11VideoContext,
    enumerator: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorEnumerator,
    processor: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessor,
    /// Double-buffered VRAM-only NV12 output textures (`D3D11_USAGE_DEFAULT`, `CPUAccessFlags = 0`).
    nv12_ring: [windows::Win32::Graphics::Direct3D11::ID3D11Texture2D; 2],
    output_views: [windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorOutputView; 2],
    next_slot: usize,
    frame_counter: u32,
}

#[cfg(windows)]
impl VramBgraToNv12Converter {
    pub fn new(
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self, HostError> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
            ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
            D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
            D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
            D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPOV_DIMENSION_TEXTURE2D,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
        };

        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|e| HostError::D3d11(format!("cast ID3D11VideoDevice: {e}")))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|e| HostError::D3d11(format!("cast ID3D11VideoContext: {e}")))?;

        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };

        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content_desc) }
            .map_err(|e| HostError::D3d11(format!("CreateVideoProcessorEnumerator: {e}")))?;
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|e| HostError::D3d11(format!("CreateVideoProcessor: {e}")))?;

        let nv12_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let vpov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };

        let mut create_slot = || -> Result<(ID3D11Texture2D, ID3D11VideoProcessorOutputView), HostError> {
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe {
                device
                    .CreateTexture2D(&nv12_desc, None, Some(&mut tex))
                    .map_err(|e| HostError::D3d11(format!("CreateTexture2D(NV12): {e}")))?;
            }
            let tex = tex.ok_or_else(|| HostError::D3d11("NV12 texture missing".into()))?;
            let mut view: Option<ID3D11VideoProcessorOutputView> = None;
            unsafe {
                video_device
                    .CreateVideoProcessorOutputView(&tex, &enumerator, &vpov_desc, Some(&mut view))
                    .map_err(|e| HostError::D3d11(format!("CreateVideoProcessorOutputView: {e}")))?;
            }
            let view = view.ok_or_else(|| HostError::D3d11("NV12 output view missing".into()))?;
            Ok((tex, view))
        };

        let (t0, v0) = create_slot()?;
        let (t1, v1) = create_slot()?;

        Ok(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            nv12_ring: [t0, t1],
            output_views: [v0, v1],
            next_slot: 0,
            frame_counter: 0,
        })
    }

    /// Converts an input `BGRA8` VRAM texture to `NV12` directly in GPU VRAM using
    /// fixed-function `ID3D11VideoProcessor::VideoProcessorBlt` (zero CPU readback).
    pub fn convert_bgra_to_nv12(
        &mut self,
        bgra_texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    ) -> Result<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, HostError> {
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11VideoProcessorInputView, D3D11_TEX2D_VPIV,
            D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
            D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VPIV_DIMENSION_TEXTURE2D,
        };

        let vpiv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };

        let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    bgra_texture,
                    &self.enumerator,
                    &vpiv_desc,
                    Some(&mut input_view),
                )
                .map_err(|e| HostError::D3d11(format!("CreateVideoProcessorInputView: {e}")))?;
        }

        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: core::mem::ManuallyDrop::new(input_view),
            ..Default::default()
        };

        let slot = self.next_slot;
        let out_view = &self.output_views[slot];
        let blt_res = unsafe {
            self.video_context
                .VideoProcessorBlt(&self.processor, out_view, self.frame_counter, &[stream])
        };

        // Release ManuallyDrop input view cleanly after VideoProcessorBlt completes
        // SAFETY: `stream.pInputSurface` was created above and is no longer referenced after Blt.
        unsafe {
            let mut s = stream;
            core::mem::ManuallyDrop::drop(&mut s.pInputSurface);
        }

        blt_res.map_err(|e| HostError::D3d11(format!("VideoProcessorBlt(BGRA->NV12): {e}")))?;

        self.next_slot = (self.next_slot + 1) % self.nv12_ring.len();
        self.frame_counter = self.frame_counter.wrapping_add(1);

        Ok(self.nv12_ring[slot].clone())
    }
}

#[cfg(not(windows))]
pub struct VramBgraToNv12Converter;
