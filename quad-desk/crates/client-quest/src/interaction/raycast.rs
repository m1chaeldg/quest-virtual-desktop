//! 3D Quaternion / Vector Math & Controller Aim Ray → Monitor Quad Plane Intersection.
//!
//! Queries the controller's `XrSpaceLocation` (`position` + `orientation`), casts its `-Z`
//! forward ray in OpenXR right-handed coordinates, and intersects against each virtual monitor's
//! 3D quad plane (`XrPosef` + `XrExtent2Df`), returning normalized desktop UV coordinates
//! `[0.0..1.0]` (top-left origin matching Windows `SendInput`).

use openxr::sys as xr_sys;
use quad_desk_protocol::SpatialQuadLayout;

use crate::compositor::arc_cylinder_pose;

/// Maximum laser raycasting distance in meters.
pub const MAX_RAYCAST_DISTANCE_M: f32 = 10.0;

/// Ray-plane hit against a virtual monitor quad within `[0.0..1.0]` UV bounds.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MonitorRayHit {
    pub monitor_id: u8,
    /// Normalized horizontal desktop coordinate (`0.0` = left edge, `1.0` = right edge).
    pub u: f32,
    /// Normalized vertical desktop coordinate (`0.0` = top edge, `1.0` = bottom edge).
    pub v: f32,
    /// Ray distance in meters from controller aim origin to hit point.
    pub distance_m: f32,
    /// 3D world-space intersection point for rendering the Layer N+1 laser beam tip.
    pub hit_point: [f32; 3],
}

/// Target 3D quad plane used for raycast hit-testing.
#[derive(Copy, Clone, Debug)]
pub struct RaycastQuadTarget {
    pub monitor_id: u8,
    pub pose: xr_sys::Posef,
    pub size: xr_sys::Extent2Df,
}

/// Checks if an OpenXR `XrSpaceLocation` contains both valid position and orientation.
pub fn is_space_location_valid(loc: &xr_sys::SpaceLocation) -> bool {
    loc.location_flags
        .contains(xr_sys::SpaceLocationFlags::POSITION_VALID | xr_sys::SpaceLocationFlags::ORIENTATION_VALID)
}

/// Extracts ray origin and unit forward vector (`-Z` in OpenXR local controller aim space)
/// from an `XrSpaceLocation`.
pub fn aim_ray_from_location(loc: &xr_sys::SpaceLocation) -> Option<([f32; 3], [f32; 3])> {
    if !is_space_location_valid(loc) {
        return None;
    }
    Some(aim_ray_from_pose(&loc.pose))
}

/// Extracts ray origin and unit forward direction (`-Z` rotated by `pose.orientation`) from `XrPosef`.
pub fn aim_ray_from_pose(pose: &xr_sys::Posef) -> ([f32; 3], [f32; 3]) {
    let origin = [pose.position.x, pose.position.y, pose.position.z];
    let dir = vec3_normalize(quat_rotate_vec3(pose.orientation, [0.0, 0.0, -1.0]));
    (origin, dir)
}

/// Intersects a single ray `(origin, dir)` with one 3D monitor quad plane (`pose`, `size`).
/// Returns `Some(MonitorRayHit)` if and only if the hit is in front of the controller and
/// inside `[0.0..1.0]` UV bounds.
pub fn intersect_ray_with_quad(
    ray_origin: [f32; 3],
    ray_dir: [f32; 3],
    target: &RaycastQuadTarget,
) -> Option<MonitorRayHit> {
    let width = target.size.width;
    let height = target.size.height;
    if width <= 1e-4 || height <= 1e-4 {
        return None;
    }

    let quad_pos = [
        target.pose.position.x,
        target.pose.position.y,
        target.pose.position.z,
    ];
    let inv_q = quat_conjugate(quat_normalize(target.pose.orientation));

    // Transform ray into the monitor quad's local frame (quad lies on z = 0, front normal = +Z)
    let local_o = quat_rotate_vec3(inv_q, vec3_sub(ray_origin, quad_pos));
    let local_d = quat_rotate_vec3(inv_q, ray_dir);

    // Ignore rays parallel to the quad plane or hitting strictly from behind the monitor
    if local_d[2] >= -1e-6 {
        return None;
    }

    let t = -local_o[2] / local_d[2];
    if t <= 0.0 || t > MAX_RAYCAST_DISTANCE_M {
        return None;
    }

    let hit_x = local_o[0] + t * local_d[0];
    let hit_y = local_o[1] + t * local_d[1];

    // Map local [-W/2..+W/2], [+H/2..-H/2] -> Windows desktop UV [0.0..1.0] (top-left origin)
    let u = (hit_x / width) + 0.5;
    let v = 0.5 - (hit_y / height);

    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }

    let hit_point = vec3_add(ray_origin, vec3_scale(ray_dir, t));
    Some(MonitorRayHit {
        monitor_id: target.monitor_id,
        u,
        v,
        distance_m: t,
        hit_point,
    })
}

