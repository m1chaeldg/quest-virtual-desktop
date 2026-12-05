//! Layer N+1 — Optional Minimal Interaction Overlay (`XrCompositionLayerProjection`).
//!
//! Ultra-lightweight untextured triangle mesh generator for:
//! - Thin 3D laser pointer beams from Quest controllers or hand-tracking pinch rays
//! - Subtle grab handles positioned directly beneath each virtual monitor
//!
//! When no pointer or grab handle is active, omit Layer N+1 completely from `xrEndFrame` so
//! the Adreno GPU performs zero projection-layer rendering.

use openxr::sys as xr_sys;
use quad_desk_protocol::SpatialQuadLayout;

use crate::compositor::monitor_layers::arc_quad_pose;

/// Single untextured vertex for the minimal overlay pipeline (`position + RGBA`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OverlayVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

/// Thin 3D laser pointer ray emitted from a controller or hand pinch pose.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LaserRaySpec {
    pub origin: [f32; 3],
    pub hit_point: [f32; 3],
    pub half_width_m: f32,
    pub color: [f32; 4],
}

/// Builds an ultra-lightweight untextured triangle list (2 triangles per laser ray + 2 triangles
/// per monitor grab handle) for the optional Layer N+1 projection overlay.
pub fn build_minimal_overlay_triangles(
    rays: &[LaserRaySpec],
    monitors: &[SpatialQuadLayout],
    eye_height_offset_m: f32,
    active_grab_monitor_id: Option<u8>,
) -> Vec<OverlayVertex> {
    let mut vertices = Vec::with_capacity((rays.len() + monitors.len()) * 6);

    // 1. Thin 3D laser beams (2 untextured triangles per ray)
    for ray in rays {
        let dx = ray.hit_point[0] - ray.origin[0];
        let dy = ray.hit_point[1] - ray.origin[1];
        let dz = ray.hit_point[2] - ray.origin[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        if len < 1e-4 {
            continue;
        }
        // Build a ribbon perpendicular to the ray direction using world +Y up vector
        let dir = [dx / len, dy / len, dz / len];
        let mut right = [dir[2], 0.0, -dir[0]];
        let r_len = (right[0] * right[0] + right[2] * right[2]).sqrt();
        if r_len > 1e-4 {
            right[0] = (right[0] / r_len) * ray.half_width_m;
            right[2] = (right[2] / r_len) * ray.half_width_m;
        } else {
            right = [ray.half_width_m, 0.0, 0.0];
        }

        let a = [ray.origin[0] - right[0], ray.origin[1], ray.origin[2] - right[2]];
        let b = [ray.origin[0] + right[0], ray.origin[1], ray.origin[2] + right[2]];
        let c = [ray.hit_point[0] + right[0], ray.hit_point[1], ray.hit_point[2] + right[2]];
        let d = [ray.hit_point[0] - right[0], ray.hit_point[1], ray.hit_point[2] - right[2]];

        push_quad(&mut vertices, a, b, c, d, ray.color);
    }

    // 2. Subtle pill-style grab bar under each monitor (2 untextured triangles per monitor)
    for mon in monitors {
        let pose = arc_quad_pose(mon, eye_height_offset_m);
        let yaw_rad = mon.yaw_deg.to_radians();
        let right = [yaw_rad.cos(), 0.0, yaw_rad.sin()];
        let half_bar_w = (mon.width_m * 0.14).clamp(0.08, 0.22);
        let half_bar_h = 0.012;
        let bar_y = pose.position.y - (mon.height_m * 0.5) - 0.045;

        let color = if active_grab_monitor_id == Some(mon.monitor_id) {
            [0.32, 0.78, 1.0, 0.92] // Highlight cyan when grabbed
        } else {
            [0.85, 0.90, 0.96, 0.50] // Subtle translucent neutral handle
        };

        let a = [
            pose.position.x - right[0] * half_bar_w,
            bar_y - half_bar_h,
            pose.position.z - right[2] * half_bar_w,
        ];
        let b = [
            pose.position.x + right[0] * half_bar_w,
            bar_y - half_bar_h,
            pose.position.z + right[2] * half_bar_w,
        ];
        let c = [
            pose.position.x + right[0] * half_bar_w,
            bar_y + half_bar_h,
            pose.position.z + right[2] * half_bar_w,
        ];
        let d = [
            pose.position.x - right[0] * half_bar_w,
            bar_y + half_bar_h,
            pose.position.z - right[2] * half_bar_w,
        ];

        push_quad(&mut vertices, a, b, c, d, color);
    }

    vertices
}

fn push_quad(
    out: &mut Vec<OverlayVertex>,
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
    d: [f32; 3],
    color: [f32; 4],
) {
    out.push(OverlayVertex { position: a, color });
    out.push(OverlayVertex { position: b, color });
    out.push(OverlayVertex { position: c, color });
    out.push(OverlayVertex { position: a, color });
    out.push(OverlayVertex { position: c, color });
    out.push(OverlayVertex { position: d, color });
}

/// Stereo OpenXR `XrCompositionLayerProjection` wrapper for Layer N+1 (transparent overlay
/// composited on top of passthrough and virtual monitor quads).
pub struct ProjectionOverlayLayer {
    views: [xr_sys::CompositionLayerProjectionView; 2],
    reference_space: xr_sys::Space,
}

impl ProjectionOverlayLayer {
    pub fn new(
        reference_space: xr_sys::Space,
        left_view: xr_sys::CompositionLayerProjectionView,
        right_view: xr_sys::CompositionLayerProjectionView,
    ) -> Self {
        Self {
            views: [left_view, right_view],
            reference_space,
        }
    }

    /// Builds `XrCompositionLayerProjection` pointing at `self.views`.
    /// The returned struct borrows `self`'s stereo view slice until `xrEndFrame` returns.
    pub fn as_composition_layer(&self) -> xr_sys::CompositionLayerProjection {
        xr_sys::CompositionLayerProjection {
            ty: xr_sys::CompositionLayerProjection::TYPE,
            next: core::ptr::null(),
            layer_flags: xr_sys::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA,
            space: self.reference_space,
            view_count: self.views.len() as u32,
            views: self.views.as_ptr(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_overlay_uses_two_triangles_per_ray_and_grab_handle() {
        let rays = [LaserRaySpec {
            origin: [0.15, -0.15, -0.25],
            hit_point: [0.0, 0.0, -1.30],
            half_width_m: 0.0025,
            color: [0.25, 0.85, 1.0, 0.9],
        }];
        let monitors = [
            SpatialQuadLayout {
                monitor_id: 0,
                distance_m: 1.3,
                yaw_deg: -34.0,
                width_m: 1.2,
                height_m: 0.675,
                curved_cylinder: false,
            },
            SpatialQuadLayout {
                monitor_id: 1,
                distance_m: 1.3,
                yaw_deg: 0.0,
                width_m: 1.2,
                height_m: 0.675,
                curved_cylinder: false,
            },
            SpatialQuadLayout {
                monitor_id: 2,
                distance_m: 1.3,
                yaw_deg: 34.0,
                width_m: 1.2,
                height_m: 0.675,
                curved_cylinder: false,
            },
        ];

        let verts = build_minimal_overlay_triangles(&rays, &monitors, 0.0, Some(1));
        // 1 laser ray + 3 grab handles = 4 quads = 8 untextured triangles = 24 vertices total!
        assert_eq!(verts.len(), 24);
    }
}
