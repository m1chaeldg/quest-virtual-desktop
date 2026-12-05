//! In-VR Floating Quick-Action Control Bar (Layer N+1 Overlay Integration).
//!
//! Renders an ultra-lightweight spatial toolbar beneath the center monitor so Quest 3 users
//! can recenter their desk arc, toggle flat/curved mode, push clipboard, force an IDR refresh,
//! or disconnect without taking off the headset.

use openxr::sys as xr_sys;

use crate::compositor::overlay::OverlayVertex;
use crate::interaction::raycast::{intersect_ray_with_quad, RaycastQuadTarget};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QuickMenuAction {
    RecenterArc,
    ToggleCurved,
    ForceIdrAll,
    SyncClipboard,
    Disconnect,
}

#[derive(Copy, Clone, Debug)]
pub struct QuickMenuButton {
    pub action: QuickMenuAction,
    pub center: [f32; 3],
    pub width_m: f32,
    pub height_m: f32,
}

/// Manages visibility, hover/click hit-testing, and minimal untextured pill geometry for the
/// in-VR Quick-Action Control Bar.
pub struct QuickActionMenu {
    visible: bool,
    hovered: Option<QuickMenuAction>,
    buttons: [QuickMenuButton; 5],
}

impl QuickActionMenu {
    pub fn new(eye_height_offset_m: f32) -> Self {
        let y = eye_height_offset_m - 0.44;
        let z = -1.12;
        let w = 0.125;
        let h = 0.044;
        let spacing = 0.145;
        let actions = [
            QuickMenuAction::RecenterArc,
            QuickMenuAction::ToggleCurved,
            QuickMenuAction::ForceIdrAll,
            QuickMenuAction::SyncClipboard,
            QuickMenuAction::Disconnect,
        ];
        let mut idx = 0usize;
        let buttons = actions.map(|action| {
            let x = (idx as f32 - 2.0) * spacing;
            idx += 1;
            QuickMenuButton {
                action,
                center: [x, y, z],
                width_m: w,
                height_m: h,
            }
        });

        Self {
            visible: true,
            hovered: None,
            buttons,
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        if !visible {
            self.hovered = None;
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn hovered_action(&self) -> Option<QuickMenuAction> {
        self.hovered
    }

    /// Intersects the active controller/hand aim ray against the floating quick-action buttons.
    /// Returns `Some(action)` on a rising-edge click.
    pub fn hit_test(
        &mut self,
        ray_origin: xr_sys::Vector3f,
        ray_dir: xr_sys::Vector3f,
        clicked: bool,
    ) -> Option<QuickMenuAction> {
        if !self.visible {
            self.hovered = None;
            return None;
        }

        let mut hit_action = None;
        for (idx, btn) in self.buttons.iter().enumerate() {
            let target = RaycastQuadTarget {
                monitor_id: 200 + idx as u8,
                pose: xr_sys::Posef {
                    orientation: xr_sys::Quaternionf::IDENTITY,
                    position: xr_sys::Vector3f {
                        x: btn.center[0],
                        y: btn.center[1],
                        z: btn.center[2],
                    },
                },
                size: xr_sys::Extent2Df {
                    width: btn.width_m,
                    height: btn.height_m,
                },
            };
            if intersect_ray_with_quad(ray_origin, ray_dir, &target).is_some() {
                hit_action = Some(btn.action);
                break;
            }
        }

        self.hovered = hit_action;
        if clicked {
            hit_action
        } else {
            None
        }
    }

    /// Emits 2 untextured triangles per quick-action button for Layer N+1 projection overlay.
    pub fn build_overlay_vertices(&self) -> Vec<OverlayVertex> {
        if !self.visible {
            return Vec::new();
        }
        let mut verts = Vec::with_capacity(self.buttons.len() * 6);
        for btn in &self.buttons {
            let is_hovered = self.hovered == Some(btn.action);
            let color = match (btn.action, is_hovered) {
                (QuickMenuAction::Disconnect, true) => [0.98, 0.44, 0.52, 0.96],
                (QuickMenuAction::Disconnect, false) => [0.65, 0.18, 0.28, 0.72],
                (_, true) => [0.13, 0.83, 0.93, 0.95], // Electric Cyan focus
                (_, false) => [0.11, 0.16, 0.24, 0.78], // Carbon Surface pill
            };
            let hw = btn.width_m * 0.5;
            let hh = btn.height_m * 0.5;
            let [cx, cy, cz] = btn.center;
            let a = [cx - hw, cy - hh, cz];
            let b = [cx + hw, cy - hh, cz];
            let c = [cx + hw, cy + hh, cz];
            let d = [cx - hw, cy + hh, cz];
            verts.push(OverlayVertex { position: a, color });
            verts.push(OverlayVertex { position: b, color });
            verts.push(OverlayVertex { position: c, color });
            verts.push(OverlayVertex { position: a, color });
            verts.push(OverlayVertex { position: c, color });
            verts.push(OverlayVertex { position: d, color });
        }
        verts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_menu_raycast_selects_center_action() {
        let mut menu = QuickActionMenu::new(0.0);
        // Center button (ForceIdrAll) sits at (0.0, -0.44, -1.12)
        let origin = xr_sys::Vector3f {
            x: 0.0,
            y: -0.44,
            z: 0.0,
        };
        let dir = xr_sys::Vector3f {
            x: 0.0,
            y: 0.0,
            z: -1.0,
        };
        let triggered = menu.hit_test(origin, dir, true);
        assert_eq!(triggered, Some(QuickMenuAction::ForceIdrAll));
        assert_eq!(menu.build_overlay_vertices().len(), 30);
    }
}
