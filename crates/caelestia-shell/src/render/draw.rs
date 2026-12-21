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
    AudioState, BatteryState, BluetoothState, LockKeysState, MediaState, MediaTimeline, NetworkState,
    NotificationItem, OsdKind, PopoutKind, SysGaugesState, TrayIconInfo, WeatherState,
    SharedBitmap, WindowPreview,
};

use crate::render::fonts::{FontEngine, FAMILY_ICONS, FAMILY_RUBIK, FAMILY_SANS};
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
    pub active_icon: Option<&'a SharedBitmap>,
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
    companion: OnceCell<std::cell::RefCell<media_scene::Companion>>,
    portrait: OnceCell<ID2D1Bitmap1>,
    mountains: OnceCell<ID2D1Bitmap1>,
    harbor: OnceCell<ID2D1Bitmap1>,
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

fn draw_active_icon(dc: &ID2D1DeviceContext, snap: &RenderSnapshot<'_>, dst: RectF) -> bool {
    snap.active_icon.is_some_and(|icon| {
        let (w, h, pixels) = icon.as_ref();
        draw_bgra_bitmap(dc, *w, *h, pixels, dst).is_ok()
    })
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

mod workspaces;
use workspaces::WorkspaceInk;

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
    layers: Option<&mut BarLayers>,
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

    let monitor = snap.glaze.monitors.get(device_name).filter(|m| !m.workspaces.is_empty());
    let mut workspace = None;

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
                let ink = WorkspaceInk::layout(monitor, compact, inner_w, scale, pal);
                fixed_h += ink.bounds.h;
                workspace = Some(ink);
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
                let Some(ink) = workspace.as_mut() else { continue };
                let ws_pill_h = ink.bounds.h;
                let pill = RectF::new(left_x, y, inner_w, ws_pill_h);
                let bg = brush(dc, pill_bg)?;
                unsafe { dc.FillRoundedRectangle(&rrect(pill, inner_w * 0.5), &bg) };

                let active = monitor.map_or(0, |m| m.active_workspace_idx.min(m.workspaces.len() - 1));
                ink.place(pill, active, ws_trail, snap.config.bar.workspace_trail);
                ink.draw_base(dc, fonts, pal, layers.is_none().then_some(active))?;
                for (i, rect) in ink.slots().enumerate() {
                    let name = monitor.map_or_else(|| (i + 1).to_string(), |m| m.workspaces[i].name.clone());
                    highlight(out_hits.len(), rect, pal.primary);
                    out_hits.push(HitRegion {
                        rect: RectF::new(0., rect.y, bar_w_px, rect.h),
                        action: BarHitAction::Workspace(name),
                        center_y: rect.y + rect.h * 0.5,
                    });
                }
                y += ws_pill_h + mod_spacing;
            }
            "active_window" => {
                if active_win_h < dp(24.) { y += active_win_h + mod_spacing; continue; }
                let focused = snap.glaze.focused_window.as_ref();
                let title = focused.map_or("Desktop", |fw| fw.title.as_str());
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
                let size = dp(20.).min(inner_w);
                let logo = RectF::new((bar_w_px - size) * 0.5, top + dp(13.) - size * 0.5, size, size);
                if !draw_active_icon(dc, snap, logo) {
                    let icon_name = focused.map_or("desktop_windows", |fw| app_category_icon(&fw.process_name));
                    draw_text(
                        dc, fonts, icon_name, FAMILY_ICONS, dp(18.0),
                        FontEngine::weight_normal(),
                        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        RectF::new(left_x, top + dp(2.), inner_w, dp(22.)), pal.on_surface_variant, false,
                    )?;
                }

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
        layers.workspace = workspace;
        layers.highlights = highlights;
    }
    Ok(())
}

// ============================================================================
// Panel Content Renderers (Popouts, OSD, Session, Dashboard, Notifications)
// ============================================================================

