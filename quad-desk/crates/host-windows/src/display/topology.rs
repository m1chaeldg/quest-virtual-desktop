//! DXGI `IDXGIOutput` Display Topology Enumeration for Windows 11.
//!
//! Enumerates every active monitor attached to the Windows desktop via `IDXGIFactory1`,
//! records each monitor's desktop bounding rectangle `(x, y, width, height)` in Windows
//! virtual screen space, detects SDR 8-bit vs HDR 10-bit color depth via `IDXGIOutput6`,
//! and computes structural diffs across `WM_DISPLAYCHANGE` hot-plug events.

use quad_desk_protocol::{
    ColorDepth, DisplayTopologySnapshot, MonitorDescriptor, MonitorRect, VirtualDesktopBounds,
};

use crate::error::HostError;

/// Structural diff between two consecutive `DisplayTopologySnapshot`s.
/// Downstream DXGI Desktop Duplication workers use this to avoid tearing down
/// unchanged monitors when another virtual monitor is hot-plugged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopologyDiff {
    pub added: Vec<MonitorDescriptor>,
    pub removed_devices: Vec<String>,
    pub geometry_changed: Vec<MonitorDescriptor>,
    pub unchanged_devices: Vec<String>,
}

impl TopologyDiff {
    pub fn has_changes(&self) -> bool {
        !self.added.is_empty()
            || !self.removed_devices.is_empty()
            || !self.geometry_changed.is_empty()
    }
}

pub fn diff_topology(
    previous: Option<&DisplayTopologySnapshot>,
    current: &DisplayTopologySnapshot,
) -> TopologyDiff {
    let Some(prev) = previous else {
        return TopologyDiff {
            added: current.monitors.clone(),
            ..Default::default()
        };
    };

    let mut diff = TopologyDiff::default();
    for cur in &current.monitors {
        match prev.monitors.iter().find(|p| p.device_name == cur.device_name) {
            None => diff.added.push(cur.clone()),
            Some(old) => {
                if old.rect != cur.rect
                    || old.refresh_hz != cur.refresh_hz
                    || old.color_depth != cur.color_depth
                {
                    diff.geometry_changed.push(cur.clone());
                } else {
                    diff.unchanged_devices.push(cur.device_name.clone());
                }
            }
        }
    }

    for old in &prev.monitors {
        if !current.monitors.iter().any(|c| c.device_name == old.device_name) {
            diff.removed_devices.push(old.device_name.clone());
        }
    }

    diff
}

/// Computes the union bounding box of a set of monitor rectangles (fallback if
/// `GetSystemMetrics(SM_*VIRTUALSCREEN)` reports empty bounds).
pub fn compute_union_bounds(monitors: &[MonitorDescriptor]) -> VirtualDesktopBounds {
    if monitors.is_empty() {
        return VirtualDesktopBounds {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }
    let min_x = monitors.iter().map(|m| m.rect.x).min().unwrap_or(0);
    let min_y = monitors.iter().map(|m| m.rect.y).min().unwrap_or(0);
    let max_r = monitors.iter().map(|m| m.rect.right()).max().unwrap_or(0);
    let max_b = monitors.iter().map(|m| m.rect.bottom()).max().unwrap_or(0);
    VirtualDesktopBounds {
        x: min_x,
        y: min_y,
        width: (max_r - min_x).max(0) as u32,
        height: (max_b - min_y).max(0) as u32,
    }
}

/// Sorts enumerated outputs deterministically (primary monitor `(0, 0)` first, then
/// left-to-right `rect.x`, then top-to-bottom `rect.y`) and assigns contiguous `monitor_id`s.
pub fn normalize_and_assign_ids(monitors: &mut Vec<MonitorDescriptor>) {
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.rect.x.cmp(&b.rect.x))
            .then_with(|| a.rect.y.cmp(&b.rect.y))
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    for (idx, mon) in monitors.iter_mut().enumerate() {
        mon.monitor_id = idx as u8;
    }
}

