//! Attached panels share logical coordinates, type sizes and hit geometry.
//! The composition layer owns the outer silhouette. Draw only its contents here.
use super::*;
use windows::Win32::Graphics::DirectWrite::{DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_TRAILING};

use windows::Win32::Graphics::Direct2D::{
    Common::D2D1_GRADIENT_STOP, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, ID2D1LinearGradientBrush, ID2D1RenderTarget,
};

fn gradient(dc: &ID2D1DeviceContext, a: Vector2, b: Vector2, from: Rgba, to: Rgba) -> Result<ID2D1LinearGradientBrush> {
    let stops = [
        D2D1_GRADIENT_STOP { position: 0., color: col(from) },
        D2D1_GRADIENT_STOP { position: 1., color: col(to) },
    ];
    unsafe {
        let stops = ID2D1RenderTarget::CreateGradientStopCollection(dc, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        dc.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: a, endPoint: b }, None, &stops,
        )
    }
}

mod performance;
mod weather;
pub(super) use performance::draw_performance;
pub(super) use weather::{draw_weather, draw_weather_tile};

const TRAY_COLUMNS: usize = 6;
const TRAY_CELL: f32 = 30.;
const TRAY_PAD: f32 = 12.;
const TRAY_TOP: f32 = 30.;
const TRAY_ICON: f32 = 16.;

