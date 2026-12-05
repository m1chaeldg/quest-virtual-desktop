//! Zero-Copy DXGI Desktop Duplication (`IDXGIOutputDuplication`) for a single active monitor.
//!
//! Design invariants:
//! 1. **Zero CPU copies**: `AcquireNextFrame` yields an `ID3D11Texture2D` residing in GPU VRAM
//!    (`DXGI_FORMAT_B8G8R8A8_UNORM`). It is blitted GPU-to-GPU (`CopyResource`) into a VRAM-only
//!    double-buffered `ID3D11Texture2D` ring (`D3D11_USAGE_DEFAULT`, `CPUAccessFlags = 0`) so
//!    `ReleaseFrame()` executes immediately without stalling DWM or touching CPU RAM.
//! 2. **Damage inspection**: Reads `DXGI_OUTDUPL_FRAME_INFO::TotalMetadataBufferSize`, move rects,
//!    and dirty rects into reusable scratch buffers so static monitors skip encoding completely.
//! 3. **Fast `DXGI_ERROR_ACCESS_LOST` recovery**: Releases only `IDXGIOutputDuplication` and
//!    re-opens it on the **existing `ID3D11Device`** when output geometry/format hasn't changed,
//!    avoiding full D3D11/encoder pipeline teardowns.

use quad_desk_protocol::MonitorDescriptor;

use crate::capture::cursor::{CursorFrameDelta, HardwareCursorTracker};
use crate::clock::qpc_now_us;
use crate::error::HostError;

#[derive(Clone, Debug)]
pub struct AcquiredFrameMeta {
    pub monitor_id: u8,
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    pub has_desktop_frame: bool,
    pub total_metadata_bytes: u32,
    pub dirty_rect_count: usize,
    pub move_rect_count: usize,
    pub cursor: CursorFrameDelta,
    /// Index into the monitor's 2-slot GPU VRAM texture ring.
    pub vram_slot: usize,
}

#[cfg(windows)]
pub struct GpuCapturedFrame {
    pub meta: AcquiredFrameMeta,
    /// Resident GPU VRAM texture (`DXGI_FORMAT_B8G8R8A8_UNORM`, `D3D11_USAGE_DEFAULT`).
    /// Passed directly into the D3D11 BGRA->NV12 video processor / NVENC/AMF/QuickSync encoder.
    pub texture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    /// Owning D3D11 device shared with downstream color-conversion and hardware encoder.
    pub device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
}

#[cfg(not(windows))]
pub struct GpuCapturedFrame {
    pub meta: AcquiredFrameMeta,
}

#[cfg(windows)]
pub struct MonitorDuplicator {
    monitor: MonitorDescriptor,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    output1: windows::Win32::Graphics::Dxgi::IDXGIOutput1,
    duplication: Option<windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication>,
    /// Double-buffered GPU VRAM textures (never staged/mapped to CPU RAM).
    vram_ring: [windows::Win32::Graphics::Direct3D11::ID3D11Texture2D; 2],
    next_slot: usize,
    last_valid_slot: usize,
    has_valid_vram_frame: bool,
    metadata_buf: Vec<u8>,
    cursor_tracker: HardwareCursorTracker,
    expected_width: u32,
    expected_height: u32,
}