/// Enumerates all active Windows 11 `IDXGIOutput` monitors and their virtual screen rectangles.
#[cfg(windows)]
pub fn enumerate_display_topology(generation: u64) -> Result<DisplayTopologySnapshot, HostError> {
    use std::collections::HashSet;

    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_ERROR_NOT_FOUND,
    };
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsExW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    use crate::display::mttvdd::is_virtual_display_adapter;

    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| HostError::Dxgi(e.to_string()))?;

    let mut monitors = Vec::new();
    let mut seen_devices = HashSet::new();

    let mut adapter_index = 0u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(HostError::Dxgi(e.to_string())),
        };

        let adapter_desc = unsafe { adapter.GetDesc1() }
            .map_err(|e| HostError::Dxgi(e.to_string()))?;
        let adapter_name = utf16_z_to_string(&adapter_desc.Description);
        let is_virtual = is_virtual_display_adapter(&adapter_name);
        let is_software = (adapter_desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;

        // Skip pure WARP software rasterizer unless it backs a virtual display driver
        if is_software && !is_virtual {
            adapter_index += 1;
            continue;
        }

        let adapter_luid = ((adapter_desc.AdapterLuid.HighPart as u64) << 32)
            | (adapter_desc.AdapterLuid.LowPart as u64);

        let mut output_index = 0u32;
        loop {
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(o) => o,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(HostError::Dxgi(e.to_string())),
            };

            let desc = unsafe { output.GetDesc() }
                .map_err(|e| HostError::Dxgi(e.to_string()))?;

            if desc.AttachedToDesktop.as_bool() {
                let device_name = utf16_z_to_string(&desc.DeviceName);
                if seen_devices.insert(device_name.clone()) {
                    let r = desc.DesktopCoordinates;
                    let width = (r.right - r.left).max(0) as u32;
                    let height = (r.bottom - r.top).max(0) as u32;

                    if width > 0 && height > 0 {
                        let refresh_hz = query_refresh_hz_w(&desc.DeviceName).unwrap_or(60);
                        let color_depth = output
                            .cast::<IDXGIOutput6>()
                            .ok()
                            .and_then(|o6| unsafe { o6.GetDesc1() }.ok())
                            .map(|d1| {
                                if d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                                    || d1.BitsPerColor >= 10
                                {
                                    ColorDepth::Hdr10Bit
                                } else {
                                    ColorDepth::Sdr8Bit
                                }
                            })
                            .unwrap_or(ColorDepth::Sdr8Bit);

                        monitors.push(MonitorDescriptor {
                            monitor_id: 0, // assigned after deterministic sort
                            adapter_index,
                            output_index,
                            adapter_luid,
                            adapter_name: adapter_name.clone(),
                            device_name,
                            rect: MonitorRect {
                                x: r.left,
                                y: r.top,
                                width,
                                height,
                            },
                            refresh_hz,
                            color_depth,
                            is_primary: r.left == 0 && r.top == 0,
                            is_virtual_display: is_virtual,
                        });
                    }
                }
            }

            output_index += 1;
        }

        adapter_index += 1;
    }

    if monitors.is_empty() {
        return Err(HostError::NoActiveMonitors);
    }

    normalize_and_assign_ids(&mut monitors);

    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    let virtual_desktop = if vw > 0 && vh > 0 {
        VirtualDesktopBounds {
            x: vx,
            y: vy,
            width: vw as u32,
            height: vh as u32,
        }
    } else {
        compute_union_bounds(&monitors)
    };

    Ok(DisplayTopologySnapshot {
        generation,
        virtual_desktop,
        monitors,
    })
}

#[cfg(windows)]
fn utf16_z_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(windows)]
fn query_refresh_hz_w(device_name_w: &[u16]) -> Option<u16> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsExW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };

    let mut devmode = DEVMODEW {
        dmSize: core::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(device_name_w.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut devmode,
            windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    };
    if ok.as_bool() && devmode.dmDisplayFrequency > 0 {
        Some(devmode.dmDisplayFrequency as u16)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn enumerate_display_topology(_generation: u64) -> Result<DisplayTopologySnapshot, HostError> {
    Err(HostError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitor(device: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorDescriptor {
        MonitorDescriptor {
            monitor_id: 0,
            adapter_index: 0,
            output_index: 0,
            adapter_luid: 1,
            adapter_name: "Virtual Display Driver (MttVDD)".to_string(),
            device_name: device.to_string(),
            rect: MonitorRect { x, y, width: w, height: h },
            refresh_hz: 60,
            color_depth: ColorDepth::Sdr8Bit,
            is_primary: primary,
            is_virtual_display: true,
        }
    }

    #[test]
    fn normalizes_primary_first_then_left_to_right() {
        let mut list = vec![
            sample_monitor("\\\\.\\DISPLAY3", 2560, 0, 1920, 1080, false),
            sample_monitor("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080, false),
            sample_monitor("\\\\.\\DISPLAY1", 0, 0, 2560, 1440, true),
        ];
        normalize_and_assign_ids(&mut list);
        assert_eq!(list[0].device_name, "\\\\.\\DISPLAY1");
        assert_eq!(list[0].monitor_id, 0);
        assert_eq!(list[1].device_name, "\\\\.\\DISPLAY2");
        assert_eq!(list[1].monitor_id, 1);
        assert_eq!(list[2].device_name, "\\\\.\\DISPLAY3");
        assert_eq!(list[2].monitor_id, 2);

        let union = compute_union_bounds(&list);
        assert_eq!(union.x, -1920);
        assert_eq!(union.width, 1920 + 2560 + 1920);
        assert_eq!(union.height, 1440);
    }

    #[test]
    fn diffs_added_removed_and_resized_monitors() {
        let prev = DisplayTopologySnapshot {
            generation: 1,
            virtual_desktop: VirtualDesktopBounds { x: 0, y: 0, width: 4480, height: 1440 },
            monitors: vec![
                sample_monitor("\\\\.\\DISPLAY1", 0, 0, 2560, 1440, true),
                sample_monitor("\\\\.\\DISPLAY2", 2560, 0, 1920, 1080, false),
            ],
        };
        let cur = DisplayTopologySnapshot {
            generation: 2,
            virtual_desktop: VirtualDesktopBounds { x: 0, y: 0, width: 5120, height: 1440 },
            monitors: vec![
                sample_monitor("\\\\.\\DISPLAY1", 0, 0, 2560, 1440, true),
                sample_monitor("\\\\.\\DISPLAY2", 2560, 0, 2560, 1440, false), // resized
                sample_monitor("\\\\.\\DISPLAY3", -1920, 0, 1920, 1080, false), // added
            ],
        };
        let d = diff_topology(Some(&prev), &cur);
        assert!(d.has_changes());
        assert_eq!(d.unchanged_devices, vec!["\\\\.\\DISPLAY1"]);
        assert_eq!(d.geometry_changed.len(), 1);
        assert_eq!(d.added.len(), 1);
        assert!(d.removed_devices.is_empty());
    }
}
