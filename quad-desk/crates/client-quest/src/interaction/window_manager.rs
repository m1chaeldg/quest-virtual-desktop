//! Section 4E — Spatial Window Management (PointerEvent Dispatch, Grip 6-DoF Repositioning,
//! and Thumbstick `XrExtent2Df` Resizing).
//!
//! - **Pointing (Grip released):** Intersects the controller aim ray (`XrSpaceLocation`) with
//!   every monitor's 3D quad plane. Hits inside `[0.0..1.0]` UV bounds emit
//!   `CompactControlPacket::PointerEvent` for TCP `:9941`.
//! - **Repositioning (Grip held):** Locks the hovered monitor's `XrPosef` to the controller delta
//!   in full 6-DoF so the user can drag monitors closer/farther or rearrange them around their desk.
//! - **Resizing (Grip held + thumbstick up/down):** Smoothly scales the monitor's `XrExtent2Df`
//!   while preserving its native aspect ratio.

use openxr::sys as xr_sys;
use quad_desk_protocol::{CompactControlPacket, SpatialQuadLayout};

use crate::compositor::{arc_quad_pose, LaserRaySpec, MonitorLayerSurface};
use crate::interaction::raycast::{
    aim_ray_from_location, intersect_ray_with_cylinder, intersect_ray_with_quad, quat_conjugate,
    quat_mul, quat_normalize, quat_rotate_vec3, vec3_add, vec3_scale, vec3_sub, MonitorRayHit,
    RaycastQuadTarget,
};

pub const MOUSE_BUTTON_LEFT_BIT: u32 = 1 << 0;
pub const MOUSE_BUTTON_RIGHT_BIT: u32 = 1 << 1;
pub const MOUSE_BUTTON_MIDDLE_BIT: u32 = 1 << 2;

/// Minimum / maximum physical monitor width in meters when resizing with thumbstick up/down.
pub const MIN_MONITOR_WIDTH_M: f32 = 0.45;
pub const MAX_MONITOR_WIDTH_M: f32 = 3.20;
const THUMBSTICK_DEADZONE: f32 = 0.12;
const RESIZE_SPEED_PER_SEC: f32 = 0.85;
const SCROLL_SENSITIVITY: f32 = 1.5;

/// Per-frame controller input snapshot sampled from OpenXR (`XrSpaceLocation` + action states).
#[derive(Copy, Clone, Debug)]
pub struct ControllerFrameInput {
    pub aim_location: xr_sys::SpaceLocation,
    /// Primary select (Trigger / Pinch) -> Left mouse button.
    pub primary_click: bool,
    /// Secondary button (B / Y) -> Right mouse button.
    pub secondary_click: bool,
    /// Thumbstick click -> Middle mouse button.
    pub middle_click: bool,
    /// Grip / Squeeze held -> Locks monitor `XrPosef` to controller delta for repositioning & resizing.
    pub grip_held: bool,
    /// Thumbstick vertical axis `[-1.0..+1.0]` (+1 = up, -1 = down).
    /// Scrolls when pointing; scales `XrExtent2Df` when holding Grip.
    pub thumbstick_y: f32,
    /// A button clicked -> Edge-triggered toggle switching hovered/grabbed monitor between
    /// flat (`XrCompositionLayerQuad`) and curved (`XrCompositionLayerCylinderKHR`).
    pub toggle_curved_clicked: bool,
    /// Frame delta time in seconds (e.g., `1.0 / 90.0`).
    pub dt_sec: f32,
}

impl ControllerFrameInput {
    pub fn mouse_buttons_mask(&self) -> u32 {
        let mut mask = 0u32;
        if self.primary_click {
            mask |= MOUSE_BUTTON_LEFT_BIT;
        }
        if self.secondary_click {
            mask |= MOUSE_BUTTON_RIGHT_BIT;
        }
        if self.middle_click {
            mask |= MOUSE_BUTTON_MIDDLE_BIT;
        }
        mask
    }
}

/// Live 6-DoF state of one virtual monitor managed in Quest 3 mixed-reality space.
#[derive(Copy, Clone, Debug)]
pub struct ManagedMonitor {
    pub monitor_id: u8,
    pub pose: xr_sys::Posef,
    pub size: xr_sys::Extent2Df,
    pub aspect_ratio: f32,
    pub curved_cylinder: bool,
    pub pixel_width: i32,
    pub pixel_height: i32,
    pub alpha_blend_corners: bool,
}