#[cfg(windows)]
impl MonitorDuplicator {
    pub fn new(monitor: MonitorDescriptor) -> Result<Self, HostError> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D::{
            D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
        };
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, ID3D10Multithread, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
            D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_DEFAULT,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1};

        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.map_err(|e| HostError::Dxgi(e.to_string()))?;

        let adapter = unsafe { factory.EnumAdapters1(monitor.adapter_index) }
            .map_err(|e| HostError::Dxgi(format!("EnumAdapters1({}): {e}", monitor.adapter_index)))?;

        let output = unsafe { adapter.EnumOutputs(monitor.output_index) }
            .map_err(|e| HostError::Dxgi(format!("EnumOutputs({}): {e}", monitor.output_index)))?;
        let output1: IDXGIOutput1 = output
            .cast()
            .map_err(|e| HostError::Dxgi(format!("cast IDXGIOutput1: {e}")))?;

        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN, // Required when passing explicit IDXGIAdapter
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|e| HostError::D3d11(format!("D3D11CreateDevice: {e}")))?;

        let device = device.ok_or_else(|| HostError::D3d11("null ID3D11Device".into()))?;
        let context = context.ok_or_else(|| HostError::D3d11("null ID3D11DeviceContext".into()))?;

        // Enable multithread protection so downstream encoder/VideoProcessor can share ID3D11Device
        if let Ok(mt) = device.cast::<ID3D10Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let width = monitor.rect.width.max(1);
        let height = monitor.rect.height.max(1);

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT, // Strictly GPU VRAM — never D3D11_USAGE_STAGING
            BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
            CPUAccessFlags: 0, // Zero CPU readback
            MiscFlags: 0,
        };

        let mut slot0: Option<ID3D11Texture2D> = None;
        let mut slot1: Option<ID3D11Texture2D> = None;
        unsafe {
            device
                .CreateTexture2D(&tex_desc, None, Some(&mut slot0))
                .map_err(|e| HostError::D3d11(format!("CreateTexture2D(slot0): {e}")))?;
            device
                .CreateTexture2D(&tex_desc, None, Some(&mut slot1))
                .map_err(|e| HostError::D3d11(format!("CreateTexture2D(slot1): {e}")))?;
        }
        let vram_ring = [
            slot0.ok_or_else(|| HostError::D3d11("slot0 texture missing".into()))?,
            slot1.ok_or_else(|| HostError::D3d11("slot1 texture missing".into()))?,
        ];

        let duplication = unsafe { output1.DuplicateOutput(&device) }
            .map_err(|e| HostError::Dxgi(format!("DuplicateOutput: {e}")))?;

        Ok(Self {
            cursor_tracker: HardwareCursorTracker::new(monitor.monitor_id),
            expected_width: width,
            expected_height: height,
            monitor,
            device,
            context,
            output1,
            duplication: Some(duplication),
            vram_ring,
            next_slot: 0,
            last_valid_slot: 0,
            has_valid_vram_frame: false,
            metadata_buf: Vec::with_capacity(4096),
        })
    }

    pub fn device(&self) -> &windows::Win32::Graphics::Direct3D11::ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext {
        &self.context
    }

    /// Acquires the next DXGI desktop frame without copying pixels to CPU RAM.
    /// Returns `Ok(None)` on `DXGI_ERROR_WAIT_TIMEOUT` (monitor is idle).
    /// Returns `Err(HostError::AccessLost)` on `DXGI_ERROR_ACCESS_LOST` for fast recovery.
    pub fn acquire_frame(&mut self, timeout_ms: u32) -> Result<Option<GpuCapturedFrame>, HostError> {
        use windows::core::Interface;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
        use windows::Win32::Graphics::Dxgi::{
            DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
            DXGI_OUTDUPL_MOVE_RECT,
        };

        let Some(duplication) = self.duplication.as_ref() else {
            return Err(HostError::AccessLost);
        };

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut desktop_resource = None;

        let acquire_res =
            unsafe { duplication.AcquireNextFrame(timeout_ms, &mut frame_info, &mut desktop_resource) };

        match acquire_res {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => return Err(HostError::AccessLost),
            Err(e) => return Err(HostError::Dxgi(format!("AcquireNextFrame: {e}"))),
        }

        // Guard ensures ReleaseFrame() is always invoked even on early error
        struct FrameReleaseGuard<'a>(&'a windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication);
        impl Drop for FrameReleaseGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    let _ = self.0.ReleaseFrame();
                }
            }
        }
        let _guard = FrameReleaseGuard(duplication);

        let timestamp_us = qpc_now_us();

        // 1. Inspect dirty rects and move rects via TotalMetadataBufferSize
        let total_meta = frame_info.TotalMetadataBufferSize;
        let (move_rect_count, dirty_rect_count) = if total_meta > 0 {
            if self.metadata_buf.len() < total_meta as usize {
                self.metadata_buf.resize(total_meta as usize, 0);
            }
            let mut move_bytes = 0u32;
            let _ = unsafe {
                duplication.GetFrameMoveRects(
                    self.metadata_buf.len() as u32,
                    self.metadata_buf.as_mut_ptr() as *mut DXGI_OUTDUPL_MOVE_RECT,
                    &mut move_bytes,
                )
            };
            let move_count =
                (move_bytes as usize) / core::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>();

            let mut dirty_bytes = 0u32;
            let _ = unsafe {
                duplication.GetFrameDirtyRects(
                    self.metadata_buf.len() as u32,
                    self.metadata_buf.as_mut_ptr() as *mut RECT,
                    &mut dirty_bytes,
                )
            };
            let dirty_count = (dirty_bytes as usize) / core::mem::size_of::<RECT>();
            (move_count, dirty_count)
        } else {
            (0, 0)
        };

        // 2. Extract hardware mouse cursor pose & bitmap shape
        let cursor = self
            .cursor_tracker
            .extract_from_frame(duplication, &frame_info, timestamp_us);

        // 3. Zero-copy GPU-to-GPU VRAM blit into owned ring slot when desktop pixels updated
        let has_desktop_frame = frame_info.LastPresentTime != 0 && frame_info.AccumulatedFrames > 0;
        let slot = self.next_slot;
        if has_desktop_frame {
            if let Some(res) = desktop_resource {
                let acquired_tex: ID3D11Texture2D = res
                    .cast()
                    .map_err(|e| HostError::D3d11(format!("cast ID3D11Texture2D: {e}")))?;
                unsafe {
                    self.context
                        .CopyResource(&self.vram_ring[slot], &acquired_tex);
                }
                self.last_valid_slot = slot;
                self.has_valid_vram_frame = true;
                self.next_slot = (self.next_slot + 1) % self.vram_ring.len();
            }
        }

        let meta = AcquiredFrameMeta {
            monitor_id: self.monitor.monitor_id,
            width: self.expected_width,
            height: self.expected_height,
            timestamp_us,
            has_desktop_frame,
            total_metadata_bytes: total_meta,
            dirty_rect_count,
            move_rect_count,
            cursor,
            vram_slot: slot,
        };

        Ok(Some(GpuCapturedFrame {
            meta,
            texture: self.vram_ring[slot].clone(),
            device: self.device.clone(),
        }))
    }

    /// Re-emits the last resident VRAM `ID3D11Texture2D` when a Quest client connects or requests
    /// an IDR keyframe while this monitor is completely static (0 dirty rects).
    pub fn clone_last_vram_frame(&self) -> Option<GpuCapturedFrame> {
        if !self.has_valid_vram_frame {
            return None;
        }
        let slot = self.last_valid_slot;
        let meta = AcquiredFrameMeta {
            monitor_id: self.monitor.monitor_id,
            width: self.expected_width,
            height: self.expected_height,
            timestamp_us: qpc_now_us(),
            has_desktop_frame: true,
            total_metadata_bytes: 0,
            dirty_rect_count: 0,
            move_rect_count: 0,
            cursor: CursorFrameDelta::default(),
            vram_slot: slot,
        };
        Some(GpuCapturedFrame {
            meta,
            texture: self.vram_ring[slot].clone(),
            device: self.device.clone(),
        })
    }

    /// Fast recovery path for `DXGI_ERROR_ACCESS_LOST` (frequent on MttVDD / secure desktop).
    /// Releases ONLY `IDXGIOutputDuplication` and re-opens it on the existing `ID3D11Device`
    /// if output geometry hasn't changed, avoiding full device and encoder pipeline rebuilds.
    pub fn recover_fast(&mut self) -> Result<(), HostError> {
        use std::time::Duration;

        // Release old duplication object first so Windows frees the output session
        self.duplication = None;

        // Verify current output geometry matches our existing VRAM ring textures
        let desc = unsafe { self.output1.GetDesc() }
            .map_err(|e| HostError::Dxgi(format!("GetDesc during ACCESS_LOST recovery: {e}")))?;
        let new_w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(0) as u32;
        let new_h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(0) as u32;

        if !desc.AttachedToDesktop.as_bool()
            || new_w != self.expected_width
            || new_h != self.expected_height
        {
            return Err(HostError::GeometryChanged {
                old_w: self.expected_width,
                old_h: self.expected_height,
                new_w,
                new_h,
            });
        }

        // Re-open IDXGIOutputDuplication on the EXISTING ID3D11Device with short backoff
        let backoffs_ms = [15u64, 40, 100, 200];
        let mut last_err = String::new();
        for delay_ms in backoffs_ms {
            match unsafe { self.output1.DuplicateOutput(&self.device) } {
                Ok(dup) => {
                    self.duplication = Some(dup);
                    return Ok(());
                }
                Err(e) => {
                    last_err = e.to_string();
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }

        Err(HostError::Dxgi(format!(
            "fast ACCESS_LOST recovery failed after retries: {last_err}"
        )))
    }
}

#[cfg(not(windows))]
pub struct MonitorDuplicator;

#[cfg(not(windows))]
impl MonitorDuplicator {
    pub fn new(_monitor: MonitorDescriptor) -> Result<Self, HostError> {
        Err(HostError::UnsupportedPlatform)
    }

    pub fn acquire_frame(&mut self, _timeout_ms: u32) -> Result<Option<GpuCapturedFrame>, HostError> {
        Err(HostError::UnsupportedPlatform)
    }

    pub fn recover_fast(&mut self) -> Result<(), HostError> {
        Err(HostError::UnsupportedPlatform)
    }

    pub fn clone_last_vram_frame(&self) -> Option<GpuCapturedFrame> {
        None
    }
}
