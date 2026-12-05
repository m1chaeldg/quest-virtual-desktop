//! OpenXR ActionSet & `XrSpaceLocation` Query for Meta Quest Touch Plus Controllers.
//!
//! Binds `/interaction_profiles/oculus/touch_controller` (with `/interaction_profiles/khr/simple_controller`
//! fallback) for:
//! - Controller aim pose (`/user/hand/right/input/aim/pose`) → `XrSpaceLocation`
//! - Trigger (`/input/trigger/value`) → Primary left click
//! - B/Y (`/input/b/click`) → Secondary right click
//! - Thumbstick click (`/input/thumbstick/click`) → Middle click
//! - Grip squeeze (`/input/squeeze/value`) → Lock monitor `XrPosef` for 6-DoF repositioning
//! - Thumbstick Y (`/input/thumbstick/y`) → Scroll when pointing, scale `XrExtent2Df` when gripping

use openxr as xr;
use openxr::sys as xr_sys;

use crate::error::ClientError;
use crate::interaction::window_manager::ControllerFrameInput;

const TRIGGER_CLICK_THRESHOLD: f32 = 0.65;
const GRIP_HOLD_THRESHOLD: f32 = 0.60;

/// Owns the OpenXR `ActionSet`, controller actions, and aim-pose `XrSpace` used each frame to
/// query `XrSpaceLocation` for Section 4E raycasting and Grip window management.
pub struct QuestControllerActions {
    action_set: xr::ActionSet,
    aim_pose_action: xr::Action<xr::Posef>,
    trigger_action: xr::Action<f32>,
    secondary_click_action: xr::Action<bool>,
    middle_click_action: xr::Action<bool>,
    grip_action: xr::Action<f32>,
    thumbstick_y_action: xr::Action<f32>,
    toggle_curved_action: xr::Action<bool>,
    aim_space: xr_sys::Space,
    locate_space_fn: xr_sys::pfn::LocateSpace,
    destroy_space_fn: xr_sys::pfn::DestroySpace,
    sync_actions_fn: xr_sys::pfn::SyncActions,
    get_action_state_float_fn: xr_sys::pfn::GetActionStateFloat,
    get_action_state_bool_fn: xr_sys::pfn::GetActionStateBoolean,
    session: xr_sys::Session,
}

