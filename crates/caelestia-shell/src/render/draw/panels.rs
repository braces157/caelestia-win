//! Attached panels share logical coordinates, type sizes and hit geometry.
//! The composition layer owns the outer silhouette. Draw only its contents here.
use super::*;
use windows::Win32::Graphics::DirectWrite::{DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_TRAILING};

use windows::Win32::Graphics::Direct2D::{
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, ID2D1LinearGradientBrush,
};

fn gradient(
    dc: &ID2D1DeviceContext, cache: &RenderCache, a: Vector2, b: Vector2, from: Rgba, to: Rgba,
) -> Result<ID2D1LinearGradientBrush> {
    let ramp = cache.ramp(dc, &[
        D2D1_GRADIENT_STOP { position: 0., color: col(from) },
        D2D1_GRADIENT_STOP { position: 1., color: col(to) },
    ])?;
    unsafe {
        dc.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: a, endPoint: b }, None, &ramp,
        )
    }
}

mod devices;
mod tasks;
mod notifications;
mod performance;
mod settings_page;
mod weather;
pub use devices::{bluetooth_rows, wifi_rows};
pub use notifications::{draw_notifications_panel, notification_max_scroll, notification_panel_height};
pub(super) use performance::draw_performance;
pub(super) use settings_page::draw_settings;
pub(super) use weather::{draw_weather, draw_weather_tile};

const TRAY_COLUMNS: usize = 6;
const TRAY_CELL: f32 = 30.;
const TRAY_PAD: f32 = 12.;
const TRAY_TOP: f32 = 30.;
const TRAY_ICON: f32 = 16.;

/// Output devices listed in the volume popup.
const OUTPUT_ROWS: usize = 6;
const OUTPUT_ROW: f32 = 42.;
/// The "App volumes" row, and each app below it when open.
const APPS_HEADER: f32 = 46.;
const APP_ROW: f32 = 46.;
const APP_ROWS: usize = 8;

/// Keyboard layouts listed in the layout picker popup.
const LAYOUT_ROWS: usize = 6;
const LAYOUT_ROW: f32 = 46.;
const LAYOUT_ROW_H: f32 = 42.;
const LAYOUT_LIST_TOP: f32 = 98.;
const LAYOUT_BOTTOM_GAP: f32 = 10.;
const LAYOUT_SETTINGS_BLOCK: f32 = 55.;

/// What decides a popout's height.
#[derive(Clone, Copy, Default)]
pub struct PopoutContent {
    pub tray_icons: usize,
    pub preview_aspect: Option<f32>,
    pub audio_outputs: usize,
    /// Rows in the list of app volumes, when open.
    pub audio_apps: usize,
    pub wifi_switch: bool,
    /// Rows in the Wi-Fi popup's network list.
    pub wifi_rows: usize,
    /// Rows in the Bluetooth popup's device list.
    pub bluetooth_rows: usize,
    /// Rows in the keyboard layout popup's list.
    pub keyboard_layouts: usize,
    /// Logical height of the notifications popout when anchored to the bar.
    pub notification_height: f32,
    /// Rows in the app button popup.
    pub task_rows: usize,
    pub task_preview: bool,
    /// Whether that popup belongs to one app and so has actions.
    pub task_actions: bool,
}

fn outputs_height(rows: usize) -> f32 {
    if rows > 0 { 23. + rows as f32 * OUTPUT_ROW } else { 0. }
}

/// Rows the list of app volumes takes. An open list without apps says so in one.
pub fn audio_app_rows(audio: &AudioState) -> usize {
    audio.apps.as_ref().map_or(0, |apps| apps.len().clamp(1, APP_ROWS))
}

/// Scrolls the list of app volumes, or with 0 keeps it in range. Returns whether it moved.
pub fn scroll_audio_apps(audio: &mut AudioState, by: isize) -> bool {
    let last = audio.apps.as_ref().map_or(0, |apps| apps.len().saturating_sub(APP_ROWS));
    let first = audio.apps_first.saturating_add_signed(by).min(last);
    std::mem::replace(&mut audio.apps_first, first) != first
}

pub fn popout_size(kind: PopoutKind, content: PopoutContent) -> (f32, f32) {
    match kind {
        PopoutKind::ActiveWindow => match content.preview_aspect {
            Some(ratio) => {
                let width = (ratio * 292.).clamp(228., 392.);
                (width + 32., 84. + (width / ratio).clamp(112., 292.))
            }
            None => (268., 78.),
        },
        PopoutKind::Audio => {
            let rows = content.audio_outputs.min(OUTPUT_ROWS);
            (334., 202. + outputs_height(rows) + APPS_HEADER + content.audio_apps.min(APP_ROWS) as f32 * APP_ROW)
        }
        PopoutKind::Network => (308., devices::network_height(content)),
        PopoutKind::Bluetooth => (308., devices::bluetooth_height(content)),
        PopoutKind::Battery => (324., 206.),
        PopoutKind::KeyboardLayout => {
            let rows = content.keyboard_layouts.clamp(1, LAYOUT_ROWS);
            let list_h = rows as f32 * LAYOUT_ROW - (LAYOUT_ROW - LAYOUT_ROW_H);
            (328., LAYOUT_LIST_TOP + list_h + LAYOUT_BOTTOM_GAP + LAYOUT_SETTINGS_BLOCK)
        }
        PopoutKind::TrayOverflow => (
            TRAY_PAD * 2. + TRAY_COLUMNS as f32 * TRAY_CELL,
            TRAY_TOP + content.tray_icons.div_ceil(TRAY_COLUMNS).max(1) as f32 * TRAY_CELL + TRAY_PAD,
        ),
        PopoutKind::Notifications => (380., content.notification_height.max(150.)),
        PopoutKind::Tasks => tasks::size(content.task_rows, content.task_preview, content.task_actions),
        PopoutKind::Calendar => (344., 404.),
        PopoutKind::None => (0., 0.),
    }
}

fn start(dc: &ID2D1DeviceContext, offset: POINT) {
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F::default()));
    }
}

#[derive(Clone, Copy, Default)]
pub struct Hover {
    pub index: Option<usize>,
    pub strength: f32,
}

impl Hover {
    fn at(self, index: usize) -> f32 {
        if self.index == Some(index) { self.strength } else { 0. }
    }
}

/// The palette for popups. Their cards sit on the glass, so they let it through
/// by `layer_opacity`, like the pills on the bar.
fn layered(snap: &RenderSnapshot<'_>) -> M3DarkPalette {
    let a = &snap.config.appearance;
    let layer = |base| snap.palette.layer_surface(base, a.surface_opacity, a.layer_opacity, snap.wall_luminance);
    M3DarkPalette {
        surface_container: layer(snap.palette.surface_container),
        surface_container_high: layer(snap.palette.surface_container_high),
        ..snap.palette.clone()
    }
}

