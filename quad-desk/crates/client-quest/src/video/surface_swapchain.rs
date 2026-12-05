//! Section 4B (Steps 1–2): `XR_KHR_android_surface_swapchain` → `ANativeWindow` bridge.
//!
//! For each active `monitor_id`:
//! 1. Calls `xrCreateSwapchainAndroidSurfaceKHR` to obtain `(XrSwapchain, jobject Surface)`.
//! 2. Converts the JNI `Surface` to an `ANativeWindow` via `ANativeWindow_fromSurface`.
//! 3. Releases the temporary JNI `Surface` reference while keeping the refcounted `ANativeWindow`
//!    and `XrSwapchain` alive for direct `AMediaCodec` hardware output.

use std::ffi::c_void;
use std::ptr::NonNull;

use jni::objects::JObject;
use jni::JavaVM;
use ndk::native_window::NativeWindow;
use openxr as xr;
use tracing::info;

use crate::error::ClientError;
use crate::video::config::MonitorDecodeSpec;
use crate::xr::QuestXrInstance;

/// Owns one OpenXR `XrSwapchain` backed by an Android `Surface` and its `ANativeWindow` handle.
///
/// Safety invariant: any `AMediaCodec` configured against `native_window()` MUST be stopped and
/// deleted BEFORE this struct is dropped (enforced by field order in `ZeroCopyMonitorPipeline`).
pub struct AndroidSurfaceSwapchain {
    monitor_id: u8,
    width: u32,
    height: u32,
    destroy_swapchain_fn: xr::sys::pfn::DestroySwapchain,
    swapchain: xr::sys::Swapchain,
    native_window: NativeWindow,
}

impl AndroidSurfaceSwapchain {
    /// Creates an OpenXR Android Surface swapchain for `spec` and converts its `jobject Surface`
    /// into an owned `ANativeWindow`.
    pub fn create(
        xr_instance: &QuestXrInstance,
        session: xr::sys::Session,
        spec: MonitorDecodeSpec,
    ) -> Result<Self, ClientError> {
        let create_info = spec.to_android_surface_swapchain_create_info();
        let surface_fp = xr_instance.android_surface_swapchain_fp();

        let mut swapchain = xr::sys::Swapchain::NULL;
        let mut surface_jobject: *mut c_void = core::ptr::null_mut();

        let xr_res = unsafe {
            (surface_fp.create_swapchain_android_surface)(
                session,
                &create_info,
                &mut swapchain,
                &mut surface_jobject,
            )
        };
        if xr_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(xr_res));
        }
        if swapchain == xr::sys::Swapchain::NULL || surface_jobject.is_null() {
            return Err(ClientError::SurfaceSwapchain(format!(
                "xrCreateSwapchainAndroidSurfaceKHR returned null handle for monitor {}",
                spec.monitor_id
            )));
        }

        let destroy_swapchain_fn = xr_instance.instance().fp().destroy_swapchain;

        // Convert the returned Android `Surface` jobject into an `ANativeWindow` using JNI.
        let native_window = match surface_jobject_to_native_window(surface_jobject) {
            Ok(win) => win,
            Err(err) => {
                // Clean up swapchain if JNI conversion fails.
                unsafe {
                    let _ = (destroy_swapchain_fn)(swapchain);
                }
                return Err(err);
            }
        };

        info!(
            monitor_id = spec.monitor_id,
            width = spec.width,
            height = spec.height,
            "Created zero-copy XrSwapchain + ANativeWindow via XR_KHR_android_surface_swapchain"
        );

        Ok(Self {
            monitor_id: spec.monitor_id,
            width: spec.width,
            height: spec.height,
            destroy_swapchain_fn,
            swapchain,
            native_window,
        })
    }

    pub fn monitor_id(&self) -> u8 {
        self.monitor_id
    }

    pub fn resolution(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Raw `XrSwapchain` handle to attach directly to `XrCompositionLayerQuad` or
    /// `XrCompositionLayerCylinderKHR` (`subImage.swapchain`).
    pub fn raw_swapchain(&self) -> xr::sys::Swapchain {
        self.swapchain
    }

    /// Owned `ANativeWindow` passed directly into `AMediaCodec_configure`.
    pub fn native_window(&self) -> &NativeWindow {
        &self.native_window
    }

    /// Raw `*mut ANativeWindow` pointer for `AMediaCodec_configure`.
    pub fn native_window_ptr(&self) -> *mut ndk_sys::ANativeWindow {
        self.native_window.ptr().as_ptr()
    }
}

impl Drop for AndroidSurfaceSwapchain {
    fn drop(&mut self) {
        // NativeWindow drops after this method returns, releasing its ANativeWindow refcount,
        // while xrDestroySwapchain releases the OpenXR runtime swapchain handle.
        if self.swapchain != xr::sys::Swapchain::NULL {
            unsafe {
                let _ = (self.destroy_swapchain_fn)(self.swapchain);
            }
            self.swapchain = xr::sys::Swapchain::NULL;
        }
    }
}

/// Converts a JNI `android.view.Surface` `jobject` returned by `xrCreateSwapchainAndroidSurfaceKHR`
/// into an owned `ndk::native_window::NativeWindow` via `ANativeWindow_fromSurface`, then deletes
/// the temporary local JNI reference.
fn surface_jobject_to_native_window(surface_jobject: *mut c_void) -> Result<NativeWindow, ClientError> {
    let ctx = ndk_context::android_context();
    let vm = unsafe {
        JavaVM::from_raw(ctx.vm().cast())
            .map_err(|e| ClientError::Jni(format!("JavaVM::from_raw: {e}")))?
    };

    let mut env = vm
        .attach_current_thread()
        .map_err(|e| ClientError::Jni(format!("attach_current_thread: {e}")))?;

    let raw_window = unsafe {
        ndk_sys::ANativeWindow_fromSurface(
            env.get_raw().cast::<ndk_sys::JNIEnv>(),
            surface_jobject.cast::<ndk_sys::jobject>(),
        )
    };

    // Release the local JNI Surface reference; ANativeWindow_fromSurface already holds a native ref.
    unsafe {
        let local_surface = JObject::from_raw(surface_jobject.cast());
        let _ = env.delete_local_ref(local_surface);
    }

    let non_null = NonNull::new(raw_window).ok_or_else(|| {
        ClientError::SurfaceSwapchain("ANativeWindow_fromSurface returned null".to_string())
    })?;

    // SAFETY: `ANativeWindow_fromSurface` returns a freshly acquired `ANativeWindow*` reference,
    // matching `NativeWindow::from_ptr`'s ownership contract (calls `ANativeWindow_release` on drop).
    Ok(unsafe { NativeWindow::from_ptr(non_null) })
}
