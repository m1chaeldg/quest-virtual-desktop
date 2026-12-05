pub mod hand_tracking;
pub mod keyboard;
pub mod openxr_actions;
pub mod raycast;
pub mod tcp_control;
pub mod window_manager;

pub use hand_tracking::{
    HandJointSample, HandTrackingPinchController, PINCH_ENGAGE_DISTANCE_M, PINCH_RELEASE_DISTANCE_M,
};
pub use keyboard::{
    android_keycode_to_win32_code, build_key_event_packet, encode_modifiers_mask, KEY_MOD_ALT,
    KEY_MOD_CTRL, KEY_MOD_META, KEY_MOD_SHIFT,
};
pub use openxr_actions::QuestControllerActions;
pub use raycast::{
    aim_ray_from_location, aim_ray_from_pose, intersect_ray_with_cylinder, intersect_ray_with_quad,
    is_space_location_valid, raycast_monitors, MonitorRayHit, RaycastQuadTarget,
    MAX_RAYCAST_DISTANCE_M,
};
pub use tcp_control::{NegotiatedHostSession, PairingCredentials, QuestControlClient};
pub use window_manager::{
    ControllerFrameInput, InteractionFrameOutput, ManagedMonitor, SpatialWindowManager,
    MAX_MONITOR_WIDTH_M, MIN_MONITOR_WIDTH_M, MOUSE_BUTTON_LEFT_BIT, MOUSE_BUTTON_MIDDLE_BIT,
    MOUSE_BUTTON_RIGHT_BIT,
};
