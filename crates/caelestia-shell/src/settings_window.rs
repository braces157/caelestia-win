//! On-demand standalone frosted-glass Win32 Settings window (0 MB idle RAM when closed).
//!
//! Lives as `Option<SettingsWindow>` on `ShellApp`: constructed only when the user opens
//! Settings, and completely destroyed on `Drop` when closed (`X`, `Esc`, or `WM_CLOSE`),
//! releasing all DWM targets, Composition surfaces, and Win32 handles.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::{w, Interface, Result};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionGeometry,
    CompositionRoundedRectangleGeometry, CompositionStretch, CompositionSurfaceBrush,
    ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_CONTROL, VK_ESCAPE, VK_MENU, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCAPTION, IDC_ARROW, IDC_HAND, IDC_IBEAM,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_SETCURSOR, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows_numerics::Vector2;

use caelestia_core::color::Rgba;
use caelestia_core::geometry::RectF;
use caelestia_core::settings::Slider;

use crate::launcher_window::{typed, LauncherInput};
use crate::platform::monitors::MonitorDesc;
use crate::render::compositor::{blur_brush, enable_host_backdrop, GraphicsEngine};
use crate::render::draw::{PanelClickAction, PanelHitRegion};

// ============================================================================
// Layout constants (in dp, scaled per-monitor)
// ============================================================================

pub const WINDOW_WIDTH_DP: f32 = 960.0;
pub const WINDOW_HEIGHT_DP: f32 = 620.0;
pub const MONITOR_MARGIN_DP: f32 = 80.0;
pub const CORNER_RADIUS_DP: f32 = 22.0;
pub const NAV_WIDTH_DP: f32 = 192.0;
pub const HEADER_HEIGHT_DP: f32 = 60.0;
pub const SCROLL_STEP_DP: f32 = 48.0;

// ============================================================================
// Pure geometry / input math helpers (unit-testable without a window)
// ============================================================================

/// Computes the effective logical dp scale used by `draw_settings_hub`,
/// `SettingsWindow` clip radius, header drag region, and wheel scrolling.
pub fn effective_scale(width_px: f32, height_px: f32, raw_scale: f32) -> f32 {
    let raw = raw_scale.max(0.5);
    let fit = (width_px / (WINDOW_WIDTH_DP * raw))
        .min(height_px / (WINDOW_HEIGHT_DP * raw))
        .min(1.0);
    (raw * fit).max(0.5)
}

/// Computes the target window rectangle for `WM_DPICHANGED` at `raw_scale` (restoring the
/// native `960x620 dp` window size on larger displays and clamping to the destination work area
/// on smaller/portrait displays) while preserving the suggested origin to avoid drag oscillation.
pub fn clamp_dpi_rect(suggested: RECT, work: Option<RECT>, raw_scale: f32) -> RECT {
    let scale = raw_scale.max(0.5);
    let mut w = (WINDOW_WIDTH_DP * scale).round().max(1.0) as i32;
    let mut h = (WINDOW_HEIGHT_DP * scale).round().max(1.0) as i32;
    if let Some(area) = work
        && area.right > area.left
        && area.bottom > area.top
    {
        let margin = (MONITOR_MARGIN_DP * scale).round() as i32;
        let max_w = ((area.right - area.left) - margin).max(1);
        let max_h = ((area.bottom - area.top) - margin).max(1);
        w = w.min(max_w);
        h = h.min(max_h);
    }
    RECT {
        left: suggested.left,
        top: suggested.top,
        right: suggested.left + w,
        bottom: suggested.top + h,
    }
}