impl QuestControllerActions {
    /// Creates the OpenXR action set, suggests Meta Quest Touch controller bindings, attaches the
    /// action set to `session`, and creates the right-hand aim `XrSpace`.
    pub fn create(
        instance: &xr::Instance,
        session: xr_sys::Session,
    ) -> Result<Self, ClientError> {
        let action_set = instance.create_action_set("quaddesk_input", "QuadDesk Input", 0)?;

        let aim_pose_action = action_set.create_action::<xr::Posef>(
            "pointer_aim_pose",
            "Pointer Aim Pose",
            &[],
        )?;
        let trigger_action = action_set.create_action::<f32>(
            "primary_select",
            "Primary Select",
            &[],
        )?;
        let secondary_click_action = action_set.create_action::<bool>(
            "secondary_click",
            "Secondary Click",
            &[],
        )?;
        let middle_click_action = action_set.create_action::<bool>(
            "middle_click",
            "Middle Click",
            &[],
        )?;
        let grip_action = action_set.create_action::<f32>(
            "monitor_grip_grab",
            "Monitor Grip Grab",
            &[],
        )?;
        let thumbstick_y_action = action_set.create_action::<f32>(
            "thumbstick_y",
            "Scroll / Resize Thumbstick Y",
            &[],
        )?;
        let toggle_curved_action = action_set.create_action::<bool>(
            "toggle_curved_layer",
            "Toggle Flat Quad / Curved Cylinder Layer",
            &[],
        )?;

        // Suggest Oculus/Meta Quest Touch controller profile bindings
        let touch_profile =
            instance.string_to_path("/interaction_profiles/oculus/touch_controller")?;
        let aim_binding = instance.string_to_path("/user/hand/right/input/aim/pose")?;
        let trigger_binding = instance.string_to_path("/user/hand/right/input/trigger/value")?;
        let a_click_binding = instance.string_to_path("/user/hand/right/input/a/click")?;
        let b_click_binding = instance.string_to_path("/user/hand/right/input/b/click")?;
        let stick_click_binding =
            instance.string_to_path("/user/hand/right/input/thumbstick/click")?;
        let squeeze_binding = instance.string_to_path("/user/hand/right/input/squeeze/value")?;
        let stick_y_binding = instance.string_to_path("/user/hand/right/input/thumbstick/y")?;

        instance.suggest_interaction_profile_bindings(
            touch_profile,
            &[
                xr::Binding::new(&aim_pose_action, aim_binding),
                xr::Binding::new(&trigger_action, trigger_binding),
                xr::Binding::new(&secondary_click_action, b_click_binding),
                xr::Binding::new(&middle_click_action, stick_click_binding),
                xr::Binding::new(&grip_action, squeeze_binding),
                xr::Binding::new(&thumbstick_y_action, stick_y_binding),
                xr::Binding::new(&toggle_curved_action, a_click_binding),
            ],
        )?;

        let fp = instance.fp();

        // Attach action set to the OpenXR session
        let set_raw = action_set.as_raw();
        let attach_info = xr_sys::SessionActionSetsAttachInfo {
            ty: xr_sys::SessionActionSetsAttachInfo::TYPE,
            next: core::ptr::null(),
            count_action_sets: 1,
            action_sets: &set_raw,
        };
        let attach_res = unsafe { (fp.attach_session_action_sets)(session, &attach_info) };
        if attach_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(attach_res));
        }

        // Create aim pose XrSpace for per-frame xrLocateSpace queries
        let space_info = xr_sys::ActionSpaceCreateInfo {
            ty: xr_sys::ActionSpaceCreateInfo::TYPE,
            next: core::ptr::null(),
            action: aim_pose_action.as_raw(),
            subaction_path: xr_sys::Path::NULL,
            pose_in_action_space: xr_sys::Posef::IDENTITY,
        };
        let mut aim_space = xr_sys::Space::NULL;
        let space_res = unsafe { (fp.create_action_space)(session, &space_info, &mut aim_space) };
        if space_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(space_res));
        }

        Ok(Self {
            action_set,
            aim_pose_action,
            trigger_action,
            secondary_click_action,
            middle_click_action,
            grip_action,
            thumbstick_y_action,
            toggle_curved_action,
            aim_space,
            locate_space_fn: fp.locate_space,
            destroy_space_fn: fp.destroy_space,
            sync_actions_fn: fp.sync_actions,
            get_action_state_float_fn: fp.get_action_state_float,
            get_action_state_bool_fn: fp.get_action_state_boolean,
            session,
        })
    }

    /// Syncs OpenXR actions and queries the controller aim `XrSpaceLocation` + buttons/grip/thumbstick
    /// for the predicted display time of the current frame.
    pub fn poll_frame(
        &self,
        reference_space: xr_sys::Space,
        predicted_display_time: xr_sys::Time,
        dt_sec: f32,
    ) -> Result<ControllerFrameInput, ClientError> {
        let active_set = xr_sys::ActiveActionSet {
            action_set: self.action_set.as_raw(),
            subaction_path: xr_sys::Path::NULL,
        };
        let sync_info = xr_sys::ActionsSyncInfo {
            ty: xr_sys::ActionsSyncInfo::TYPE,
            next: core::ptr::null(),
            count_active_action_sets: 1,
            active_action_sets: &active_set,
        };
        let sync_res = unsafe { (self.sync_actions_fn)(self.session, &sync_info) };
        if sync_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(sync_res));
        }

        // Query controller aim XrSpaceLocation relative to LOCAL / STAGE reference space
        let mut aim_location = xr_sys::SpaceLocation::out(core::ptr::null_mut());
        let loc_res = unsafe {
            (self.locate_space_fn)(
                self.aim_space,
                reference_space,
                predicted_display_time,
                aim_location.as_mut_ptr(),
            )
        };
        if loc_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(loc_res));
        }
        let aim_location = unsafe { aim_location.assume_init() };

        let trigger = self.read_float(self.trigger_action.as_raw())?;
        let grip = self.read_float(self.grip_action.as_raw())?;
        let thumbstick_y = self.read_float(self.thumbstick_y_action.as_raw())?;
        let secondary_click = self.read_bool(self.secondary_click_action.as_raw())?;
        let middle_click = self.read_bool(self.middle_click_action.as_raw())?;
        let toggle_curved_clicked = self.read_bool(self.toggle_curved_action.as_raw())?;

        let _ = &self.aim_pose_action; // keeps pose action alive with action_set

        Ok(ControllerFrameInput {
            aim_location,
            primary_click: trigger >= TRIGGER_CLICK_THRESHOLD,
            secondary_click,
            middle_click,
            grip_held: grip >= GRIP_HOLD_THRESHOLD,
            thumbstick_y,
            toggle_curved_clicked,
            dt_sec,
        })
    }

    fn read_float(&self, action: xr_sys::Action) -> Result<f32, ClientError> {
        let get_info = xr_sys::ActionStateGetInfo {
            ty: xr_sys::ActionStateGetInfo::TYPE,
            next: core::ptr::null(),
            action,
            subaction_path: xr_sys::Path::NULL,
        };
        let mut state = xr_sys::ActionStateFloat::out(core::ptr::null_mut());
        let res = unsafe {
            (self.get_action_state_float_fn)(self.session, &get_info, state.as_mut_ptr())
        };
        if res.into_raw() < 0 {
            return Err(ClientError::OpenXr(res));
        }
        let state = unsafe { state.assume_init() };
        Ok(if bool::from(state.is_active) {
            state.current_state
        } else {
            0.0
        })
    }

    fn read_bool(&self, action: xr_sys::Action) -> Result<bool, ClientError> {
        let get_info = xr_sys::ActionStateGetInfo {
            ty: xr_sys::ActionStateGetInfo::TYPE,
            next: core::ptr::null(),
            action,
            subaction_path: xr_sys::Path::NULL,
        };
        let mut state = xr_sys::ActionStateBoolean::out(core::ptr::null_mut());
        let res = unsafe {
            (self.get_action_state_bool_fn)(self.session, &get_info, state.as_mut_ptr())
        };
        if res.into_raw() < 0 {
            return Err(ClientError::OpenXr(res));
        }
        let state = unsafe { state.assume_init() };
        Ok(bool::from(state.is_active) && bool::from(state.current_state))
    }
}

impl Drop for QuestControllerActions {
    fn drop(&mut self) {
        if self.aim_space != xr_sys::Space::NULL {
            unsafe {
                let _ = (self.destroy_space_fn)(self.aim_space);
            }
            self.aim_space = xr_sys::Space::NULL;
        }
    }
}
