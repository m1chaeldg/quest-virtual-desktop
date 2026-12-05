//! Android KeyEvent (`AKEYCODE_*`) → Win32 Virtual-Key / Unicode `KeyEvent` Mapper for Quest 3.
//!
//! Converts physical Bluetooth / USB keyboard input or Horizon OS soft-keyboard events on Meta
//! Quest 3 into `CompactControlPacket::KeyEvent` packets consumed by Windows 11 `SendInput`.

use quad_desk_protocol::CompactControlPacket;

pub const KEY_MOD_SHIFT: u32 = 1 << 0;
pub const KEY_MOD_CTRL: u32 = 1 << 1;
pub const KEY_MOD_ALT: u32 = 1 << 2;
pub const KEY_MOD_META: u32 = 1 << 3;

/// Builds a modifier bitmask (`KEY_MOD_*`) from Android `MetaState` booleans.
pub fn encode_modifiers_mask(shift: bool, ctrl: bool, alt: bool, meta: bool) -> u32 {
    let mut mask = 0u32;
    if shift {
        mask |= KEY_MOD_SHIFT;
    }
    if ctrl {
        mask |= KEY_MOD_CTRL;
    }
    if alt {
        mask |= KEY_MOD_ALT;
    }
    if meta {
        mask |= KEY_MOD_META;
    }
    mask
}

/// Maps an Android `AKEYCODE_*` constant + modifier state into either a Win32 Virtual-Key code
/// (for control/navigation/F-keys and `Ctrl`/`Alt`/`Win` shortcuts) or a Unicode scalar code
/// point (for layout-independent text typing).
pub fn android_keycode_to_win32_code(
    android_keycode: i32,
    shift_held: bool,
    shortcut_modifier_held: bool,
) -> Option<u32> {
    match android_keycode {
        // Digits 0..=9 (AKEYCODE_0 = 7 .. AKEYCODE_9 = 16)
        7..=16 => {
            let digit = (android_keycode - 7) as usize;
            if shortcut_modifier_held {
                Some(0x30 + digit as u32) // Win32 VK_0..VK_9 for Ctrl+1..9 tab switching
            } else if shift_held {
                const SHIFTED_DIGITS: [u8; 10] = *b")!@#$%^&*(";
                Some(SHIFTED_DIGITS[digit] as u32)
            } else {
                Some((b'0' + digit as u8) as u32)
            }
        }

        // Letters A..=Z (AKEYCODE_A = 29 .. AKEYCODE_Z = 54)
        29..=54 => {
            let offset = (android_keycode - 29) as u32;
            if shortcut_modifier_held {
                Some(0x41 + offset) // Win32 VK_A..VK_Z for Ctrl+C, Ctrl+V, Ctrl+L, Win+D
            } else if shift_held {
                Some(b'A' as u32 + offset)
            } else {
                Some(b'a' as u32 + offset)
            }
        }

        // Navigation, Editing & System Control Keys (Win32 VK codes)
        67 => Some(0x08), // AKEYCODE_DEL -> VK_BACK
        61 => Some(0x09), // AKEYCODE_TAB -> VK_TAB
        66 | 160 => Some(0x0D), // AKEYCODE_ENTER / NUMPAD_ENTER -> VK_RETURN
        59 | 60 => Some(0x10), // AKEYCODE_SHIFT_LEFT / RIGHT -> VK_SHIFT
        113 | 114 => Some(0x11), // AKEYCODE_CTRL_LEFT / RIGHT -> VK_CONTROL
        57 | 58 => Some(0x12), // AKEYCODE_ALT_LEFT / RIGHT -> VK_MENU
        115 => Some(0x14), // AKEYCODE_CAPS_LOCK -> VK_CAPITAL
        111 => Some(0x1B), // AKEYCODE_ESCAPE -> VK_ESCAPE
        62 => Some(0x20), // AKEYCODE_SPACE -> VK_SPACE
        92 => Some(0x21), // AKEYCODE_PAGE_UP -> VK_PRIOR
        93 => Some(0x22), // AKEYCODE_PAGE_DOWN -> VK_NEXT
        123 => Some(0x23), // AKEYCODE_MOVE_END -> VK_END
        122 => Some(0x24), // AKEYCODE_MOVE_HOME -> VK_HOME
        21 => Some(0x25), // AKEYCODE_DPAD_LEFT -> VK_LEFT
        19 => Some(0x26), // AKEYCODE_DPAD_UP -> VK_UP
        22 => Some(0x27), // AKEYCODE_DPAD_RIGHT -> VK_RIGHT
        20 => Some(0x28), // AKEYCODE_DPAD_DOWN -> VK_DOWN
        124 => Some(0x2D), // AKEYCODE_INSERT -> VK_INSERT
        112 => Some(0x2E), // AKEYCODE_FORWARD_DEL -> VK_DELETE
        117 => Some(0x5B), // AKEYCODE_META_LEFT -> VK_LWIN
        118 => Some(0x5C), // AKEYCODE_META_RIGHT -> VK_RWIN

        // Function keys F1..=F12 (AKEYCODE_F1 = 131 .. AKEYCODE_F12 = 142)
        131..=142 => Some(0x70 + (android_keycode - 131) as u32),

        // Common ASCII Punctuation (Unicode for layout-independent typing)
        55 => Some(if shift_held { b'<' } else { b',' } as u32), // COMMA
        56 => Some(if shift_held { b'>' } else { b'.' } as u32), // PERIOD
        68 => Some(if shift_held { b'~' } else { b'`' } as u32), // GRAVE
        69 => Some(if shift_held { b'_' } else { b'-' } as u32), // MINUS
        70 => Some(if shift_held { b'+' } else { b'=' } as u32), // EQUALS
        71 => Some(if shift_held { b'{' } else { b'[' } as u32), // LEFT_BRACKET
        72 => Some(if shift_held { b'}' } else { b']' } as u32), // RIGHT_BRACKET
        73 => Some(if shift_held { b'|' } else { b'\\' } as u32), // BACKSLASH
        74 => Some(if shift_held { b':' } else { b';' } as u32), // SEMICOLON
        75 => Some(if shift_held { b'"' } else { b'\'' } as u32), // APOSTROPHE
        76 => Some(if shift_held { b'?' } else { b'/' } as u32), // SLASH

        _ => None,
    }
}

