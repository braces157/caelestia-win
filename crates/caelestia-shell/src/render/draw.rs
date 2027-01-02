//! Direct2D 1.1 + DirectWrite renderer for Caelestia Shell (Phases 1–4):
//! - Left vertical bar (full & compact modes, customizable module ordering)
//! - Elastic trailing MotionWM workspace indicator, rotated active window,
//!   stacked Rubik clock, status pill, downscaled system tray icons
//! - Live-blurred concave popouts, right-edge OSDs, session drawer,
//!   top-center bento dashboard (media, gauges, calendar, weather),
//!   and WinRT notification center / live toasts.

use std::cell::{OnceCell, RefCell};
use std::sync::{Arc, Weak};
use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    Common::D2D1_GRADIENT_STOP, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, ID2D1GradientStopCollection,
    ID2D1RenderTarget,
    ID2D1Bitmap1, ID2D1BitmapBrush1, ID2D1DeviceContext, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1, D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_COMBINE_MODE_EXCLUDE,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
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
use caelestia_core::config::{BarPosition, BarStyle, ShellConfig};
use caelestia_core::devices::{BluetoothDevice, WifiList};
use caelestia_core::lyrics::Lyrics;
use caelestia_core::settings::{Setting, Slider};
use caelestia_core::geometry::RectF;
use caelestia_core::motionwm::{
    app_category_icon, window_category_icon, MotionWmMonitorState, MotionWmState,
};
use caelestia_core::state::{
    AudioApp, AudioOutput, AudioState, BatteryState, BluetoothState, KeyboardLayoutState, LockKeysState,
    MediaState, MediaTimeline, NetworkState, NotificationItem, OsdKind, PopoutKind, SharedBitmap,
    SysGaugesState, TrayIconInfo, WeatherState, WindowPreview,
};

use crate::render::fonts::{FontEngine, FAMILY_ICONS, FAMILY_MONO, FAMILY_RUBIK, FAMILY_SANS};
use crate::services::system::wmo_icon;

#[derive(Clone, Debug)]
pub enum BarHitAction {
    Logo,
    /// The button that opens the app launcher.
    Search,
    Workspace(String),
    ActiveWindow,
    TrayIcon(usize),
    TrayOverflow,
    /// An app button, by `TaskItem::id`.
    Task(String),
    /// The app buttons that do not fit, by id.
    TaskOverflow(Vec<String>),
    Clock,
    Weather,
    Sysmon,
    Notifications,
    Media,
    Status(PopoutKind),
    KeepAwake,
    Power,
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub rect: RectF,
    pub action: BarHitAction,
    pub center_y: f32,
}

impl HitRegion {
    pub fn center_x(&self) -> f32 {
        self.rect.x + self.rect.w * 0.5
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelClickAction {
    AudioSetVolume,
    /// Opens or closes the list of app volumes.
    AudioApps,
    AppSetVolume(String),
    AppToggleMute(String),
    AudioToggleMute,
    MicSetVolume,
    MicToggleMute,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    SessionAction(&'static str),
    /// Brings a window forward.
    TaskFocus(u64),
    TaskClose(u64),
    /// Closes every window of an app button.
    TaskCloseAll(String),
    /// Clicks an app button that is in the overflow popup.
    TaskActivate(String),
    TaskLaunch(String),
    /// Pins or unpins a launch target.
    TaskPin(String),
    /// Copies the apps pinned to the Windows taskbar.
    ImportPins,
    NotifDismiss(u32),
    NotifClearAll,
    TrayClick(usize),
    DashTab(u8),
    CalendarPrev,
    CalendarNext,
    CalendarToday,
    OpenSettings(&'static str),
    PowerProfile(u8),
    /// The Media page's progress bar.
    MediaSeek,
    /// The arc over the cover on the overview: a ring, not a rectangle.
    MediaSeekArc { cx: f32, cy: f32, r: f32, slop: f32 },
    AudioOutput(String),
    WifiSwitch,
    BluetoothSwitch,
    KeepAwake,
    /// A switch or chip on the settings page.
    Setting(Setting),
    /// A slider on the settings page, dragged like the volume slider.
    SettingSlider(Slider),
    /// Toggles automatic launch at Windows sign-in.
    ToggleStartup,
    /// Toggles fast sign-in startup via per-user Task Scheduler LogonTrigger.
    ToggleFastStartup,
    /// Opens the config file in a text editor.
    EditConfig,
    /// The overview's avatar, or the settings tile in the notification center.
    SettingsPage,
    Screenshot,
    /// Shows or folds away the rest of an app's notifications.
    NotifExpand(String),
    /// Dismisses all of an app's notifications.
    NotifDismissGroup(String),
    /// Connects to a saved network in the Wi-Fi list.
    WifiConnect(String),
    /// Connects or disconnects a paired device in the Bluetooth list.
    BluetoothDevice(String),
    /// Switches the Media page between track controls and full lyrics.
    LyricsToggle,
    /// A lyric line; seeks to its time in seconds.
    LyricSeek(f32),
    /// Selects a specific active SMTC media session.
    MediaSelectSession { app_id: String, occurrence: usize },
    /// Cycles through active SMTC media sessions (`+1` next, `-1` previous).
    MediaCycleSession(i8),
    /// Switches the active section in the standalone Settings window.
    SettingsNav(u8),
    /// Closes the standalone Settings window.
    CloseSettings,
    /// Resets bar & appearance settings back to defaults.
    ResetDefaults,
    /// Picks a row of the weather place search.
    WeatherPlace(usize),
    /// Starts typing in the weather place search.
    WeatherField,
    /// Opens a documentation or project URL in the default browser.
    #[allow(dead_code)]
    OpenExternalUrl(&'static str),
    /// Turns the desktop bar off (hides & releases work area) or back on.
    ToggleBar,
    /// Cleanly restarts Caelestia Win.
    RestartShell,
    /// Cleanly exits Caelestia Win.
    ExitShell,
    /// Re-syncs Windows system tray icons on the bar.
    RefreshTray,
    /// Switches the active foreground window to a specific keyboard layout (`HKL`).
    SelectKeyboardLayout(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelHitRegion {
    pub rect: RectF,
    pub action: PanelClickAction,
}

impl PanelHitRegion {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        match self.action {
            PanelClickAction::MediaSeekArc { cx, cy, r, slop } => {
                y <= cy + slop && ((x - cx).hypot(y - cy) - r).abs() <= slop
            }
            _ => self.rect.contains(x, y),
        }
    }

    /// Where a seek at this point lands, as a fraction of the track.
    pub fn seek_fraction(&self, x: f32, y: f32) -> Option<f32> {
        match self.action {
            PanelClickAction::MediaSeek => Some(((x - self.rect.x) / self.rect.w.max(1.)).clamp(0., 1.)),
            PanelClickAction::MediaSeekArc { cx, cy, .. } => {
                // The arc runs from its left end, over the top, to its right end.
                let angle = (cy - y).max(0.).atan2(x - cx);
                Some((1. - angle / std::f32::consts::PI).clamp(0., 1.))
            }
            _ => None,
        }
    }
}

pub struct RenderSnapshot<'a> {
    pub palette: &'a M3DarkPalette,
    pub wall_luminance: f32,
    pub config: &'a ShellConfig,
    pub motionwm: &'a MotionWmState,
    pub audio: &'a AudioState,
    pub media: &'a MediaState,
    pub network: &'a NetworkState,
    pub bluetooth: &'a BluetoothState,
    pub battery: &'a BatteryState,
    pub lock_keys: &'a LockKeysState,
    pub keyboard_layout: &'a KeyboardLayoutState,
    pub weather: &'a WeatherState,
    pub gauges: &'a SysGaugesState,
    pub notifications: &'a [NotificationItem],
    pub tray_icons: &'a [TrayIconInfo],
    pub tasks: &'a caelestia_core::tasks::TaskbarState,
    pub active_icon: Option<&'a SharedBitmap>,
    pub active_preview: Option<&'a WindowPreview>,
    pub brightness_pct: f32,
    /// `None` without a Wi-Fi radio.
    pub wifi_radio: Option<bool>,
    pub keep_awake: bool,
    /// Whether Caelestia is registered to start at Windows sign-in.
    pub startup_enabled: bool,
    /// Nearby networks for the Wi-Fi popup.
    pub wifi: &'a WifiList,
    /// Paired devices for the Bluetooth popup.
    pub bluetooth_devices: &'a [BluetoothDevice],
    /// Lyrics for the current track, once found.
    pub lyrics: Option<&'a Lyrics>,
    /// Live visualizer levels, low to high, empty when nothing is captured.
    pub spectrum: &'a [f32],
}

/// Bands in `RenderSnapshot::spectrum`.
pub const SPECTRUM_BANDS: usize = 26;

#[inline]
fn col(c: Rgba) -> D2D1_COLOR_F {
    let f = c.to_f32_rgba();
    D2D1_COLOR_F { r: f[0], g: f[1], b: f[2], a: f[3] }
}

type BrushEntries = (usize, Vec<(u32, ID2D1SolidColorBrush)>);

thread_local! {
    static BRUSH_CACHE: RefCell<Option<BrushEntries>> = const { RefCell::new(None) };
    static BRUSH_POOL: RefCell<Vec<(u32, ID2D1SolidColorBrush)>> = const { RefCell::new(Vec::new()) };
}

/// Scopes per-ARGB solid color brushes to a single paint call so no COM brush
/// reference ever outlives `EndDraw` or the borrowed `ID2D1DeviceContext`.
/// The backing `Vec` allocation is pooled per thread to eliminate per-frame heap churn.
struct BrushScope {
    prev: Option<BrushEntries>,
}

impl BrushScope {
    fn enter(dc: &ID2D1DeviceContext) -> Self {
        let mut buf = BRUSH_POOL.with(|pool| std::mem::take(&mut *pool.borrow_mut()));
        buf.clear();
        if buf.capacity() < 24 {
            buf.reserve(24 - buf.capacity());
        }
        let prev = BRUSH_CACHE.with(|cell| cell.borrow_mut().replace((dc.as_raw() as usize, buf)));
        Self { prev }
    }
}

impl Drop for BrushScope {
    fn drop(&mut self) {
        let prev = self.prev.take();
        let finished = BRUSH_CACHE.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), prev));
        if let Some((_, mut buf)) = finished {
            // Drop every COM brush reference before returning the empty backing buffer.
            buf.clear();
            BRUSH_POOL.with(|pool| {
                let mut p = pool.borrow_mut();
                if buf.capacity() > p.capacity() {
                    *p = buf;
                }
            });
        }
    }
}

fn brush(dc: &ID2D1DeviceContext, c: Rgba) -> Result<ID2D1SolidColorBrush> {
    let key = c.to_argb();
    let dc_ptr = dc.as_raw() as usize;
    if let Some(hit) = BRUSH_CACHE.with(|cell| {
        let borrow = cell.borrow();
        let (owner, entries) = borrow.as_ref()?;
        if *owner != dc_ptr {
            return None;
        }
        entries.iter().find(|(k, _)| *k == key).map(|(_, b)| b.clone())
    }) {
        return Ok(hit);
    }
    let created = unsafe { dc.CreateSolidColorBrush(&col(c), None)? };
    BRUSH_CACHE.with(|cell| {
        if let Some((owner, entries)) = cell.borrow_mut().as_mut()
            && *owner == dc_ptr
            && entries.len() < 128
        {
            entries.push((key, created.clone()));
        }
    });
    Ok(created)
}

fn rect_d2d(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn rrect(r: RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect_d2d(r), radiusX: radius, radiusY: radius }
}

#[inline]
fn fill_rr(dc: &ID2D1DeviceContext, r: RectF, rad: f32, c: Rgba) -> Result<()> {
    let br = brush(dc, c)?;
    unsafe { dc.FillRoundedRectangle(&rrect(r, rad), &br) };
    Ok(())
}

#[inline]
fn fill_rr_with(dc: &ID2D1DeviceContext, r: RectF, rad: f32, br: &windows::Win32::Graphics::Direct2D::ID2D1Brush) {
    unsafe { dc.FillRoundedRectangle(&rrect(r, rad), br) };
}

#[inline]
fn fill_ellipse(dc: &ID2D1DeviceContext, cx: f32, cy: f32, rx: f32, ry: f32, c: Rgba) -> Result<()> {
    let br = brush(dc, c)?;
    unsafe { dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(cx, cy), radiusX: rx, radiusY: ry }, &br) };
    Ok(())
}

