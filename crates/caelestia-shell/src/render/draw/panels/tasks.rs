//! Popup of an app button: its windows, a live preview and its actions.

use super::*;
use caelestia_core::tasks::{TaskItem, TaskPopout, POPOUT_ROWS};

const WIDTH: f32 = 316.;
const PAD: f32 = 14.;
const HEADER: f32 = 58.;
const ROW: f32 = 36.;
const PREVIEW: f32 = 162.;
const ACTIONS: f32 = 40.;

pub(super) fn size(rows: usize, preview: bool, actions: bool) -> (f32, f32) {
    let list = rows as f32 * ROW;
    let extra = if preview { PREVIEW + 8. } else { 0. };
    (WIDTH, HEADER + list + extra + if actions { ACTIONS + 8. } else { 0. } + PAD)
}

#[allow(clippy::too_many_arguments)]
fn button(
    ui: &Panel<'_>, area: RectF, glyph: &str, label: &str, color: Rgba, action: PanelClickAction,
    hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    ui.fill(area, 12., ui.p.surface_container_high)?;
    ui.fill(area, 12., color.with_alpha(0.18 * hover.at(hits.len())))?;
    ui.icon(r(area.x + 9., area.y, 18., area.h), glyph, 16., color)?;
    ui.text(r(area.x + 31., area.y, area.w - 36., area.h), label, 11.8, ui.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    hits.push(PanelHitRegion { rect: ui.px(area), action });
    Ok(())
}

pub(super) fn draw(
    ui: &Panel<'_>, cache: &RenderCache, snap: &RenderSnapshot<'_>, hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    match &snap.tasks.popout {
        Some(TaskPopout::App(_)) => match snap.tasks.popout_item() {
            Some(item) => draw_app(ui, cache, snap, &item, hover, hits),
            None => Ok(()),
        },
        Some(TaskPopout::Overflow(ids)) => draw_overflow(ui, cache, snap, ids, hover, hits),
        None => Ok(()),
    }
}

fn draw_app(
    ui: &Panel<'_>, cache: &RenderCache, snap: &RenderSnapshot<'_>, item: &TaskItem, hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    task_buttons::draw_task_icon(ui.dc, ui.fonts, cache, item, ui.px(r(PAD + 4., 14., 32., 32.)), p)?;
    ui.title(r(62., 11., w - 62. - PAD, 21.), &item.name)?;
    let status = match item.windows.len() {
        0 => "Not running".to_string(),
        1 => "1 window".to_string(),
        n => format!("{n} windows"),
    };
    ui.sub(r(62., 31., w - 62. - PAD, 17.), &status)?;

    let mut y = HEADER;
    for window in item.windows.iter().skip(snap.tasks.popout_first).take(POPOUT_ROWS) {
        let row = r(PAD, y, w - PAD * 2., ROW - 3.);
        ui.row_bg(row, window.focused, hover.at(hits.len()))?;
        let color = if window.minimized { p.on_surface_variant } else { p.on_surface };
        ui.text(r(row.x + 12., row.y, row.w - 52., row.h), &window.title, 12.6, color, DWRITE_TEXT_ALIGNMENT_LEADING, window.focused)?;
        // The row stops short of its close button, so the two never overlap.
        hits.push(PanelHitRegion { rect: ui.px(r(row.x, row.y, row.w - 36., row.h)), action: PanelClickAction::TaskFocus(window.hwnd) });
        ui.dismiss_btn(r(row.right() - 31., row.y + 3.5, 26., 26.), 15., hover, p.on_surface_variant, PanelClickAction::TaskClose(window.hwnd), hits)?;
        y += ROW;
    }
    if let Some(hwnd) = snap.tasks.popout_preview() {
        let area = r(PAD, y + 4., w - PAD * 2., PREVIEW);
        hits.push(PanelHitRegion { rect: ui.px(area), action: PanelClickAction::TaskFocus(hwnd) });
        match snap.active_preview.filter(|a| a.hwnd == hwnd && a.width > 0 && a.height > 0) {
            Some(a) => {
                let factor = (area.w / a.width as f32).min(area.h / a.height as f32);
                let (pw, ph) = (a.width as f32 * factor, a.height as f32 * factor);
                let dst = ui.px(r(area.x + (area.w - pw) * 0.5, area.y + (area.h - ph) * 0.5, pw, ph));
                draw_rounded_bgra_bitmap(ui.dc, a.width, a.height, &a.bgra, dst, 11. * ui.scale)?;
            }
            None => {
                ui.fill(area, 12., p.surface_container)?;
                ui.icon(area, "desktop_windows", 28., p.outline)?;
            }
        }
        y += PREVIEW + 8.;
    }

    let mut actions = Vec::with_capacity(3);
    if item.can_pin() {
        let open = if item.windows.is_empty() { ("arrow_outward", "Open") } else { ("add", "New") };
        actions.push((open.0, open.1, p.primary, PanelClickAction::TaskLaunch(item.target.clone())));
        actions.push(("keep", if item.pinned { "Unpin" } else { "Pin" }, p.primary, PanelClickAction::TaskPin(item.target.clone())));
    }
    if !item.windows.is_empty() {
        let label = if item.windows.len() > 1 { "Close all" } else { "Close" };
        actions.push(("close", label, p.error, PanelClickAction::TaskCloseAll(item.id.clone())));
    }
    let gap = 7.;
    let bw = (w - PAD * 2. - gap * (actions.len().max(1) - 1) as f32) / actions.len().max(1) as f32;
    for (i, (glyph, label, color, action)) in actions.into_iter().enumerate() {
        let area = r(PAD + i as f32 * (bw + gap), y + 8., bw, ACTIONS - 4.);
        button(ui, area, glyph, label, color, action, hover, hits)?;
    }
    Ok(())
}

fn draw_overflow(
    ui: &Panel<'_>, cache: &RenderCache, snap: &RenderSnapshot<'_>, ids: &[String], hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let items: Vec<_> = ids.iter().filter_map(|id| snap.tasks.item_on(id, snap.tasks.popout_device.as_deref())).collect();
    ui.title(r(PAD + 6., 11., w - 40., 21.), "More apps")?;
    let more = if items.len() > POPOUT_ROWS { ", scroll for the rest" } else { "" };
    let status = format!("{} apps{more}", items.len());
    ui.sub(r(PAD + 6., 31., w - 40., 17.), &status)?;
    for (i, item) in items.iter().skip(snap.tasks.popout_first).take(POPOUT_ROWS).enumerate() {
        let row = r(PAD, HEADER + i as f32 * ROW, w - PAD * 2., ROW - 3.);
        ui.row_bg(row, item.focused(), hover.at(hits.len()))?;
        task_buttons::draw_task_icon(ui.dc, ui.fonts, cache, item, ui.px(r(row.x + 10., row.y + 6., 21., 21.)), p)?;
        ui.text(r(row.x + 42., row.y, row.w - 52., row.h), item.label(), 12.6, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, item.focused())?;
        hits.push(PanelHitRegion { rect: ui.px(row), action: PanelClickAction::TaskActivate(item.id.clone()) });
    }
    Ok(())
}
