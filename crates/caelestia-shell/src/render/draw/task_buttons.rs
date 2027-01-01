//! App buttons of the `tasks` bar module, shared by both bar orientations.

use super::*;
use caelestia_core::config::TaskIndicator;
use caelestia_core::motionwm::app_category_icon;
use caelestia_core::tasks::TaskItem;

/// An app icon the compositor draws and moves by itself.
#[derive(Clone, Debug)]
pub struct DockIcon {
    pub item: TaskItem,
    /// Where the icon rests on the bar.
    pub rect: RectF,
    /// Room along the bar for one button, which limits how far icons can grow.
    pub pitch: f32,
    /// Being dragged, so it must not lag behind the pointer.
    pub held: bool,
}

impl DockIcon {
    pub fn looks_like(&self, other: &Self) -> bool {
        let icon = |d: &Self| d.item.icon.as_ref().map(|i| std::sync::Arc::as_ptr(i) as usize);
        icon(self) == icon(other)
            && self.item.badge == other.item.badge
            && self.item.wants_attention() == other.item.wants_attention()
            && self.item.name == other.item.name
    }
}

/// Everything besides the app that decides how `paint_dock_icon` looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockLook {
    badges: bool,
    colors: [Rgba; 3],
}

impl DockLook {
    pub fn of(snap: &RenderSnapshot<'_>) -> Self {
        let p = snap.palette;
        Self { badges: snap.config.taskbar.show_badges, colors: [p.surface, p.error, p.on_surface_variant] }
    }
}

/// Paints an icon and its badge on a surface of its own.
pub fn paint_dock_icon(
    dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine, cache: &RenderCache, snap: &RenderSnapshot<'_>, icon: &DockIcon, dst: RectF,
) -> Result<()> {
    let _brushes = BrushScope::enter(dc);
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F::default()));
    }
    draw_task_icon(dc, fonts, cache, &icon.item, dst, snap.palette)?;
    draw_badge(dc, fonts, snap, &icon.item, dst)
}

/// How far a badge may reach past its icon, as a share of the icon.
pub(crate) const BADGE_ROOM: f32 = 0.29;

/// The unread count, or a dot when the app only asks for attention.
fn draw_badge(dc: &ID2D1DeviceContext, fonts: &FontEngine, snap: &RenderSnapshot<'_>, item: &TaskItem, icon: RectF) -> Result<()> {
    if !snap.config.taskbar.show_badges || (item.badge == 0 && !item.wants_attention()) {
        return Ok(());
    }
    let pal = snap.palette;
    let text = match item.badge {
        0 => String::new(),
        n if n > 99 => "99+".into(),
        n => n.to_string(),
    };
    let h = icon.h * if text.is_empty() { 0.36 } else { 0.56 };
    let w = h.max(h * (0.45 + 0.42 * text.len() as f32));
    let rim = icon.h * 0.05;
    // Wide ones move in, as the dock keeps only so much room around an icon.
    let x = (icon.right() - w * 0.62).min(icon.right() + icon.w * BADGE_ROOM - rim - w);
    let r = RectF::new(x, icon.y - h * 0.38, w, h);
    fill_rr(dc, RectF::new(r.x - rim, r.y - rim, r.w + 2.0 * rim, r.h + 2.0 * rim), h, pal.surface)?;
    fill_rr(dc, r, h * 0.5, pal.error)?;
    draw_text(
        dc, fonts, &text, FAMILY_SANS, h * 0.72, FontEngine::weight_bold(), DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(r.x - h, r.y, r.w + 2.0 * h, r.h), pal.surface, false,
    )
}

/// Measured buttons along the bar's long side.
pub(super) struct TaskStrip<'a> {
    items: Vec<(std::borrow::Cow<'a, TaskItem>, f32)>,
    shown: usize,
    gap: f32,
    icon: f32,
    tile: f32,
    device: &'a str,
}

