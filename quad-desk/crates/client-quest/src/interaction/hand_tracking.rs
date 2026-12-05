//! `XR_EXT_hand_tracking` Pinch & Grab Spatial Controller for Meta Quest 3.
//!
//! Converts tracked OpenXR hand joints (wrist, index tip, middle tip, thumb tip) into the exact
//! same `ControllerFrameInput` consumed by `SpatialWindowManager`, allowing seamless hand-only
//! productivity alongside Touch Plus controllers:
//! - **Index + Thumb Pinch:** Left mouse click & drag (`primary_click`)
//! - **Middle + Thumb Pinch:** 6-DoF monitor grab & reposition (`grip_held`)
//! - **Ring + Thumb Pinch:** Right mouse click (`secondary_click`)

use openxr::sys as xr_sys;

use crate::interaction::window_manager::ControllerFrameInput;

/// Hysteresis thresholds (meters) prevent jittery double-clicks near pinch contact.
pub const PINCH_ENGAGE_DISTANCE_M: f32 = 0.018;
pub const PINCH_RELEASE_DISTANCE_M: f32 = 0.028;

/// Minimal tracked joint subset sampled from `xrLocateHandJointsEXT`.
#[derive(Copy, Clone, Debug)]
pub struct HandJointSample {
    pub valid: bool,
    pub palm_pose: xr_sys::Posef,
    pub thumb_tip: xr_sys::Vector3f,
    pub index_tip: xr_sys::Vector3f,
    pub middle_tip: xr_sys::Vector3f,
    pub ring_tip: xr_sys::Vector3f,
}

/// Stateful pinch detector with hysteresis that emits `ControllerFrameInput` frames.
#[derive(Copy, Clone, Debug, Default)]
pub struct HandTrackingPinchController {
    index_pinched: bool,
    middle_pinched: bool,
    ring_pinched: bool,
}

impl HandTrackingPinchController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_index_pinched(&self) -> bool {
        self.index_pinched
    }

    pub fn is_middle_pinched(&self) -> bool {
        self.middle_pinched
    }

    /// Evaluates one tracked hand frame and converts it into `ControllerFrameInput`.
    pub fn sample_to_controller_input(
        &mut self,
        sample: &HandJointSample,
        dt_sec: f32,
    ) -> ControllerFrameInput {
        if !sample.valid {
            self.index_pinched = false;
            self.middle_pinched = false;
            self.ring_pinched = false;
            return ControllerFrameInput {
                aim_location: xr_sys::SpaceLocation {
                    ty: xr_sys::SpaceLocation::TYPE,
                    next: core::ptr::null_mut(),
                    location_flags: xr_sys::SpaceLocationFlags::EMPTY,
                    pose: xr_sys::Posef::IDENTITY,
                },
                primary_click: false,
                secondary_click: false,
                middle_click: false,
                grip_held: false,
                thumbstick_y: 0.0,
                toggle_curved_clicked: false,
                dt_sec,
            };
        }

        self.index_pinched = update_pinch_hysteresis(
            self.index_pinched,
            vec3_dist(sample.thumb_tip, sample.index_tip),
        );
        self.middle_pinched = update_pinch_hysteresis(
            self.middle_pinched,
            vec3_dist(sample.thumb_tip, sample.middle_tip),
        );
        self.ring_pinched = update_pinch_hysteresis(
            self.ring_pinched,
            vec3_dist(sample.thumb_tip, sample.ring_tip),
        );

        let aim_location = xr_sys::SpaceLocation {
            ty: xr_sys::SpaceLocation::TYPE,
            next: core::ptr::null_mut(),
            location_flags: xr_sys::SpaceLocationFlags::POSITION_VALID
                | xr_sys::SpaceLocationFlags::ORIENTATION_VALID
                | xr_sys::SpaceLocationFlags::POSITION_TRACKED
                | xr_sys::SpaceLocationFlags::ORIENTATION_TRACKED,
            pose: sample.palm_pose,
        };

        ControllerFrameInput {
            aim_location,
            primary_click: self.index_pinched,
            secondary_click: self.ring_pinched,
            middle_click: false,
            grip_held: self.middle_pinched,
            thumbstick_y: 0.0,
            toggle_curved_clicked: false,
            dt_sec,
        }
    }
}

fn update_pinch_hysteresis(currently_pinched: bool, distance_m: f32) -> bool {
    if currently_pinched {
        distance_m <= PINCH_RELEASE_DISTANCE_M
    } else {
        distance_m <= PINCH_ENGAGE_DISTANCE_M
    }
}

fn vec3_dist(a: xr_sys::Vector3f, b: xr_sys::Vector3f) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let dz = a.z - b.z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec3(x: f32, y: f32, z: f32) -> xr_sys::Vector3f {
        xr_sys::Vector3f { x, y, z }
    }

    #[test]
    fn pinch_hysteresis_engages_and_releases_cleanly() {
        let mut ctrl = HandTrackingPinchController::new();
        let base = HandJointSample {
            valid: true,
            palm_pose: xr_sys::Posef::IDENTITY,
            thumb_tip: vec3(0.0, 0.0, 0.0),
            index_tip: vec3(0.012, 0.0, 0.0), // 1.2cm -> engaged
            middle_tip: vec3(0.05, 0.0, 0.0),
            ring_tip: vec3(0.07, 0.0, 0.0),
        };

        let out1 = ctrl.sample_to_controller_input(&base, 1.0 / 90.0);
        assert!(out1.primary_click);
        assert!(!out1.grip_held);

        // Slight jitter to 2.2cm stays pinched because release threshold is 2.8cm
        let mut jitter = base;
        jitter.index_tip = vec3(0.022, 0.0, 0.0);
        let out2 = ctrl.sample_to_controller_input(&jitter, 1.0 / 90.0);
        assert!(out2.primary_click);

        // Pull apart to 3.5cm releases pinch cleanly
        let mut open = base;
        open.index_tip = vec3(0.035, 0.0, 0.0);
        let out3 = ctrl.sample_to_controller_input(&open, 1.0 / 90.0);
        assert!(!out3.primary_click);
    }
}