pub fn popout_size(kind: PopoutKind, tray_count: usize, aspect: Option<f32>) -> (f32, f32) {
    match kind {
        PopoutKind::ActiveWindow => match aspect {
            Some(ratio) => {
                let width = (ratio * 292.).clamp(228., 392.);
                (width + 32., 84. + (width / ratio).clamp(112., 292.))
            }
            None => (268., 78.),
        },
        PopoutKind::Audio => (334., 202.),
        PopoutKind::Network | PopoutKind::Bluetooth => (308., 132.),
        PopoutKind::Battery => (324., 206.),
        PopoutKind::TrayOverflow => (
            TRAY_PAD * 2. + TRAY_COLUMNS as f32 * TRAY_CELL,
            TRAY_TOP + tray_count.div_ceil(TRAY_COLUMNS).max(1) as f32 * TRAY_CELL + TRAY_PAD,
        ),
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

impl<'a> Panel<'a> {
    fn new(dc: &'a ID2D1DeviceContext, fonts: &'a FontEngine, p: &'a M3DarkPalette, bounds: RectF, scale: f32) -> Self {
        Self { dc, fonts, p, bounds, scale }
    }
    fn width(&self) -> f32 {
        self.bounds.w / self.scale
    }
    fn height(&self) -> f32 {
        self.bounds.h / self.scale
    }
    fn px(&self, b: RectF) -> RectF {
        let s = self.scale;
        r(self.bounds.x + b.x * s, self.bounds.y + b.y * s, b.w * s, b.h * s)
    }
    fn fill(&self, b: RectF, radius: f32, color: Rgba) -> Result<()> {
        if b.w <= 0. || b.h <= 0. {
            return Ok(());
        }
        let br = brush(self.dc, color)?;
        let rad = radius.min(b.w.min(b.h) * 0.5);
        unsafe { self.dc.FillRoundedRectangle(&rrect(self.px(b), rad * self.scale), &br) }
        Ok(())
    }
    fn line(&self, x: f32, y: f32, w: f32) -> Result<()> {
        self.fill(r(x, y, w, 1. / self.scale), 0., self.p.outline.with_alpha(0.25))
    }
    fn text(
        &self,
        b: RectF,
        txt: &str,
        size: f32,
        color: Rgba,
        align: DWRITE_TEXT_ALIGNMENT,
        strong: bool,
    ) -> Result<()> {
        draw_text(
            self.dc,
            self.fonts,
            txt,
            FAMILY_SANS,
            size * self.scale,
            if strong { FontEngine::weight_semibold() } else { FontEngine::weight_normal() },
            align,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            self.px(b),
            color,
            false,
        )
    }
    fn text_width(&self, text: &str, size: f32) -> Result<f32> {
        let fmt = self.fonts.create_format(
            FAMILY_SANS, size * self.scale, FontEngine::weight_normal(),
            DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false,
        )?;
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
    fn symbol(&self, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        draw_text(
            self.dc, self.fonts, glyph, crate::render::fonts::FAMILY_OUTLINED, size * self.scale,
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            self.px(b), color, false,
        )
    }
    fn icon(&self, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        draw_text(
            self.dc,
            self.fonts,
            glyph,
            FAMILY_ICONS,
            size * self.scale,
            FontEngine::weight_normal(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            self.px(b),
            color,
            false,
        )
    }
    fn settings(&self, label: &str, uri: &'static str, hover: Hover, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
        let (w, y) = (self.width(), self.height() - 55.);
        let b = r(14., y, w - 28., 40.);
        let active = hover.at(hits.len());
        self.fill(b, 13., self.p.surface_container_high.with_alpha(0.76))?;
        self.fill(b, 13., self.p.primary.with_alpha(active * 0.16))?;
        let tint = self.p.primary;
        self.icon(r(26., y, 20., 40.), "settings", 17., tint)?;
        self.text(r(56., y, w - 110., 40.), label, 13., tint, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        self.icon(r(w - 48. + active * 1.5, y - active * 1.5, 24., 40.), "arrow_outward", 16., tint)?;
        hits.push(PanelHitRegion { rect: self.px(b), action: PanelClickAction::OpenSettings(uri) });
        Ok(())
    }
    fn summary(&self, glyph: &str, title: &str, detail: &str, active: bool) -> Result<()> {
        let circle = r(20., 17., 44., 44.);
        let p = self.p;
        self.fill(circle, 22., if active { p.primary_container } else { p.surface_container_high })?;
        self.icon(circle, glyph, 23., if active { p.on_primary_container } else { p.on_surface_variant })?;
        self.title(r(78., 16., self.width() - 98., 23.), title)?;
        self.sub(r(78., 39., self.width() - 98., 20.), detail)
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
        let number = if muted { "Muted".into() } else { format!("{:.0}%", level * 100.) };
        self.text(r(x + span - 60., y, 65., 22.), &number, 13., color, DWRITE_TEXT_ALIGNMENT_TRAILING, true)?;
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

pub fn draw_popout_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    kind: PopoutKind,
    w: f32,
    h: f32,
    scale: f32,
    hover_tray: Option<usize>,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    match kind {
        PopoutKind::ActiveWindow => {
            let focused = snap.glaze.focused_window.as_ref();
            let preview = snap
                .active_preview
                .filter(|a| Some(a.hwnd) == focused.map(|f| f.handle) && a.width > 0 && a.height > 0);
            let app = focused.map_or("Desktop", |f| f.process_name.trim_end_matches(".exe"));
            let title = focused.map_or("", |f| f.title.trim());
            let icon = r(20., 16., 38., 38.);
            if let Some((iw, ih, bytes)) = preview.and_then(|a| a.icon_bgra.as_ref()) {
                draw_bgra_bitmap(dc, *iw, *ih, bytes, ui.px(icon))?;
            } else {
                ui.fill(icon, 13., p.primary.with_alpha(0.14))?;
                ui.icon(icon, app_category_icon(app), 21., p.primary)?;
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
            ui.settings("Sound settings", "ms-settings:sound", hover, hits)?;
        }
        PopoutKind::Network => {
            let n = snap.network;
            let (title, sub) = if !n.connected {
                ("Network", "Disconnected".into())
            } else if n.is_ethernet {
                ("Ethernet", "Connected".into())
            } else {
                (
                    if n.ssid.is_empty() { "Wi-Fi" } else { n.ssid.as_str() },
                    format!("Connected  ·  {}% signal", n.signal_pct),
                )
            };
            ui.summary(network_icon(n), title, &sub, n.connected)?;
            ui.settings(
                "Network settings",
                if n.is_ethernet { "ms-settings:network-ethernet" } else { "ms-settings:network-wifi" },
                hover,
                hits,
            )?;
        }
        PopoutKind::Bluetooth => {
            let b = snap.bluetooth;
            let detail = match (b.available, b.powered, b.connected_count) {
                (false, _, _) => "No adapter detected".into(),
                (_, false, _) => "Off".into(),
                (_, true, 0) => "On".into(),
                (_, true, 1) => "1 device connected".into(),
                (_, true, n) => format!("{n} devices connected"),
            };
            ui.summary(if b.powered { "bluetooth" } else { "bluetooth_disabled" }, "Bluetooth", &detail, b.powered)?;
            ui.settings("Bluetooth settings", "ms-settings:bluetooth", hover, hits)?;
        }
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
                ui.fill(tile, 15., p.surface_container)?;
                ui.fill(tile, 15., p.primary.with_alpha(0.16 * hover.at(hits.len())))?;
                ui.icon(r(tile.x, 84., bw, 24.), glyph, 20., p.primary)?;
                ui.text(r(tile.x, 110., bw, 20.), label, 12., p.on_surface, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
                hits.push(PanelHitRegion { rect: ui.px(tile), action: PanelClickAction::PowerProfile(i as u8) });
            }
            ui.settings("Power settings", "ms-settings:powersleep", hover, hits)?;
        }
        PopoutKind::TrayOverflow => {
            let tip = hover_tray
                .and_then(|i| snap.tray_icons.get(i))
                .map(|i| i.tooltip.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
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
                if let Some((iw, ih, bytes)) = entry.icon_bgra.as_deref() {
                    draw_bgra_bitmap(dc, *iw, *ih, bytes, ui.px(r(x + inset, y + inset, TRAY_ICON, TRAY_ICON)))?;
                }
                hits.push(PanelHitRegion { rect: ui.px(tile), action: PanelClickAction::TrayClick(i) });
            }
        }
        PopoutKind::None => {}
    }
    Ok(())
}

pub fn draw_session_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    w: f32,
    h: f32,
    scale: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let w = ui.width();
    ui.title(r(24., 15., w - 48., 26.), "Session")?;
    let items = [
        ("lock", "Lock", "lock"),
        ("bedtime", "Sleep", "sleep"),
        ("logout", "Sign out", "logout"),
        ("restart_alt", "Restart", "reboot"),
        ("power_settings_new", "Shut down", "shutdown"),
    ];
    let row = (ui.height() - 79.) / 5.;
    for (i, (icon, label, action)) in items.into_iter().enumerate() {
        let y = 48. + i as f32 * row + if i >= 3 { 16. } else { 0. };
        if i == 3 {
            ui.line(24., y - 9., w - 48.)?;
        }
        let rect = r(12., y, w - 24., row - 2.);
        let color = if i == 4 { p.error } else { p.primary };
        if hover.index == Some(i) {
            ui.fill(rect, 14., color.with_alpha(0.14 * hover.at(i)))?;
        }
        ui.icon(r(24., y, 26., rect.h), icon, 21., color)?;
        ui.text(
            r(64., y, w - 80., rect.h),
            label,
            14.,
            if i == 4 { color } else { p.on_surface },
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?;
        hits.push(PanelHitRegion { rect: ui.px(rect), action: PanelClickAction::SessionAction(action) });
    }
    Ok(())
}

pub fn draw_osd_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    kind: OsdKind,
    w: f32,
    h: f32,
    scale: f32,
) -> Result<()> {
    start(dc, offset);
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    let a = snap.audio;
    let keys = snap.lock_keys;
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
            return ui.text(
                r(w - 56., 0., 36., h),
                if on { "On" } else { "Off" },
                13.,
                p.primary,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                true,
            );
        }
    };
    let level = level.clamp(0., 1.);
    let accent = if muted { p.error } else { p.primary };
    ui.icon(r(0., 13., w, 28.), icon, 22., accent)?;
    let len = h - 98.;
    let x = w * 0.5 - 7.;
    ui.fill(r(x, 50., 14., len), 7., p.surface_container_highest)?;
    let used = if muted { 0. } else { len * level };
    ui.fill(r(x, 50. + len - used, 14., used), 7., accent)?;
    let label = if muted { "Muted".into() } else { format!("{:.0}%", level * 100.) };
    ui.text(r(0., h - 39., w, 23.), &label, 13., accent, DWRITE_TEXT_ALIGNMENT_CENTER, true)
}

pub fn draw_notifications_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    toast: Option<&NotificationItem>,
    first: usize,
    w: f32,
    h: f32,
    scale: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let (w, h) = (ui.width(), ui.height());
    let items = if let Some(one) = toast {
        std::slice::from_ref(one)
    } else {
        ui.text(r(22., 16., w - 126., 30.), "Notifications", 18., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        if snap.notifications.is_empty() {
            ui.icon(r(0., h * 0.36, w, 50.), "notifications_none", 36., p.primary)?;
            return ui.text(
                r(0., h * 0.36 + 53., w, 24.),
                "All caught up",
                14.,
                p.on_surface_variant,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                false,
            );
        }
        let clear = r(w - 98., 15., 80., 32.);
        ui.fill(clear, 16., p.surface_container_high)?;
        ui.fill(clear, 16., p.primary.with_alpha(0.16 * hover.at(0)))?;
        ui.text(clear, "Clear all", 12.5, p.primary, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        hits.push(PanelHitRegion { rect: ui.px(clear), action: PanelClickAction::NotifClearAll });
        let count = snap.notifications.len();
        let visible = ((h - 62.) / 96.).round().max(1.) as usize;
        let first = first.min(count.saturating_sub(visible));
        if count > visible {
            let track = h - 80.;
            let step = track / count as f32;
            ui.fill(
                r(w - 9., 63. + step * first as f32, 3., (step * visible as f32).max(3.)),
                1.5,
                p.outline.with_alpha(0.6),
            )?;
        }
        &snap.notifications[first..]
    };
    let mut y = if toast.is_some() { 18. } else { 62. };
    for item in items {
        if y + 78. > h {
            break;
        }
        let name = item.app_name.trim();
        let badge = r(20., y + 2., 36., 36.);
        ui.fill(badge, 13., p.primary.with_alpha(0.13))?;
        let glyph = match app_category_icon(name) {
            "desktop_windows" => "notifications",
            icon => icon,
        };
        ui.icon(badge, glyph, 18., p.primary)?;
        let x = 68.;
        ui.text(r(x, y, w - x - 102., 19.), name, 12., p.primary, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        ui.text(
            r(w - 97., y, 46., 19.),
            &item.time_label,
            11.5,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            false,
        )?;
        let close = r(w - 46., y - 5., 30., 30.);
        ui.fill(close, 15., p.primary.with_alpha(0.18 * hover.at(hits.len())))?;
        ui.icon(close, "close", 16., p.on_surface_variant)?;
        hits.push(PanelHitRegion { rect: ui.px(close), action: PanelClickAction::NotifDismiss(item.id) });
        let title = if item.title.trim().is_empty() { name } else { item.title.trim() };
        ui.title(r(x, y + 21., w - x - 20., 22.), title)?;
        draw_text(
            dc,
            fonts,
            &item.body.replace(['\r', '\n'], " "),
            FAMILY_SANS,
            12.5 * scale,
            FontEngine::weight_normal(),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            ui.px(r(x, y + 46., w - x - 20., 32.)),
            p.on_surface_variant,
            true,
        )?;
        y += 96.;
        if y + 78. <= h {
            ui.line(x, y - 11., w - x - 20.)?;
        }
    }
    Ok(())
}

pub(super) fn dashboard_header(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    dashboard: &Dashboard,
    cache: &DashboardCache,
    hovered: Option<usize>,
    hits: &mut Vec<PanelHitRegion>,
    update_left: i32,
) -> Result<()> {
    let p = snap.palette;
    let scale = dashboard.scale;
    let (w, _) = dashboard.size();
    let h = dashboard.body_top() - 1.;
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    let cy = ui.height() * 0.5;
    let first = dashboard.tab_bounds(0).x;
    if first > update_left as f32 {
        let available = first / scale - 92.;
        let avatar = r(29., cy - 16., 32., 32.);
        // The overview already has a full profile card.
        if dashboard.tab() == 0 {
            let now = unsafe { GetLocalTime() };
            let day = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][now.wDayOfWeek as usize];
            let month = MONTHS[now.wMonth as usize - 1];
            ui.icon(avatar, "calendar_today", 24., p.primary)?;
            ui.title(r(70., cy - 18., available, 20.), day)?;
            ui.sub(r(70., cy + 1., available, 18.), &format!("{month} {}, {}", now.wDay, now.wYear))?;
        } else {
            if let Some(bitmap) = cache.portrait(dc) {
                draw_circular_bgra_bitmap(dc, bitmap, 45. * scale, h * 0.5, 16. * scale)?;
            } else {
                ui.fill(avatar, 16., p.primary_container)?;
                ui.icon(avatar, "nightlight", 19., p.primary)?;
            }
            ui.title(r(70., cy - 18., available, 20.), &snap.config.appearance.profile_name)?;
            let platform = if snap.glaze.connected { "Windows 11 · GlazeWM" } else { "Windows 11" };
            ui.text(r(70., cy + 1., available, 18.), platform, 11., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
        }
    }
    let tabs = [("grid_view", "Dashboard"), ("music_note", "Media"), ("vital_signs", "Performance"), ("cloud", "Weather")];
    for (i, (icon, label)) in tabs.into_iter().enumerate() {
        let tab = dashboard.tab_bounds(i);
        let hit = r(tab.x - 14. * scale, 0., tab.w + 28. * scale, h);
        hits.push(PanelHitRegion { rect: hit, action: PanelClickAction::DashTab(i as u8) });
        if hit.right() < update_left as f32 { continue; }
        let selected = i == dashboard.tab() as usize;
        let hot = hovered == Some(i);
        let color = if selected { p.primary } else if hot { p.on_surface } else { p.on_surface_variant };
        let x = tab.x / scale;
        let width = tab.w / scale;
        if hot && !selected {
            ui.fill(r(x - 10., cy - 17., width + 20., 34.), 10., p.on_surface.with_alpha(0.06))?;
        }
        ui.symbol(r(x, cy - 11., 16., 22.), icon, 15., color)?;
        ui.text(r(x + 21., cy - 12., width - 20., 24.), label, 13., color, DWRITE_TEXT_ALIGNMENT_LEADING, selected)?;
    }
    ui.line(0., ui.height(), ui.width())
}

pub(super) fn profile(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
    cache: &DashboardCache,
    update_left: f32,
) -> Result<()> {
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, bounds, scale);
    let cx = (bounds.x + 59. * scale).round();
    let cy = (bounds.y + bounds.h * 0.5).round();
    let radius = (39. * scale).round();
    let frame =
        D2D1_ELLIPSE { point: Vector2::new(cx, cy), radiusX: radius + 3. * scale, radiusY: radius + 3. * scale };
    let ring = brush(dc, p.primary.with_alpha(0.52))?;
    unsafe { dc.DrawEllipse(&frame, &ring, 1.25 * scale, None) };
    if cx + radius + 2. > update_left {
        if let Some(bitmap) = cache.portrait(dc) {
            draw_circular_bgra_bitmap(dc, bitmap, cx, cy, radius)?;
        } else {
            let avatar = r(20., (ui.height() - 78.) * 0.5, 78., 78.);
            ui.fill(avatar, 39., p.primary_container)?;
            ui.icon(avatar, "nightlight", 44., p.primary)?;
        }
    }
    let x = 118.;
    ui.text(
        r(x, 16., ui.width() - x - 14., 28.), &snap.config.appearance.profile_name,
        21., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true,
    )?;
    let minutes = snap.gauges.uptime_secs / 60;
    let uptime = if minutes >= 1440 {
        format!("Uptime  {}d {}h", minutes / 1440, minutes / 60 % 24)
    } else {
        format!("Uptime  {}h {}m", minutes / 60, minutes % 60)
    };
    let platform = if snap.glaze.connected { "Windows 11  ·  GlazeWM" } else { "Windows 11" };
    for (glyph, label, y) in [("desktop_windows", platform, 49.), ("schedule", uptime.as_str(), 74.)] {
        ui.icon(r(x, y, 17., 20.), glyph, 15., p.primary)?;
        ui.sub(r(x + 24., y, ui.width() - x - 36., 20.), label)?;
    }
    Ok(())
}

// A rotating highlight on a grooved record doubles as the artwork fallback.
pub(super) fn vinyl(
    dc: &ID2D1DeviceContext, style: &ID2D1StrokeStyle, p: &M3DarkPalette,
    x: f32, y: f32, radius: f32, phase: f32,
) -> Result<()> {
    let circle = |k: f32| D2D1_ELLIPSE { point: Vector2::new(x, y), radiusX: radius * k, radiusY: radius * k };
    let base = brush(dc, Rgba::from_rgb(31, 28, 43))?;
    let gold = brush(dc, p.primary)?;
    let groove = brush(dc, Rgba::from_rgb(78, 73, 92))?;
    unsafe {
        dc.FillEllipse(&circle(1.), &base);
        dc.DrawEllipse(&circle(0.99), &groove, radius * 0.014, None);
        for i in 0..11 {
            dc.DrawEllipse(&circle(0.45 + 0.048 * i as f32), &groove, radius * 0.009, None);
        }
        for i in 0..2 {
            draw_m3_segmented_arc(
                dc,
                style,
                x,
                y,
                radius * 0.705,
                radius * 0.50,
                phase * 26. + i as f32 * 180. + 107.,
                29.,
                1.,
                Rgba::from_rgb(227, 211, 255).with_alpha(0.09),
                p.surface,
            )?;
        }
        dc.FillEllipse(&circle(0.39), &gold);
        dc.DrawEllipse(&circle(0.31), &groove, radius * 0.011, None);
        dc.FillEllipse(&circle(0.076), &base);
    }
    Ok(())
}
