//! Direct2D 1.1 + DirectWrite renderer for Caelestia Shell (Phases 1–4):
//! - Left vertical bar (full & compact modes, customizable module ordering)
//! - Elastic trailing GlazeWM workspace indicator, rotated active window,
//!   stacked Rubik clock, status pill, downscaled system tray icons
//! - Live-blurred concave popouts, right-edge OSDs, session drawer,
//!   top-center bento dashboard (media, gauges, calendar, weather),
//!   and WinRT notification center / live toasts.

use std::cell::OnceCell;
use std::collections::HashMap;
use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_numerics::{Matrix3x2, Vector2};

use caelestia_core::anim::WorkspaceTrailAnim;
use caelestia_core::color::{M3DarkPalette, Rgba};
use caelestia_core::config::ShellConfig;
use caelestia_core::geometry::RectF;
use caelestia_core::glazewm::{app_category_icon, GlazeMonitorState, GlazeState};
use caelestia_core::state::{
    AudioState, BatteryState, BluetoothState, LockKeysState, MediaState, NetworkState,
    NotificationItem, OsdKind, PopoutKind, SysGaugesState, TrayIconInfo, WeatherState,
    WindowPreview,
};

use crate::render::fonts::{FontEngine, FAMILY_ICONS, FAMILY_MONO, FAMILY_RUBIK, FAMILY_SANS};
use crate::services::system::wmo_icon;

