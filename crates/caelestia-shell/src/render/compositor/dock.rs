//! App icons as their own visuals, so they can grow, bounce and glide to a new
//! place without repainting the bar.

use super::{MonitorVisualTree, create_layer};
use super::GraphicsEngine;
use crate::render::draw::{DockIcon, DockLook};
use caelestia_core::config::BarPosition;
use caelestia_core::geometry::RectF;
use caelestia_core::tasks::dock_scale;
use windows::UI::Composition::{CompositionDrawingSurface, ContainerVisual, SpriteVisual};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::core::Result;
use windows_numerics::{Vector2, Vector3};

/// Seconds for a displaced icon to cover about two thirds of the way home.
const GLIDE_S: f32 = 0.07;

/// Room around the icon on its surface for the badge, as a share of its size.
const MARGIN: f32 = 0.3;
const _: () = assert!(crate::render::draw::BADGE_ROOM <= MARGIN);

struct Sprite {
    icon: DockIcon,
    visual: SpriteVisual,
    _surface: CompositionDrawingSurface,
    /// Size of the icon on its surface: the largest it is ever shown at.
    full: f32,
    /// Start along the bar right now, on its way to `icon.rect`.
    at: f32,
}

/// What moves the icons this frame.
pub struct DockMotion<'a> {
    /// Pointer position along the bar.
    pub pointer: f32,
    /// How far the growth has faded in, 0 to 1.
    pub amount: f32,
    pub zoom: f32,
    pub dt: f32,
    /// Button ids with how far each has jumped away from the edge, in pixels.
    pub jumps: &'a [(String, f32)],
}

pub(super) struct Dock {
    pub root: ContainerVisual,
    sprites: Vec<Sprite>,
    look: Option<DockLook>,
}

impl Dock {
    pub fn new(root: ContainerVisual) -> Self {
        Self { root, sprites: Vec::new(), look: None }
    }
}

/// Surface layout for an icon shown at up to `zoom`: `(icon size, whole side)`.
fn surface_size(icon: f32, zoom: f32) -> (f32, f32) {
    let full = icon * zoom;
    (full, (full * (1.0 + 2.0 * MARGIN)).ceil())
}

/// The point an icon grows from: the middle of its side toward the screen edge.
fn anchor(side: BarPosition, r: RectF) -> (f32, f32) {
    match side {
        BarPosition::Top => (r.x + r.w * 0.5, r.y),
        BarPosition::Bottom => (r.x + r.w * 0.5, r.bottom()),
        BarPosition::Left => (r.x, r.y + r.h * 0.5),
        BarPosition::Right => (r.right(), r.y + r.h * 0.5),
    }
}

impl MonitorVisualTree {
    /// Replaces the icons, repainting only those that look different.
    pub fn set_dock(
        &mut self, gfx: &GraphicsEngine, icons: Vec<DockIcon>, look: DockLook, zoom: f32, horizontal: bool,
        mut paint: impl FnMut(&ID2D1DeviceContext, POINT, &DockIcon, RectF) -> Result<()>,
    ) -> Result<()> {
        let children = self.dock.root.Children()?;
        // A new theme changes pixels although the apps are the same.
        let same_look = self.dock.look.replace(look) == Some(look);
        let mut old = std::mem::take(&mut self.dock.sprites);
        let mut next = Vec::with_capacity(icons.len());
        for icon in icons {
            let (full, side) = surface_size(icon.rect.w, zoom);
            let found = old.iter().position(|s| s.icon.item.id == icon.item.id).map(|i| old.swap_remove(i));
            let target = if horizontal { icon.rect.x } else { icon.rect.y };
            let at = found.as_ref().map_or(target, |s| s.at);
            let kept = found.and_then(|s| {
                if same_look && s.full == full && s.icon.looks_like(&icon) {
                    return Some(s);
                }
                let _ = children.Remove(&s.visual);
                None
            });
            let sprite = match kept {
                Some(s) => Sprite { icon, ..s },
                None => {
                    let (surface, _, visual) = create_layer(gfx, side as i32, side as i32, true)?;
                    let inset = ((side - full) * 0.5).round();
                    Self::paint_surface(&surface, |dc, off| paint(dc, off, &icon, RectF::new(inset, inset, full, full)))?;
                    children.InsertAtTop(&visual)?;
                    Sprite { icon, visual, _surface: surface, full, at }
                }
            };
            next.push(sprite);
        }
        for gone in old {
            let _ = children.Remove(&gone.visual);
        }
        self.dock.sprites = next;
        Ok(())
    }

    /// Places the icons for this frame. Returns whether any is still on its way.
    pub fn move_dock(&mut self, side: BarPosition, motion: &DockMotion<'_>) -> Result<bool> {
        let horizontal = side.is_horizontal();
        let mut moving = false;
        for s in &mut self.dock.sprites {
            let home = if horizontal { s.icon.rect.x } else { s.icon.rect.y };
            let gap = home - s.at;
            if s.icon.held || gap.abs() < 0.4 {
                s.at = home;
            } else {
                s.at += gap * (1.0 - (-motion.dt / GLIDE_S).exp());
                moving = true;
            }
            let rect = if horizontal { RectF { x: s.at, ..s.icon.rect } } else { RectF { y: s.at, ..s.icon.rect } };
            // Neighbours must never grow into each other.
            let zoom = motion.zoom.min(s.icon.pitch / rect.w.max(1.0)).max(1.0);
            let middle = s.at + rect.w * 0.5;
            let grown = 1.0 + (dock_scale(motion.pointer - middle, s.icon.pitch, zoom) - 1.0) * motion.amount;
            let scale = grown * rect.w / s.full;
            let jump = motion.jumps.iter().find(|(id, _)| *id == s.icon.item.id).map_or(0.0, |j| j.1);
            let (dx, dy) = match side {
                BarPosition::Top => (0.0, jump),
                BarPosition::Bottom => (0.0, -jump),
                BarPosition::Left => (jump, 0.0),
                BarPosition::Right => (-jump, 0.0),
            };
            let (_, whole) = surface_size(s.icon.rect.w, s.full / s.icon.rect.w.max(1.0));
            let inset = ((whole - s.full) * 0.5).round();
            let local = anchor(side, RectF::new(inset, inset, s.full, s.full));
            let on_bar = anchor(side, rect);
            s.visual.SetCenterPoint(Vector3::new(local.0, local.1, 0.0))?;
            s.visual.SetOffset(Vector3::new(on_bar.0 - local.0 + dx, on_bar.1 - local.1 + dy, 0.0))?;
            s.visual.SetScale(Vector3::new(scale, scale, 1.0))?;
            s.visual.SetSize(Vector2::new(whole, whole))?;
        }
        Ok(moving)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_grow_away_from_the_screen_edge() {
        let r = RectF::new(100., 10., 20., 20.);
        assert_eq!(anchor(BarPosition::Bottom, r), (110., 30.));
        assert_eq!(anchor(BarPosition::Top, r), (110., 10.));
        assert_eq!(anchor(BarPosition::Left, r), (100., 20.));
        assert_eq!(anchor(BarPosition::Right, r), (120., 20.));
        let (full, side) = surface_size(20., 1.5);
        assert_eq!(full, 30.);
        assert!(side >= full * 1.6 - 1e-3);
    }
}