fn monitor_work_for_rect(rc: &RECT) -> Option<RECT> {
    let hmon = unsafe { MonitorFromRect(rc, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        let area = if mi.rcWork.right > mi.rcWork.left && mi.rcWork.bottom > mi.rcWork.top {
            mi.rcWork
        } else {
            mi.rcMonitor
        };
        Some(area)
    } else {
        None
    }
}

/// Computes `(x, y, width, height, scale)` in physical pixels for centering the
/// Settings window on `mon` while clamping to `mon_size - 80dp`.
pub fn compute_window_rect(mon: &MonitorDesc) -> (i32, i32, i32, i32, f32) {
    let scale = if mon.dpi > 0 { mon.scale() } else { 1.0 };
    let area = if mon.work.right > mon.work.left && mon.work.bottom > mon.work.top {
        mon.work
    } else {
        mon.rect
    };
    let area_w = (area.right - area.left).max(1);
    let area_h = (area.bottom - area.top).max(1);
    let margin_px = (MONITOR_MARGIN_DP * scale).round() as i32;
    let max_w = (area_w - margin_px).max(1);
    let max_h = (area_h - margin_px).max(1);
    let target_w = (WINDOW_WIDTH_DP * scale).round() as i32;
    let target_h = (WINDOW_HEIGHT_DP * scale).round() as i32;
    let w = target_w.min(max_w).max(1);
    let h = target_h.min(max_h).max(1);
    let x = area.left + (area_w - w) / 2;
    let y = area.top + (area_h - h) / 2;
    (x, y, w, h, scale)
}

/// Maps a pointer X coordinate to a clamped slider fraction in `0.0..=1.0`.
pub fn slider_fraction(rect: RectF, x: f32) -> f32 {
    if rect.w <= 0.0 || !rect.w.is_finite() {
        return 0.0;
    }
    ((x - rect.x) / rect.w).clamp(0.0, 1.0)
}

/// Returns `true` if `(x, y)` lies inside the draggable content header strip
/// (`x >= nav_w && y < header_h`) and does not overlap an interactive hit region.
pub fn is_draggable_header_point(x: f32, y: f32, scale: f32, over_hit: bool) -> bool {
    if over_hit {
        return false;
    }
    let nav_w = NAV_WIDTH_DP * scale;
    let header_h = HEADER_HEIGHT_DP * scale;
    x >= nav_w && y >= 0.0 && y < header_h
}

/// Converts a Win32 `WM_MOUSEWHEEL` delta (120 per notch) into a scroll step in pixels.
pub fn wheel_scroll_delta_px(delta: i32, scale: f32) -> f32 {
    (delta as f32 / 120.0) * SCROLL_STEP_DP * scale
}

/// Clamps a scroll offset to `0.0..=max_scroll_px` (with NaN / negative max safety).
pub fn clamp_scroll_px(scroll_px: f32, max_scroll_px: f32) -> f32 {
    let max_clamped = if max_scroll_px.is_finite() {
        max_scroll_px.max(0.0)
    } else {
        0.0
    };
    if !scroll_px.is_finite() {
        return 0.0;
    }
    scroll_px.clamp(0.0, max_clamped)
}

/// Computes the next scroll offset for a wheel delta (`+120` scrolls up, `-120` scrolls down).
pub fn apply_wheel_scroll(scroll_px: f32, max_scroll_px: f32, delta: i32, scale: f32) -> f32 {
    clamp_scroll_px(scroll_px - wheel_scroll_delta_px(delta, scale), max_scroll_px)
}

/// Effective HostBackdrop blur sigma (dp) for the Settings window.
/// Ensures frosted glass remains smooth (`>= 18.0 dp`) when enabled, while honoring `0.0` when off.
pub fn effective_blur_sigma_dp(blur_sigma_dp: f32) -> f32 {
    if blur_sigma_dp.is_finite() && blur_sigma_dp > 0.0 {
        blur_sigma_dp.max(18.0)
    } else {
        0.0
    }
}

// ============================================================================
// Events & single-threaded shared input state
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsWindowEvent {
    /// Click on a nav tab, preset, style card, toggle, close, reset, edit config, startup, etc.
    Action(PanelClickAction),
    /// Live smooth slider drag update in `0.0..=1.0`.
    SliderDrag { slider: Slider, fraction: f32 },
    /// Mouse wheel delta (`+120` up, `-120` down).
    Scroll(i32),
    /// Typed or pasted text, `Accept` for Enter, and `Close` when the text field is left.
    Typed(LauncherInput),
    /// Hovered hit-region index changed.
    Hover(Option<usize>),
    /// User requested closing the window (`X` button, `Esc` key, or `WM_CLOSE`).
    Closed,
    /// Visual state changed and requires a repaint.
    RedrawNeeded,
    /// Monitor DPI changed (e.g. window dragged across monitors with different scaling).
    DpiChanged { width_px: i32, height_px: i32, raw_scale: f32 },
}

struct WindowInputState {
    scale: f32,
    hits: Vec<PanelHitRegion>,
    hovered_idx: Option<usize>,
    dragging_slider: Option<(Slider, RectF, f32)>,
    scroll_px: f32,
    /// `None` means the caller manages & clamps `scroll_px` externally via `Scroll(delta)`.
    max_scroll_px: Option<f32>,
    dirty: bool,
    closed: bool,
    surrogate: Option<u16>,
    /// A text field has the keyboard.
    typing: bool,
    events: Vec<SettingsWindowEvent>,
    on_msg: Box<dyn Fn() + Send + Sync + 'static>,
}

impl WindowInputState {
    fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        self.hits.iter().rposition(|hr| hr.contains(x, y))
    }

    fn push_event(&mut self, ev: SettingsWindowEvent) {
        self.events.push(ev);
    }

    fn set_hover(&mut self, next: Option<usize>) -> bool {
        if self.hovered_idx == next {
            return false;
        }
        self.hovered_idx = next;
        self.dirty = true;
        self.push_event(SettingsWindowEvent::Hover(next));
        true
    }

    /// Types the first line of a text.
    fn paste(&mut self, text: &str) {
        let line = text.trim().lines().next().unwrap_or_default();
        self.events.extend(line.chars().filter(|c| !c.is_control()).take(60).map(|c| SettingsWindowEvent::Typed(LauncherInput::Char(c))));
    }

    fn request_close(&mut self) -> bool {
        if self.closed {
            return false;
        }
        self.closed = true;
        self.dragging_slider = None;
        self.push_event(SettingsWindowEvent::Closed);
        true
    }
}

#[inline]
fn dcomp_color(c: Rgba) -> Color {
    Color { A: c.a, R: c.r, G: c.g, B: c.b }
}

fn apply_blur(gfx: &GraphicsEngine, visual: &SpriteVisual, sigma_px: f32) -> Result<()> {
    if sigma_px > 0.0 {
        visual.SetBrush(&blur_brush(gfx, sigma_px)?)?;
        visual.SetIsVisible(true)?;
    } else {
        visual.SetIsVisible(false)?;
        let _ = visual.SetBrush(None);
    }
    Ok(())
}

unsafe fn destroy_hwnd_and_state(hwnd: HWND, raw_userdata: isize) {
    // Clear GWLP_USERDATA first so WM_DESTROY or late messages cannot dereference freed state.
    unsafe {
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        let _ = DestroyWindow(hwnd);
        if raw_userdata != 0 {
            drop(Rc::from_raw(raw_userdata as *const RefCell<WindowInputState>));
        }
    }
}

struct InitHwndGuard {
    hwnd: HWND,
    raw_userdata: isize,
    armed: bool,
}

impl Drop for InitHwndGuard {
    fn drop(&mut self) {
        if self.armed {
            unsafe { destroy_hwnd_and_state(self.hwnd, self.raw_userdata) };
        }
    }
}

// ============================================================================
// Window class registration & Win32 message procedure
// ============================================================================

fn ensure_window_class(hinst: HINSTANCE) -> Result<()> {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let ok = *REGISTERED.get_or_init(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("CaelestiaSettingsWnd"),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    });
    if ok {
        Ok(())
    } else {
        Err(windows::core::Error::from_win32())
    }
}

fn track_mouse_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut tme);
    }
}

fn clipboard_text(hwnd: HWND) -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let start = GlobalLock(memory) as *const u16;
            if start.is_null() { return None; }
            // Only the start is used. Other programs wrote this, so do not count on a closing zero.
            let units = std::slice::from_raw_parts(start, (GlobalSize(memory) / 2).min(4096));
            let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

