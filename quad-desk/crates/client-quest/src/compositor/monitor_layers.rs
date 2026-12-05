//! Layers 1..N — Virtual Monitor Composition Layers (`XrCompositionLayerQuad` or
//! `XrCompositionLayerCylinderKHR`).
//!
//! Each monitor layer points directly at its zero-copy `XrSwapchain` (backed by `AMediaCodec`)
//! and is positioned in an ergonomic arc (e.g., `1.2m × 0.675m` at `1.3m` distance).

use openxr::sys as xr_sys;
use quad_desk_protocol::SpatialQuadLayout;

/// Descriptor tying one virtual monitor's ergonomic arc (or user-dragged 6-DoF) pose to its
/// zero-copy `XrSwapchain`.
#[derive(Copy, Clone, Debug)]
pub struct MonitorLayerSurface {
    pub layout: SpatialQuadLayout,
    pub swapchain: xr_sys::Swapchain,
    pub pixel_width: i32,
    pub pixel_height: i32,
    /// Vertical offset (meters) relative to the reference space eye origin (0.0 = eye level).
    pub eye_height_offset_m: f32,
    /// Enables `BLEND_TEXTURE_SOURCE_ALPHA` on the layer (e.g., for rounded corners).
    pub alpha_blend_corners: bool,
    /// Optional explicit 6-DoF `XrPosef` set by `SpatialWindowManager` when dragged via Grip.
    pub explicit_pose: Option<xr_sys::Posef>,
    /// Optional explicit `XrExtent2Df` set by `SpatialWindowManager` when scaled via thumbstick.
    pub explicit_size: Option<xr_sys::Extent2Df>,
}

impl MonitorLayerSurface {
    /// Creates a `MonitorLayerSurface` positioned automatically on the default comfort arc.
    pub fn from_arc_layout(
        layout: SpatialQuadLayout,
        swapchain: xr_sys::Swapchain,
        pixel_width: i32,
        pixel_height: i32,
        eye_height_offset_m: f32,
        alpha_blend_corners: bool,
    ) -> Self {
        Self {
            layout,
            swapchain,
            pixel_width,
            pixel_height,
            eye_height_offset_m,
            alpha_blend_corners,
            explicit_pose: None,
            explicit_size: None,
        }
    }

    /// Creates a `MonitorLayerSurface` using the live Grip-repositioned `XrPosef` and
    /// thumbstick-scaled `XrExtent2Df` from `SpatialWindowManager`.
    pub fn from_explicit_pose(
        layout: SpatialQuadLayout,
        pose: xr_sys::Posef,
        size: xr_sys::Extent2Df,
        swapchain: xr_sys::Swapchain,
        pixel_width: i32,
        pixel_height: i32,
        alpha_blend_corners: bool,
    ) -> Self {
        Self {
            layout,
            swapchain,
            pixel_width,
            pixel_height,
            eye_height_offset_m: pose.position.y,
            alpha_blend_corners,
            explicit_pose: Some(pose),
            explicit_size: Some(size),
        }
    }
}

/// Concrete OpenXR composition layer for one virtual monitor (flat quad or curved cylinder).
#[derive(Copy, Clone)]
pub enum MonitorCompositionLayer {
    Quad(xr_sys::CompositionLayerQuad),
    Cylinder(xr_sys::CompositionLayerCylinderKHR),
}

impl MonitorCompositionLayer {
    /// Returns the OpenXR base header pointer for inclusion in `XrFrameEndInfo::layers`.
    pub fn as_base_header(&self) -> *const xr_sys::CompositionLayerBaseHeader {
        match self {
            Self::Quad(q) => (q as *const xr_sys::CompositionLayerQuad).cast(),
            Self::Cylinder(c) => (c as *const xr_sys::CompositionLayerCylinderKHR).cast(),
        }
    }

    pub fn is_cylinder(&self) -> bool {
        matches!(self, Self::Cylinder(_))
    }
}

/// Computes the world-space `XrPosef` for a flat virtual monitor arranged along a comfortable
/// horizontal arc of radius `layout.distance_m` around the user's seated origin (`-Z` forward).
///
/// - `yaw_deg < 0`: left of center (`x < 0`)
/// - `yaw_deg == 0`: dead center (`x = 0, z = -distance_m`)
/// - `yaw_deg > 0`: right of center (`x > 0`)
///
/// Orientation faces directly inward toward the user's head so text stays perpendicular to gaze.
pub fn arc_quad_pose(layout: &SpatialQuadLayout, eye_height_offset_m: f32) -> xr_sys::Posef {
    let radius = layout.distance_m.clamp(0.4, 4.0);
    let yaw_rad = layout.yaw_deg.to_radians();
    let half_angle = -yaw_rad * 0.5;

    xr_sys::Posef {
        orientation: xr_sys::Quaternionf {
            x: 0.0,
            y: half_angle.sin(),
            z: 0.0,
            w: half_angle.cos(),
        },
        position: xr_sys::Vector3f {
            x: radius * yaw_rad.sin(),
            y: eye_height_offset_m,
            z: -radius * yaw_rad.cos(),
        },
    }
}

