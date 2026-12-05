//! Layer 0 — Full-Room Color Passthrough (`XR_FB_passthrough`).
//!
//! Uses `XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB` so the user's physical keyboard,
//! mouse, and desk remain crisp and continuously visible beneath the floating virtual monitors.

use openxr::sys as xr_sys;
use tracing::info;

use crate::error::ClientError;
use crate::xr::QuestXrInstance;

/// Owns the `XrPassthroughFB` instance and full-room `XrPassthroughLayerFB` handle for Layer 0.
pub struct QuestPassthrough {
    passthrough: xr_sys::PassthroughFB,
    layer: xr_sys::PassthroughLayerFB,
    fp: openxr::raw::PassthroughFB,
    running: bool,
}

impl QuestPassthrough {
    /// Creates and immediately starts full-room reconstruction passthrough (`Layer 0`).
    pub fn start(
        xr_instance: &QuestXrInstance,
        session: xr_sys::Session,
    ) -> Result<Self, ClientError> {
        let fp = *xr_instance.passthrough_fp();

        let pt_info = xr_sys::PassthroughCreateInfoFB {
            ty: xr_sys::PassthroughCreateInfoFB::TYPE,
            next: core::ptr::null(),
            flags: xr_sys::PassthroughFlagsFB::IS_RUNNING_AT_CREATION,
        };
        let mut passthrough = xr_sys::PassthroughFB::NULL;
        let res = unsafe { (fp.create_passthrough)(session, &pt_info, &mut passthrough) };
        if res.into_raw() < 0 {
            return Err(ClientError::OpenXr(res));
        }

        let layer_info = xr_sys::PassthroughLayerCreateInfoFB {
            ty: xr_sys::PassthroughLayerCreateInfoFB::TYPE,
            next: core::ptr::null(),
            passthrough,
            flags: xr_sys::PassthroughFlagsFB::IS_RUNNING_AT_CREATION,
            purpose: xr_sys::PassthroughLayerPurposeFB::RECONSTRUCTION,
        };
        let mut layer = xr_sys::PassthroughLayerFB::NULL;
        let layer_res = unsafe { (fp.create_passthrough_layer)(session, &layer_info, &mut layer) };
        if layer_res.into_raw() < 0 {
            unsafe {
                let _ = (fp.destroy_passthrough)(passthrough);
            }
            return Err(ClientError::OpenXr(layer_res));
        }

        info!("Started Layer 0 XR_FB_passthrough (RECONSTRUCTION full-room color passthrough)");

        Ok(Self {
            passthrough,
            layer,
            fp,
            running: true,
        })
    }

    /// Pauses or resumes the passthrough layer without tearing down its OpenXR handles.
    pub fn set_running(&mut self, run: bool) -> Result<(), ClientError> {
        if self.running == run {
            return Ok(());
        }
        let res = if run {
            unsafe { (self.fp.passthrough_layer_resume)(self.layer) }
        } else {
            unsafe { (self.fp.passthrough_layer_pause)(self.layer) }
        };
        if res.into_raw() < 0 {
            return Err(ClientError::OpenXr(res));
        }
        self.running = run;
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn raw_layer(&self) -> xr_sys::PassthroughLayerFB {
        self.layer
    }

    /// Builds the `XrCompositionLayerPassthroughFB` submitted at index 0 (back-most layer)
    /// of the Painter's Algorithm compositor stack.
    pub fn composition_layer(&self) -> xr_sys::CompositionLayerPassthroughFB {
        build_passthrough_composition_layer(self.layer)
    }
}

impl Drop for QuestPassthrough {
    fn drop(&mut self) {
        unsafe {
            if self.layer != xr_sys::PassthroughLayerFB::NULL {
                let _ = (self.fp.destroy_passthrough_layer)(self.layer);
                self.layer = xr_sys::PassthroughLayerFB::NULL;
            }
            if self.passthrough != xr_sys::PassthroughFB::NULL {
                let _ = (self.fp.destroy_passthrough)(self.passthrough);
                self.passthrough = xr_sys::PassthroughFB::NULL;
            }
        }
    }
}

/// Pure constructor for `XrCompositionLayerPassthroughFB` (testable without a live HMD).
pub fn build_passthrough_composition_layer(
    layer_handle: xr_sys::PassthroughLayerFB,
) -> xr_sys::CompositionLayerPassthroughFB {
    xr_sys::CompositionLayerPassthroughFB {
        ty: xr_sys::CompositionLayerPassthroughFB::TYPE,
        next: core::ptr::null(),
        flags: xr_sys::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA,
        space: xr_sys::Space::NULL,
        layer_handle,
    }
}
