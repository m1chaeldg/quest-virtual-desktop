//! Section 4A — Required & Optional OpenXR Extensions for Meta Quest 3.
//!
//! Required during `xrCreateInstance`:
//! - `XR_KHR_android_create_instance` (required on Android)
//! - `XR_KHR_vulkan_enable2` or `XR_KHR_opengl_es_enable` (graphics binding)
//! - `XR_FB_passthrough` (mixed-reality color passthrough for desk/keyboard visibility)
//! - `XR_KHR_android_surface_swapchain` (zero-copy Android `Surface` backed by `XrSwapchain`)
//!
//! Optional (auto-enabled when advertised by the Quest runtime):
//! - `XR_KHR_composition_layer_cylinder` (curved ultrawide monitor layers)
//! - `XR_EXT_hand_tracking` (pinch-to-click without picking up controllers)

use openxr::ExtensionSet;

use crate::error::ClientError;

pub const EXT_ANDROID_CREATE_INSTANCE: &str = "XR_KHR_android_create_instance";
pub const EXT_VULKAN_ENABLE2: &str = "XR_KHR_vulkan_enable2";
pub const EXT_OPENGL_ES_ENABLE: &str = "XR_KHR_opengl_es_enable";
pub const EXT_FB_PASSTHROUGH: &str = "XR_FB_passthrough";
pub const EXT_ANDROID_SURFACE_SWAPCHAIN: &str = "XR_KHR_android_surface_swapchain";
pub const EXT_COMPOSITION_LAYER_CYLINDER: &str = "XR_KHR_composition_layer_cylinder";
pub const EXT_HAND_TRACKING: &str = "XR_EXT_hand_tracking";

/// Required OpenXR extensions enabled during `xrCreateInstance` (Vulkan2 default).
pub const REQUIRED_OPENXR_EXTENSIONS: &[&str] = &[
    EXT_ANDROID_CREATE_INSTANCE,
    EXT_VULKAN_ENABLE2,
    EXT_FB_PASSTHROUGH,
    EXT_ANDROID_SURFACE_SWAPCHAIN,
];

/// Optional OpenXR extensions enabled when supported by the headset runtime.
pub const OPTIONAL_OPENXR_EXTENSIONS: &[&str] = &[
    EXT_COMPOSITION_LAYER_CYLINDER,
    EXT_HAND_TRACKING,
];

/// Active graphics binding selected during `xrCreateInstance`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GraphicsBackend {
    /// `XR_KHR_vulkan_enable2` — preferred on Quest 3 (Adreno 740 / Snapdragon XR2 Gen 2).
    Vulkan2,
    /// `XR_KHR_opengl_es_enable` — fallback graphics binding.
    OpenGlEs,
}

impl GraphicsBackend {
    pub fn extension_name(self) -> &'static str {
        match self {
            Self::Vulkan2 => EXT_VULKAN_ENABLE2,
            Self::OpenGlEs => EXT_OPENGL_ES_ENABLE,
        }
    }
}

/// Caller preference for selecting the OpenXR graphics binding extension.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GraphicsPreference {
    PreferVulkan2,
    ForceVulkan2,
    ForceOpenGlEs,
}

/// Snapshot of relevant OpenXR extensions reported by `xrEnumerateInstanceExtensionProperties`.
///
/// Kept as a plain Rust struct so extension negotiation can be unit-tested on any host OS
/// without an attached Quest 3 runtime.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AvailableExtensions {
    pub android_create_instance: bool,
    pub vulkan_enable2: bool,
    pub opengl_es_enable: bool,
    pub fb_passthrough: bool,
    pub android_surface_swapchain: bool,
    pub composition_layer_cylinder: bool,
    pub hand_tracking: bool,
}

impl AvailableExtensions {
    pub fn from_openxr(ext: &ExtensionSet) -> Self {
        Self {
            android_create_instance: ext.khr_android_create_instance,
            vulkan_enable2: ext.khr_vulkan_enable2,
            opengl_es_enable: ext.khr_opengl_es_enable,
            fb_passthrough: ext.fb_passthrough,
            android_surface_swapchain: ext.khr_android_surface_swapchain,
            composition_layer_cylinder: ext.khr_composition_layer_cylinder,
            hand_tracking: ext.ext_hand_tracking,
        }
    }
}