/// Computes the center-of-cylinder `XrPosef` for `XrCompositionLayerCylinderKHR`.
///
/// Per the Khronos cylinder layer spec, the cylinder axis passes through `pose.position` along `+Y`
/// and the texture midpoint sits at `(0, 0, -radius)` in the pose's local frame, so placing the
/// pose at `(0, eye_height_offset_m, 0)` rotated by `-yaw_rad` around `+Y` places the curved
/// display at the exact same arc position as `arc_quad_pose`.
pub fn arc_cylinder_pose(layout: &SpatialQuadLayout, eye_height_offset_m: f32) -> xr_sys::Posef {
    let yaw_rad = layout.yaw_deg.to_radians();
    let half_angle = -yaw_rad * 0.5;

    xr_sys::Posef {
        orientation: xr_sys::Quaternionf {
            x: 0.0,
            y: half_angle.sin(),
            z: 0.0,
            w: half_angle.cos(),
        },
        position: xr_sys::Vector3f {
            x: 0.0,
            y: eye_height_offset_m,
            z: 0.0,
        },
    }
}

/// Builds either `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR` (when curved mode
/// is requested AND `XR_KHR_composition_layer_cylinder` was negotiated at instance creation).
pub fn build_monitor_composition_layer(
    surface: &MonitorLayerSurface,
    reference_space: xr_sys::Space,
    cylinder_extension_enabled: bool,
) -> MonitorCompositionLayer {
    let layer_flags = if surface.alpha_blend_corners {
        xr_sys::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA
    } else {
        xr_sys::CompositionLayerFlags::EMPTY
    };

    let sub_image = xr_sys::SwapchainSubImage {
        swapchain: surface.swapchain,
        image_rect: xr_sys::Rect2Di {
            offset: xr_sys::Offset2Di { x: 0, y: 0 },
            extent: xr_sys::Extent2Di {
                width: surface.pixel_width.max(1),
                height: surface.pixel_height.max(1),
            },
        },
        image_array_index: 0,
    };

    let resolved_size = surface.explicit_size.unwrap_or(xr_sys::Extent2Df {
        width: surface.layout.width_m.clamp(0.3, 4.0),
        height: surface.layout.height_m.clamp(0.2, 2.5),
    });

    if surface.layout.curved_cylinder && cylinder_extension_enabled {
        let radius = surface.layout.distance_m.clamp(0.4, 4.0);
        let width_m = resolved_size.width.clamp(0.3, 4.0);
        let height_m = resolved_size.height.clamp(0.2, 2.5);
        let central_angle = (width_m / radius).clamp(0.1, core::f32::consts::PI * 0.95);
        let aspect_ratio = width_m / height_m;

        MonitorCompositionLayer::Cylinder(xr_sys::CompositionLayerCylinderKHR {
            ty: xr_sys::CompositionLayerCylinderKHR::TYPE,
            next: core::ptr::null(),
            layer_flags,
            space: reference_space,
            eye_visibility: xr_sys::EyeVisibility::BOTH,
            sub_image,
            pose: arc_cylinder_pose(&surface.layout, surface.eye_height_offset_m),
            radius,
            central_angle,
            aspect_ratio,
        })
    } else {
        let resolved_pose = surface
            .explicit_pose
            .unwrap_or_else(|| arc_quad_pose(&surface.layout, surface.eye_height_offset_m));

        MonitorCompositionLayer::Quad(xr_sys::CompositionLayerQuad {
            ty: xr_sys::CompositionLayerQuad::TYPE,
            next: core::ptr::null(),
            layer_flags,
            space: reference_space,
            eye_visibility: xr_sys::EyeVisibility::BOTH,
            sub_image,
            pose: resolved_pose,
            size: resolved_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_layout(yaw_deg: f32, curved: bool) -> SpatialQuadLayout {
        SpatialQuadLayout {
            monitor_id: 0,
            distance_m: 1.30,
            yaw_deg,
            width_m: 1.20,
            height_m: 0.675,
            curved_cylinder: curved,
        }
    }

    #[test]
    fn arc_quad_pose_places_monitors_on_radius_and_faces_viewer() {
        let center = arc_quad_pose(&sample_layout(0.0, false), 0.0);
        assert!(center.position.x.abs() < 1e-5);
        assert!((center.position.z + 1.30).abs() < 1e-5);
        assert!((center.orientation.w - 1.0).abs() < 1e-5);

        let right = arc_quad_pose(&sample_layout(34.0, false), 0.05);
        assert!(right.position.x > 0.70 && right.position.x < 0.75);
        assert!(right.position.z < -1.05 && right.position.z > -1.10);
        assert!((right.position.y - 0.05).abs() < 1e-5);
        // Rotated around +Y by -34 deg -> y component of quaternion is negative
        assert!(right.orientation.y < 0.0);
    }

    #[test]
    fn curved_layout_uses_cylinder_only_when_extension_enabled() {
        let surf = MonitorLayerSurface::from_arc_layout(
            sample_layout(0.0, true),
            xr_sys::Swapchain::from_raw(42),
            2560,
            1440,
            0.0,
            false,
        );

        let cyl = build_monitor_composition_layer(&surf, xr_sys::Space::NULL, true);
        assert!(cyl.is_cylinder());
        if let MonitorCompositionLayer::Cylinder(c) = cyl {
            assert!((c.radius - 1.30).abs() < 1e-5);
            assert!((c.central_angle - (1.20 / 1.30)).abs() < 1e-4);
            assert!((c.aspect_ratio - (1.20 / 0.675)).abs() < 1e-4);
        }

        // Falls back cleanly to Quad when extension wasn't enabled
        let fallback = build_monitor_composition_layer(&surf, xr_sys::Space::NULL, false);
        assert!(!fallback.is_cylinder());
    }
}
