//! Windows 11 OS Input Injection via Win32 `SendInput`.
//!
//! Receives `(monitor_id, u, v, buttons, scroll, keycode)` from the Quest 3 / Android client,
//! maps `(monitor_id, u, v)` into Windows virtual desktop absolute coordinates (`0..=65535`)
//! using `SM_XVIRTUALSCREEN` / `SM_CXVIRTUALSCREEN`, and injects atomic mouse/keyboard events
//! with `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.

use quad_desk_protocol::DisplayTopologySnapshot;

use crate::display::{map_monitor_uv_to_virtual_desktop, VirtualDesktopPoint};
use crate::error::HostError;

pub const MOUSE_BUTTON_LEFT: u32 = 1 << 0;
pub const MOUSE_BUTTON_RIGHT: u32 = 1 << 1;
pub const MOUSE_BUTTON_MIDDLE: u32 = 1 << 2;

pub const KEY_MOD_SHIFT: u32 = 1 << 0;
pub const KEY_MOD_CTRL: u32 = 1 << 1;
pub const KEY_MOD_ALT: u32 = 1 << 2;
pub const KEY_MOD_META: u32 = 1 << 3;

pub const WHEEL_DELTA: f32 = 120.0;

/// Distinguishes Win32 virtual-key dispatch (control/navigation keys & Ctrl/Alt/Win shortcuts)
/// from `KEYEVENTF_UNICODE` layout-independent text injection.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KeyDispatchMode {
    VirtualKey { vk: u16, extended: bool },
    Unicode(u16),
}