/// Policy controlling which optional extensions to request alongside the mandatory Quest 3 set.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPolicy {
    pub graphics: GraphicsPreference,
    pub require_android_create_instance: bool,
    pub enable_cylinder_layer_if_supported: bool,
    pub enable_hand_tracking_if_supported: bool,
}

impl Default for ExtensionPolicy {
    fn default() -> Self {
        Self {
            graphics: GraphicsPreference::PreferVulkan2,
            require_android_create_instance: cfg!(target_os = "android"),
            enable_cylinder_layer_if_supported: true,
            enable_hand_tracking_if_supported: true,
        }
    }
}

/// Final validated set of OpenXR extensions passed to `xrCreateInstance`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NegotiatedExtensions {
    pub android_create_instance: bool,
    pub graphics_backend: GraphicsBackend,
    pub fb_passthrough: bool,
    pub android_surface_swapchain: bool,
    pub composition_layer_cylinder: bool,
    pub hand_tracking: bool,
}

impl NegotiatedExtensions {
    /// Converts the negotiated capabilities directly into an `openxr::ExtensionSet`
    /// ready to pass into `openxr::Entry::create_instance`.
    pub fn to_openxr_extension_set(self) -> ExtensionSet {
        let mut set = ExtensionSet::default();
        set.khr_android_create_instance = self.android_create_instance;
        match self.graphics_backend {
            GraphicsBackend::Vulkan2 => set.khr_vulkan_enable2 = true,
            GraphicsBackend::OpenGlEs => set.khr_opengl_es_enable = true,
        }
        set.fb_passthrough = self.fb_passthrough;
        set.khr_android_surface_swapchain = self.android_surface_swapchain;
        set.khr_composition_layer_cylinder = self.composition_layer_cylinder;
        set.ext_hand_tracking = self.hand_tracking;
        set
    }

    /// Returns the exact list of OpenXR extension names enabled for telemetry & diagnostics.
    pub fn enabled_extension_names(self) -> Vec<&'static str> {
        let mut names = Vec::with_capacity(6);
        if self.android_create_instance {
            names.push(EXT_ANDROID_CREATE_INSTANCE);
        }
        names.push(self.graphics_backend.extension_name());
        if self.fb_passthrough {
            names.push(EXT_FB_PASSTHROUGH);
        }
        if self.android_surface_swapchain {
            names.push(EXT_ANDROID_SURFACE_SWAPCHAIN);
        }
        if self.composition_layer_cylinder {
            names.push(EXT_COMPOSITION_LAYER_CYLINDER);
        }
        if self.hand_tracking {
            names.push(EXT_HAND_TRACKING);
        }
        names
    }
}