impl ManagedMonitor {
    pub fn from_layout(
        layout: SpatialQuadLayout,
        pixel_width: i32,
        pixel_height: i32,
        eye_height_offset_m: f32,
    ) -> Self {
        let width = layout.width_m.clamp(MIN_MONITOR_WIDTH_M, MAX_MONITOR_WIDTH_M);
        let height = layout.height_m.max(0.2);
        Self {
            monitor_id: layout.monitor_id,
            pose: arc_quad_pose(&layout, eye_height_offset_m),
            size: xr_sys::Extent2Df { width, height },
            aspect_ratio: (width / height).clamp(0.5, 4.0),
            curved_cylinder: layout.curved_cylinder,
            pixel_width,
            pixel_height,
            alpha_blend_corners: false,
        }
    }

    /// Converts current 6-DoF pose & extent back into a `SpatialQuadLayout` summary for TCP sync.
    pub fn to_spatial_layout(&self) -> SpatialQuadLayout {
        let x = self.pose.position.x;
        let z = self.pose.position.z;
        let distance_m = (x * x + z * z).sqrt().clamp(0.4, 4.0);
        let yaw_deg = x.atan2(-z).to_degrees();
        SpatialQuadLayout {
            monitor_id: self.monitor_id,
            distance_m,
            yaw_deg,
            width_m: self.size.width,
            height_m: self.size.height,
            curved_cylinder: self.curved_cylinder,
        }
    }
}

#[derive(Copy, Clone, Debug)]
struct ActiveGrab {
    monitor_id: u8,
    /// Monitor position offset expressed in controller aim local space at grab start.
    local_offset_pos: [f32; 3],
    /// Monitor orientation offset relative to controller aim orientation at grab start.
    local_offset_rot: xr_sys::Quaternionf,
}

/// Output produced each frame by `SpatialWindowManager::update_frame`.
#[derive(Clone, Debug, Default)]
pub struct InteractionFrameOutput {
    /// Closest ray hit against a monitor quad/cylinder inside `[0.0..1.0]` UV bounds (if not grabbing).
    pub hovered_hit: Option<MonitorRayHit>,
    /// Monitor currently locked to the controller via Grip (if any).
    pub grabbed_monitor_id: Option<u8>,
    /// Set when the user pressed the layer toggle (`(monitor_id, now_curved_cylinder)`).
    pub toggled_curved_monitor: Option<(u8, bool)>,
    /// Outbound TCP `:9941` control packets (`PointerEvent` and/or `LayoutUpdate`) to send now.
    pub outbound_packets: Vec<CompactControlPacket>,
    /// Optional thin 3D laser beam for Section 4C Layer N+1 minimal overlay.
    pub laser_ray: Option<LaserRaySpec>,
}

/// Manages 3D monitor poses/extents, raycast hit-testing, Grip drag locking, thumbstick scaling,
/// and per-monitor Flat (`Quad`) ↔ Curved (`Cylinder`) layer toggling.
#[derive(Default)]
pub struct SpatialWindowManager {
    monitors: Vec<ManagedMonitor>,
    active_grab: Option<ActiveGrab>,
    prev_toggle_curved_clicked: bool,
}

impl SpatialWindowManager {
    pub fn new(monitors: Vec<ManagedMonitor>) -> Self {
        Self {
            monitors,
            active_grab: None,
            prev_toggle_curved_clicked: false,
        }
    }

    pub fn monitors(&self) -> &[ManagedMonitor] {
        &self.monitors
    }

    pub fn monitor(&self, monitor_id: u8) -> Option<&ManagedMonitor> {
        self.monitors.iter().find(|m| m.monitor_id == monitor_id)
    }

    pub fn grabbed_monitor_id(&self) -> Option<u8> {
        self.active_grab.map(|g| g.monitor_id)
    }

    /// Toggles `monitor_id` between flat (`XrCompositionLayerQuad`) and curved
    /// (`XrCompositionLayerCylinderKHR`), returning `(new_curved_state, LayoutUpdate)`.
    pub fn toggle_monitor_curved(&mut self, monitor_id: u8) -> Option<(bool, CompactControlPacket)> {
        let mon = self.monitors.iter_mut().find(|m| m.monitor_id == monitor_id)?;
        mon.curved_cylinder = !mon.curved_cylinder;
        let now_curved = mon.curved_cylinder;
        let pkt = CompactControlPacket::LayoutUpdate {
            layout: mon.to_spatial_layout(),
            enabled: true,
        };
        Some((now_curved, pkt))
    }