#[inline]
fn decode_mouse_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<WindowInputState>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*ptr };

    match msg {
        WM_SETCURSOR => {
            let cursor = cell.try_borrow().map_or(IDC_ARROW, |st| {
                match st.hovered_idx.and_then(|i| st.hits.get(i)) {
                    Some(hit) if hit.action == PanelClickAction::WeatherField => IDC_IBEAM,
                    _ if st.hovered_idx.is_some() || st.dragging_slider.is_some() => IDC_HAND,
                    _ => IDC_ARROW,
                }
            });
            unsafe {
                if let Ok(cur) = LoadCursorW(None, cursor) {
                    SetCursor(Some(cur));
                }
            }
            return LRESULT(1);
        }
        WM_MOUSEMOVE => {
            let (x, y) = decode_mouse_xy(lparam);
            let (mut wake, mut track) = (false, false);
            if let Ok(mut st) = cell.try_borrow_mut() {
                if let Some((slider, rect, last_frac)) = st.dragging_slider {
                    let frac = slider_fraction(rect, x);
                    if (frac - last_frac).abs() > 1e-4 {
                        st.dragging_slider = Some((slider, rect, frac));
                        st.dirty = true;
                        st.push_event(SettingsWindowEvent::SliderDrag { slider, fraction: frac });
                        wake = true;
                    }
                } else {
                    track = true;
                    let next = st.hit_test(x, y);
                    wake = st.set_hover(next);
                }
            }
            if track { track_mouse_leave(hwnd); }
            if wake { invoke_wake(cell); }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            let wake = cell.try_borrow_mut().ok()
                .is_some_and(|mut st| st.dragging_slider.is_none() && st.set_hover(None));
            if wake { invoke_wake(cell); }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = decode_mouse_xy(lparam);
            enum DownAction { None, CaptureSlider, StartWindowDrag, WakeOnly }
            let mut action = DownAction::None;
            let mut left_field = false;
            if let Ok(mut st) = cell.try_borrow_mut() {
                let hit = st.hit_test(x, y).map(|i| st.hits[i].clone());
                let on_field = hit.as_ref().is_some_and(|hr| hr.action == PanelClickAction::WeatherField);
                left_field = std::mem::replace(&mut st.typing, on_field) && !on_field;
                if left_field { st.push_event(SettingsWindowEvent::Typed(LauncherInput::Close)); }
                match hit {
                    Some(hr) => match hr.action {
                        PanelClickAction::SettingSlider(slider) => {
                            let frac = slider_fraction(hr.rect, x);
                            st.dragging_slider = Some((slider, hr.rect, frac));
                            st.dirty = true;
                            st.push_event(SettingsWindowEvent::SliderDrag { slider, fraction: frac });
                            action = DownAction::CaptureSlider;
                        }
                        other => {
                            let close = matches!(other, PanelClickAction::CloseSettings);
                            st.dirty = true;
                            st.push_event(SettingsWindowEvent::Action(other));
                            if close { st.request_close(); }
                            action = DownAction::WakeOnly;
                        }
                    },
                    None if is_draggable_header_point(x, y, st.scale, false) => {
                        action = DownAction::StartWindowDrag;
                    }
                    None => {}
                }
            }
            if left_field { invoke_wake(cell); }
            match action {
                DownAction::CaptureSlider => {
                    unsafe { let _ = SetCapture(hwnd); }
                    invoke_wake(cell);
                }
                DownAction::StartWindowDrag => unsafe {
                    // Synchronous OS-native drag; RefCell borrow is already dropped.
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                },
                DownAction::WakeOnly => invoke_wake(cell),
                DownAction::None => {}
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if cell.try_borrow_mut().ok().is_some_and(|mut st| st.dragging_slider.take().is_some()) {
                unsafe { let _ = ReleaseCapture(); }
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut st) = cell.try_borrow_mut() { st.dragging_slider = None; }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16 as i32;
            if delta == 0 { return LRESULT(0); }
            let mut wake = false;
            if let Ok(mut st) = cell.try_borrow_mut() {
                if let Some(max_scroll) = st.max_scroll_px {
                    let next = apply_wheel_scroll(st.scroll_px, max_scroll, delta, st.scale);
                    if (next - st.scroll_px).abs() > 0.01 {
                        st.scroll_px = next;
                        st.dirty = true;
                        st.push_event(SettingsWindowEvent::Scroll(delta));
                        wake = true;
                    }
                } else {
                    st.dirty = true;
                    st.push_event(SettingsWindowEvent::Scroll(delta));
                    wake = true;
                }
            }
            if wake {
                invoke_wake(cell);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            let wake = cell.try_borrow_mut().ok().is_some_and(|mut st| {
                if std::mem::take(&mut st.typing) {
                    st.push_event(SettingsWindowEvent::Typed(LauncherInput::Close));
                    true
                } else {
                    st.request_close()
                }
            });
            if wake { invoke_wake(cell); }
            return LRESULT(0);
        }
        // By key and not by character, as the letter on it depends on the keyboard layout.
        WM_KEYDOWN if wparam.0 == VK_V.0 as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 } => {
            if cell.try_borrow().is_ok_and(|st| st.typing)
                && let Some(text) = clipboard_text(hwnd)
            {
                if let Ok(mut st) = cell.try_borrow_mut() { st.paste(&text); }
                invoke_wake(cell);
            }
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            let wake = cell.try_borrow_mut().ok().is_some_and(|mut st| {
                if !st.typing { return false; }
                let input = if unit == 0x0D { Some(LauncherInput::Accept) } else { typed(&mut st.surrogate, unit) };
                input.map(|input| st.push_event(SettingsWindowEvent::Typed(input))).is_some()
            });
            if wake { invoke_wake(cell); }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            let (mut release, mut wake) = (false, false);
            if let Ok(mut st) = cell.try_borrow_mut() {
                release = st.dragging_slider.take().is_some();
                wake = st.set_hover(None);
            }
            if release && unsafe { GetCapture() } == hwnd {
                unsafe { let _ = ReleaseCapture(); }
            }
            if wake { invoke_wake(cell); }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let rect_ptr = lparam.0 as *const RECT;
            if !rect_ptr.is_null() && new_dpi > 0 {
                let suggested = unsafe { *rect_ptr };
                let raw_scale = new_dpi as f32 / 96.0;
                let rc = clamp_dpi_rect(suggested, monitor_work_for_rect(&suggested), raw_scale);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                unsafe {
                    let _ = SetWindowPos(hwnd, None, rc.left, rc.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                if let Ok(mut st) = cell.try_borrow_mut() {
                    st.scale = effective_scale(w as f32, h as f32, raw_scale);
                    st.hits.clear();
                    st.hovered_idx = None;
                    st.dragging_slider = None;
                    st.dirty = true;
                    st.push_event(SettingsWindowEvent::DpiChanged { width_px: w, height_px: h, raw_scale });
                }
                invoke_wake(cell);
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            if cell.try_borrow_mut().ok().is_some_and(|mut st| st.request_close()) {
                invoke_wake(cell);
            }
            return LRESULT(0);
        }
        WM_DESTROY => return LRESULT(0),
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn invoke_wake(cell: &RefCell<WindowInputState>) {
    if let Ok(st) = cell.try_borrow() {
        (st.on_msg)();
    }
}

// ============================================================================
// Standalone SettingsWindow host
// ============================================================================

pub struct SettingsWindow {
    hwnd: HWND,
    raw_userdata: isize,
    width_px: i32,
    height_px: i32,
    scale: f32,
    tint: Rgba,
    blur_sigma_dp: f32,
    blur_sigma_px: f32,
    target: Option<DesktopWindowTarget>,
    root: ContainerVisual,
    blur_visual: SpriteVisual,
    tint_visual: SpriteVisual,
    tint_brush: CompositionColorBrush,
    content_visual: SpriteVisual,
    content_surface: CompositionDrawingSurface,
    clip_geom: CompositionRoundedRectangleGeometry,
    input: Rc<RefCell<WindowInputState>>,
    scratch_hits: Vec<PanelHitRegion>,
}

impl SettingsWindow {
    /// Creates and displays a centered, frosted-glass, borderless Settings window
    /// on `mon`. Dropping the returned handle destroys the HWND and frees all GPU resources.
    pub fn open(
        hinst: HINSTANCE,
        gfx: &GraphicsEngine,
        mon: &MonitorDesc,
        tint: Rgba,
        blur_sigma_dp: f32,
        on_msg: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::open_inner(hinst, gfx, mon, tint, blur_sigma_dp, true, on_msg)
    }

    fn open_inner(
        hinst: HINSTANCE,
        gfx: &GraphicsEngine,
        mon: &MonitorDesc,
        tint: Rgba,
        blur_sigma_dp: f32,
        show: bool,
        on_msg: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        ensure_window_class(hinst)?;

        let (x, y, width_px, height_px, raw_scale) = compute_window_rect(mon);
        let scale = effective_scale(width_px as f32, height_px as f32, raw_scale);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("CaelestiaSettingsWnd"),
                w!("Caelestia Settings"),
                WS_POPUP,
                x,
                y,
                width_px,
                height_px,
                None,
                None,
                Some(hinst),
                None,
            )?
        };

        let input = Rc::new(RefCell::new(WindowInputState {
            scale,
            hits: Vec::new(),
            hovered_idx: None,
            dragging_slider: None,
            scroll_px: 0.0,
            max_scroll_px: None,
            dirty: true,
            closed: false,
            surrogate: None,
            typing: false,
            events: Vec::new(),
            on_msg: Box::new(on_msg),
        }));

        let raw_userdata = Rc::into_raw(Rc::clone(&input)) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_userdata);
        }
        let mut guard = InitHwndGuard {
            hwnd,
            raw_userdata,
            armed: true,
        };

        enable_host_backdrop(hwnd);

        let desktop_interop: ICompositorDesktopInterop = gfx.compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let size_f = Vector2::new(width_px as f32, height_px as f32);
        let radius_px = (CORNER_RADIUS_DP * scale).min(size_f.X * 0.5).min(size_f.Y * 0.5);

        let root = gfx.compositor.CreateContainerVisual()?;
        root.SetSize(size_f)?;
        let clip_geom = gfx.compositor.CreateRoundedRectangleGeometry()?;
        clip_geom.SetSize(size_f)?;
        clip_geom.SetCornerRadius(Vector2::new(radius_px, radius_px))?;
        let clip_base: CompositionGeometry = clip_geom.cast()?;
        root.SetClip(&gfx.compositor.CreateGeometricClipWithGeometry(&clip_base)?)?;
        target.SetRoot(&root)?;
        let children = root.Children()?;

        // Frosted HostBackdrop blur layer — lazy-allocated only when blur > 0 dp.
        let blur_sigma_px = effective_blur_sigma_dp(blur_sigma_dp) * scale;
        let blur_visual = gfx.compositor.CreateSpriteVisual()?;
        blur_visual.SetSize(size_f)?;
        apply_blur(gfx, &blur_visual, blur_sigma_px)?;
        children.InsertAtTop(&blur_visual)?;

        // Dynamic surface tint layer.
        let tint_brush = gfx.compositor.CreateColorBrushWithColor(dcomp_color(tint))?;
        let tint_visual = gfx.compositor.CreateSpriteVisual()?;
        tint_visual.SetSize(size_f)?;
        tint_visual.SetBrush(&tint_brush)?;
        children.InsertAtTop(&tint_visual)?;

        // Retained Direct2D drawing surface for Settings UI content.
        let content_surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: width_px.max(1), Height: height_px.max(1) },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let content_brush: CompositionSurfaceBrush =
            gfx.compositor.CreateSurfaceBrushWithSurface(&content_surface)?;
        content_brush.SetStretch(CompositionStretch::None)?;
        content_brush.SetHorizontalAlignmentRatio(0.0)?;
        content_brush.SetVerticalAlignmentRatio(0.0)?;
        let content_visual = gfx.compositor.CreateSpriteVisual()?;
        content_visual.SetSize(size_f)?;
        content_visual.SetBrush(&content_brush)?;
        children.InsertAtTop(&content_visual)?;

        guard.armed = false;
        if show {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }

        Ok(Self {
            hwnd,
            raw_userdata,
            width_px,
            height_px,
            scale,
            tint,
            blur_sigma_dp,
            blur_sigma_px,
            target: Some(target),
            root,
            blur_visual,
            tint_visual,
            tint_brush,
            content_visual,
            content_surface,
            clip_geom,
            input,
            scratch_hits: Vec::new(),
        })
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_scroll_px(&mut self, scroll_px: f32) {
        let mut st = self.input.borrow_mut();
        let next = match st.max_scroll_px {
            Some(max_s) => clamp_scroll_px(scroll_px, max_s),
            None => scroll_px.max(0.0),
        };
        if (next - st.scroll_px).abs() > 0.01 {
            st.scroll_px = next;
            st.dirty = true;
        }
    }

    pub fn set_typing(&mut self, typing: bool) {
        self.input.borrow_mut().typing = typing;
    }

    pub fn set_max_scroll_px(&mut self, max_scroll_px: f32) {
        let clamped_max = if max_scroll_px.is_finite() {
            max_scroll_px.max(0.0)
        } else {
            0.0
        };
        let mut st = self.input.borrow_mut();
        st.max_scroll_px = Some(clamped_max);
        let next = clamp_scroll_px(st.scroll_px, clamped_max);
        if (next - st.scroll_px).abs() > 0.01 {
            st.scroll_px = next;
            st.dirty = true;
        }
    }

    pub fn hovered_idx(&self) -> Option<usize> {
        self.input.borrow().hovered_idx
    }

    /// Clears the tracked hover index (e.g. after switching pages or scrolling) so the next
    /// mouse movement re-emits a fresh hover index even if it lands on the same numerical slot.
    pub fn clear_hover(&mut self) {
        self.input.borrow_mut().hovered_idx = None;
    }

    pub fn is_dirty(&self) -> bool {
        self.input.borrow().dirty
    }

    pub fn mark_dirty(&mut self) {
        let mut st = self.input.borrow_mut();
        if !st.dirty {
            st.dirty = true;
            st.push_event(SettingsWindowEvent::RedrawNeeded);
        }
    }

    /// Brings an already-open Settings window to the foreground.
    pub fn focus(&self) {
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Updates live frosted glass tint and blur immediately (e.g. while dragging appearance sliders).
    pub fn set_appearance(
        &mut self,
        gfx: &GraphicsEngine,
        tint: Rgba,
        blur_sigma_dp: f32,
    ) -> Result<()> {
        if tint != self.tint {
            self.tint_brush.SetColor(dcomp_color(tint))?;
            self.tint = tint;
        }
        self.blur_sigma_dp = blur_sigma_dp;
        let sigma_px = effective_blur_sigma_dp(blur_sigma_dp) * self.scale;
        if (sigma_px - self.blur_sigma_px).abs() > 0.01 {
            apply_blur(gfx, &self.blur_visual, sigma_px)?;
            self.blur_sigma_px = sigma_px;
        }
        Ok(())
    }

    /// Resizes composition visuals, rounded clip, backing surface, and blur sigma after `WM_DPICHANGED`.
    pub fn handle_dpi_changed(
        &mut self,
        gfx: &GraphicsEngine,
        width_px: i32,
        height_px: i32,
        raw_scale: f32,
    ) -> Result<()> {
        let w = width_px.max(1);
        let h = height_px.max(1);
        let next_scale = effective_scale(w as f32, h as f32, raw_scale);
        self.width_px = w;
        self.height_px = h;
        self.scale = next_scale;

        let size_f = Vector2::new(w as f32, h as f32);
        let radius_px = (CORNER_RADIUS_DP * next_scale).min(size_f.X * 0.5).min(size_f.Y * 0.5);
        self.root.SetSize(size_f)?;
        self.clip_geom.SetSize(size_f)?;
        self.clip_geom.SetCornerRadius(Vector2::new(radius_px, radius_px))?;
        self.blur_visual.SetSize(size_f)?;
        self.tint_visual.SetSize(size_f)?;
        self.content_visual.SetSize(size_f)?;
        self.content_surface.Resize(SizeInt32 { Width: w, Height: h })?;

        let sigma_px = effective_blur_sigma_dp(self.blur_sigma_dp) * next_scale;
        if (sigma_px - self.blur_sigma_px).abs() > 0.01 {
            apply_blur(gfx, &self.blur_visual, sigma_px)?;
            self.blur_sigma_px = sigma_px;
        }
        let mut st = self.input.borrow_mut();
        st.scale = next_scale;
        st.dirty = true;
        Ok(())
    }

    /// Paints the retained Direct2D surface and replaces the active hit-test regions.
    ///
    /// Closure arguments: `(dc, offset, width_px, height_px, scale, hits)`.
    pub fn render_with<F>(&mut self, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, f32, f32, f32, &mut Vec<PanelHitRegion>) -> Result<()>,
    {
        let interop: ICompositionDrawingSurfaceInterop = self.content_surface.cast()?;
        let mut offset = POINT::default();
        // Paint into a reusable scratch buffer so a BeginDraw/EndDraw/draw error
        // never wipes out the existing interactive hit regions.
        self.scratch_hits.clear();
        let res = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            // Flush synchronously before dropping the DC and always pair BeginDraw with EndDraw.
            f(
                &dc,
                offset,
                self.width_px as f32,
                self.height_px as f32,
                self.scale,
                &mut self.scratch_hits,
            )
            .and_then(|()| unsafe { dc.Flush(None, None) })
        };
        unsafe { interop.EndDraw()? };
        if res.is_ok() {
            let mut st = self.input.borrow_mut();
            std::mem::swap(&mut st.hits, &mut self.scratch_hits);
            if let Some(idx) = st.hovered_idx
                && idx >= st.hits.len()
            {
                st.hovered_idx = None;
            }
            st.dirty = false;
        }
        res
    }

    /// Drains queued input/lifecycle events emitted since the previous call.
    pub fn drain_events(&mut self) -> Vec<SettingsWindowEvent> {
        let mut st = self.input.borrow_mut();
        std::mem::take(&mut st.events)
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        // Detach the DesktopWindowTarget before destroying the HWND.
        self.target.take();
        unsafe { destroy_hwnd_and_state(self.hwnd, self.raw_userdata) };
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;

    fn make_mon(left: i32, top: i32, w: i32, h: i32, dpi: u32) -> MonitorDesc {
        let rect = RECT {
            left,
            top,
            right: left + w,
            bottom: top + h,
        };
        MonitorDesc {
            hmon: 1,
            device_name: "DISPLAY1".into(),
            rect,
            work: rect,
            dpi,
            primary: true,
        }
    }

    #[test]
    fn sizing_1080p_centered_unclamped() {
        let mon = make_mon(0, 0, 1920, 1080, 96);
        let (x, y, w, h, scale) = compute_window_rect(&mon);
        assert_eq!(scale, 1.0);
        assert_eq!((w, h), (960, 620));
        assert_eq!((x, y), (480, 230));
    }

    #[test]
    fn sizing_1440p_secondary_offset_centered() {
        let mon = make_mon(1920, 0, 2560, 1440, 96);
        let (x, y, w, h, scale) = compute_window_rect(&mon);
        assert_eq!(scale, 1.0);
        assert_eq!((w, h), (960, 620));
        assert_eq!((x, y), (1920 + 800, 410));
    }

    #[test]
    fn sizing_4k_175_dpi_scaled_and_centered() {
        let mon = make_mon(0, 0, 3840, 2160, 168); // 1.75x
        let (x, y, w, h, scale) = compute_window_rect(&mon);
        assert!((scale - 1.75).abs() < 1e-5);
        assert_eq!((w, h), (1680, 1085));
        assert_eq!((x, y), (1080, 537));
        assert!(x >= 70 && y >= 70);
        assert!(x + w <= 3840 - 70 && y + h <= 2160 - 70);
    }

    #[test]
    fn sizing_clamps_laptop_and_portrait_monitors() {
        // Small 1280x720 at 1.25x (120 DPI): target 1200x775, max 1180x620
        let laptop = make_mon(0, 0, 1280, 720, 120);
        let (lx, ly, lw, lh, _) = compute_window_rect(&laptop);
        assert_eq!((lw, lh), (1180, 620));
        assert_eq!((lx, ly), (50, 50));

        // Portrait 1080x1920 at 1.0x: target 960x620 fits inside 1000x1840
        let portrait_tall = make_mon(0, 0, 1080, 1920, 96);
        let (px, py, pw, ph, _) = compute_window_rect(&portrait_tall);
        assert_eq!((pw, ph), (960, 620));
        assert_eq!((px, py), (60, 650));

        // Narrow portrait 900x1600 at 1.0x: target 960x620 clamps width to 820
        let portrait_narrow = make_mon(0, 0, 900, 1600, 96);
        let (nx, ny, nw, nh, _) = compute_window_rect(&portrait_narrow);
        assert_eq!((nw, nh), (820, 620));
        assert_eq!((nx, ny), (40, 490));
    }

    #[test]
    fn slider_fraction_clamps_and_handles_degenerate_width() {
        let rect = RectF::new(100.0, 20.0, 200.0, 24.0);
        assert_eq!(slider_fraction(rect, 50.0), 0.0);
        assert_eq!(slider_fraction(rect, 100.0), 0.0);
        assert!((slider_fraction(rect, 150.0) - 0.25).abs() < 1e-6);
        assert!((slider_fraction(rect, 200.0) - 0.50).abs() < 1e-6);
        assert_eq!(slider_fraction(rect, 300.0), 1.0);
        assert_eq!(slider_fraction(rect, 450.0), 1.0);

        assert_eq!(slider_fraction(RectF::new(10.0, 0.0, 0.0, 10.0), 10.0), 0.0);
        assert_eq!(slider_fraction(RectF::new(10.0, 0.0, -5.0, 10.0), 10.0), 0.0);
        assert_eq!(slider_fraction(RectF::new(10.0, 0.0, f32::NAN, 10.0), 10.0), 0.0);
    }

    #[test]
    fn draggable_header_hit_logic() {
        let s = 1.5;
        let nav_w = NAV_WIDTH_DP * s; // 330
        let header_h = HEADER_HEIGHT_DP * s; // 96

        // Inside content header with no overlapping control -> draggable
        assert!(is_draggable_header_point(nav_w, 10.0, s, false));
        assert!(is_draggable_header_point(nav_w + 200.0, header_h - 1.0, s, false));

        // Over Close button or any interactive hit -> NOT draggable
        assert!(!is_draggable_header_point(nav_w + 200.0, 20.0, s, true));

        // Inside left nav rail -> NOT draggable
        assert!(!is_draggable_header_point(nav_w - 1.0, 20.0, s, false));

        // Below header strip or above window -> NOT draggable
        assert!(!is_draggable_header_point(nav_w + 20.0, header_h, s, false));
        assert!(!is_draggable_header_point(nav_w + 20.0, -1.0, s, false));
    }

    #[test]
    fn scroll_clamping_and_wheel_direction() {
        assert_eq!(clamp_scroll_px(-10.0, 300.0), 0.0);
        assert_eq!(clamp_scroll_px(150.0, 300.0), 150.0);
        assert_eq!(clamp_scroll_px(500.0, 300.0), 300.0);
        assert_eq!(clamp_scroll_px(50.0, -20.0), 0.0);
        assert_eq!(clamp_scroll_px(f32::NAN, 300.0), 0.0);
        assert_eq!(clamp_scroll_px(50.0, f32::NAN), 0.0);

        // One notch down (-120) increases scroll_px by 48dp * scale
        assert!((apply_wheel_scroll(0.0, 300.0, -120, 1.0) - 48.0).abs() < 1e-5);
        assert!((apply_wheel_scroll(0.0, 300.0, -120, 1.5) - 72.0).abs() < 1e-5);

        // One notch up (+120) decreases scroll_px and clamps at 0
        assert!((apply_wheel_scroll(100.0, 300.0, 120, 1.0) - 52.0).abs() < 1e-5);
        assert_eq!(apply_wheel_scroll(20.0, 300.0, 120, 1.0), 0.0);

        // Scrolling past bottom clamps at max_scroll_px
        assert_eq!(apply_wheel_scroll(280.0, 300.0, -120, 1.0), 300.0);
    }

    #[test]
    fn effective_blur_sigma_floors_positive_values_and_respects_off() {
        assert_eq!(effective_blur_sigma_dp(0.0), 0.0);
        assert_eq!(effective_blur_sigma_dp(-6.0), 0.0);
        assert_eq!(effective_blur_sigma_dp(f32::NAN), 0.0);
        assert_eq!(effective_blur_sigma_dp(f32::INFINITY), 0.0);
        assert_eq!(effective_blur_sigma_dp(1.0), 18.0);
        assert_eq!(effective_blur_sigma_dp(12.0), 18.0);
        assert_eq!(effective_blur_sigma_dp(18.0), 18.0);
        assert_eq!(effective_blur_sigma_dp(26.0), 26.0);
    }

    #[test]
    fn dpi_change_math_100_to_200_and_200_to_100() {
        // 100% -> 200% onto a 4K @ 200% monitor: suggested 1920x1240 fits untouched.
        let work_4k = RECT { left: 1920, top: 0, right: 1920 + 3840, bottom: 2080 };
        let suggested_200 = RECT { left: 2100, top: 200, right: 2100 + 1920, bottom: 200 + 1240 };
        let r200 = clamp_dpi_rect(suggested_200, Some(work_4k), 2.0);
        assert_eq!((r200.left, r200.top, r200.right - r200.left, r200.bottom - r200.top), (2100, 200, 1920, 1240));
        assert!((effective_scale(1920.0, 1240.0, 2.0) - 2.0).abs() < 1e-5);

        // 100% -> 200% onto a smaller 1080p @ 200% display: oversized 1920x1240 clamps to fit.
        let work_1080_200 = RECT { left: 0, top: 0, right: 1920, bottom: 1000 };
        let r_clamped = clamp_dpi_rect(RECT { left: 40, top: 40, right: 40 + 1920, bottom: 40 + 1240 }, Some(work_1080_200), 2.0);
        assert_eq!((r_clamped.right - r_clamped.left, r_clamped.bottom - r_clamped.top), (1760, 840));
        let eff = effective_scale(1760.0, 840.0, 2.0);
        assert!((eff - (840.0 / WINDOW_HEIGHT_DP)).abs() < 1e-4);

        // 200% -> 100% onto a 1080p @ 100% display: even if coming from a clamped small 200%
        // display (880x420 suggested), restores full native 960x620 size on the 100% display.
        let work_1080_100 = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let suggested_100 = RECT { left: 300, top: 180, right: 300 + 880, bottom: 180 + 420 };
        let r100 = clamp_dpi_rect(suggested_100, Some(work_1080_100), 1.0);
        assert_eq!((r100.left, r100.top, r100.right - r100.left, r100.bottom - r100.top), (300, 180, 960, 620));
        assert!((effective_scale(960.0, 620.0, 1.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    #[ignore = "Requires a live Windows desktop session with Direct3D 11 / DirectComposition"]
    fn settings_window_takes_typing_and_dpi_changes_both_ways() -> Result<()> {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA,
            DQTYPE_THREAD_CURRENT,
        };
        use windows::Win32::UI::HiDpi::{
            SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetWindowRect, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
            SWP_NOSIZE,
        };

        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let prev_dpi_ctx =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        struct RestoreDpi(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);
        impl Drop for RestoreDpi {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = SetThreadDpiAwarenessContext(self.0);
                    }
                }
            }
        }
        let _dpi_guard = RestoreDpi(prev_dpi_ctx);

        let _controller = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
        let gfx = GraphicsEngine::new()?;

        let monitors = crate::platform::monitors::enumerate_monitors();
        {
            let mut typing = SettingsWindow::open_inner(hinst, &gfx, &monitors[0], Rgba::new(20, 18, 28, 240), 22.0, false, || {})?;
            let send = |win: &SettingsWindow, msg: u32, key: usize, at: isize| unsafe {
                SendMessageW(win.hwnd, msg, Some(WPARAM(key)), Some(LPARAM(at)));
            };
            let typed = SettingsWindowEvent::Typed;
            send(&typing, WM_CHAR, 'ก' as usize, 0);
            assert_eq!(typing.drain_events(), [], "nothing has the keyboard yet");
            typing.input.borrow_mut().hits = vec![PanelHitRegion { rect: RectF::new(300., 300., 100., 40.), action: PanelClickAction::WeatherField }];
            send(&typing, WM_LBUTTONDOWN, 0, 310 << 16 | 310);
            send(&typing, WM_CHAR, 'ก' as usize, 0);
            send(&typing, WM_CHAR, 0x0D, 0);
            typing.input.borrow_mut().paste("  แม่ริม\r\nsecond line");
            send(&typing, WM_LBUTTONDOWN, 0, 500 << 16 | 500);
            let mut expected = vec![SettingsWindowEvent::Action(PanelClickAction::WeatherField), typed(LauncherInput::Char('ก')), typed(LauncherInput::Accept)];
            expected.extend("แม่ริม".chars().map(|c| typed(LauncherInput::Char(c))));
            expected.push(typed(LauncherInput::Close));
            assert_eq!(typing.drain_events(), expected);
            // Esc leaves the field first, and only then closes the window.
            typing.set_typing(true);
            send(&typing, WM_KEYDOWN, VK_ESCAPE.0 as usize, 0);
            send(&typing, WM_KEYDOWN, VK_ESCAPE.0 as usize, 0);
            assert_eq!(typing.drain_events(), [typed(LauncherInput::Close), SettingsWindowEvent::Closed]);
        }

        // Part A: If the machine has 2+ monitors at different DPIs, move a real HWND between
        // them via SetWindowPos so Windows itself generates genuine WM_DPICHANGED both ways.
        if let Some((mon_a, mon_b)) = monitors
            .iter()
            .enumerate()
            .find_map(|(i, a)| monitors[i + 1..].iter().find(|b| b.dpi != a.dpi).map(|b| (a, b)))
        {
            let mut real_win = SettingsWindow::open_inner(
                hinst,
                &gfx,
                mon_a,
                Rgba::new(20, 18, 28, 240),
                22.0,
                false,
                || {},
            )?;
            let pump = |hwnd: HWND| unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            };
            for target_mon in [mon_b, mon_a] {
                let mut cur = RECT::default();
                unsafe { GetWindowRect(real_win.hwnd, &mut cur)? };
                let cur_w = cur.right - cur.left;
                let cur_h = cur.bottom - cur.top;
                let cx = target_mon.rect.left + ((target_mon.rect.right - target_mon.rect.left) - cur_w) / 2;
                let cy = target_mon.rect.top + ((target_mon.rect.bottom - target_mon.rect.top) - cur_h) / 2;
                unsafe {
                    let _ = SetWindowPos(
                        real_win.hwnd,
                        None,
                        cx,
                        cy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                pump(real_win.hwnd);
                let ev = real_win.drain_events().into_iter().rev().find_map(|e| match e {
                    SettingsWindowEvent::DpiChanged { width_px, height_px, raw_scale } => {
                        Some((width_px, height_px, raw_scale))
                    }
                    _ => None,
                });
                let (ev_w, ev_h, ev_raw) = ev.unwrap_or_else(|| {
                    panic!(
                        "OS did not deliver WM_DPICHANGED moving to {} (dpi={})",
                        target_mon.device_name, target_mon.dpi
                    )
                });
                assert!((ev_raw - target_mon.scale()).abs() < 1e-4);
                real_win.handle_dpi_changed(&gfx, ev_w, ev_h, ev_raw)?;
                let mut rc = RECT::default();
                unsafe { GetWindowRect(real_win.hwnd, &mut rc)? };
                assert_eq!((rc.right - rc.left, rc.bottom - rc.top), (ev_w, ev_h));
                assert!(ev_w <= target_mon.work.right - target_mon.work.left);
                assert!(ev_h <= target_mon.work.bottom - target_mon.work.top);
                let surf_sz = real_win.content_surface.SizeInt32()?;
                assert_eq!((surf_sz.Width, surf_sz.Height), (ev_w, ev_h));
                real_win.render_with(|dc, _, _, _, _, _| {
                    unsafe { dc.Clear(None) };
                    Ok(())
                })?;
                gfx.commit()?;
                eprintln!(
                    "REAL CROSS-MONITOR MOVE -> {} ({} DPI, scale={:.2}): window={}x{}, eff_scale={:.3}",
                    target_mon.device_name,
                    target_mon.dpi,
                    ev_raw,
                    ev_w,
                    ev_h,
                    real_win.scale()
                );
            }
        }

        // Part B: Direct 100% (96 DPI) <-> 200% (192 DPI) round-trip verification.
        let mon_100 = make_mon(0, 0, 1920, 1080, 96);
        let mut win = SettingsWindow::open_inner(
            hinst,
            &gfx,
            &mon_100,
            Rgba::new(20, 18, 28, 240),
            22.0,
            false,
            || {},
        )?;
        assert_eq!((win.width_px, win.height_px), (960, 620));
        assert!((win.scale() - 1.0).abs() < 1e-5);

        let verify_step = |win: &mut SettingsWindow, dpi: u32, suggested: RECT| -> Result<(i32, i32, f32)> {
            let wp = WPARAM(((dpi as usize) << 16) | (dpi as usize));
            unsafe {
                let _ = SendMessageW(
                    win.hwnd,
                    WM_DPICHANGED,
                    Some(wp),
                    Some(LPARAM(&suggested as *const RECT as isize)),
                );
            }
            let events = win.drain_events();
            let (ev_w, ev_h, ev_raw) = events
                .into_iter()
                .rev()
                .find_map(|e| match e {
                    SettingsWindowEvent::DpiChanged { width_px, height_px, raw_scale } => Some((width_px, height_px, raw_scale)),
                    _ => None,
                })
                .expect("expected SettingsWindowEvent::DpiChanged");

            let mut actual_rc = RECT::default();
            unsafe { GetWindowRect(win.hwnd, &mut actual_rc)? };
            assert_eq!(actual_rc.right - actual_rc.left, ev_w);
            assert_eq!(actual_rc.bottom - actual_rc.top, ev_h);
            assert!((ev_raw - (dpi as f32 / 96.0)).abs() < 1e-5);

            win.handle_dpi_changed(&gfx, ev_w, ev_h, ev_raw)?;
            let expected_scale = effective_scale(ev_w as f32, ev_h as f32, ev_raw);
            assert_eq!((win.width_px, win.height_px), (ev_w, ev_h));
            assert!((win.scale() - expected_scale).abs() < 1e-5);

            let root_sz = win.root.Size()?;
            let clip_sz = win.clip_geom.Size()?;
            let clip_rad = win.clip_geom.CornerRadius()?;
            let blur_sz = win.blur_visual.Size()?;
            let tint_sz = win.tint_visual.Size()?;
            let content_sz = win.content_visual.Size()?;
            let surf_sz = win.content_surface.SizeInt32()?;
            assert_eq!((root_sz.X as i32, root_sz.Y as i32), (ev_w, ev_h));
            assert_eq!((clip_sz.X as i32, clip_sz.Y as i32), (ev_w, ev_h));
            assert_eq!((blur_sz.X as i32, blur_sz.Y as i32), (ev_w, ev_h));
            assert_eq!((tint_sz.X as i32, tint_sz.Y as i32), (ev_w, ev_h));
            assert_eq!((content_sz.X as i32, content_sz.Y as i32), (ev_w, ev_h));
            assert_eq!((surf_sz.Width, surf_sz.Height), (ev_w, ev_h));
            let expected_rad = (CORNER_RADIUS_DP * expected_scale)
                .min(ev_w as f32 * 0.5)
                .min(ev_h as f32 * 0.5);
            assert!((clip_rad.X - expected_rad).abs() < 0.05);
            assert!((win.blur_sigma_px - (22.0 * expected_scale)).abs() < 0.05);

            win.render_with(|dc, _off, w, h, s, hits| {
                assert_eq!((w as i32, h as i32), (ev_w, ev_h));
                assert!((s - expected_scale).abs() < 1e-5);
                unsafe { dc.Clear(None) };
                hits.push(PanelHitRegion {
                    rect: RectF::new(w - 40.0 * s, 10.0 * s, 30.0 * s, 30.0 * s),
                    action: PanelClickAction::CloseSettings,
                });
                Ok(())
            })?;
            gfx.commit()?;
            assert!(!win.is_dirty());
            Ok((ev_w, ev_h, expected_scale))
        };

        // Direction 1: 100% -> 200% (192 DPI)
        let (w200, h200, s200) = verify_step(
            &mut win,
            192,
            RECT { left: 100, top: 80, right: 100 + 1920, bottom: 80 + 1240 },
        )?;
        assert!(w200 > 960 && h200 > 620 && s200 > 1.0, "expected upscaled 200% window: {w200}x{h200} @ {s200}");

        // Direction 2: 200% -> 100% (96 DPI)
        let (w100, h100, s100) = verify_step(
            &mut win,
            96,
            RECT { left: 120, top: 100, right: 120 + 960, bottom: 100 + 620 },
        )?;
        assert_eq!((w100, h100), (960, 620));
        assert!((s100 - 1.0).abs() < 1e-5);

        Ok(())
    }
}
