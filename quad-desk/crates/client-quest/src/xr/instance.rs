//! OpenXR instance bootstrap (`xrCreateInstance`), Android loader initialization,
//! HMD system capability queries, and extension dispatch-table resolution for Quest 3.

use std::ffi::{c_void, CStr};

use openxr as xr;
use tracing::{info, warn};

use crate::error::ClientError;
use crate::xr::extensions::{
    negotiate_extensions, AvailableExtensions, ExtensionPolicy, NegotiatedExtensions,
    EXT_ANDROID_SURFACE_SWAPCHAIN,
};

/// Configuration for initializing the Quest 3 OpenXR instance.
#[derive(Clone, Debug)]
pub struct QuestXrConfig {
    pub application_name: String,
    pub application_version: u32,
    pub engine_name: String,
    pub engine_version: u32,
    pub extension_policy: ExtensionPolicy,
}

impl Default for QuestXrConfig {
    fn default() -> Self {
        Self {
            application_name: "QuadDesk".to_string(),
            application_version: 1,
            engine_name: "QuadDeskNativeXR".to_string(),
            engine_version: 1,
            extension_policy: ExtensionPolicy::default(),
        }
    }
}

/// Resolved `XR_KHR_android_surface_swapchain` function pointer (`xrCreateSwapchainAndroidSurfaceKHR`).
///
/// Resolved directly through `xrGetInstanceProcAddr` so it works identically across `openxr 0.22+`
/// releases and exposes the exact entry point needed in Section 4B to bind an `AMediaCodec`
/// `ANativeWindow` / Android `Surface` directly to an `XrSwapchain`.
#[cfg(target_os = "android")]
#[derive(Copy, Clone)]
pub struct AndroidSurfaceSwapchainFp {
    pub create_swapchain_android_surface: xr::sys::pfn::CreateSwapchainAndroidSurfaceKHR,
}

#[cfg(target_os = "android")]
impl AndroidSurfaceSwapchainFp {
    pub fn load(entry: &xr::Entry, instance: &xr::Instance) -> Result<Self, ClientError> {
        let mut pfn = None;
        let res = unsafe {
            (entry.fp().get_instance_proc_addr)(
                instance.as_raw(),
                c"xrCreateSwapchainAndroidSurfaceKHR".as_ptr(),
                &mut pfn,
            )
        };
        if res.into_raw() < 0 {
            return Err(ClientError::OpenXr(res));
        }
        let raw_fn = pfn.ok_or(ClientError::MissingProcAddr(
            "xrCreateSwapchainAndroidSurfaceKHR",
        ))?;
        let create_swapchain_android_surface: xr::sys::pfn::CreateSwapchainAndroidSurfaceKHR =
            unsafe { core::mem::transmute(raw_fn) };
        Ok(Self {
            create_swapchain_android_surface,
        })
    }
}

/// Hardware & runtime capability summary probed from the Quest 3 OpenXR runtime.
#[derive(Clone, Debug)]
pub struct QuestRuntimeCapabilities {
    pub runtime_name: String,
    pub runtime_version: String,
    pub system_name: String,
    pub max_swapchain_width: u32,
    pub max_swapchain_height: u32,
    pub max_layer_count: u32,
    pub supports_passthrough: bool,
    pub supports_color_passthrough: bool,
    pub supports_hand_tracking: bool,
    pub negotiated_extensions: NegotiatedExtensions,
}

/// Live OpenXR instance + resolved HMD system and Quest 3 extension dispatch tables.
pub struct QuestXrInstance {
    entry: xr::Entry,
    instance: xr::Instance,
    system: xr::SystemId,
    capabilities: QuestRuntimeCapabilities,
    passthrough_fp: xr::raw::PassthroughFB,
    #[cfg(target_os = "android")]
    android_surface_swapchain_fp: AndroidSurfaceSwapchainFp,
}

