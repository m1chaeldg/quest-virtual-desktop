pub mod mttvdd;
pub mod topology;
pub mod watcher;

use quad_desk_protocol::DisplayTopologySnapshot;

/// Maps normalized `(monitor_id, u, v)` pointer coordinates from the Quest client into
/// Windows virtual screen pixels and `SendInput` absolute coordinates (`0..=65535`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VirtualDesktopPoint {
    pub pixel_x: i32,
    pub pixel_y: i32,
    pub send_input_abs_x: i32,
    pub send_input_abs_y: i32,
}

pub fn map_monitor_uv_to_virtual_desktop(
    topology: &DisplayTopologySnapshot,
    monitor_id: u8,
    u: f32,
    v: f32,
) -> Option<VirtualDesktopPoint> {
    let mon = topology.monitors.iter().find(|m| m.monitor_id == monitor_id)?;
    let u = u.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);

    let pixel_x = mon.rect.x + ((mon.rect.width.saturating_sub(1)) as f32 * u).round() as i32;
    let pixel_y = mon.rect.y + ((mon.rect.height.saturating_sub(1)) as f32 * v).round() as i32;

    let vd = topology.virtual_desktop;
    let denom_x = (vd.width.saturating_sub(1)).max(1) as f64;
    let denom_y = (vd.height.saturating_sub(1)).max(1) as f64;

    let norm_x = ((pixel_x - vd.x) as f64 / denom_x).clamp(0.0, 1.0);
    let norm_y = ((pixel_y - vd.y) as f64 / denom_y).clamp(0.0, 1.0);

    Some(VirtualDesktopPoint {
        pixel_x,
        pixel_y,
        send_input_abs_x: (norm_x * 65535.0).round() as i32,
        send_input_abs_y: (norm_y * 65535.0).round() as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::{ColorDepth, MonitorDescriptor, MonitorRect, VirtualDesktopBounds};

    #[test]
    fn maps_negative_left_virtual_monitor_to_sendinput_space() {
        let topo = DisplayTopologySnapshot {
            generation: 1,
            virtual_desktop: VirtualDesktopBounds {
                x: -1920,
                y: 0,
                width: 1920 + 2560,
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
            ],
        };

        // Top-left of left monitor (-1920, 0) maps to SendInput (0, 0)
        let left_origin = map_monitor_uv_to_virtual_desktop(&topo, 1, 0.0, 0.0).unwrap();
        assert_eq!(left_origin.pixel_x, -1920);
        assert_eq!(left_origin.send_input_abs_x, 0);
        assert_eq!(left_origin.send_input_abs_y, 0);

        // Bottom-right of primary monitor maps to SendInput (65535, 65535)
        let right_end = map_monitor_uv_to_virtual_desktop(&topo, 0, 1.0, 1.0).unwrap();
        assert_eq!(right_end.send_input_abs_x, 65535);
        assert_eq!(right_end.send_input_abs_y, 65535);
    }
}
