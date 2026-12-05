//! Hardware Mouse Cursor extraction from `IDXGIOutputDuplication`.
//!
//! By default (`CursorMode::SeparateSprite`), QuadDesk extracts cursor position and shape
//! directly from DXGI metadata and streams them as lightweight control sprites for sub-10ms
//! pointer responsiveness without triggering full-frame video encodes on static monitors.

use quad_desk_protocol::{CursorPoseUpdate, CursorShapeType, CursorShapeUpdate};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CursorMode {
    /// Emit lightweight `CursorPoseUpdate` / `CursorShapeUpdate` sprites for sub-10ms pointer latency.
    SeparateSprite,
    /// Composite cursor onto the GPU VRAM texture prior to encoding.
    CompositeOnGpu,
}

#[derive(Clone, Debug, Default)]
pub struct CursorFrameDelta {
    pub pose: Option<CursorPoseUpdate>,
    pub shape: Option<CursorShapeUpdate>,
}

/// Reusable scratch state per monitor capture thread to avoid per-frame heap allocations.
pub struct HardwareCursorTracker {
    monitor_id: u8,
    shape_scratch: Vec<u8>,
}

impl HardwareCursorTracker {
    pub fn new(monitor_id: u8) -> Self {
        Self {
            monitor_id,
            shape_scratch: Vec::with_capacity(64 * 64 * 4),
        }
    }

    #[cfg(windows)]
    pub fn extract_from_frame(
        &mut self,
        duplication: &windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
        frame_info: &windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_FRAME_INFO,
        timestamp_us: u64,
    ) -> CursorFrameDelta {
        use windows::Win32::Graphics::Dxgi::{
            DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
        };

        let mut delta = CursorFrameDelta::default();

        if frame_info.LastMouseUpdateTime != 0 {
            delta.pose = Some(CursorPoseUpdate {
                monitor_id: self.monitor_id,
                visible: frame_info.PointerPosition.Visible.as_bool(),
                x: frame_info.PointerPosition.Position.x,
                y: frame_info.PointerPosition.Position.y,
                timestamp_us,
            });
        }

        let shape_bytes = frame_info.PointerShapeBufferSize as usize;
        if shape_bytes > 0 {
            if self.shape_scratch.len() < shape_bytes {
                self.shape_scratch.resize(shape_bytes, 0);
            }

            let mut required_size = 0u32;
            let mut shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            let res = unsafe {
                duplication.GetFramePointerShape(
                    shape_bytes as u32,
                    self.shape_scratch.as_mut_ptr() as *mut core::ffi::c_void,
                    &mut required_size,
                    &mut shape_info,
                )
            };

            if res.is_ok() && required_size > 0 {
                let shape_type = match shape_info.Type {
                    t if t == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 => {
                        CursorShapeType::Monochrome
                    }
                    t if t == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 => {
                        CursorShapeType::MaskedColorBgra32
                    }
                    t if t == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 => {
                        CursorShapeType::ColorBgra32
                    }
                    _ => CursorShapeType::ColorBgra32,
                };

                delta.shape = Some(CursorShapeUpdate {
                    monitor_id: self.monitor_id,
                    shape_type,
                    width: shape_info.Width,
                    height: shape_info.Height,
                    pitch: shape_info.Pitch,
                    hot_spot_x: shape_info.HotSpot.x as u32,
                    hot_spot_y: shape_info.HotSpot.y as u32,
                    pixels: self.shape_scratch[..(required_size as usize)].to_vec(),
                });
            }
        }

        delta
    }
}