/// Intersects a ray `(origin, dir)` with a curved `XrCompositionLayerCylinderKHR` monitor surface
/// positioned via `arc_cylinder_pose(layout, eye_height_offset_m)`.
///
/// Solves the exact inner concave cylinder hit in local space so pointer clicks stay millimeter-
/// accurate across curved ultrawide displays without flat-chord distortion.
pub fn intersect_ray_with_cylinder(
    ray_origin: [f32; 3],
    ray_dir: [f32; 3],
    layout: &SpatialQuadLayout,
    eye_height_offset_m: f32,
) -> Option<MonitorRayHit> {
    let radius = layout.distance_m.clamp(0.4, 4.0);
    let width_m = layout.width_m.clamp(0.3, 4.0);
    let height_m = layout.height_m.clamp(0.2, 2.5);
    let central_angle = (width_m / radius).clamp(0.1, core::f32::consts::PI * 0.95);

    let cyl_pose = arc_cylinder_pose(layout, eye_height_offset_m);
    let cyl_pos = [
        cyl_pose.position.x,
        cyl_pose.position.y,
        cyl_pose.position.z,
    ];
    let inv_q = quat_conjugate(quat_normalize(cyl_pose.orientation));

    let local_o = quat_rotate_vec3(inv_q, vec3_sub(ray_origin, cyl_pos));
    let local_d = quat_rotate_vec3(inv_q, ray_dir);

    // Solve (ox + t*dx)^2 + (oz + t*dz)^2 = R^2 in cylinder local XZ plane
    let a = local_d[0] * local_d[0] + local_d[2] * local_d[2];
    if a <= 1e-8 {
        return None;
    }
    let b = 2.0 * (local_o[0] * local_d[0] + local_o[2] * local_d[2]);
    let c = local_o[0] * local_o[0] + local_o[2] * local_o[2] - radius * radius;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }

    let sqrt_disc = disc.sqrt();
    let t_candidates = [(-b - sqrt_disc) / (2.0 * a), (-b + sqrt_disc) / (2.0 * a)];

    for t in t_candidates {
        if t <= 0.0 || t > MAX_RAYCAST_DISTANCE_M {
            continue;
        }
        let hx = local_o[0] + t * local_d[0];
        let hy = local_o[1] + t * local_d[1];
        let hz = local_o[2] + t * local_d[2];

        // Require ray to strike the inner concave face facing the viewer (outward dot ray_dir > 0)
        if hx * local_d[0] + hz * local_d[2] <= 0.0 {
            continue;
        }

        // Arc angle theta = 0 at (0, hy, -R); -central_angle/2 = left (u=0), +central_angle/2 = right (u=1)
        let theta = hx.atan2(-hz);
        let u = (theta / central_angle) + 0.5;
        let v = 0.5 - (hy / height_m);
        if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
            let hit_point = vec3_add(ray_origin, vec3_scale(ray_dir, t));
            return Some(MonitorRayHit {
                monitor_id: layout.monitor_id,
                u,
                v,
                distance_m: t,
                hit_point,
            });
        }
    }

    None
}

/// Raycasts against all active monitors and returns the closest hit inside `[0.0..1.0]` UV bounds.
pub fn raycast_monitors(
    ray_origin: [f32; 3],
    ray_dir: [f32; 3],
    targets: &[RaycastQuadTarget],
) -> Option<MonitorRayHit> {
    let mut best: Option<MonitorRayHit> = None;
    for target in targets {
        if let Some(hit) = intersect_ray_with_quad(ray_origin, ray_dir, target) {
            if best.map_or(true, |b| hit.distance_m < b.distance_m) {
                best = Some(hit);
            }
        }
    }
    best
}

pub fn vec3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn vec3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn vec3_scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

pub fn vec3_normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, -1.0]
    }
}

pub fn quat_conjugate(q: xr_sys::Quaternionf) -> xr_sys::Quaternionf {
    xr_sys::Quaternionf {
        x: -q.x,
        y: -q.y,
        z: -q.z,
        w: q.w,
    }
}

pub fn quat_normalize(q: xr_sys::Quaternionf) -> xr_sys::Quaternionf {
    let len = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
    if len > 1e-6 {
        xr_sys::Quaternionf {
            x: q.x / len,
            y: q.y / len,
            z: q.z / len,
            w: q.w / len,
        }
    } else {
        xr_sys::Quaternionf::IDENTITY
    }
}