    /// Builds Section 4C `MonitorLayerSurface` descriptors carrying each monitor's live dragged
    /// `XrPosef` and scaled `XrExtent2Df` for direct submission in `xrEndFrame`.
    pub fn build_layer_surfaces<F>(&self, mut swapchain_for_monitor: F) -> Vec<MonitorLayerSurface>
    where
        F: FnMut(u8) -> Option<xr_sys::Swapchain>,
    {
        let mut surfaces = Vec::with_capacity(self.monitors.len());
        for mon in &self.monitors {
            if let Some(swapchain) = swapchain_for_monitor(mon.monitor_id) {
                surfaces.push(MonitorLayerSurface::from_explicit_pose(
                    mon.to_spatial_layout(),
                    mon.pose,
                    mon.size,
                    swapchain,
                    mon.pixel_width,
                    mon.pixel_height,
                    mon.alpha_blend_corners,
                ));
            }
        }
        surfaces
    }

    /// Runs one frame of spatial interaction:
    /// 1. Extracts forward aim ray from `input.aim_location` (`XrSpaceLocation`).
    /// 2. If Grip is held, locks/updates the grabbed monitor's `XrPosef` from the controller delta
    ///    and scales `XrExtent2Df` with thumbstick up/down.
    /// 3. Otherwise, raycasts against all monitors and emits `PointerEvent(monitor_id, u, v, buttons)`
    ///    whenever the ray intersects inside `[0.0..1.0]` UV bounds.
    pub fn update_frame(&mut self, input: ControllerFrameInput) -> InteractionFrameOutput {
        let mut out = InteractionFrameOutput::default();
        let toggle_curved_edge = input.toggle_curved_clicked && !self.prev_toggle_curved_clicked;
        self.prev_toggle_curved_clicked = input.toggle_curved_clicked;

        let Some((ray_origin, ray_dir)) = aim_ray_from_location(&input.aim_location) else {
            // Lost controller tracking -> release any active grab cleanly
            if let Some(grab) = self.active_grab.take() {
                if let Some(mon) = self.monitor(grab.monitor_id) {
                    out.outbound_packets.push(CompactControlPacket::LayoutUpdate {
                        layout: mon.to_spatial_layout(),
                        enabled: true,
                    });
                }
            }
            return out;
        };

        let ctrl_pose = input.aim_location.pose;
        let ctrl_pos = [
            ctrl_pose.position.x,
            ctrl_pose.position.y,
            ctrl_pose.position.z,
        ];
        let ctrl_rot = quat_normalize(ctrl_pose.orientation);

        // Handle active Grip drag / resize or Grip release
        if let Some(grab) = self.active_grab {
            if !input.grip_held {
                // Released Grip -> finalize layout update over TCP `:9941`
                self.active_grab = None;
                if let Some(mon) = self.monitor(grab.monitor_id) {
                    out.outbound_packets.push(CompactControlPacket::LayoutUpdate {
                        layout: mon.to_spatial_layout(),
                        enabled: true,
                    });
                }
            } else {
                if let Some(mon) = self
                    .monitors
                    .iter_mut()
                    .find(|m| m.monitor_id == grab.monitor_id)
                {
                    // Lock monitor XrPosef directly to controller delta
                    let new_pos = vec3_add(ctrl_pos, quat_rotate_vec3(ctrl_rot, grab.local_offset_pos));
                    let new_rot = quat_normalize(quat_mul(ctrl_rot, grab.local_offset_rot));
                    mon.pose = xr_sys::Posef {
                        orientation: new_rot,
                        position: xr_sys::Vector3f {
                            x: new_pos[0],
                            y: new_pos[1],
                            z: new_pos[2],
                        },
                    };

                    // Thumbstick up/down scales XrExtent2Df smoothly while preserving aspect ratio
                    if input.thumbstick_y.abs() > THUMBSTICK_DEADZONE {
                        let dt = input.dt_sec.clamp(0.001, 0.1);
                        let scale = (1.0 + input.thumbstick_y * RESIZE_SPEED_PER_SEC * dt).max(0.5);
                        let new_width = (mon.size.width * scale)
                            .clamp(MIN_MONITOR_WIDTH_M, MAX_MONITOR_WIDTH_M);
                        let new_height = new_width / mon.aspect_ratio;
                        mon.size = xr_sys::Extent2Df {
                            width: new_width,
                            height: new_height,
                        };
                    }

                    if toggle_curved_edge {
                        mon.curved_cylinder = !mon.curved_cylinder;
                        out.toggled_curved_monitor = Some((mon.monitor_id, mon.curved_cylinder));
                        out.outbound_packets.push(CompactControlPacket::LayoutUpdate {
                            layout: mon.to_spatial_layout(),
                            enabled: true,
                        });
                    }

                    out.grabbed_monitor_id = Some(mon.monitor_id);
                    out.laser_ray = Some(LaserRaySpec {
                        origin: ray_origin,
                        hit_point: new_pos,
                        half_width_m: 0.003,
                        color: [1.0, 0.72, 0.22, 0.92], // Warm amber while dragging/resizing
                    });
                }
                return out;
            }
        }

        // Not currently grabbing -> raycast against all virtual monitors (flat Quad or curved Cylinder)
        let mut closest_hit: Option<MonitorRayHit> = None;
        for m in &self.monitors {
            let hit = if m.curved_cylinder {
                let layout = m.to_spatial_layout();
                intersect_ray_with_cylinder(ray_origin, ray_dir, &layout, m.pose.position.y)
            } else {
                let target = RaycastQuadTarget {
                    monitor_id: m.monitor_id,
                    pose: m.pose,
                    size: m.size,
                };
                intersect_ray_with_quad(ray_origin, ray_dir, &target)
            };
            if let Some(h) = hit {
                if closest_hit.map_or(true, |b| h.distance_m < b.distance_m) {
                    closest_hit = Some(h);
                }
            }
        }

        if let Some(hit) = closest_hit {
            if toggle_curved_edge {
                if let Some((now_curved, pkt)) = self.toggle_monitor_curved(hit.monitor_id) {
                    out.toggled_curved_monitor = Some((hit.monitor_id, now_curved));
                    out.outbound_packets.push(pkt);
                }
            }
            // Grip pressed while pointing at a monitor -> start 6-DoF grab lock immediately!
            if input.grip_held {
                if let Some(mon) = self.monitor(hit.monitor_id) {
                    let inv_ctrl = quat_conjugate(ctrl_rot);
                    let mon_pos = [mon.pose.position.x, mon.pose.position.y, mon.pose.position.z];
                    let local_offset_pos = quat_rotate_vec3(inv_ctrl, vec3_sub(mon_pos, ctrl_pos));
                    let local_offset_rot = quat_normalize(quat_mul(inv_ctrl, mon.pose.orientation));
                    self.active_grab = Some(ActiveGrab {
                        monitor_id: hit.monitor_id,
                        local_offset_pos,
                        local_offset_rot,
                    });
                    out.grabbed_monitor_id = Some(hit.monitor_id);
                    out.laser_ray = Some(LaserRaySpec {
                        origin: ray_origin,
                        hit_point: hit.hit_point,
                        half_width_m: 0.003,
                        color: [1.0, 0.72, 0.22, 0.92],
                    });
                    return out;
                }
            }

            // Normal desktop interaction inside [0.0..1.0] UV bounds -> emit PointerEvent over TCP!
            let scroll_delta_y = if input.thumbstick_y.abs() > THUMBSTICK_DEADZONE {
                input.thumbstick_y * SCROLL_SENSITIVITY
            } else {
                0.0
            };

            out.outbound_packets.push(CompactControlPacket::PointerEvent {
                monitor_id: hit.monitor_id,
                u: hit.u,
                v: hit.v,
                buttons_mask: input.mouse_buttons_mask(),
                scroll_delta_y,
            });
            out.hovered_hit = Some(hit);
            out.laser_ray = Some(LaserRaySpec {
                origin: ray_origin,
                hit_point: hit.hit_point,
                half_width_m: 0.0022,
                color: if input.primary_click {
                    [0.24, 0.94, 0.62, 0.95] // Crisp emerald on click
                } else {
                    [0.32, 0.80, 1.0, 0.85] // Subtle cyan on hover
                },
            });
        } else {
            // Pointing in empty space -> short subtle pointer ray
            out.laser_ray = Some(LaserRaySpec {
                origin: ray_origin,
                hit_point: vec3_add(ray_origin, vec3_scale(ray_dir, 0.65)),
                half_width_m: 0.0018,
                color: [0.75, 0.82, 0.92, 0.35],
            });
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_location(pos: [f32; 3], yaw_deg: f32) -> xr_sys::SpaceLocation {
        let half = yaw_deg.to_radians() * 0.5;
        xr_sys::SpaceLocation {
            ty: xr_sys::SpaceLocation::TYPE,
            next: core::ptr::null_mut(),
            location_flags: xr_sys::SpaceLocationFlags::POSITION_VALID
                | xr_sys::SpaceLocationFlags::ORIENTATION_VALID,
            pose: xr_sys::Posef {
                orientation: xr_sys::Quaternionf {
                    x: 0.0,
                    y: half.sin(),
                    z: 0.0,
                    w: half.cos(),
                },
                position: xr_sys::Vector3f {
                    x: pos[0],
                    y: pos[1],
                    z: pos[2],
                },
            },
        }
    }

    fn center_monitor() -> ManagedMonitor {
        ManagedMonitor::from_layout(
            SpatialQuadLayout {
                monitor_id: 0,
                distance_m: 1.30,
                yaw_deg: 0.0,
                width_m: 1.20,
                height_m: 0.675,
                curved_cylinder: false,
            },
            2560,
            1440,
            0.0,
        )
    }

    #[test]
    fn pointing_inside_uv_emits_pointer_event_over_tcp() {
        let mut mgr = SpatialWindowManager::new(vec![center_monitor()]);
        let out = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: true,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 90.0,
        });

        assert_eq!(out.outbound_packets.len(), 1);
        match out.outbound_packets[0] {
            CompactControlPacket::PointerEvent {
                monitor_id,
                u,
                v,
                buttons_mask,
                ..
            } => {
                assert_eq!(monitor_id, 0);
                assert!((u - 0.5).abs() < 1e-4);
                assert!((v - 0.5).abs() < 1e-4);
                assert_eq!(buttons_mask, MOUSE_BUTTON_LEFT_BIT);
            }
            _ => panic!("expected PointerEvent"),
        }
    }