impl<'a> TaskStrip<'a> {
    /// `cross` is the room across the bar. Labels only fit on horizontal bars.
    pub fn measure(snap: &'a RenderSnapshot<'_>, device: &'a str, cross: f32, scale: f32, horizontal: bool) -> Option<Self> {
        let cfg = &snap.config.taskbar;
        let icon = (cfg.icon_size_dp * scale).min(cross - 8.0 * scale).max(10.0 * scale);
        let tile = icon + 10.0 * scale;
        let label_w = (cfg.label_width_dp + 6.0) * scale;
        let items: Vec<_> = snap
            .tasks
            .on_monitor(device, cfg)
            .map(|item| {
                let labelled = horizontal && cfg.show_labels && !item.windows.is_empty();
                (item, if labelled { tile + label_w } else { tile })
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        let mut strip = Self { shown: items.len(), items, gap: cfg.spacing_dp * scale, icon, tile, device };
        strip.show(cfg.max_items);
        Some(strip)
    }

    /// Shows at most `count` buttons, one of which becomes "more" when some are left out.
    fn show(&mut self, count: usize) {
        let count = count.max(1);
        self.shown = if self.items.len() <= count { self.items.len() } else { self.shown.min(count - 1) };
    }

    pub fn length(&self) -> f32 {
        let more = usize::from(self.shown < self.items.len());
        let buttons = self.shown + more;
        self.items[..self.shown].iter().map(|(_, w)| w).sum::<f32>()
            + more as f32 * self.tile
            + buttons.saturating_sub(1) as f32 * self.gap
    }

    /// Length with everything in the overflow popup.
    pub fn min_length(&self) -> f32 {
        self.tile
    }

    /// Moves buttons into the overflow popup until the strip fits.
    pub fn fit(&mut self, available: f32) {
        while self.length() > available + 0.5 && self.shown > 0 {
            self.shown -= 1;
        }
    }

    /// Draws the strip from `origin` and calls `hit(start, length, action)` once per button.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self, dc: &ID2D1DeviceContext, fonts: &FontEngine, cache: &RenderCache, snap: &RenderSnapshot<'_>,
        origin: (f32, f32), cross: f32, scale: f32, horizontal: bool,
        mut hit: impl FnMut(f32, f32, BarHitAction),
    ) -> Result<()> {
        let pal = snap.palette;
        let depth = self.tile.min(cross);
        let mut at = if horizontal { origin.0 } else { origin.1 };
        let place = |at: f32, len: f32| if horizontal {
            RectF::new(at, origin.1 + (cross - depth) * 0.5, len, depth)
        } else {
            RectF::new(origin.0 + (cross - depth) * 0.5, at, depth, len)
        };
        // A dragged button follows the pointer; its slot stays open for it.
        let (first, end) = (at, at + self.length());
        let mut lifted = None;
        for (item, len) in &self.items[..self.shown] {
            match snap.tasks.drag.as_ref().filter(|drag| drag.id == item.id && drag.device == self.device) {
                Some(drag) => lifted = Some((item, place(drag.start.min(end - len).max(first), *len))),
                None => self.draw_button(dc, fonts, cache, snap, item, place(at, *len), scale, horizontal)?,
            }
            hit(at, *len, BarHitAction::Task(item.id.clone()));
            at += len + self.gap;
        }
        if self.shown < self.items.len() {
            draw_icon(dc, fonts, "more_horiz", self.icon * 0.8, place(at, self.tile), pal.on_surface_variant)?;
            let rest = self.items[self.shown..].iter().map(|(item, _)| item.id.clone()).collect();
            hit(at, self.tile, BarHitAction::TaskOverflow(rest));
        }
        if let Some((item, tile)) = lifted {
            fill_rr(dc, tile, (snap.config.taskbar.button_rounding_dp * scale).min(tile.h * 0.5), pal.surface_container_highest)?;
            self.draw_button(dc, fonts, cache, snap, item, tile, scale, horizontal)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &self, dc: &ID2D1DeviceContext, fonts: &FontEngine, cache: &RenderCache, snap: &RenderSnapshot<'_>,
        item: &TaskItem, tile: RectF, scale: f32, horizontal: bool,
    ) -> Result<()> {
        let dp = |v: f32| v * scale;
        let pal = snap.palette;
        let (running, focused) = (!item.windows.is_empty(), item.focused());
        let style = snap.config.taskbar.indicator_kind();
        let accent = bar_marks::logo_accent(&snap.config.taskbar.mark_color, pal);
        let back = match (style, focused, running) {
            (TaskIndicator::Pill, true, _) => Some(accent.with_alpha(0.30)),
            (TaskIndicator::Pill, false, true) => Some(pal.on_surface.with_alpha(0.09)),
            (_, true, _) => Some(pal.on_surface.with_alpha(0.11)),
            _ if item.wants_attention() => Some(pal.error.with_alpha(0.18)),
            _ => None,
        };
        if let Some(color) = back {
            fill_rr(dc, tile, dp(snap.config.taskbar.button_rounding_dp).min(tile.h * 0.5), color)?;
        }
        // Dots and lines take a little room at the button's outer edge.
        let marked = running && matches!(style, TaskIndicator::Dot | TaskIndicator::Line);
        let lift = if marked && horizontal { dp(1.5) } else { 0.0 };
        let icon = RectF::new(tile.x + (self.tile.min(tile.w) - self.icon) * 0.5, tile.y + (tile.h - self.icon) * 0.5 - lift, self.icon, self.icon);
        let held = snap.tasks.drag.as_ref().is_some_and(|d| d.id == item.id && d.device == self.device);
        if !cache.push_dock(|| DockIcon { item: item.clone(), rect: icon, pitch: self.tile + self.gap, held }) {
            draw_task_icon(dc, fonts, cache, item, icon, pal)?;
            draw_badge(dc, fonts, snap, item, icon)?;
        }
        let text_x = icon.right() + dp(7.0);
        if tile.w > self.tile + dp(12.0) {
            let color = if focused { pal.on_surface } else { pal.on_surface_variant };
            draw_text(
                dc, fonts, item.label(), FAMILY_SANS, dp(12.0), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(text_x, tile.y - lift, tile.right() - text_x - dp(5.0), tile.h), color, false,
            )?;
        }
        if !marked {
            return Ok(());
        }
        let color = if focused { accent } else { pal.on_surface_variant.with_alpha(0.85) };
        let thick = dp(3.0);
        // One dot per window, up to three; a line grows with focus instead.
        let (count, long) = match style {
            TaskIndicator::Line => (1, dp(if focused { 18.0 } else { 7.0 })),
            _ if focused => (1, dp(12.0)),
            _ => (item.windows.len().min(3), thick),
        };
        let total = count as f32 * long + (count - 1) as f32 * dp(2.5);
        for i in 0..count {
            let along = i as f32 * (long + dp(2.5)) - total * 0.5;
            let mark = if horizontal {
                RectF::new(tile.x + tile.w * 0.5 + along, tile.bottom() - thick - dp(0.5), long, thick)
            } else {
                // Next to the screen edge, away from popups.
                let right = matches!(snap.config.bar.bar_position(), BarPosition::Right);
                RectF::new(if right { tile.right() - thick } else { tile.x }, tile.y + tile.h * 0.5 + along, thick, long)
            };
            fill_rr(dc, mark, thick * 0.5, color)?;
        }
        Ok(())
    }
}

/// The app's own icon, or a symbol for its kind while that loads.
pub(super) fn draw_task_icon(
    dc: &ID2D1DeviceContext, fonts: &FontEngine, cache: &RenderCache, item: &TaskItem, dst: RectF, pal: &M3DarkPalette,
) -> Result<()> {
    if let Some(source) = &item.icon
        && cache.icon(dc, source).and_then(|bitmap| draw_bitmap(dc, &bitmap, dst)).is_ok()
    {
        return Ok(());
    }
    draw_icon(dc, fonts, app_category_icon(&item.name), dst.h * 0.9, dst, pal.on_surface_variant)
}