impl QuestXrInstance {
    /// Loads `libopenxr_loader.so` (or uses the statically linked loader when built with
    /// `--no-default-features --features openxr-static`), initializes the Android loader context,
    /// validates all required Quest 3 extensions, calls `xrCreateInstance`, and queries HMD capabilities.
    pub fn create(config: QuestXrConfig) -> Result<Self, ClientError> {
        // 1. Acquire OpenXR Entry (dynamic libopenxr_loader.so or statically linked loader)
        #[cfg(feature = "openxr-static")]
        let entry = xr::Entry::linked();

        #[cfg(not(feature = "openxr-static"))]
        let entry = unsafe {
            xr::Entry::load().map_err(|e| ClientError::LoaderUnavailable(e.to_string()))?
        };

        // 2. Android requires xrInitializeLoaderKHR with JavaVM + Activity context
        //    (populated automatically by `android-activity` via `ndk-context` before `android_main`).
        #[cfg(target_os = "android")]
        entry
            .initialize_android_loader()
            .map_err(|e| ClientError::AndroidLoaderInit(e.to_string()))?;

        // 3. Enumerate supported instance extensions and negotiate required + optional set.
        let raw_available = entry.enumerate_extensions()?;
        let available = AvailableExtensions::from_openxr(&raw_available);
        let negotiated = negotiate_extensions(available, config.extension_policy)?;
        let enabled_ext_set = negotiated.to_openxr_extension_set();

        info!(
            extensions = ?negotiated.enabled_extension_names(),
            graphics = ?negotiated.graphics_backend,
            "Creating Quest 3 OpenXR instance"
        );

        // 4. xrCreateInstance (chains XrInstanceCreateInfoAndroidKHR automatically on Android).
        let app_info = xr::ApplicationInfo {
            application_name: &config.application_name,
            application_version: config.application_version,
            engine_name: &config.engine_name,
            engine_version: config.engine_version,
            api_version: xr::Version::new(1, 0, 34),
        };
        let instance = entry.create_instance(&app_info, &enabled_ext_set, &[])?;

        // 5. Resolve Head-Mounted Display system ID.
        let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)?;

        // 6. Query runtime properties and chained passthrough/hand-tracking system capabilities.
        let inst_props = instance.properties()?;
        let (system_name, max_w, max_h, max_layers, supports_pt, supports_color_pt, supports_hands) =
            query_system_capabilities(&instance, system, negotiated)?;

        // 7. Resolve extension function pointer tables immediately so missing symbols fail fast.
        let passthrough_fp = unsafe { xr::raw::PassthroughFB::load(&entry, instance.as_raw())? };

        #[cfg(target_os = "android")]
        let android_surface_swapchain_fp = AndroidSurfaceSwapchainFp::load(&entry, &instance)?;

        #[cfg(not(target_os = "android"))]
        verify_surface_swapchain_symbol(&entry, &instance)?;

        let capabilities = QuestRuntimeCapabilities {
            runtime_name: inst_props.runtime_name,
            runtime_version: format!(
                "{}.{}.{}",
                inst_props.runtime_version.major(),
                inst_props.runtime_version.minor(),
                inst_props.runtime_version.patch()
            ),
            system_name,
            max_swapchain_width: max_w,
            max_swapchain_height: max_h,
            max_layer_count: max_layers,
            supports_passthrough: supports_pt,
            supports_color_passthrough: supports_color_pt,
            supports_hand_tracking: supports_hands,
            negotiated_extensions: negotiated,
        };

        info!(
            runtime = %capabilities.runtime_name,
            version = %capabilities.runtime_version,
            system = %capabilities.system_name,
            max_layers = capabilities.max_layer_count,
            max_swapchain = format!("{}x{}", capabilities.max_swapchain_width, capabilities.max_swapchain_height),
            color_passthrough = capabilities.supports_color_passthrough,
            hand_tracking = capabilities.supports_hand_tracking,
            "Quest 3 OpenXR instance ready"
        );

        if capabilities.max_layer_count < 5 {
            warn!(
                max_layers = capabilities.max_layer_count,
                "Runtime advertises fewer than 5 composition layers (1 passthrough + 4 monitors)"
            );
        }