#[inline]
fn linear_brush(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    start: Vector2,
    end: Vector2,
    stops: &[D2D1_GRADIENT_STOP],
) -> Result<windows::Win32::Graphics::Direct2D::ID2D1LinearGradientBrush> {
    let ramp = cache.ramp(dc, stops)?;
    unsafe {
        dc.CreateLinearGradientBrush(
            &windows::Win32::Graphics::Direct2D::D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: end,
            },
            None,
            &ramp,
        )
    }
}

#[inline]
fn radial_brush(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    center: Vector2,
    radius: f32,
    stops: &[D2D1_GRADIENT_STOP],
) -> Result<windows::Win32::Graphics::Direct2D::ID2D1RadialGradientBrush> {
    let ramp = cache.ramp(dc, stops)?;
    unsafe {
        dc.CreateRadialGradientBrush(
            &windows::Win32::Graphics::Direct2D::D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center,
                gradientOriginOffset: Vector2::new(0.0, 0.0),
                radiusX: radius,
                radiusY: radius,
            },
            None,
            &ramp,
        )
    }
}

#[inline]
fn draw_icon(dc: &ID2D1DeviceContext, fonts: &FontEngine, glyph: &str, size_px: f32, r: RectF, c: Rgba) -> Result<()> {
    draw_text(
        dc, fonts, glyph, FAMILY_ICONS, size_px, FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, r, c, false,
    )
}

#[inline]
fn draw_centered_text(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    text: &str,
    family: PCWSTR,
    size_px: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    r: RectF,
    c: Rgba,
) -> Result<()> {
    draw_text(
        dc, fonts, text, family, size_px, weight,
        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, r, c, false,
    )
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
        draw_layout(dc, Vector2::new(r.x, r.y), &layout, &br);
    }
    Ok(())
}

/// Draws text, cut at its box only if something reaches over it. Every cut ends a
/// batch, which made a page of short labels several times as expensive to paint.
pub(crate) unsafe fn draw_layout(dc: &ID2D1DeviceContext, at: Vector2, layout: &windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, ink: &ID2D1SolidColorBrush) {
    unsafe {
        let fits = layout.GetOverhangMetrics().is_ok_and(|o| o.left <= 0. && o.top <= 0. && o.right <= 0. && o.bottom <= 0.);
        let options = if fits { D2D1_DRAW_TEXT_OPTIONS_NONE } else { D2D1_DRAW_TEXT_OPTIONS_CLIP };
        dc.DrawTextLayout(at, layout, ink, options);
    }
}

/// Linear channel interpolation between two `Rgba` colors (`t` clamped to `0..=1`).
#[inline]
pub(crate) fn mix_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Rgba::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), ch(a.a, b.a))
}

/// Fixed-capacity UTF-8 stack buffer implementing `std::fmt::Write` (zero heap allocation).
pub(crate) struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }

    #[inline]
    pub(crate) fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> std::fmt::Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let mut n = s.len().min(N.saturating_sub(self.len));
        while n > 0 && !s.is_char_boundary(n) {
            n -= 1;
        }
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Format into a stack buffer with `format_args!` and zero heap allocation.
macro_rules! stack_fmt {
    ($n:expr, $($arg:tt)*) => {{
        let mut _sb = $crate::render::draw::StackBuf::<$n>::new();
        let _ = ::std::fmt::Write::write_fmt(&mut _sb, format_args!($($arg)*));
        _sb
    }};
}
#[allow(unused_imports)]
pub(crate) use stack_fmt;

// ============================================================================
// Zero-allocation stack formatters shared by bar, marks, workspaces & dashboard
// ============================================================================

const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

#[inline]
fn clock_hour(hour24: u16, is_24h: bool) -> u16 {
    if is_24h { hour24 } else { match hour24 % 12 { 0 => 12, h => h } }
}

#[inline]
fn fmt_clock_time(st: &windows::Win32::Foundation::SYSTEMTIME, is_24h: bool, show_secs: bool) -> StackBuf<12> {
    let h = clock_hour(st.wHour, is_24h);
    if show_secs { stack_fmt!(12, "{h:02}:{:02}:{:02}", st.wMinute, st.wSecond) } else { stack_fmt!(12, "{h:02}:{:02}", st.wMinute) }
}

#[inline]
fn fmt_month_day(st: &windows::Win32::Foundation::SYSTEMTIME, include_weekday: bool) -> StackBuf<20> {
    let mon = SHORT_MONTHS.get(st.wMonth.saturating_sub(1) as usize).copied().unwrap_or("");
    if include_weekday {
        let wd = WEEKDAYS.get(st.wDayOfWeek as usize).copied().unwrap_or("");
        stack_fmt!(20, "{wd}, {} {mon}", st.wDay)
    } else {
        stack_fmt!(20, "{mon} {}", st.wDay)
    }
}

#[inline]
fn fmt_temp(temp_c: f32) -> StackBuf<12> {
    let rounded = if temp_c.is_finite() { temp_c.round() as i32 } else { 0 };
    stack_fmt!(12, "{rounded}°")
}

#[inline]
fn weather_glyph(w: &WeatherState) -> &'static str {
    match (w.night, w.wmo_code) {
        (true, 0 | 1) => "clear_night",
        (true, 2) => "partly_cloudy_night",
        _ => wmo_icon(w.wmo_code),
    }
}

#[inline]
fn ram_pct(g: &SysGaugesState) -> f32 {
    if g.ram_total_gb > 0.01 { (g.ram_used_gb / g.ram_total_gb * 100.0).clamp(0.0, 100.0) } else { 0.0 }
}

pub(crate) const MAX_STATUS_ICONS: usize = 10;

