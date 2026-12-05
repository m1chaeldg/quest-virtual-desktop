//! 3D Quaternion / Vector Math & Controller Aim Ray → Monitor Quad Plane Intersection.
//!
//! Queries the controller's `XrSpaceLocation` (`position` + `orientation`), casts its `-Z`
//! forward ray in OpenXR right-handed coordinates, and intersects against each virtual monitor's
//! 3D quad plane (`XrPosef` + `XrExtent2Df`), returning normalized desktop UV coordinates
//! `[0.0..1.0]` (top-left origin matching Windows `SendInput`).

use openxr::sys as xr_sys;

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
}
