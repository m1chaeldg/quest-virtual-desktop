//! Section 4C — Painter's Algorithm OpenXR Compositor Layer Stack & Frame Loop
//! (`xrWaitFrame` → `xrBeginFrame` → `xrEndFrame`).
//!
//! Back-to-front submission order:
//! - **Layer 0:** `XrCompositionLayerPassthroughFB` (full-room color passthrough)
//! - **Layers 1..N:** `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR` (one per `monitor_id`)
//! - **Layer N+1 (optional):** `XrCompositionLayerProjection` (minimal laser pointers & grab handles)

use openxr as xr;
use openxr::sys as xr_sys;
use tracing::warn;

use crate::compositor::monitor_layers::{
    build_monitor_composition_layer, MonitorCompositionLayer, MonitorLayerSurface,
};
use crate::compositor::overlay::ProjectionOverlayLayer;
use crate::compositor::passthrough::build_passthrough_composition_layer;
use crate::error::ClientError;

/// Selects the `XrEnvironmentBlendMode` submitted in `XrFrameEndInfo`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum BlendModePreference {
    /// `XR_ENVIRONMENT_BLEND_MODE_OPAQUE` — standard Quest 3 passthrough + opaque monitor quads.
    #[default]
    Opaque,
    /// `XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND` — use when monitor quads use alpha-blended rounded corners.
    AlphaBlend,
}

impl BlendModePreference {
    pub fn to_openxr(self) -> xr_sys::EnvironmentBlendMode {
        match self {
            Self::Opaque => xr_sys::EnvironmentBlendMode::OPAQUE,
            Self::AlphaBlend => xr_sys::EnvironmentBlendMode::ALPHA_BLEND,
        }
    }
}

/// Diagnostic summary returned after each `xrWaitFrame → xrBeginFrame → xrEndFrame` tick.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FrameTickResult {
    pub predicted_display_time_ns: i64,
    pub predicted_display_period_ns: i64,
    pub should_render: bool,
    pub submitted_layer_count: usize,
    pub blend_mode: BlendModePreference,
}

/// Storage holding all concrete OpenXR composition layer structs for one frame so their
/// `*const XrCompositionLayerBaseHeader` pointers remain valid across `xrEndFrame`.
pub struct CompositorLayerStack {
    passthrough_layer: Option<xr_sys::CompositionLayerPassthroughFB>,
    monitor_layers: Vec<MonitorCompositionLayer>,
    overlay_layer: Option<xr_sys::CompositionLayerProjection>,
    max_layer_count: usize,
    cylinder_extension_enabled: bool,
}

impl CompositorLayerStack {
    pub fn new(max_layer_count: u32, cylinder_extension_enabled: bool) -> Self {
        Self {
            passthrough_layer: None,
            monitor_layers: Vec::with_capacity(6),
            overlay_layer: None,
            max_layer_count: max_layer_count.max(1) as usize,
            cylinder_extension_enabled,
        }
    }

    /// Rebuilds the back-to-front Painter's Algorithm layer stack for the current frame.
    pub fn prepare(
        &mut self,
        reference_space: xr_sys::Space,
        passthrough_handle: Option<xr_sys::PassthroughLayerFB>,
        monitors: &[MonitorLayerSurface],
        overlay: Option<&ProjectionOverlayLayer>,
    ) {
        self.passthrough_layer = passthrough_handle.map(build_passthrough_composition_layer);

        self.monitor_layers.clear();
        // Keep deterministic monitor ordering by monitor_id (Layers 1..N)
        let mut sorted: Vec<&MonitorLayerSurface> = monitors.iter().collect();
        sorted.sort_by_key(|m| m.layout.monitor_id);

        for surf in sorted {
            self.monitor_layers.push(build_monitor_composition_layer(
                surf,
                reference_space,
                self.cylinder_extension_enabled,
            ));
        }

        self.overlay_layer = overlay.map(ProjectionOverlayLayer::as_composition_layer);
    }