    #[test]
    fn holding_grip_drags_monitor_pose_and_thumbstick_scales_extent() {
        let mut mgr = SpatialWindowManager::new(vec![center_monitor()]);

        // Frame 1: Point at monitor 0 and squeeze Grip -> locks grab
        let out1 = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: true,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 60.0,
        });
        assert_eq!(out1.grabbed_monitor_id, Some(0));

        // Frame 2: Move controller 0.25m closer (z = +0.25) and 0.30m right (x = +0.30)
        // while pushing thumbstick UP (+1.0) to scale monitor larger!
        let out2 = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.30, 0.10, 0.25], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: true,
            thumbstick_y: 1.0,
            toggle_curved_clicked: false,
            dt_sec: 0.1,
        });
        assert_eq!(out2.grabbed_monitor_id, Some(0));

        let mon = mgr.monitor(0).unwrap();
        assert!((mon.pose.position.x - 0.30).abs() < 1e-4);
        assert!((mon.pose.position.y - 0.10).abs() < 1e-4);
        assert!((mon.pose.position.z - (-1.05)).abs() < 1e-4); // -1.30 + 0.25 = -1.05m closer!
        assert!(mon.size.width > 1.25);
        assert!((mon.size.width / mon.size.height - (1.20 / 0.675)).abs() < 1e-4);

        // Frame 3: Release Grip -> emits LayoutUpdate packet
        let out3 = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.30, 0.10, 0.25], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 60.0,
        });
        assert_eq!(out3.grabbed_monitor_id, None);
        assert!(out3
            .outbound_packets
            .iter()
            .any(|p| matches!(p, CompactControlPacket::LayoutUpdate { .. })));
    }

    #[test]
    fn a_button_toggles_monitor_between_flat_quad_and_curved_cylinder_once_per_press() {
        let mut mgr = SpatialWindowManager::new(vec![center_monitor()]);
        assert!(!mgr.monitor(0).unwrap().curved_cylinder);

        // Press A while pointing at Monitor 0 -> switches to Curved Cylinder + emits LayoutUpdate
        let press = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: true,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(press.toggled_curved_monitor, Some((0, true)));
        assert!(mgr.monitor(0).unwrap().curved_cylinder);
        assert!(press.outbound_packets.iter().any(|p| matches!(
            p,
            CompactControlPacket::LayoutUpdate { layout, .. } if layout.curved_cylinder
        )));

        // Holding A on next frame does NOT flicker back to flat
        let hold = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: true,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(hold.toggled_curved_monitor, None);
        assert!(mgr.monitor(0).unwrap().curved_cylinder);

        // Release A then press again -> toggles cleanly back to Flat Quad
        let _ = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec: 1.0 / 90.0,
        });
        let press2 = mgr.update_frame(ControllerFrameInput {
            aim_location: valid_location([0.0, 0.0, 0.0], 0.0),
            primary_click: false,
            secondary_click: false,
            middle_click: false,
            grip_held: false,
            thumbstick_y: 0.0,
            toggle_curved_clicked: true,
            dt_sec: 1.0 / 90.0,
        });
        assert_eq!(press2.toggled_curved_monitor, Some((0, false)));
        assert!(!mgr.monitor(0).unwrap().curved_cylinder);
    }
}