pub fn quat_mul(a: xr_sys::Quaternionf, b: xr_sys::Quaternionf) -> xr_sys::Quaternionf {
    xr_sys::Quaternionf {
        x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    }
}

pub fn quat_rotate_vec3(q: xr_sys::Quaternionf, v: [f32; 3]) -> [f32; 3] {
    // v' = v + 2 * q.xyz × (q.xyz × v + q.w * v)
    let qx = q.x;
    let qy = q.y;
    let qz = q.z;
    let qw = q.w;

    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);

    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::arc_quad_pose;
    use quad_desk_protocol::SpatialQuadLayout;

    #[test]
    fn forward_ray_hits_center_quad_at_exact_uv_center_and_corners() {
        let layout = SpatialQuadLayout {
            monitor_id: 0,
            distance_m: 1.30,
            yaw_deg: 0.0,
            width_m: 1.20,
            height_m: 0.675,
            curved_cylinder: false,
        };
        let target = RaycastQuadTarget {
            monitor_id: 0,
            pose: arc_quad_pose(&layout, 0.0),
            size: xr_sys::Extent2Df {
                width: 1.20,
                height: 0.675,
            },
        };

        // Center ray straight down -Z -> UV (0.5, 0.5)
        let center_hit = intersect_ray_with_quad([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], &target)
            .expect("center ray should hit");
        assert!((center_hit.u - 0.5).abs() < 1e-5);
        assert!((center_hit.v - 0.5).abs() < 1e-5);
        assert!((center_hit.distance_m - 1.30).abs() < 1e-5);

        // Aim at top-left quadrant (-0.30m left, +0.16875m up at z = -1.30) -> UV (0.25, 0.25)
        let dir = vec3_normalize([-0.30, 0.16875, -1.30]);
        let tl_hit = intersect_ray_with_quad([0.0, 0.0, 0.0], dir, &target)
            .expect("top-left ray should hit");
        assert!((tl_hit.u - 0.25).abs() < 1e-4);
        assert!((tl_hit.v - 0.25).abs() < 1e-4);

        // Ray outside right edge (+0.80m right > 0.60m half-width) -> None
        let miss_dir = vec3_normalize([0.80, 0.0, -1.30]);
        assert!(intersect_ray_with_quad([0.0, 0.0, 0.0], miss_dir, &target).is_none());
    }

    #[test]
    fn angled_side_monitor_raycast_maps_uv_accurately() {
        let right_layout = SpatialQuadLayout {
            monitor_id: 2,
            distance_m: 1.30,
            yaw_deg: 34.0,
            width_m: 1.20,
            height_m: 0.675,
            curved_cylinder: false,
        };
        let pose = arc_quad_pose(&right_layout, 0.0);
        let target = RaycastQuadTarget {
            monitor_id: 2,
            pose,
            size: xr_sys::Extent2Df {
                width: 1.20,
                height: 0.675,
            },
        };

        // Ray from origin directly toward the angled right monitor center -> UV (0.5, 0.5)
        let dir = vec3_normalize([pose.position.x, pose.position.y, pose.position.z]);
        let hit = intersect_ray_with_quad([0.0, 0.0, 0.0], dir, &target).unwrap();
        assert_eq!(hit.monitor_id, 2);
        assert!((hit.u - 0.5).abs() < 1e-4);
        assert!((hit.v - 0.5).abs() < 1e-4);
    }

    #[test]
    fn curved_cylinder_raycast_maps_center_and_arc_quarters_accurately() {
        let curved_layout = SpatialQuadLayout {
            monitor_id: 1,
            distance_m: 1.30,
            yaw_deg: 0.0,
            width_m: 1.30, // central_angle = 1.0 radian exactly
            height_m: 0.675,
            curved_cylinder: true,
        };

        // Dead center along -Z -> u=0.5, v=0.5, distance=1.30m
        let center = intersect_ray_with_cylinder([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], &curved_layout, 0.0)
            .expect("center cylinder hit");
        assert_eq!(center.monitor_id, 1);
        assert!((center.u - 0.5).abs() < 1e-4);
        assert!((center.v - 0.5).abs() < 1e-4);
        assert!((center.distance_m - 1.30).abs() < 1e-4);

        // Aim +0.25 rad right along the cylinder arc -> u = 0.75 exactly
        let theta = 0.25f32;
        let dir = vec3_normalize([theta.sin(), 0.0, -theta.cos()]);
        let right_q = intersect_ray_with_cylinder([0.0, 0.0, 0.0], dir, &curved_layout, 0.0)
            .expect("right quarter cylinder hit");
        assert!((right_q.u - 0.75).abs() < 1e-4);
        assert!((right_q.v - 0.5).abs() < 1e-4);
    }
}