    /// Builds the ordered `*const XrCompositionLayerBaseHeader` slice in strict Painter's Algorithm
    /// order: `[Layer 0: Passthrough, Layers 1..N: Virtual Monitors, Optional Layer N+1: Overlay]`.
    pub fn collect_base_headers(&self) -> Vec<*const xr_sys::CompositionLayerBaseHeader> {
        let mut ptrs = Vec::with_capacity(
            1 + self.monitor_layers.len() + usize::from(self.overlay_layer.is_some()),
        );

        // Layer 0 — Full-Room Color Passthrough (back-most)
        if let Some(ref pt) = self.passthrough_layer {
            ptrs.push((pt as *const xr_sys::CompositionLayerPassthroughFB).cast());
        }

        // Layers 1..N — Virtual Monitors (Quad or Cylinder pointing directly at zero-copy XrSwapchain)
        for mon in &self.monitor_layers {
            if ptrs.len() >= self.max_layer_count {
                warn!(
                    max_layers = self.max_layer_count,
                    "Clamping virtual monitor layers to runtime max_layer_count"
                );
                break;
            }
            ptrs.push(mon.as_base_header());
        }

        // Layer N+1 — Minimal Interaction Overlay (front-most, optional)
        if let Some(ref ov) = self.overlay_layer {
            if ptrs.len() < self.max_layer_count {
                ptrs.push((ov as *const xr_sys::CompositionLayerProjection).cast());
            } else {
                warn!(
                    max_layers = self.max_layer_count,
                    "Skipping optional Layer N+1 overlay due to max_layer_count budget"
                );
            }
        }

        ptrs
    }

    pub fn monitor_layer_count(&self) -> usize {
        self.monitor_layers.len()
    }
}

/// Executes the low-overhead OpenXR compositor frame cycle (`xrWaitFrame → xrBeginFrame → xrEndFrame`).
pub struct CompositorFrameLoop {
    session: xr_sys::Session,
    wait_frame_fn: xr_sys::pfn::WaitFrame,
    begin_frame_fn: xr_sys::pfn::BeginFrame,
    end_frame_fn: xr_sys::pfn::EndFrame,
    blend_mode: BlendModePreference,
    stack: CompositorLayerStack,
}

impl CompositorFrameLoop {
    pub fn new(
        instance: &xr::Instance,
        session: xr_sys::Session,
        max_layer_count: u32,
        cylinder_extension_enabled: bool,
        blend_mode: BlendModePreference,
    ) -> Self {
        let fp = instance.fp();
        Self {
            session,
            wait_frame_fn: fp.wait_frame,
            begin_frame_fn: fp.begin_frame,
            end_frame_fn: fp.end_frame,
            blend_mode,
            stack: CompositorLayerStack::new(max_layer_count, cylinder_extension_enabled),
        }
    }

    pub fn set_blend_mode(&mut self, blend_mode: BlendModePreference) {
        self.blend_mode = blend_mode;
    }