struct Panel<'a> {
    dc: &'a ID2D1DeviceContext,
    fonts: &'a FontEngine,
    p: &'a M3DarkPalette,
    bounds: RectF,
    scale: f32,
}

fn r(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF::new(x, y, w, h)
}

pub(super) use super::mix_rgba as mix;

pub(super) fn draw_scrollbar(
    dc: &ID2D1DeviceContext, track: RectF, thumb_frac: f32, scroll_frac: f32, min_thumb: f32, p: &M3DarkPalette,
) -> Result<()> {
    let rad = track.w * 0.5;
    let thumb_h = (track.h * thumb_frac.clamp(0.14, 1.0)).clamp(min_thumb.min(track.h), track.h);
    let thumb = r(track.x, track.y + (track.h - thumb_h) * scroll_frac.clamp(0.0, 1.0), track.w, thumb_h);
    let (track_br, thumb_br) = (brush(dc, p.surface_container_highest.with_alpha(0.45))?, brush(dc, p.outline.with_alpha(0.65))?);
    unsafe {
        dc.FillRoundedRectangle(&rrect(track, rad), &track_br);
        dc.FillRoundedRectangle(&rrect(thumb, rad), &thumb_br);
    }
    Ok(())
}

pub(super) fn fill_and_stroke_rounded(
    dc: &ID2D1DeviceContext, b: RectF, radius: f32, fill: Rgba, stroke: Option<Rgba>, stroke_w: f32,
) -> Result<()> {
    let (rr, bg) = (rrect(b, radius), brush(dc, fill)?);
    unsafe {
        dc.FillRoundedRectangle(&rr, &bg);
        if let Some(sc) = stroke {
            dc.DrawRoundedRectangle(&rr, &brush(dc, sc)?, stroke_w, None);
        }
    }
    Ok(())
}

/// Picks a symbol from the Windows `EndpointFormFactor`.
fn output_icon(form: u32) -> &'static str {
    match form { 3 => "headphones", 5 => "headset_mic", 9 => "tv", _ => "speaker" }
}