pub(crate) fn collect_visible_status(
    snap: &RenderSnapshot<'_>,
    has_standalone_kb_layout: bool,
    out: &mut [&'static str; MAX_STATUS_ICONS],
) -> usize {
    let mut n = 0usize;
    if snap.keep_awake && n < out.len() {
        out[n] = "keep_awake";
        n += 1;
    }
    let show_kb = !has_standalone_kb_layout
        && snap.config.bar.show_keyboard_layout
        && !snap.keyboard_layout.short_label.is_empty();
    let kb_listed = snap.config.bar.status_icons.iter().any(|s| s == "keyboard_layout");
    let mut kb_emitted = false;
    let kb_fallback_idx = n;

    for s in &snap.config.bar.status_icons {
        if n >= out.len() {
            break;
        }
        match s.as_str() {
            "lock_status" => {
                if snap.lock_keys.caps_lock || snap.lock_keys.num_lock {
                    out[n] = "lock_status";
                    n += 1;
                }
                if show_kb && !kb_listed && !kb_emitted && n < out.len() {
                    out[n] = "keyboard_layout";
                    n += 1;
                    kb_emitted = true;
                }
            }
            "keyboard_layout" => {
                if show_kb && !kb_emitted {
                    out[n] = "keyboard_layout";
                    n += 1;
                    kb_emitted = true;
                }
            }
            "audio" => {
                out[n] = "audio";
                n += 1;
            }
            "microphone" => {
                out[n] = "microphone";
                n += 1;
            }
            "network" => {
                out[n] = "network";
                n += 1;
            }
            "bluetooth" => {
                out[n] = "bluetooth";
                n += 1;
            }
            "battery" if snap.battery.present => {
                out[n] = "battery";
                n += 1;
            }
            _ => continue,
        }
    }

    if show_kb && !kb_listed && !kb_emitted && n < out.len() {
        for i in (kb_fallback_idx..n).rev() {
            out[i + 1] = out[i];
        }
        out[kb_fallback_idx] = "keyboard_layout";
        n += 1;
    }
    n
}

fn status_icon_meta(id: &str, snap: &RenderSnapshot<'_>, island_tone: bool) -> (&'static str, PopoutKind, Rgba) {
    let pal = snap.palette;
    let (glyph, pop) = match id {
        "lock_status" => ("keyboard_capslock", PopoutKind::None),
        "keyboard_layout" => ("language", PopoutKind::KeyboardLayout),
        "keep_awake" => ("coffee", PopoutKind::None),
        "audio" => (volume_icon(snap.audio.volume, snap.audio.muted), PopoutKind::Audio),
        "microphone" => (if snap.audio.mic_muted { "mic_off" } else { "mic" }, PopoutKind::Audio),
        "network" => (network_icon(snap.network), PopoutKind::Network),
        "bluetooth" => (if snap.bluetooth.powered { "bluetooth" } else { "bluetooth_disabled" }, PopoutKind::Bluetooth),
        "battery" => (battery_icon(snap.battery), PopoutKind::Battery),
        _ => ("circle", PopoutKind::None),
    };
    let color = if (id == "audio" && snap.audio.muted)
        || (id == "microphone" && snap.audio.mic_muted)
        || (id == "battery" && snap.battery.percent <= 20 && !snap.battery.charging)
    {
        pal.error
    } else if id == "keep_awake" {
        pal.primary
    } else if island_tone {
        pal.on_surface
    } else {
        pal.secondary
    };
    (glyph, pop, color)
}

type BitmapSource = (u32, u32, Vec<u8>);

/// GPU resources kept per monitor. Rebuilt with the host when the graphics device changes.
#[derive(Default)]
pub struct RenderCache {
    /// Tray and app icons are drawn on every bar repaint. Uploading them again
    /// each time was about a third of the cost of a repaint.
    icons: RefCell<Vec<(Weak<BitmapSource>, ID2D1Bitmap1)>>,
    /// Gradient ramps are small textures. Building one costs more than
    /// everything it fills, so each set of stops is built once.
    ramps: RefCell<Vec<(Vec<D2D1_GRADIENT_STOP>, ID2D1GradientStopCollection)>>,
    /// App icons for the compositor while a bar with a dock is being drawn.
    dock: RefCell<Option<Vec<DockIcon>>>,
    album: OnceCell<ID2D1Bitmap1>,
    companion: OnceCell<std::cell::RefCell<media_scene::Companion>>,
    portrait: OnceCell<ID2D1Bitmap1>,
    mountains: OnceCell<ID2D1Bitmap1>,
    harbor: OnceCell<ID2D1Bitmap1>,
    round_stroke: OnceCell<ID2D1StrokeStyle>,
    dashed_stroke: OnceCell<ID2D1StrokeStyle>,
    play_triangle: OnceCell<ID2D1PathGeometry>,
    unit_star: OnceCell<ID2D1PathGeometry>,
    unit_bolt: OnceCell<ID2D1PathGeometry>,
    unit_crescent: OnceCell<ID2D1PathGeometry>,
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

impl RenderCache {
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

    fn dashed_stroke(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1StrokeStyle> {
        if let Some(style) = self.dashed_stroke.get() {
            return Ok(style);
        }
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            ..Default::default()
        };
        let style = unsafe { dc.GetFactory()?.CreateStrokeStyle(&props, Some(&[4.0, 4.0]))? };
        Ok(self.dashed_stroke.get_or_init(|| style))
    }

    /// Cached unit right-pointing play triangle centered around origin (vertices at `(-0.34, ±0.46)` and `(0.48, 0)`).
    fn play_triangle(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1PathGeometry> {
        if let Some(geo) = self.play_triangle.get() {
            return Ok(geo);
        }
        let path = unsafe {
            let path = dc.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(Vector2::new(-0.34, -0.46), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(Vector2::new(0.48, 0.0));
            sink.AddLine(Vector2::new(-0.34, 0.46));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            path
        };
        Ok(self.play_triangle.get_or_init(|| path))
    }

    fn unit_star(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1PathGeometry> {
        if let Some(geo) = self.unit_star.get() {
            return Ok(geo);
        }
        let path = unsafe {
            let path = dc.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            let inner = 0.18;
            sink.BeginFigure(Vector2::new(0.0, -1.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2::new(inner, -inner),
                point2: Vector2::new(1.0, 0.0),
            });
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2::new(inner, inner),
                point2: Vector2::new(0.0, 1.0),
            });
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2::new(-inner, inner),
                point2: Vector2::new(-1.0, 0.0),
            });
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2::new(-inner, -inner),
                point2: Vector2::new(0.0, -1.0),
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            path
        };
        Ok(self.unit_star.get_or_init(|| path))
    }

    fn unit_bolt(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1PathGeometry> {
        if let Some(geo) = self.unit_bolt.get() {
            return Ok(geo);
        }
        let path = unsafe {
            let path = dc.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            let hw = 0.31;
            let hh = 0.5;
            sink.BeginFigure(Vector2::new(hw * 0.28, -hh), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(Vector2::new(-hw, hh * 0.08));
            sink.AddLine(Vector2::new(-hw * 0.06, hh * 0.08));
            sink.AddLine(Vector2::new(-hw * 0.28, hh));
            sink.AddLine(Vector2::new(hw, -hh * 0.08));
            sink.AddLine(Vector2::new(hw * 0.06, -hh * 0.08));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            path
        };
        Ok(self.unit_bolt.get_or_init(|| path))
    }

    fn unit_crescent(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1PathGeometry> {
        if let Some(geo) = self.unit_crescent.get() {
            return Ok(geo);
        }
        let path = unsafe {
            let factory = dc.GetFactory()?;
            let outer = factory.CreateEllipseGeometry(&D2D1_ELLIPSE {
                point: Vector2::new(-0.04 / 0.42, 0.02 / 0.42),
                radiusX: 1.0,
                radiusY: 1.0,
            })?;
            let cutout = factory.CreateEllipseGeometry(&D2D1_ELLIPSE {
                point: Vector2::new(0.42, -0.34),
                radiusX: 0.84,
                radiusY: 0.84,
            })?;
            let crescent = factory.CreatePathGeometry()?;
            let sink = crescent.Open()?;
            outer.CombineWithGeometry(&cutout, D2D1_COMBINE_MODE_EXCLUDE, None, 0.02, &sink)?;
            sink.Close()?;
            crescent
        };
        Ok(self.unit_crescent.get_or_init(|| path))
    }

    /// From now until `take_dock`, app icons are collected instead of drawn.
    pub fn begin_dock(&self) {
        *self.dock.borrow_mut() = Some(Vec::new());
    }

    pub fn take_dock(&self) -> Vec<DockIcon> {
        self.dock.borrow_mut().take().unwrap_or_default()
    }

    fn push_dock(&self, icon: impl FnOnce() -> DockIcon) -> bool {
        match self.dock.borrow_mut().as_mut() {
            Some(list) => {
                list.push(icon());
                true
            }
            None => false,
        }
    }

    pub fn clear_album(&mut self) {
        self.album.take();
    }

    /// Releases heavy dashboard/panel GPU & CPU caches while all panels are closed and idle.
    pub fn trim_idle(&mut self) {
        self.harbor.take();
        self.mountains.take();
        self.companion.take();
        self.portrait.take();
        self.album.take();
        self.icons.borrow_mut().retain(|(source, _)| source.strong_count() > 0);
        self.ramps.borrow_mut().clear();
        media_scene::clear_backdrop();
    }

    fn icon(&self, dc: &ID2D1DeviceContext, icon: &SharedBitmap) -> Result<ID2D1Bitmap1> {
        let mut icons = self.icons.borrow_mut();
        // The Weak keeps the allocation reserved, so an equal address is the same icon.
        if let Some((_, bitmap)) = icons.iter().find(|(source, _)| std::ptr::eq(source.as_ptr(), Arc::as_ptr(icon))) {
            return Ok(bitmap.clone());
        }
        let bitmap = upload_bitmap(dc, icon.0, icon.1, &icon.2)?;
        icons.retain(|(source, _)| source.strong_count() > 0);
        icons.push((Arc::downgrade(icon), bitmap.clone()));
        Ok(bitmap)
    }

    fn ramp(&self, dc: &ID2D1DeviceContext, stops: &[D2D1_GRADIENT_STOP]) -> Result<ID2D1GradientStopCollection> {
        let mut ramps = self.ramps.borrow_mut();
        if let Some((_, ramp)) = ramps.iter().find(|(key, _)| key == stops) {
            return Ok(ramp.clone());
        }
        let ramp = unsafe {
            ID2D1RenderTarget::CreateGradientStopCollection(dc, stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?
        };
        // Theme and weather changes add colours; start over rather than grow.
        if ramps.len() >= 32 {
            ramps.clear();
        }
        ramps.push((stops.to_vec(), ramp.clone()));
        Ok(ramp)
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

fn draw_active_icon(dc: &ID2D1DeviceContext, cache: &RenderCache, snap: &RenderSnapshot<'_>, dst: RectF) -> bool {
    snap.active_icon.is_some_and(|icon| {
        cache.icon(dc, icon).and_then(|bitmap| draw_bitmap(dc, &bitmap, dst)).is_ok()
    })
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
            D2D1_INTERPOLATION_MODE_LINEAR,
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
pub const HORIZ_TRAY_LIMIT: usize = 6;

pub fn tray_bar_changed(old: &[TrayIconInfo], new: &[TrayIconInfo], horizontal: bool) -> bool {
    let limit = if horizontal { HORIZ_TRAY_LIMIT } else { INLINE_TRAY_LIMIT };
    // Only the first `limit` tiles and overflow indicator are visible on the bar.
    old.len().min(limit + 1) != new.len().min(limit + 1)
        || old.iter().zip(new).take(limit).any(|(a, b)| {
            (a.hwnd, a.uid, a.guid) != (b.hwnd, b.uid, b.guid)
                || match (&a.icon_bgra, &b.icon_bgra) {
                    (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(a, b),
                    (None, None) => false,
                    _ => true,
                }
        })
}

/// Layout shared by the static bar and its animated overlays.
#[derive(Default)]
pub struct BarLayers {
    pub highlights: Vec<(RectF, Rgba)>,
    pub workspace: Option<WorkspaceInk>,
    /// Content-hugging floating capsule rect when `bar.style == "island"`.
    pub island_capsule: Option<RectF>,
    /// Dynamic frosted-glass rounded pills `(rect, corner_radius_px)` for any borderless bar style
    /// (`island`, `floating`, `edge`, `islands`, `pills`, `notch`).
    pub glass_pills: Vec<(RectF, f32)>,
    /// True when bar hover highlights should sit BELOW `bar_visual` so foreground icons/text stay
    /// razor-sharp (used on borderless capsule styles without opaque tonal sub-containers).
    pub highlights_below_bar: bool,
    /// Bar-local bounds of the dedicated 60 FPS audio visualizer overlay, when active.
    pub visualizer_rect: Option<RectF>,
    /// True when the visualizer slot is laid out horizontally (top/bottom bar).
    pub visualizer_horizontal: bool,
}

pub(super) mod bar_marks;
pub(super) mod bar_horizontal;
pub mod bar_visualizer;
pub mod settings_hub;
pub mod launcher;
mod task_buttons;
pub use task_buttons::{paint_dock_icon, DockIcon, DockLook};
pub(crate) use task_buttons::BADGE_ROOM;
mod workspaces;
use workspaces::WorkspaceInk;

/// Default floating left capsule bounds for Oyasumi-inspired `"island"` bar style.
pub fn island_pill_rect(bar_w: f32, mon_h: f32, scale: f32, compact: bool) -> RectF {
    let gap_x = (if compact { 4.5 } else { 7.0 }) * scale;
    let gap_y = (if compact { 6.0 } else { 10.0 }) * scale;
    let w = (bar_w - 2.0 * gap_x).max(20.0 * scale);
    let h = (mon_h - 2.0 * gap_y).max(w);
    RectF::new(gap_x, gap_y, w, h)
}

/// Dispatches bar rendering across all 4 screen edges (`Left`/`Right` vertical, `Top`/`Bottom` horizontal).
#[allow(clippy::too_many_arguments)]
pub fn draw_bar_for_position(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    device_name: &str,
    surface_w_px: f32,
    surface_h_px: f32,
    scale: f32,
    compact: bool,
    modules: &[String],
    ws_trail: &mut WorkspaceTrailAnim,
    layers: Option<&mut BarLayers>,
    out_hits: &mut Vec<HitRegion>,
) -> Result<()> {
    let f = if snap.config.bar.bar_position().is_horizontal() {
        bar_horizontal::draw_bar_horizontal
    } else {
        draw_bar
    };
    f(dc, offset, fonts, cache, snap, device_name, surface_w_px, surface_h_px, scale, compact, modules, ws_trail, layers, out_hits)
}

fn draw_glass_pill(
    dc: &ID2D1DeviceContext,
    rect: RectF,
    radius: f32,
    pal: &M3DarkPalette,
    surface_opacity: f32,
    scale: f32,
    has_layers: bool,
    glass_pills: &mut Vec<(RectF, f32)>,
) -> Result<()> {
    let rad = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    if !has_layers {
        fill_rr(dc, rect, rad, pal.surface.with_alpha(surface_opacity))?;
    }
    let half = 0.5 * scale;
    let rim_rect = RectF::new(rect.x + half, rect.y + half, (rect.w - scale).max(1.0), (rect.h - scale).max(1.0));
    let rim = brush(dc, pal.on_surface.with_alpha(0.13))?;
    unsafe { dc.DrawRoundedRectangle(&rrect(rim_rect, (rad - half).max(0.0)), &rim, scale, None) };
    glass_pills.push((rect, rad));
    Ok(())
}

/// Screen-edge-attached notch geometry (flat against `pos`, rounded on inner corners).
/// `rim_half = None` builds a closed filled path; `Some(half)` builds an open rim path.
fn build_notch_path(dc: &ID2D1DeviceContext, r: RectF, inner_rad: f32, pos: BarPosition, rim_half: Option<f32>) -> Result<ID2D1PathGeometry> {
    let half = rim_half.unwrap_or(0.0);
    let max_rad = if pos.is_horizontal() { (r.w * 0.48).min(r.h * 0.95) } else { (r.w * 0.95).min(r.h * 0.48) };
    let rad = (inner_rad - half).clamp(0.0, max_rad);
    let sz = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: rad, height: rad };
    let (lx, rx, ty, by) = (r.x + half, r.right() - half, r.y + half, r.bottom() - half);
    let v = Vector2::new;
    let pts = match pos {
        BarPosition::Right => [v(r.right(), by), v(lx + rad, by), v(lx, by - rad), v(lx, ty + rad), v(lx + rad, ty), v(r.right(), ty)],
        BarPosition::Left => [v(r.x, ty), v(rx - rad, ty), v(rx, ty + rad), v(rx, by - rad), v(rx - rad, by), v(r.x, by)],
        BarPosition::Bottom => [v(lx, r.bottom()), v(lx, ty + rad), v(lx + rad, ty), v(rx - rad, ty), v(rx, ty + rad), v(rx, r.bottom())],
        BarPosition::Top => [v(rx, r.y), v(rx, by - rad), v(rx - rad, by), v(lx + rad, by), v(lx, by - rad), v(lx, r.y)],
    };
    let (geo, is_rim) = (unsafe { dc.GetFactory()?.CreatePathGeometry()? }, rim_half.is_some());
    let sink = unsafe { geo.Open()? };
    unsafe {
        sink.BeginFigure(pts[0], if is_rim { D2D1_FIGURE_BEGIN_HOLLOW } else { D2D1_FIGURE_BEGIN_FILLED });
        sink.AddLine(pts[1]);
        for i in [2, 4] {
            sink.AddArc(&D2D1_ARC_SEGMENT { point: pts[i], size: sz, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
            sink.AddLine(pts[i + 1]);
        }
        sink.EndFigure(if is_rim { D2D1_FIGURE_END_OPEN } else { D2D1_FIGURE_END_CLOSED });
        sink.Close()?;
    }
    Ok(geo)
}

/// Crisp 1px hairline rim drawn around borderless floating panels so popouts,
/// dashboard, session, OSD, and notifications visually match floating bar pills.
fn draw_floating_card_rim(
    dc: &ID2D1DeviceContext,
    w: f32,
    h: f32,
    scale: f32,
    snap: &RenderSnapshot<'_>,
) -> Result<()> {
    if snap.config.bar.is_classic_frame()
        || snap.config.bar.popups_connect()
        || w < 4.0
        || h < 4.0
    {
        return Ok(());
    }
    let rad = (snap.config.appearance.panel_rounding_dp * scale)
        .min(w * 0.5)
        .min(h * 0.5)
        .max(0.0);
    let half = 0.5 * scale;
    let rim_rect = RectF::new(half, half, (w - scale).max(1.0), (h - scale).max(1.0));
    let rim = brush(dc, snap.palette.on_surface.with_alpha(0.13))?;
    unsafe {
        dc.DrawRoundedRectangle(&rrect(rim_rect, (rad - half).max(0.0)), &rim, scale, None);
    }
    Ok(())
}

pub fn draw_bar(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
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
    draw_bar_inner(
        dc, offset, fonts, cache, snap, device_name, bar_w_px, mon_h_px, scale, compact, modules,
        ws_trail, layers, out_hits, 0,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_bar_inner(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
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
    depth: u8,
) -> Result<()> {
    out_hits.clear();
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let style = snap.config.bar.bar_style();
    let pos = snap.config.bar.bar_position();
    let is_island = matches!(style, BarStyle::Island);
    let island_tone = matches!(
        style,
        BarStyle::Island | BarStyle::Islands | BarStyle::Pills | BarStyle::Notch
    );
    let use_tonal_groups = matches!(style, BarStyle::Frame | BarStyle::Floating | BarStyle::Edge);
    let gap_x = (snap.config.bar.pill_gap_dp.clamp(2.0, 12.0) * scale)
        .min((bar_w_px - dp(24.0)).max(0.0) * 0.5);
    let gap_y = (snap.config.bar.pill_gap_dp.clamp(2.0, 12.0) * scale)
        .min((mon_h_px - dp(40.0)).max(0.0) * 0.5);
    let cap_w = (bar_w_px - 2.0 * gap_x).max(dp(20.0));
    let max_capsule = is_island.then(|| RectF::new(gap_x, gap_y, cap_w, (mon_h_px - 2.0 * gap_y).max(cap_w)));
    // Cap inner_w by `scale` so dense workspace rescale passes strictly shrink WorkspaceInk height.
    let scaled_cap = if compact { dp(30.0) } else { dp(40.0) };
    let inner_w = if !style.has_frame() && !matches!(style, BarStyle::Edge) {
        (cap_w - dp(6.0)).min(scaled_cap).max(dp(18.0))
    } else {
        scaled_cap.min((bar_w_px - dp(8.0)).max(dp(18.0)))
    };
    let left_x = (bar_w_px - inner_w) * 0.5;
    let is_pills = matches!(style, BarStyle::Pills);
    let pill_pad_for = |module: &str| -> f32 {
        if module == "clock" && (snap.config.bar.clock_pill || is_island) {
            dp(8.0)
        } else if matches!(module, "visualizer" | "media") {
            dp(10.0)
        } else {
            dp(5.0)
        }
    };
    let pill_slot_h = |module: &str, raw_h: f32| -> f32 {
        if is_pills {
            let p = pill_pad_for(module);
            raw_h.max((cap_w - p * 2.0).max(0.0))
        } else {
            raw_h
        }
    };
    let v_pad = if is_island {
        dp(12.0)
    } else if matches!(style, BarStyle::Islands | BarStyle::Notch) {
        gap_y + dp(10.0)
    } else if matches!(style, BarStyle::Floating | BarStyle::Pills) {
        gap_y + dp(8.0)
    } else {
        dp(16.0)
    };
    let mod_spacing = dp(if is_pills { 15.0 } else if is_island { 8.0 } else { 12.0 });
    let pill_bg = pal.layer_surface(
        pal.surface_container,
        snap.config.appearance.surface_opacity,
        snap.config.appearance.layer_opacity,
        snap.wall_luminance,
    );

    let monitor = snap.motionwm.monitors.get(device_name).filter(|m| !m.workspaces.is_empty());
    let mut workspace = None;
    let mut visualizer_rect: Option<RectF> = None;

    // Status icons enabled count (zero-alloc stack buffer)
    let has_standalone_kb = modules.iter().any(|m| m == "keyboard_layout");
    let kb_h = if !snap.keyboard_layout.short_label.is_empty() { dp(26.0) } else { 0.0 };
    let mut status_buf = [""; MAX_STATUS_ICONS];
    let status_len = collect_visible_status(snap, has_standalone_kb, &mut status_buf);
    let visible_status = &status_buf[..status_len];
    let show_batt_pct = snap.config.bar.show_battery_pct || is_island;
    let st_item_h = dp(if island_tone { 22.0 } else { 23.0 });
    let st_batt_extra = if show_batt_pct && visible_status.contains(&"battery") { dp(8.0) } else { 0.0 };
    let st_gap = dp(if island_tone { 5.0 } else { 6.0 });
    let st_pad = dp(if use_tonal_groups { 10.0 } else { 3.0 });
    let status_h = if visible_status.is_empty() {
        0.0
    } else {
        st_pad * 2.0
            + visible_status.len() as f32 * st_item_h
            + st_batt_extra
            + (visible_status.len().saturating_sub(1)) as f32 * st_gap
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

    // App buttons get at most 45% of the bar; the rest go to their overflow popup.
    let tasks = modules.iter().any(|m| m == "tasks").then(|| {
        let mut strip = task_buttons::TaskStrip::measure(snap, device_name, inner_w, scale, false)?;
        strip.fit(mon_h_px * 0.45);
        Some(strip)
    }).flatten();
    let tasks_h = tasks.as_ref().map_or(0.0, |strip| strip.length());

    // Clock height (honors clock_pill & show_date toggles as well as Island mode).
    // Vertical bars stack month/day and HH/MM so narrow bars (e.g. 42 dp Island) never clip with "...".
    let use_clock_pill = snap.config.bar.clock_pill || is_island;
    let show_clock_date = snap.config.bar.show_date && !compact;
    let has_explicit_weather = modules.iter().any(|m| m == "weather");
    let island_weather = is_island && !has_explicit_weather && snap.weather.loaded && !compact;
    let pill_h = dp(if compact { 32.0 } else { 36.0 });
    let clock_h = if use_clock_pill {
        (if show_clock_date { dp(26.0) } else { 0.0 })
            + pill_h
            + dp(4.0)
            + (if snap.config.bar.clock_show_seconds { dp(13.0) } else { 0.0 })
            + (if island_weather { dp(30.0) } else { 0.0 })
    } else {
        (if snap.config.bar.clock_show_icon && !compact { dp(22.0) } else { 0.0 })
            + dp(38.0)
            + if snap.config.bar.clock_show_seconds { dp(16.0) } else { 0.0 }
    };

    let weather_h = if snap.weather.loaded { dp(32.0) } else { 0.0 };
    let sysmon_h = dp(32.0);
    let notif_h = dp(26.0);
    let has_standalone_viz = modules.iter().any(|m| m == "visualizer");
    let media_h = if snap.media.active {
        if !has_standalone_viz && snap.media.playing {
            dp(snap.config.bar.viz_width_dp.clamp(32.0, 88.0))
        } else {
            dp(26.0)
        }
    } else {
        0.0
    };
    let viz_has_audio = snap.media.playing || snap.spectrum.iter().any(|&v| v.is_finite() && v > 0.012);
    let viz_h = if snap.config.bar.viz_hide_when_silent && !viz_has_audio {
        0.0
    } else {
        dp(if compact {
            snap.config.bar.viz_width_dp.clamp(32.0, 68.0)
        } else {
            snap.config.bar.viz_width_dp.clamp(40.0, 120.0)
        })
    };

    // Single height lookup shared by measurement and `mod_boxes` passes.
    let raw_mod_h = |name: &str, ws_h: f32| -> Option<f32> {
        let h = match name {
            "logo" | "search" => dp(28.0),
            "workspaces" => ws_h,
            "tray" => tray_h,
            "tasks" => tasks_h,
            "clock" => clock_h,
            "weather" => weather_h,
            "sysmon" => sysmon_h,
            "notifications" => notif_h,
            "media" => media_h,
            "visualizer" => viz_h,
            "keyboard_layout" => kb_h,
            "status_icons" => status_h,
            "power" => dp(32.0),
            _ => return None,
        };
        (h > 0.0).then_some(h)
    };

    // First pass: measure fixed modules so spacers & active_window share remaining height
    let mut fixed_h = 0.0f32;
    let mut spacer_count = 0usize;
    let mut non_empty_count = 0usize;
    let mut active_win_present = false;
    for m in modules {
        let name = m.as_str();
        match name {
            "spacer" if !is_island => {
                spacer_count += 1;
                non_empty_count += 1;
            }
            "active_window" if !is_island => {
                active_win_present = true;
                non_empty_count += 1;
            }
            "workspaces" => {
                if let Some(ink) = monitor.and_then(|mon| {
                    WorkspaceInk::layout_styled(
                        mon, false, compact, inner_w, scale,
                        snap.config.bar.ws_style(), snap.config.bar.workspace_max_icons,
                        snap.config.bar.ws_anim(), pal,
                    )
                }) {
                    fixed_h += pill_slot_h(name, ink.bounds.h);
                    workspace = Some(ink);
                    non_empty_count += 1;
                } else {
                    ws_trail.reset();
                }
            }
            _ => {
                if let Some(h) = raw_mod_h(name, 0.0) {
                    fixed_h += pill_slot_h(name, h);
                    non_empty_count += 1;
                }
            }
        }
    }

    // Dense workspace lists on high-DPI laptops must leave room for power and
    // status controls. Re-measure at most 4 times at a fitting scale before drawing.
    let island_outer_margin = max_capsule.map_or(0.0, |c| c.y * 2.0);
    let minimum = fixed_h + 2. * v_pad + island_outer_margin + if active_win_present { dp(48.) } else { 0. };
    if depth < 4 && minimum > mon_h_px + 1. && mon_h_px > 0. {
        let next_scale = (scale * mon_h_px / minimum).max(0.25);
        if next_scale < scale * 0.995 {
            return draw_bar_inner(
                dc, offset, fonts, cache, snap, device_name, bar_w_px, mon_h_px,
                next_scale, compact, modules, ws_trail, layers, out_hits, depth + 1,
            );
        }
    }
    let gaps = non_empty_count.saturating_sub(1) as f32;
    let mod_spacing = if is_island {
        mod_spacing
    } else {
        mod_spacing.min(((mon_h_px - v_pad * 2. - fixed_h - dp(48.)) / gaps.max(1.)).max(0.))
    };
    let total_gaps = gaps * mod_spacing;
    let avail = (mon_h_px - v_pad * 2.0 - fixed_h - total_gaps).max(0.0);
    let active_win_h = if active_win_present { avail.min(dp(260.0)).max(dp(48.0).min(avail)) } else { 0.0 };
    let spacer_h = if spacer_count > 0 { ((avail - active_win_h).max(0.0)) / spacer_count as f32 } else { 0.0 };

    // In island mode, shrink-wrap the floating capsule tightly around its modules and center vertically.
    let island_content_h = fixed_h + total_gaps;
    let capsule = max_capsule.map(|cap| {
        let content_h = (island_content_h + v_pad * 2.0).max(cap.w).min(cap.h);
        RectF::new(cap.x, ((mon_h_px - content_h) * 0.5).max(cap.y), cap.w, content_h)
    });
    let start_y = capsule.map_or(v_pad, |cap| {
        if island_content_h + v_pad * 2.0 <= cap.h { cap.y + (cap.h - island_content_h) * 0.5 } else { cap.y + v_pad }
    });
    let ws_h = workspace.as_ref().map_or(0.0, |ink| ink.bounds.h);
    let mut mod_boxes_buf = [(0usize, 0.0f32, 0.0f32, 0.0f32); 32];
    let mut mod_boxes_len = 0usize;
    let (mut py, mut zone) = (start_y, 0usize);
    for m in modules {
        let name = m.as_str();
        if name == "spacer" {
            if !is_island { py += spacer_h + mod_spacing; zone += 1; }
        } else if name == "active_window" {
            if !is_island {
                if active_win_h >= dp(24.0) && mod_boxes_len < mod_boxes_buf.len() {
                    mod_boxes_buf[mod_boxes_len] = (zone, py, active_win_h, pill_pad_for(name));
                    mod_boxes_len += 1;
                }
                py += active_win_h + mod_spacing;
            }
        } else if let Some(raw_h) = raw_mod_h(name, ws_h) {
            let h = pill_slot_h(name, raw_h);
            if mod_boxes_len < mod_boxes_buf.len() {
                mod_boxes_buf[mod_boxes_len] = (zone, py, h, pill_pad_for(name));
                mod_boxes_len += 1;
            }
            py += h + mod_spacing;
        }
    }
    let mod_boxes = &mod_boxes_buf[..mod_boxes_len];

    let _brushes = BrushScope::enter(dc);
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
    }

    let has_layers = layers.is_some();
    let surface_opacity = snap.config.appearance.surface_opacity;
    let mut glass_pills: Vec<(RectF, f32)> = Vec::new();
    let mut notch_zone_x: Option<(usize, f32)> = None;

    match style {
        BarStyle::Frame => {
            if pos != BarPosition::Left {
                let bar_r = RectF::new(0.0, 0.0, bar_w_px, mon_h_px);
                if !has_layers {
                    let fill = brush(dc, pal.surface.with_alpha(surface_opacity))?;
                    unsafe { dc.FillRectangle(&rect_d2d(bar_r), &fill) };
                }
                glass_pills.push((bar_r, 0.0));
            }
        }
        BarStyle::Island => {
            if let Some(cap) = capsule {
                draw_glass_pill(dc, cap, cap.w * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
            }
        }
        BarStyle::Floating => {
            let bar_r = RectF::new(gap_x, gap_y, cap_w, (mon_h_px - 2.0 * gap_y).max(cap_w));
            draw_glass_pill(dc, bar_r, dp(14.0).min(cap_w * 0.5), pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
        }
        BarStyle::Edge => {
            let bar_r = RectF::new(0.0, 0.0, bar_w_px, mon_h_px);
            if !has_layers {
                let fill = brush(dc, pal.surface.with_alpha(surface_opacity))?;
                unsafe { dc.FillRectangle(&rect_d2d(bar_r), &fill) };
            }
            let line_x = if matches!(pos, BarPosition::Right) { 0.5 * scale } else { bar_w_px - 0.5 * scale };
            // A line here would cut off popups that grow out of the bar.
            let div = brush(dc, pal.on_surface.with_alpha(if snap.config.bar.popups_connect() { 0.0 } else { 0.12 }))?;
            unsafe {
                dc.DrawLine(Vector2::new(line_x, 0.0), Vector2::new(line_x, mon_h_px), &div, scale, None);
            }
            glass_pills.push((bar_r, 0.0));
        }
        BarStyle::Islands | BarStyle::Notch => {
            let mut zones_buf = [(0usize, 0.0f32, 0.0f32); 8];
            let mut zones_len = 0usize;
            for &(z, py, ph, _) in mod_boxes {
                if let Some(entry) = zones_buf[..zones_len].iter_mut().find(|e| e.0 == z) {
                    entry.1 = entry.1.min(py);
                    entry.2 = entry.2.max(py + ph);
                } else if zones_len < zones_buf.len() {
                    zones_buf[zones_len] = (z, py, py + ph);
                    zones_len += 1;
                }
            }
            let zones = &zones_buf[..zones_len];
            let mid_zone = if zones.len() >= 3 { zones[1].0 } else { zones.first().map_or(0, |z| z.0) };
            for &(z, y0, y1) in zones {
                let pad = dp(10.0);
                let top = (y0 - pad).max(gap_y);
                let bot = (y1 + pad).min(mon_h_px - gap_y);
                let h = (bot - top).max(cap_w);
                if matches!(style, BarStyle::Notch) && z == mid_zone {
                    let nw = (bar_w_px - gap_x * 0.35).max(cap_w);
                    let nx = if matches!(pos, BarPosition::Right) { bar_w_px - nw } else { 0.0 };
                    let nr = RectF::new(nx, top, nw, h);
                    let inner_rad = dp(16.0).min(nw * 0.55).min(h * 0.25);
                    let geo = build_notch_path(dc, nr, inner_rad, pos, None)?;
                    if !has_layers {
                        let fill = brush(dc, pal.surface.with_alpha(surface_opacity))?;
                        unsafe { dc.FillGeometry(&geo, &fill, None) };
                    }
                    let rim_geo = build_notch_path(dc, nr, inner_rad, pos, Some(0.5 * scale))?;
                    let rim = brush(dc, pal.on_surface.with_alpha(0.13))?;
                    unsafe { dc.DrawGeometry(&rim_geo, &rim, scale, None) };
                    let glass_r = if matches!(pos, BarPosition::Right) {
                        RectF::new(nr.x, nr.y, nr.w + inner_rad, nr.h)
                    } else {
                        RectF::new(nr.x - inner_rad, nr.y, nr.w + inner_rad, nr.h)
                    };
                    glass_pills.push((glass_r, inner_rad));
                    notch_zone_x = Some((z, nr.x + (nr.w - inner_w) * 0.5));
                } else {
                    let pr = RectF::new(gap_x, top, cap_w, h);
                    draw_glass_pill(dc, pr, cap_w * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
                }
            }
        }
        BarStyle::Pills => {
            for &(_, py, ph, pad) in mod_boxes {
                let center = py + ph * 0.5;
                let h = (ph + pad * 2.0)
                    .max(cap_w)
                    .min((mon_h_px - gap_y * 2.0).max(1.0));
                let top = (center - h * 0.5).clamp(gap_y, (mon_h_px - gap_y - h).max(gap_y));
                let pr = RectF::new(gap_x, top, cap_w, h);
                draw_glass_pill(dc, pr, cap_w * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
            }
        }
    }

    let mut highlights = Vec::with_capacity(out_hits.capacity());
    let mut push_hit = |hy: f32, hh: f32, action: BarHitAction| {
        out_hits.push(HitRegion { rect: RectF::new(0.0, hy, bar_w_px, hh), action, center_y: hy + hh * 0.5 });
    };
    let mut highlight = |r: RectF, color: Rgba| highlights.push((r, color));

    let (mut y, mut cur_zone) = (start_y, 0usize);
    for m in modules {
        let left_x = notch_zone_x.filter(|(z, _)| *z == cur_zone).map_or(left_x, |(_, nx)| nx);
        let name = m.as_str();
        let slot_for = |raw_h: f32| {
            let slot_h = pill_slot_h(name, raw_h);
            (slot_h, RectF::new(left_x, y + (slot_h - raw_h) * 0.5, inner_w, raw_h))
        };
        match name {
            "spacer" if !is_island => {
                y += spacer_h + mod_spacing;
                cur_zone += 1;
            }
            "logo" => {
                let (slot_h, r) = slot_for(dp(28.0));
                highlight(r, pal.primary);
                bar_marks::draw_bar_logo(dc, cache, fonts, r, scale, compact, snap.config.bar.logo_kind(), &snap.config.bar.logo_color, pal)?;
                push_hit(y, slot_h, BarHitAction::Logo);
                y += slot_h + mod_spacing;
            }
            "search" => {
                let (slot_h, r) = slot_for(dp(28.0));
                highlight(r, pal.primary);
                draw_icon(dc, fonts, "search", dp(if compact { 18.0 } else { 20.0 }), r, pal.on_surface_variant)?;
                push_hit(y, slot_h, BarHitAction::Search);
                y += slot_h + mod_spacing;
            }
            "workspaces" => {
                let (Some(ink), Some(m)) = (workspace.as_mut(), monitor) else { continue };
                let (slot_h, pill) = slot_for(ink.bounds.h);
                if use_tonal_groups {
                    fill_rr(dc, pill, inner_w * 0.5, pill_bg)?;
                }
                let active = m.active_workspace_idx.min(m.workspaces.len() - 1);
                ink.place(pill, active, ws_trail, snap.config.bar.workspace_trail);
                ink.draw_base(dc, fonts, pal, (!has_layers).then_some(active))?;
                for (i, rect) in ink.slots().enumerate() {
                    highlight(rect, pal.primary);
                    push_hit(rect.y, rect.h, BarHitAction::Workspace(m.workspaces[i].name.clone()));
                }
                y += slot_h + mod_spacing;
            }
            "active_window" if !is_island => {
                if active_win_h < dp(24.) { y += active_win_h + mod_spacing; continue; }
                let focused = snap.motionwm.focused_window.as_ref();
                let title = focused.map_or("Desktop", |fw| fw.title.as_str());
                let text_avail = (active_win_h - dp(32.)).max(0.);
                let title_size = dp(if compact { 12. } else { 14. });
                let mut metrics = Default::default();
                if text_avail > dp(16.) {
                    let format = fonts.create_format(FAMILY_SANS, title_size, FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false)?;
                    let layout = fonts.layout(&format, title, text_avail, inner_w)?;
                    unsafe { layout.GetMetrics(&mut metrics)?; }
                }
                let content_h = (dp(32.) + metrics.width).min(active_win_h);
                let top = y + (active_win_h - content_h) * 0.5;
                let r = RectF::new(left_x, top, inner_w, content_h);
                highlight(r, pal.primary);
                let size = dp(20.).min(inner_w);
                let logo = RectF::new(left_x + (inner_w - size) * 0.5, top + dp(13.) - size * 0.5, size, size);
                if !draw_active_icon(dc, cache, snap, logo) {
                    let icon_name = focused.map_or("desktop_windows", |fw| window_category_icon(&fw.process_name, &fw.title, &fw.class_name));
                    draw_icon(dc, fonts, icon_name, dp(18.0), RectF::new(left_x, top + dp(2.), inner_w, dp(22.)), pal.on_surface_variant)?;
                }
                if text_avail > dp(16.0) {
                    let rot = Matrix3x2 {
                        M11: 0.0, M12: 1.0, M21: -1.0, M22: 0.0,
                        M31: left_x + inner_w * 0.5 + offset.x as f32,
                        M32: top + dp(27.0) + offset.y as f32,
                    };
                    unsafe { dc.SetTransform(&rot); }
                    draw_text(dc, fonts, title, FAMILY_SANS, title_size, FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(0.0, -inner_w * 0.5, text_avail, inner_w), pal.on_surface_variant, false)?;
                    unsafe { dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32)); }
                }
                push_hit(top, r.h, BarHitAction::ActiveWindow);
                y += active_win_h + mod_spacing;
            }
            "tasks" if tasks_h > 0.0 => {
                let Some(strip) = &tasks else { continue };
                let (slot_h, area) = slot_for(tasks_h);
                strip.draw(dc, fonts, cache, snap, (left_x, area.y), inner_w, scale, false, |at, len, action| {
                    highlight(RectF::new(left_x, at, inner_w, len), pal.primary);
                    push_hit(at, len, action);
                })?;
                y += slot_h + mod_spacing;
            }
            "tray" if tray_h > 0.0 => {
                let (slot_h, pill_r) = slot_for(tray_h);
                if use_tonal_groups {
                    fill_rr(dc, pill_r, inner_w * 0.5, pill_bg)?;
                }
                let mut ty = pill_r.y + dp(4.0);
                for (i, icon) in snap.tray_icons.iter().take(tray_inline).enumerate() {
                    let ir = RectF::new(left_x + (inner_w - tray_item_sz) * 0.5, ty, tray_item_sz, tray_item_sz);
                    highlight(RectF::new(left_x, ty, inner_w, ir.h), pal.primary);
                    if let Some(source) = &icon.icon_bgra {
                        let pad = dp(2.0);
                        let _ = cache.icon(dc, source).and_then(|bmp| draw_bitmap(dc, &bmp, RectF::new(ir.x + pad, ir.y + pad, ir.w - pad * 2.0, ir.h - pad * 2.0)));
                    }
                    push_hit(ty, tray_item_sz, BarHitAction::TrayIcon(i));
                    ty += tray_item_sz + tray_gap;
                }
                if has_tray_overflow {
                    let ov_r = RectF::new(left_x, ty, inner_w, tray_item_sz);
                    highlight(ov_r, pal.primary);
                    draw_icon(dc, fonts, "more_horiz", dp(14.0), ov_r, pal.on_surface_variant)?;
                    push_hit(ty, tray_item_sz + dp(5.0), BarHitAction::TrayOverflow);
                }
                y += slot_h + mod_spacing;
            }
            "clock" => {
                let (slot_h, r) = slot_for(clock_h);
                let st = unsafe { GetLocalTime() };
                highlight(r, pal.primary);
                let mut cy = r.y;
                let hour = clock_hour(st.wHour, snap.config.bar.clock_24h);
                let (hh, mm) = (stack_fmt!(4, "{hour:02}"), stack_fmt!(4, "{:02}", st.wMinute));
                if use_clock_pill {
                    if show_clock_date {
                        let mon = SHORT_MONTHS[(st.wMonth as usize).saturating_sub(1).min(11)];
                        let day = stack_fmt!(4, "{}", st.wDay);
                        draw_centered_text(dc, fonts, mon, FAMILY_SANS, dp(8.8), FontEngine::weight_medium(), RectF::new(left_x, cy, inner_w, dp(11.0)), pal.on_surface_variant)?;
                        draw_centered_text(dc, fonts, day.as_str(), FAMILY_RUBIK, dp(10.8), FontEngine::weight_semibold(), RectF::new(left_x, cy + dp(10.0), inner_w, dp(13.0)), pal.on_surface)?;
                        cy += dp(26.0);
                    }
                    let pw = (inner_w - dp(1.0)).max(dp(24.0));
                    let pr = RectF::new(left_x + (inner_w - pw) * 0.5, cy, pw, pill_h);
                    fill_rr(dc, pr, (pw * 0.42).min(dp(11.0)), pal.primary)?;
                    let digit_sz = dp(if compact { 11.2 } else { 12.8 });
                    let line_h = pill_h * 0.5;
                    draw_centered_text(dc, fonts, hh.as_str(), FAMILY_RUBIK, digit_sz, FontEngine::weight_semibold(), RectF::new(pr.x, pr.y + dp(1.5), pr.w, line_h), pal.on_primary)?;
                    draw_centered_text(dc, fonts, mm.as_str(), FAMILY_RUBIK, digit_sz, FontEngine::weight_semibold(), RectF::new(pr.x, pr.y + line_h - dp(1.5), pr.w, line_h), pal.on_primary)?;
                    cy += pill_h + dp(4.0);
                    if snap.config.bar.clock_show_seconds {
                        let ss = stack_fmt!(4, ":{:02}", st.wSecond);
                        draw_centered_text(dc, fonts, ss.as_str(), FAMILY_RUBIK, dp(9.0), FontEngine::weight_medium(), RectF::new(left_x, cy - dp(1.5), inner_w, dp(12.0)), pal.on_surface_variant)?;
                        cy += dp(13.0);
                    }
                    if island_weather {
                        let temp = fmt_temp(snap.weather.temp_c);
                        draw_icon(dc, fonts, weather_glyph(snap.weather), dp(15.0), RectF::new(left_x, cy, inner_w, dp(16.0)), pal.primary)?;
                        draw_centered_text(dc, fonts, temp.as_str(), FAMILY_SANS, dp(10.5), FontEngine::weight_medium(), RectF::new(left_x, cy + dp(15.0), inner_w, dp(13.0)), pal.on_surface_variant)?;
                    }
                } else {
                    if snap.config.bar.clock_show_icon && !compact {
                        draw_icon(dc, fonts, "calendar_month", dp(16.0), RectF::new(left_x, cy, inner_w, dp(20.0)), pal.secondary)?;
                        cy += dp(20.0);
                    }
                    draw_centered_text(dc, fonts, hh.as_str(), FAMILY_RUBIK, dp(15.0), FontEngine::weight_semibold(), RectF::new(left_x, cy, inner_w, dp(19.0)), pal.on_surface)?;
                    draw_centered_text(dc, fonts, mm.as_str(), FAMILY_RUBIK, dp(15.0), FontEngine::weight_semibold(), RectF::new(left_x, cy + dp(16.0), inner_w, dp(19.0)), pal.on_surface_variant)?;
                    if snap.config.bar.clock_show_seconds {
                        let ss = stack_fmt!(4, "{:02}", st.wSecond);
                        draw_centered_text(dc, fonts, ss.as_str(), FAMILY_RUBIK, dp(11.0), FontEngine::weight_normal(), RectF::new(left_x, cy + dp(34.0), inner_w, dp(14.0)), pal.outline)?;
                    }
                }
                push_hit(y, slot_h, BarHitAction::Clock);
                y += slot_h + mod_spacing;
            }
            "weather" if weather_h > 0.0 => {
                let (slot_h, r) = slot_for(weather_h);
                highlight(r, pal.primary);
                let temp = fmt_temp(snap.weather.temp_c);
                draw_icon(dc, fonts, weather_glyph(snap.weather), dp(15.5), RectF::new(left_x, r.y, inner_w, dp(17.0)), pal.primary)?;
                draw_centered_text(dc, fonts, temp.as_str(), FAMILY_SANS, dp(10.0), FontEngine::weight_medium(), RectF::new(left_x, r.y + dp(17.0), inner_w, dp(14.0)), pal.on_surface_variant)?;
                push_hit(y, slot_h, BarHitAction::Weather);
                y += slot_h + mod_spacing;
            }
            "sysmon" => {
                let (slot_h, r) = slot_for(sysmon_h);
                highlight(r, pal.primary);
                bar_marks::draw_mini_sysmon(dc, fonts, r, scale, false, snap.gauges.cpu_pct, ram_pct(snap.gauges), pal)?;
                push_hit(y, slot_h, BarHitAction::Sysmon);
                y += slot_h + mod_spacing;
            }
            "notifications" => {
                let (slot_h, r) = slot_for(notif_h);
                highlight(r, pal.primary);
                bar_marks::draw_notif_bell(dc, fonts, r, scale, snap.notifications.len(), pal, island_tone)?;
                push_hit(y, slot_h, BarHitAction::Notifications);
                y += slot_h + mod_spacing;
            }
            "media" | "visualizer" => {
                let is_viz = name == "visualizer";
                let raw_h = if is_viz { viz_h } else { media_h };
                if raw_h > 0.0 {
                    let (slot_h, r) = slot_for(raw_h);
                    highlight(r, pal.primary);
                    if is_viz || (!has_standalone_viz && snap.media.playing) {
                        if use_tonal_groups {
                            fill_rr(dc, r, inner_w * 0.45, pill_bg)?;
                        }
                        bar_visualizer::draw_viz_slot(dc, cache, r, scale, false, snap, has_layers, &mut visualizer_rect)?;
                    } else {
                        bar_marks::draw_mini_media_eq(dc, fonts, r, scale, false, &[], pal)?;
                    }
                    push_hit(y, slot_h, BarHitAction::Media);
                    y += slot_h + mod_spacing;
                }
            }
            "keyboard_layout" if kb_h > 0.0 => {
                let (slot_h, r) = slot_for(kb_h);
                highlight(r, pal.primary);
                bar_marks::draw_keyboard_layout_badge(
                    dc,
                    fonts,
                    r,
                    scale,
                    &snap.keyboard_layout.short_label,
                    pal,
                    island_tone,
                    false,
                )?;
                push_hit(y, slot_h, BarHitAction::Status(PopoutKind::KeyboardLayout));
                y += slot_h + mod_spacing;
            }
            "status_icons" if status_h > 0.0 => {
                let (slot_h, pill_r) = slot_for(status_h);
                if use_tonal_groups {
                    fill_rr(dc, pill_r, inner_w * 0.5, pill_bg)?;
                }
                let mut sy = pill_r.y + st_pad;
                for &id in visible_status {
                    let item_h = if show_batt_pct && id == "battery" { st_item_h + dp(8.0) } else { st_item_h };
                    let ir = RectF::new(left_x, sy, inner_w, item_h);
                    highlight(RectF::new(left_x + dp(4.), sy - dp(2.), inner_w - dp(8.), item_h + dp(4.)), pal.primary);
                    let (glyph, pop, ic_col) = status_icon_meta(id, snap, island_tone);
                    if id == "battery" && (show_batt_pct || island_tone) {
                        bar_marks::draw_battery_gauge(dc, cache, fonts, ir, scale, false, snap.battery.percent, snap.battery.charging, show_batt_pct, pal, island_tone)?;
                    } else if id == "network" && (snap.config.bar.show_signal_bars || is_island) && !snap.network.is_ethernet {
                        bar_marks::draw_signal_bars(dc, ir, scale, snap.network.connected, snap.network.signal_pct, if island_tone { pal.on_surface } else { pal.secondary }, pal.on_surface.with_alpha(0.24))?;
                    } else if id == "keyboard_layout" {
                        bar_marks::draw_keyboard_layout_badge(dc, fonts, ir, scale, &snap.keyboard_layout.short_label, pal, island_tone, false)?;
                    } else {
                        draw_icon(dc, fonts, glyph, dp(if island_tone { 17.0 } else { 18.0 }), ir, ic_col)?;
                    }
                    push_hit(sy, item_h, if id == "keep_awake" { BarHitAction::KeepAwake } else { BarHitAction::Status(pop) });
                    sy += item_h + st_gap;
                }
                y += slot_h + mod_spacing;
            }
            "power" => {
                let (slot_h, r) = slot_for(dp(32.0));
                highlight(r, pal.error);
                draw_icon(dc, fonts, "power_settings_new", dp(19.0), r, pal.error)?;
                push_hit(y, slot_h, BarHitAction::Power);
                y += slot_h + mod_spacing;
            }
            _ => {}
        }
    }

    if let Some(layers) = layers {
        layers.workspace = workspace;
        layers.highlights = highlights;
        layers.island_capsule = capsule;
        layers.glass_pills = glass_pills;
        layers.highlights_below_bar = !use_tonal_groups;
        layers.visualizer_rect = visualizer_rect;
        layers.visualizer_horizontal = false;
    }
    Ok(())
}

// ============================================================================
// Panel Content Renderers (Popouts, OSD, Session, Dashboard, Notifications)
// ============================================================================

mod panels;
mod media_page;
mod media_scene;
mod playback;
pub use playback::PlaybackMotion;
pub use panels::{
    audio_app_rows, scroll_audio_apps,
    bluetooth_rows, notification_max_scroll, notification_panel_height, popout_size, wifi_rows, Hover, PopoutContent,
};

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
    let _brushes = BrushScope::enter(dc);
    panels::draw_popout_panel(dc, offset, fonts, cache, snap, kind, w, h, scale, hover_tray, switch, hover, hits)?;
    draw_floating_card_rim(dc, w, h, scale, snap)
}

/// The calendar as a popup of its own, under the time and date.
#[allow(clippy::too_many_arguments)]
pub fn draw_calendar_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    w: f32,
    h: f32,
    scale: f32,
    month_offset: i32,
    hovered: Option<usize>,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    let _brushes = BrushScope::enter(dc);
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F::default()));
    }
    let (dp, pal) = (|v: f32| v * scale, snap.palette);
    let now = unsafe { GetLocalTime() };
    let time = fmt_clock_time(&now, snap.config.bar.clock_24h, false);
    let date = format!("{}, {} {} {}", WEEKDAY_NAMES[(now.wDayOfWeek as usize).min(6)], now.wDay, MONTHS[(now.wMonth.clamp(1, 12) - 1) as usize], now.wYear);
    draw_centered_text(dc, fonts, time.as_str(), FAMILY_RUBIK, dp(34.0), FontEngine::weight_semibold(), RectF::new(0., dp(12.0), w, dp(42.0)), pal.primary)?;
    draw_centered_text(dc, fonts, &date, FAMILY_SANS, dp(13.0), FontEngine::weight_medium(), RectF::new(0., dp(54.0), w, dp(20.0)), pal.on_surface_variant)?;
    let a = &snap.config.appearance;
    let card = RectF::new(dp(12.0), dp(84.0), w - dp(24.0), h - dp(96.0));
    fill_rr(dc, card, dp(20.0), pal.layer_surface(pal.surface_container, a.surface_opacity, a.layer_opacity, snap.wall_luminance))?;
    draw_calendar_card(dc, fonts, pal, card, scale, month_offset, hovered, hits, 0.0)?;
    draw_floating_card_rim(dc, w, h, scale, snap)
}

const WEEKDAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

#[allow(clippy::too_many_arguments)]
pub fn draw_session_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    w: f32,
    h: f32,
    scale: f32,
    switch: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let _brushes = BrushScope::enter(dc);
    panels::draw_session_panel(dc, offset, fonts, snap, w, h, scale, switch, hover, hits)?;
    draw_floating_card_rim(dc, w, h, scale, snap)
}

#[allow(clippy::too_many_arguments)]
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
    let _brushes = BrushScope::enter(dc);
    panels::draw_osd_panel(dc, offset, fonts, snap, kind, w, h, scale)?;
    draw_floating_card_rim(dc, w, h, scale, snap)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_notifications_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    toast: Option<&NotificationItem>,
    expanded: &[String],
    first: usize,
    w: f32,
    h: f32,
    scale: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let _brushes = BrushScope::enter(dc);
    panels::draw_notifications_panel(dc, offset, fonts, cache, snap, toast, expanded, first, w, h, scale, hover, hits)?;
    draw_floating_card_rim(dc, w, h, scale, snap)
}

use super::dashboard::{Dashboard, HEADER_TABS, SETTINGS_TAB};

pub fn draw_dashboard_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    update_left: i32,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    dashboard: &Dashboard,
    cache: &RenderCache,
    playback: &PlaybackMotion,
    cal_month_offset: i32,
    viz_phase: f32,
    audio_peak: f32,
    smooth_cpu: f32,
    smooth_ram: f32,
    smooth_disk: f32,
    smooth_gpu: f32,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    out_hits.clear();
    let _brushes = BrushScope::enter(dc);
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
                let card = RectF::new(pad, body_y, inner_w, inner_h);
                return media_page::draw(
                    dc, fonts, snap, card, card_bg, card_rim, scale, cache, playback, dashboard,
                    viz_phase, audio_peak, hovered_panel_idx, out_hits,
                );
            }
            2 => {
                return panels::draw_performance(
                    dc, fonts, snap, RectF::new(0., split, w, h - split), scale, cache,
                    [smooth_ram, smooth_cpu, smooth_gpu, smooth_disk],
                );
            }
            3 => {
                return panels::draw_weather(dc, fonts, snap, RectF::new(0., split, w, h - split), scale, cache);
            }
            SETTINGS_TAB => {
                return panels::draw_settings(
                    dc, fonts, snap, RectF::new(0., split, w, h - split), scale, dashboard, hovered_panel_idx, out_hits,
                );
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
            panels::draw_weather_tile(dc, fonts, snap, wx_rect, scale, cache)?;
        }

        let user_x = wx_rect.right() + gap;
        let user_rect = RectF::new(user_x, body_y, left_area_w - wx_w - gap, row0_h);
        let avatar_index = out_hits.len();
        if user_rect.right() + 2. > left {
            fill_m3_card(dc, user_rect, dp(20.), card_bg, card_rim, scale)?;
            panels::profile(dc, fonts, snap, user_rect, scale, cache, left, hovered_panel_idx == Some(avatar_index))?;
        }
        let rect = panels::profile_avatar_hit(user_rect, scale);
        out_hits.push(PanelHitRegion { rect, action: PanelClickAction::SettingsPage });

        // --- Row 1 Col 0: DateTime.qml ---
        let dt_w = dp(100.0);
        let dt_rect = RectF::new(pad, row1_y, dt_w, row1_h);
        if dt_rect.right() + 2. > left {
            fill_m3_card(dc, dt_rect, dp(20.0), card_bg, card_rim, scale)?;
            let st = unsafe { GetLocalTime() };
            let hour = clock_hour(st.wHour, snap.config.bar.clock_24h);
            let hh = stack_fmt!(4, "{hour:02}");
            let mm = stack_fmt!(4, "{:02}", st.wMinute);
            let wd = WEEKDAYS.get(st.wDayOfWeek as usize).copied().unwrap_or("");
            let day_tag = stack_fmt!(16, "{wd}, {}", st.wDay);
            let dcy = dt_rect.y + row1_h * 0.45;
            draw_centered_text(dc, fonts, hh.as_str(), FAMILY_RUBIK, dp(32.0), FontEngine::weight_semibold(), RectF::new(dt_rect.x, dcy - dp(58.0), dt_w, dp(40.0)), pal.secondary)?;
            draw_centered_text(dc, fonts, "•••", FAMILY_RUBIK, dp(20.0), FontEngine::weight_normal(), RectF::new(dt_rect.x, dcy - dp(16.0), dt_w, dp(26.0)), pal.primary)?;
            draw_centered_text(dc, fonts, mm.as_str(), FAMILY_RUBIK, dp(32.0), FontEngine::weight_semibold(), RectF::new(dt_rect.x, dcy + dp(12.0), dt_w, dp(40.0)), pal.secondary)?;
            draw_centered_text(dc, fonts, day_tag.as_str(), FAMILY_SANS, dp(14.0), FontEngine::weight_medium(), RectF::new(dt_rect.x, dt_rect.bottom() - dp(50.0), dt_w, dp(20.0)), pal.tertiary)?;
        }

        // The four meters share a baseline.
        let res_w = dp(crate::render::dashboard::OVERVIEW_METERS_W);
        let res_x = pad + left_area_w - res_w;
        let res_rect = RectF::new(res_x, row1_y, res_w, row1_h);
        if res_rect.right() + 2. > left {
            fill_m3_card(dc, res_rect, dp(20.), card_bg, card_rim, scale)?;
            let meters = [
                ("memory", smooth_cpu, pal.primary),
                ("memory_alt", smooth_ram, pal.tertiary),
                ("desktop_windows", smooth_gpu, mix_rgba(pal.primary, pal.tertiary, 0.5)),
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
                let pct_str = stack_fmt!(8, "{pct:.0}%");
                draw_centered_text(dc, fonts, pct_str.as_str(), FAMILY_RUBIK, dp(10.5), FontEngine::weight_medium(), RectF::new(x, res_rect.y + dp(14.), dp(30.), dp(20.)), accent)?;
                draw_icon(dc, fonts, glyph, dp(18.), RectF::new(x, base + dp(10.), dp(30.), dp(22.)), accent)?;
            }
        }

        // --- Row 1 Col 1: Interactive Calendar.qml ---
        let cal_x = dt_rect.right() + gap;
        let cal_w = (res_x - cal_x - gap).max(dp(180.0));
        let cal_rect = RectF::new(cal_x, row1_y, cal_w, row1_h);
        if cal_rect.right() + 2. > left {
            fill_m3_card(dc, cal_rect, dp(20.0), card_bg, card_rim, scale)?;
        }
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
        if snap.media.can_seek && snap.media.timeline.as_ref().is_some_and(|t| t.duration > 0.) {
            // A thumb at the playhead shows the arc can be clicked.
            if hovered_panel_idx == Some(out_hits.len()) {
                let angle = std::f32::consts::PI * (prog_frac - 1.);
                let knob = brush(dc, pal.primary)?;
                unsafe {
                    dc.FillEllipse(&D2D1_ELLIPSE {
                        point: Vector2::new(mcx + arc_r * angle.cos(), art_cy + arc_r * angle.sin()),
                        radiusX: dp(6.), radiusY: dp(6.),
                    }, &knob);
                }
            }
            let slop = dp(10.);
            let reach = arc_r + slop;
            out_hits.push(PanelHitRegion {
                rect: RectF::new(mcx - reach, art_cy - reach, 2. * reach, reach + slop),
                action: PanelClickAction::MediaSeekArc { cx: mcx, cy: art_cy, r: arc_r, slop },
            });
        }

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
        if snap.media.sessions.len() > 1 {
            let artist_bottom = text_y + dp(71.0);
            let transport_top = control_y - dp(28.0);
            if transport_top - artist_bottom >= dp(28.0) {
                let pill_h = dp(24.0);
                let pill_w = (media_w - dp(28.0)).min(dp(156.0));
                let pill_r = RectF::new(
                    mcx - pill_w * 0.5,
                    (artist_bottom + transport_top - pill_h) * 0.5,
                    pill_w,
                    pill_h,
                );
                let hovered = hovered_panel_idx == Some(out_hits.len());
                let (sel_idx, sel) = snap
                    .media
                    .sessions
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.selected)
                    .unwrap_or((0, &snap.media.sessions[0]));
                let bg = brush(dc, pal.surface_container_high.with_alpha(0.84))?;
                let rim = brush(dc, pal.outline_variant.with_alpha(if hovered { 0.55 } else { 0.30 }))?;
                let rr = rrect(pill_r, pill_h * 0.5);
                unsafe {
                    dc.FillRoundedRectangle(&rr, &bg);
                    if hovered {
                        let wash = brush(dc, pal.primary.with_alpha(0.14))?;
                        dc.FillRoundedRectangle(&rr, &wash);
                    }
                    dc.DrawRoundedRectangle(&rr, &rim, dp(1.0).max(1.0), None);
                }
                let mut left_pad = dp(10.0);
                if sel.playing {
                    let dot = brush(dc, pal.primary)?;
                    unsafe {
                        dc.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2::new(pill_r.x + dp(11.0), pill_r.y + pill_h * 0.5),
                                radiusX: dp(2.75),
                                radiusY: dp(2.75),
                            },
                            &dot,
                        );
                    }
                    left_pad = dp(18.0);
                }
                let label = format!("{} · {}/{}", sel.name, sel_idx + 1, snap.media.sessions.len());
                let icon_w = dp(22.0);
                draw_text(
                    dc,
                    fonts,
                    &label,
                    FAMILY_SANS,
                    dp(11.5),
                    FontEngine::weight_medium(),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(pill_r.x + left_pad, pill_r.y, (pill_w - left_pad - icon_w).max(dp(20.0)), pill_h),
                    if hovered { pal.primary } else { pal.on_surface_variant },
                    false,
                )?;
                draw_text(
                    dc,
                    fonts,
                    "swap_horiz",
                    FAMILY_ICONS,
                    dp(13.5),
                    FontEngine::weight_normal(),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(pill_r.right() - icon_w - dp(2.0), pill_r.y, icon_w, pill_h),
                    if hovered { pal.primary } else { pal.on_surface_variant.with_alpha(0.75) },
                    false,
                )?;
                out_hits.push(PanelHitRegion {
                    rect: pill_r,
                    action: PanelClickAction::MediaCycleSession(1),
                });
            }
        }
        playback::transport(dc, cache, pal, playback, Vector2::new(mcx,control_y),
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
    if !dashboard.page_snapshot {
        draw_floating_card_rim(dc, w, h, scale, snap)?;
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
    let path = build_notch_path(dc, r, rad.min(r.h).min(r.w * 0.5).max(0.5), BarPosition::Bottom, None)?;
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

fn bitmap_brush(
    dc: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    dst: RectF,
) -> Result<ID2D1BitmapBrush1> {
    let snapped = RectF::new(
        dst.x.round(),
        dst.y.round(),
        dst.w.round().max(1.0),
        dst.h.round().max(1.0),
    );
    let sz = unsafe { bitmap.GetSize() };
    let bmp_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
        extendModeX: D2D1_EXTEND_MODE_CLAMP,
        extendModeY: D2D1_EXTEND_MODE_CLAMP,
        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
    };
    let brush_props = D2D1_BRUSH_PROPERTIES {
        opacity: 1.0,
        transform: Matrix3x2 {
            M11: snapped.w / sz.width.max(1.0),
            M12: 0.0,
            M21: 0.0,
            M22: snapped.h / sz.height.max(1.0),
            M31: snapped.x,
            M32: snapped.y,
        },
    };
    unsafe { dc.CreateBitmapBrush(bitmap, Some(&bmp_props), Some(&brush_props)) }
}

fn draw_rounded_bitmap(dc: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, dst: RectF, rad: f32) -> Result<()> {
    let br = bitmap_brush(dc, bitmap, dst)?;
    unsafe { dc.FillRoundedRectangle(&rrect(dst, rad), &br) };
    Ok(())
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
    let dst = RectF::new(cx - max_r, cy - max_r, max_r * 2.0, max_r * 2.0);
    let br = bitmap_brush(dc, bitmap, dst)?;
    unsafe { dc.FillGeometry(&clip_geom, &br, None) };
    Ok(())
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
    let dst = RectF::new(cx - r, cy - r, r * 2.0, r * 2.0);
    let br = bitmap_brush(dc, bitmap, dst)?;
    let ellipse = D2D1_ELLIPSE {
        point: Vector2::new(cx, cy),
        radiusX: r,
        radiusY: r,
    };
    unsafe { dc.FillEllipse(&ellipse, &br) };
    Ok(())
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
    let header = stack_fmt!(24, "{} {disp_year}", MONTHS[disp_month as usize - 1]);

    if hovered_panel_idx == Some(first) {
        fill_rr(dc, prev_r, nav_sz * 0.5, pal.primary.with_alpha(0.14))?;
    }
    draw_icon(dc, fonts, "chevron_left", dp(16.0), prev_r, pal.on_surface_variant)?;
    if hovered_panel_idx == Some(first + 1) && month_offset != 0 {
        fill_rr(dc, title_r, dp(12.0), pal.primary.with_alpha(0.14))?;
    }
    draw_centered_text(dc, fonts, header.as_str(), FAMILY_SANS, dp(15.0), FontEngine::weight_semibold(), title_r, pal.primary)?;
    if hovered_panel_idx == Some(first + 2) {
        fill_rr(dc, next_r, nav_sz * 0.5, pal.primary.with_alpha(0.14))?;
    }
    draw_icon(dc, fonts, "chevron_right", dp(16.0), next_r, pal.on_surface_variant)?;

    let grid_x = r.x + dp(12.0);
    let cell_w = (r.w - dp(24.0)) / 7.0;
    let mut gy = r.y + dp(43.0);
    for (i, d) in WEEKDAYS.iter().enumerate() {
        draw_centered_text(dc, fonts, d, FAMILY_SANS, dp(12.5), FontEngine::weight_medium(), RectF::new(grid_x + i as f32 * cell_w, gy, cell_w, dp(19.0)), pal.on_surface_variant)?;
    }
    gy += dp(25.0);

    let days_in_m = days_in_month(disp_year, disp_month);
    let first_dow = weekday_of_date(disp_year, disp_month, 1);
    let rows = (first_dow + days_in_m as usize).div_ceil(7);
    let cell_h = (r.bottom() - gy - dp(12.0)) / rows as f32;
    let days_before = if disp_month == 1 { days_in_month(disp_year - 1, 12) } else { days_in_month(disp_year, disp_month - 1) };

    for slot in 0..rows * 7 {
        let (day, in_month) = if slot < first_dow {
            (days_before - (first_dow - slot - 1) as u32, false)
        } else {
            let d = (slot - first_dow) as u32 + 1;
            if d <= days_in_m { (d, true) } else { (d - days_in_m, false) }
        };
        let cr = RectF::new(grid_x + (slot % 7) as f32 * cell_w, gy + (slot / 7) as f32 * cell_h, cell_w, cell_h);
        let is_today = in_month && month_offset == 0 && day == st.wDay as u32;
        let ink = if is_today { pal.on_primary } else if in_month { pal.on_surface } else { pal.outline.with_alpha(0.6) };
        if is_today {
            let sz = (cell_h.min(cell_w) - dp(2.0)).min(dp(34.));
            fill_rr(dc, RectF::new(cr.x + (cr.w - sz) * 0.5, cr.y + (cr.h - sz) * 0.5, sz, sz), sz * 0.5, pal.primary)?;
        }
        let day_s = stack_fmt!(8, "{day}");
        draw_centered_text(dc, fonts, day_s.as_str(), FAMILY_SANS, dp(14.0), if is_today { FontEngine::weight_bold() } else { FontEngine::weight_normal() }, cr, ink)?;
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

/// Everything the bar shows about audio: two glyphs and whether each is red.
pub fn audio_bar_key(a: &AudioState) -> (&'static str, bool, bool) {
    (volume_icon(a.volume, a.muted), a.muted, a.mic_muted)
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