    /// Runs one complete `xrWaitFrame → xrBeginFrame → xrEndFrame` frame tick.
    ///
    /// `on_before_submit` runs right after `xrBeginFrame` when `should_render == true` — ideal for
    /// calling `MultiMonitorDecodeManager::poll_render_all()` so the latest hardware-decoded frames
    /// land in each `XrSwapchain` right before compositor submission.
    pub fn tick_frame<F>(
        &mut self,
        reference_space: xr_sys::Space,
        passthrough_handle: Option<xr_sys::PassthroughLayerFB>,
        monitors: &[MonitorLayerSurface],
        overlay: Option<&ProjectionOverlayLayer>,
        mut on_before_submit: F,
    ) -> Result<FrameTickResult, ClientError>
    where
        F: FnMut(i64),
    {
        // 1. xrWaitFrame
        let wait_info = xr_sys::FrameWaitInfo {
            ty: xr_sys::FrameWaitInfo::TYPE,
            next: core::ptr::null(),
        };
        let mut frame_state = xr_sys::FrameState::out(core::ptr::null_mut());
        let wait_res =
            unsafe { (self.wait_frame_fn)(self.session, &wait_info, frame_state.as_mut_ptr()) };
        if wait_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(wait_res));
        }
        let frame_state = unsafe { frame_state.assume_init() };
        let should_render: bool = frame_state.should_render.into();
        let display_time = frame_state.predicted_display_time;

        // 2. xrBeginFrame
        let begin_info = xr_sys::FrameBeginInfo {
            ty: xr_sys::FrameBeginInfo::TYPE,
            next: core::ptr::null(),
        };
        let begin_res = unsafe { (self.begin_frame_fn)(self.session, &begin_info) };
        if begin_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(begin_res));
        }

        // 3. Prepare back-to-front Painter's Algorithm layer stack if compositor wants a frame
        let layer_ptrs = if should_render {
            on_before_submit(display_time.as_nanos());
            self.stack
                .prepare(reference_space, passthrough_handle, monitors, overlay);
            self.stack.collect_base_headers()
        } else {
            Vec::new()
        };

        // 4. xrEndFrame
        let end_info = xr_sys::FrameEndInfo {
            ty: xr_sys::FrameEndInfo::TYPE,
            next: core::ptr::null(),
            display_time,
            environment_blend_mode: self.blend_mode.to_openxr(),
            layer_count: layer_ptrs.len() as u32,
            layers: if layer_ptrs.is_empty() {
                core::ptr::null()
            } else {
                layer_ptrs.as_ptr()
            },
        };
        let end_res = unsafe { (self.end_frame_fn)(self.session, &end_info) };
        if end_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(end_res));
        }

        Ok(FrameTickResult {
            predicted_display_time_ns: display_time.as_nanos(),
            predicted_display_period_ns: frame_state.predicted_display_period.as_nanos(),
            should_render,
            submitted_layer_count: layer_ptrs.len(),
            blend_mode: self.blend_mode,
        })
    }

    /// Runs `xrWaitFrame → xrBeginFrame → xrEndFrame` where `build_monitors` executes right after
    /// `xrBeginFrame` with the exact predicted `xr_sys::Time` and display period (`dt_sec`).
    ///
    /// This lets `QuestControllerActions::poll_frame` + `SpatialWindowManager::update_frame` move
    /// and scale monitor quads with zero 1-frame lag before `xrEndFrame` submission.
    pub fn tick_frame_dynamic<F>(
        &mut self,
        reference_space: xr_sys::Space,
        passthrough_handle: Option<xr_sys::PassthroughLayerFB>,
        overlay: Option<&ProjectionOverlayLayer>,
        mut build_monitors: F,
    ) -> Result<FrameTickResult, ClientError>
    where
        F: FnMut(xr_sys::Time, f32) -> Vec<MonitorLayerSurface>,
    {
        let wait_info = xr_sys::FrameWaitInfo {
            ty: xr_sys::FrameWaitInfo::TYPE,
            next: core::ptr::null(),
        };
        let mut frame_state = xr_sys::FrameState::out(core::ptr::null_mut());
        let wait_res =
            unsafe { (self.wait_frame_fn)(self.session, &wait_info, frame_state.as_mut_ptr()) };
        if wait_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(wait_res));
        }
        let frame_state = unsafe { frame_state.assume_init() };
        let should_render: bool = frame_state.should_render.into();
        let display_time = frame_state.predicted_display_time;
        let period_ns = frame_state.predicted_display_period.as_nanos();
        let dt_sec = if period_ns > 0 {
            (period_ns as f32 / 1_000_000_000.0).clamp(0.004, 0.05)
        } else {
            1.0 / 90.0
        };

        let begin_info = xr_sys::FrameBeginInfo {
            ty: xr_sys::FrameBeginInfo::TYPE,
            next: core::ptr::null(),
        };
        let begin_res = unsafe { (self.begin_frame_fn)(self.session, &begin_info) };
        if begin_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(begin_res));
        }

        let layer_ptrs = if should_render {
            let monitors = build_monitors(display_time, dt_sec);
            self.stack
                .prepare(reference_space, passthrough_handle, &monitors, overlay);
            self.stack.collect_base_headers()
        } else {
            Vec::new()
        };

        let end_info = xr_sys::FrameEndInfo {
            ty: xr_sys::FrameEndInfo::TYPE,
            next: core::ptr::null(),
            display_time,
            environment_blend_mode: self.blend_mode.to_openxr(),
            layer_count: layer_ptrs.len() as u32,
            layers: if layer_ptrs.is_empty() {
                core::ptr::null()
            } else {
                layer_ptrs.as_ptr()
            },
        };
        let end_res = unsafe { (self.end_frame_fn)(self.session, &end_info) };
        if end_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(end_res));
        }

        Ok(FrameTickResult {
            predicted_display_time_ns: display_time.as_nanos(),
            predicted_display_period_ns: period_ns,
            should_render,
            submitted_layer_count: layer_ptrs.len(),
            blend_mode: self.blend_mode,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::SpatialQuadLayout;

    fn make_surface(id: u8, yaw: f32, curved: bool) -> MonitorLayerSurface {
        MonitorLayerSurface::from_arc_layout(
            SpatialQuadLayout {
                monitor_id: id,
                distance_m: 1.30,
                yaw_deg: yaw,
                width_m: 1.20,
                height_m: 0.675,
                curved_cylinder: curved,
            },
            xr_sys::Swapchain::from_raw(100 + id as u64),
            2560,
            1440,
            0.0,
            false,
        )
    }

    #[test]
    fn painters_algorithm_submits_passthrough_then_monitors_then_optional_overlay() {
        let mut stack = CompositorLayerStack::new(16, true);
        let monitors = [
            make_surface(2, 34.0, false),
            make_surface(0, -34.0, false),
            make_surface(1, 0.0, true),
        ];

        let view = xr_sys::CompositionLayerProjectionView {
            ty: xr_sys::CompositionLayerProjectionView::TYPE,
            next: core::ptr::null(),
            pose: xr_sys::Posef::IDENTITY,
            fov: xr_sys::Fovf::default(),
            sub_image: xr_sys::SwapchainSubImage {
                swapchain: xr_sys::Swapchain::from_raw(999),
                image_rect: xr_sys::Rect2Di {
                    offset: xr_sys::Offset2Di { x: 0, y: 0 },
                    extent: xr_sys::Extent2Di {
                        width: 1024,
                        height: 1024,
                    },
                },
                image_array_index: 0,
            },
        };
        let overlay = ProjectionOverlayLayer::new(xr_sys::Space::NULL, view, view);

        stack.prepare(
            xr_sys::Space::NULL,
            Some(xr_sys::PassthroughLayerFB::from_raw(7)),
            &monitors,
            Some(&overlay),
        );

        let headers = stack.collect_base_headers();
        // Layer 0 (Passthrough) + Layers 1..3 (Monitors 0, 1, 2) + Layer 4 (Projection Overlay)
        assert_eq!(headers.len(), 5);

        unsafe {
            assert_eq!((*headers[0]).ty, xr_sys::CompositionLayerPassthroughFB::TYPE);
            assert_eq!((*headers[1]).ty, xr_sys::CompositionLayerQuad::TYPE);
            assert_eq!((*headers[2]).ty, xr_sys::CompositionLayerCylinderKHR::TYPE);
            assert_eq!((*headers[3]).ty, xr_sys::CompositionLayerQuad::TYPE);
            assert_eq!((*headers[4]).ty, xr_sys::CompositionLayerProjection::TYPE);
        }

        assert_eq!(
            BlendModePreference::Opaque.to_openxr(),
            xr_sys::EnvironmentBlendMode::OPAQUE
        );
        assert_eq!(
            BlendModePreference::AlphaBlend.to_openxr(),
            xr_sys::EnvironmentBlendMode::ALPHA_BLEND
        );
    }
}
