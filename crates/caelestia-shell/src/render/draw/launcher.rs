//! The app launcher, in the spirit of Rofi.

use super::*;
use caelestia_core::launcher::{LauncherRow, LauncherState, ROW_SLOTS, VISIBLE_ROWS};
use std::collections::HashMap;

pub const LAUNCHER_WIDTH: f32 = 640.;
const PROMPT_H: f32 = 64.;
const ROW_H: f32 = 46.;
const PAD: f32 = 12.;
const FOOTER_H: f32 = 36.;
const LIST_GAP: f32 = 6.;
pub const LAUNCHER_HEIGHT: f32 = PROMPT_H + LIST_GAP + VISIBLE_ROWS as f32 * ROW_H + FOOTER_H;

/// Sizes in whole pixels, so the parts that move by themselves meet without seams.
#[derive(Clone, Copy, Debug)]
pub struct LauncherLayout {
    pub scale: f32,
    pub width: f32,
    pub prompt: f32,
    /// Top of the list on the card.
    pub list: f32,
    pub row: f32,
    pub footer: f32,
}

impl LauncherLayout {
    pub fn new(scale: f32) -> Self {
        let px = |v: f32| (v * scale).round();
        Self { scale, width: px(LAUNCHER_WIDTH), prompt: px(PROMPT_H), list: px(PROMPT_H + LIST_GAP), row: px(ROW_H), footer: px(FOOTER_H) }
    }

    /// Height of the card for a number of results. Messages take the space of one row.
    pub fn height(&self, rows: usize) -> f32 {
        self.list + rows.clamp(1, VISIBLE_ROWS) as f32 * self.row + self.footer
    }

    /// The picture holds the prompt, every row slot and the footer under each other.
    pub fn slot_y(&self, slot: usize) -> f32 {
        self.prompt + slot as f32 * self.row
    }

    pub fn footer_y(&self) -> f32 {
        self.slot_y(ROW_SLOTS)
    }

    pub fn picture_height(&self) -> f32 {
        self.footer_y() + self.footer
    }

    /// The highlight behind a row, from the corner of the row.
    pub fn pill(&self) -> RectF {
        let (pad, gap) = ((PAD * self.scale).round(), (2. * self.scale).round());
        RectF::new(pad, gap, self.width - pad * 2., self.row - gap * 2.)
    }
}

/// Draws the parts of the launcher and returns where the text cursor goes.
/// The highlight, the cursor and the frame are shapes of the window.
#[allow(clippy::too_many_arguments)]
pub fn draw_launcher(
    dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine, cache: &RenderCache, pal: &M3DarkPalette,
    state: &LauncherState, icons: &HashMap<String, Option<SharedBitmap>>, loading: bool, layout: &LauncherLayout,
) -> Result<f32> {
    let _brushes = BrushScope::enter(dc);
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F::default()));
    }
    let dp = |v: f32| v * layout.scale;
    let w = layout.width;
    let mono = |text: &str, r: RectF, size: f32, color: Rgba, strong: bool, align| draw_text(
        dc, fonts, text, FAMILY_MONO, dp(size), if strong { FontEngine::weight_bold() } else { FontEngine::weight_normal() },
        align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, r, color, false,
    );
    const LEFT: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_LEADING;

    // Prompt and query.
    mono("❯", RectF::new(dp(24.), 0., dp(20.), dp(PROMPT_H)), 17., pal.primary, true, LEFT)?;
    let field = RectF::new(dp(50.), 0., w - dp(74.), dp(PROMPT_H));
    let mut cursor = field.x;
    if state.query.is_empty() {
        mono("Search apps or type a command", RectF { x: field.x + dp(8.), ..field }, 15., pal.on_surface_variant.with_alpha(0.65), false, LEFT)?;
    } else {
        // The end of a long query matters most.
        let width = |text: &str| -> Result<f32> {
            let format = fonts.create_format(FAMILY_MONO, dp(16.), FontEngine::weight_normal(), LEFT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false)?;
            let mut metrics = Default::default();
            unsafe { fonts.layout(&format, text, 1.0e5, field.h)?.GetMetrics(&mut metrics)? };
            Ok(metrics.widthIncludingTrailingWhitespace)
        };
        let mut shown = state.query.as_str();
        while width(shown)? > field.w - dp(10.) {
            let mut chars = shown.chars();
            chars.next();
            shown = chars.as_str();
        }
        mono(shown, field, 16., pal.on_surface, false, LEFT)?;
        cursor += width(shown)?;
    }
    fill_rr(dc, RectF::new(dp(16.), layout.prompt - 1., w - dp(32.), 1.), 0., pal.outline.with_alpha(0.3))?;

    if state.rows.is_empty() {
        let text = if loading { "Loading apps" } else { "Nothing found" };
        mono(text, RectF::new(0., layout.slot_y(1), w, layout.row), 13., pal.on_surface_variant, false, DWRITE_TEXT_ALIGNMENT_CENTER)?;
    }
    for slot in 0..ROW_SLOTS {
        let Some((index, row)) = state.slot(slot) else { continue };
        let pill = layout.pill();
        let r = RectF { y: layout.slot_y(slot) + pill.y, ..pill };
        let selected = index == state.selected;
        let icon = RectF::new(r.x + dp(18.), r.y + (r.h - dp(26.)) * 0.5, dp(26.), dp(26.));
        let ink = if selected { pal.on_surface } else { pal.on_surface.with_alpha(0.86) };
        let text = RectF::new(r.x + dp(58.), r.y, r.w - dp(150.), r.h);
        match row {
            LauncherRow::App(app) => {
                let drawn = icons.get(&app.path).and_then(Option::as_ref)
                    .is_some_and(|source| cache.icon(dc, source).and_then(|bitmap| draw_bitmap(dc, &bitmap, icon)).is_ok());
                if !drawn {
                    draw_icon(dc, fonts, "desktop_windows", dp(20.), icon, pal.on_surface_variant)?;
                }
                mono(&app.name, text, 14., ink, selected, LEFT)?;
            }
            LauncherRow::Run(command) => {
                mono(">_", icon, 14., pal.tertiary, true, DWRITE_TEXT_ALIGNMENT_CENTER)?;
                mono(&format!("Run {command}"), text, 14., ink, selected, LEFT)?;
            }
        }
        if selected {
            mono("Enter", RectF::new(r.right() - dp(84.), r.y, dp(70.), r.h), 11., pal.primary, false, windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        }
    }
    let apps = state.rows.iter().filter(|row| matches!(row, LauncherRow::App(_))).count();
    let position = if state.rows.is_empty() { String::new() } else { format!("{}/{}", state.selected + 1, state.rows.len()) };
    let foot = RectF::new(dp(24.), layout.footer_y(), w - dp(48.), layout.footer - dp(2.));
    mono(&format!("{apps} apps   ↑↓ select   Esc close"), foot, 10.5, pal.on_surface_variant.with_alpha(0.7), false, LEFT)?;
    mono(&position, foot, 10.5, pal.on_surface_variant.with_alpha(0.7), false, windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING)?;
    Ok((cursor + dp(1.5)).round())
}