/// Converts an Android keyboard event into a TCP `:9941` `CompactControlPacket::KeyEvent`.
pub fn build_key_event_packet(
    android_keycode: i32,
    is_down: bool,
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
) -> Option<CompactControlPacket> {
    let shortcut = ctrl || alt || meta;
    let key_code = android_keycode_to_win32_code(android_keycode, shift, shortcut)?;
    let modifiers_mask = encode_modifiers_mask(shift, ctrl, alt, meta);
    Some(CompactControlPacket::KeyEvent {
        key_code,
        is_down,
        modifiers_mask,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_typing_shortcuts_and_media_keys_for_windows_send_input() {
        // Ctrl+C -> Win32 VK_C (0x43) with KEY_MOD_CTRL
        assert_eq!(
            build_key_event_packet(31, true, false, true, false, false),
            Some(CompactControlPacket::KeyEvent {
                key_code: 0x43,
                is_down: true,
                modifiers_mask: KEY_MOD_CTRL,
            })
        );

        // Plain lowercase 'c' -> Unicode 'c' (0x63)
        assert_eq!(
            build_key_event_packet(31, true, false, false, false, false),
            Some(CompactControlPacket::KeyEvent {
                key_code: b'c' as u32,
                is_down: true,
                modifiers_mask: 0,
            })
        );

        // Shifted ';' -> ':' (e.g. typing https://youtube.com)
        assert_eq!(
            build_key_event_packet(74, true, true, false, false, false),
            Some(CompactControlPacket::KeyEvent {
                key_code: b':' as u32,
                is_down: true,
                modifiers_mask: KEY_MOD_SHIFT,
            })
        );

        // Enter, Space, Right Arrow, F11 -> exact Win32 VK codes
        assert_eq!(android_keycode_to_win32_code(66, false, false), Some(0x0D));
        assert_eq!(android_keycode_to_win32_code(62, false, false), Some(0x20));
        assert_eq!(android_keycode_to_win32_code(22, false, false), Some(0x27));
        assert_eq!(android_keycode_to_win32_code(141, false, false), Some(0x7A));
    }
}