#[derive(Clone, Debug)]
pub enum BarHitAction {
    Logo,
    Workspace(String),
    ActiveWindow,
    TrayIcon(usize),
    TrayOverflow,
    Clock,
    Status(PopoutKind),
    Power,
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub rect: RectF,
    pub action: BarHitAction,
    pub center_y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelClickAction {
    AudioSetVolume,
    AudioToggleMute,
    MicSetVolume,
    MicToggleMute,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    SessionAction(&'static str),
    NotifDismiss(u32),
    NotifClearAll,
    TrayClick(usize),
    DashTab(u8),
    CalendarPrev,
    CalendarNext,
    CalendarToday,
    OpenSettings(&'static str),
    PowerProfile(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelHitRegion {
    pub rect: RectF,
    pub action: PanelClickAction,
}

pub struct RenderSnapshot<'a> {
    pub palette: &'a M3DarkPalette,
    pub wall_luminance: f32,
    pub config: &'a ShellConfig,
    pub glaze: &'a GlazeState,
    pub audio: &'a AudioState,
    pub media: &'a MediaState,
    pub network: &'a NetworkState,
    pub bluetooth: &'a BluetoothState,
    pub battery: &'a BatteryState,
    pub lock_keys: &'a LockKeysState,
    pub weather: &'a WeatherState,
    pub gauges: &'a SysGaugesState,
    pub notifications: &'a [NotificationItem],
    pub tray_icons: &'a [TrayIconInfo],
    pub active_preview: Option<&'a WindowPreview>,
    pub brightness_pct: f32,
}

#[inline]
fn col(c: Rgba) -> D2D1_COLOR_F {
    let f = c.to_f32_rgba();
    D2D1_COLOR_F { r: f[0], g: f[1], b: f[2], a: f[3] }
}

fn brush(dc: &ID2D1DeviceContext, c: Rgba) -> Result<ID2D1SolidColorBrush> {
    unsafe { dc.CreateSolidColorBrush(&col(c), None) }
}

fn rect_d2d(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn rrect(r: RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect_d2d(r), radiusX: radius, radiusY: radius }
}

fn draw_text(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    text: &str,
    family: PCWSTR,
    size_px: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    h_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    v_align: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
    r: RectF,
    c: Rgba,
    wrap: bool,
) -> Result<()> {
    if text.is_empty() || r.w <= 1.0 || r.h <= 1.0 {
        return Ok(());
    }
    let fmt = fonts.create_format(family, size_px, weight, h_align, v_align, wrap)?;
    let br = brush(dc, c)?;
    let layout = fonts.layout(&fmt, text, r.w, r.h)?;
    unsafe {
        dc.DrawTextLayout(Vector2::new(r.x, r.y), &layout, &br, D2D1_DRAW_TEXT_OPTIONS_CLIP);
    }
    Ok(())
}

// Per monitor. Rebuilt with the host when the graphics device changes.
#[derive(Default)]
pub struct DashboardCache {
    album: OnceCell<ID2D1Bitmap1>,
    portrait: OnceCell<ID2D1Bitmap1>,
    round_stroke: OnceCell<ID2D1StrokeStyle>,
}

pub fn profile_pixels() -> Option<&'static (u32, u32, Vec<u8>)> {
    static IMAGE: std::sync::OnceLock<Option<(u32,u32,Vec<u8>)>> = std::sync::OnceLock::new();
    IMAGE.get_or_init(|| {
        // Offscreen tests and public demos never read the user's portrait.
        if cfg!(test) {
            return None;
        }
        let path = crate::services::config_watch::config_dir().join("profile.png");
        let bytes = std::fs::read(path).ok()?;
        crate::services::media::decode_square(&bytes)
    }).as_ref()
}

impl DashboardCache {
    fn round_stroke(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1StrokeStyle> {
        if let Some(style) = self.round_stroke.get() {
            return Ok(style);
        }
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let style = unsafe { dc.GetFactory()?.CreateStrokeStyle(&props, None)? };
        Ok(self.round_stroke.get_or_init(|| style))
    }

    pub fn clear_album(&mut self) {
        self.album.take();
    }

    fn portrait(&self, dc: &ID2D1DeviceContext) -> Option<&ID2D1Bitmap1> {
        if self.portrait.get().is_none() {
            let (w, h, pixels) = profile_pixels()?;
            self.portrait.set(upload_bitmap(dc,*w,*h,pixels).ok()?).ok()?;
        }
        self.portrait.get()
    }

    fn album(&self, dc: &ID2D1DeviceContext, media: &MediaState) -> Option<&ID2D1Bitmap1> {
        if self.album.get().is_none() {
            let (w, h, bytes) = media.art_bgra.as_deref()?;
            self.album.set(upload_bitmap(dc, *w, *h, bytes).ok()?).ok()?;
        }
        self.album.get()
    }
}

fn draw_bgra_bitmap(dc: &ID2D1DeviceContext, w: u32, h: u32, bgra: &[u8], dst: RectF) -> Result<()> {
    draw_bitmap(dc, &upload_bitmap(dc, w, h, bgra)?, dst)
}

fn upload_bitmap(dc: &ID2D1DeviceContext, w: u32, h: u32, bgra: &[u8]) -> Result<ID2D1Bitmap1> {
    if w == 0 || h == 0 || w.checked_mul(4).and_then(|pitch| pitch.checked_mul(h)).is_none_or(|n| n as usize > bgra.len()) {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let bmp: ID2D1Bitmap1 = unsafe {
        dc.CreateBitmap(
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width: w, height: h },
            Some(bgra.as_ptr() as *const _),
            w * 4,
            &props,
        )?
    };
    Ok(bmp)
}

fn draw_bitmap(dc: &ID2D1DeviceContext, bmp: &ID2D1Bitmap1, dst: RectF) -> Result<()> {
    let snapped = RectF::new(dst.x.round(), dst.y.round(), dst.w.round().max(1.0), dst.h.round().max(1.0));
    unsafe {
        dc.DrawBitmap(
            bmp,
            Some(&rect_d2d(snapped)),
            1.0,
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            None,
            None,
        );
    }
    Ok(())
}

// ============================================================================
// Left Vertical Bar Renderer (Full & Compact)
// ============================================================================

const INLINE_TRAY_LIMIT: usize = 4;

pub fn tray_bar_changed(old: &[TrayIconInfo], new: &[TrayIconInfo]) -> bool {
    // Only the first tiles and overflow indicator are visible here. Clicks
    // resolve their index against the latest snapshot, even without a redraw.
    old.len().min(INLINE_TRAY_LIMIT + 1) != new.len().min(INLINE_TRAY_LIMIT + 1)
        || old.iter().zip(new).take(INLINE_TRAY_LIMIT).any(|(a, b)| {
            match (&a.icon_bgra, &b.icon_bgra) {
                (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(a, b),
                (None, None) => false,
                _ => true,
            }
        })
}

/// Layout shared by the static bar and its two animated overlays.
#[derive(Default)]
pub struct BarLayers {
    pub highlights: Vec<(RectF, Rgba)>,
    pub workspace: Option<WorkspaceInk>,
}

#[derive(PartialEq)]
pub struct WorkspaceInk {
    pub bounds: RectF,
    pub scale: f32,
    rows: Vec<(RectF, Option<&'static str>)>,
    fill: Rgba,
    ink: Rgba,
}

impl WorkspaceInk {
    // The foreground stays registered with the icons on the base layer.
    // Moving the capsule clip reveals only the covered parts of each glyph.
    pub fn paint(&self, dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine) -> Result<()> {
        unsafe {
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.Clear(Some(&D2D1_COLOR_F {
                r: self.fill.r as f32 / 255., g: self.fill.g as f32 / 255.,
                b: self.fill.b as f32 / 255., a: 1.,
            }));
        }
        for &(r, icon) in &self.rows {
            let cy = r.y + if icon.is_some() { 11. * self.scale } else { r.h * 0.5 };
            draw_pacman(dc, r.x + 0.5 * r.w, cy, 5.2 * self.scale, self.ink)?;
            if let Some(icon) = icon {
                draw_text(dc, fonts, icon, FAMILY_ICONS, 13.5 * self.scale, FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(r.x, r.y + 19. * self.scale, r.w, 17. * self.scale), self.ink, false)?;
            }
        }
        Ok(())
    }
}

pub fn draw_bar(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    device_name: &str,
    bar_w_px: f32,
    mon_h_px: f32,
    scale: f32,
    compact: bool,
    modules: &[String],
    ws_trail: &mut WorkspaceTrailAnim,
    mut layers: Option<&mut BarLayers>,
    out_hits: &mut Vec<HitRegion>,
) -> Result<()> {
    out_hits.clear();
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let inner_w = if compact { dp(30.0) } else { dp(40.0) }.min(bar_w_px - dp(8.0));
    let left_x = (bar_w_px - inner_w) * 0.5;
    let v_pad = dp(16.0);
    let mod_spacing = dp(12.0);
    let pill_bg = pal.layer_surface(
        pal.surface_container,
        snap.config.appearance.surface_opacity,
        snap.config.appearance.layer_opacity,
        snap.wall_luminance,
    );

    let mon_glaze: Option<&GlazeMonitorState> = snap.glaze.monitors.get(device_name).filter(|m| !m.workspaces.is_empty());
    let ws_count = mon_glaze.map(|m| m.workspaces.len()).unwrap_or(4).max(1);
    let ws_gap = dp(4.0);
    let ws_pad = if compact { dp(4.) } else { dp(6.) };
    let mut ws_heights = Vec::with_capacity(ws_count);
    let mut ws_offsets = Vec::with_capacity(ws_count);
    let mut ws_cur_y = ws_pad;
    for i in 0..ws_count {
        let has_app = !compact
            && mon_glaze
                .and_then(|m| m.workspaces.get(i))
                .map(|w| !w.window_processes.is_empty())
                .unwrap_or(false);
        let ih = if has_app {
            dp(38.0)
        } else if compact {
            dp(20.0)
        } else {
            dp(26.0)
        };
        ws_offsets.push(ws_cur_y);
        ws_heights.push(ih);
        ws_cur_y += ih + if i + 1 < ws_count { ws_gap } else { 0.0 };
    }
    let ws_pill_h = ws_cur_y + ws_pad;

    // Status icons enabled count
    let visible_status: Vec<&str> = snap
        .config
        .bar
        .status_icons
        .iter()
        .map(|s| s.as_str())
        .filter(|&id| match id {
            "lock_status" => snap.lock_keys.caps_lock || snap.lock_keys.num_lock,
            "battery" => snap.battery.present,
            _ => true,
        })
        .collect();
    let st_item_h = dp(23.0);
    let st_gap = dp(6.0);
    let st_pad = dp(10.0);
    let status_h = if visible_status.is_empty() {
        0.0
    } else {
        st_pad * 2.0 + visible_status.len() as f32 * st_item_h + (visible_status.len().saturating_sub(1)) as f32 * st_gap
    };

    // Inline tray height (sleek compact icons matching upstream Caelestia TrayItem)
    let tray_inline = snap.tray_icons.len().min(INLINE_TRAY_LIMIT);
    let has_tray_overflow = snap.tray_icons.len() > INLINE_TRAY_LIMIT;
    let tray_item_sz = dp(21.0);
    let tray_gap = dp(4.0);
    let tray_h = if tray_inline == 0 {
        0.0
    } else {
        let rows = tray_inline + if has_tray_overflow { 1 } else { 0 };
        dp(8.0) + rows as f32 * tray_item_sz + (rows.saturating_sub(1)) as f32 * tray_gap
    };

    // Clock height
    let clock_h = (if snap.config.bar.clock_show_icon && !compact { dp(22.0) } else { 0.0 })
        + dp(38.0)
        + if snap.config.bar.clock_show_seconds { dp(16.0) } else { 0.0 };

    // First pass: measure fixed modules so spacers & active_window share remaining height
    let mut fixed_h = 0.0f32;
    let mut spacer_count = 0usize;
    let mut non_empty_count = 0usize;
    let mut active_win_present = false;
    for m in modules {
        match m.as_str() {
            "spacer" => {
                spacer_count += 1;
                non_empty_count += 1;
            }
            "logo" => {
                fixed_h += dp(28.0);
                non_empty_count += 1;
            }
            "workspaces" => {
                fixed_h += ws_pill_h;
                non_empty_count += 1;
            }
            "active_window" => {
                active_win_present = true;
                non_empty_count += 1;
            }
            "tray" => {
                if tray_h > 0.0 {
                    fixed_h += tray_h;
                    non_empty_count += 1;
                }
            }
            "clock" => {
                fixed_h += clock_h;
                non_empty_count += 1;
            }
            "status_icons" => {
                if status_h > 0.0 {
                    fixed_h += status_h;
                    non_empty_count += 1;
                }
            }
            "power" => {
                fixed_h += dp(32.0);
                non_empty_count += 1;
            }
            _ => {}
        }
    }

    // Dense workspace lists on high-DPI laptops must leave room for power and
    // status controls. Re-measure once at a fitting scale before drawing.
    let minimum = fixed_h + 2. * v_pad + if active_win_present { dp(48.) } else { 0. };
    if minimum > mon_h_px + 1. && mon_h_px > 0. {
        return draw_bar(dc, offset, fonts, snap, device_name, bar_w_px, mon_h_px,
            scale * mon_h_px / minimum, compact, modules, ws_trail, layers, out_hits);
    }
    let gaps = non_empty_count.saturating_sub(1) as f32;
    let mod_spacing = mod_spacing.min(((mon_h_px - v_pad * 2. - fixed_h - dp(48.)) / gaps.max(1.)).max(0.));
    let total_gaps = gaps * mod_spacing;
    let avail = (mon_h_px - v_pad * 2.0 - fixed_h - total_gaps).max(0.0);
    let active_win_h = if active_win_present {
        avail.min(dp(260.0)).max(dp(48.0).min(avail))
    } else {
        0.0
    };
    let spacer_h = if spacer_count > 0 {
        ((avail - active_win_h).max(0.0)) / spacer_count as f32
    } else {
        0.0
    };

    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
    }

    let mut y = v_pad;
    let retained = layers.is_some();
    let mut highlights = Vec::with_capacity(out_hits.capacity());
    let mut highlight = |i: usize, r: RectF, color: Rgba| {
        debug_assert_eq!(i, highlights.len());
        highlights.push((r, color));
    };

    for m in modules {
        match m.as_str() {
            "spacer" => {
                y += spacer_h + mod_spacing;
            }
            "logo" => {
                let r = RectF::new(left_x, y, inner_w, dp(28.0));
                highlight(out_hits.len(), r, pal.primary);
                draw_text(
                    dc, fonts, "auto_awesome", FAMILY_ICONS, dp(20.0),
                    FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    r, pal.primary, false,
                )?;
                out_hits.push(HitRegion {
                    rect: RectF::new(0.0, y, bar_w_px, r.h),
                    action: BarHitAction::Logo,
                    center_y: y + r.h * 0.5,
                });
                y += r.h + mod_spacing;
            }
            "workspaces" => {
                let pill_r = RectF::new(left_x, y, inner_w, ws_pill_h);
                let bg = brush(dc, pill_bg)?;
                unsafe { dc.FillRoundedRectangle(&rrect(pill_r, inner_w * 0.5), &bg) };

                let active_idx = mon_glaze.map(|m| m.active_workspace_idx).unwrap_or(0).min(ws_count - 1);
                let target_start = ws_offsets[active_idx];
                let target_end = target_start + ws_heights[active_idx];
                ws_trail.set_bounds(target_start, target_end, snap.config.bar.workspace_trail);

                let ind_x = left_x + ws_pad;
                let ind_w = inner_w - ws_pad * 2.0;

                // Upstream OccupiedBg.qml: connected pill behind contiguous occupied workspaces!
                if let Some(mg) = mon_glaze {
                    let occ_bg = pal.layer_surface(
                        pal.surface_container_highest,
                        snap.config.appearance.surface_opacity,
                        0.68,
                        snap.wall_luminance,
                    );
                    let occ_br = brush(dc, occ_bg)?;
                    let mut i = 0usize;
                    while i < ws_count {
                        if mg.workspaces[i].window_count > 0 {
                            let start = i;
                            while i + 1 < ws_count && mg.workspaces[i + 1].window_count > 0 {
                                i += 1;
                            }
                            let gy0 = y + ws_offsets[start];
                            let gy1 = y + ws_offsets[i] + ws_heights[i];
                            let gr = RectF::new(ind_x, gy0, ind_w, gy1 - gy0);
                            unsafe { dc.FillRoundedRectangle(&rrect(gr, ind_w * 0.5), &occ_br) };
                        }
                        i += 1;
                    }
                }

                // Elastic trailing active indicator capsule (`ActiveIndicator.qml`)!
                let ind_y = y + ws_trail.start.value.clamp(0., ws_pill_h - dp(16.));
                let ind_h = (y + ws_trail.end.value - ind_y).clamp(dp(16.), (pill_r.bottom() - ind_y).max(dp(16.)));
                let ind_rect = RectF::new(ind_x, ind_y, ind_w, ind_h);
                if let Some(layers) = layers.as_deref_mut() {
                    layers.workspace = Some(WorkspaceInk {
                        bounds: RectF::new(ind_x, y, ind_w, ws_pill_h),
                        scale, rows: Vec::with_capacity(ws_count), fill: pal.primary, ink: pal.on_primary,
                    });
                } else {
                    // Offscreen exports draw the settled bar in a single pass.
                    let ind_br = brush(dc, pal.primary)?;
                    unsafe { dc.FillRoundedRectangle(&rrect(ind_rect, ind_w * 0.5), &ind_br) };
                }

                // Exact original Caelestia workspaces: ZERO numbers — Pac-Man + dots + running app icon!
                let cx = ind_x + ind_w * 0.5;
                for i in 0..ws_count {
                    let iy = y + ws_offsets[i];
                    let ih = ws_heights[i];
                    highlight(out_hits.len(), RectF::new(ind_x, iy, ind_w, ih), pal.primary);
                    let (ws_name, occupied, is_active, first_proc) = if let Some(mg) = mon_glaze {
                        let w = &mg.workspaces[i];
                        (
                            w.name.clone(),
                            w.window_count > 0,
                            i == active_idx,
                            w.window_processes.first().map(|s| s.as_str()),
                        )
                    } else {
                        ((i + 1).to_string(), i == 0, i == 0, None)
                    };

                    let has_app = !compact && first_proc.is_some();
                    let top_cy = if has_app { iy + dp(11.0) } else { iy + ih * 0.5 };
                    if let Some(layer) = layers.as_deref_mut().and_then(|l| l.workspace.as_mut()) {
                        layer.rows.push((RectF::new(ind_x, iy, ind_w, ih), first_proc.filter(|_| !compact).map(app_category_icon)));
                    }
                    let covered_by_pill = !retained && top_cy >= ind_y && top_cy <= ind_y + ind_h;

                    if covered_by_pill {
                        let _ = draw_pacman(dc, cx, top_cy, dp(5.2), pal.on_primary);
                    } else if occupied || (!retained && is_active) {
                        let _ = draw_pacman(dc, cx, top_cy, dp(4.4), pal.on_surface);
                    } else {
                        let dot_r = dp(2.8);
                        let dot_br = brush(dc, pal.outline.with_alpha(0.55))?;
                        unsafe {
                            dc.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: Vector2::new(cx, top_cy),
                                    radiusX: dot_r,
                                    radiusY: dot_r,
                                },
                                &dot_br,
                            );
                        }
                    }

                    if let Some(proc_name) = first_proc.filter(|_| !compact) {
                        let app_cy = iy + dp(28.0);
                        let app_covered = !retained && app_cy >= ind_y && app_cy <= ind_y + ind_h;
                        let app_col = if app_covered {
                            pal.on_primary
                        } else {
                            pal.on_surface_variant
                        };
                        draw_text(
                            dc, fonts, app_category_icon(proc_name), FAMILY_ICONS, dp(13.5),
                            FontEngine::weight_normal(),
                            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            RectF::new(ind_x, iy + dp(19.0), ind_w, dp(17.0)), app_col, false,
                        )?;
                    }

                    out_hits.push(HitRegion {
                        rect: RectF::new(0.0, iy, bar_w_px, ih),
                        action: BarHitAction::Workspace(ws_name),
                        center_y: iy + ih * 0.5,
                    });
                }
                y += ws_pill_h + mod_spacing;
            }
            "active_window" => {
                if active_win_h < dp(24.) { y += active_win_h + mod_spacing; continue; }
                let (icon_name, title) = match snap.glaze.focused_window {
                    Some(ref fw) => (app_category_icon(&fw.process_name), fw.title.as_str()),
                    None => ("desktop_windows", "Desktop"),
                };
                let text_avail = (active_win_h - dp(32.)).max(0.);
                let title_size = dp(if compact { 12. } else { 14. });
                let mut metrics = Default::default();
                if text_avail > dp(16.) {
                    let format = fonts.create_format(FAMILY_SANS,title_size,FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,false)?;
                    let layout = fonts.layout(&format,title,text_avail,inner_w)?;
                    unsafe { layout.GetMetrics(&mut metrics)?; }
                }
                let content_h = (dp(32.) + metrics.width).min(active_win_h);
                let top = y + (active_win_h - content_h) * 0.5;
                let r = RectF::new(left_x, top, inner_w, content_h);
                highlight(out_hits.len(),r,pal.primary);
                let icon_r = RectF::new(left_x, top + dp(2.), inner_w, dp(22.0));
                draw_text(
                    dc, fonts, icon_name, FAMILY_ICONS, dp(18.0),
                    FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    icon_r, pal.on_surface_variant, false,
                )?;

                // Rotated 90-degree vertical title below icon (exact Caelestia ActiveWindow.qml!)
                if text_avail > dp(16.0) {
                    let cx = left_x + inner_w * 0.5;
                    let ty = top + dp(27.0);
                    unsafe {
                        // Rotate 90 deg CW around (cx, ty) so text runs downward along the bar
                        let rot = Matrix3x2 {
                            M11: 0.0,
                            M12: 1.0,
                            M21: -1.0,
                            M22: 0.0,
                            M31: cx + offset.x as f32,
                            M32: ty + offset.y as f32,
                        };
                        dc.SetTransform(&rot);
                    }
                    let rot_rect = RectF::new(0.0, -inner_w * 0.5, text_avail, inner_w);
                    draw_text(
                        dc, fonts, title, FAMILY_SANS, title_size,
                        FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        rot_rect, pal.on_surface_variant, false,
                    )?;
                    unsafe {
                        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
                    }
                }
                out_hits.push(HitRegion {
                    rect: RectF::new(0.0, top, bar_w_px, r.h),
                    action: BarHitAction::ActiveWindow,
                    center_y: top + r.h * 0.5,
                });
                y += active_win_h + mod_spacing;
            }
            "tray" => {
                if tray_h > 0.0 {
                    let pill_r = RectF::new(left_x, y, inner_w, tray_h);
                    let bg = brush(dc, pill_bg.with_alpha(0.32))?;
                    unsafe { dc.FillRoundedRectangle(&rrect(pill_r, inner_w * 0.5), &bg) };

                    let mut ty = y + dp(4.0);
                    for (i, icon) in snap.tray_icons.iter().take(tray_inline).enumerate() {
                        let ir = RectF::new(left_x + (inner_w - tray_item_sz) * 0.5, ty, tray_item_sz, tray_item_sz);
                        highlight(out_hits.len(),RectF::new(left_x,ty,inner_w,ir.h),pal.primary);
                        if let Some((w, h, bgra)) = icon.icon_bgra.as_deref() {
                            let pad = dp(2.0);
                            let dst = RectF::new(ir.x + pad, ir.y + pad, ir.w - pad * 2.0, ir.h - pad * 2.0);
                            let _ = draw_bgra_bitmap(dc, *w, *h, bgra, dst);
                        }
                        out_hits.push(HitRegion {
                            rect: RectF::new(0.0, ty, bar_w_px, tray_item_sz),
                            action: BarHitAction::TrayIcon(i),
                            center_y: ty + tray_item_sz * 0.5,
                        });
                        ty += tray_item_sz + tray_gap;
                    }
                    if has_tray_overflow {
                        let ov_r = RectF::new(left_x, ty, inner_w, tray_item_sz);
                        highlight(out_hits.len(),ov_r,pal.primary);
                        draw_text(
                            dc, fonts, "more_horiz", FAMILY_ICONS, dp(14.0),
                            FontEngine::weight_normal(),
                            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ov_r,
                            pal.on_surface_variant,
                            false,
                        )?;
                        out_hits.push(HitRegion {
                            rect: RectF::new(0.0, ty, bar_w_px, tray_item_sz + dp(5.0)),
                            action: BarHitAction::TrayOverflow,
                            center_y: ty + tray_item_sz * 0.5,
                        });
                    }
                    y += tray_h + mod_spacing;
                }
            }
            "clock" => {
                let st = unsafe { GetLocalTime() };
                let hour = if snap.config.bar.clock_24h {
                    st.wHour
                } else {
                    match st.wHour % 12 {
                        0 => 12,
                        h => h,
                    }
                };
                let hh = format!("{:02}", hour);
                let mm = format!("{:02}", st.wMinute);
                highlight(out_hits.len(),RectF::new(left_x,y,inner_w,clock_h),pal.primary);
                let mut cy = y;
                if snap.config.bar.clock_show_icon && !compact {
                    draw_text(
                        dc, fonts, "calendar_month", FAMILY_ICONS, dp(16.0),
                        FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(left_x, cy, inner_w, dp(20.0)), pal.secondary, false,
                    )?;
                    cy += dp(20.0);
                }
                draw_text(
                    dc, fonts, &hh, FAMILY_RUBIK, dp(15.0),
                    FontEngine::weight_semibold(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(left_x, cy, inner_w, dp(19.0)), pal.on_surface, false,
                )?;
                draw_text(
                    dc, fonts, &mm, FAMILY_RUBIK, dp(15.0),
                    FontEngine::weight_semibold(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(left_x, cy + dp(16.0), inner_w, dp(19.0)), pal.on_surface_variant, false,
                )?;
                if snap.config.bar.clock_show_seconds {
                    let ss = format!("{:02}", st.wSecond);
                    draw_text(
                        dc, fonts, &ss, FAMILY_RUBIK, dp(11.0),
                        FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(left_x, cy + dp(34.0), inner_w, dp(14.0)), pal.outline, false,
                    )?;
                }
                out_hits.push(HitRegion {
                    rect: RectF::new(0.0, y, bar_w_px, clock_h),
                    action: BarHitAction::Clock,
                    center_y: y + clock_h * 0.5,
                });
                y += clock_h + mod_spacing;
            }
            "status_icons" => {
                if status_h > 0.0 {
                    let pill_r = RectF::new(left_x, y, inner_w, status_h);
                    let bg = brush(dc, pill_bg)?;
                    unsafe { dc.FillRoundedRectangle(&rrect(pill_r, inner_w * 0.5), &bg) };

                    let mut sy = y + st_pad;
                    for &id in &visible_status {
                        let ir = RectF::new(left_x, sy, inner_w, st_item_h);
                        highlight(out_hits.len(),RectF::new(left_x + dp(4.),sy - dp(2.),inner_w - dp(8.),st_item_h + dp(4.)),pal.primary);
                        let (glyph, pop) = match id {
                            "lock_status" => ("keyboard_capslock", PopoutKind::None),
                            "audio" => (volume_icon(snap.audio.volume, snap.audio.muted), PopoutKind::Audio),
                            "microphone" => (if snap.audio.mic_muted { "mic_off" } else { "mic" }, PopoutKind::Audio),
                            "network" => (network_icon(snap.network), PopoutKind::Network),
                            "bluetooth" => (if snap.bluetooth.powered { "bluetooth" } else { "bluetooth_disabled" }, PopoutKind::Bluetooth),
                            "battery" => (battery_icon(snap.battery), PopoutKind::Battery),
                            _ => ("circle", PopoutKind::None),
                        };
                        let ic_col = if (id == "audio" && snap.audio.muted)
                            || (id == "microphone" && snap.audio.mic_muted)
                            || (id == "battery" && snap.battery.percent <= 20 && !snap.battery.charging)
                        {
                            pal.error
                        } else {
                            pal.secondary
                        };
                        draw_text(
                            dc, fonts, glyph, FAMILY_ICONS, dp(19.0),
                            FontEngine::weight_normal(),
                            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ir, ic_col, false,
                        )?;
                        out_hits.push(HitRegion {
                            rect: RectF::new(0.0, sy, bar_w_px, st_item_h),
                            action: BarHitAction::Status(pop),
                            center_y: sy + st_item_h * 0.5,
                        });
                        sy += st_item_h + st_gap;
                    }
                    y += status_h + mod_spacing;
                }
            }
            "power" => {
                let r = RectF::new(left_x, y, inner_w, dp(32.0));
                highlight(out_hits.len(),r,pal.error);
                draw_text(
                    dc, fonts, "power_settings_new", FAMILY_ICONS, dp(19.0),
                    FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    r, pal.error, false,
                )?;
                out_hits.push(HitRegion {
                    rect: RectF::new(0.0, y, bar_w_px, r.h),
                    action: BarHitAction::Power,
                    center_y: y + r.h * 0.5,
                });
                y += r.h + mod_spacing;
            }
            _ => {}
        }
    }

    if let Some(layers) = layers {
        layers.highlights = highlights;
    }
    Ok(())
}

// ============================================================================
// Panel Content Renderers (Popouts, OSD, Session, Dashboard, Notifications)
// ============================================================================

mod panels;
mod playback;
pub use playback::PlaybackMotion;
pub use panels::{draw_notifications_panel, draw_osd_panel, draw_popout_panel, draw_session_panel, popout_size, Hover};

use super::dashboard::Dashboard;

pub fn draw_dashboard_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    update_left: i32,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    dashboard: &Dashboard,
    cache: &DashboardCache,
    playback: &PlaybackMotion,
    cal_month_offset: i32,
    viz_phase: f32,
    audio_peak: f32,
    smooth_cpu: f32,
    smooth_ram: f32,
    smooth_disk: f32,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    out_hits.clear();
    let pal = snap.palette;
    let frame = dashboard.frame();
    let (w, h) = dashboard.size();
    let scale = dashboard.scale;
    let active_tab = dashboard.tab();
    let dp = |v: f32| v * scale;
    let pad = dp(14.0);
    let gap = dp(12.0);
    let card_bg = pal.layer_surface(
        pal.surface_container,
        snap.config.appearance.surface_opacity,
        snap.config.appearance.layer_opacity,
        snap.wall_luminance,
    );
    let card_rim = pal.outline_variant.with_alpha(0.22);

    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
    }

    // --- Top Tab Bar (exact upstream `Tabs.qml`: icon above label + sliding primary bar + 1dp divider) ---
    let tabs_meta = [
        ("dashboard", "Dashboard"),
        ("queue_music", "Media"),
        ("speed", "Performance"),
        ("cloud", "Weather"),
    ];
    let inner_w = w - pad * 2.0;
    let tab_bar_y = dp(8.0);
    let tab_h = dp(52.0);
    let tab_w = inner_w / tabs_meta.len() as f32;
    for (ti, (glyph, label)) in tabs_meta.iter().enumerate() {
        let tr = RectF::new(pad + ti as f32 * tab_w, tab_bar_y, tab_w, tab_h);
        if tr.right() + 2. <= update_left as f32 {
            out_hits.push(PanelHitRegion { rect: tr, action: PanelClickAction::DashTab(ti as u8) });
            continue;
        }
        let label_width = dp(144.).min(tab_w);
        let label_x = tr.x + (tr.w - label_width) * 0.5;
        let is_cur = active_tab as usize == ti;
        let is_hov = hovered_panel_idx == Some(out_hits.len());
        if is_hov && !is_cur {
            let hb = brush(dc, pal.on_surface.with_alpha(0.06))?;
            unsafe { dc.FillRoundedRectangle(&rrect(RectF::new(tr.x + dp(10.0), tr.y, tr.w - dp(20.0), tr.h), dp(12.0)), &hb) };
        }
        let col_t = if is_cur { pal.primary } else if is_hov { pal.on_surface } else { pal.on_surface_variant };
        draw_text(
            dc, fonts, glyph, FAMILY_ICONS, dp(22.0),
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(label_x, tr.y + dp(1.0), label_width, dp(26.0)), col_t, false,
        )?;
        draw_text(
            dc, fonts, label, FAMILY_SANS, dp(14.0),
            if is_cur { FontEngine::weight_semibold() } else { FontEngine::weight_medium() },
            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(label_x, tr.y + dp(27.0), label_width, dp(22.0)), col_t, false,
        )?;
        out_hits.push(PanelHitRegion { rect: tr, action: PanelClickAction::DashTab(ti as u8) });
    }
    // Exact Material 3 Primary Tab Indicator (`Tabs.qml`): top-rounded half-pill sitting FLUSH on the 1px divider!
    let sep_y = tab_bar_y + tab_h + dp(6.0);
    let sep_br = brush(dc, pal.outline_variant.with_alpha(0.55))?;
    unsafe { dc.FillRectangle(&rect_d2d(RectF::new(pad, sep_y, inner_w, dp(1.0))), &sep_br) };
    if !dashboard.page_snapshot {
        let underline = dashboard.underline();
        fill_top_rounded_rect(dc, underline, underline.h, pal.primary)?;
    }

    let body_y = sep_y + dp(14.0);
    let inner_h = (h - body_y - pad).max(dp(160.0));

    // Keep the header stationary and move consecutive pages together. A new
    // selection can reverse the slide from the exact position on screen.
    let draw_page = |active_tab: u8, hovered_panel_idx: Option<usize>, out_hits: &mut Vec<PanelHitRegion>| -> Result<()> {
        match active_tab {
            1 => {
                // === TAB 1: Exact Upstream `Media.qml` (BackgroundShapes + Rotating Cookie9Sided Cover + Real Live Audio Visualiser!) ===
                let card_r = RectF::new(pad, body_y, inner_w, inner_h);
                fill_m3_card(dc, card_r, dp(26.0), card_bg, card_rim, scale)?;

                // Upstream `BackgroundShapes.qml`: subtle drifting organic M3 scalloped shapes behind media
                unsafe { dc.PushAxisAlignedClip(&rect_d2d(card_r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                let bg_shapes: [(f32, f32, f32, usize, f32, Rgba); 6] = [
                    (0.12, 0.18, dp(42.0), 4, 0.14, pal.primary_container.with_alpha(0.13)),
                    (0.88, 0.20, dp(52.0), 9, 0.09, pal.secondary_container.with_alpha(0.14)),
                    (0.55, 0.14, dp(34.0), 6, 0.11, pal.tertiary_container.with_alpha(0.10)),
                    (0.76, 0.82, dp(46.0), 8, 0.12, pal.primary_container.with_alpha(0.11)),
                    (0.38, 0.85, dp(38.0), 4, 0.15, pal.secondary_container.with_alpha(0.12)),
                    (0.93, 0.62, dp(30.0), 7, 0.10, pal.outline_variant.with_alpha(0.10)),
                ];
                for (si, (fx, fy, rad, lobes, amp, col_s)) in bg_shapes.iter().enumerate() {
                    let drift_x = ((viz_phase * (0.14 + si as f32 * 0.03) + si as f32 * 1.7).sin()) * dp(18.0);
                    let drift_y = ((viz_phase * (0.11 + si as f32 * 0.025) + si as f32 * 2.3).cos()) * dp(14.0);
                    let sx = card_r.x + card_r.w * *fx + drift_x;
                    let sy = card_r.y + card_r.h * *fy + drift_y;
                    let rot = viz_phase * (if si % 2 == 0 { 0.18 } else { -0.15 }) + si as f32;
                    let _ = fill_m3_scalloped_shape(dc, sx, sy, *rad, *lobes, *amp, rot, *col_s);
                }
                unsafe { dc.PopAxisAlignedClip() };

                let left_cx = card_r.x + inner_w * 0.22;
                let left_cy = card_r.y + inner_h * 0.5;
                let art_r = dp(87.0).min(inner_h * 0.28);
                let cover_rot = viz_phase * 0.22;

                // Radial visualizer bars starting from the rotating Cookie9Sided contour,
                // modulated by REAL live WASAPI speaker peak amplitude (`audio_peak`)!
                let bars = 52usize;
                let max_bar_len = dp(48.0);
                let viz_br = brush(dc, pal.primary)?;
                let viz_dim = brush(dc, pal.secondary_container)?;
                let cap_style = cache.round_stroke(dc)?;
                let live_energy = if snap.media.playing {
                    (0.28 + audio_peak * 1.15).clamp(0.25, 1.0)
                } else {
                    0.08
                };
                for bi in 0..bars {
                    let ang = (bi as f32 / bars as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let contour_r = art_r * (1.0 + 0.085 * (9.0 * (ang - cover_rot)).cos()) + dp(7.0);
                    let wave = if snap.media.playing {
                        let f1 = (viz_phase * 4.2 + bi as f32 * 0.55).sin() * 0.5 + 0.5;
                        let f2 = (viz_phase * 7.1 - bi as f32 * 0.85).cos() * 0.5 + 0.5;
                        let f3 = (viz_phase * 2.5 + bi as f32 * 0.30).sin() * 0.5 + 0.5;
                        let band = f1 * 0.45 + f2 * 0.35 + f3 * 0.20;
                        (0.12 + 0.88 * band * live_energy).clamp(0.08, 1.0)
                    } else {
                        0.10
                    };
                    let len = dp(4.0) + max_bar_len * wave;
                    let p0 = Vector2::new(left_cx + contour_r * ang.cos(), left_cy + contour_r * ang.sin());
                    let p1 = Vector2::new(left_cx + (contour_r + len) * ang.cos(), left_cy + (contour_r + len) * ang.sin());
                    unsafe {
                        dc.DrawLine(p0, p1, if snap.media.playing { &viz_br } else { &viz_dim }, dp(3.5), cap_style);
                    }
                }

                // Rotating Material 3 Expressive `Cookie9Sided` scalloped cover art (`CoverVisualiser.qml:79`!)
                let cover_path = fill_m3_scalloped_shape(dc, left_cx, left_cy, art_r, 9, 0.085, cover_rot, pal.primary_container)?;
                if let Some(bitmap) = cache.album(dc, snap.media) {
                    let _ = draw_scalloped_bgra_bitmap(dc, bitmap, cover_path, left_cx, left_cy, art_r * (1.0 + 0.085));
                } else {
                    panels::vinyl(dc, cap_style, pal, left_cx, left_cy, art_r * 0.87, viz_phase)?;
                }

                // Right section: track title, artist, big expressive transport row, M3 volume slider
                let rx = card_r.x + inner_w * 0.43;
                let rw = (card_r.right() - rx - dp(32.0)).max(dp(180.0));
                let m_title = if snap.media.active { &snap.media.title } else { "Nothing playing" };
                let m_artist = if snap.media.active { &snap.media.artist } else { "Start playback in a media app" };
                draw_text(
                    dc, fonts, m_title, FAMILY_SANS, dp(21.0),
                    FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    RectF::new(rx, card_r.y + inner_h * 0.10, rw, dp(54.0)), pal.primary, true,
                )?;
                draw_text(
                    dc, fonts, m_artist, FAMILY_SANS, dp(13.0),
                    FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    RectF::new(rx, card_r.y + inner_h * 0.10 + dp(57.), rw, dp(22.0)), pal.secondary, false,
                )?;

                playback::transport(dc, pal, playback, Vector2::new(rx + rw * 0.5, card_r.y + inner_h * 0.45),
                    scale, false, hovered_panel_idx, out_hits)?;

                if let Some(timeline) = &snap.media.timeline {
                    let elapsed = timeline.elapsed();
                    let ratio = (elapsed / timeline.duration) as f32;
                    let y = card_r.y + inner_h * 0.62;
                    let track = RectF::new(rx + dp(24.), y, rw - dp(48.), dp(6.));
                    let rail = brush(dc, pal.surface_container_highest)?;
                    let ink = brush(dc, pal.primary)?;
                    let fill = RectF::new(track.x, y, track.w * ratio, track.h);
                    unsafe {
                        dc.FillRoundedRectangle(&rrect(track, dp(3.)), &rail);
                        dc.FillRoundedRectangle(&rrect(fill, dp(3.)), &ink);
                        dc.FillEllipse(&D2D1_ELLIPSE {
                            point: Vector2::new(fill.right(), y + dp(3.)), radiusX: dp(6.), radiusY: dp(6.),
                        }, &ink);
                    }
                    for (x, secs) in [(track.x, elapsed), (track.right() - dp(64.), timeline.duration)] {
                        let t = secs as u64;
                        draw_text(dc, fonts, &format!("{}:{:02}", t/60, t%60), FAMILY_RUBIK, dp(13.),
                            FontEngine::weight_medium(), if x == track.x { DWRITE_TEXT_ALIGNMENT_LEADING }
                            else { windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING },
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(x,y+dp(14.),dp(64.),dp(20.)),pal.secondary,false)?;
                    }
                } else if snap.media.active && !snap.media.album.is_empty() {
                    draw_text(dc, fonts, &snap.media.album, FAMILY_SANS, dp(14.), FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(rx,card_r.y + inner_h * 0.61,rw,dp(28.)),pal.secondary,false)?;
                }
                let vol_r = RectF::new(rx + dp(10.0), card_r.bottom() - dp(75.0), rw - dp(20.0), dp(60.0));
                panels::media_slider(dc, fonts, snap, vol_r, scale, Hover {index:hovered_panel_idx, strength:1.}, out_hits)?;
                return Ok(());
            }
            2 => {
                let batt_w = if snap.battery.present { dp(112.) } else { 0. };
                let main_w = if batt_w > 0. { inner_w - batt_w - gap } else { inner_w };
                let gauges = snap.gauges;
                let metrics = [
                    ("Memory", "memory_alt", smooth_ram, pal.tertiary,
                        format!("{:.1} / {:.0} GiB", gauges.ram_used_gb, gauges.ram_total_gb)),
                    ("Processor", "memory", smooth_cpu, pal.primary, "CPU usage".into()),
                    ("Storage", "hard_drive", smooth_disk, pal.secondary,
                        format!("{:.0} / {:.0} GiB", gauges.disk_used_gb, gauges.disk_total_gb)),
                ];
                let slot = main_w / 3.;
                let lower_y = body_y + inner_h - dp(88.);
                let cy = body_y + (lower_y - body_y - gap) * 0.5;
                for (i, (label,glyph,pct,accent,detail)) in metrics.into_iter().enumerate() {
                    let cx = pad + slot * (i as f32 + 0.5);
                    let radius = (slot * 0.44).min(cy - body_y - dp(6.)) * if i == 1 { 1. } else { 0.90 };
                    let size = if i == 1 { 33. } else { 27. };
                    draw_m3_segmented_arc(
                        dc, cache.round_stroke(dc)?, cx, cy, radius, dp(8.), 120., 300.,
                        pct / 100., accent, pal.surface_container_highest,
                    )?;
                    let caption = |y, h| RectF::new(cx-radius,cy+dp(y),radius*2.,dp(h));
                    draw_text(dc,fonts,label,FAMILY_SANS,dp(14.),FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,caption(-47.,21.),accent,false)?;
                    draw_text(dc,fonts,&format!("{pct:.0}%"),FAMILY_RUBIK,dp(size),FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,caption(-27.,52.),pal.on_surface,false)?;
                    draw_text(dc,fonts,&detail,FAMILY_SANS,dp(11.5),FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,caption(20.,21.),pal.on_surface_variant,false)?;
                    draw_text(dc,fonts,glyph,FAMILY_ICONS,dp(20.),FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(cx-dp(20.),cy+radius-dp(19.),dp(40.),dp(30.)),accent,false)?;
                }

                let lower_w = (main_w - gap) * 0.5;
                let hardware = RectF::new(pad,lower_y,lower_w,body_y+inner_h-lower_y);
                fill_m3_card(dc,hardware,dp(22.),card_bg,card_rim,scale)?;
                for (i,(icon,name)) in [("memory",&gauges.cpu_name),("desktop_windows",&gauges.gpu_name)].into_iter().enumerate() {
                    let y = hardware.y + dp(10. + i as f32 * 37.);
                    let badge = RectF::new(hardware.x+dp(14.),y,dp(30.),dp(30.));
                    let bg = brush(dc,pal.secondary_container)?;
                    unsafe { dc.FillRoundedRectangle(&rrect(badge,dp(21.)),&bg) };
                    draw_text(dc,fonts,icon,FAMILY_ICONS,dp(17.),FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,badge,pal.on_secondary_container,false)?;
                    draw_text(dc,fonts,name,FAMILY_SANS,dp(12.5),FontEngine::weight_medium(),
                        DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(badge.right()+dp(10.),y,lower_w-dp(68.),dp(30.)),pal.on_surface,false)?;
                }
                let net = RectF::new(hardware.right()+gap,lower_y,lower_w,hardware.h);
                draw_network_card(dc,fonts,pal,card_bg,card_rim,gauges,net,scale)?;
                if snap.battery.present {
                    let tank = RectF::new(pad + main_w + gap, body_y, batt_w, inner_h);
                    draw_battery_tank(dc, fonts, pal, snap.battery, tank, scale)?;
                }
                return Ok(());
            }
            3 => {
                return panels::draw_weather(dc, fonts, snap, RectF::new(pad, body_y, inner_w, inner_h), scale);
            }
            _ => {}
        }

        // === TAB 0: Exact Upstream `Dash.qml` 6-Card Bento ===
        let (left_area_w, media_w) = dashboard.overview_widths();
        let left = update_left as f32;
        let row0_h = dp(116.0).min(inner_h * 0.31);
        let row1_h = (inner_h - row0_h - gap).max(dp(140.0));
        let row1_y = body_y + row0_h + gap;

        // Weather and user information
        let wx_w = left_area_w * 0.40;
        let wx_rect = RectF::new(pad, body_y, wx_w, row0_h);
        if wx_rect.right() + 2. > left {
            panels::draw_weather_tile(dc, fonts, snap, wx_rect, scale)?;
        }

        let user_x = wx_rect.right() + gap;
        let user_rect = RectF::new(user_x, body_y, left_area_w - wx_w - gap, row0_h);
        if user_rect.right() + 2. > left {
            fill_m3_card(dc, user_rect, dp(20.), card_bg, card_rim, scale)?;
            panels::profile(dc, fonts, snap, user_rect, scale, cache, left)?;
        }

        // --- Row 1 Col 0: DateTime.qml ---
        let dt_w = dp(100.0);
        let dt_rect = RectF::new(pad, row1_y, dt_w, row1_h);
        if dt_rect.right() + 2. > left {
            fill_m3_card(dc, dt_rect, dp(20.0), card_bg, card_rim, scale)?;
            let st = unsafe { GetLocalTime() };
            let hour = if snap.config.bar.clock_24h {
                st.wHour
            } else {
                match st.wHour % 12 { 0 => 12, h => h }
            };
            let hh = format!("{:02}", hour);
            let mm = format!("{:02}", st.wMinute);
            let dow_names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            let day_tag = format!("{}, {}", dow_names.get(st.wDayOfWeek as usize).unwrap_or(&""), st.wDay);
            let dcy = dt_rect.y + row1_h * 0.45;
            draw_text(
                dc, fonts, &hh, FAMILY_RUBIK, dp(32.0),
                FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                RectF::new(dt_rect.x, dcy - dp(58.0), dt_w, dp(40.0)), pal.secondary, false,
            )?;
            draw_text(
                dc, fonts, "•••", FAMILY_RUBIK, dp(20.0),
                FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                RectF::new(dt_rect.x, dcy - dp(16.0), dt_w, dp(26.0)), pal.primary, false,
            )?;
            draw_text(
                dc, fonts, &mm, FAMILY_RUBIK, dp(32.0),
                FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                RectF::new(dt_rect.x, dcy + dp(12.0), dt_w, dp(40.0)), pal.secondary, false,
            )?;
            draw_text(
                dc, fonts, &day_tag, FAMILY_SANS, dp(14.0),
                FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                RectF::new(dt_rect.x, dt_rect.bottom() - dp(50.0), dt_w, dp(20.0)), pal.tertiary, false,
            )?;
        }

        // The three meters share a baseline.
        let res_w = dp(106.0);
        let res_x = pad + left_area_w - res_w;
        let res_rect = RectF::new(res_x, row1_y, res_w, row1_h);
        if res_rect.right() + 2. > left {
            fill_m3_card(dc, res_rect, dp(20.), card_bg, card_rim, scale)?;
            let meters = [
                ("memory", smooth_cpu, pal.primary),
                ("memory_alt", smooth_ram, pal.tertiary),
                ("hard_drive", smooth_disk, pal.secondary),
            ];
            for (i, (glyph, pct, accent)) in meters.into_iter().enumerate() {
                let x = res_rect.x + dp(8.) + i as f32 * dp(30.);
                let base = res_rect.bottom() - dp(46.);
                let height = base - res_rect.y - dp(44.);
                let fill_h = (height * (pct / 100.).clamp(0.,1.)).max(dp(3.));
                let rail = |y, h, c| -> Result<()> {
                    let pen = brush(dc, c)?;
                    unsafe { dc.FillRoundedRectangle(&rrect(RectF::new(x + dp(10.), y, dp(10.), h), dp(5.)), &pen) };
                    Ok(())
                };
                rail(base-height, height, pal.surface_container_highest)?;
                rail(base-fill_h, fill_h, accent)?;
                draw_text(dc, fonts, &format!("{pct:.0}%"), FAMILY_RUBIK, dp(10.5), FontEngine::weight_medium(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(x,res_rect.y+dp(14.),dp(30.),dp(20.)),accent,false)?;
                draw_text(dc, fonts, glyph, FAMILY_ICONS, dp(18.), FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(x,base+dp(10.),dp(30.),dp(22.)),accent,false)?;
            }
        }

        // --- Row 1 Col 1: Interactive Calendar.qml ---
        let cal_x = dt_rect.right() + gap;
        let cal_w = (res_x - cal_x - gap).max(dp(180.0));
        let cal_rect = RectF::new(cal_x, row1_y, cal_w, row1_h);
        fill_m3_card(dc, cal_rect, dp(20.0), card_bg, card_rim, scale)?;
        draw_calendar_card(dc, fonts, pal, cal_rect, scale, cal_month_offset, hovered_panel_idx, out_hits, left)?;

        // Now playing with timeline progress around the cover.
        let media_x = pad + left_area_w + gap;
        let media_rect = RectF::new(media_x, body_y, media_w, inner_h);
        fill_m3_card(dc, media_rect, dp(20.0), card_bg, card_rim, scale)?;

        let mcx = media_rect.x + media_w * 0.5;
        let art_diam = media_w - dp(60.0);
        let art_r = art_diam * 0.5;
        let art_cy = media_rect.y + dp(36.0) + art_r;

        let arc_r = art_r + dp(7.5);
        let prog_frac = snap.media.timeline.as_ref().map_or(0., |t| (t.elapsed() / t.duration) as f32);
        let style = cache.round_stroke(dc)?;
        draw_wavy_top_arc(
            dc, style, mcx, art_cy, arc_r, dp(4.5), prog_frac, viz_phase, snap.media.playing,
            pal.primary, pal.secondary_container,
        )?;

        let art_bg = brush(dc, pal.primary_container)?;
        unsafe {
            dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(mcx, art_cy), radiusX: art_r, radiusY: art_r }, &art_bg);
        }
        if let Some(bitmap) = cache.album(dc, snap.media) {
            let _ = draw_circular_bgra_bitmap(dc, bitmap, mcx, art_cy, art_r);
        } else {
            panels::vinyl(dc, style, pal, mcx, art_cy, art_r, viz_phase)?;
        }

        let m_title = if snap.media.active { &snap.media.title } else { "Nothing playing" };
        let m_artist = if snap.media.active { &snap.media.artist } else { "" };
        let text_y = art_cy + art_r + dp(22.0);
        draw_text(
            dc, fonts, m_title, FAMILY_SANS, dp(16.0),
            FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(media_rect.x + dp(14.0), text_y, media_w - dp(28.0), dp(44.0)), pal.primary, true,
        )?;
        draw_text(
            dc, fonts, m_artist, FAMILY_SANS, dp(13.5),
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            RectF::new(media_rect.x + dp(14.0), text_y + dp(49.0), media_w - dp(28.0), dp(22.0)), pal.secondary, false,
        )?;

        let control_y = media_rect.bottom() - dp(51.);
        playback::transport(dc, pal, playback, Vector2::new(mcx,control_y),
            scale, true, hovered_panel_idx, out_hits)?;

        // Large overview tiles are also direct links to their detail pages.
        let art_hit = RectF::new(media_rect.x, media_rect.y, media_rect.w, control_y - media_rect.y - dp(32.));
        for (area, target) in [(wx_rect, 3), (res_rect, 2), (art_hit, 1)] {
            if hovered_panel_idx == Some(out_hits.len()) {
                let highlight = brush(dc, pal.primary.with_alpha(0.08))?;
                unsafe { dc.FillRoundedRectangle(&rrect(area, dp(20.)), &highlight) };
            }
            out_hits.push(PanelHitRegion {rect:area, action:PanelClickAction::DashTab(target)});
        }
        Ok(())
    };

    let mut inactive_hits = Vec::new();
    for (index, left) in frame.left.into_iter().enumerate() {
        let Some(dx) = left else { continue };
        let page = index as u8;
        let interactive = page == active_tab && !dashboard.active();
        let hits = if interactive { &mut *out_hits } else { &mut inactive_hits };
        let result = unsafe {
            dc.PushAxisAlignedClip(&rect_d2d(RectF::new(0., body_y, w, inner_h + dp(1.))), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32 + dx, offset.y as f32));
            let result = draw_page(page, if interactive { hovered_panel_idx } else { None }, hits);
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.PopAxisAlignedClip();
            result
        };
        result?;
    }
    Ok(())
}

/// Velvet M3 card with whisper-thin specular `outlineVariant` rim highlight.
fn fill_m3_card(dc: &ID2D1DeviceContext, r: RectF, rad: f32, bg: Rgba, rim: Rgba, scale: f32) -> Result<()> {
    let br = brush(dc, bg)?;
    let rr = rrect(r, rad);
    unsafe { dc.FillRoundedRectangle(&rr, &br) };
    let rim_br = brush(dc, rim)?;
    unsafe { dc.DrawRoundedRectangle(&rr, &rim_br, (1.0 * scale).max(1.0), None) };
    Ok(())
}

/// Exact upstream `BatteryTank.qml`: rising liquid fill with dual-clipped inverted contrast text!
fn draw_battery_tank(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    batt: &BatteryState,
    r: RectF,
    scale: f32,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let rad = dp(20.0);
    let bg_br = brush(dc, pal.secondary_container)?;
    unsafe { dc.FillRoundedRectangle(&rrect(r, rad), &bg_br) };

    let pct_f = (batt.percent as f32 / 100.0).clamp(0.0, 1.0);
    let fill_h = (r.h * pct_f).max(dp(8.0));
    let fill_rect = RectF::new(r.x, r.bottom() - fill_h, r.w, fill_h);
    let status_txt = if batt.percent >= 99 {
        "Full"
    } else if batt.charging {
        "Charging"
    } else if batt.plugged_in {
        "Plugged in"
    } else {
        "Battery"
    };
    let pct_txt = format!("{}%", batt.percent);

    let draw_contents = |icon_c: Rgba, text_c: Rgba, sub_c: Rgba| -> Result<()> {
        let p = dp(12.0);
        draw_text(
            dc, fonts, battery_icon(batt), FAMILY_ICONS, dp(22.0),
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            RectF::new(r.x + p, r.y + p, r.w - p * 2.0, dp(26.0)), icon_c, false,
        )?;
        draw_text(
            dc, fonts, "Battery", FAMILY_SANS, dp(12.5),
            FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            RectF::new(r.x + p, r.y + p + dp(26.0), r.w - p * 2.0, dp(18.0)), text_c, false,
        )?;
        draw_text(
            dc, fonts, status_txt, FAMILY_SANS, dp(10.5),
            FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            RectF::new(r.x + p, r.bottom() - dp(54.0), r.w - p * 2.0, dp(16.0)), sub_c, false,
        )?;
        draw_text(
            dc, fonts, &pct_txt, FAMILY_RUBIK, dp(26.0),
            FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(r.x + dp(6.0), r.bottom() - dp(38.0), r.w - dp(12.0), dp(30.0)), text_c, false,
        )?;
        Ok(())
    };

    // Unfilled layer text
    draw_contents(pal.primary, pal.on_surface, pal.on_surface_variant)?;

    // Liquid fill + inverted contrast text clipped cleanly to the rounded tank + liquid rect!
    let factory = unsafe { dc.GetFactory()? };
    let liq_br = brush(dc, pal.secondary)?;
    let tank_geom = unsafe { factory.CreateRoundedRectangleGeometry(&rrect(r, rad))? };
    let mut params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_d2d(fill_rect),
        geometricMask: std::mem::ManuallyDrop::new(Some(tank_geom.into())),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { dc.PushLayer(&params, None) };
    unsafe { dc.FillRoundedRectangle(&rrect(fill_rect, dp(6.0)), &liq_br) };
    let res = draw_contents(pal.primary_container, pal.on_secondary, pal.on_secondary.with_alpha(0.8));
    unsafe {
        dc.PopLayer();
        // The binding uses ManuallyDrop for COM fields in this C struct.
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    res
}

/// Draws a crisp Material 3 Primary Tab Indicator: rounded top-left & top-right corners,
/// completely flat bottom edge sitting flush on top of the divider hairline.
fn fill_top_rounded_rect(
    dc: &ID2D1DeviceContext,
    r: RectF,
    rad: f32,
    col: Rgba,
) -> Result<()> {
    let rad = rad.min(r.h).min(r.w * 0.5).max(0.5);
    let factory = unsafe { dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let sz = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: rad, height: rad };
    unsafe {
        sink.BeginFigure(Vector2::new(r.x, r.bottom()), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(Vector2::new(r.x, r.y + rad));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(r.x + rad, r.y),
            size: sz,
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(Vector2::new(r.right() - rad, r.y));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(r.right(), r.y + rad),
            size: sz,
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(Vector2::new(r.right(), r.bottom()));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    }
    let br = brush(dc, col)?;
    unsafe { dc.FillGeometry(&path, &br, None) };
    Ok(())
}

/// Draws the iconic Caelestia Pac-Man workspace emblem (crisp vector circle with 74° mouth wedge).
fn draw_pacman(
    dc: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    r: f32,
    col: Rgba,
) -> Result<()> {
    let factory = unsafe { dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let mouth = 37.0f32.to_radians();
    let p_top = Vector2::new(cx + r * mouth.cos(), cy - r * mouth.sin());
    let p_bot = Vector2::new(cx + r * mouth.cos(), cy + r * mouth.sin());
    unsafe {
        sink.BeginFigure(Vector2::new(cx, cy), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p_bot);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p_top,
            size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_LARGE,
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    }
    let br = brush(dc, col)?;
    unsafe { dc.FillGeometry(&path, &br, None) };
    Ok(())
}

/// Draws a BGRA bitmap clipped cleanly to a rounded rectangle (used for live ActiveWindow preview).
fn draw_rounded_bgra_bitmap(
    dc: &ID2D1DeviceContext,
    w: u32,
    h: u32,
    bgra: &[u8],
    dst: RectF,
    rad: f32,
) -> Result<()> {
    let factory = unsafe { dc.GetFactory()? };
    let clip_geom = unsafe { factory.CreateRoundedRectangleGeometry(&rrect(dst, rad))? };
    let mut params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_d2d(dst),
        geometricMask: std::mem::ManuallyDrop::new(Some(clip_geom.into())),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { dc.PushLayer(&params, None) };
    let res = draw_bgra_bitmap(dc, w, h, bgra, dst);
    unsafe {
        dc.PopLayer();
        // The binding uses ManuallyDrop for COM fields in this C struct.
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    res
}

/// Exact upstream `performance/NetworkCard.qml`: header + live dual-series area Sparkline + Down/Up rows!
fn draw_network_card(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    card_bg: Rgba,
    card_rim: Rgba,
    gauges: &SysGaugesState,
    r: RectF,
    scale: f32,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    fill_m3_card(dc, r, dp(22.0), card_bg, card_rim, scale)?;

    let p = dp(12.0);
    draw_text(
        dc, fonts, "swap_vert", FAMILY_ICONS, dp(16.0),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(r.x + p, r.y + dp(10.0), dp(18.0), dp(20.0)), pal.primary, false,
    )?;
    draw_text(
        dc, fonts, "Network", FAMILY_SANS, dp(13.5),
        FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(r.x + p + dp(20.0), r.y + dp(10.0), r.w - p * 2.0 - dp(20.0), dp(20.0)), pal.on_surface, false,
    )?;

    // Sparkline plot area
    let plot_r = RectF::new(r.x + dp(156.), r.y + p, r.w - dp(156.) - p, r.h - 2. * p);
    let plot_bg = brush(dc, pal.surface_container_lowest.with_alpha(0.55))?;
    unsafe { dc.FillRoundedRectangle(&rrect(plot_r, dp(10.0)), &plot_bg) };

    if gauges.net_down_hist.len() >= 2 {
        let max_v = gauges
            .net_down_hist
            .iter()
            .chain(gauges.net_up_hist.iter())
            .copied()
            .fold(1024.0f32, f32::max);
        let _ = draw_sparkline_series(dc, plot_r, &gauges.net_up_hist, max_v, pal.secondary, 0.16, dp(1.6));
        let _ = draw_sparkline_series(dc, plot_r, &gauges.net_down_hist, max_v, pal.tertiary, 0.22, dp(1.8));
    } else {
        draw_text(
            dc, fonts, "Collecting data…", FAMILY_SANS, dp(10.0),
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            plot_r, pal.outline, false,
        )?;
    }

    for (i, (glyph, speed, color)) in [
        ("download", gauges.net_down_bps, pal.tertiary),
        ("upload", gauges.net_up_bps, pal.secondary),
    ].into_iter().enumerate() {
        let y = r.y + dp(33. + i as f32 * 22.);
        draw_text(dc, fonts, glyph, FAMILY_ICONS, dp(15.), FontEngine::weight_normal(),
            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(r.x+p, y, dp(18.), dp(20.)), color, false)?;
        draw_text(dc, fonts, &format_net_speed(speed), FAMILY_MONO, dp(11.5), FontEngine::weight_medium(),
            DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(r.x+p+dp(22.), y, dp(116.), dp(20.)), color, false)?;
    }
    Ok(())
}

fn draw_sparkline_series(
    dc: &ID2D1DeviceContext,
    r: RectF,
    values: &[f32],
    max_v: f32,
    color: Rgba,
    fill_alpha: f32,
    stroke_w: f32,
) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let factory = unsafe { dc.GetFactory()? };
    let pad_x = 4.0f32;
    let pad_y = 4.0f32;
    let pw = (r.w - pad_x * 2.0).max(4.0);
    let ph = (r.h - pad_y * 2.0).max(4.0);
    let n = values.len();
    let pts: Vec<Vector2> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = r.x + pad_x + (i as f32 / (n - 1) as f32) * pw;
            let norm = (v / max_v.max(1.0)).clamp(0.0, 1.0);
            let y = r.y + pad_y + ph * (1.0 - norm);
            Vector2::new(x, y)
        })
        .collect();

    // Soft translucent area fill under line
    let fill_path = unsafe { factory.CreatePathGeometry()? };
    let fsink = unsafe { fill_path.Open()? };
    unsafe {
        fsink.BeginFigure(Vector2::new(pts[0].X, r.bottom() - 2.0), D2D1_FIGURE_BEGIN_FILLED);
        for &pt in &pts {
            fsink.AddLine(pt);
        }
        fsink.AddLine(Vector2::new(pts[n - 1].X, r.bottom() - 2.0));
        fsink.EndFigure(D2D1_FIGURE_END_CLOSED);
        fsink.Close()?;
    }
    let fbr = brush(dc, color.with_alpha(fill_alpha))?;
    unsafe { dc.FillGeometry(&fill_path, &fbr, None) };

    // Crisp stroke line
    let line_path = unsafe { factory.CreatePathGeometry()? };
    let lsink = unsafe { line_path.Open()? };
    unsafe {
        lsink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        for &pt in &pts[1..] {
            lsink.AddLine(pt);
        }
        lsink.EndFigure(D2D1_FIGURE_END_OPEN);
        lsink.Close()?;
    }
    let sbr = brush(dc, color)?;
    unsafe { dc.DrawGeometry(&line_path, &sbr, stroke_w, None) };
    Ok(())
}

fn format_net_speed(bps: f32) -> String {
    if bps >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.0} B/s", bps.max(0.0))
    }
}

// Submit the original vertices in batches instead of calling COM for every edge.
fn add_polyline(
    sink: &windows::Win32::Graphics::Direct2D::ID2D1GeometrySink,
    count: usize,
    point: impl Fn(usize) -> Vector2,
) {
    let mut points = [Vector2::default(); 128];
    for start in (0..count).step_by(points.len()) {
        let len = (count - start).min(points.len());
        for (i, dst) in points[..len].iter_mut().enumerate() {
            *dst = point(start + i);
        }
        unsafe { sink.AddLines(&points[..len]) };
    }
}

/// Builds a smooth polar-modulated Material 3 Expressive scalloped shape (`Cookie4/9`, `Sunny`, `SoftBurst`, `Gem`).
fn build_m3_scalloped_path(
    dc: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    lobes: usize,
    amp: f32,
    rot_rad: f32,
) -> Result<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    let factory = unsafe { dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let steps = (lobes * 14).max(72);
    unsafe {
        let point = |i: usize| {
            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
            let r = radius * (1.0 + amp * (lobes as f32 * (ang - rot_rad)).cos());
            Vector2::new(cx + r * ang.cos(), cy + r * ang.sin())
        };
        sink.BeginFigure(point(0), D2D1_FIGURE_BEGIN_FILLED);
        add_polyline(&sink, steps - 1, |i| point(i + 1));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    }
    Ok(path)
}

fn fill_m3_scalloped_shape(
    dc: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    lobes: usize,
    amp: f32,
    rot_rad: f32,
    color: Rgba,
) -> Result<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    let path = build_m3_scalloped_path(dc, cx, cy, radius, lobes, amp, rot_rad)?;
    let br = brush(dc, color)?;
    unsafe { dc.FillGeometry(&path, &br, None) };
    Ok(path)
}

fn draw_scalloped_bgra_bitmap(
    dc: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    clip_geom: windows::Win32::Graphics::Direct2D::ID2D1PathGeometry,
    cx: f32,
    cy: f32,
    max_r: f32,
) -> Result<()> {
    let mut params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_d2d(RectF::new(cx - max_r, cy - max_r, max_r * 2.0, max_r * 2.0)),
        geometricMask: std::mem::ManuallyDrop::new(Some(clip_geom.into())),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { dc.PushLayer(&params, None) };
    let res = draw_bitmap(dc, bitmap, RectF::new(cx - max_r, cy - max_r, max_r * 2.0, max_r * 2.0));
    unsafe {
        dc.PopLayer();
        // The binding uses ManuallyDrop for COM fields in this C struct.
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    res
}

/// Exact upstream `CircularProgress.qml`: active arc + expressive gap + `secondaryContainer` remaining track!
fn draw_m3_segmented_arc(
    dc: &ID2D1DeviceContext,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    radius: f32,
    stroke: f32,
    start_deg: f32,
    sweep_deg: f32,
    frac: f32,
    fg_col: Rgba,
    bg_col: Rgba,
) -> Result<()> {
    let factory = unsafe { dc.GetFactory()? };
    let frac = frac.clamp(0., 1.);
    let gap_deg = ((stroke * 1.9) / radius.max(1.0)).to_degrees();
    let active_sweep = sweep_deg * frac;
    let gap_deg = if active_sweep > 1. { gap_deg } else { 0. };
    let rem_start = start_deg + active_sweep + gap_deg;
    let rem_sweep = sweep_deg * (1.0 - frac) - gap_deg * if sweep_deg < 359.0 { 1.0 } else { 2.0 };

    let draw_seg = |s_deg: f32, sw_deg: f32, c: Rgba| -> Result<()> {
        if sw_deg <= 1.0 {
            return Ok(());
        }
        let a0 = s_deg.to_radians();
        let a1 = (s_deg + sw_deg.min(358.0)).to_radians();
        let path = unsafe { factory.CreatePathGeometry()? };
        let sink = unsafe { path.Open()? };
        unsafe {
            sink.BeginFigure(
                Vector2::new(cx + radius * a0.cos(), cy + radius * a0.sin()),
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2::new(cx + radius * a1.cos(), cy + radius * a1.sin()),
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if sw_deg > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
        }
        let br = brush(dc, c)?;
        unsafe { dc.DrawGeometry(&path, &br, stroke, style) };
        Ok(())
    };

    if rem_sweep > 2.0 {
        draw_seg(rem_start, rem_sweep, bg_col)?;
    }
    draw_seg(start_deg, active_sweep, fg_col)?;
    Ok(())
}

/// Exact upstream `CircularProgress.qml` (`wavy: true`): rippling sinusoidal active arc + segmented track!
fn draw_wavy_top_arc(
    dc: &ID2D1DeviceContext,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    radius: f32,
    stroke: f32,
    frac: f32,
    phase: f32,
    playing: bool,
    fg_col: Rgba,
    bg_col: Rgba,
) -> Result<()> {
    let factory = unsafe { dc.GetFactory()? };
    let frac = frac.clamp(0.0, 1.0);
    let gap_rad = (stroke * 1.9) / radius.max(1.0);
    let a_start = -std::f32::consts::PI;
    let a_active_end = a_start + std::f32::consts::PI * frac;

    // Remaining smooth track arc
    let rem_start = if frac > 0.01 { a_active_end + gap_rad } else { a_start };
    if rem_start < -0.02 {
        let path = unsafe { factory.CreatePathGeometry()? };
        let sink = unsafe { path.Open()? };
        unsafe {
            sink.BeginFigure(
                Vector2::new(cx + radius * rem_start.cos(), cy + radius * rem_start.sin()),
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2::new(cx + radius, cy),
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
        }
        let br = brush(dc, bg_col)?;
        unsafe { dc.DrawGeometry(&path, &br, stroke, style) };
    }

    // Active wavy sinusoidal arc (`waveFrequency = 8`, smooth ripple while playing!)
    if frac > 0.01 {
        let amp = if playing { stroke * 0.42 } else { 0.0 };
        let steps = 48usize;
        let path = unsafe { factory.CreatePathGeometry()? };
        let sink = unsafe { path.Open()? };
        unsafe {
            let point = |i: usize| {
                let u = i as f32 / steps as f32;
                let a = a_start + (a_active_end - a_start) * u;
                let env = (u * std::f32::consts::PI).sin().max(0.0).powf(0.45);
                let wave = amp * env * (u * 8.0 * std::f32::consts::TAU - phase * 3.2).sin();
                let r = radius + wave;
                Vector2::new(cx + r * a.cos(), cy + r * a.sin())
            };
            sink.BeginFigure(point(0), D2D1_FIGURE_BEGIN_HOLLOW);
            add_polyline(&sink, steps, |i| point(i + 1));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
        }
        let br = brush(dc, fg_col)?;
        unsafe { dc.DrawGeometry(&path, &br, stroke, style) };
    }
    Ok(())
}

fn draw_circular_bgra_bitmap(
    dc: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    cx: f32,
    cy: f32,
    r: f32,
) -> Result<()> {
    let factory = unsafe { dc.GetFactory()? };
    let clip_geom = unsafe {
        factory.CreateEllipseGeometry(&D2D1_ELLIPSE {
            point: Vector2::new(cx, cy),
            radiusX: r,
            radiusY: r,
        })?
    };
    let mut params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_d2d(RectF::new(cx - r, cy - r, r * 2.0, r * 2.0)),
        geometricMask: std::mem::ManuallyDrop::new(Some(clip_geom.into())),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { dc.PushLayer(&params, None) };
    let res = draw_bitmap(dc, bitmap, RectF::new(cx - r, cy - r, r * 2.0, r * 2.0));
    unsafe {
        dc.PopLayer();
        // The binding uses ManuallyDrop for COM fields in this C struct.
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    res
}

fn draw_calendar_card(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    r: RectF,
    scale: f32,
    month_offset: i32,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
    update_left: f32,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    // Interactive `<  Month Year  >` header matching upstream `Calendar.qml`
    let nav_y = r.y + dp(8.0);
    let nav_sz = dp(30.0);
    let prev_r = RectF::new(r.x + dp(10.0), nav_y, nav_sz, nav_sz);
    let next_r = RectF::new(r.right() - dp(10.0) - nav_sz, nav_y, nav_sz, nav_sz);
    let title_r = RectF::new(prev_r.right() + dp(4.0), nav_y, next_r.x - prev_r.right() - dp(8.0), nav_sz);

    // The transport indexes follow the calendar controls even on media-only frames.
    let first = out_hits.len();
    out_hits.extend([
        PanelHitRegion { rect: prev_r, action: PanelClickAction::CalendarPrev },
        PanelHitRegion { rect: title_r, action: PanelClickAction::CalendarToday },
        PanelHitRegion { rect: next_r, action: PanelClickAction::CalendarNext },
    ]);
    if r.right() + 2. <= update_left {
        return Ok(());
    }

    let st = unsafe { GetLocalTime() };
    let total_m = (st.wYear as i32) * 12 + (st.wMonth as i32 - 1) + month_offset;
    let disp_year = total_m.div_euclid(12);
    let disp_month = (total_m.rem_euclid(12) + 1) as u32;
    let months = ["", "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let header = format!("{} {}", months.get(disp_month as usize).unwrap_or(&""), disp_year);

    if hovered_panel_idx == Some(first) {
        let hb = brush(dc, pal.primary.with_alpha(0.14))?;
        unsafe { dc.FillRoundedRectangle(&rrect(prev_r, nav_sz * 0.5), &hb) };
    }
    draw_text(
        dc, fonts, "chevron_left", FAMILY_ICONS, dp(16.0),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        prev_r, pal.on_surface_variant, false,
    )?;

    if hovered_panel_idx == Some(first + 1) && month_offset != 0 {
        let hb = brush(dc, pal.primary.with_alpha(0.14))?;
        unsafe { dc.FillRoundedRectangle(&rrect(title_r, dp(12.0)), &hb) };
    }
    draw_text(
        dc, fonts, &header, FAMILY_SANS, dp(15.0),
        FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        title_r, pal.primary, false,
    )?;

    if hovered_panel_idx == Some(first + 2) {
        let hb = brush(dc, pal.primary.with_alpha(0.14))?;
        unsafe { dc.FillRoundedRectangle(&rrect(next_r, nav_sz * 0.5), &hb) };
    }
    draw_text(
        dc, fonts, "chevron_right", FAMILY_ICONS, dp(16.0),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        next_r, pal.on_surface_variant, false,
    )?;

    let days_hdr = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let grid_x = r.x + dp(12.0);
    let cell_w = (r.w - dp(24.0)) / 7.0;
    let mut gy = r.y + dp(43.0);
    for (i, d) in days_hdr.iter().enumerate() {
        draw_text(
            dc, fonts, d, FAMILY_SANS, dp(12.5),
            FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(grid_x + i as f32 * cell_w, gy, cell_w, dp(19.0)), pal.on_surface_variant, false,
        )?;
    }
    gy += dp(25.0);

    let days_in_m = days_in_month(disp_year, disp_month);
    let first_dow = weekday_of_date(disp_year, disp_month, 1);
    let rows = (first_dow + days_in_m as usize).div_ceil(7);
    let cell_h = (r.bottom() - gy - dp(12.0)) / rows as f32;

    for day in 1..=days_in_m {
        let slot = first_dow + (day as usize - 1);
        let col_i = slot % 7;
        let row_i = slot / 7;
        let cr = RectF::new(grid_x + col_i as f32 * cell_w, gy + row_i as f32 * cell_h, cell_w, cell_h);
        let is_today = month_offset == 0 && day == st.wDay as u32;
        if is_today {
            let p_br = brush(dc, pal.primary)?;
            let sz = (cell_h.min(cell_w) - dp(2.0)).min(dp(34.));
            let pill = RectF::new(cr.x + (cr.w - sz) * 0.5, cr.y + (cr.h - sz) * 0.5, sz, sz);
            unsafe { dc.FillRoundedRectangle(&rrect(pill, sz * 0.5), &p_br) };
        }
        draw_text(
            dc, fonts, &day.to_string(), FAMILY_SANS, dp(14.0),
            if is_today { FontEngine::weight_bold() } else { FontEngine::weight_normal() },
            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            cr, if is_today { pal.on_primary } else { pal.on_surface }, false,
        )?;
    }
    Ok(())
}

/// Sakamoto's algorithm: returns `0 = Sunday .. 6 = Saturday` for any Gregorian date.
fn weekday_of_date(y: i32, m: u32, d: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut yr = y;
    if m < 3 {
        yr -= 1;
    }
    ((yr + yr / 4 - yr / 100 + yr / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7)) as usize
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn volume_icon(vol: f32, muted: bool) -> &'static str {
    if muted || vol <= 0.005 {
        "volume_off"
    } else if vol < 0.35 {
        "volume_down"
    } else {
        "volume_up"
    }
}

fn network_icon(n: &NetworkState) -> &'static str {
    if !n.connected {
        "wifi_off"
    } else if n.is_ethernet {
        "cable"
    } else if n.signal_pct >= 75 {
        "network_wifi"
    } else if n.signal_pct >= 45 {
        "network_wifi_3_bar"
    } else {
        "network_wifi_1_bar"
    }
}

fn battery_icon(b: &BatteryState) -> &'static str {
    if b.charging {
        "battery_charging_full"
    } else if b.percent >= 85 {
        "battery_full"
    } else if b.percent >= 55 {
        "battery_5_bar"
    } else if b.percent >= 25 {
        "battery_3_bar"
    } else {
        "battery_1_bar"
    }
}

#[allow(dead_code)]
fn _unused_map(_: HashMap<u32, u32>) {}