/// Validates all mandatory Quest 3 extensions and enables optional extensions when available.
pub fn negotiate_extensions(
    available: AvailableExtensions,
    policy: ExtensionPolicy,
) -> Result<NegotiatedExtensions, ClientError> {
    if policy.require_android_create_instance && !available.android_create_instance {
        return Err(ClientError::MissingRequiredExtension(
            EXT_ANDROID_CREATE_INSTANCE,
        ));
    }

    let graphics_backend = match policy.graphics {
        GraphicsPreference::PreferVulkan2 => {
            if available.vulkan_enable2 {
                GraphicsBackend::Vulkan2
            } else if available.opengl_es_enable {
                GraphicsBackend::OpenGlEs
            } else {
                return Err(ClientError::NoSupportedGraphicsExtension);
            }
        }
        GraphicsPreference::ForceVulkan2 => {
            if available.vulkan_enable2 {
                GraphicsBackend::Vulkan2
            } else {
                return Err(ClientError::MissingRequiredExtension(EXT_VULKAN_ENABLE2));
            }
        }
        GraphicsPreference::ForceOpenGlEs => {
            if available.opengl_es_enable {
                GraphicsBackend::OpenGlEs
            } else {
                return Err(ClientError::MissingRequiredExtension(EXT_OPENGL_ES_ENABLE));
            }
        }
    };

    if !available.fb_passthrough {
        return Err(ClientError::MissingRequiredExtension(EXT_FB_PASSTHROUGH));
    }

    if !available.android_surface_swapchain {
        return Err(ClientError::MissingRequiredExtension(
            EXT_ANDROID_SURFACE_SWAPCHAIN,
        ));
    }

    Ok(NegotiatedExtensions {
        android_create_instance: available.android_create_instance,
        graphics_backend,
        fb_passthrough: true,
        android_surface_swapchain: true,
        composition_layer_cylinder: policy.enable_cylinder_layer_if_supported
            && available.composition_layer_cylinder,
        hand_tracking: policy.enable_hand_tracking_if_supported && available.hand_tracking,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quest3_full_extensions() -> AvailableExtensions {
        AvailableExtensions {
            android_create_instance: true,
            vulkan_enable2: true,
            opengl_es_enable: true,
            fb_passthrough: true,
            android_surface_swapchain: true,
            composition_layer_cylinder: true,
            hand_tracking: true,
        }
    }

    #[test]
    fn quest3_enables_all_required_and_optional_extensions_with_vulkan2() {
        let policy = ExtensionPolicy {
            require_android_create_instance: true,
            ..Default::default()
        };
        let negotiated = negotiate_extensions(quest3_full_extensions(), policy).unwrap();
        assert!(negotiated.android_create_instance);
        assert_eq!(negotiated.graphics_backend, GraphicsBackend::Vulkan2);
        assert!(negotiated.fb_passthrough);
        assert!(negotiated.android_surface_swapchain);
        assert!(negotiated.composition_layer_cylinder);
        assert!(negotiated.hand_tracking);

        let xr_set = negotiated.to_openxr_extension_set();
        assert!(xr_set.khr_android_create_instance);
        assert!(xr_set.khr_vulkan_enable2);
        assert!(!xr_set.khr_opengl_es_enable);
        assert!(xr_set.fb_passthrough);
        assert!(xr_set.khr_android_surface_swapchain);
        assert!(xr_set.khr_composition_layer_cylinder);
        assert!(xr_set.ext_hand_tracking);
    }

    #[test]
    fn falls_back_to_opengl_es_when_vulkan2_is_absent() {
        let mut avail = quest3_full_extensions();
        avail.vulkan_enable2 = false;
        avail.composition_layer_cylinder = false;
        avail.hand_tracking = false;

        let policy = ExtensionPolicy {
            require_android_create_instance: true,
            ..Default::default()
        };
        let negotiated = negotiate_extensions(avail, policy).unwrap();
        assert_eq!(negotiated.graphics_backend, GraphicsBackend::OpenGlEs);
        assert!(!negotiated.composition_layer_cylinder);
        assert!(!negotiated.hand_tracking);
        assert_eq!(
            negotiated.enabled_extension_names(),
            vec![
                EXT_ANDROID_CREATE_INSTANCE,
                EXT_OPENGL_ES_ENABLE,
                EXT_FB_PASSTHROUGH,
                EXT_ANDROID_SURFACE_SWAPCHAIN,
            ]
        );
    }

    #[test]
    fn fails_fast_if_zero_copy_android_surface_swapchain_is_missing() {
        let mut avail = quest3_full_extensions();
        avail.android_surface_swapchain = false;
        let policy = ExtensionPolicy {
            require_android_create_instance: true,
            ..Default::default()
        };
        let err = negotiate_extensions(avail, policy).unwrap_err();
        assert!(matches!(
            err,
            ClientError::MissingRequiredExtension(EXT_ANDROID_SURFACE_SWAPCHAIN)
        ));
    }

    #[test]
    fn fails_fast_if_passthrough_is_missing() {
        let mut avail = quest3_full_extensions();
        avail.fb_passthrough = false;
        let policy = ExtensionPolicy {
            require_android_create_instance: true,
            ..Default::default()
        };
        let err = negotiate_extensions(avail, policy).unwrap_err();
        assert!(matches!(
            err,
            ClientError::MissingRequiredExtension(EXT_FB_PASSTHROUGH)
        ));
    }
}