        Ok(Self {
            entry,
            instance,
            system,
            capabilities,
            passthrough_fp,
            #[cfg(target_os = "android")]
            android_surface_swapchain_fp,
        })
    }

    pub fn entry(&self) -> &xr::Entry {
        &self.entry
    }

    pub fn instance(&self) -> &xr::Instance {
        &self.instance
    }

    pub fn system(&self) -> xr::SystemId {
        self.system
    }

    pub fn capabilities(&self) -> &QuestRuntimeCapabilities {
        &self.capabilities
    }

    pub fn negotiated_extensions(&self) -> NegotiatedExtensions {
        self.capabilities.negotiated_extensions
    }

    /// Raw `XR_FB_passthrough` dispatch table for creating the full-room passthrough layer.
    pub fn passthrough_fp(&self) -> &xr::raw::PassthroughFB {
        &self.passthrough_fp
    }

    /// Resolved `XR_KHR_android_surface_swapchain` function pointer for creating zero-copy
    /// `Surface`-backed `XrSwapchain` handles fed directly by `AMediaCodec`.
    #[cfg(target_os = "android")]
    pub fn android_surface_swapchain_fp(&self) -> AndroidSurfaceSwapchainFp {
        self.android_surface_swapchain_fp
    }
}

fn query_system_capabilities(
    instance: &xr::Instance,
    system: xr::SystemId,
    negotiated: NegotiatedExtensions,
) -> Result<(String, u32, u32, u32, bool, bool, bool), ClientError> {
    let mut hand_props = xr::sys::SystemHandTrackingPropertiesEXT {
        ty: xr::sys::SystemHandTrackingPropertiesEXT::TYPE,
        next: core::ptr::null_mut(),
        supports_hand_tracking: xr::sys::FALSE,
    };

    let mut passthrough_props = xr::sys::SystemPassthroughProperties2FB {
        ty: xr::sys::SystemPassthroughProperties2FB::TYPE,
        next: if negotiated.hand_tracking {
            (&mut hand_props as *mut xr::sys::SystemHandTrackingPropertiesEXT).cast::<c_void>()
        } else {
            core::ptr::null_mut()
        },
        capabilities: xr::sys::PassthroughCapabilityFlagsFB::EMPTY,
    };

    let mut sys_props = xr::sys::SystemProperties::out(
        (&mut passthrough_props as *mut xr::sys::SystemPassthroughProperties2FB).cast::<c_void>(),
    );

    let res = unsafe {
        (instance.fp().get_system_properties)(
            instance.as_raw(),
            system,
            sys_props.as_mut_ptr(),
        )
    };
    if res.into_raw() < 0 {
        return Err(ClientError::OpenXr(res));
    }

    let sys_props = unsafe { sys_props.assume_init() };
    let system_name = unsafe {
        CStr::from_ptr(sys_props.system_name.as_ptr())
            .to_string_lossy()
            .into_owned()
    };

    let caps = passthrough_props.capabilities;
    let supports_pt = caps.contains(xr::sys::PassthroughCapabilityFlagsFB::BIT);
    let supports_color_pt = caps.contains(xr::sys::PassthroughCapabilityFlagsFB::COLOR);
    let supports_hands = negotiated.hand_tracking && hand_props.supports_hand_tracking.into();

    Ok((
        system_name,
        sys_props.graphics_properties.max_swapchain_image_width,
        sys_props.graphics_properties.max_swapchain_height,
        sys_props.graphics_properties.max_layer_count,
        supports_pt,
        supports_color_pt,
        supports_hands,
    ))
}

#[cfg(not(target_os = "android"))]
fn verify_surface_swapchain_symbol(
    entry: &xr::Entry,
    instance: &xr::Instance,
) -> Result<(), ClientError> {
    let mut pfn = None;
    let res = unsafe {
        (entry.fp().get_instance_proc_addr)(
            instance.as_raw(),
            c"xrCreateSwapchainAndroidSurfaceKHR".as_ptr(),
            &mut pfn,
        )
    };
    if res.into_raw() < 0 || pfn.is_none() {
        return Err(ClientError::MissingRequiredExtension(
            EXT_ANDROID_SURFACE_SWAPCHAIN,
        ));
    }
    Ok(())
}