pub fn classify_key_dispatch(key_code: u32, modifiers_mask: u32) -> KeyDispatchMode {
    let has_shortcut_mod = (modifiers_mask & (KEY_MOD_CTRL | KEY_MOD_ALT | KEY_MOD_META)) != 0;
    let is_control_vk = matches!(
        key_code,
        0x08 | 0x09 | 0x0D | 0x10..=0x14 | 0x1B | 0x20..=0x2E | 0x5B | 0x5C | 0x70..=0x87
    );
    let is_shortcut_alnum_vk =
        has_shortcut_mod && matches!(key_code, 0x30..=0x39 | 0x41..=0x5A);

    if is_control_vk || is_shortcut_alnum_vk {
        let extended = matches!(key_code, 0x21..=0x2E | 0x5B | 0x5C);
        KeyDispatchMode::VirtualKey {
            vk: key_code as u16,
            extended,
        }
    } else {
        KeyDispatchMode::Unicode((key_code & 0xFFFF) as u16)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MouseButtonTransition {
    LeftDown,
    LeftUp,
    RightDown,
    RightUp,
    MiddleDown,
    MiddleUp,
}

/// Computes edge-triggered button transitions between consecutive client button masks so
/// holding down the Quest trigger does not spam repeated `LEFTDOWN` events into Windows.
pub fn compute_button_transitions(prev_mask: u32, next_mask: u32) -> Vec<MouseButtonTransition> {
    let mut out = Vec::with_capacity(3);
    let checks = [
        (
            MOUSE_BUTTON_LEFT,
            MouseButtonTransition::LeftDown,
            MouseButtonTransition::LeftUp,
        ),
        (
            MOUSE_BUTTON_RIGHT,
            MouseButtonTransition::RightDown,
            MouseButtonTransition::RightUp,
        ),
        (
            MOUSE_BUTTON_MIDDLE,
            MouseButtonTransition::MiddleDown,
            MouseButtonTransition::MiddleUp,
        ),
    ];

    for (bit, down, up) in checks {
        let was_down = (prev_mask & bit) != 0;
        let is_down = (next_mask & bit) != 0;
        if !was_down && is_down {
            out.push(down);
        } else if was_down && !is_down {
            out.push(up);
        }
    }
    out
}

/// Converts normalized vertical scroll delta (in wheel detents) into Win32 `WHEEL_DELTA` units.
pub fn scroll_delta_to_wheel_units(scroll_delta_y: f32) -> i32 {
    if scroll_delta_y.abs() < 0.001 {
        0
    } else {
        (scroll_delta_y * WHEEL_DELTA).round() as i32
    }
}

pub struct OsInputInjector {
    prev_buttons_mask: u32,
}

impl Default for OsInputInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl OsInputInjector {
    pub fn new() -> Self {
        Self {
            prev_buttons_mask: 0,
        }
    }

    /// Maps `(monitor_id, u, v)` into Windows virtual screen absolute coordinates `(0..=65535)`
    /// and injects pointer movement, button transitions, and vertical scroll via Win32 `SendInput`.
    pub fn inject_pointer_event(
        &mut self,
        topology: &DisplayTopologySnapshot,
        monitor_id: u8,
        u: f32,
        v: f32,
        buttons_mask: u32,
        scroll_delta_y: f32,
    ) -> Result<VirtualDesktopPoint, HostError> {
        let point = map_monitor_uv_to_virtual_desktop(topology, monitor_id, u, v).ok_or_else(|| {
            HostError::InvalidConfig(format!(
                "monitor_id {monitor_id} not found in current DXGI topology"
            ))
        })?;

        let transitions = compute_button_transitions(self.prev_buttons_mask, buttons_mask);
        self.prev_buttons_mask = buttons_mask;
        let wheel_units = scroll_delta_to_wheel_units(scroll_delta_y);

        #[cfg(windows)]
        {
            win32_send_input::send_mouse(point, &transitions, wheel_units)?;
        }

        #[cfg(not(windows))]
        {
            let _ = (&transitions, wheel_units);
        }

        Ok(point)
    }

    /// Injects a Win32 virtual-key or Unicode character keystroke via `SendInput`.
    pub fn inject_key_event(
        &mut self,
        key_code: u32,
        is_down: bool,
        modifiers_mask: u32,
    ) -> Result<(), HostError> {
        #[cfg(windows)]
        {
            win32_send_input::send_key(key_code, is_down, modifiers_mask)?;
        }

        #[cfg(not(windows))]
        {
            let _ = (key_code, is_down, modifiers_mask);
        }

        Ok(())
    }

    /// Releases any held mouse buttons cleanly (e.g. when a Quest client disconnects mid-drag).
    pub fn release_all_buttons(&mut self) {
        if self.prev_buttons_mask == 0 {
            return;
        }
        let transitions = compute_button_transitions(self.prev_buttons_mask, 0);
        self.prev_buttons_mask = 0;

        #[cfg(windows)]
        {
            let _ = win32_send_input::send_mouse_buttons_only(&transitions);
        }

        #[cfg(not(windows))]
        {
            let _ = transitions;
        }
    }
}

#[cfg(windows)]
mod win32_send_input {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
        MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
    };

    use crate::display::VirtualDesktopPoint;
    use crate::error::HostError;
    use crate::input::injector::MouseButtonTransition;

    pub fn send_mouse(
        point: VirtualDesktopPoint,
        transitions: &[MouseButtonTransition],
        wheel_units: i32,
    ) -> Result<(), HostError> {
        let mut flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        for t in transitions {
            flags |= transition_flag(*t);
        }

        let mut inputs = Vec::with_capacity(2);
        inputs.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: point.send_input_abs_x,
                    dy: point.send_input_abs_y,
                    mouseData: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });

        if wheel_units != 0 {
            inputs.push(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: wheel_units as u32,
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }

        dispatch_inputs(&inputs)
    }

    pub fn send_mouse_buttons_only(transitions: &[MouseButtonTransition]) -> Result<(), HostError> {
        if transitions.is_empty() {
            return Ok(());
        }
        let mut flags = MOUSE_EVENT_FLAGS(0);
        for t in transitions {
            flags |= transition_flag(*t);
        }
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }];
        dispatch_inputs(&input)
    }

    pub fn send_key(key_code: u32, is_down: bool, modifiers_mask: u32) -> Result<(), HostError> {
        use crate::input::injector::{classify_key_dispatch, KeyDispatchMode};

        let mut flags = KEYBD_EVENT_FLAGS(0);
        if !is_down {
            flags |= KEYEVENTF_KEYUP;
        }

        let ki = match classify_key_dispatch(key_code, modifiers_mask) {
            KeyDispatchMode::VirtualKey { vk, extended } => {
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                }
            }
            KeyDispatchMode::Unicode(code_unit) => {
                flags |= KEYEVENTF_UNICODE;
                KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: code_unit,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                }
            }
        };

        let input = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki },
        }];
        dispatch_inputs(&input)
    }

    fn transition_flag(t: MouseButtonTransition) -> MOUSE_EVENT_FLAGS {
        match t {
            MouseButtonTransition::LeftDown => MOUSEEVENTF_LEFTDOWN,
            MouseButtonTransition::LeftUp => MOUSEEVENTF_LEFTUP,
            MouseButtonTransition::RightDown => MOUSEEVENTF_RIGHTDOWN,
            MouseButtonTransition::RightUp => MOUSEEVENTF_RIGHTUP,
            MouseButtonTransition::MiddleDown => MOUSEEVENTF_MIDDLEDOWN,
            MouseButtonTransition::MiddleUp => MOUSEEVENTF_MIDDLEUP,
        }
    }

    fn dispatch_inputs(inputs: &[INPUT]) -> Result<(), HostError> {
        let sent = unsafe { SendInput(inputs, core::mem::size_of::<INPUT>() as i32) };
        if sent != inputs.len() as u32 {
            return Err(HostError::Win32(format!(
                "SendInput injected {sent}/{} events (UIPI/elevated window may block non-admin host)",
                inputs.len()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::{ColorDepth, MonitorDescriptor, MonitorRect, VirtualDesktopBounds};

    #[test]
    fn button_transitions_emit_exact_edges_only() {
        assert_eq!(
            compute_button_transitions(0, MOUSE_BUTTON_LEFT),
            vec![MouseButtonTransition::LeftDown]
        );
        // Holding left button emits no duplicate events
        assert!(compute_button_transitions(MOUSE_BUTTON_LEFT, MOUSE_BUTTON_LEFT).is_empty());
        // Simultaneous release left + press right
        assert_eq!(
            compute_button_transitions(MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT),
            vec![
                MouseButtonTransition::LeftUp,
                MouseButtonTransition::RightDown,
            ]
        );
    }

    #[test]
    fn injector_maps_multi_monitor_uv_into_virtual_desktop_space() {
        let topo = DisplayTopologySnapshot {
            generation: 1,
            virtual_desktop: VirtualDesktopBounds {
                x: -1920,
                y: 0,
                width: 6400, // 1920 left + 2560 center + 1920 right
                height: 1440,
            },
            monitors: vec![
                MonitorDescriptor {
                    monitor_id: 0,
                    adapter_index: 0,
                    output_index: 0,
                    adapter_luid: 1,
                    adapter_name: "MttVDD".into(),
                    device_name: "\\\\.\\DISPLAY1".into(),
                    rect: MonitorRect { x: 0, y: 0, width: 2560, height: 1440 },
                    refresh_hz: 60,
                    color_depth: ColorDepth::Sdr8Bit,
                    is_primary: true,
                    is_virtual_display: true,
                },
                MonitorDescriptor {
                    monitor_id: 1,
                    adapter_index: 0,
                    output_index: 1,
                    adapter_luid: 1,
                    adapter_name: "MttVDD".into(),
                    device_name: "\\\\.\\DISPLAY2".into(),
                    rect: MonitorRect { x: -1920, y: 0, width: 1920, height: 1080 },
                    refresh_hz: 60,
                    color_depth: ColorDepth::Sdr8Bit,
                    is_primary: false,
                    is_virtual_display: true,
                },
                MonitorDescriptor {
                    monitor_id: 2,
                    adapter_index: 0,
                    output_index: 2,
                    adapter_luid: 1,
                    adapter_name: "MttVDD".into(),
                    device_name: "\\\\.\\DISPLAY3".into(),
                    rect: MonitorRect { x: 2560, y: 0, width: 1920, height: 1080 },
                    refresh_hz: 60,
                    color_depth: ColorDepth::Sdr8Bit,
                    is_primary: false,
                    is_virtual_display: true,
                },
            ],
        };

        let mut injector = OsInputInjector::new();
        let center_right = injector
            .inject_pointer_event(&topo, 2, 1.0, 0.5, MOUSE_BUTTON_LEFT, -1.0)
            .unwrap();
        assert_eq!(center_right.pixel_x, 4479);
        assert_eq!(center_right.send_input_abs_x, 65535);
        assert_eq!(scroll_delta_to_wheel_units(-1.0), -120);
    }

    #[test]
    fn key_dispatch_distinguishes_shortcuts_navigation_and_unicode_typing() {
        // Ctrl+C must dispatch as Win32 VK_C (0x43), not KEYEVENTF_UNICODE
        assert_eq!(
            classify_key_dispatch(0x43, KEY_MOD_CTRL),
            KeyDispatchMode::VirtualKey {
                vk: 0x43,
                extended: false
            }
        );
        // Right arrow dispatches as extended VK_RIGHT
        assert_eq!(
            classify_key_dispatch(0x27, 0),
            KeyDispatchMode::VirtualKey {
                vk: 0x27,
                extended: true
            }
        );
        // Plain typing 'a' dispatches as layout-independent Unicode
        assert_eq!(
            classify_key_dispatch(b'a' as u32, 0),
            KeyDispatchMode::Unicode(b'a' as u16)
        );
    }
}