mod panels;
mod media_scene;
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

    let inner_w = w - pad * 2.0;
    let split = dashboard.body_top();
    panels::dashboard_header(dc, fonts, snap, dashboard, cache, hovered_panel_idx, out_hits, update_left)?;
    if !dashboard.page_snapshot {
        let underline = dashboard.underline();
        fill_top_rounded_rect(dc, underline, underline.h, pal.primary)?;
    }

    let body_y = split + pad;
    let inner_h = (h - body_y - pad).max(dp(160.0));

    // Keep the header stationary and move consecutive pages together. A new
    // selection can reverse the slide from the exact position on screen.
    let draw_page = |active_tab: u8, hovered_panel_idx: Option<usize>, out_hits: &mut Vec<PanelHitRegion>| -> Result<()> {
        match active_tab {
            1 => {
                let card_r = RectF::new(pad, body_y, inner_w, inner_h);
                fill_m3_card(dc, card_r, dp(26.0), card_bg, card_rim, scale)?;
                let scene = RectF::new(pad + dp(8.), body_y + dp(8.), inner_w * 0.43, inner_h - dp(16.));
                media_scene::draw(dc, snap, scene, scale, cache, viz_phase, audio_peak)?;

                let rx = scene.right() + dp(16.);
                let rw = card_r.right() - rx - dp(24.);
                let m_title = if snap.media.active { &snap.media.title } else { "Nothing playing" };
                let m_artist = if snap.media.active { &snap.media.artist } else { "Start playback in a media app" };
                draw_text(
                    dc, fonts, m_title, FAMILY_SANS, dp(24.0),
                    FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER,
                    windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                    RectF::new(rx, card_r.y + inner_h * 0.23 - dp(62.), rw, dp(62.)), pal.on_surface, true,
                )?;
                draw_text(
                    dc, fonts, m_artist, FAMILY_SANS, dp(15.0),
                    FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    RectF::new(rx, card_r.y + inner_h * 0.23 + dp(6.), rw, dp(24.)), pal.primary, false,
                )?;

                playback::transport(dc, pal, playback, Vector2::new(rx + rw * 0.5, card_r.y + inner_h * 0.645),
                    scale, false, hovered_panel_idx, out_hits)?;

                if let Some(timeline) = &snap.media.timeline {
                    let elapsed = media_timeline_elapsed(timeline);
                    let ratio = media_progress_frac(elapsed, timeline.duration);
                    let y = card_r.y + inner_h * 0.415;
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
                        RectF::new(rx,card_r.y + inner_h * 0.39,rw,dp(28.)),pal.secondary,false)?;
                }
                let vol_r = RectF::new(rx, card_r.bottom() - dp(78.), rw, dp(60.));
                panels::media_slider(dc, fonts, snap, vol_r, scale, Hover {index:hovered_panel_idx, strength:1.}, out_hits)?;
                return Ok(());
            }
            2 => {
                return panels::draw_performance(
                    dc, fonts, snap, RectF::new(0., split, w, h - split), scale, cache.round_stroke(dc)?,
                    [smooth_ram, smooth_cpu, smooth_disk],
                );
            }
            3 => {
                return panels::draw_weather(dc, fonts, snap, RectF::new(0., split, w, h - split), scale, cache);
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
        let prog_frac = snap.media.timeline.as_ref().map_or(0., |t| {
            media_progress_frac(media_timeline_elapsed(t), t.duration)
        });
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
            dc.PushAxisAlignedClip(&rect_d2d(RectF::new(0., split, w, h - split)), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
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


/// Draws a BGRA bitmap clipped cleanly to a rounded rectangle (used for live ActiveWindow preview).
fn draw_rounded_bgra_bitmap(
    dc: &ID2D1DeviceContext,
    w: u32,
    h: u32,
    bgra: &[u8],
    dst: RectF,
    rad: f32,
) -> Result<()> {
    draw_rounded_bitmap(dc, &upload_bitmap(dc, w, h, bgra)?, dst, rad)
}

fn draw_rounded_bitmap(dc: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, dst: RectF, rad: f32) -> Result<()> {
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
    let res = draw_bitmap(dc, bitmap, dst);
    unsafe {
        dc.PopLayer();
        // The binding uses ManuallyDrop for COM fields in this C struct.
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    res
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

fn media_timeline_elapsed(timeline: &MediaTimeline) -> f64 {
    if timeline.duration.is_finite() && timeline.duration > 0.0 {
        timeline.elapsed()
    } else {
        0.0
    }
}

fn media_progress_frac(elapsed: f64, duration: f64) -> f32 {
    if !elapsed.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let frac = (elapsed / duration) as f32;
    if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 }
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
    let frac = if frac.is_finite() { frac.clamp(0., 1.) } else { 0. };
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
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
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

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];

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
    let header = format!("{} {}", MONTHS[disp_month as usize - 1], disp_year);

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