impl<'a> Panel<'a> {
    fn new(dc: &'a ID2D1DeviceContext, fonts: &'a FontEngine, p: &'a M3DarkPalette, bounds: RectF, scale: f32) -> Self {
        Self { dc, fonts, p, bounds, scale }
    }
    fn width(&self) -> f32 { self.bounds.w / self.scale }
    fn height(&self) -> f32 { self.bounds.h / self.scale }
    fn px(&self, b: RectF) -> RectF {
        let s = self.scale;
        r(self.bounds.x + b.x * s, self.bounds.y + b.y * s, b.w * s, b.h * s)
    }
    fn fill(&self, b: RectF, radius: f32, color: Rgba) -> Result<()> {
        if b.w <= 0. || b.h <= 0. { return Ok(()); }
        let br = brush(self.dc, color)?;
        unsafe { self.dc.FillRoundedRectangle(&rrect(self.px(b), radius.min(b.w.min(b.h) * 0.5) * self.scale), &br) }
        Ok(())
    }
    fn stroke_rounded(&self, b: RectF, radius: f32, color: Rgba) -> Result<()> {
        if b.w <= 0. || b.h <= 0. { return Ok(()); }
        let br = brush(self.dc, color)?;
        let rad = radius.min(b.w.min(b.h) * 0.5) * self.scale;
        unsafe { self.dc.DrawRoundedRectangle(&rrect(self.px(b), rad), &br, (1.0 * self.scale).max(1.0), None); }
        Ok(())
    }
    fn row_bg(&self, row: RectF, selected: bool, hot: f32) -> Result<()> {
        if selected { self.fill(row, 14., self.p.primary.with_alpha(0.14))?; }
        if hot > 0. { self.fill(row, 14., self.p.primary.with_alpha(0.12 * hot))?; }
        Ok(())
    }
    fn dismiss_btn(
        &self, rect: RectF, icon_size: f32, hover: Hover, idle_color: Rgba,
        action: PanelClickAction, hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let hot = hover.at(hits.len());
        if hot > 0. { self.fill(rect, rect.h * 0.5, self.p.primary.with_alpha(0.18 * hot))?; }
        self.icon(rect, "close", icon_size, if hot > 0. { self.p.on_surface } else { idle_color })?;
        hits.push(PanelHitRegion { rect: self.px(rect), action });
        Ok(())
    }
    fn line(&self, x: f32, y: f32, w: f32) -> Result<()> {
        self.fill(r(x, y, w, 1. / self.scale), 0., self.p.outline.with_alpha(0.25))
    }
    fn text(
        &self, b: RectF, txt: &str, size: f32, color: Rgba, align: DWRITE_TEXT_ALIGNMENT, strong: bool,
    ) -> Result<()> {
        let weight = if strong { FontEngine::weight_semibold() } else { FontEngine::weight_normal() };
        draw_text(self.dc, self.fonts, txt, FAMILY_SANS, size * self.scale, weight, align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, self.px(b), color, false)
    }
    fn text_width(&self, text: &str, size: f32) -> Result<f32> { self.text_width_with(text, size, false) }
    fn text_width_with(&self, text: &str, size: f32, strong: bool) -> Result<f32> {
        let weight = if strong { FontEngine::weight_semibold() } else { FontEngine::weight_normal() };
        let fmt = self.fonts.create_format(FAMILY_SANS, size * self.scale, weight, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false)?;
        let layout = self.fonts.layout(&fmt, text, self.bounds.w, self.bounds.h)?;
        let mut metrics = Default::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok(metrics.width / self.scale)
    }
    fn title(&self, b: RectF, txt: &str) -> Result<()> {
        self.text(b, txt, 15., self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)
    }
    fn sub(&self, b: RectF, txt: &str) -> Result<()> {
        self.text(b, txt, 12.5, self.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, false)
    }
    fn glyph(&self, family: PCWSTR, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        draw_text(self.dc, self.fonts, glyph, family, size * self.scale, FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, self.px(b), color, false)
    }
    fn symbol(&self, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        self.glyph(crate::render::fonts::FAMILY_OUTLINED, b, glyph, size, color)
    }
    fn icon(&self, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        self.glyph(FAMILY_ICONS, b, glyph, size, color)
    }
    fn settings(&self, label: &str, uri: &'static str, hover: Hover, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
        let (w, y) = (self.width(), self.height() - 55.);
        let b = r(14., y, w - 28., 40.);
        let active = hover.at(hits.len());
        self.fill(b, 13., self.p.surface_container_high)?;
        self.fill(b, 13., self.p.primary.with_alpha(active * 0.16))?;
        let tint = self.p.primary;
        self.icon(r(26., y, 20., 40.), "settings", 17., tint)?;
        self.text(r(56., y, w - 110., 40.), label, 13., tint, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        self.icon(r(w - 48. + active * 1.5, y - active * 1.5, 24., 40.), "arrow_outward", 16., tint)?;
        hits.push(PanelHitRegion { rect: self.px(b), action: PanelClickAction::OpenSettings(uri) });
        Ok(())
    }
    fn summary(&self, glyph: &str, title: &str, detail: &str, active: bool) -> Result<()> {
        self.summary_inset(glyph, title, detail, active, 20.)
    }
    fn summary_inset(&self, glyph: &str, title: &str, detail: &str, active: bool, right_inset: f32) -> Result<()> {
        let circle = r(20., 17., 44., 44.);
        let p = self.p;
        self.fill(circle, 22., if active { p.primary_container } else { p.surface_container_high })?;
        self.icon(circle, glyph, 23., if active { p.on_primary_container } else { p.on_surface_variant })?;
        let text_w = (self.width() - 78. - right_inset).max(0.);
        self.title(r(78., 16., text_w, 23.), title)?;
        self.sub(r(78., 39., text_w, 20.), detail)
    }
    fn slider(
        &self,
        y: f32,
        mic: bool,
        audio: &AudioState,
        hover: Hover,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        use PanelClickAction::*;
        let p = self.p;
        let (name, level, muted, glyph, toggle, set) = if mic {
            (
                "Microphone",
                audio.mic_volume,
                audio.mic_muted,
                if audio.mic_muted { "mic_off" } else { "mic" },
                MicToggleMute,
                MicSetVolume,
            )
        } else {
            (
                "Volume",
                audio.volume,
                audio.muted,
                volume_icon(audio.volume, audio.muted),
                AudioToggleMute,
                AudioSetVolume,
            )
        };
        let level = level.clamp(0., 1.);
        let color = if muted {
            p.error
        } else if mic {
            p.tertiary
        } else {
            p.primary
        };
        let button = r(18., y + 5., 42., 42.);
        self.fill(button, 21., color.with_alpha(0.13 + 0.13 * hover.at(hits.len())))?;
        self.icon(button, glyph, 21., color)?;
        hits.push(PanelHitRegion { rect: self.px(button), action: toggle });
        let x = 76.;
        let span = self.width() - x - 25.;
        self.text(r(x, y, span - 55., 22.), name, 14., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        let pct = stack_fmt!(8, "{:.0}%", level * 100.);
        let number = if muted { "Muted" } else { pct.as_str() };
        self.text(r(x + span - 60., y, 65., 22.), number, 13., color, DWRITE_TEXT_ALIGNMENT_TRAILING, true)?;
        let track_y = y + 37.;
        let handle = x + span * level;
        let rad = 6. + 2. * hover.at(hits.len());
        self.fill(r(x, track_y - 3., span, 6.), 3., p.surface_container_highest)?;
        self.fill(r(x, track_y - 3., span * level, 6.), 3., if muted { p.outline } else { color })?;
        self.fill(r(handle - rad - 2., track_y - rad - 2., 2. * rad + 4., 2. * rad + 4.), 14., p.surface)?;
        self.fill(r(handle - rad, track_y - rad, 2. * rad, 2. * rad), rad, color)?;
        hits.push(PanelHitRegion { rect: self.px(r(x, track_y - 14., span, 28.)), action: set });
        Ok(())
    }
    /// A pill switch. `on` is the knob's animated position, 0 to 1.
    fn switch(&self, b: RectF, on: f32, hot: f32) -> Result<()> {
        let p = self.p;
        let on = on.clamp(0., 1.);
        self.fill(b, b.h * 0.5, mix(p.surface_container_highest, p.primary, on))?;
        let (cx, cy) = (b.x + b.h * 0.5 + (b.w - b.h) * on, b.y + b.h * 0.5);
        self.fill(r(cx - 14., cy - 14., 28., 28.), 14., p.primary.with_alpha(0.16 * hot))?;
        let radius = 6. + 3. * on;
        let knob = mix(p.outline, p.on_primary, on);
        self.fill(r(cx - radius, cy - radius, 2. * radius, 2. * radius), radius, knob)
    }
    fn app_volumes(
        &self, y: f32, cache: &RenderCache, audio: &AudioState, hover: Hover, hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let (p, w) = (self.p, self.width());
        let open = audio.apps.is_some();
        let row = r(14., y + 2., w - 28., 38.);
        self.fill(row, 13., p.surface_container_high.with_alpha(if open { 1. } else { 0.55 }))?;
        self.fill(row, 13., p.primary.with_alpha(0.16 * hover.at(hits.len())))?;
        self.icon(r(row.x + 12., row.y, 20., row.h), "tune", 17., p.primary)?;
        self.text(r(row.x + 42., row.y, row.w - 170., row.h), "App volumes", 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        self.icon(r(row.right() - 34., row.y, 24., row.h), if open { "expand_less" } else { "expand_more" }, 18., p.on_surface_variant)?;
        hits.push(PanelHitRegion { rect: self.px(row), action: PanelClickAction::AudioApps });
        let Some(apps) = &audio.apps else { return Ok(()) };
        let top = y + APPS_HEADER;
        if apps.is_empty() {
            return self.text(r(20., top, w - 40., APP_ROW - 6.), "No app is using sound", 12.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false);
        }
        // With more apps than fit, those that play come first and the wheel reaches the rest.
        let mut shown: Vec<&AudioApp> = apps.iter().collect();
        if shown.len() > APP_ROWS {
            shown.sort_by_key(|app| !app.playing);
            let range = stack_fmt!(24, "{}-{} of {}", audio.apps_first + 1, (audio.apps_first + APP_ROWS).min(apps.len()), apps.len());
            self.text(r(row.right() - 124., row.y, 84., row.h), range.as_str(), 11.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_TRAILING, false)?;
        }
        for (i, app) in shown.into_iter().skip(audio.apps_first).take(APP_ROWS).enumerate() {
            let y = top + i as f32 * APP_ROW;
            let tint = if app.muted { p.error } else if app.playing { p.primary } else { p.on_surface_variant };
            let button = r(18., y + 4., 36., 36.);
            let hot = hover.at(hits.len());
            self.fill(button, 18., tint.with_alpha(0.10 + 0.14 * hot))?;
            let icon = self.px(r(25., y + 11., 22., 22.));
            let drawn = !app.muted && app.icon.as_ref().is_some_and(|source| {
                cache.icon(self.dc, source).and_then(|bitmap| draw_bitmap(self.dc, &bitmap, icon)).is_ok()
            });
            if !drawn {
                self.icon(button, if app.muted { "volume_off" } else { "volume_up" }, 17., tint)?;
            }
            hits.push(PanelHitRegion { rect: self.px(button), action: PanelClickAction::AppToggleMute(app.key.clone()) });

            let (x, span) = (66., w - 66. - 25.);
            let level = app.volume.clamp(0., 1.);
            let ink = if app.playing { p.on_surface } else { p.on_surface_variant };
            self.text(r(x, y + 4., span - 50., 18.), &app.name, 12.5, ink, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            let pct = stack_fmt!(8, "{:.0}%", level * 100.);
            self.text(r(x + span - 55., y + 4., 60., 18.), if app.muted { "Muted" } else { pct.as_str() }, 11.5, tint, DWRITE_TEXT_ALIGNMENT_TRAILING, true)?;
            let track = y + 31.;
            let rad = 5. + 1.8 * hover.at(hits.len());
            let knob = x + span * level;
            self.fill(r(x, track - 2.5, span, 5.), 2.5, p.surface_container_highest)?;
            self.fill(r(x, track - 2.5, span * level, 5.), 2.5, if app.muted { p.outline } else { tint })?;
            self.fill(r(knob - rad - 1.5, track - rad - 1.5, 2. * rad + 3., 2. * rad + 3.), 12., p.surface)?;
            self.fill(r(knob - rad, track - rad, 2. * rad, 2. * rad), rad, tint)?;
            hits.push(PanelHitRegion { rect: self.px(r(x, track - 9., span, 20.)), action: PanelClickAction::AppSetVolume(app.key.clone()) });
        }
        Ok(())
    }
    fn outputs(
        &self,
        y: f32,
        outputs: &[AudioOutput],
        hover: Hover,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        if outputs.is_empty() {
            return Ok(());
        }
        let (p, w) = (self.p, self.width());
        self.line(18., y, w - 36.)?;
        self.text(r(20., y + 6., w - 40., 18.), "Output", 12., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        // Keep the device in use visible when there are more than fit.
        let mut shown: [Option<&AudioOutput>; OUTPUT_ROWS] = [None; OUTPUT_ROWS];
        let count = outputs.len().min(OUTPUT_ROWS);
        for (slot, out) in shown.iter_mut().zip(outputs.iter().take(count)) {
            *slot = Some(out);
        }
        if let Some(active) = outputs.iter().skip(OUTPUT_ROWS).find(|o| o.active) {
            shown[OUTPUT_ROWS - 1] = Some(active);
        }
        for (i, output) in shown.into_iter().flatten().enumerate() {
            let row = r(14., y + 27. + i as f32 * OUTPUT_ROW, w - 28., OUTPUT_ROW - 2.);
            self.row_bg(row, output.active, hover.at(hits.len()))?;
            let tint = if output.active { p.primary } else { p.on_surface_variant };
            self.icon(r(row.x + 10., row.y, 24., row.h), output_icon(output.form), 19., tint)?;
            let (x, width) = (row.x + 44., row.w - 80.);
            if output.detail.is_empty() {
                self.text(r(x, row.y, width, row.h), &output.name, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            } else {
                self.text(r(x, row.y + 4., width, 18.), &output.name, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
                self.text(r(x, row.y + 21., width, 16.), &output.detail, 11., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
            }
            if output.active {
                self.icon(r(row.right() - 32., row.y, 22., row.h), "check", 17., p.primary)?;
            }
            hits.push(PanelHitRegion { rect: self.px(row), action: PanelClickAction::AudioOutput(output.id.clone()) });
        }
        Ok(())
    }
}

pub(super) fn media_slider(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    Panel::new(dc, fonts, snap.palette, bounds, scale).slider(4., false, snap.audio, hover, hits)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_popout_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    kind: PopoutKind,
    w: f32,
    h: f32,
    scale: f32,
    hover_tray: Option<usize>,
    switch: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = &layered(snap);
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    match kind {
        PopoutKind::ActiveWindow => {
            let focused = snap.motionwm.focused_window.as_ref();
            let preview = snap
                .active_preview
                .filter(|a| Some(a.hwnd) == focused.map(|f| f.handle) && a.width > 0 && a.height > 0);
            let app = focused.map_or("Desktop", |f| f.process_name.trim_end_matches(".exe"));
            let title = focused.map_or("", |f| f.title.trim());
            let icon = r(20., 16., 38., 38.);
            if !draw_active_icon(dc, cache, snap, ui.px(icon)) {
                ui.fill(icon, 13., p.primary.with_alpha(0.14))?;
                let glyph = focused.map_or("desktop_windows", |f| {
                    window_category_icon(&f.process_name, &f.title, &f.class_name)
                });
                ui.icon(icon, glyph, 21., p.primary)?;
            }
            if title.is_empty() || title.eq_ignore_ascii_case(app) {
                ui.title(r(72., 14., w - 90., if h < 85. { 48. } else { 42. }), app)?;
            } else {
                ui.text(r(72., 13., w - 90., 19.), app, 12., p.primary, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
                ui.title(r(72., 32., w - 90., 23.), title)?;
            }
            if h > 90. {
                let area = r(16., 68., w - 32., h - 84.);
                if let Some(a) = preview {
                    let factor = (area.w / a.width as f32).min(area.h / a.height as f32);
                    let (pw, ph) = (a.width as f32 * factor, a.height as f32 * factor);
                    let dst = ui.px(r((w - pw) * 0.5, area.y + (area.h - ph) * 0.5, pw, ph));
                    let radius = 14. * scale;
                    draw_rounded_bgra_bitmap(dc, a.width, a.height, &a.bgra, dst, radius)?;
                    let rim = brush(dc, p.on_surface.with_alpha(0.12))?;
                    unsafe { dc.DrawRoundedRectangle(&rrect(dst, radius), &rim, 1., None) };
                } else {
                    ui.fill(area, 14., p.surface_container)?;
                    ui.icon(area, "desktop_windows", 32., p.outline)?;
                }
            }
        }
        PopoutKind::Audio => {
            ui.slider(15., false, snap.audio, hover, hits)?;
            ui.line(76., 73., w - 98.)?;
            ui.slider(82., true, snap.audio, hover, hits)?;
            ui.outputs(137., &snap.audio.outputs, hover, hits)?;
            ui.app_volumes(141. + outputs_height(snap.audio.outputs.len().min(OUTPUT_ROWS)), cache, snap.audio, hover, hits)?;
            ui.settings("Sound settings", "ms-settings:sound", hover, hits)?;
        }
        PopoutKind::Network => devices::network(&ui, snap, switch, hover, hits)?,
        PopoutKind::Bluetooth => devices::bluetooth(&ui, snap, switch, hover, hits)?,
        PopoutKind::Battery => {
            let b = snap.battery;
            let status = if b.charging {
                "Charging"
            } else if b.plugged_in {
                "Plugged in"
            } else {
                "On battery"
            };
            ui.summary(battery_icon(b), &format!("Battery   {}%", b.percent), status, true)?;
            let bw = (w - 44.) / 3.;
            for (i, (glyph, label)) in
                [("eco", "Saver"), ("balance", "Balanced"), ("bolt", "Performance")].into_iter().enumerate()
            {
                let tile = r(14. + i as f32 * (bw + 8.), 77., bw, 62.);
                let (fill, icon, text) = if b.mode == Some(i as u8) {
                    (p.primary_container, p.on_primary_container, p.on_primary_container)
                } else {
                    (p.surface_container, p.primary, p.on_surface)
                };
                ui.fill(tile, 15., fill)?;
                ui.fill(tile, 15., p.primary.with_alpha(0.16 * hover.at(hits.len())))?;
                ui.icon(r(tile.x, 84., bw, 24.), glyph, 20., icon)?;
                ui.text(r(tile.x, 110., bw, 20.), label, 12., text, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
                hits.push(PanelHitRegion { rect: ui.px(tile), action: PanelClickAction::PowerProfile(i as u8) });
            }
            ui.settings("Power settings", "ms-settings:powersleep", hover, hits)?;
        }
        PopoutKind::KeyboardLayout => {
            let kb = snap.keyboard_layout;
            let active_lang = if kb.language_name.is_empty() {
                "Keyboard layout"
            } else {
                kb.language_name.as_str()
            };
            let active_sub = if !kb.layout_name.is_empty() && kb.layout_name != active_lang {
                format!("{}  ·  Win + Space", kb.layout_name)
            } else {
                "Win + Space".into()
            };
            let badge_inset = if !kb.short_label.is_empty() {
                let pill_w = (ui.text_width_with(&kb.short_label, 11.5, true)? + 18.).clamp(38., 64.);
                let pill = r(w - 18. - pill_w, 26., pill_w, 26.);
                ui.fill(pill, 13., p.primary_container)?;
                ui.text(pill, &kb.short_label, 11.5, p.on_primary_container, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
                pill_w + 28.
            } else {
                20.
            };
            ui.summary_inset("language", active_lang, &active_sub, true, badge_inset)?;

            ui.line(18., 70., w - 36.)?;
            ui.text(
                r(20., 76., w - 40., 18.),
                "Input languages",
                12.,
                p.on_surface_variant,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
            )?;

            let settings_y = h - LAYOUT_SETTINGS_BLOCK;
            if kb.layouts.is_empty() {
                ui.text(
                    r(18., LAYOUT_LIST_TOP, w - 36., LAYOUT_ROW_H),
                    "No additional keyboard layouts",
                    12.5,
                    p.on_surface_variant,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                )?;
            } else {
                for (i, entry) in kb.layouts.iter().take(LAYOUT_ROWS).enumerate() {
                    let y = LAYOUT_LIST_TOP + i as f32 * LAYOUT_ROW;
                    if y + LAYOUT_ROW_H > settings_y {
                        break;
                    }
                    let row = r(14., y, w - 28., LAYOUT_ROW_H);
                    let hot = hover.at(hits.len());
                    let is_active = entry.hkl == kb.active_hkl;
                    ui.row_bg(row, is_active, hot)?;

                    let badge = r(row.x + 10., row.y + (row.h - 26.) * 0.5, 34., 26.);
                    let (badge_fill, badge_fg) = if is_active {
                        (p.primary, p.on_primary)
                    } else {
                        (p.surface_container_high, p.on_surface_variant)
                    };
                    ui.fill(badge, 8., badge_fill)?;
                    ui.text(badge, &entry.short_label, 11., badge_fg, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;

                    let text_x = row.x + 54.;
                    let right_edge = if is_active { row.right() - 36. } else { row.right() - 12. };
                    let text_w = (right_edge - text_x).max(0.);
                    let name_color = if is_active { p.on_primary_container } else { p.on_surface };
                    let sub_color = if is_active {
                        p.on_primary_container.with_alpha(0.78)
                    } else {
                        p.on_surface_variant
                    };
                    let sub = if !entry.layout_name.is_empty() && entry.layout_name != entry.language_name {
                        entry.layout_name.as_str()
                    } else {
                        entry.locale_tag.as_str()
                    };
                    if sub.is_empty() {
                        ui.text(r(text_x, row.y, text_w, row.h), &entry.language_name, 12.5, name_color, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
                    } else {
                        ui.text(r(text_x, row.y + 4., text_w, 18.), &entry.language_name, 12.5, name_color, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
                        ui.text(r(text_x, row.y + 22., text_w, 16.), sub, 10.5, sub_color, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
                    }

                    if is_active {
                        ui.icon(r(row.right() - 32., row.y, 22., row.h), "check", 17., p.primary)?;
                    }
                    hits.push(PanelHitRegion {
                        rect: ui.px(row),
                        action: PanelClickAction::SelectKeyboardLayout(entry.hkl),
                    });
                }
            }

            ui.settings("Language settings", "ms-settings:regionlanguage", hover, hits)?;
        }
        PopoutKind::TrayOverflow => {
            let mut tip = String::new();
            if let Some(raw) = hover_tray.and_then(|i| snap.tray_icons.get(i)).map(|i| i.tooltip.as_str()) {
                for word in raw.split_whitespace() {
                    if !tip.is_empty() {
                        tip.push(' ');
                    }
                    tip.push_str(word);
                }
            }
            ui.text(
                r(16., 7., w - 32., 20.),
                if tip.is_empty() { "System tray" } else { &tip },
                12.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true,
            )?;
            let inset = (TRAY_CELL - TRAY_ICON) * 0.5;
            for (i, entry) in snap.tray_icons.iter().enumerate() {
                let x = TRAY_PAD + (i % TRAY_COLUMNS) as f32 * TRAY_CELL;
                let y = TRAY_TOP + (i / TRAY_COLUMNS) as f32 * TRAY_CELL;
                let tile = r(x, y, TRAY_CELL, TRAY_CELL);
                if hover.index == Some(i) {
                    ui.fill(tile, 9., p.primary.with_alpha(0.18 * hover.at(i)))?;
                }
                if let Some(source) = &entry.icon_bgra {
                    let dst = ui.px(r(x + inset, y + inset, TRAY_ICON, TRAY_ICON));
                    draw_bitmap(dc, &cache.icon(dc, source)?, dst)?;
                }
                hits.push(PanelHitRegion { rect: ui.px(tile), action: PanelClickAction::TrayClick(i) });
            }
        }
        PopoutKind::Tasks => tasks::draw(&ui, cache, snap, hover, hits)?,
        PopoutKind::Calendar | PopoutKind::Notifications | PopoutKind::None => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn draw_session_panel(
    dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine, snap: &RenderSnapshot<'_>,
    w: f32, h: f32, scale: f32, switch: f32, hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = &layered(snap);
    // The tight layout below with its rows at their smallest. With less height everything shrinks.
    const MIN_HEIGHT: f32 = 234.;
    let scale = scale.min(h.max(1.) / MIN_HEIGHT);
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    let compact = h < 410.;
    let tight = h < 340.;

    let (title_y, title_h, awake_y, awake_h, sw_y, div1_y, bar_lbl_y, bar_y, bar_h, div2_gap, lbl_gap, list_gap, bottom_pad) = if tight {
        (8., 20., 32., 32., 37., 69., 73., 86., 34., 5., 4., 13., 6.)
    } else if compact {
        (15., 26., 46., 42., 56., 96., 102., 118., 44., 9., 5., 16., 10.)
    } else {
        (15., 26., 46., 42., 56., 96., 102., 118., 52., 9., 5., 16., 10.)
    };

    ui.title(r(24., title_y, w - 48., title_h), "Session")?;
    let awake = r(12., awake_y, w - 24., awake_h);
    let hot = hover.at(hits.len());
    ui.fill(awake, if tight { 11. } else { 14. }, p.surface_container)?;
    ui.fill(awake, if tight { 11. } else { 14. }, p.primary.with_alpha(0.14 * hot))?;
    ui.icon(r(24., awake.y, 26., awake.h), "coffee", if tight { 17. } else { 20. }, p.primary)?;
    ui.text(r(58., awake.y, w - 122., awake.h), "Keep awake", if tight { 12. } else { 13. }, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    ui.switch(r(w - 62., sw_y, 40., 22.), switch, hot)?;
    hits.push(PanelHitRegion { rect: ui.px(awake), action: PanelClickAction::KeepAwake });

    ui.line(24., div1_y, w - 48.)?;
    ui.text(r(16., bar_lbl_y, w - 32., if tight { 12. } else { 14. }), "CAELESTIA BAR", if tight { 8.5 } else { 9.5 }, p.on_surface_variant.with_alpha(0.78), DWRITE_TEXT_ALIGNMENT_LEADING, true)?;

    let bar_actions = [
        ("visibility_off", "Hide bar", PanelClickAction::ToggleBar, false),
        ("refresh", "Restart", PanelClickAction::RestartShell, false),
        ("close", "Exit", PanelClickAction::ExitShell, true),
    ];
    let gap = 6.;
    let tile_w = (w - 24. - gap * 2.) / 3.;
    for (i, (icon, label, action, is_exit)) in bar_actions.into_iter().enumerate() {
        let tx = 12. + i as f32 * (tile_w + gap);
        let tile = r(tx, bar_y, tile_w, bar_h);
        let accent = if is_exit { p.error } else { p.primary };
        let base_bg = if is_exit { p.error.with_alpha(0.08) } else { p.surface_container };
        ui.fill(tile, if tight { 10. } else { 12. }, base_bg)?;
        ui.fill(tile, if tight { 10. } else { 12. }, accent.with_alpha(0.16 * hover.at(hits.len())))?;
        let (icon_y, icon_h, icon_sz, lbl_y, lbl_h, lbl_sz) = if tight {
            (bar_y + 2., 15., 14., bar_y + 18., 14., 9.0)
        } else if compact {
            (bar_y + 4., 18., 17., bar_y + 23., 17., 10.0)
        } else {
            (bar_y + 7., 20., 18., bar_y + 28., 18., 10.5)
        };
        ui.icon(r(tx, icon_y, tile_w, icon_h), icon, icon_sz, accent)?;
        ui.text(r(tx + 2., lbl_y, tile_w - 4., lbl_h), label, lbl_sz, if is_exit { p.error } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        hits.push(PanelHitRegion { rect: ui.px(tile), action });
    }

    let pc_div_y = bar_y + bar_h + div2_gap;
    ui.line(24., pc_div_y, w - 48.)?;
    let pc_label_y = pc_div_y + lbl_gap;
    ui.text(r(16., pc_label_y, w - 32., if tight { 12. } else { 14. }), "WINDOWS", if tight { 8.5 } else { 9.5 }, p.on_surface_variant.with_alpha(0.78), DWRITE_TEXT_ALIGNMENT_LEADING, true)?;

    let items = [
        ("lock", "Lock", "lock"),
        ("bedtime", "Sleep", "sleep"),
        ("logout", "Sign out", "logout"),
        ("restart_alt", "Restart PC", "reboot"),
        ("power_settings_new", "Shut down", "shutdown"),
    ];
    let list_top = pc_label_y + list_gap;
    let sep_gap = if tight { 6. } else if compact { 10. } else { 14. };
    let row = ((h - list_top - bottom_pad - sep_gap) / 5.).max(16.);
    let (row_rad, row_icon_sz, row_font_sz) = if tight {
        (9., 16., 11.5)
    } else if compact {
        (14., 19., 13.)
    } else {
        (14., 21., 14.)
    };
    for (i, (icon, label, action)) in items.into_iter().enumerate() {
        let y = list_top + i as f32 * row + if i >= 3 { sep_gap } else { 0. };
        if i == 3 {
            ui.line(24., y - sep_gap * 0.5, w - 48.)?;
        }
        let rect = r(12., y, w - 24., (row - 2.).max(12.));
        let color = if i == 4 { p.error } else { p.primary };
        ui.fill(rect, row_rad, color.with_alpha(0.14 * hover.at(hits.len())))?;
        ui.icon(r(24., y, 26., rect.h), icon, row_icon_sz, color)?;
        ui.text(r(64., y, w - 80., rect.h), label, row_font_sz, if i == 4 { color } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        hits.push(PanelHitRegion { rect: ui.px(rect), action: PanelClickAction::SessionAction(action) });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn draw_osd_panel(
    dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine, snap: &RenderSnapshot<'_>,
    kind: OsdKind, w: f32, h: f32, scale: f32,
) -> Result<()> {
    start(dc, offset);
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    let (a, keys) = (snap.audio, snap.lock_keys);
    let (icon, level, muted) = match kind {
        OsdKind::Volume => (volume_icon(a.volume, a.muted), a.volume, a.muted),
        OsdKind::Microphone => (if a.mic_muted { "mic_off" } else { "mic" }, a.mic_volume, a.mic_muted),
        OsdKind::Brightness => ("brightness_6", snap.brightness_pct, false),
        _ => {
            let (icon, label, on) = match kind {
                OsdKind::CapsLock => ("keyboard_capslock", "Caps Lock", keys.caps_lock),
                OsdKind::NumLock => ("pin", "Num Lock", keys.num_lock),
                _ => ("swap_vert", "Scroll Lock", keys.scroll_lock),
            };
            ui.icon(r(16., 0., 36., h), icon, 25., if on { p.primary } else { p.outline })?;
            ui.title(r(61., 0., w - 118., h), label)?;
            return ui.text(r(w - 56., 0., 36., h), if on { "On" } else { "Off" }, 13., p.primary, DWRITE_TEXT_ALIGNMENT_TRAILING, true);
        }
    };
    let (level, accent) = (level.clamp(0., 1.), if muted { p.error } else { p.primary });
    ui.icon(r(0., 13., w, 28.), icon, 22., accent)?;
    let (len, x) = (h - 98., w * 0.5 - 7.);
    ui.fill(r(x, 50., 14., len), 7., p.surface_container_highest)?;
    let used = if muted { 0. } else { len * level };
    ui.fill(r(x, 50. + len - used, 14., used), 7., accent)?;
    let pct = stack_fmt!(8, "{:.0}%", level * 100.);
    ui.text(r(0., h - 39., w, 23.), if muted { "Muted" } else { pct.as_str() }, 13., accent, DWRITE_TEXT_ALIGNMENT_CENTER, true)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dashboard_header(
    dc: &ID2D1DeviceContext, fonts: &FontEngine, snap: &RenderSnapshot<'_>, dashboard: &Dashboard,
    cache: &RenderCache, hovered: Option<usize>, hits: &mut Vec<PanelHitRegion>, update_left: i32,
) -> Result<()> {
    let (p, scale) = (snap.palette, dashboard.scale);
    let (w, _) = dashboard.size();
    let h = dashboard.body_top() - 1.;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (cy, first, show_avatar) = (ui.height() * 0.5, dashboard.tab_bounds(0).x, dashboard.tab() != 0);
    if first > update_left as f32 {
        let (available, avatar) = (first / scale - 92., r(29., cy - 16., 32., 32.));
        if !show_avatar {
            let now = unsafe { GetLocalTime() };
            let day = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][now.wDayOfWeek as usize];
            let date = stack_fmt!(32, "{} {}, {}", MONTHS[now.wMonth as usize - 1], now.wDay, now.wYear);
            ui.icon(avatar, "calendar_today", 24., p.primary)?;
            ui.title(r(70., cy - 18., available, 20.), day)?;
            ui.sub(r(70., cy + 1., available, 18.), date.as_str())?;
        } else {
            let button = r(21., cy - 21., 56. + available.clamp(0., 118.), 42.);
            if dashboard.tab() == SETTINGS_TAB {
                ui.fill(button, 13., p.primary.with_alpha(0.12))?;
            } else if hovered == Some(HEADER_TABS) {
                ui.fill(button, 13., p.on_surface.with_alpha(0.07))?;
            }
            if let Some(bitmap) = cache.portrait(dc) {
                draw_circular_bgra_bitmap(dc, bitmap, 45. * scale, h * 0.5, 16. * scale)?;
            } else {
                ui.fill(avatar, 16., p.primary_container)?;
                ui.icon(avatar, "nightlight", 19., p.primary)?;
            }
            gear_badge(&ui, 56., cy + 11., 8.)?;
            ui.title(r(70., cy - 18., available, 20.), &snap.config.appearance.profile_name)?;
            let platform = if snap.motionwm.connected { "Windows 11 · MotionWM" } else { "Windows 11" };
            ui.text(r(70., cy + 1., available, 18.), platform, 11., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
        }
    }
    let tabs = [("grid_view", "Dashboard"), ("music_note", "Media"), ("vital_signs", "Performance"), ("cloud", "Weather")];
    for (i, (icon, label)) in tabs.into_iter().enumerate() {
        let tab = dashboard.tab_bounds(i);
        let hit = r(tab.x - 14. * scale, 0., tab.w + 28. * scale, h);
        hits.push(PanelHitRegion { rect: hit, action: PanelClickAction::DashTab(i as u8) });
        if hit.right() < update_left as f32 { continue; }
        let (selected, hot) = (i == dashboard.tab() as usize, hovered == Some(i));
        let color = if selected { p.primary } else if hot { p.on_surface } else { p.on_surface_variant };
        let (x, width) = (tab.x / scale, tab.w / scale);
        if hot && !selected { ui.fill(r(x - 10., cy - 17., width + 20., 34.), 10., p.on_surface.with_alpha(0.06))?; }
        ui.symbol(r(x, cy - 11., 16., 22.), icon, 15., color)?;
        ui.text(r(x + 21., cy - 12., width - 20., 24.), label, 13., color, DWRITE_TEXT_ALIGNMENT_LEADING, selected)?;
    }
    if show_avatar {
        let width = (56. + (first / scale - 92.).clamp(0., 118.)) * scale;
        hits.push(PanelHitRegion { rect: r(21. * scale, 0., width, h), action: PanelClickAction::DashTab(SETTINGS_TAB) });
    }
    ui.line(0., ui.height(), ui.width())
}

fn gear_badge(ui: &Panel<'_>, cx: f32, cy: f32, radius: f32) -> Result<()> {
    let p = ui.p;
    ui.fill(r(cx - radius - 1.5, cy - radius - 1.5, 2. * radius + 3., 2. * radius + 3.), radius + 1.5, p.surface)?;
    let badge = r(cx - radius, cy - radius, 2. * radius, 2. * radius);
    ui.fill(badge, radius, p.surface_container_highest)?;
    ui.icon(badge, "settings", radius * 1.4, p.primary)
}

pub(super) fn profile_avatar_hit(bounds: RectF, scale: f32) -> RectF {
    let (cx, cy, radius) = profile_avatar(bounds, scale);
    let reach = radius + 4. * scale;
    RectF::new(cx - reach, cy - reach, 2. * reach, 2. * reach)
}

fn profile_avatar(bounds: RectF, scale: f32) -> (f32, f32, f32) {
    ((bounds.x + 59. * scale).round(), (bounds.y + bounds.h * 0.5).round(), (39. * scale).round())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn profile(
    dc: &ID2D1DeviceContext, fonts: &FontEngine, snap: &RenderSnapshot<'_>, bounds: RectF,
    scale: f32, cache: &RenderCache, update_left: f32, hovered: bool,
) -> Result<()> {
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, bounds, scale);
    if snap.config.appearance.profile_kind() == caelestia_core::config::ProfileStyle::Fetch {
        return fetch(&ui, snap, cache, bounds, hovered);
    }
    let (cx, cy, radius) = profile_avatar(bounds, scale);
    let frame = D2D1_ELLIPSE { point: Vector2::new(cx, cy), radiusX: radius + 3. * scale, radiusY: radius + 3. * scale };
    let ring = brush(dc, p.primary.with_alpha(0.52))?;
    unsafe { dc.DrawEllipse(&frame, &ring, 1.25 * scale, None) };
    if cx + radius + 2. > update_left {
        let avatar = r(20., (ui.height() - 78.) * 0.5, 78., 78.);
        if let Some(bitmap) = cache.portrait(dc) {
            draw_circular_bgra_bitmap(dc, bitmap, cx, cy, radius)?;
        } else {
            ui.fill(avatar, 39., p.primary_container)?;
            ui.icon(avatar, "nightlight", 44., p.primary)?;
        }
        if hovered {
            ui.fill(avatar, 39., p.surface.with_alpha(0.78))?;
            ui.icon(avatar, "settings", 30., p.on_surface)?;
        } else {
            gear_badge(&ui, avatar.right() - 11., avatar.bottom() - 11., 11.)?;
        }
    }
    let x = 118.;
    ui.text(r(x, 16., ui.width() - x - 14., 28.), &snap.config.appearance.profile_name, 21., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    let minutes = snap.gauges.uptime_secs / 60;
    let uptime = if minutes >= 1440 {
        stack_fmt!(24, "Uptime  {}d {}h", minutes / 1440, minutes / 60 % 24)
    } else {
        stack_fmt!(24, "Uptime  {}h {}m", minutes / 60, minutes % 60)
    };
    let platform = if snap.motionwm.connected { "Windows 11  ·  MotionWM" } else { "Windows 11" };
    for (glyph, label, y) in [("desktop_windows", platform, 49.), ("schedule", uptime.as_str(), 74.)] {
        ui.icon(r(x, y, 17., 20.), glyph, 15., p.primary)?;
        ui.sub(r(x + 24., y, ui.width() - x - 36., 20.), label)?;
    }
    Ok(())
}

/// Processor names without the parts every one of them has.
fn short_hardware(name: &str) -> String {
    let mut out = name.replace("(R)", "").replace("(TM)", "");
    for (noise, keep) in [(" CPU", ""), (" Processor", ""), ("NVIDIA GeForce ", ""), ("AMD ", ""), ("Intel Core ", "Core ")] {
        out = out.replace(noise, keep);
    }
    let out = out.split(" @ ").next().unwrap_or("").split(" with ").next().unwrap_or("");
    let out = out.split_once(" Gen ").map_or(out, |(_, rest)| rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[test]
fn hardware_names_lose_only_their_noise() {
    assert_eq!(short_hardware("11th Gen Intel(R) Core(TM) i5-11400F @ 2.60GHz"), "Core i5-11400F");
    assert_eq!(short_hardware("AMD Ryzen 9 9950X3D 16-Core Processor"), "Ryzen 9 9950X3D 16-Core");
    assert_eq!(short_hardware("NVIDIA GeForce RTX 5060 Ti"), "RTX 5060 Ti");
    assert_eq!(short_hardware("Intel Arc 130T GPU (16GB)"), "Intel Arc 130T GPU (16GB)");
}

#[cfg(test)]
#[test]
fn windows_versions_are_told_apart_by_build() {
    use crate::services::system::windows_name;
    assert_eq!(["NT 10.0.19045", "NT 10.0.22000", "NT 10.0.26300", "NT 10.0"].map(windows_name), ["Windows 10", "Windows 11", "Windows 11", "Windows"]);
}

/// The profile card as `fastfetch` would print it.
fn fetch(ui: &Panel<'_>, snap: &RenderSnapshot<'_>, cache: &RenderCache, bounds: RectF, hovered: bool) -> Result<()> {
    use caelestia_core::config::LogoStyle;
    let (p, g, scale) = (ui.p, snap.gauges, ui.scale);
    let (cx, cy, radius) = profile_avatar(bounds, scale);
    let logo = RectF::new(cx - radius, cy - radius, 2. * radius, 2. * radius);
    let key = &snap.config.bar.logo_color;
    let (kind, accent) = match snap.config.bar.logo_kind() {
        kind if kind.distro().is_some() => (kind, bar_marks::distro_color(key, kind.distro().map_or(0, |d| d.1), p)),
        kind => (kind, bar_marks::logo_accent(key, p)),
    };
    if hovered {
        ui.icon(r(20., (ui.height() - 78.) * 0.5, 78., 78.), "settings", 34., p.on_surface)?;
    } else if let Some((glyph, _)) = kind.distro() {
        bar_marks::draw_distro(ui.dc, ui.fonts, glyph, accent, 70. * scale, logo)?;
    } else {
        // The bar marks size themselves by scale, so ask for a larger one.
        let grow = if kind == LogoStyle::BlackHole { 2.6 } else { 3.3 };
        bar_marks::draw_bar_logo(ui.dc, cache, ui.fonts, logo, scale * grow, false, kind, key, p)?;
    }
    let minutes = g.uptime_secs / 60;
    let kernel = crate::services::system::kernel_version();
    let lines = [
        ("OS", crate::services::system::windows_name(kernel).to_string()),
        ("Kernel", kernel.to_string()),
        ("WM", if snap.motionwm.connected { "MotionWM".into() } else { "DWM".into() }),
        ("CPU", short_hardware(&g.cpu_name)),
        ("GPU", short_hardware(&g.gpu_name)),
        ("Uptime", if minutes >= 1440 { format!("{}d {}h", minutes / 1440, minutes / 60 % 24) } else { format!("{}h {}m", minutes / 60, minutes % 60) }),
    ];
    let mono = |b: RectF, text: &str, color: Rgba, strong: bool| draw_text(
        ui.dc, ui.fonts, text, FAMILY_MONO, 11. * scale, if strong { FontEngine::weight_bold() } else { FontEngine::weight_normal() },
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, ui.px(b), color, false,
    );
    let (x, step) = (116., ((ui.height() - 14.) / 7.).min(15.5));
    let top = (ui.height() - step * 7.) * 0.5;
    let user = snap.config.appearance.profile_name.to_lowercase().replace(' ', "-");
    mono(r(x, top, ui.width() - x - 10., step), &format!("{user}@windows"), accent, true)?;
    for (i, (label, value)) in lines.iter().enumerate() {
        let y = top + step * (i + 1) as f32;
        mono(r(x, y, 50., step), label, accent, true)?;
        mono(r(x + 52., y, ui.width() - x - 62., step), value, p.on_surface, false)?;
    }
    // The palette, as the last line of such tools.
    for (i, color) in [p.primary, p.secondary, p.tertiary, p.error, p.primary_container].into_iter().enumerate() {
        ui.fill(r(ui.width() - 78. + i as f32 * 13., top + step * 6.5 - 4.5, 9., 9.), 4.5, color)?;
    }
    Ok(())
}

// A rotating highlight on a grooved record doubles as the artwork fallback.
pub(super) fn vinyl(
    dc: &ID2D1DeviceContext, style: &ID2D1StrokeStyle, p: &M3DarkPalette,
    x: f32, y: f32, radius: f32, phase: f32,
) -> Result<()> {
    let circle = |k: f32| D2D1_ELLIPSE { point: Vector2::new(x, y), radiusX: radius * k, radiusY: radius * k };
    let (base, gold, groove) = (brush(dc, Rgba::from_rgb(31, 28, 43))?, brush(dc, p.primary)?, brush(dc, Rgba::from_rgb(78, 73, 92))?);
    unsafe {
        dc.FillEllipse(&circle(1.), &base);
        dc.DrawEllipse(&circle(0.99), &groove, radius * 0.014, None);
        for i in 0..11 { dc.DrawEllipse(&circle(0.45 + 0.048 * i as f32), &groove, radius * 0.009, None); }
        for i in 0..2 {
            draw_m3_segmented_arc(dc, style, x, y, radius * 0.705, radius * 0.50, phase * 26. + i as f32 * 180. + 107., 29., 1., Rgba::from_rgb(227, 211, 255).with_alpha(0.09), p.surface)?;
        }
        dc.FillEllipse(&circle(0.39), &gold);
        dc.DrawEllipse(&circle(0.31), &groove, radius * 0.011, None);
        dc.FillEllipse(&circle(0.076), &base);
    }
    Ok(())
}
