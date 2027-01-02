#![allow(non_snake_case)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod event_bus;
mod launcher_window;
#[cfg(test)]
mod motion_tests;
mod platform;
mod render;
mod services;
mod settings_window;
mod verify;
#[cfg(test)]
pub(crate) use verify::write_png;

use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, IsWindowEnabled, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetWindow, GW_HWNDPREV,
    GetWindowLongPtrW, GetWindowLongW, IsWindowVisible, LoadCursorW, MsgWaitForMultipleObjectsEx,
    PeekMessageW, RegisterClassW, SetCursor, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowLongW, SetWindowPos, ShowWindow, TranslateMessage, CS_DBLCLKS,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, GWL_EXSTYLE, HTTRANSPARENT, HWND_NOTOPMOST,
    HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, MA_NOACTIVATE, MA_NOACTIVATEANDEAT, MSG,
    MWMO_INPUTAVAILABLE, PBT_POWERSETTINGCHANGE, PM_REMOVE, QS_ALLINPUT, SPI_SETDESKWALLPAPER,
    SPI_SETWORKAREA, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_HOTKEY,
    WM_INPUTLANGCHANGE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_CAPTURECHANGED, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCHITTEST, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETTINGCHANGE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use caelestia_core::anim::{step_all, AnimCurve, TimedAnim, WorkspaceTrailAnim};
use caelestia_core::color::M3DarkPalette;
use caelestia_core::config::{AppearanceConfig, BarPosition, ClockAction, LogoAction, MiddleClick, PanelPlace, ShellConfig, TaskbarConfig, WindowsKey};
use caelestia_core::geometry::{FrameGeometrySpec, PanelProtrusion, RectF};
use caelestia_core::motionwm::MotionWmState;
use caelestia_core::state::{
    AudioState, BatteryState, BluetoothState, KeyboardLayoutState, LockKeysState, MediaState,
    NetworkState, NotificationItem, OsdKind, PopoutKind, SharedBitmap, ShellControlCommand, ShellEvent,
    SysGaugesState, TrayIconInfo, WeatherState, WindowIcon, WindowPreview,
};

use caelestia_core::launcher::{AppEntry, LauncherRow, LauncherState, ROW_SLOTS};
use caelestia_core::tasks::{
    apply_badges, bar_changed, build_items, drag_destination, move_app, remember_order, same_app, toggle_pin, TaskDrag, TaskPopout, TaskWindow,
    TaskbarState,
};

use crate::event_bus::{EventBus, EventSender};
use crate::platform::win_key::{self, WinKey};
use crate::platform::{file_drop, win_taskbar};
use crate::platform::appbar::{explorer_shell_responsive, init_appbar_class, FrameAppBars};
use crate::platform::control::{
    handle_cli_control, notify_running_instance_wake, ControlHost,
};
use crate::platform::fullscreen::{self, detect_fullscreen_monitors, set_fullscreen_active, FullscreenWatcher};
use crate::platform::hotkeys;
use crate::platform::instance::{
    install_safety_hooks, log_fatal_error, parse_wait_pid, set_shutdown_wake_handle,
    spawn_restart_self, SingleInstanceGuard, SHUTDOWN_REQUESTED,
};
use crate::platform::monitors::{enumerate_monitors, MonitorDesc};
use crate::render::compositor::{framed_content_offset, is_device_lost_err, AttachedPanel, DockMotion, GraphicsEngine, MonitorVisualTree};
use crate::render::dashboard::{Dashboard, SETTINGS_TAB};
use crate::render::draw::{
    bar_visualizer::{self, VizAnimState},
    bluetooth_rows, notification_max_scroll, notification_panel_height, audio_app_rows, scroll_audio_apps, paint_dock_icon, DockLook, wifi_rows, SPECTRUM_BANDS,
    RenderCache, PlaybackMotion, audio_bar_key, draw_bar_for_position, draw_dashboard_panel,
    draw_calendar_panel, draw_notifications_panel, draw_osd_panel, draw_popout_panel, draw_session_panel,
    settings_hub::{draw_settings_hub, SettingsHubState},
    BarHitAction, HitRegion, PanelClickAction, PanelHitRegion, PopoutContent, RenderSnapshot,
};
use crate::launcher_window::{LauncherInput, LauncherWindow};
use crate::render::draw::launcher::draw_launcher;
use crate::settings_window::{apply_wheel_scroll, SettingsWindow, SettingsWindowEvent};
use crate::render::fonts::FontEngine;
use caelestia_core::devices::{BluetoothDevice, DeviceUpdate, WifiList};
use caelestia_core::lyrics::{Lyrics, TrackKey};
use caelestia_core::settings::Setting;
use crate::services::audio::{sample_output_peak, spawn_audio_service, AudioController};
use crate::services::config_watch::{config_file_path, load_or_create_config, save_fields, spawn_config_watcher};
use crate::services::device_lists::{spawn_device_lists, DeviceListController};
use crate::services::keyboard::{
    read_keyboard_layout_state, spawn_keyboard_layout_service, KeyboardLayoutController,
};
use crate::services::lyrics::{spawn_lyrics_service, LyricsController};
use crate::services::spectrum::Spectrum;
use crate::services::motionwm::{spawn_motionwm_service, MotionWmController};
use crate::services::media::{spawn_media_service, MediaController};
use crate::services::notifications::{spawn_notification_service, NotificationController};
use crate::services::system::{
    brightness_level, BrightnessController, BrightnessNotifications, capture_window_preview,
    open_windows_settings, perform_session_action, prime_cpu_tracker, read_battery_state,
    read_lock_keys, sample_sys_gauges_with_network, set_detected_gpu_name, set_power_profile,
    spawn_brightness_service, spawn_network_and_bluetooth_services, spawn_weather_service,
    spawn_window_icons, set_keep_awake, RadioController, RadioSwitch,
};
use crate::services::tasks::{focused_window, open_start_menu, spawn_task_icons, spawn_task_service};
use crate::services::tray::{
    cancel_pending_tray_start, clear_tray_host_rects, dispatch_tray_click, explorer_tray_ready,
    is_tray_service_active, mark_cached_icons_stale, refresh_tray_icons, remove_tray_host_rects,
    spawn_tray_service, stop_tray_service, update_tray_icon_rects,
};
use crate::services::wallpaper::resolve_palette;

// ============================================================================
// UI Input Messages (forwarded from WndProc into thread-local UI queue)
// ============================================================================

#[derive(Clone, Debug)]
enum UiMsg {
    BarMouseMove { mon_idx: usize, x: f32, y: f32, left_down: bool },
    BarPress { mon_idx: usize, x: f32, y: f32 },
    /// Files from another program are over the bar.
    FileDrag { mon_idx: usize, x: f32, y: f32 },
    FileDragEnd { mon_idx: usize },
    FileDrop { mon_idx: usize, x: f32, y: f32, files: Vec<String> },
    /// The bar lost the mouse, so a drag is over.
    BarDragEnd,
    BarMouseLeave { mon_idx: usize },
    BarClick { mon_idx: usize, x: f32, y: f32, right: bool, double_click: bool },
    BarMiddleClick { mon_idx: usize, x: f32, y: f32 },
    BarWheel { mon_idx: usize, x: f32, y: f32, delta: i16 },
    PanelWheel { mon_idx: usize, delta: i16 },
    TopTriggerEnter { mon_idx: usize },
    PanelMouseMove { mon_idx: usize, x: f32, y: f32, left_down: bool },
    PanelMouseLeave { mon_idx: usize },
    PanelClick { mon_idx: usize, x: f32, y: f32, right: bool, double_click: bool },
    SettingsWake,
    DisplayChanged,
    FullscreenProbe,
    ForegroundChanged,
    WorkAreaChanged,
    /// The launcher has input waiting.
    LauncherWake,
    WallpaperChanged,
    BrightnessChanged { hwnd: HWND, level: u8 },
    PowerChanged,
    Hotkey(i32),
}

impl UiMsg {
    fn is_host_input(&self) -> bool {
        matches!(
            self,
            Self::BarMouseMove { .. }
                | Self::BarPress { .. }
                | Self::FileDrag { .. }
                | Self::FileDragEnd { .. }
                | Self::FileDrop { .. }
                | Self::BarMouseLeave { .. }
                | Self::BarClick { .. }
                | Self::BarMiddleClick { .. }
                | Self::BarWheel { .. }
                | Self::PanelWheel { .. }
                | Self::TopTriggerEnter { .. }
                | Self::PanelMouseMove { .. }
                | Self::PanelMouseLeave { .. }
                | Self::PanelClick { .. }
                | Self::BrightnessChanged { .. }
        )
    }
}

struct QueuedUiMsg {
    generation: u64,
    msg: UiMsg,
}

thread_local! {
    static UI_QUEUE: RefCell<Vec<QueuedUiMsg>> = const { RefCell::new(Vec::new()) };
}

static UI_TOPOLOGY_GENERATION: AtomicU64 = AtomicU64::new(0);
struct MonitorHiddenMask(AtomicU64);

impl MonitorHiddenMask {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn set(&self, mon_idx: usize, hidden: bool) {
        if mon_idx >= 64 {
            return;
        }
        let bit = 1u64 << mon_idx;
        if hidden {
            self.0.fetch_or(bit, Ordering::Release);
        } else {
            self.0.fetch_and(!bit, Ordering::Release);
        }
    }

    fn is_hidden(&self, mon_idx: usize) -> bool {
        if mon_idx >= 64 {
            return false;
        }
        (self.0.load(Ordering::Acquire) & (1u64 << mon_idx)) != 0
    }

    fn clear(&self) {
        self.0.store(0, Ordering::Release);
    }
}

static FULLSCREEN_HIDDEN_MASK: MonitorHiddenMask = MonitorHiddenMask::new();

fn set_monitor_input_hidden(mon_idx: usize, hidden: bool) {
    FULLSCREEN_HIDDEN_MASK.set(mon_idx, hidden);
}

fn is_monitor_input_hidden(mon_idx: usize) -> bool {
    FULLSCREEN_HIDDEN_MASK.is_hidden(mon_idx)
}

fn clear_monitor_input_hidden() {
    FULLSCREEN_HIDDEN_MASK.clear();
}

fn hide_input_hwnd(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = ex | WS_EX_TRANSPARENT.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
        let _ = EnableWindow(hwnd, false);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_FRAMECHANGED,
        );
    }
}

/// Whether an ordinary window covers one that should stay above all of them.
/// Windows can move topmost windows down and leave their topmost flag set.
fn has_sunk(hwnd: HWND) -> bool {
    let mut above = hwnd;
    // Above it belong only other topmost windows, of which there are never many.
    for _ in 0..256 {
        match unsafe { GetWindow(above, GW_HWNDPREV) } {
            Ok(next) if !next.is_invalid() => above = next,
            _ => return false,
        }
        let topmost = unsafe { GetWindowLongW(above, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        if !topmost && unsafe { IsWindowVisible(above) }.as_bool() {
            return true;
        }
    }
    false
}

fn revealed_input_ex_style(ex: u32, keep_click_through: bool) -> u32 {
    if keep_click_through {
        ex | WS_EX_TRANSPARENT.0
    } else {
        ex & !WS_EX_TRANSPARENT.0
    }
}

fn show_input_hwnd(hwnd: HWND, rect: Option<(i32, i32, i32, i32)>) {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = revealed_input_ex_style(ex, cfg!(test));
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
        let _ = EnableWindow(hwnd, true);
        let (x, y, w, h, flags) = match rect {
            Some((x, y, w, h)) => (x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED),
            None => (
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            ),
        };
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
    }
}

/// Whether a mouse button is down, or was pressed since the last call.
fn mouse_pressed() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    // Ask about every button, since asking is what resets them.
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|key| unsafe { GetAsyncKeyState(key.0 as i32) } != 0).contains(&true)
}

fn push_ui(msg: UiMsg) {
    let generation = UI_TOPOLOGY_GENERATION.load(Ordering::Acquire);
    UI_QUEUE.with(|q| q.borrow_mut().push(QueuedUiMsg { generation, msg }));
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum InputRole {
    Visual = 0,
    BarInput = 1,
    TopTrigger = 2,
    PanelInput = 3,
}

fn encode_userdata(mon_idx: usize, role: InputRole) -> isize {
    ((mon_idx as isize) << 8) | (role as isize)
}

fn decode_userdata(v: isize) -> (usize, u8) {
    ((v >> 8) as usize, (v & 0xFF) as u8)
}

fn track_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut tme);
    }
}

unsafe extern "system" fn shell_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ud = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let (mon_idx, role) = decode_userdata(ud);

    match msg {
        WM_QUERYENDSESSION => {
            // Accept shutdown and let the UI loop tear down all windows and
            // AppBars on their owning thread before Windows ends the session.
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            }
            return LRESULT(0);
        }
        WM_NCHITTEST => {
            if role == InputRole::Visual as u8 || is_monitor_input_hidden(mon_idx) {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }
        WM_MOUSEACTIVATE => {
            if role == InputRole::Visual as u8 || is_monitor_input_hidden(mon_idx) {
                return LRESULT(MA_NOACTIVATEANDEAT as isize);
            }
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_SETCURSOR => {
            // Panel mouse movement sets the appropriate cursor after hit testing.
            // Never flash IDC_ARROW on the visual overlay or while input is hidden.
            if role == InputRole::Visual as u8
                || role == InputRole::PanelInput as u8
                || is_monitor_input_hidden(mon_idx)
            {
                return LRESULT(1);
            }
            unsafe {
                if let Ok(cur) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(Some(cur));
                }
            }
            return LRESULT(1);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            push_ui(UiMsg::DisplayChanged);
        }
        WM_SETTINGCHANGE => {
            if wparam.0 as u32 == SPI_SETDESKWALLPAPER.0 {
                push_ui(UiMsg::WallpaperChanged);
            } else if wparam.0 as u32 == SPI_SETWORKAREA.0 {
                push_ui(UiMsg::WorkAreaChanged);
            }
        }
        WM_POWERBROADCAST => {
            if wparam.0 == PBT_POWERSETTINGCHANGE as usize
                && let Some(level) = unsafe { brightness_level(lparam.0 as *const _) }
            {
                push_ui(UiMsg::BrightnessChanged { hwnd, level });
                return LRESULT(1);
            }
            push_ui(UiMsg::PowerChanged);
        }
        WM_HOTKEY => {
            push_ui(UiMsg::Hotkey(wparam.0 as i32));
        }
        WM_INPUTLANGCHANGE => {
            push_ui(UiMsg::ForegroundChanged);
        }
        WM_MOUSEMOVE => {
            if is_monitor_input_hidden(mon_idx) {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let left_down = (wparam.0 & 0x0001) != 0; // MK_LBUTTON
            track_leave(hwnd);
            match role {
                1 => push_ui(UiMsg::BarMouseMove { mon_idx, x, y, left_down }),
                2 => push_ui(UiMsg::TopTriggerEnter { mon_idx }),
                3 => push_ui(UiMsg::PanelMouseMove { mon_idx, x, y, left_down }),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if is_monitor_input_hidden(mon_idx) {
                return LRESULT(0);
            }
            match role {
                1 => push_ui(UiMsg::BarMouseLeave { mon_idx }),
                3 => push_ui(UiMsg::PanelMouseLeave { mon_idx }),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if is_monitor_input_hidden(mon_idx) {
                return LRESULT(0);
            }
            if role == 1 {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                push_ui(UiMsg::BarPress { mon_idx, x, y });
                // Keep following a drag that slips off the thin bar.
                unsafe { SetCapture(hwnd); }
            }
            if role == 3 {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                push_ui(UiMsg::PanelMouseMove { mon_idx, x, y, left_down: true });
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_LBUTTONDBLCLK => {
            if is_monitor_input_hidden(mon_idx) {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let right = msg == WM_RBUTTONUP;
            let double_click = msg == WM_LBUTTONDBLCLK;
            match role {
                1 => {
                    push_ui(UiMsg::BarClick { mon_idx, x, y, right, double_click });
                    if msg == WM_LBUTTONUP {
                        unsafe { let _ = ReleaseCapture(); }
                    }
                }
                3 => push_ui(UiMsg::PanelClick { mon_idx, x, y, right, double_click }),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if role == 1 {
                push_ui(UiMsg::BarDragEnd);
            }
            return LRESULT(0);
        }
        WM_MBUTTONUP => {
            if role == 1 && !is_monitor_input_hidden(mon_idx) {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                push_ui(UiMsg::BarMiddleClick { mon_idx, x, y });
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if is_monitor_input_hidden(mon_idx) {
                return LRESULT(0);
            }
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let screen_x = (lparam.0 & 0xFFFF) as i16 as f32;
            let screen_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if role == 1 {
                push_ui(UiMsg::BarWheel { mon_idx, x: screen_x, y: screen_y, delta });
            } else if role == 3 {
                push_ui(UiMsg::PanelWheel { mon_idx, delta });
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// ============================================================================
// Per-Monitor Host State
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RightPanelMode {
    None,
    Osd(OsdKind),
    Session,
    Notifications,
    Toast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivePanelSlot {
    None,
    Dashboard,
    Right,
    Popout,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ModuleFlags(u8);

impl ModuleFlags {
    const WEATHER: u8 = 1 << 0;
    const SYSMON: u8 = 1 << 1;
    const MEDIA: u8 = 1 << 2;
    const VISUALIZER: u8 = 1 << 3;
    const NOTIFICATIONS: u8 = 1 << 4;
    const TASKS: u8 = 1 << 5;

    fn from_modules(modules: &[String]) -> Self {
        let mut bits = 0u8;
        for m in modules {
            bits |= match m.as_str() {
                "weather" => Self::WEATHER,
                "sysmon" => Self::SYSMON,
                "media" => Self::MEDIA,
                "visualizer" => Self::VISUALIZER,
                "notifications" => Self::NOTIFICATIONS,
                "tasks" => Self::TASKS,
                _ => 0,
            };
        }
        Self(bits)
    }

    const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    const fn has_weather(self) -> bool { (self.0 & Self::WEATHER) != 0 }
    const fn has_sysmon(self) -> bool { (self.0 & Self::SYSMON) != 0 }
    const fn has_media(self) -> bool { (self.0 & Self::MEDIA) != 0 }
    const fn has_visualizer(self) -> bool { (self.0 & Self::VISUALIZER) != 0 }
    const fn has_tasks(self) -> bool { (self.0 & Self::TASKS) != 0 }
    const fn has_notifications(self) -> bool { (self.0 & Self::NOTIFICATIONS) != 0 }
}

/// The left button is down on an app button.
struct TaskPress {
    mon_idx: usize,
    id: String,
    /// Pointer position along the bar when pressed.
    from: f32,
    /// How far into the button that is, so it does not jump to the pointer.
    grab: f32,
    /// Moved far enough to be a drag rather than a click.
    dragging: bool,
    /// When the button was first seen up without a message about it.
    up_since: Option<Instant>,
}

/// What is left of a hidden bar to touch, in pixels.
const BAR_EDGE_STRIP: i32 = 2;
/// How long an app button hops.
const JUMP_S: f32 = 0.95;

struct FrameLayout {
    attached: Option<AttachedPanel>,
    spec: FrameGeometrySpec,
    panel_rect: Option<RectF>,
    final_target_rect: Option<RectF>,
    target_size: Option<(f32, f32)>,
    glass_opacity: f32,
    content_opacity: f32,
    slide_progress: f32,
    slot: ActivePanelSlot,
    /// Edge a framed panel grows out of
    side: BarPosition,
    nudge_dir: (f32, f32),
}

/// A panel `t` of the way out of the bar or screen edge on `side`, `base` pixels
/// into the screen and centered on `along`. `lo..hi` is the room along that edge.
/// It starts a little narrow and widens as it comes out.
#[allow(clippy::too_many_arguments)]
fn attach_panel(
    (w, h): (f32, f32), side: BarPosition, base: f32, (lo, hi): (f32, f32),
    (cw, ch): (f32, f32), along: f32, span: f32, depth: f32, t: f32,
) -> AttachedPanel {
    // An end at the end of the room stays there, also while a spring overshoots.
    let (docked_start, docked_end) = (along - span * 0.5 < lo + 0.5, along + span * 0.5 > hi - 0.5);
    let tuck = span * 0.08 * (1.0 - t.clamp(0.0, 1.0));
    let from = if docked_start { lo } else { along - span * 0.5 + tuck };
    let to = if docked_end { hi } else { along + span * 0.5 - tuck };
    let (span, depth) = ((to - from).max(1.0), depth * t);
    // The content hangs on the outer edge of the region and moves with it.
    let (region, content) = match side {
        BarPosition::Top => (RectF::new(from, base, span, depth), RectF::new(along - cw * 0.5, base + depth - ch, cw, ch)),
        BarPosition::Bottom => (RectF::new(from, h - base - depth, span, depth), RectF::new(along - cw * 0.5, h - base - depth, cw, ch)),
        BarPosition::Left => (RectF::new(base, from, depth, span), RectF::new(base + depth - cw, along - ch * 0.5, cw, ch)),
        BarPosition::Right => (RectF::new(w - base - depth, from, depth, span), RectF::new(w - base - depth, along - ch * 0.5, cw, ch)),
    };
    AttachedPanel { side, region, content, gaps: (from - lo, hi - to) }
}

/// What shows of a framed panel `depth` pixels out of the border on `side`, which
/// is `base` thick. It takes `start..start + span` along that edge.
fn framed_reveal((w, h): (f32, f32), side: BarPosition, base: f32, start: f32, span: f32, depth: f32) -> RectF {
    match side {
        BarPosition::Left => RectF::new(base, start, depth, span),
        BarPosition::Right => RectF::new(w - base - depth, start, depth, span),
        BarPosition::Top => RectF::new(start, base, span, depth),
        BarPosition::Bottom => RectF::new(start, h - base - depth, span, depth),
    }
}

/// The dashboard of a framed top or bottom bar. A thick bar or border on a small
/// screen leaves less room than it usually takes, so it shrinks to fit.
fn framed_dashboard(spec: &FrameGeometrySpec, s: f32) -> Dashboard {
    let avail_w = (spec.width - 2. * (spec.border_t + spec.inner_r + spec.fillet_r) - 8. * s).max(1.);
    let avail_h = (spec.inner_rect().h - 8. * s).max(1.);
    let usual = Dashboard::new(spec.width, spec.height, s, avail_w);
    if usual.size().0 <= avail_w && usual.size().1 <= avail_h {
        return usual;
    }
    Dashboard::new(spec.width, spec.height, Dashboard::scale_to_fit(avail_w, avail_h).min(s), avail_w)
}

#[derive(Clone, Copy, Debug)]
enum PanelContentXform {
    /// Borderless floating panel: directional 8px nudge + center-anchored scale around `reveal`.
    Floating { reveal: RectF, xform: Option<(f32, (f32, f32))> },
    /// Framed panel attached to the bar border: clipped to `reveal` with brush offset `(dx, dy)`.
    Framed { reveal: RectF, brush_offset: (f32, f32) },
    /// Panel that grows out of the bar or a screen edge: content stays in place and `region` uncovers it.
    Attached { region: RectF, content: RectF },
}

impl PanelContentXform {
    fn input_to_content(self, input_target: RectF, x: f32, y: f32) -> Option<(f32, f32)> {
        match self {
            Self::Floating { reveal, xform } => {
                let mut u = x + input_target.x.floor() - reveal.x;
                let mut v = y + input_target.y.floor() - reveal.y;
                // Exact inverse of `set_floating_panel_bounds`: directional 8px nudge + center-anchored scale.
                if let Some((prog, nd)) = xform {
                    let p = prog.clamp(0.0, 1.0);
                    let s = 0.93 + 0.07 * p;
                    let nudge = 8.0 * (1.0 - p);
                    let (cx, cy) = (reveal.w * 0.5, reveal.h * 0.5);
                    u = cx + (u - nd.0 * nudge - cx) / s;
                    v = cy + (v - nd.1 * nudge - cy) / s;
                }
                RectF::new(0., 0., reveal.w, reveal.h).contains(u, v).then_some((u, v))
            }
            Self::Framed { reveal, brush_offset: (dx, dy) } => {
                let u = x + input_target.x.floor() - reveal.x;
                let v = y + input_target.y.floor() - reveal.y;
                if !RectF::new(0., 0., reveal.w, reveal.h).contains(u, v) {
                    return None;
                }
                Some((u - dx, v - dy))
            }
            Self::Attached { region, content } => {
                let (px, py) = (x + input_target.x.floor(), y + input_target.y.floor());
                region.contains(px, py).then_some((px - content.x, py - content.y))
            }
        }
    }

    fn content_rect_to_screen(self, mon_rect: RECT, rect: RectF) -> (i32, i32, i32, i32) {
        let (x0, y0, x1, y1) = match self {
            Self::Floating { reveal, xform: Some((prog, nd)) } => {
                let p = prog.clamp(0.0, 1.0);
                let s = 0.93 + 0.07 * p;
                let nudge = 8.0 * (1.0 - p);
                let (cx, cy) = (reveal.w * 0.5, reveal.h * 0.5);
                let tx = |u: f32| reveal.x + nd.0 * nudge + cx + (u - cx) * s;
                let ty = |v: f32| reveal.y + nd.1 * nudge + cy + (v - cy) * s;
                (tx(rect.x), ty(rect.y), tx(rect.right()), ty(rect.bottom()))
            }
            Self::Floating { reveal, xform: None } => (
                reveal.x + rect.x,
                reveal.y + rect.y,
                reveal.x + rect.right(),
                reveal.y + rect.bottom(),
            ),
            Self::Framed { reveal, brush_offset: (dx, dy) } => (
                reveal.x + rect.x + dx,
                reveal.y + rect.y + dy,
                reveal.x + rect.right() + dx,
                reveal.y + rect.bottom() + dy,
            ),
            Self::Attached { content, .. } => (
                content.x + rect.x,
                content.y + rect.y,
                content.x + rect.right(),
                content.y + rect.bottom(),
            ),
        };
        (
            mon_rect.left + x0.floor() as i32,
            mon_rect.top + y0.floor() as i32,
            mon_rect.left + x1.ceil() as i32,
            mon_rect.top + y1.ceil() as i32,
        )
    }
}

fn point_in_edge_strip(bar_pos: BarPosition, r: RectF, lx: f32, ly: f32, mon_w: f32, mon_h: f32, pad: f32) -> bool {
    match bar_pos {
        BarPosition::Left => lx >= 0.0 && lx <= r.x + pad && ly >= r.y - pad && ly <= r.bottom() + pad,
        BarPosition::Right => lx >= r.right() - pad && lx <= mon_w && ly >= r.y - pad && ly <= r.bottom() + pad,
        BarPosition::Top => ly >= 0.0 && ly <= r.y + pad && lx >= r.x - pad && lx <= r.right() + pad,
        BarPosition::Bottom => ly >= r.bottom() - pad && ly <= mon_h && lx >= r.x - pad && lx <= r.right() + pad,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FullscreenSources {
    shell: bool,
    motionwm: bool,
    shell_exit_at: Option<Instant>,
}

impl FullscreenSources {
    fn active(self, hide_on_fullscreen: bool) -> bool {
        hide_on_fullscreen && (self.shell || self.motionwm)
    }

    fn update_shell(&mut self, detected: bool, display_changed: bool, now: Instant) -> Option<Instant> {
        if detected {
            self.shell = true;
            self.shell_exit_at = None;
            None
        } else if !self.shell {
            self.shell_exit_at = None;
            None
        } else if !display_changed
            && let Some(dl) = self.shell_exit_at
        {
            if now >= dl {
                self.shell = false;
                self.shell_exit_at = None;
                None
            } else {
                Some(dl)
            }
        } else {
            let dl = now + FULLSCREEN_EXIT_DEBOUNCE;
            self.shell_exit_at = Some(dl);
            Some(dl)
        }
    }
}

struct MonitorHost {
    mon_idx: usize,
    desc: MonitorDesc,
    visual_hwnd: HWND,
    bar_input_hwnd: HWND,
    top_trigger_hwnd: HWND,
    panel_input_hwnd: HWND,
    appbar: Option<FrameAppBars>,
    brightness_notifications: Option<BrightnessNotifications>,
    tree: MonitorVisualTree,
    // Layout & animation state
    bar_w_px: f32,
    border_t_px: f32,
    bar_pos: BarPosition,
    bar_borderless: bool,
    mod_flags: ModuleFlags,
    bar_origin: (i32, i32),
    bar_surface_size: (i32, i32),
    ws_trail: WorkspaceTrailAnim,
    ws_sample: Instant,
    dash_anim: TimedAnim,
    dashboard: Dashboard,
    popout_anim: TimedAnim,
    popout_content: TimedAnim,
    popout_x_anim: TimedAnim,
    popout_y_anim: TimedAnim,
    popout_w_anim: TimedAnim,
    popout_h_anim: TimedAnim,
    right_anim: TimedAnim,
    cpu_anim: TimedAnim,
    ram_anim: TimedAnim,
    disk_anim: TimedAnim,
    gpu_anim: TimedAnim,
    viz_phase: f32,
    /// Seconds until the wave on the overview moves again.
    overview_wait: f32,
    audio_peak: f32,
    viz_state: VizAnimState,
    viz_was_audible: bool,
    render_cache: RenderCache,
    playback: PlaybackMotion,
    // Interactive panel states
    dash_open: bool,
    cal_month_offset: i32,
    dash_grace_until: Option<Instant>,
    /// Opened by a key, so it waits for the pointer, or for a click elsewhere.
    dash_by_key: bool,
    popout_kind: PopoutKind,
    preview_aspect: Option<f32>,
    popout_center_x: f32,
    popout_center_y: f32,
    popout_opened_at: Instant,
    right_mode: RightPanelMode,
    active_toast: Option<NotificationItem>,
    /// Logical height of the notification center.
    notification_height: f32,
    /// Rows scrolled past in the notification center.
    first_notification: usize,
    /// Apps whose notifications are all shown.
    expanded_apps: Vec<String>,
    hover_fade: TimedAnim,
    /// Knob position of the on/off switch in the open panel.
    switch_anim: TimedAnim,
    hovered_bar_idx: Option<usize>,
    bar_feedback: Vec<TimedAnim>,
    hovered_tray_idx: Option<usize>,
    hovered_panel_idx: Option<usize>,
    pointer_in_bar: bool,
    pointer_in_panel: bool,
    hover_close_at: Option<Instant>,
    osd_close_at: Option<Instant>,
    toast_close_at: Option<Instant>,
    bar_hits: Vec<HitRegion>,
    panel_hits: Vec<PanelHitRegion>,
    panel_rect: Option<RectF>,
    panel_target_size: Option<(f32, f32)>,
    panel_input_target: Option<RectF>,
    /// Last `(progress, nudge_dir)` applied to `set_floating_panel_bounds` for exact inverse hit-testing.
    floating_panel_xform: Option<(f32, (f32, f32))>,
    fullscreen_sources: FullscreenSources,
    is_fullscreen: bool,
    pending_input_reveal: bool,
    visibility_dirty: bool,
    /// The bar slides away when unused.
    auto_hides: bool,
    /// Where the bar is going: off screen or not.
    bar_hidden: bool,
    bar_hide_at: Option<Instant>,
    bar_revealed_at: Instant,
    /// 0 on screen, 1 off screen.
    hide_anim: TimedAnim,
    /// Where the pointer is along the app icons, and how far their growth has faded in.
    dock_target: f32,
    dock_pos: f32,
    dock_amount: TimedAnim,
    dock_moving: bool,
    /// Middle of the button that opened the dashboard, along a horizontal bar.
    dash_anchor: Option<f32>,
    dash_x_anim: TimedAnim,
    /// Popup joined to the bar as last shown, for mapping clicks.
    attached: Option<AttachedPanel>,
    bar_dirty: bool,
    panel_dirty: bool,
    clip_dirty: bool,
}

impl MonitorHost {
    fn create(
        mon_idx: usize,
        desc: MonitorDesc,
        hinst: HINSTANCE,
        gfx: &GraphicsEngine,
        cfg: &ShellConfig,
        palette: &M3DarkPalette,
        initial_fullscreen: bool,
    ) -> Result<Self> {
        // A failed device recovery must not leave orphaned topmost windows on each retry.
        struct PendingWindows(Vec<HWND>);
        impl Drop for PendingWindows {
            fn drop(&mut self) {
                for hwnd in self.0.drain(..).rev() {
                    unsafe { let _ = DestroyWindow(hwnd); }
                }
            }
        }
        let mut pending = PendingWindows(Vec::with_capacity(4));
        let style = if initial_fullscreen { WS_POPUP } else { WS_POPUP | WS_VISIBLE };
        let s = desc.scale();
        let (bar_w_dp, border_t_dp, compact, mods) = cfg.resolved_monitor(&desc.device_name, desc.is_portrait());
        let mod_flags = ModuleFlags::from_modules(mods);
        let bar_pos = cfg.bar.bar_position();
        let horizontal = bar_pos.is_horizontal();
        // Only the frame style runs a concave border around the screen; the others use borderless glass pills + floating cards.
        let bar_borderless = !cfg.bar.is_classic_frame();
        let bar_w_px = (bar_w_dp * s).round();
        let border_t_px = if bar_borderless { 0.0 } else { (border_t_dp * s).round() };
        let w = desc.width();
        let h = desc.height();
        let (bar_origin, bar_surface_size) = match bar_pos {
            BarPosition::Left => ((0, 0), (bar_w_px as i32, h)),
            BarPosition::Right => ((w - bar_w_px as i32, 0), (bar_w_px as i32, h)),
            BarPosition::Top => ((0, 0), (w, bar_w_px as i32)),
            BarPosition::Bottom => ((0, h - bar_w_px as i32), (w, bar_w_px as i32)),
        };

        // Invisible 1/255-alpha WS_EX_LAYERED input catchers guarantee reliable hit-testing across
        // all edges while staying invisible and locked down until the first frame commits.
        let make_hwnd = |pending: &mut PendingWindows, ex, title, st, rect: (i32, i32, i32, i32), role, input| -> Result<HWND> {
            unsafe {
                let hw = CreateWindowExW(ex, w!("CaelestiaShellWnd"), title, st, rect.0, rect.1, rect.2, rect.3, None, None, Some(hinst), None)?;
                if input { let _ = SetLayeredWindowAttributes(hw, COLORREF(0), 1, LWA_ALPHA); }
                SetWindowLongPtrW(hw, GWLP_USERDATA, encode_userdata(mon_idx, role));
                if input { hide_input_hwnd(hw); }
                pending.0.push(hw);
                Ok(hw)
            }
        };
        let visual_ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let input_ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        // WS_EX_LAYERED + WS_EX_TRANSPARENT keeps the full-screen visual overlay click-through with live HostBackdrop.
        let visual_hwnd = make_hwnd(&mut pending, visual_ex, w!("CaelestiaVisual"), style, (desc.rect.left, desc.rect.top, w, h), InputRole::Visual, false)?;
        set_monitor_input_hidden(mon_idx, true);
        let bar_input_hwnd = make_hwnd(&mut pending, input_ex, w!("CaelestiaBarInput"), WS_POPUP, (desc.rect.left + bar_origin.0, desc.rect.top + bar_origin.1, bar_surface_size.0.max(1), bar_surface_size.1.max(1)), InputRole::BarInput, true)?;
        let trig_w = ((w as f32 * 0.45).min(540.0 * s)) as i32;
        let trig_l = if bar_pos == BarPosition::Left { bar_w_px as i32 } else { border_t_px as i32 };
        let trig_r = if bar_pos == BarPosition::Right { bar_w_px as i32 } else { border_t_px as i32 };
        let trig_x = desc.rect.left + ((trig_l + w - trig_r) - trig_w) / 2;
        let top_trigger_hwnd = make_hwnd(&mut pending, input_ex, w!("CaelestiaTopTrigger"), WS_POPUP, (trig_x, desc.rect.top, trig_w.max(60), (border_t_px as i32).max(10)), InputRole::TopTrigger, true)?;
        let panel_input_hwnd = make_hwnd(&mut pending, input_ex, w!("CaelestiaPanelInput"), WS_POPUP, (desc.rect.left, desc.rect.top, 1, 1), InputRole::PanelInput, true)?;

        let spec = FrameGeometrySpec {
            width: w as f32,
            height: h as f32,
            bar_side: bar_pos,
            bar_w: bar_w_px,
            border_t: border_t_px,
            inner_r: cfg.appearance.border_rounding_dp * s,
            fillet_r: cfg.appearance.border_smoothing_dp * s,
            panel_r: cfg.appearance.panel_rounding_dp * s,
            top_panel: PanelProtrusion::default(),
            left_panel: PanelProtrusion::default(),
            right_panel: PanelProtrusion::default(),
            bottom_panel: PanelProtrusion::default(),
        };

        let tint = palette.surface.with_alpha(cfg.appearance.surface_opacity);
        // Pass bar-local rect; `set_bar_placement` shifts it by `bar_origin` once.
        let island_bar = bar_borderless.then(|| {
            if horizontal {
                RectF::new(0.0, 0.0, bar_surface_size.0 as f32, bar_surface_size.1 as f32)
            } else {
                crate::render::draw::island_pill_rect(bar_w_px, h as f32, s, compact)
            }
        });
        let mut tree = MonitorVisualTree::new(
            gfx,
            visual_hwnd,
            w,
            h,
            bar_w_px as i32,
            cfg.appearance.blur_sigma_dp * s,
            tint,
            &spec,
            island_bar,
        )?;
        tree.ensure_bar_size(bar_surface_size.0, bar_surface_size.1)?;
        tree.set_bar_placement(
            windows_numerics::Vector2::new(bar_origin.0 as f32, bar_origin.1 as f32),
            horizontal,
        )?;
        if initial_fullscreen {
            tree.set_visible(false)?;
        }
        pending.0.clear();
        file_drop::register(bar_input_hwnd, mon_idx);

        let dashboard = if horizontal && !bar_borderless {
            framed_dashboard(&spec, s)
        } else {
            let avail_w = if horizontal {
                w as f32 - 48. * s
            } else {
                w as f32 - bar_w_px - border_t_px - 2. * spec.inner_r - 40. * s
            };
            Dashboard::new(w as f32, h as f32, s, avail_w.max(200. * s))
        };

        Ok(Self {
            mon_idx,
            desc,
            visual_hwnd,
            bar_input_hwnd,
            top_trigger_hwnd,
            panel_input_hwnd,
            appbar: None,
            brightness_notifications: None,
            tree,
            bar_w_px,
            border_t_px,
            bar_pos,
            bar_borderless,
            mod_flags,
            bar_origin,
            bar_surface_size,
            ws_trail: WorkspaceTrailAnim::new(),
            ws_sample: Instant::now(),
            dash_anim: TimedAnim::new(0.0, AnimCurve::ExpressiveDefaultSpatial),
            dashboard,
            popout_anim: TimedAnim::new(0.0, AnimCurve::ExpressiveDefaultSpatial),
            popout_content: TimedAnim::new(1., AnimCurve::Standard),
            popout_x_anim: TimedAnim::new(w as f32 * 0.5, AnimCurve::ExpressiveDefaultSpatial),
            popout_y_anim: TimedAnim::new(h as f32 * 0.5, AnimCurve::ExpressiveDefaultSpatial),
            popout_w_anim: TimedAnim::new(300.0 * s, AnimCurve::ExpressiveDefaultSpatial),
            popout_h_anim: TimedAnim::new(140.0 * s, AnimCurve::ExpressiveDefaultSpatial),
            right_anim: TimedAnim::new(0.0, AnimCurve::ExpressiveDefaultSpatial),
            cpu_anim: TimedAnim::new(0.0, AnimCurve::StandardDecel),
            ram_anim: TimedAnim::new(0.0, AnimCurve::StandardDecel),
            disk_anim: TimedAnim::new(0.0, AnimCurve::StandardDecel),
            gpu_anim: TimedAnim::new(0.0, AnimCurve::StandardDecel),
            viz_phase: 0.0,
            overview_wait: 0.0,
            audio_peak: 0.0,
            viz_state: VizAnimState::default(),
            viz_was_audible: false,
            render_cache: RenderCache::default(),
            playback: PlaybackMotion::new(false),
            dash_open: false,
            cal_month_offset: 0,
            dash_grace_until: None,
            dash_by_key: false,
            popout_kind: PopoutKind::None,
            preview_aspect: None,
            popout_center_x: w as f32 * 0.5,
            popout_center_y: h as f32 * 0.5,
            popout_opened_at: Instant::now(),
            right_mode: RightPanelMode::None,
            active_toast: None,
            notification_height: 0.,
            first_notification: 0,
            expanded_apps: Vec::new(),
            hover_fade: TimedAnim::new(0., AnimCurve::ExpressiveFastEffects),
            switch_anim: TimedAnim::new(0., AnimCurve::Standard),
            hovered_bar_idx: None,
            bar_feedback: Vec::new(),
            hovered_tray_idx: None,
            hovered_panel_idx: None,
            pointer_in_bar: false,
            pointer_in_panel: false,
            hover_close_at: None,
            osd_close_at: None,
            toast_close_at: None,
            bar_hits: Vec::with_capacity(24),
            panel_hits: Vec::with_capacity(24),
            panel_rect: None,
            panel_target_size: None,
            panel_input_target: None,
            floating_panel_xform: None,
            fullscreen_sources: FullscreenSources { shell: initial_fullscreen, motionwm: false, shell_exit_at: None },
            is_fullscreen: initial_fullscreen,
            pending_input_reveal: !initial_fullscreen,
            visibility_dirty: !initial_fullscreen,
            auto_hides: cfg.bar.auto_hides(),
            bar_hidden: false,
            bar_hide_at: None,
            bar_revealed_at: Instant::now(),
            hide_anim: TimedAnim::new(0., AnimCurve::Standard),
            dock_target: 0.,
            dock_pos: 0.,
            dock_amount: TimedAnim::new(0., AnimCurve::Standard),
            dock_moving: false,
            dash_anchor: None,
            dash_x_anim: TimedAnim::new(0., AnimCurve::ExpressiveDefaultSpatial),
            attached: None,
            bar_dirty: true,
            panel_dirty: false,
            clip_dirty: true,
        })
    }

    fn panels_closed(&self) -> bool {
        !self.dash_open && self.popout_kind == PopoutKind::None && self.right_mode == RightPanelMode::None
    }

    fn companion_wait_ms(&self) -> u32 {
        if self.dash_open && self.dash_anim.value >= 0.98 && !self.is_fullscreen
            && self.dashboard.tab() == 1 && !self.dashboard.active()
        {
            self.render_cache.companion_wait_ms()
        } else {
            u32::MAX
        }
    }

    fn is_motion_animating(&self) -> bool {
        if self.is_fullscreen {
            return false;
        }
        self.bar_feedback.iter().any(|a| a.active)
            || self.hide_anim.active
            || self.dash_x_anim.active
            || self.dock_moving
            || self.dock_amount.active
            || self.hover_fade.active
            || self.switch_anim.active
            || self.playback.active()
            || self.dash_anim.active
            || self.dashboard.active()
            || self.popout_anim.active
            || self.popout_content.active
            || self.popout_x_anim.active
            || self.popout_y_anim.active
            || self.popout_w_anim.active
            || self.popout_h_anim.active
            || self.right_anim.active
            || self.cpu_anim.active
            || self.ram_anim.active
            || self.disk_anim.active
            || self.gpu_anim.active
    }

    fn is_live_media_only(&self, media_playing: bool) -> bool {
        !self.is_fullscreen
            && self.dash_open
            && self.dash_anim.value >= 0.98
            && !self.dashboard.active()
            && self.dashboard.tab() <= 1
            && media_playing
    }

    fn is_animating(&self, _media_playing: bool) -> bool {
        self.is_motion_animating()
    }

    fn connects(&self, cfg: &ShellConfig) -> bool {
        self.bar_borderless && cfg.bar.popups_connect()
    }

    /// Off screen and staying there, so nothing on the bar needs to move.
    fn bar_out_of_sight(&self) -> bool {
        self.bar_hidden && !self.hide_anim.active
    }

    /// How far the bar has slid toward its screen edge.
    fn bar_slide(&self) -> f32 {
        (self.bar_w_px + 6.0 * self.desc.scale()) * self.hide_anim.value
    }

    fn slide_bar(&mut self) -> Result<()> {
        let far = self.bar_slide();
        let (dx, dy) = match self.bar_pos {
            BarPosition::Left => (-far, 0.),
            BarPosition::Right => (far, 0.),
            BarPosition::Top => (0., -far),
            BarPosition::Bottom => (0., far),
        };
        self.tree.set_bar_placement(
            windows_numerics::Vector2::new(self.bar_origin.0 as f32 + dx, self.bar_origin.1 as f32 + dy),
            self.bar_pos.is_horizontal(),
        )
    }

    /// Slides the bar in or out. While out, a thin strip at the edge waits for the pointer.
    fn set_bar_hidden(&mut self, hidden: bool) {
        self.bar_hide_at = None;
        if self.bar_hidden == hidden {
            return;
        }
        self.bar_hidden = hidden;
        if hidden {
            self.hide_anim.set_target(1., 0.30, AnimCurve::Standard);
            self.hover_bar(None);
            self.dock_amount.set_target(0., 0.18, AnimCurve::Standard);
            self.pointer_in_bar = false;
        } else {
            self.bar_revealed_at = Instant::now();
            self.hide_anim.set_target(0., 0.34, AnimCurve::ExpressiveDefaultSpatial);
        }
        let (w, h) = self.bar_surface_size;
        let (x, y) = (self.desc.rect.left + self.bar_origin.0, self.desc.rect.top + self.bar_origin.1);
        let rect = if hidden {
            match self.bar_pos {
                BarPosition::Left => (x, y, BAR_EDGE_STRIP, h),
                BarPosition::Right => (x + w - BAR_EDGE_STRIP, y, BAR_EDGE_STRIP, h),
                BarPosition::Top => (x, y, w, BAR_EDGE_STRIP),
                BarPosition::Bottom => (x, y + h - BAR_EDGE_STRIP, w, BAR_EDGE_STRIP),
            }
        } else {
            (x, y, w, h)
        };
        if self.is_fullscreen || self.pending_input_reveal {
            // Resized while invisible; the reveal after the next frame shows it.
            unsafe {
                let _ = SetWindowPos(self.bar_input_hwnd, None, rect.0, rect.1, rect.2, rect.3, SWP_NOACTIVATE | SWP_NOZORDER);
            }
        } else {
            show_input_hwnd(self.bar_input_hwnd, Some(rect));
        }
    }

    /// The app button at a point of the bar that can open files: `(hit index, id)`.
    fn task_at(&self, x: f32, y: f32) -> Option<(usize, String)> {
        self.bar_hits.iter().enumerate().find_map(|(i, hr)| match &hr.action {
            BarHitAction::Task(id) if hr.rect.contains(x, y) => Some((i, id.clone())),
            _ => None,
        })
    }

    /// Grows the app icons around the pointer, or lets them settle.
    fn point_dock(&mut self, along: Option<f32>) {
        match along {
            Some(at) => {
                if self.dock_amount.value < 0.02 { self.dock_pos = at; }
                self.dock_target = at;
                self.dock_amount.set_target(1., 0.16, AnimCurve::Standard);
                self.dock_moving = true;
            }
            None => self.dock_amount.set_target(0., 0.22, AnimCurve::Standard),
        }
    }

    fn hover_bar(&mut self, index: Option<usize>) {
        if self.hovered_bar_idx == index { return; }
        self.hovered_bar_idx = index;
        self.bar_feedback.resize(self.bar_hits.len(), TimedAnim::new(0., AnimCurve::ExpressiveFastEffects));
        for (i, animation) in self.bar_feedback.iter_mut().enumerate() {
            if Some(i) == index {
                animation.set_target(1., 0.14, AnimCurve::ExpressiveFastEffects);
            } else {
                animation.set_target(0., 0.19, AnimCurve::Standard);
            }
        }
    }

    fn popout_target_dims_px(&self, kind: PopoutKind, cfg: &ShellConfig, content: PopoutContent) -> (f32, f32) {
        let s = self.desc.scale();
        let w = self.desc.width() as f32;
        let h = self.desc.height() as f32;
        let inner_r = if self.bar_borderless { 0.0 } else { cfg.appearance.border_rounding_dp * s };
        let fillet_r = if self.bar_borderless { 0.0 } else { cfg.appearance.border_smoothing_dp * s };
        let content = PopoutContent {
            preview_aspect: self.preview_aspect,
            notification_height: self.notification_height,
            ..content
        };
        let (pw, ph) = render::draw::popout_size(kind, content);
        let (max_w, max_h) = if self.bar_pos.is_horizontal() {
            (
                w - (self.border_t_px + inner_r + fillet_r) * 2.0 - 24.0 * s,
                h - self.bar_w_px - self.border_t_px - inner_r * 2.0 - 24.0 * s,
            )
        } else {
            (
                w - self.bar_w_px - self.border_t_px - inner_r * 2.0 - 16.0 * s,
                h - self.border_t_px * 2.0 - inner_r * 2.0 - fillet_r * 2.0 - 16.0 * s,
            )
        };
        let fitted = s.min(max_h.max(60.0) / ph.max(1.)).min(max_w.max(60.0) / pw.max(1.));
        (pw * fitted, ph * fitted)
    }

    fn right_panel_max_height_px(&self, cfg: &ShellConfig, top_anchor: bool) -> f32 {
        let s = self.desc.scale();
        let h = self.desc.height() as f32;
        if self.bar_borderless {
            let bar_reserve = if self.bar_pos.is_horizontal() { self.bar_w_px + 12.0 * s } else { 16.0 * s };
            return (h - bar_reserve - 20.0 * s).max(0.0);
        }
        let inner_r = cfg.appearance.border_rounding_dp * s;
        let fillet_r = cfg.appearance.border_smoothing_dp * s;
        let margin = if top_anchor { inner_r + fillet_r + 12.0 * s } else { inner_r + 20. * s };
        let bar = if self.bar_pos.is_horizontal() { self.bar_w_px } else { self.border_t_px };
        (h - bar - self.border_t_px - 2.0 * margin).max(0.0)
    }

    /// Sizes the notification center for its contents and keeps the scroll in range.
    fn layout_notifications(&mut self, items: &[NotificationItem], cfg: &ShellConfig) {
        let available = self.right_panel_max_height_px(cfg, true) / self.desc.scale();
        let max = available.min(NOTIFICATION_MAX_HEIGHT);
        self.notification_height = notification_panel_height(items, &self.expanded_apps, max);
        let last = notification_max_scroll(items, &self.expanded_apps, self.notification_height);
        self.first_notification = self.first_notification.min(last);
        self.clip_dirty = true;
        self.panel_dirty = true;
    }

    /// A joined panel that would stop just short of a screen edge goes all the
    /// way, and then grows out of that edge as well.
    fn dock_to_edge(&self, start: f32, size: f32, (lo, hi): (f32, f32), screen: f32, cfg: &ShellConfig) -> f32 {
        if !self.connects(cfg) {
            start
        } else if start <= lo + 0.5 {
            0.0
        } else if start + size >= hi - 0.5 {
            (screen - size).max(0.0)
        } else {
            start
        }
    }

    /// How close to the end of the bar a popup may sit. Joined ones need room for
    /// their corners, and in the classic frame for the border and its corners too.
    fn popout_margin(&self, cfg: &ShellConfig) -> f32 {
        let s = self.desc.scale();
        if !self.bar_borderless {
            return self.border_t_px + (cfg.appearance.border_rounding_dp + cfg.appearance.border_smoothing_dp + 8.0) * s;
        }
        if self.connects(cfg) { (cfg.appearance.border_smoothing_dp + 6.0) * s } else { 10.0 * s }
    }

    /// Left edge of the dashboard once it has arrived.
    fn dash_target_x(&self, cfg: &ShellConfig) -> f32 {
        let (s, w) = (self.desc.scale(), self.desc.width() as f32);
        let size = self.dashboard.size().0;
        // The classic frame needs room for its own corners and the panel's.
        let margin = if self.bar_borderless {
            self.popout_margin(cfg)
        } else {
            (cfg.appearance.border_rounding_dp + cfg.appearance.border_smoothing_dp + 4.0) * s
        };
        let (lo, hi) = match self.bar_pos {
            BarPosition::Left => (self.bar_w_px + margin, w - self.border_t_px - margin),
            BarPosition::Right => (self.border_t_px + margin, w - self.bar_w_px - margin),
            BarPosition::Top | BarPosition::Bottom => (self.border_t_px + margin, w - self.border_t_px - margin),
        };
        let anchor = match self.bar_pos {
            // Beside a vertical bar, the nearest corner is as close as it gets.
            BarPosition::Left => 0.0,
            BarPosition::Right => w,
            _ => self.dash_anchor.unwrap_or_else(|| {
                self.bar_hits.iter()
                    .find(|hr| matches!(hr.action, BarHitAction::Logo | BarHitAction::Clock))
                    .map_or(w * 0.5, |hr| self.bar_origin.0 as f32 + hr.center_x())
            }),
        };
        let x = cfg.bar.dashboard_place().start(anchor, size, lo, hi);
        // Above a vertical bar the dashboard floats, so it keeps its distance.
        if self.bar_pos.is_horizontal() { self.dock_to_edge(x, size, (lo, hi), w, cfg) } else { x }
    }

    /// Keeps the strip that opens the dashboard by hovering above where it opens.
    fn place_top_trigger(&self, dash_x: f32) {
        if self.bar_pos.is_horizontal() {
            return;
        }
        let mut r = RECT::default();
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.top_trigger_hwnd, &mut r).is_err() {
                return;
            }
            let x = self.desc.rect.left + (dash_x + self.dashboard.size().0 * 0.5) as i32 - (r.right - r.left) / 2;
            if x != r.left {
                let _ = SetWindowPos(self.top_trigger_hwnd, None, x, r.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
            }
        }
    }

    fn clamped_popout_y(&self, center_y: f32, ph: f32, cfg: &ShellConfig) -> f32 {
        let h = self.desc.height() as f32;
        let min_y = self.popout_margin(cfg);
        let max_y = (h - ph - min_y).max(min_y);
        let y = cfg.bar.popup_place().start(center_y, ph, min_y, max_y + ph);
        self.dock_to_edge(y, ph, (min_y, max_y + ph), h, cfg)
    }

    fn clamped_popout_x(&self, center_x: f32, pw: f32, cfg: &ShellConfig) -> f32 {
        let w = self.desc.width() as f32;
        let min_x = self.popout_margin(cfg);
        let max_x = (w - pw - min_x).max(min_x);
        let x = cfg.bar.popup_place().start(center_x, pw, min_x, max_x + pw);
        self.dock_to_edge(x, pw, (min_x, max_x + pw), w, cfg)
    }

    fn popout_final_origin(&self, center_x: f32, center_y: f32, pw: f32, ph: f32, cfg: &ShellConfig) -> (f32, f32) {
        let s = self.desc.scale();
        let w = self.desc.width() as f32;
        let h = self.desc.height() as f32;
        let gap = if self.bar_borderless && !self.connects(cfg) { 6.0 * s } else { 0.0 };
        match self.bar_pos {
            BarPosition::Left => (self.bar_w_px + gap, self.clamped_popout_y(center_y, ph, cfg)),
            BarPosition::Right => (w - self.bar_w_px - gap - pw, self.clamped_popout_y(center_y, ph, cfg)),
            BarPosition::Top => (self.clamped_popout_x(center_x, pw, cfg), self.bar_w_px + gap),
            BarPosition::Bottom => (self.clamped_popout_x(center_x, pw, cfg), h - self.bar_w_px - gap - ph),
        }
    }

    /// Resets transient panel state before activating a new panel slot.
    fn clear_inactive_panels(&mut self, keep_dash: bool, keep_popout: bool, keep_right: bool) {
        if !keep_dash {
            self.dash_open = false;
            self.dash_anim.snap(0.0);
        }
        if !keep_popout {
            self.popout_anim.snap(0.0);
            self.popout_kind = PopoutKind::None;
        }
        if !keep_right {
            self.right_anim.snap(0.0);
            self.right_mode = RightPanelMode::None;
            self.osd_close_at = None;
            self.toast_close_at = None;
        }
        self.hovered_panel_idx = None;
        self.hover_close_at = None;
        self.clip_dirty = true;
        self.panel_dirty = true;
    }

    fn compute_frame_spec(&self, cfg: &ShellConfig, content: PopoutContent) -> FrameLayout {
        let (s, w, h) = (self.desc.scale(), self.desc.width() as f32, self.desc.height() as f32);
        let (inner_r, fillet_r, panel_r) = (
            cfg.appearance.border_rounding_dp * s,
            cfg.appearance.border_smoothing_dp * s,
            cfg.appearance.panel_rounding_dp * s,
        );
        let none = PanelProtrusion::default();
        let mut spec = FrameGeometrySpec {
            width: w, height: h, bar_side: self.bar_pos, bar_w: self.bar_w_px, border_t: self.border_t_px, inner_r, fillet_r, panel_r,
            top_panel: none, left_panel: none, right_panel: none, bottom_panel: none,
        };
        let inner = spec.inner_rect();
        let (mut panel_rect, mut final_target_rect, mut target_size) = (None, None, None);
        let (mut glass_opacity, mut content_opacity, mut slide_progress) = (1.0f32, 1.0f32, 1.0f32);
        let (mut slot, mut side, mut nudge_dir) = (ActivePanelSlot::None, self.bar_pos, (0.0f32, -1.0f32));
        let borderless = self.bar_borderless;
        let edge_inset = if borderless { 10.0 * s } else { self.border_t_px };
        let bar_gap = if borderless { 6.0 * s } else { 0.0 };

        let connects = self.connects(cfg);
        let mut attached = None;
        // Comes in just behind the glass, so text never shows outside it.
        let emerge = |t: f32| ((t - 0.12) / 0.55).clamp(0.0, 1.0);
        let dash_t = self.dash_anim.value.max(0.0);
        let pop_t = self.popout_anim.value.max(0.0);
        let right_t = self.right_anim.value.max(0.0);
        if dash_t > 0.005 {
            let (dash_w, target_h) = self.dashboard.size();
            let dash_h = target_h * dash_t;
            let (dash_x, dash_final_x) = (self.dash_x_anim.value, self.dash_target_x(cfg));
            let bar_gap = if connects { 0.0 } else { bar_gap };
            let (dash_y, nd) = match self.bar_pos {
                BarPosition::Top => (self.bar_w_px + bar_gap, (0.0, -1.0)),
                BarPosition::Bottom => ((h - self.bar_w_px - bar_gap - target_h).max(10.0 * s), (0.0, 1.0)),
                BarPosition::Left | BarPosition::Right => (edge_inset, (0.0, -1.0)),
            };
            // Beside a vertical bar the dashboard comes from the top.
            let (from, base) = match self.bar_pos {
                BarPosition::Top | BarPosition::Bottom => (self.bar_pos, self.bar_w_px),
                BarPosition::Left | BarPosition::Right => (BarPosition::Top, self.border_t_px),
            };
            // Clicks land on this one, so in the frame it is where the panel comes to rest.
            let full = if borderless {
                RectF::new(dash_x, dash_y, dash_w, target_h)
            } else {
                framed_reveal((w, h), from, base, dash_x, dash_w, target_h)
            };
            panel_rect = Some(if borderless {
                full
            } else {
                *spec.panel_mut(from) = PanelProtrusion { span_start: dash_x, span_end: dash_x + dash_w, depth: dash_h };
                framed_reveal((w, h), from, base, dash_x, dash_w, dash_h)
            });
            final_target_rect = Some(RectF { x: dash_final_x, ..full });
            target_size = Some((dash_w, target_h));
            let op = (dash_t * 1.4).clamp(0.0, 1.0);
            (glass_opacity, content_opacity, slide_progress, slot, side, nudge_dir) = (op, op, dash_t.clamp(0.0, 1.0), ActivePanelSlot::Dashboard, from, nd);
            if connects && self.bar_pos.is_horizontal() {
                let panel = self.attach_to_bar((dash_w, target_h), dash_x + dash_w * 0.5, dash_w, target_h, dash_t);
                panel_rect = Some(panel.region);
                content_opacity = emerge(dash_t);
                attached = Some(panel);
            }
        } else if pop_t > 0.005 && self.popout_kind != PopoutKind::None {
            let (target_w, target_h) = self.popout_target_dims_px(self.popout_kind, cfg, content);
            let (morph_w, morph_h) = (self.popout_w_anim.value.max(40.0), self.popout_h_anim.value.max(40.0));
            let (final_x, final_y) = self.popout_final_origin(self.popout_center_x, self.popout_center_y, target_w, target_h, cfg);
            let (cur_x, cur_y) = (self.popout_x_anim.value, self.popout_y_anim.value);
            nudge_dir = match self.bar_pos {
                BarPosition::Left => (-1.0, 0.0),
                BarPosition::Right => (1.0, 0.0),
                BarPosition::Top => (0.0, -1.0),
                BarPosition::Bottom => (0.0, 1.0),
            };
            panel_rect = Some(if borderless {
                RectF::new(cur_x, cur_y, target_w, target_h)
            } else {
                let (start, span, depth) = if self.bar_pos.is_horizontal() {
                    (cur_x, morph_w, morph_h * pop_t)
                } else {
                    (cur_y, morph_h, morph_w * pop_t)
                };
                *spec.panel_mut(self.bar_pos) = PanelProtrusion { span_start: start, span_end: start + span, depth };
                framed_reveal((w, h), self.bar_pos, self.bar_w_px, start, span, depth)
            });
            final_target_rect = Some(RectF::new(final_x, final_y, target_w, target_h));
            target_size = Some((target_w, target_h));
            glass_opacity = (pop_t * 1.4).clamp(0.0, 1.0);
            content_opacity = glass_opacity * self.popout_content.value;
            slide_progress = pop_t.clamp(0.0, 1.0);
            slot = ActivePanelSlot::Popout;
            if connects {
                let (along, span, depth) = if self.bar_pos.is_horizontal() {
                    (cur_x + morph_w * 0.5, morph_w, morph_h)
                } else {
                    (cur_y + morph_h * 0.5, morph_h, morph_w)
                };
                let panel = self.attach_to_bar((target_w, target_h), along, span, depth, pop_t);
                panel_rect = Some(panel.region);
                content_opacity = emerge(pop_t) * self.popout_content.value;
                attached = Some(panel);
            }
        } else if right_t > 0.005 && self.right_mode != RightPanelMode::None {
            let (rw_dp, rh_dp, top_anchor) = match self.right_mode {
                RightPanelMode::Osd(OsdKind::Volume | OsdKind::Microphone | OsdKind::Brightness) => (68.0, 210.0, false),
                RightPanelMode::Osd(_) => (212.0, 74.0, false),
                RightPanelMode::Session => (216.0, 444.0, false),
                RightPanelMode::Notifications => (380., self.notification_height, true),
                RightPanelMode::Toast => (360.0, 116.0, true),
                RightPanelMode::None => (0.0, 0.0, false),
            };
            let target_w = rw_dp * s;
            let rw = target_w * right_t;
            let rh = (rh_dp * s).min(self.right_panel_max_height_px(cfg, top_anchor));
            // Room along the side edges that the bar leaves free, also while it slides away.
            let bar = (self.bar_w_px - self.bar_slide()).clamp(0.0, self.bar_w_px);
            let (lo, hi) = match self.bar_pos {
                BarPosition::Top => (bar, h),
                BarPosition::Bottom => (0.0, h - bar),
                _ => (0.0, h),
            };
            let ry = if top_anchor && connects {
                lo
            } else if !borderless {
                // Inside the frame, whichever edge the bar takes.
                if top_anchor { inner.y + inner_r + fillet_r + 12.0 * s } else { inner.y + (inner.h.max(rh) - rh) * 0.5 }
            } else if top_anchor {
                match self.bar_pos {
                    BarPosition::Top => self.bar_w_px + bar_gap + 4.0 * s,
                    BarPosition::Bottom => (edge_inset + 6.0 * s).min((h - self.bar_w_px - bar_gap - rh - 6.0 * s).max(edge_inset)),
                    _ => edge_inset + 6.0 * s,
                }
            } else {
                let (min_y, max_bot) = match self.bar_pos {
                    BarPosition::Top => (self.bar_w_px + bar_gap + 4.0 * s, h - edge_inset),
                    BarPosition::Bottom => (edge_inset, h - self.bar_w_px - bar_gap - 4.0 * s),
                    _ => (0.0, h),
                };
                min_y + ((max_bot - min_y).max(rh) - rh) * 0.5
            };
            let flip_left = self.bar_pos == BarPosition::Right;
            let edge_inset = if connects { 0.0 } else { edge_inset };
            let final_x = if flip_left { edge_inset } else { w - edge_inset - target_w };
            let full = RectF::new(final_x, ry, target_w, rh);
            let from = if flip_left { BarPosition::Left } else { BarPosition::Right };
            panel_rect = Some(if borderless {
                full
            } else {
                *spec.panel_mut(from) = PanelProtrusion { span_start: ry, span_end: ry + rh, depth: rw };
                framed_reveal((w, h), from, self.border_t_px, ry, rh, rw)
            });
            final_target_rect = Some(full);
            target_size = Some((target_w, rh));
            let op = (right_t * 1.4).clamp(0.0, 1.0);
            (glass_opacity, content_opacity, slide_progress, slot, side, nudge_dir) = (
                op, op, right_t.clamp(0.0, 1.0), ActivePanelSlot::Right, from,
                if flip_left { (-1.0, 0.0) } else { (1.0, 0.0) },
            );
            if connects {
                let panel = attach_panel((w, h), from, 0.0, (lo, hi), (target_w, rh), ry + rh * 0.5, rh, target_w, right_t);
                panel_rect = Some(panel.region);
                content_opacity = emerge(right_t);
                attached = Some(panel);
            }
        }

        FrameLayout { attached, spec, panel_rect, final_target_rect, target_size, glass_opacity, content_opacity, slide_progress, slot, side, nudge_dir }
    }

    fn attach_to_bar(&self, content: (f32, f32), along: f32, span: f32, depth: f32, t: f32) -> AttachedPanel {
        let screen = (self.desc.width() as f32, self.desc.height() as f32);
        let length = if self.bar_pos.is_horizontal() { screen.0 } else { screen.1 };
        attach_panel(screen, self.bar_pos, self.bar_w_px, (0.0, length), content, along, span, depth, t)
    }

    fn panel_content_xform(&self) -> Option<(RectF, PanelContentXform)> {
        let target = self.panel_input_target?;
        let reveal = self.panel_rect?;
        if self.bar_borderless {
            if !(self.dash_open || (self.popout_anim.to > 0.5 && self.popout_content.value > 0.5) || self.right_anim.to > 0.5) {
                return None;
            }
            if let Some(panel) = &self.attached {
                return Some((target, PanelContentXform::Attached { region: panel.region, content: panel.content }));
            }
            return Some((target, PanelContentXform::Floating { reveal, xform: self.floating_panel_xform }));
        }
        let brush_offset = if self.dash_open {
            let from = if self.bar_pos.is_horizontal() { self.bar_pos } else { BarPosition::Top };
            framed_content_offset(from, self.panel_target_size?, self.dash_anim.value)
        } else if self.popout_anim.to > 0.5 && self.popout_content.value > 0.5 {
            framed_content_offset(self.bar_pos, (target.w, target.h), self.popout_anim.value)
        } else if self.right_anim.to >= 0.5 {
            // These open opposite a bar on the right.
            let from = if self.bar_pos == BarPosition::Right { BarPosition::Left } else { BarPosition::Right };
            framed_content_offset(from, (target.w, target.h), self.right_anim.value)
        } else {
            return None;
        };
        Some((target, PanelContentXform::Framed { reveal, brush_offset }))
    }

    // Input stays at the final HWND location to avoid resizing a layered window
    // every frame. Map pointer coordinates back through the displayed brush.
    fn panel_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (target, xform) = self.panel_content_xform()?;
        xform.input_to_content(target, x, y)
    }

    fn panel_rect_to_screen(&self, rect: RectF) -> Option<(i32, i32, i32, i32)> {
        let (_, xform) = self.panel_content_xform()?;
        Some(xform.content_rect_to_screen(self.desc.rect, rect))
    }

    fn sync_panel_input_hwnd(&self, rect: Option<RectF>) {
        if let Some(r) = rect
            && r.w > 20.0
            && r.h > 20.0
            && !self.is_fullscreen
            && !self.pending_input_reveal
        {
            show_input_hwnd(
                self.panel_input_hwnd,
                Some((
                    self.desc.rect.left + r.x.floor() as i32,
                    self.desc.rect.top + r.y.floor() as i32,
                    r.w.ceil() as i32,
                    r.h.ceil() as i32,
                )),
            );
            return;
        }
        hide_input_hwnd(self.panel_input_hwnd);
    }

    /// Puts the bar and its panels back above the apps if they ended up below.
    fn stay_on_top(&self) {
        if self.is_fullscreen || !has_sunk(self.visual_hwnd) {
            return;
        }
        for hwnd in [self.visual_hwnd, self.bar_input_hwnd, self.top_trigger_hwnd, self.panel_input_hwnd] {
            unsafe {
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }

    fn apply_fullscreen(&mut self, hide_on_fullscreen: bool) -> bool {
        let fs = self.fullscreen_sources.active(hide_on_fullscreen);
        if self.is_fullscreen == fs {
            if fs {
                set_monitor_input_hidden(self.mon_idx, true);
                unsafe {
                    for hwnd in [self.bar_input_hwnd, self.top_trigger_hwnd, self.panel_input_hwnd] {
                        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                        if IsWindowVisible(hwnd).as_bool()
                            || IsWindowEnabled(hwnd).as_bool()
                            || (ex & WS_EX_TRANSPARENT.0) == 0
                            || (ex & WS_EX_TOPMOST.0) != 0
                        {
                            hide_input_hwnd(hwnd);
                        }
                    }
                }
            }
            return false;
        }
        self.is_fullscreen = fs;
        self.visibility_dirty = true;
        self.clip_dirty = true;
        if fs {
            self.pending_input_reveal = false;
            set_monitor_input_hidden(self.mon_idx, true);
            remove_tray_host_rects(self.mon_idx);
            hide_input_hwnd(self.bar_input_hwnd);
            hide_input_hwnd(self.top_trigger_hwnd);
            hide_input_hwnd(self.panel_input_hwnd);
            self.dash_open = false;
            self.dash_anim.snap(0.0);
            self.popout_anim.snap(0.0);
            self.popout_kind = PopoutKind::None;
            self.right_anim.snap(0.0);
            self.right_mode = RightPanelMode::None;
            self.active_toast = None;
            self.hover_close_at = None;
            self.osd_close_at = None;
            self.toast_close_at = None;
            self.dash_grace_until = None;
            self.pointer_in_bar = false;
            self.pointer_in_panel = false;
            self.hovered_bar_idx = None;
            self.hovered_panel_idx = None;
            self.hovered_tray_idx = None;
            self.hover_fade.snap(0.0);
            self.bar_feedback.clear();
            self.panel_hits.clear();
            self.panel_rect = None;
            self.panel_target_size = None;
            self.panel_input_target = None;
            let _ = self.tree.release_panel_surface();
            let _ = self.tree.release_viz_surface();
            self.viz_state.reset();
            let _ = self.tree.set_visible(false);
            unsafe {
                let _ = ShowWindow(self.visual_hwnd, SW_HIDE);
            }
        } else {
            // Keep input HWNDs locked down until render_hosts commits the visual frame.
            self.pending_input_reveal = true;
            self.bar_dirty = true;
            let _ = self.tree.set_visible(true);
            unsafe {
                let _ = ShowWindow(self.visual_hwnd, SW_SHOWNA);
                let _ = SetWindowPos(
                    self.visual_hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        true
    }

    fn destroy(self) {
        drop(self.brightness_notifications);
        drop(self.appbar);
        drop(self.tree);
        unsafe {
            file_drop::revoke(self.bar_input_hwnd, self.mon_idx);
            let _ = DestroyWindow(self.panel_input_hwnd);
            let _ = DestroyWindow(self.top_trigger_hwnd);
            let _ = DestroyWindow(self.bar_input_hwnd);
            let _ = DestroyWindow(self.visual_hwnd);
        }
    }
}

// ============================================================================
// Application Orchestrator (Single UI Thread)
// ============================================================================

const APPBAR_SETTLE: Duration = Duration::from_secs(1);
/// Pause before hiding or restoring the Windows taskbar again while Explorer does not answer.
const TASKBAR_RETRY: Duration = Duration::from_secs(5);
const FULLSCREEN_SETTLE: Duration = Duration::from_millis(200);
const FULLSCREEN_EXIT_DEBOUNCE: Duration = Duration::from_millis(200);
const FULLSCREEN_FALLBACK_RECHECK: Duration = Duration::from_secs(2);
const INPUT_REVEAL_RETRY_DELAY: Duration = Duration::from_millis(50);
const MEDIA_FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// The overview only has a slow wave around the cover, which needs no more than this.
const OVERVIEW_FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// Minimum interval between bar visualizer repaints (~166 Hz cap):
/// 1:1 native VSync on 60/120/144 Hz, exact 2:1 (120 FPS) on 240 Hz.
const BAR_VIZ_MIN_INTERVAL: Duration = Duration::from_millis(6);
/// Long enough that reopening a panel straight away keeps the driver's buffers.
const GPU_TRIM_DELAY: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq)]
struct MonitorTopologyKey {
    device_name: String,
    rect: RECT,
    dpi: u32,
    primary: bool,
}

impl From<&MonitorDesc> for MonitorTopologyKey {
    fn from(m: &MonitorDesc) -> Self {
        Self { device_name: m.device_name.clone(), rect: m.rect, dpi: m.dpi, primary: m.primary }
    }
}

fn topology_changed(current: &[MonitorTopologyKey], next: &[MonitorTopologyKey]) -> bool {
    current.len() != next.len() || current.iter().any(|key| !next.contains(key))
}

#[derive(Debug, PartialEq, Eq)]
enum MonitorWork {
    Wait,
    Rebuild,
    CheckAppbars,
}

fn monitor_work(fullscreen: bool, changed: bool, check_appbars: bool) -> MonitorWork {
    if fullscreen {
        MonitorWork::Wait
    } else if changed {
        MonitorWork::Rebuild
    } else if check_appbars {
        MonitorWork::CheckAppbars
    } else {
        MonitorWork::Wait
    }
}

/// How long after the last change on the Settings page before it is written.
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// Tallest notification center, in logical pixels.
const NOTIFICATION_MAX_HEIGHT: f32 = 640.;

/// Recording identity used to deduplicate lyrics requests and retries.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LyricsRequestKey {
    track: TrackKey,
    album: String,
    duration_secs: Option<u32>,
}

struct ShellApp {
    hinst: HINSTANCE,
    bus: EventBus,
    gfx: GraphicsEngine,
    fonts: FontEngine,
    config: ShellConfig,
    palette: M3DarkPalette,
    wall_luminance: f32,
    palette_generation: u64,
    motionwm: MotionWmState,
    audio: AudioState,
    media: MediaState,
    network: NetworkState,
    bluetooth: BluetoothState,
    battery: BatteryState,
    lock_keys: LockKeysState,
    keyboard_layout: KeyboardLayoutState,
    weather: WeatherState,
    /// `None` without a Wi-Fi radio.
    wifi_radio: Option<bool>,
    /// Optimistic radio toggles awaiting confirmation so device lists refresh on success.
    pending_wifi_radio: Option<bool>,
    pending_bluetooth_radio: Option<bool>,
    keep_awake: bool,
    startup_enabled: bool,
    wifi_networks: WifiList,
    bluetooth_devices: Vec<BluetoothDevice>,
    /// Lyrics of the track they were requested for, `None` when it has none.
    lyrics: Option<(TrackKey, Option<Lyrics>)>,
    /// Visualizer levels, empty while nothing is captured.
    spectrum_bands: Vec<f32>,
    spectrum: Spectrum,
    /// The recording whose lyrics were last asked for.
    lyrics_requested: Option<LyricsRequestKey>,
    /// Set when the last lookup for `lyrics_requested` failed transiently, so
    /// re-entering the Media page or re-enabling lyrics can retry it.
    lyrics_failed: Option<LyricsRequestKey>,
    lyrics_ctl: LyricsController,
    devices_ctl: DeviceListController,
    /// Settings changed on the Settings page and not yet written to the file.
    unsaved: Vec<Setting>,
    /// Set when a "Reset defaults" write is still pending (or failed transiently and needs retry).
    reset_pending: bool,
    save_at: Option<Instant>,
    save_retries: u8,
    saved_config_rev: u64,
    /// When to open the screen snipping tool, once our panel is out of the way.
    screenshot_at: Option<Instant>,
    gauges: SysGaugesState,
    notifications: Vec<NotificationItem>,
    tray_icons: Vec<TrayIconInfo>,
    window_icons: Vec<WindowIcon>,
    icon_request: std::sync::mpsc::Sender<(String, u64)>,
    active_preview: Option<WindowPreview>,
    /// Windows that belong on a taskbar, tracked without a window manager.
    task_windows: Vec<TaskWindow>,
    /// Icons by launch target; `None` while loading or when there is none.
    task_icons: HashMap<String, Option<SharedBitmap>>,
    task_icon_request: std::sync::mpsc::Sender<String>,
    taskbar: TaskbarState,
    /// The button just clicked: its popup stays away until the pointer leaves it.
    task_hover_muted: Option<String>,
    task_press: Option<TaskPress>,
    watching_app_volumes: bool,
    /// Listens for the Windows key while it opens something of ours.
    win_key: Option<WinKey>,
    launcher: Option<LauncherWindow>,
    /// The launcher while it plays its way out, and when to drop it.
    launcher_leaving: Option<(LauncherWindow, Instant)>,
    launcher_state: LauncherState,
    /// Apps of the Start menu, `None` until first read.
    launcher_apps: Option<Vec<AppEntry>>,
    /// Buttons hopping because their app starts or asks for attention.
    task_jumps: Vec<(String, Instant)>,
    /// Pinned apps or their order changed and are not written to the file yet.
    pins_unsaved: bool,
    brightness_pct: f32,
    // Controllers
    motionwm_ctl: MotionWmController,
    audio_ctl: AudioController,
    media_ctl: MediaController,
    notif_ctl: NotificationController,
    brightness_ctl: BrightnessController,
    radio_ctl: RadioController,
    keyboard_ctl: KeyboardLayoutController,
    // Per-monitor hosts
    hosts: Vec<MonitorHost>,
    control_host: ControlHost,
    bar_enabled: bool,
    restart_requested: bool,
    // On-demand standalone frosted Settings window (0 MB idle RAM when closed)
    settings_window: Option<SettingsWindow>,
    settings_hub: SettingsHubState,
    settings_cache: RenderCache,
    settings_saved_flash_at: Option<Instant>,
    _fullscreen_watcher: FullscreenWatcher,
    pending_monitor_rebuild: bool,
    pending_rebuild_at: Option<Instant>,
    pending_appbar_check: bool,
    fullscreen_recheck_at: Option<Instant>,
    input_reveal_retry_at: Option<Instant>,
    input_reveal_failures: u8,
    device_recovery_retry_at: Option<Instant>,
    register_appbars: bool,
    appbar_check: Option<Instant>,
    appbar_retry_delay: Duration,
    gauge_request: std::sync::mpsc::SyncSender<(bool, bool)>,
    last_gauge_sample: Instant,
    last_bar_media_frame: Instant,
    last_settings_viz_frame: Instant,
    gpu_trim_at: Option<Instant>,
    /// Explorer was not ready to hide or restore its taskbar.
    taskbar_retry_at: Option<Instant>,
    any_mod_flags: ModuleFlags,
    viz_animating: bool,
    preview_pending_hwnd: Arc<AtomicU64>,
    preview_worker_running: Arc<AtomicBool>,
}

impl ShellApp {
    fn new(hinst: HINSTANCE, register_appbars: bool) -> Result<Self> {
        let bus = EventBus::new(256)?;
        let sender = bus.sender();
        init_appbar_class(hinst);

        let config = load_or_create_config();
        let control_host = ControlHost::create(hinst, &config.hotkeys, true)?;
        // Start immediately with exact video dark obsidian-violet palette (or sakura/pinned seed)
        // so UI thread enters message loop in < 5ms; if dynamic_wallpaper=true, decode off-thread.
        let (palette, wall_luminance) = if !config.appearance.dynamic_wallpaper {
            resolve_palette(&config.appearance)
        } else {
            (M3DarkPalette::caelestia_default(), 0.18)
        };
        let palette_generation = 1u64;
        if config.appearance.dynamic_wallpaper {
            spawn_wallpaper_palette_resolve(config.appearance.clone(), sender.clone(), palette_generation);
        }

        let gfx = GraphicsEngine::new()?;
        set_detected_gpu_name(gfx.adapter_name());
        let fonts = FontEngine::new()?;

        // Start the tray proxy only after the initial AppBar registrations.
        spawn_config_watcher(sender.clone());
        let motionwm_ctl = spawn_motionwm_service(config.motionwm.ws_url.clone(), sender.clone());
        let audio_ctl = spawn_audio_service(sender.clone());
        let media_ctl = spawn_media_service(config.media.preferred_players.clone(), sender.clone());
        let notif_ctl = spawn_notification_service(sender.clone());
        let brightness_ctl = spawn_brightness_service(sender.clone());
        let radio_ctl = spawn_network_and_bluetooth_services(sender.clone());
        let keyboard_ctl = spawn_keyboard_layout_service(sender.clone());
        spawn_weather_service(config.weather.clone(), sender.clone());
        let lyrics_tx = sender.clone();
        let lyrics_ctl = spawn_lyrics_service(config.media.lyrics, move |key, lyrics, failed| {
            lyrics_tx.send(ShellEvent::Lyrics { key, lyrics, failed });
        });
        let devices_tx = sender.clone();
        let devices_ctl = spawn_device_lists(move |update| devices_tx.send(ShellEvent::Devices(update)));

        // One sleeping worker for all monitors. Coalesce requests during fast re-entry.
        let (gauge_request, requests) = std::sync::mpsc::sync_channel(1);
        let gauge_tx = sender.clone();
        std::thread::Builder::new()
            .name("dashboard-gauges".into())
            .spawn(move || {
                while let Ok((prime, include_network)) = requests.recv() {
                    if prime {
                        prime_cpu_tracker(include_network);
                        std::thread::sleep(Duration::from_millis(240));
                    }
                    gauge_tx.send(ShellEvent::SysGaugesUpdated(sample_sys_gauges_with_network(include_network)));
                }
            })
            .map_err(|err| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, err.to_string()))?;

        let fullscreen_watcher = FullscreenWatcher::new(bus.sender());
        let mut app = Self {
            gauge_request,
            hinst,
            bus,
            gfx,
            fonts,
            config,
            palette,
            wall_luminance,
            palette_generation,
            motionwm: MotionWmState::default(),
            audio: AudioState::default(),
            media: MediaState::default(),
            network: NetworkState::default(),
            bluetooth: BluetoothState::default(),
            battery: read_battery_state(),
            lock_keys: read_lock_keys(),
            keyboard_layout: read_keyboard_layout_state(),
            weather: WeatherState::default(),
            wifi_radio: None,
            pending_wifi_radio: None,
            pending_bluetooth_radio: None,
            keep_awake: false,
            startup_enabled: false,
            wifi_networks: WifiList::default(),
            bluetooth_devices: Vec::new(),
            lyrics: None,
            spectrum_bands: Vec::new(),
            spectrum: Spectrum::new(),
            lyrics_requested: None,
            lyrics_failed: None,
            lyrics_ctl,
            devices_ctl,
            unsaved: Vec::new(),
            reset_pending: false,
            save_at: None,
            save_retries: 0,
            saved_config_rev: 0,
            screenshot_at: None,
            gauges: SysGaugesState::default(),
            notifications: Vec::new(),
            tray_icons: Vec::new(),
            window_icons: Vec::new(),
            icon_request: spawn_window_icons(sender.clone()),
            active_preview: None,
            task_windows: Vec::new(),
            task_icons: HashMap::new(),
            task_icon_request: spawn_task_icons(sender.clone()),
            taskbar: TaskbarState::default(),
            task_hover_muted: None,
            task_press: None,
            watching_app_volumes: false,
            win_key: None,
            launcher: None,
            launcher_leaving: None,
            launcher_state: LauncherState::default(),
            launcher_apps: None,
            task_jumps: Vec::new(),
            pins_unsaved: false,
            brightness_pct: 0.75,
            motionwm_ctl,
            audio_ctl,
            media_ctl,
            notif_ctl,
            brightness_ctl,
            radio_ctl,
            keyboard_ctl,
            hosts: Vec::new(),
            control_host,
            bar_enabled: true,
            restart_requested: false,
            settings_window: None,
            settings_hub: SettingsHubState::default(),
            settings_cache: RenderCache::default(),
            settings_saved_flash_at: None,
            _fullscreen_watcher: fullscreen_watcher,
            pending_monitor_rebuild: false,
            pending_rebuild_at: None,
            pending_appbar_check: false,
            fullscreen_recheck_at: None,
            input_reveal_retry_at: None,
            input_reveal_failures: 0,
            device_recovery_retry_at: None,
            register_appbars,
            appbar_check: None,
            appbar_retry_delay: APPBAR_SETTLE,
            last_gauge_sample: Instant::now(),
            last_bar_media_frame: Instant::now(),
            last_settings_viz_frame: Instant::now(),
            gpu_trim_at: Some(Instant::now() + GPU_TRIM_DELAY),
            taskbar_retry_at: None,
            any_mod_flags: ModuleFlags::default(),
            viz_animating: false,
            preview_pending_hwnd: Arc::new(AtomicU64::new(0)),
            preview_worker_running: Arc::new(AtomicBool::new(false)),
        };
        app.rebuild_tasks();
        app.rebuild_monitors()?;
        app.sync_win_key();
        spawn_task_service(app.bus.sender());
        Ok(app)
    }

    fn refresh_module_flags(&mut self) {
        let mut any = ModuleFlags::from_modules(&self.config.bar.modules);
        for h in &mut self.hosts {
            let mods = self.config.resolved_monitor(&h.desc.device_name, h.desc.is_portrait()).3;
            h.mod_flags = ModuleFlags::from_modules(mods);
            any = any.or(h.mod_flags);
        }
        self.any_mod_flags = any;
    }

    fn enabled_monitors(&self) -> Vec<MonitorDesc> {
        enumerate_monitors().into_iter().filter(|m| {
            self.config.monitors.get(&m.device_name).is_none_or(|cfg| cfg.enabled)
        }).collect()
    }

    fn any_fullscreen(&self) -> bool {
        // Even with hiding disabled, work-area changes can disrupt an exclusive game.
        self.hosts.iter().any(|h| h.fullscreen_sources.shell || h.fullscreen_sources.motionwm)
    }

    fn probe_fullscreen(&mut self, monitors: &[MonitorDesc], display_changed: bool) -> bool {
        let now = Instant::now();
        let detected = detect_fullscreen_monitors(monitors);
        let mut entered_fullscreen = false;
        let mut earliest_exit: Option<Instant> = None;
        for h in &mut self.hosts {
            let current = monitors.iter().zip(&detected)
                .find(|(m, _)| m.device_name == h.desc.device_name);
            // A mode switch or transient overlay can temporarily invalidate the
            // foreground window and HMONITOR. Debounce exits before revealing inputs.
            if let Some(dl) = h.fullscreen_sources.update_shell(
                current.is_some_and(|(_, fs)| *fs),
                display_changed,
                now,
            ) {
                earliest_exit = Some(earliest_exit.map_or(dl, |cur| cur.min(dl)));
            }
            if let Some((m, _)) = current {
                h.desc.hmon = m.hmon;
            }
            if h.apply_fullscreen(self.config.interaction.hide_on_fullscreen) && h.is_fullscreen {
                entered_fullscreen = true;
            }
        }
        if let Some(dl) = earliest_exit {
            self.fullscreen_recheck_at = Some(self.fullscreen_recheck_at.map_or(dl, |cur| cur.min(dl)));
        }
        if entered_fullscreen && self.hosts.iter().all(MonitorHost::panels_closed) {
            self.gpu_trim_at.get_or_insert_with(|| Instant::now() + GPU_TRIM_DELAY);
        }
        // A newly attached display may not have a host until the deferred rebuild.
        let active = detected.contains(&true) || self.any_fullscreen();
        set_fullscreen_active(active);
        active
    }

    fn refresh_fullscreen(&mut self, display_changed: bool) {
        if !self.bar_enabled {
            self.pending_monitor_rebuild = false;
            self.pending_appbar_check = false;
            self.fullscreen_recheck_at = None;
            set_fullscreen_active(false);
            return;
        }
        let monitors = self.enabled_monitors();
        let fullscreen = self.probe_fullscreen(&monitors, display_changed);
        if display_changed || self.pending_monitor_rebuild {
            let current: Vec<_> = self.hosts.iter().map(|h| MonitorTopologyKey::from(&h.desc)).collect();
            let next: Vec<_> = monitors.iter().map(MonitorTopologyKey::from).collect();
            self.pending_monitor_rebuild = topology_changed(&current, &next);
        }
        if self.device_recovery_retry_at.is_some() {
            return;
        }
        match monitor_work(fullscreen, self.pending_monitor_rebuild, self.pending_appbar_check) {
            MonitorWork::Wait => {}
            MonitorWork::Rebuild => {
                if let Err(err) = self.rebuild_monitors() {
                    self.retry_device_recovery(err);
                }
            }
            MonitorWork::CheckAppbars => {
                self.pending_appbar_check = false;
                self.schedule_appbar_check();
            }
        }
    }

    fn flush_after_fullscreen(&mut self) {
        if self.bar_enabled && (self.pending_monitor_rebuild || self.pending_appbar_check) && !self.any_fullscreen() {
            self.refresh_fullscreen(false);
        }
    }

    fn destroy_hosts(&mut self) {
        // SHAppBarMessage must find Explorer's Shell_TrayWnd before our proxy.
        stop_tray_service();
        self.task_press = None;
        self.taskbar.drag = None;
        clear_tray_host_rects();
        for h in self.hosts.drain(..) {
            h.destroy();
        }
        clear_monitor_input_hidden();
        set_fullscreen_active(false);
    }

    fn rebuild_monitors(&mut self) -> Result<()> {
        self.pending_rebuild_at = None;
        self.destroy_hosts();
        UI_TOPOLOGY_GENERATION.fetch_add(1, Ordering::AcqRel);
        self.create_hosts()
    }

    fn create_hosts(&mut self) -> Result<()> {
        self.pending_monitor_rebuild = false;
        self.pending_appbar_check = false;
        self.appbar_check = None;
        self.sync_windows_taskbar();
        if !self.bar_enabled {
            return Ok(());
        }
        let mons = self.enabled_monitors();
        let detected = detect_fullscreen_monitors(&mons);
        for (idx, (desc, shell)) in mons.into_iter().zip(detected).enumerate() {
            let motionwm = self.motionwm.monitors.get(&desc.device_name).is_some_and(|m| m.has_fullscreen);
            let sources = FullscreenSources { shell, motionwm, shell_exit_at: None };
            let mut host = MonitorHost::create(
                idx,
                desc,
                self.hinst,
                &self.gfx,
                &self.config,
                &self.palette,
                sources.active(self.config.interaction.hide_on_fullscreen),
            )?;
            host.fullscreen_sources = sources;
            // Subscribe only on the first enabled host, where the shell shows the popup.
            if self.hosts.is_empty() {
                host.brightness_notifications = BrightnessNotifications::register(host.visual_hwnd);
            }
            self.hosts.push(host);
        }
        self.refresh_module_flags();
        self.appbar_retry_delay = APPBAR_SETTLE;
        if self.register_appbars && !self.hosts.is_empty() {
            self.ensure_appbars();
            // Fullscreen defers work-area registration, but tray capture remains
            // useful while the bar is visible and must start independently.
            if self.any_fullscreen() && !is_tray_service_active() {
                spawn_tray_service(self.bus.sender());
            }
        } else if !is_tray_service_active() {
            spawn_tray_service(self.bus.sender());
        }
        set_fullscreen_active(self.any_fullscreen());
        if self.any_fullscreen() {
            self.fullscreen_recheck_at = Some(Instant::now() + FULLSCREEN_SETTLE);
        }
        self.render_dirty(0.0)?;
        Ok(())
    }

    fn hides_windows_taskbar(&self) -> bool {
        self.bar_enabled && self.register_appbars && self.config.taskbar.hide_windows_taskbar
    }

    /// Hides or restores the Windows taskbar as set, now or once Explorer is ready.
    /// Our tray proxy must be stopped, so shell messages reach Explorer.
    fn sync_windows_taskbar(&mut self) {
        let done = if self.hides_windows_taskbar() { win_taskbar::hide() } else { win_taskbar::restore() };
        self.taskbar_retry_at = (!done).then(|| Instant::now() + TASKBAR_RETRY);
    }

    fn retry_windows_taskbar(&mut self) {
        self.taskbar_retry_at = Some(Instant::now() + TASKBAR_RETRY);
        // Asked first, so the tray icons are left alone while Explorer is away.
        if !explorer_shell_responsive() {
            return;
        }
        if stop_tray_service() {
            self.sync_windows_taskbar();
        }
        // Also after a stop that took too long: the start then waits for it to finish.
        if self.bar_enabled {
            spawn_tray_service(self.bus.sender());
        }
    }

    fn schedule_appbar_check(&mut self) {
        if self.bar_enabled && self.register_appbars && !self.pending_appbar_check {
            self.appbar_check.get_or_insert_with(|| Instant::now() + APPBAR_SETTLE);
        }
    }

    fn ensure_appbars(&mut self) {
        self.appbar_check = None;
        if !self.bar_enabled {
            self.pending_appbar_check = false;
            return;
        }
        // A successful registration can be lost while Explorer finishes signing
        // in. Read the current work areas, not the snapshot from host creation.
        let monitors = self.enabled_monitors();
        if self.any_fullscreen() || self.probe_fullscreen(&monitors, false) {
            self.pending_appbar_check = true;
            return;
        }
        self.pending_appbar_check = false;
        let hide_taskbar = self.hides_windows_taskbar() && !win_taskbar::is_hidden();
        let mut missing = self.hosts.iter_mut().filter(|h| {
            let Some(bars) = &h.appbar else { return true };
            monitors.iter().find(|m| m.hmon == h.desc.hmon)
                .is_some_and(|m| !bars.is_reserved(m.rect, m.work))
        }).peekable();
        if missing.peek().is_none() {
            self.refresh_module_flags();
            self.appbar_retry_delay = APPBAR_SETTLE;
            if !is_tray_service_active() {
                spawn_tray_service(self.bus.sender());
            }
            return;
        }

        // The logon task can run before Explorer has a taskbar. Do not let
        // our proxy become the only Shell_TrayWnd in that interval.
        if explorer_tray_ready() && stop_tray_service() {
            // At sign-in Explorer had no taskbar yet when the bar was created.
            if hide_taskbar {
                self.taskbar_retry_at = (!win_taskbar::hide()).then(|| Instant::now() + TASKBAR_RETRY);
            }
            let bar_pos = self.config.bar.bar_position();
            for h in missing {
                // Explorer may have discarded the registration itself. Remove
                // any surviving edges before issuing a fresh ABM_NEW for each.
                h.appbar = None;
                let gap = (self.config.motionwm.outer_gap_compensation_dp * h.desc.scale()).round() as i32;
                // A bar that slides away leaves the whole screen to windows.
                let primary_px = if h.auto_hides { 0 } else { (h.bar_w_px as i32 - gap).max(1) };
                let border_px = if h.bar_borderless { 0 } else { (h.border_t_px as i32 - gap).max(1) };
                match FrameAppBars::register_for_position(self.hinst, &h.desc, bar_pos, primary_px, border_px) {
                    Ok(bars) => h.appbar = Some(bars),
                    Err(err) => eprintln!("AppBar registration failed on {}: {err}", h.desc.device_name),
                }
            }
            spawn_tray_service(self.bus.sender());
        }
        // Verify even after success. Back off only while an edge is missing.
        self.appbar_check = Some(Instant::now() + self.appbar_retry_delay);
        self.appbar_retry_delay = (self.appbar_retry_delay * 2).min(Duration::from_secs(30));
    }

    fn set_bar_enabled(&mut self, enabled: bool) {
        if self.bar_enabled == enabled {
            return;
        }
        self.bar_enabled = enabled;
        self.settings_hub.bar_enabled = enabled;
        self.control_host.set_bar_enabled(enabled);
        if enabled {
            self.pending_rebuild_at = None;
            if self.config.appearance.dynamic_wallpaper {
                self.palette_generation = self.palette_generation.wrapping_add(1);
                spawn_wallpaper_palette_resolve(
                    self.config.appearance.clone(),
                    self.bus.sender(),
                    self.palette_generation,
                );
            }
            if let Err(err) = self.rebuild_monitors() {
                self.retry_device_recovery(err);
            }
            self.sync_spectrum();
        } else {
            self.pending_rebuild_at = None;
            self.pending_monitor_rebuild = false;
            self.pending_appbar_check = false;
            self.appbar_check = None;
            self.fullscreen_recheck_at = None;
            self.input_reveal_retry_at = None;
            self.input_reveal_failures = 0;
            self.device_recovery_retry_at = None;
            self.destroy_hosts();
            self.sync_windows_taskbar();
            cancel_pending_tray_start();
            mark_cached_icons_stale();
            self.sync_spectrum();
            self.gpu_trim_at = Some(Instant::now() + GPU_TRIM_DELAY);
        }
        if let Some(win) = &mut self.settings_window {
            win.mark_dirty();
        }
    }

    fn request_restart(&mut self) {
        self.restart_requested = true;
        SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    }

    fn request_exit(&mut self) {
        self.restart_requested = false;
        SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    }

    fn handle_control_command(&mut self, cmd: ShellControlCommand) {
        match cmd {
            ShellControlCommand::ToggleBar => self.set_bar_enabled(!self.bar_enabled),
            ShellControlCommand::ShowBar => self.set_bar_enabled(true),
            ShellControlCommand::HideBar => self.set_bar_enabled(false),
            ShellControlCommand::WakeIfHidden => {
                if !self.bar_enabled {
                    self.set_bar_enabled(true);
                }
            }
            ShellControlCommand::Restart => self.request_restart(),
            ShellControlCommand::Exit => self.request_exit(),
            ShellControlCommand::RefreshTray => {
                if self.bar_enabled {
                    refresh_tray_icons();
                }
            }
            ShellControlCommand::OpenSettings => self.open_settings_window(0),
        }
    }

    fn recover_graphics_device(&mut self) -> Result<()> {
        self.launcher = None;
        self.launcher_leaving = None;
        self.close_settings_window();
        // Drop all factory-bound D2D stroke styles/geometries tied to the lost GraphicsEngine.
        self.settings_cache = RenderCache::default();
        let gfx = GraphicsEngine::new()?;
        self.destroy_hosts();
        self.gfx = gfx;
        set_detected_gpu_name(self.gfx.adapter_name());
        if self.bar_enabled {
            self.create_hosts()
        } else {
            Ok(())
        }
    }

    fn retry_device_recovery(&mut self, err: windows::core::Error) {
        eprintln!("Graphics recovery failed, retrying in 500ms: {err}");
        self.device_recovery_retry_at = Some(Instant::now() + Duration::from_millis(500));
    }

    fn close_all_panels(&mut self, mon_idx: usize) {
        // A joined popup has farther to go back.
        let connects = self.hosts.get(mon_idx).is_some_and(|h| h.connects(&self.config));
        let (dash_s, popout_s) = if connects { (0.28, 0.26) } else { (0.22, 0.20) };
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            // The dashboard is already painted. Its closing slide only moves
            // the clip and surface brush. Preserve pending real invalidations.
            h.panel_dirty |= !h.dash_open;
            h.dash_open = false;
            h.dash_anim.set_target(0.0, dash_s, AnimCurve::Standard);
            h.popout_anim.set_target(0.0, popout_s, AnimCurve::Standard);
            h.right_anim.set_target(0.0, 0.20, AnimCurve::Standard);
            h.hover_close_at = None;
            h.clip_dirty = true;
        }
    }

    fn enter_dashboard_tab(&mut self, tab: u8, entered_media: bool, entered_perf: bool) {
        if entered_perf {
            services::gpu::want(true);
            let _ = self.gauge_request.try_send((true, true));
            self.last_gauge_sample = Instant::now();
        }
        if entered_media {
            self.retry_failed_lyrics();
        }
        if tab == SETTINGS_TAB {
            self.refresh_startup_state();
        }
        self.sync_lyrics();
    }

    fn open_dashboard_tab(&mut self, mon_idx: usize, tab: u8) {
        let (mut was_open, mut entered_media, mut entered_perf) = (false, false, false);
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            was_open = h.dash_open;
            entered_media = tab == 1 && (!was_open || h.dashboard.tab() != 1);
            entered_perf = tab == 2 && (!was_open || h.dashboard.tab() != 2);
            h.dashboard.select(tab);
            h.panel_dirty = true;
        }
        if was_open {
            self.enter_dashboard_tab(tab, entered_media, entered_perf);
        } else {
            self.open_dashboard(mon_idx);
        }
    }

    fn open_dashboard(&mut self, mon_idx: usize) {
        if self.hosts.get(mon_idx).is_none_or(|h| h.is_fullscreen || h.dash_open) {
            return;
        }
        if !self.hosts.iter().any(|h| h.dash_open) {
            let include_network = self.hosts.get(mon_idx).is_some_and(|h| h.dashboard.tab() == 2);
            services::gpu::want(self.hosts.get(mon_idx).is_some_and(|h| matches!(h.dashboard.tab(), 0 | 2)));
            let _ = self.gauge_request.try_send((true, include_network));
            self.last_gauge_sample = Instant::now();
        }
        static PROFILE_PREWARM: std::sync::Once = std::sync::Once::new();
        PROFILE_PREWARM.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("profile-decode".into())
                .spawn(|| {
                    let com_ok = unsafe {
                        CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED)
                    }
                    .is_ok();
                    let _ = render::draw::profile_pixels();
                    if com_ok {
                        unsafe { windows::Win32::System::Com::CoUninitialize() };
                    }
                });
        });
        let init_ram_pct = if self.gauges.ram_total_gb > 0.1 {
            (self.gauges.ram_used_gb / self.gauges.ram_total_gb * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let init_cpu = self.gauges.cpu_pct;
        let init_disk = self.gauges.disk_used_pct;
        let init_gpu = self.gauges.gpu_pct.unwrap_or(0.0);
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            h.cpu_anim.set_target(init_cpu, 0.25, AnimCurve::StandardDecel);
            h.ram_anim.set_target(init_ram_pct, 0.25, AnimCurve::StandardDecel);
            h.disk_anim.set_target(init_disk, 0.25, AnimCurve::StandardDecel);
            h.gpu_anim.set_target(init_gpu, 0.25, AnimCurve::StandardDecel);
            h.clear_inactive_panels(true, false, false);
            if h.bar_pos.is_horizontal() { h.set_bar_hidden(false); }
            h.dash_open = true;
            h.playback = PlaybackMotion::new(self.media.playing);
            h.render_cache.prewarm_media();
            h.dash_grace_until = Some(Instant::now() + Duration::from_millis(1200));
            h.dash_by_key = false;
            h.dash_anim.set_target(1.0, AnimCurve::ExpressiveDefaultSpatial.default_duration_s(), AnimCurve::ExpressiveDefaultSpatial);
        }
        if self.hosts.get(mon_idx).is_some_and(|h| h.dashboard.tab() == 1) {
            self.retry_failed_lyrics();
        }
        if self.hosts.get(mon_idx).is_some_and(|h| h.dashboard.tab() == SETTINGS_TAB) {
            self.refresh_startup_state();
        }
        self.sync_lyrics();
    }

    fn open_popout(&mut self, mon_idx: usize, kind: PopoutKind, center_y: f32) {
        let cx = self.hosts.get(mon_idx).map_or(0.0, |h| h.desc.width() as f32 * 0.5);
        self.open_popout_at(mon_idx, kind, cx, center_y);
    }

    fn open_popout_at(&mut self, mon_idx: usize, kind: PopoutKind, center_x: f32, center_y: f32) {
        if kind == PopoutKind::None || self.hosts.get(mon_idx).is_none_or(|h| h.is_fullscreen) {
            return;
        }
        let content = self.popout_content();
        let switch = self.switch_target(kind, RightPanelMode::None);
        let cfg = &self.config;
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            if h.right_anim.to > 0.5 && matches!(h.right_mode, RightPanelMode::Session | RightPanelMode::Notifications) {
                return;
            }
            if h.popout_kind == kind && h.popout_anim.to > 0.5 {
                h.hover_close_at = None;
                return;
            }
            let was_open = h.popout_anim.value > 0.005 && h.popout_kind != PopoutKind::None;
            if kind == PopoutKind::ActiveWindow {
                h.preview_aspect = self.motionwm.focused_window.as_ref().map(|window| {
                    let mut bounds = RECT::default();
                    let hwnd = HWND(window.handle as *mut _);
                    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut bounds) }.is_ok()
                        && bounds.right > bounds.left && bounds.bottom > bounds.top {
                        (bounds.right - bounds.left) as f32 / (bounds.bottom - bounds.top) as f32
                    } else { 16. / 9. }
                });
            }
            if kind == PopoutKind::Notifications {
                h.layout_notifications(&self.notifications, cfg);
            }
            if kind == PopoutKind::Calendar { h.cal_month_offset = 0; }
            let (tw, th) = h.popout_target_dims_px(kind, cfg, content);
            let (tx, ty) = h.popout_final_origin(center_x, center_y, tw, th, cfg);
            h.switch_anim.snap(switch);
            h.set_bar_hidden(false);
            h.clear_inactive_panels(false, true, false);
            // Let the incoming labels emerge as the shell reaches the new anchor.
            if was_open && kind != h.popout_kind {
                h.popout_content.snap(0.);
                h.popout_content.set_target(1., 0.21, AnimCurve::Standard);
            } else {
                h.popout_content.snap(1.);
            }
            h.popout_kind = kind;
            h.popout_center_x = center_x;
            h.popout_center_y = center_y;
            h.popout_opened_at = Instant::now();
            h.hovered_tray_idx = None;
            if was_open {
                // Liquid-glass morph directly from the previous popout's X/Y/W/H!
                h.popout_x_anim.set_target(tx, 0.30, AnimCurve::ExpressiveDefaultSpatial);
                h.popout_y_anim.set_target(ty, 0.30, AnimCurve::ExpressiveDefaultSpatial);
                h.popout_w_anim.set_target(tw, 0.30, AnimCurve::ExpressiveDefaultSpatial);
                h.popout_h_anim.set_target(th, 0.30, AnimCurve::ExpressiveDefaultSpatial);
            } else {
                h.popout_x_anim.snap(tx);
                h.popout_y_anim.snap(ty);
                h.popout_w_anim.snap(tw);
                h.popout_h_anim.snap(th);
            }
            h.popout_anim.set_target(1.0, if h.connects(cfg) { 0.42 } else { 0.32 }, AnimCurve::ExpressiveDefaultSpatial);
        }
        if kind == PopoutKind::ActiveWindow
            && let Some(hwnd) = self.motionwm.focused_window.as_ref().map(|w| w.handle)
        {
            self.request_window_preview(hwnd);
        }
        match kind {
            // The mode may have been changed in Windows Settings since the last read.
            PopoutKind::Battery => self.handle_shell_event(ShellEvent::BatteryUpdated(read_battery_state())),
            PopoutKind::KeyboardLayout => self.keyboard_ctl.refresh_now(),
            PopoutKind::Network if self.wifi_radio.is_some() => self.devices_ctl.refresh_wifi(),
            PopoutKind::Bluetooth => self.devices_ctl.refresh_bluetooth(),
            _ => {}
        }
    }

    /// What decides the height of a popout right now.
    fn popout_content(&self) -> PopoutContent {
        PopoutContent {
            tray_icons: self.tray_icons.len(),
            preview_aspect: None,
            audio_outputs: self.audio.outputs.len(),
            audio_apps: audio_app_rows(&self.audio),
            wifi_switch: self.wifi_radio.is_some(),
            wifi_rows: wifi_rows(&self.wifi_networks, self.wifi_radio),
            bluetooth_rows: bluetooth_rows(&self.bluetooth_devices, self.bluetooth.powered),
            keyboard_layouts: self.keyboard_layout.layouts.len(),
            notification_height: 0.0,
            task_rows: self.taskbar.popout_rows(),
            task_preview: self.taskbar.popout_preview().is_some(),
            task_actions: matches!(self.taskbar.popout, Some(TaskPopout::App(_))),
        }
    }

    /// Where the knob of a panel's switch belongs: 0 is off, 1 is on.
    fn switch_target(&self, popout: PopoutKind, right: RightPanelMode) -> f32 {
        let on = match (right, popout) {
            (RightPanelMode::Session, _) => self.keep_awake,
            (_, PopoutKind::Network) => self.wifi_radio == Some(true),
            (_, PopoutKind::Bluetooth) => self.bluetooth.powered,
            _ => false,
        };
        f32::from(u8::from(on))
    }

    /// Coalesces rapid hover/click preview requests onto at most one worker thread.
    fn request_window_preview(&self, hwnd: u64) {
        if hwnd == 0 {
            return;
        }
        self.preview_pending_hwnd.store(hwnd, Ordering::Release);
        if self.preview_worker_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = Arc::clone(&self.preview_pending_hwnd);
        let running = Arc::clone(&self.preview_worker_running);
        let tx = self.bus.sender();
        let spawned = std::thread::Builder::new()
            .name("win-preview".into())
            .spawn(move || loop {
                let hwnd = pending.swap(0, Ordering::AcqRel);
                if hwnd != 0
                    && let Some(prev) = capture_window_preview(hwnd, 1000, 740)
                    && pending.load(Ordering::Acquire) == 0
                {
                    tx.send(ShellEvent::WindowPreviewReady(prev));
                }
                if pending.load(Ordering::Acquire) == 0 {
                    running.store(false, Ordering::Release);
                    if pending.load(Ordering::Acquire) == 0 || running.swap(true, Ordering::AcqRel) {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            self.preview_worker_running.store(false, Ordering::Release);
        }
    }

    fn toggle_popout(&mut self, mon_idx: usize, kind: PopoutKind, anchor_x: f32, anchor_y: f32) {
        let close = self.hosts.get(mon_idx).is_some_and(|h| {
            h.popout_anim.to > 0.5 && h.popout_kind == kind && h.popout_opened_at.elapsed().as_millis() > 450
        });
        let already_open = self.hosts.get(mon_idx).is_some_and(|h| h.popout_anim.to > 0.5 && h.popout_kind == kind);
        if close {
            self.close_all_panels(mon_idx);
        } else if !already_open {
            self.open_popout_at(mon_idx, kind, anchor_x, anchor_y);
        }
    }

    /// Slides visible switches to the state they now represent.
    fn move_switches(&mut self) {
        let (keep_awake, wifi_on, bt_on) = (self.keep_awake, self.wifi_radio == Some(true), self.bluetooth.powered);
        for h in &mut self.hosts {
            if h.right_mode == RightPanelMode::Session
                || matches!(h.popout_kind, PopoutKind::Network | PopoutKind::Bluetooth)
            {
                let on = match (h.right_mode, h.popout_kind) {
                    (RightPanelMode::Session, _) => keep_awake,
                    (_, PopoutKind::Network) => wifi_on,
                    (_, PopoutKind::Bluetooth) => bt_on,
                    _ => false,
                };
                h.switch_anim.set_target(f32::from(u8::from(on)), 0.18, AnimCurve::Standard);
                h.panel_dirty = true;
            }
            // Its quick toggles show the same states.
            h.panel_dirty |= h.right_mode == RightPanelMode::Notifications;
        }
    }

    fn popout_open(&self, kind: PopoutKind) -> bool {
        self.hosts.iter().any(|h| h.popout_kind == kind && h.popout_anim.to > 0.5)
    }

    /// Applies a new config in place. Only layout changes rebuild the windows,
    /// which closes the panels and makes the window manager tile again.
    fn apply_config(&mut self, next: ShellConfig) {
        self.apply_config_inner(next, false);
    }

    fn apply_config_inner(&mut self, next: ShellConfig, defer_rebuild: bool) {
        if next == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, next);
        if old.taskbar != self.config.taskbar {
            self.rebuild_tasks();
        }
        if old.taskbar.this_monitor_only != self.config.taskbar.this_monitor_only {
            // An open popup, and its "Close all", would keep to the windows it was opened for.
            self.close_task_popups();
        }
        if old.media.preferred_players != self.config.media.preferred_players {
            self.media_ctl.set_preferred_players(self.config.media.preferred_players.clone());
        }
        let (before, after) = (&old.appearance, &self.config.appearance);
        if before.theme != after.theme
            || before.dynamic_wallpaper != after.dynamic_wallpaper
            || before.pinned_seed != after.pinned_seed
        {
            self.palette_generation = self.palette_generation.wrapping_add(1);
            if after.dynamic_wallpaper {
                spawn_wallpaper_palette_resolve(after.clone(), self.bus.sender(), self.palette_generation);
            } else {
                (self.palette, self.wall_luminance) = resolve_palette(after);
            }
        }
        self.sync_win_key();
        if old.hotkeys != self.config.hotkeys {
            self.control_host.update_hotkeys(&self.config.hotkeys);
        }
        if old.needs_rebuild(&self.config) {
            self.sync_lyrics();
            if self.bar_enabled {
                if defer_rebuild {
                    self.pending_rebuild_at = Some(Instant::now() + Duration::from_millis(150));
                } else if let Err(err) = self.rebuild_monitors() {
                    self.retry_device_recovery(err);
                }
            }
            if let Some(win) = &mut self.settings_window {
                let tint = self.palette.surface.with_alpha(self.config.appearance.surface_opacity);
                let _ = win.set_appearance(&self.gfx, tint, self.config.appearance.blur_sigma_dp);
                win.mark_dirty();
            }
            return;
        }
        let tint = self.palette.surface.with_alpha(self.config.appearance.surface_opacity);
        let blur = self.config.appearance.blur_sigma_dp;
        if let Some(win) = &mut self.settings_window {
            let _ = win.set_appearance(&self.gfx, tint, blur);
            win.mark_dirty();
        }
        let hide = self.config.interaction.hide_on_fullscreen;
        let mut entered_fullscreen = false;
        for h in &mut self.hosts {
            let _ = h.tree.set_tint(tint);
            if blur != old.appearance.blur_sigma_dp {
                if let Err(err) = h.tree.set_blur(&self.gfx, blur * h.desc.scale()) {
                    eprintln!("Could not change the blur: {err}");
                }
                h.clip_dirty = true;
            }
            if h.apply_fullscreen(hide) && h.is_fullscreen {
                entered_fullscreen = true;
            }
            h.bar_dirty = true;
            h.panel_dirty = true;
        }
        if entered_fullscreen && self.hosts.iter().all(MonitorHost::panels_closed) {
            self.gpu_trim_at.get_or_insert_with(|| Instant::now() + GPU_TRIM_DELAY);
        }
        if !hide {
            self.flush_after_fullscreen();
        }
        if old.bar.popup_place() != self.config.bar.popup_place() || old.bar.popups_connect() != self.config.bar.popups_connect() {
            // Otherwise an open popup stays behind while its clickable area moves.
            let open: Vec<_> = self.hosts.iter().map(|h| h.popout_kind).filter(|kind| *kind != PopoutKind::None).collect();
            for kind in open { self.refit_popout(kind); }
        }
        self.refresh_module_flags();
        self.sync_lyrics();
    }

    fn flash_settings_saved(&mut self) {
        self.settings_hub.saved_flash = 1.0;
        self.settings_saved_flash_at = Some(Instant::now() + Duration::from_millis(1600));
        if let Some(win) = &mut self.settings_window {
            win.mark_dirty();
        }
    }

    fn clear_settings_saved_flash(&mut self) {
        let changed = self.settings_saved_flash_at.take().is_some()
            || self.settings_hub.saved_flash != 0.0;
        self.settings_hub.saved_flash = 0.0;
        if changed && let Some(win) = &mut self.settings_window {
            win.mark_dirty();
        }
    }

    /// Applies a change from the Settings page at once and saves it shortly after.
    fn change_setting(&mut self, setting: Setting, defer_rebuild: bool) {
        let mut changes = vec![setting];
        // Picking a fixed palette means no longer following the wallpaper.
        if matches!(setting, Setting::Theme(_)) && self.config.appearance.dynamic_wallpaper {
            changes.push(Setting::WallpaperColors(false));
        }
        let mut next = self.config.clone();
        for change in &changes {
            change.apply_fields(&mut next);
        }
        if next == self.config {
            return;
        }
        self.unsaved.extend(changes);
        self.save_retries = 0;
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        self.clear_settings_saved_flash();
        self.apply_config_inner(next, defer_rebuild);
    }

    fn save_settings(&mut self) {
        self.save_at = None;
        if self.unsaved.is_empty() && !self.reset_pending && !self.pins_unsaved {
            return;
        }
        let mut fields = Vec::new();
        if self.pins_unsaved {
            fields.extend([("taskbar", "pinned"), ("taskbar", "order")]);
        }
        if self.reset_pending {
            fields.extend_from_slice(caelestia_core::settings::reset_defaults_fields());
        }
        let mut scratch = self.config.clone();
        for setting in &self.unsaved {
            for field in setting.apply_fields(&mut scratch) {
                if !fields.contains(&field) {
                    fields.push(field);
                }
            }
        }
        if fields.is_empty() {
            self.unsaved.clear();
            self.reset_pending = false;
            self.save_retries = 0;
            return;
        }
        match save_fields(&self.config, &fields) {
            Ok(rev) => {
                self.unsaved.clear();
                self.pins_unsaved = false;
                self.reset_pending = false;
                self.save_retries = 0;
                self.saved_config_rev = rev;
                self.flash_settings_saved();
            }
            Err(err) => {
                eprintln!("Could not save the settings: {err}");
                self.clear_settings_saved_flash();
                // Keep pending edits/reset for later retries, external fixes, or shutdown.
                if self.save_retries < 3 {
                    let delay_ms = 1000u64 << self.save_retries;
                    self.save_retries += 1;
                    self.save_at = Some(Instant::now() + Duration::from_millis(delay_ms));
                }
            }
        }
    }

    /// Lets the launcher play its way out. The window is dropped by `check_timers`.
    fn close_launcher(&mut self, give_focus_back: bool) {
        let Some(mut win) = self.launcher.take() else { return };
        match win.leave(&self.gfx, give_focus_back).and_then(|time| self.gfx.commit().map(|()| time)) {
            Ok(time) => self.launcher_leaving = Some((win, Instant::now() + time)),
            Err(err) => eprintln!("Could not animate the launcher: {err}"),
        }
    }

    /// Opens the launcher of the settings, and the built-in one if they name none.
    fn open_search(&mut self, mon_idx: usize, origin: Option<(f32, f32)>) {
        let launcher = &self.config.launcher;
        if !launcher.is_builtin() && !launcher.external_command.is_empty() {
            self.trigger_action_on(mon_idx, "launcher");
        } else {
            self.toggle_launcher(mon_idx, origin);
        }
    }

    /// Opens or closes the launcher. `origin` is the button it comes from, on the screen.
    fn toggle_launcher(&mut self, mon_idx: usize, origin: Option<(f32, f32)>) {
        match &self.launcher {
            Some(win) if win.is_waiting() => self.show_waiting_launcher(),
            Some(_) => self.close_launcher(true),
            None => self.open_launcher(mon_idx, origin, false),
        }
    }

    /// Something was typed while the dashboard is open: search instead.
    fn show_waiting_launcher(&mut self) {
        self.close_dashboards();
        if let Some(win) = &mut self.launcher { win.appear(); }
        services::app_list::load(self.bus.sender());
    }

    fn close_dashboards(&mut self) {
        for i in 0..self.hosts.len() {
            if self.hosts[i].dash_open { self.close_all_panels(i); }
        }
    }

    fn open_launcher(&mut self, mon_idx: usize, origin: Option<(f32, f32)>, waiting: bool) {
        self.launcher_leaving = None;
        // Where the pointer is, as the key says nothing about the monitor.
        let mut pt = POINT::default();
        let monitors = enumerate_monitors();
        let under = unsafe { GetCursorPos(&mut pt) }.is_ok().then(|| monitors.iter().find(|m| {
            pt.x >= m.rect.left && pt.x < m.rect.right && pt.y >= m.rect.top && pt.y < m.rect.bottom
        })).flatten();
        let Some(mon) = under.or_else(|| self.hosts.get(mon_idx).map(|h| &h.desc)).or(monitors.first()).cloned() else { return };
        let tint = self.palette.surface.with_alpha(self.config.appearance.surface_opacity);
        match LauncherWindow::open(self.hinst, &self.gfx, &mon, &self.palette, tint, self.config.appearance.blur_sigma_dp, origin, waiting, true) {
            Ok(win) => self.launcher = Some(win),
            Err(err) => {
                eprintln!("Could not open the launcher: {err}");
                return;
            }
        }
        self.launcher_state = LauncherState::default();
        self.launcher_state.refresh(self.launcher_apps.as_deref().unwrap_or_default());
        // Show the last list at once and look for new apps behind it. One that only
        // waits for typing may never show, and looks when it does.
        if !waiting || self.launcher_apps.is_none() {
            services::app_list::load(self.bus.sender());
        }
        self.launcher_changed();
    }

    /// Redraws the launcher and asks for the icons it shows now.
    fn launcher_changed(&mut self) {
        for (_, row) in (0..ROW_SLOTS).filter_map(|slot| self.launcher_state.slot(slot)) {
            if let LauncherRow::App(app) = row
                && !self.task_icons.contains_key(&app.path)
            {
                self.task_icons.insert(app.path.clone(), None);
                let _ = self.task_icon_request.send(app.path.clone());
            }
        }
        if let Some(win) = &mut self.launcher { win.mark_dirty(); }
    }

    fn handle_launcher_input(&mut self) {
        let Some(events) = self.launcher.as_ref().map(LauncherWindow::take_events) else { return };
        // Rows are numbered as last drawn, so they say nothing after an edit.
        let mut changed = false;
        for event in events {
            if changed && matches!(event, LauncherInput::Point(_) | LauncherInput::Click(_)) {
                continue;
            }
            if self.launcher.as_ref().is_some_and(LauncherWindow::is_waiting) {
                match event {
                    LauncherInput::Char(c) if !c.is_whitespace() => self.show_waiting_launcher(),
                    LauncherInput::Close => {
                        self.close_dashboards();
                        self.close_launcher(true);
                        return;
                    }
                    // Enter and the like would act on a list nobody sees.
                    _ => continue,
                }
            }
            let state = &mut self.launcher_state;
            let edited = match event {
                LauncherInput::Char(c) => state.type_char(c),
                LauncherInput::Erase => state.erase_char(),
                LauncherInput::EraseWord => state.erase_word(),
                LauncherInput::Clear => !std::mem::take(&mut state.query).is_empty(),
                LauncherInput::Step(by) => { state.step(by); false }
                LauncherInput::Point(index) => { state.selected = index; false }
                LauncherInput::Click(index) => { state.selected = index; self.launch_selected(); return; }
                LauncherInput::Accept => { self.launch_selected(); return; }
                LauncherInput::Close => { self.close_launcher(true); return; }
            };
            if edited {
                changed = true;
                self.launcher_state.refresh(self.launcher_apps.as_deref().unwrap_or_default());
            }
        }
        self.launcher_changed();
    }

    fn launch_selected(&mut self) {
        let Some(row) = self.launcher_state.rows.get(self.launcher_state.selected).cloned() else { return };
        // Keeps the focus, so Windows lets the new app come to the front.
        self.close_launcher(false);
        match row {
            LauncherRow::App(app) => {
                services::tasks::launch(&app.path);
                services::app_list::remember_launch(&app.path);
                if let Some(known) = self.launcher_apps.iter_mut().flatten().find(|a| a.path == app.path) { known.launch_count += 1; }
            }
            LauncherRow::Run(command) => services::tasks::run_command(&command),
        }
    }

    fn startup_method(&self) -> services::startup::StartupMethod {
        if self.settings_hub.fast_startup {
            services::startup::StartupMethod::TaskScheduler
        } else {
            services::startup::StartupMethod::RunKey
        }
    }

    fn refresh_startup_state(&mut self) {
        match services::startup::status() {
            Ok(st) => {
                self.startup_enabled = st.is_enabled();
                if st.method().is_some() {
                    self.settings_hub.fast_startup = st.is_fast();
                }
            }
            Err(err) => {
                eprintln!("Warning: could not query Windows startup status: {err}");
            }
        }
    }

    fn open_settings_window(&mut self, mon_idx: usize) {
        self.refresh_startup_state();
        let _ = self.gauge_request.try_send((false, false));
        if let Some(win) = &mut self.settings_window {
            win.focus();
            win.mark_dirty();
            return;
        }
        let host_mon = self.hosts.get(mon_idx).or_else(|| self.hosts.first()).map(|h| h.desc.clone());
        let Some(mon) = pick_settings_monitor(host_mon, || enumerate_monitors()) else {
            return;
        };
        self.close_all_panels(mon_idx);
        let tint = self.palette.surface.with_alpha(self.config.appearance.surface_opacity);
        let blur = self.config.appearance.blur_sigma_dp;
        match SettingsWindow::open(self.hinst, &self.gfx, &mon, tint, blur, || {
            push_ui(UiMsg::SettingsWake);
        }) {
            Ok(win) => {
                self.settings_hub.scroll_px = 0.0;
                self.settings_hub.hovered = None;
                self.settings_hub.saved_flash = 0.0;
                self.settings_saved_flash_at = None;
                self.settings_window = Some(win);
            }
            Err(err) => eprintln!("Failed to open standalone Settings window: {err}"),
        }
    }

    fn close_settings_window(&mut self) {
        if self.settings_window.is_some() {
            self.save_settings();
            self.settings_window = None;
            self.settings_hub.hovered = None;
            self.settings_saved_flash_at = None;
            self.settings_cache.trim_idle();
            self.sync_spectrum();
        }
    }

    fn reset_bar_defaults(&mut self) {
        let mut next = self.config.clone();
        let defaults = ShellConfig::default();
        let profile_name = self.config.appearance.profile_name.clone();
        next.bar = defaults.bar;
        next.appearance = defaults.appearance;
        next.appearance.profile_name = profile_name;
        next.interaction = defaults.interaction;
        // Pinned apps and their order are the user's own, not a look.
        next.taskbar = TaskbarConfig {
            pinned: std::mem::take(&mut next.taskbar.pinned),
            order: std::mem::take(&mut next.taskbar.order),
            ..defaults.taskbar
        };
        next.media.lyrics = defaults.media.lyrics;
        self.apply_config(next);
        self.unsaved.clear();
        self.reset_pending = true;
        self.save_retries = 0;
        self.clear_settings_saved_flash();
        self.save_settings();
        if let Some(win) = &mut self.settings_window {
            win.mark_dirty();
        }
    }

    fn process_settings_window_events(&mut self) {
        let events = match self.settings_window.as_mut() {
            Some(win) => win.drain_events(),
            None => return,
        };
        for ev in events {
            match ev {
                SettingsWindowEvent::Action(action) => match action {
                    PanelClickAction::SettingsNav(sec) => {
                        if self.settings_hub.section != sec {
                            self.settings_hub.section = sec;
                            self.settings_hub.scroll_px = 0.0;
                            self.settings_hub.hovered = None;
                            if let Some(win) = &mut self.settings_window {
                                win.set_scroll_px(0.0);
                                win.clear_hover();
                                win.mark_dirty();
                            }
                            if sec == 6 {
                                let _ = self.gauge_request.try_send((false, false));
                            }
                            self.sync_spectrum();
                        }
                    }
                    PanelClickAction::CloseSettings => {
                        self.close_settings_window();
                        return;
                    }
                    PanelClickAction::Setting(setting) => {
                        self.change_setting(setting, false);
                    }
                    PanelClickAction::ToggleStartup => {
                        let target = !self.startup_enabled;
                        match services::startup::set_enabled(target, self.startup_method()) {
                            Ok(enabled) => {
                                self.startup_enabled = enabled;
                                if self.unsaved.is_empty() && !self.reset_pending {
                                    self.flash_settings_saved();
                                } else if let Some(win) = &mut self.settings_window {
                                    win.mark_dirty();
                                }
                            }
                            Err(err) => {
                                eprintln!("Could not update Windows startup: {err}");
                                self.refresh_startup_state();
                                if let Some(win) = &mut self.settings_window {
                                    win.mark_dirty();
                                }
                            }
                        }
                    }
                    PanelClickAction::ToggleFastStartup => {
                        let target_fast = !self.settings_hub.fast_startup;
                        let target_method = if target_fast {
                            services::startup::StartupMethod::TaskScheduler
                        } else {
                            services::startup::StartupMethod::RunKey
                        };
                        if self.startup_enabled {
                            match services::startup::enable_current_exe(target_method) {
                                Ok(_) => {
                                    self.settings_hub.fast_startup = target_fast;
                                    if self.unsaved.is_empty() && !self.reset_pending {
                                        self.flash_settings_saved();
                                    } else if let Some(win) = &mut self.settings_window {
                                        win.mark_dirty();
                                    }
                                }
                                Err(err) => {
                                    eprintln!("Could not switch Windows startup mode: {err}");
                                    self.refresh_startup_state();
                                    if let Some(win) = &mut self.settings_window {
                                        win.mark_dirty();
                                    }
                                }
                            }
                        } else {
                            self.settings_hub.fast_startup = target_fast;
                            if let Some(win) = &mut self.settings_window {
                                win.mark_dirty();
                            }
                        }
                    }
                    PanelClickAction::EditConfig => {
                        self.save_settings();
                        let _ = std::process::Command::new("notepad.exe").arg(config_file_path()).spawn();
                    }
                    PanelClickAction::ImportPins => self.import_windows_pins(),
                    PanelClickAction::ResetDefaults => {
                        self.reset_bar_defaults();
                    }
                    PanelClickAction::OpenExternalUrl(url) => {
                        open_windows_settings(url);
                    }
                    PanelClickAction::OpenSettings(uri) => {
                        open_windows_settings(uri);
                    }
                    PanelClickAction::ToggleBar => {
                        self.set_bar_enabled(!self.bar_enabled);
                    }
                    PanelClickAction::RefreshTray => {
                        if self.bar_enabled {
                            refresh_tray_icons();
                        }
                    }
                    PanelClickAction::RestartShell => {
                        self.request_restart();
                        return;
                    }
                    PanelClickAction::ExitShell => {
                        self.request_exit();
                        return;
                    }
                    _ => {}
                },
                SettingsWindowEvent::SliderDrag { slider, fraction } => {
                    self.change_setting(slider.at(fraction), true);
                }
                SettingsWindowEvent::Scroll(delta) => {
                    if let Some(win) = &mut self.settings_window {
                        let next = apply_wheel_scroll(
                            self.settings_hub.scroll_px,
                            self.settings_hub.max_scroll_px,
                            delta,
                            win.scale(),
                        );
                        self.settings_hub.scroll_px = next;
                        self.settings_hub.hovered = None;
                        win.set_scroll_px(next);
                        win.clear_hover();
                        win.mark_dirty();
                    }
                }
                SettingsWindowEvent::Hover(idx) => {
                    if self.settings_hub.hovered != idx {
                        self.settings_hub.hovered = idx;
                        if let Some(win) = &mut self.settings_window {
                            win.mark_dirty();
                        }
                    }
                }
                SettingsWindowEvent::DpiChanged { width_px, height_px, raw_scale } => {
                    self.settings_hub.hovered = None;
                    if let Some(win) = &mut self.settings_window {
                        let prev_scale = win.scale();
                        if let Err(err) = win.handle_dpi_changed(&self.gfx, width_px, height_px, raw_scale) {
                            eprintln!("Settings DPI resize failed: {err}");
                        } else {
                            let next_scale = win.scale();
                            if prev_scale > 0.0 && (next_scale - prev_scale).abs() > 1e-4 {
                                let scaled = self.settings_hub.scroll_px * (next_scale / prev_scale);
                                self.settings_hub.scroll_px = scaled;
                                win.set_scroll_px(scaled);
                            }
                        }
                    }
                }
                SettingsWindowEvent::Closed => {
                    self.close_settings_window();
                    return;
                }
                SettingsWindowEvent::RedrawNeeded => {}
            }
        }
    }

    /// Clears a previously failed lyrics request so re-entering Media can retry it.
    fn retry_failed_lyrics(&mut self) {
        if self.lyrics_failed.is_some() && self.lyrics_requested == self.lyrics_failed {
            self.lyrics_requested = None;
            self.lyrics_failed = None;
        }
    }

    /// Asks for the current track's lyrics, but only once the Media page shows.
    fn sync_lyrics(&mut self) {
        self.lyrics_ctl.set_enabled(self.config.media.lyrics);
        if !self.config.media.lyrics {
            self.lyrics_requested = None;
            self.lyrics_failed = None;
            self.lyrics = None;
            return;
        }
        if !self.media.active
            || self.media.title.is_empty()
            || !self.hosts.iter().any(|h| h.dash_open && h.dashboard.tab() == 1)
        {
            return;
        }
        let duration = self.media.timeline.as_ref().map_or(0., |timeline| timeline.duration);
        let key = TrackKey { title: self.media.title.clone(), artist: self.media.artist.clone() };
        let req_key = LyricsRequestKey {
            track: key.clone(),
            album: self.media.album.clone(),
            duration_secs: services::lyrics::normalize_duration_secs(duration),
        };
        if self.lyrics_requested.as_ref() == Some(&req_key) {
            return;
        }
        self.lyrics_requested = Some(req_key);
        self.lyrics_failed = None;
        self.lyrics_ctl.request(key, self.media.album.clone(), duration);
    }

    /// Picks up the latest visualizer levels for this frame.
    fn read_spectrum(&mut self) {
        let mut bands = [0.; SPECTRUM_BANDS];
        self.spectrum_bands.clear();
        if self.spectrum.read(&mut bands) {
            self.spectrum_bands.extend_from_slice(&bands);
        }
    }

    /// Returns true if any non-fullscreen bar currently displays the `media` module while playing.
    fn bar_media_live(&self) -> bool {
        self.media.active
            && self.media.playing
            && self.hosts.iter().any(|h| !h.is_fullscreen && h.mod_flags.has_media())
    }

    /// Returns true if any non-fullscreen bar has the standalone system-audio `visualizer` module.
    fn bar_has_standalone_viz(&self) -> bool {
        self.hosts.iter().any(|h| !h.is_fullscreen && h.mod_flags.has_visualizer())
    }

    /// Returns true while Settings Hub is open on the Visualizer page (live preview active).
    fn settings_viz_live(&self) -> bool {
        self.settings_window.is_some() && self.settings_hub.section == 2
    }

    /// Returns true while Settings Hub is open on the Workspaces page (live Animation Feel preview).
    fn settings_ws_preview_live(&self) -> bool {
        self.settings_window.is_some() && self.settings_hub.section == 1
    }

    fn spectrum_needed(&self) -> bool {
        let dash_media = self.media.playing
            && self
                .hosts
                .iter()
                .any(|h| h.dash_open && !h.is_fullscreen && h.dashboard.tab() == 1);
        let standalone_live = self.bar_has_standalone_viz() && !self.audio.muted && self.audio.volume > 0.0;
        self.bar_media_live() || standalone_live || self.settings_viz_live() || dash_media
    }

    /// Audio is captured while the Media dashboard tab, bar `media` EQ, standalone `visualizer`,
    /// or Settings Hub Visualizer preview is active. Zero capture when all are inactive/fullscreen.
    fn sync_spectrum(&self) {
        self.spectrum.set_active(self.spectrum_needed());
    }

    fn apply_device_update(&mut self, update: DeviceUpdate) {
        match update {
            DeviceUpdate::Wifi(list) => {
                if self.wifi_networks != list {
                    self.wifi_networks = list;
                    self.refit_popout(PopoutKind::Network);
                }
            }
            DeviceUpdate::Bluetooth(devices) => {
                if self.bluetooth_devices != devices {
                    self.bluetooth_devices = devices;
                    self.refit_popout(PopoutKind::Bluetooth);
                }
            }
            DeviceUpdate::ConnectFailed(message) => self.show_toast(NotificationItem {
                id: u32::MAX,
                app_name: "Caelestia".into(),
                title: "Couldn't connect".into(),
                body: message,
                time_label: "now".into(),
                icon: None,
            }),
        }
    }

    /// Shows a short message of our own where notification toasts appear.
    fn show_toast(&mut self, item: NotificationItem) {
        // On the monitor whose popup asked, closing that popup to make room.
        let index = self.hosts.iter().position(|h| h.popout_anim.to > 0.5).unwrap_or(0);
        let Some(h) = self.hosts.get_mut(index) else { return };
        if h.is_fullscreen || matches!(h.right_mode, RightPanelMode::Notifications | RightPanelMode::Session) {
            return;
        }
        h.popout_anim.set_target(0., 0.20, AnimCurve::Standard);
        h.hover_close_at = None;
        h.active_toast = Some(item);
        self.open_right_panel(index, RightPanelMode::Toast);
    }

    /// Resizes an open popout whose content grew or shrank.
    fn refit_popout(&mut self, kind: PopoutKind) {
        let content = self.popout_content();
        for h in &mut self.hosts {
            if h.popout_kind != kind {
                continue;
            }
            let (width, height) = h.popout_target_dims_px(kind, &self.config, content);
            let (left, top) = h.popout_final_origin(h.popout_center_x, h.popout_center_y, width, height, &self.config);
            h.popout_x_anim.set_target(left, 0.25, AnimCurve::Standard);
            h.popout_y_anim.set_target(top, 0.25, AnimCurve::Standard);
            h.popout_w_anim.set_target(width, 0.25, AnimCurve::Standard);
            h.popout_h_anim.set_target(height, 0.25, AnimCurve::Standard);
            h.panel_dirty = true;
            h.clip_dirty = true;
        }
    }

    fn apply_keep_awake(&mut self, on: bool) {
        if !set_keep_awake(on) {
            return;
        }
        self.keep_awake = on;
        for h in &mut self.hosts {
            h.bar_dirty = true;
        }
        self.move_switches();
    }

    /// Jumps within the current track, showing the new position at once.
    fn seek_media(&mut self, fraction: f32) {
        let Some(timeline) = &mut self.media.timeline else { return };
        timeline.position = f64::from(fraction) * timeline.duration;
        timeline.sampled_at = Instant::now();
        self.media_ctl.seek(fraction);
        for h in &mut self.hosts {
            h.panel_dirty |= h.dash_open;
        }
    }

    fn open_right_panel(&mut self, mon_idx: usize, mode: RightPanelMode) {
        let switch = self.switch_target(PopoutKind::None, mode);
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            if h.is_fullscreen {
                return;
            }
            // OS feedback must never replace the surface the user is interacting with.
            if matches!(mode, RightPanelMode::Osd(_) | RightPanelMode::Toast)
                && (h.dash_open || h.popout_anim.to > 0.5 ||
                    (matches!(h.right_mode, RightPanelMode::Session | RightPanelMode::Notifications)
                        && h.right_anim.to > 0.5)) {
                return;
            }
            h.clear_inactive_panels(false, false, true);
            h.right_mode = mode;
            h.switch_anim.snap(switch);
            h.expanded_apps.clear();
            h.first_notification = 0;
            if mode == RightPanelMode::Notifications {
                h.layout_notifications(&self.notifications, &self.config);
            }
            h.right_anim.set_target(1.0, 0.38, AnimCurve::ExpressiveDefaultSpatial);
            h.osd_close_at = match mode {
                RightPanelMode::Osd(_) => Some(Instant::now() + Duration::from_millis(1600)),
                _ => None,
            };
            h.toast_close_at = match mode {
                RightPanelMode::Toast => Some(Instant::now() + Duration::from_millis(4500)),
                _ => None,
            };
        }
    }

    fn mark_bars_dirty(&mut self, dirty: bool) {
        if dirty {
            for h in &mut self.hosts { h.bar_dirty = true; }
        }
    }

    fn mark_popout_dirty(&mut self, kind: PopoutKind) {
        for h in &mut self.hosts { h.panel_dirty |= h.popout_kind == kind; }
    }

    fn handle_shell_event(&mut self, ev: ShellEvent) {
        match ev {
            ShellEvent::Lyrics { key, lyrics, failed } => {
                if self.lyrics_requested.as_ref().is_some_and(|r| r.track == key) {
                    self.lyrics_failed = failed.then(|| self.lyrics_requested.clone()).flatten();
                    self.lyrics = Some((key, if failed { None } else { lyrics }));
                    for h in &mut self.hosts { h.panel_dirty |= h.dash_open && h.dashboard.tab() == 1; }
                }
            }
            ShellEvent::Devices(update) => self.apply_device_update(update),
            ShellEvent::PaletteUpdated { generation, palette, wall_luminance } => {
                if generation != self.palette_generation { return; }
                (self.palette, self.wall_luminance) = (palette, wall_luminance);
                let tint = self.palette.surface.with_alpha(self.config.appearance.surface_opacity);
                for h in &mut self.hosts {
                    let _ = h.tree.set_tint(tint);
                    h.bar_dirty = true;
                    h.panel_dirty = true;
                }
                if let Some(win) = &mut self.settings_window {
                    let _ = win.set_appearance(&self.gfx, tint, self.config.appearance.blur_sigma_dp);
                    win.mark_dirty();
                }
            }
            ShellEvent::ConfigReloaded { config: new_cfg, save_revision } => {
                if save_revision < self.saved_config_rev { return; }
                let mut next = *new_cfg;
                for setting in &self.unsaved { setting.apply_fields(&mut next); }
                if self.pins_unsaved {
                    next.taskbar.pinned.clone_from(&self.config.taskbar.pinned);
                    next.taskbar.order.clone_from(&self.config.taskbar.order);
                }
                if !self.unsaved.is_empty() || self.pins_unsaved {
                    self.save_retries = 0;
                    self.save_at = Some(Instant::now() + SAVE_DELAY);
                }
                self.apply_config(next);
            }
            ShellEvent::TaskWindowsUpdated(windows) => {
                self.task_windows = windows;
                self.rebuild_tasks();
                if !self.motionwm.connected {
                    self.handle_shell_event(ShellEvent::MotionWmUpdated(self.motionwm.clone()));
                }
            }
            ShellEvent::LauncherApps(apps) => {
                // A click still waiting means a row of the list on screen.
                self.handle_launcher_input();
                // Nothing at all means that reading failed.
                if !apps.is_empty() || self.launcher_apps.is_none() {
                    self.launcher_apps = Some(apps);
                }
                // Arrives once per opening. Keep what was typed or selected meanwhile.
                if self.launcher.is_some() {
                    self.launcher_state.replace_apps(self.launcher_apps.as_deref().unwrap_or_default());
                    self.launcher_changed();
                }
            }
            ShellEvent::TaskIconReady { target, icon } => {
                self.task_icons.insert(target, icon);
                if let Some(win) = &mut self.launcher { win.mark_dirty(); }
                self.rebuild_tasks();
                self.mark_bars_dirty(true);
                self.mark_popout_dirty(PopoutKind::ActiveWindow);
            }
            ShellEvent::MotionWmUpdated(mut st) => {
                // Without a window manager, Windows itself says what has focus.
                if !st.connected {
                    st.focused_window = focused_window(&self.task_windows);
                }
                let was_fullscreen = self.any_fullscreen();
                let focus_changed = self.motionwm.focused_window != st.focused_window;
                if let Some(window) = &st.focused_window {
                    let same = self.motionwm.focused_window.as_ref()
                        .is_some_and(|old| old.handle == window.handle && old.id == window.id);
                    if !same && window.handle != 0 && !self.window_icons.iter().any(|i| i.matches(window)) {
                        let _ = self.icon_request.send((window.id.clone(), window.handle));
                    }
                }
                let mut entered_fs = false;
                for h in &mut self.hosts {
                    let monitor = st.monitors.get(&h.desc.device_name);
                    h.fullscreen_sources.motionwm = monitor.is_some_and(|mg| mg.has_fullscreen);
                    entered_fs |= h.apply_fullscreen(self.config.interaction.hide_on_fullscreen) && h.is_fullscreen;
                    h.bar_dirty |= focus_changed || self.motionwm.connected != st.connected
                        || self.motionwm.monitors.get(&h.desc.device_name) != monitor;
                    h.panel_dirty |= focus_changed && h.popout_kind == PopoutKind::ActiveWindow;
                }
                if entered_fs && self.hosts.iter().all(MonitorHost::panels_closed) {
                    self.gpu_trim_at.get_or_insert_with(|| Instant::now() + GPU_TRIM_DELAY);
                }
                self.motionwm = st;
                set_fullscreen_active(self.any_fullscreen());
                if was_fullscreen { self.flush_after_fullscreen(); }
            }
            ShellEvent::AudioUpdated { mut state, show_osd } => {
                state.apps_first = self.audio.apps_first;
                scroll_audio_apps(&mut state, 0);
                let bar_changed = audio_bar_key(&self.audio) != audio_bar_key(&state);
                let changed = self.audio != state;
                let resized = self.audio.outputs.len() != state.outputs.len() || audio_app_rows(&self.audio) != audio_app_rows(&state);
                self.audio = state;
                for h in &mut self.hosts {
                    h.bar_dirty |= bar_changed;
                    h.panel_dirty |= changed && (h.popout_kind == PopoutKind::Audio
                        || h.right_mode == RightPanelMode::Notifications
                        || (h.dash_open && h.dashboard.tab() == 1));
                }
                if resized { self.refit_popout(PopoutKind::Audio); }
                if let Some(osd) = show_osd { self.open_right_panel(0, RightPanelMode::Osd(osd)); }
            }
            ShellEvent::BrightnessUpdated { percent, show_osd } => {
                self.brightness_pct = percent;
                if show_osd { self.open_right_panel(0, RightPanelMode::Osd(OsdKind::Brightness)); }
            }
            ShellEvent::LockKeysUpdated { state, show_osd } => {
                let changed = self.lock_keys != state;
                self.lock_keys = state;
                self.mark_bars_dirty(changed);
                if let Some(osd) = show_osd { self.open_right_panel(0, RightPanelMode::Osd(osd)); }
            }
            ShellEvent::KeyboardLayoutUpdated(kb) => {
                if self.keyboard_layout != kb {
                    let count_changed = self.keyboard_layout.layouts.len() != kb.layouts.len();
                    self.keyboard_layout = kb;
                    self.mark_bars_dirty(true);
                    if count_changed {
                        self.refit_popout(PopoutKind::KeyboardLayout);
                    } else {
                        self.mark_popout_dirty(PopoutKind::KeyboardLayout);
                    }
                }
            }
            ShellEvent::TimelineUpdated(timeline) => {
                self.media.timeline = timeline;
                for h in &mut self.hosts { h.panel_dirty |= h.dash_open && h.dashboard.tab() <= 1; }
            }
            ShellEvent::MediaUpdated(m) => {
                if (&self.media.app_id, &self.media.title, &self.media.artist) != (&m.app_id, &m.title, &m.artist) {
                    for h in &mut self.hosts { h.dashboard.lyrics_scroll = 0; }
                }
                let art_changed = match (&self.media.art_bgra, &m.art_bgra) {
                    (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
                    (None, None) => false,
                    _ => true,
                };
                let on_bar = self.any_mod_flags.has_media();
                self.media = m;
                for h in &mut self.hosts {
                    if art_changed { h.render_cache.clear_album(); }
                    h.bar_dirty |= on_bar;
                    if h.dash_open { h.playback.set_playing(self.media.playing); h.panel_dirty = true; }
                }
                self.sync_lyrics();
            }
            ShellEvent::NetworkUpdated(n) => {
                if self.network == n { return; }
                let moved = self.network.connected != n.connected || self.network.ssid != n.ssid;
                self.network = n;
                self.mark_bars_dirty(true);
                self.mark_popout_dirty(PopoutKind::Network);
                if moved && self.popout_open(PopoutKind::Network) { self.devices_ctl.refresh_wifi(); }
            }
            ShellEvent::BluetoothUpdated(b) => {
                if self.bluetooth == b && self.pending_bluetooth_radio != Some(b.powered) { return; }
                self.pending_bluetooth_radio = None;
                self.bluetooth = b;
                self.mark_bars_dirty(true);
                self.move_switches();
                self.refit_popout(PopoutKind::Bluetooth);
                if self.popout_open(PopoutKind::Bluetooth) { self.devices_ctl.refresh_bluetooth(); }
            }
            ShellEvent::WifiRadioUpdated(on) => {
                if self.wifi_radio == on && !(self.pending_wifi_radio.is_some() && self.pending_wifi_radio == on) { return; }
                self.pending_wifi_radio = None;
                self.wifi_radio = on;
                self.refit_popout(PopoutKind::Network);
                self.move_switches();
                if on.is_some() && self.popout_open(PopoutKind::Network) { self.devices_ctl.refresh_wifi(); }
            }
            ShellEvent::BatteryUpdated(b) => {
                if self.battery == b { return; }
                self.battery = b;
                self.mark_bars_dirty(true);
                self.mark_popout_dirty(PopoutKind::Battery);
            }
            ShellEvent::WeatherUpdated(w) => {
                self.weather = w;
                let on_bar = self.any_mod_flags.has_weather() || self.config.bar.is_island();
                for h in &mut self.hosts { h.bar_dirty |= on_bar; h.panel_dirty |= h.dash_open; }
            }
            ShellEvent::SysGaugesUpdated(g) => {
                self.gauges = g;
                let on_bar = self.any_mod_flags.has_sysmon();
                let ram_pct = if self.gauges.ram_total_gb > 0.1 {
                    (self.gauges.ram_used_gb / self.gauges.ram_total_gb * 100.0).clamp(0.0, 100.0)
                } else { 0.0 };
                for h in &mut self.hosts {
                    h.bar_dirty |= on_bar;
                    if !h.dash_open || !matches!(h.dashboard.tab(), 0 | 2) { continue; }
                    h.cpu_anim.set_target(self.gauges.cpu_pct, 0.36, AnimCurve::StandardDecel);
                    h.ram_anim.set_target(ram_pct, 0.36, AnimCurve::StandardDecel);
                    h.disk_anim.set_target(self.gauges.disk_used_pct, 0.36, AnimCurve::StandardDecel);
                    h.gpu_anim.set_target(self.gauges.gpu_pct.unwrap_or(0.0), 0.36, AnimCurve::StandardDecel);
                    h.panel_dirty = true;
                }
                if let Some(win) = &mut self.settings_window && self.settings_hub.section == 6 {
                    win.mark_dirty();
                }
            }
            ShellEvent::NotificationsUpdated { items, newest_toast } => {
                let on_bar = self.any_mod_flags.has_notifications();
                self.notifications = items;
                self.rebuild_tasks();
                for h in &mut self.hosts {
                    h.bar_dirty |= on_bar;
                    if h.right_mode == RightPanelMode::Notifications || h.popout_kind == PopoutKind::Notifications {
                        h.layout_notifications(&self.notifications, &self.config);
                    }
                }
                self.refit_popout(PopoutKind::Notifications);
                if let Some(toast) = newest_toast
                    && let Some(h) = self.hosts.first_mut()
                {
                    let notifs_open = h.right_mode == RightPanelMode::Notifications
                        || (h.popout_kind == PopoutKind::Notifications && h.popout_anim.to > 0.5);
                    if !h.is_fullscreen && !notifs_open && h.right_mode != RightPanelMode::Session {
                        h.active_toast = Some(toast);
                        self.open_right_panel(0, RightPanelMode::Toast);
                    }
                }
            }
            ShellEvent::TrayUpdated(icons) => {
                let any_horiz = self.hosts.iter().any(|h| h.bar_pos.is_horizontal());
                let bar_changed = render::draw::tray_bar_changed(&self.tray_icons, &icons, any_horiz);
                let count_changed = self.tray_icons.len() != icons.len();
                self.tray_icons = icons;
                self.mark_bars_dirty(bar_changed);
                self.mark_popout_dirty(PopoutKind::TrayOverflow);
                if count_changed { self.refit_popout(PopoutKind::TrayOverflow); }
            }
            ShellEvent::WindowIconReady(icon) => {
                let Some(window) = self.motionwm.focused_window.as_ref().filter(|w| icon.matches(w)) else { return };
                self.window_icons.retain(|i| !i.matches(window));
                self.window_icons.insert(0, icon);
                self.window_icons.truncate(8); // At most 2 MiB of 256px icons.
                self.mark_bars_dirty(true);
                self.mark_popout_dirty(PopoutKind::ActiveWindow);
            }
            ShellEvent::WindowPreviewReady(prev) => {
                self.active_preview = Some(prev);
                self.mark_popout_dirty(PopoutKind::ActiveWindow);
                self.mark_popout_dirty(PopoutKind::Tasks);
            }
            ShellEvent::FullscreenChanged { monitor_device, is_fullscreen } => {
                let mut entered_fs = false;
                if let Some(h) = self.hosts.iter_mut().find(|h| h.desc.device_name == monitor_device) {
                    h.fullscreen_sources.shell = is_fullscreen;
                    h.fullscreen_sources.shell_exit_at = None;
                    entered_fs = h.apply_fullscreen(self.config.interaction.hide_on_fullscreen) && h.is_fullscreen;
                }
                if entered_fs && self.hosts.iter().all(MonitorHost::panels_closed) {
                    self.gpu_trim_at.get_or_insert_with(|| Instant::now() + GPU_TRIM_DELAY);
                }
                set_fullscreen_active(self.any_fullscreen());
                if !is_fullscreen { self.flush_after_fullscreen(); }
            }
            ShellEvent::HotkeyTriggered(action) => self.trigger_action(&action),
            ShellEvent::ControlCommand(cmd) => self.handle_control_command(cmd),
            ShellEvent::ClockTick => {
                for h in &mut self.hosts {
                    h.bar_dirty = true;
                    h.panel_dirty |= (h.dash_open && h.dashboard.tab() == 0) || h.popout_kind == PopoutKind::Calendar;
                }
            }
            ShellEvent::ExplorerRestarted => {
                // The new taskbar starts out visible. Rebuilding hides it while
                // our tray proxy is out of the way.
                if self.hides_windows_taskbar() {
                    self.pending_rebuild_at = Some(Instant::now() + Duration::from_millis(1200));
                } else {
                    self.schedule_appbar_check();
                }
            }
        }
    }

    /// Starts or stops listening for the Windows key, as the settings say.
    fn sync_win_key(&mut self) {
        let wanted = self.register_appbars && self.config.taskbar.windows_key_kind() != WindowsKey::StartMenu;
        if !wanted {
            self.win_key = None;
        } else if self.win_key.is_none() {
            self.win_key = WinKey::listen(self.bus.sender());
        }
    }

    /// The Windows key was tapped. Acts on the monitor with the pointer, like the Start menu.
    fn press_win_key(&mut self) {
        let mut pt = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pt) };
        let here = self.hosts.iter().position(|h| {
            let r = h.desc.rect;
            !h.is_fullscreen && pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
        });
        let Some(idx) = here.or_else(|| self.hosts.iter().position(|h| !h.is_fullscreen)) else { return };
        if self.config.taskbar.windows_key_kind() == WindowsKey::Launcher {
            self.close_all_panels(idx);
            self.open_search(idx, None);
            return;
        }
        if self.hosts.iter().any(|h| h.dash_open) {
            self.close_dashboards();
            return;
        }
        self.close_launcher(true);
        self.hosts[idx].dash_anchor = None;
        self.open_dashboard(idx);
        mouse_pressed(); // Forget clicks from before.
        self.hosts[idx].dash_by_key = true;
        // Typing now goes to the search. A launcher of the user's own cannot take text.
        if self.config.launcher.is_builtin() || self.config.launcher.external_command.is_empty() {
            self.open_launcher(idx, None, true);
        }
    }

    fn trigger_action(&mut self, action: &str) {
        if action == win_key::ACTION {
            return self.press_win_key();
        }
        // From a shortcut, so no button to open at.
        if let Some(h) = self.hosts.first_mut() { h.dash_anchor = None; }
        self.trigger_action_on(0, action);
    }

    fn trigger_action_on(&mut self, mon_idx: usize, action: &str) {
        let idx = if mon_idx < self.hosts.len() { mon_idx } else { 0 };
        match action {
            "toggle_bar" => self.set_bar_enabled(!self.bar_enabled),
            "dashboard" if self.bar_enabled => {
                if self.hosts.get(idx).is_some_and(|h| h.dash_open) { self.close_all_panels(idx); }
                else { self.open_dashboard(idx); }
            }
            "session" if self.bar_enabled => {
                if self.hosts.get(idx).is_some_and(|h| h.right_mode == RightPanelMode::Session && h.right_anim.to > 0.5) {
                    self.close_all_panels(idx);
                } else { self.open_right_panel(idx, RightPanelMode::Session); }
            }
            "notifications" if self.bar_enabled => {
                if self.hosts.get(idx).is_some_and(|h| h.right_mode == RightPanelMode::Notifications && h.right_anim.to > 0.5) {
                    self.close_all_panels(idx);
                } else {
                    self.notif_ctl.refresh();
                    self.open_right_panel(idx, RightPanelMode::Notifications);
                }
            }
            "launcher" if self.config.launcher.is_builtin() => self.toggle_launcher(idx, None),
            "launcher" if !self.config.launcher.external_command.is_empty() => {
                let _ = std::process::Command::new(&self.config.launcher.external_command).spawn();
            }
            _ => {}
        }
    }

    fn handle_ui_msg(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::DisplayChanged | UiMsg::FullscreenProbe => {
                if self.bar_enabled {
                    self.refresh_fullscreen(matches!(msg, UiMsg::DisplayChanged));
                    let settle = Instant::now() + FULLSCREEN_SETTLE;
                    self.fullscreen_recheck_at = Some(self.fullscreen_recheck_at.map_or(settle, |cur| cur.min(settle)));
                }
            }
            UiMsg::ForegroundChanged => {
                self.keyboard_ctl.notify_foreground_changed();
                // Explorer does not always say so when it brings its taskbar back.
                win_taskbar::reassert();
                self.hosts.iter().for_each(MonitorHost::stay_on_top);
            }
            UiMsg::WorkAreaChanged => self.schedule_appbar_check(),
            UiMsg::LauncherWake => self.handle_launcher_input(),
            UiMsg::WallpaperChanged if self.config.appearance.dynamic_wallpaper => {
                self.palette_generation = self.palette_generation.wrapping_add(1);
                spawn_wallpaper_palette_resolve(self.config.appearance.clone(), self.bus.sender(), self.palette_generation);
            }
            UiMsg::WallpaperChanged => {}
            UiMsg::BrightnessChanged { hwnd, level } => {
                let ev = self.hosts.first_mut()
                    .filter(|host| host.visual_hwnd == hwnd)
                    .and_then(|host| host.brightness_notifications.as_mut())
                    .and_then(|n| n.update(level));
                if let Some(event) = ev { self.handle_shell_event(event); }
            }
            UiMsg::PowerChanged => self.handle_shell_event(ShellEvent::BatteryUpdated(read_battery_state())),
            UiMsg::SettingsWake => self.process_settings_window_events(),
            UiMsg::Hotkey(id) => { if let Some(name) = hotkeys::hotkey_action_name(id) { self.trigger_action(name); } }
            // Input queued before SW_HIDE can arrive after a fullscreen probe.
            UiMsg::TopTriggerEnter { mon_idx } | UiMsg::BarMouseMove { mon_idx, .. }
            | UiMsg::BarMouseLeave { mon_idx } | UiMsg::BarClick { mon_idx, .. }
            | UiMsg::BarMiddleClick { mon_idx, .. } | UiMsg::BarPress { mon_idx, .. }
            | UiMsg::FileDrag { mon_idx, .. } | UiMsg::FileDragEnd { mon_idx } | UiMsg::FileDrop { mon_idx, .. }
            | UiMsg::BarWheel { mon_idx, .. } | UiMsg::PanelMouseMove { mon_idx, .. }
            | UiMsg::PanelMouseLeave { mon_idx } | UiMsg::PanelClick { mon_idx, .. }
            | UiMsg::PanelWheel { mon_idx, .. }
                if self.hosts.get(mon_idx).is_none_or(|h| h.is_fullscreen) => {}
            UiMsg::TopTriggerEnter { mon_idx } if self.config.interaction.hover_dashboard => {
                self.open_dashboard(mon_idx);
                if let Some(h) = self.hosts.get_mut(mon_idx) { h.dash_grace_until = None; h.dash_by_key = false; }
            }
            UiMsg::TopTriggerEnter { .. } => {}
            UiMsg::BarPress { mon_idx, x, y } => self.press_task(mon_idx, x, y),
            UiMsg::FileDrag { mon_idx, x, y } => self.drag_files(mon_idx, x, y),
            UiMsg::FileDragEnd { mon_idx } => if let Some(h) = self.hosts.get_mut(mon_idx) {
                h.pointer_in_bar = false;
                h.hover_bar(None);
                h.point_dock(None);
            },
            UiMsg::FileDrop { mon_idx, x, y, files } => {
                let id = self.hosts.get(mon_idx).and_then(|h| h.task_at(x, y)).map(|(_, id)| id);
                if let Some(item) = id.and_then(|id| self.taskbar.item(&id)) {
                    services::tasks::open_files(&item.target, files);
                    self.jump(item.id.clone());
                }
            }
            UiMsg::BarDragEnd => { self.end_task_drag(); }
            UiMsg::BarMouseMove { mon_idx, x, y, left_down } => {
                if !left_down { self.end_task_drag(); }
                if !self.drag_task(mon_idx, x, y) { self.handle_bar_hover(mon_idx, x, y); }
            }
            UiMsg::BarMouseLeave { mon_idx } => {
                self.task_hover_muted = None;
                let delay = Duration::from_millis(self.config.interaction.hover_close_delay_ms);
                if let Some(h) = self.hosts.get_mut(mon_idx) {
                    h.pointer_in_bar = false;
                    h.hover_bar(None);
                    h.point_dock(None);
                    if !h.pointer_in_panel && (h.popout_anim.to > 0.5 || h.dash_open) {
                        h.hover_close_at = Some(Instant::now() + delay);
                    }
                }
            }
            UiMsg::PanelMouseMove { mon_idx, x, y, left_down } => self.handle_panel_hover(mon_idx, x, y, left_down),
            UiMsg::PanelMouseLeave { mon_idx } => {
                let delay = Duration::from_millis(self.config.interaction.hover_close_delay_ms.max(320));
                if let Some(h) = self.hosts.get_mut(mon_idx) {
                    h.pointer_in_panel = false;
                    h.playback.pointer(false, false);
                    if h.hovered_tray_idx.take().is_some() | h.hovered_panel_idx.take().is_some() { h.panel_dirty = true; }
                    if !h.pointer_in_bar && (h.popout_anim.to > 0.5 || h.dash_open) {
                        h.hover_close_at = Some(Instant::now() + delay);
                    }
                }
            }
            UiMsg::BarClick { mon_idx, x, y, right, double_click } => self.handle_bar_click(mon_idx, x, y, right, double_click),
            UiMsg::BarMiddleClick { mon_idx, x, y } => self.handle_bar_middle_click(mon_idx, x, y),
            UiMsg::PanelClick { mon_idx, x, y, right, double_click } => self.handle_panel_click(mon_idx, x, y, right, double_click),
            UiMsg::PanelWheel { mon_idx, delta } => self.handle_panel_wheel(mon_idx, delta),
            UiMsg::BarWheel { mon_idx, x, y, delta } => self.handle_bar_wheel(mon_idx, x, y, delta),
        }
    }

    fn handle_bar_hover(&mut self, mon_idx: usize, x: f32, y: f32) {
        if let Some(h) = self.hosts.get_mut(mon_idx)
            && h.auto_hides
        {
            if h.bar_hidden {
                h.set_bar_hidden(false);
                return;
            }
            // The pointer only came to call the bar; let it arrive before opening popups.
            if h.bar_revealed_at.elapsed() < Duration::from_millis(220) { return; }
        }
        let (mut trigger_popout, mut trigger_dash) = (None, false);
        let calendar = self.config.bar.clock_action_kind() == ClockAction::Calendar;
        let mut trigger_task = None;
        let popups_apart = self.config.bar.popup_place() != PanelPlace::Button;
        let mut over_task = None;
        let close_delay = Duration::from_millis(self.config.interaction.hover_close_delay_ms);
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            h.pointer_in_bar = true;
            let (ox, oy, horizontal) = (h.bar_origin.0 as f32, h.bar_origin.1 as f32, h.bar_pos.is_horizontal());
            let mut found_idx = None;
            for (i, hr) in h.bar_hits.iter().enumerate() {
                if !hr.rect.contains(x, y) { continue; }
                found_idx = Some(i);
                trigger_dash = horizontal && self.config.interaction.hover_dashboard && matches!(hr.action, BarHitAction::Clock) && !calendar;
                if trigger_dash { h.dash_anchor = Some(ox + hr.center_x()); }
                over_task = match &hr.action {
                    BarHitAction::Task(id) => Some(TaskPopout::App(id.clone())),
                    BarHitAction::TaskOverflow(ids) => Some(TaskPopout::Overflow(ids.clone())),
                    _ => None,
                };
                if self.config.interaction.hover_popouts && self.config.taskbar.hover_preview {
                    let muted = matches!(&hr.action, BarHitAction::Task(id) if self.task_hover_muted.as_ref() == Some(id));
                    trigger_task = over_task.clone().filter(|_| !muted).map(|t| (t, ox + hr.center_x(), oy + hr.center_y));
                }
                if self.config.interaction.hover_popouts {
                    let kind = match hr.action {
                        BarHitAction::ActiveWindow => Some(PopoutKind::ActiveWindow),
                        BarHitAction::Status(k) if k != PopoutKind::None => Some(k),
                        BarHitAction::Clock if calendar => Some(PopoutKind::Calendar),
                        BarHitAction::TrayOverflow => Some(PopoutKind::TrayOverflow),
                        BarHitAction::Notifications => Some(PopoutKind::Notifications),
                        _ => None,
                    };
                    trigger_popout = kind.map(|k| (k, ox + hr.center_x(), oy + hr.center_y));
                }
                break;
            }
            if trigger_popout.is_some() || trigger_dash || trigger_task.is_some() {
                h.hover_close_at = None;
            } else if h.popout_anim.to > 0.5 && !h.pointer_in_panel {
                let in_span = h.panel_rect.is_some_and(|pr| if horizontal {
                    let mx = ox + x; mx >= pr.x - 8.0 && mx <= pr.right() + 8.0
                } else {
                    let my = oy + y; my >= pr.y - 8.0 && my <= pr.bottom() + 8.0
                });
                if !in_span && !popups_apart && h.hover_close_at.is_none() { h.hover_close_at = Some(Instant::now() + close_delay); }
            }
            h.hover_bar(found_idx);
            h.point_dock(over_task.is_some().then_some(if horizontal { x } else { y }));
        }
        // Leaving the clicked button lets its popup open on hover again.
        if !matches!((&over_task, &self.task_hover_muted), (Some(TaskPopout::App(id)), Some(muted)) if id == muted) {
            self.task_hover_muted = None;
        }
        if let Some((popout, cx, cy)) = trigger_task {
            self.open_task_popout(mon_idx, popout, cx, cy);
        } else if trigger_dash {
            self.open_dashboard(mon_idx);
            if let Some(h) = self.hosts.get_mut(mon_idx) { h.dash_grace_until = Some(Instant::now() + Duration::from_millis(650)); }
        } else if let Some((kind, cx, cy)) = trigger_popout {
            self.open_popout_at(mon_idx, kind, cx, cy);
        }
    }

    fn handle_panel_hover(&mut self, mon_idx: usize, x: f32, y: f32, left_down: bool) {
        let (mut drag_vol, mut drag_setting) = (None, None);
        let mut drag_app = None;
        if let Some(h) = self.hosts.get_mut(mon_idx) {
            h.pointer_in_panel = true;
            h.dash_grace_until = None;
            h.hover_close_at = None;
            let Some((x, y)) = h.panel_point(x, y) else {
                unsafe { if let Ok(icon) = LoadCursorW(None, IDC_ARROW) { SetCursor(Some(icon)); } }
                return;
            };
            let new_hov_idx = h.panel_hits.iter().position(|hr| hr.contains(x, y));
            if h.dash_open {
                let on_play = new_hov_idx.is_some_and(|i| matches!(h.panel_hits[i].action, PanelClickAction::MediaPlayPause));
                h.playback.pointer(on_play, left_down);
            }
            let cursor = if new_hov_idx.is_some() { windows::Win32::UI::WindowsAndMessaging::IDC_HAND } else { IDC_ARROW };
            unsafe { if let Ok(icon) = LoadCursorW(None, cursor) { SetCursor(Some(icon)); } }
            if h.hovered_panel_idx != new_hov_idx {
                if !h.dash_open && new_hov_idx.is_some() {
                    h.hover_fade.snap(0.);
                    h.hover_fade.set_target(1., 0.15, AnimCurve::ExpressiveFastEffects);
                }
                h.hovered_panel_idx = new_hov_idx;
                h.panel_dirty = true;
            }
            if h.popout_kind == PopoutKind::TrayOverflow {
                let new_hov = new_hov_idx.and_then(|idx| match h.panel_hits[idx].action {
                    PanelClickAction::TrayClick(ti) => Some(ti),
                    _ => None,
                });
                if h.hovered_tray_idx != new_hov { h.hovered_tray_idx = new_hov; h.panel_dirty = true; }
            }
            if left_down {
                for hr in &h.panel_hits {
                    if !hr.contains(x, y) { continue; }
                    let frac = ((x - hr.rect.x) / hr.rect.w.max(1.0)).clamp(0.0, 1.0);
                    match hr.action {
                        PanelClickAction::AppSetVolume(ref key) => drag_app = Some((key.clone(), frac)),
                        PanelClickAction::AudioSetVolume => drag_vol = Some((false, frac)),
                        PanelClickAction::MicSetVolume => drag_vol = Some((true, frac)),
                        PanelClickAction::SettingSlider(slider) => drag_setting = Some(slider.at(frac)),
                        _ => {}
                    }
                }
            }
        }
        if let Some((key, frac)) = drag_app { self.audio_ctl.set_app_volume(key, frac); }
        if let Some((is_mic, frac)) = drag_vol {
            if is_mic { self.audio_ctl.set_mic_volume(frac); } else { self.audio_ctl.set_volume(frac); }
        }
        if let Some(setting) = drag_setting { self.change_setting(setting, true); }
    }

    fn handle_bar_click(&mut self, mon_idx: usize, x: f32, y: f32, right: bool, double_click: bool) {
        if let Some(h) = self.hosts.get_mut(mon_idx)
            && h.bar_hidden
        {
            h.set_bar_hidden(false);
            return;
        }
        // Letting go after a drag drops the button; it is not a click.
        if !right && !double_click && self.end_task_drag() {
            return;
        }
        let Some(h) = self.hosts.get(mon_idx) else { return };
        let (mon_rect, bar_origin) = (h.desc.rect, h.bar_origin);
        let Some(hr) = h.bar_hits.iter().find(|hr| hr.rect.contains(x, y)).cloned() else {
            self.close_all_panels(mon_idx);
            return;
        };
        let (ax, ay) = (bar_origin.0 as f32 + hr.center_x(), bar_origin.1 as f32 + hr.center_y);
        if matches!(hr.action, BarHitAction::Logo | BarHitAction::Clock | BarHitAction::Weather | BarHitAction::Sysmon | BarHitAction::Media)
            && let Some(h) = self.hosts.get_mut(mon_idx)
        {
            h.dash_anchor = Some(ax);
        }
        match hr.action {
            BarHitAction::Logo if right => self.open_settings_window(mon_idx),
            BarHitAction::Logo if self.config.taskbar.logo_action_kind() == LogoAction::StartMenu => {
                self.close_all_panels(mon_idx);
                open_start_menu();
            }
            BarHitAction::Logo if self.config.taskbar.logo_action_kind() == LogoAction::Launcher => {
                self.close_all_panels(mon_idx);
                self.toggle_launcher(mon_idx, Some((mon_rect.left as f32 + ax, mon_rect.top as f32 + ay)));
            }
            BarHitAction::Search => {
                self.close_all_panels(mon_idx);
                self.open_search(mon_idx, Some((mon_rect.left as f32 + ax, mon_rect.top as f32 + ay)));
            }
            BarHitAction::Task(id) if right => self.toggle_task_popout(mon_idx, TaskPopout::App(id), ax, ay),
            // Releasing the button sends the second click of a double click.
            BarHitAction::Task(_) if double_click => {}
            BarHitAction::Task(id) => {
                self.close_all_panels(mon_idx);
                self.click_task(mon_idx, &id);
                self.task_hover_muted = Some(id);
            }
            BarHitAction::TaskOverflow(ids) => self.toggle_task_popout(mon_idx, TaskPopout::Overflow(ids), ax, ay),
            BarHitAction::Logo => self.trigger_action_on(mon_idx, "dashboard"),
            BarHitAction::Workspace(ws) => self.motionwm_ctl.focus_workspace(&ws),
            BarHitAction::ActiveWindow => self.toggle_popout(mon_idx, PopoutKind::ActiveWindow, ax, ay),
            BarHitAction::TrayOverflow => self.toggle_popout(mon_idx, PopoutKind::TrayOverflow, ax, ay),
            BarHitAction::Notifications => self.toggle_popout(mon_idx, PopoutKind::Notifications, ax, ay),
            BarHitAction::TrayIcon(idx) => if let Some(ic) = self.tray_icons.get(idx) {
                let ox = mon_rect.left + bar_origin.0;
                let oy = mon_rect.top + bar_origin.1;
                let pt = POINT { x: ox + x as i32, y: oy + y as i32 };
                let icon_rect = (
                    ox + hr.rect.x.floor() as i32,
                    oy + hr.rect.y.floor() as i32,
                    ox + hr.rect.right().ceil() as i32,
                    oy + hr.rect.bottom().ceil() as i32,
                );
                dispatch_tray_click(mon_idx, ic, pt, icon_rect, right, double_click);
            },
            BarHitAction::Clock if !right && self.config.bar.clock_action_kind() == ClockAction::Calendar => {
                self.toggle_popout(mon_idx, PopoutKind::Calendar, ax, ay);
            }
            BarHitAction::Clock => self.trigger_action_on(mon_idx, if right { "notifications" } else { "dashboard" }),
            BarHitAction::Status(k) if right && k == PopoutKind::Audio => self.audio_ctl.toggle_mute(),
            BarHitAction::Status(k) if right && k == PopoutKind::KeyboardLayout => self.keyboard_ctl.cycle_layout(true),
            BarHitAction::Status(k) if k != PopoutKind::None => self.toggle_popout(mon_idx, k, ax, ay),
            BarHitAction::Weather => self.open_dashboard_tab(mon_idx, 3),
            BarHitAction::Sysmon => self.open_dashboard_tab(mon_idx, 2),
            BarHitAction::Media if right => self.media_ctl.play_pause(),
            BarHitAction::Media => self.open_dashboard_tab(mon_idx, 1),
            BarHitAction::KeepAwake => self.apply_keep_awake(false),
            BarHitAction::Power => self.trigger_action_on(mon_idx, "session"),
            BarHitAction::Status(_) => {}
        }
    }

    fn handle_bar_middle_click(&mut self, mon_idx: usize, x: f32, y: f32) {
        let Some(h) = self.hosts.get(mon_idx) else { return };
        let Some(BarHitAction::Task(id)) = h.bar_hits.iter().find(|hr| hr.rect.contains(x, y)).map(|hr| hr.action.clone()) else { return };
        let device = self.task_device(mon_idx);
        let Some(item) = self.taskbar.item_on(&id, device.as_deref()) else { return };
        match self.config.taskbar.middle_click_kind() {
            MiddleClick::NewWindow => services::tasks::launch(&item.target),
            MiddleClick::Close => if let Some(w) = item.windows.iter().max_by_key(|w| w.last_focus) { services::tasks::close(w.hwnd) },
            MiddleClick::None => return,
        }
        self.close_all_panels(mon_idx);
        self.task_hover_muted = Some(id);
    }

    /// Files are over the bar: show which app would open them.
    fn drag_files(&mut self, mon_idx: usize, x: f32, y: f32) {
        let Some(h) = self.hosts.get_mut(mon_idx) else { return };
        if h.bar_hidden {
            h.set_bar_hidden(false);
            return;
        }
        h.pointer_in_bar = true;
        let over = h.task_at(x, y).map(|(index, _)| index);
        h.hover_bar(over);
        let along = if h.bar_pos.is_horizontal() { x } else { y };
        h.point_dock(over.map(|_| along));
    }

    fn press_task(&mut self, mon_idx: usize, x: f32, y: f32) {
        self.end_task_drag();
        let Some(h) = self.hosts.get(mon_idx) else { return };
        let Some(hr) = h.bar_hits.iter().find(|hr| hr.rect.contains(x, y)) else { return };
        let BarHitAction::Task(id) = &hr.action else { return };
        // Without a launch target there is nothing to remember the place by.
        if !self.taskbar.item(id).is_some_and(|item| item.can_pin()) {
            return;
        }
        let (from, start) = if h.bar_pos.is_horizontal() { (x, hr.rect.x) } else { (y, hr.rect.y) };
        self.task_press = Some(TaskPress { mon_idx, id: id.clone(), from, grab: from - start, dragging: false, up_since: None });
    }

    /// Follows the pointer with a pressed app button. Returns false when none is being dragged.
    fn drag_task(&mut self, mon_idx: usize, x: f32, y: f32) -> bool {
        let Some(press) = self.task_press.as_mut().filter(|p| p.mon_idx == mon_idx) else { return false };
        let Some(h) = self.hosts.get_mut(mon_idx) else { return false };
        let horizontal = h.bar_pos.is_horizontal();
        let pointer = if horizontal { x } else { y };
        let started = !press.dragging;
        if started && (pointer - press.from).abs() < 6.0 * h.desc.scale() {
            return false;
        }
        press.dragging = true;
        let buttons: Vec<(&str, f32)> = h.bar_hits.iter().filter_map(|hr| match &hr.action {
            BarHitAction::Task(id) => Some((id.as_str(), if horizontal { hr.center_x() } else { hr.center_y })),
            _ => None,
        }).collect();
        let middles: Vec<f32> = buttons.iter().map(|b| b.1).collect();
        let neighbour = buttons.iter().position(|b| b.0 == press.id).and_then(|from| {
            let to = drag_destination(&middles, from, pointer);
            (to != from).then(|| (buttons[to].0.to_string(), to > from))
        });
        let id = press.id.clone();
        self.taskbar.drag = Some(TaskDrag { id: id.clone(), device: h.desc.device_name.clone(), start: pointer - press.grab });
        h.bar_dirty = true;
        h.hover_bar(None);
        h.point_dock(None);
        if started {
            self.close_all_panels(mon_idx);
        }
        if let Some((other, after)) = neighbour
            && let (Some(item), Some(other)) = (self.taskbar.item(&id), self.taskbar.item(&other))
        {
            let (target, other) = (item.target.clone(), other.target.clone());
            let items = std::mem::take(&mut self.taskbar.items);
            let moved = move_app(&mut self.config.taskbar.order, &items, &target, &other, after);
            self.taskbar.items = items;
            if moved {
                self.apps_changed();
            }
        }
        true
    }

    /// Drops a dragged button where it is. Returns whether there was a drag.
    fn end_task_drag(&mut self) -> bool {
        let Some(press) = self.task_press.take() else { return false };
        if !press.dragging {
            return false;
        }
        self.taskbar.drag = None;
        self.task_hover_muted = Some(press.id);
        self.mark_bars_dirty(true);
        true
    }

    /// Recomputes the app buttons and asks for icons not loaded yet.
    fn rebuild_tasks(&mut self) {
        let targets = self.config.taskbar.pinned.iter().chain(self.task_windows.iter().map(|w| &w.target));
        for target in targets {
            if !target.is_empty() && !self.task_icons.contains_key(target) {
                self.task_icons.insert(target.clone(), None);
                let _ = self.task_icon_request.send(target.clone());
            }
        }
        let mut items = build_items(&self.task_windows, &self.config.taskbar, &self.task_icons);
        if self.config.taskbar.show_badges {
            apply_badges(&mut items, self.notifications.iter().map(|n| n.app_name.as_str()));
            let calling: Vec<String> = items.iter()
                .filter(|i| i.wants_attention() && !self.taskbar.item(&i.id).is_some_and(|old| old.wants_attention()))
                .map(|i| i.id.clone()).collect();
            if !calling.is_empty() {
                for id in calling { self.jump(id); }
                // Show who is calling, then go away again.
                for h in self.hosts.iter_mut().filter(|h| h.auto_hides && h.bar_hidden) {
                    h.set_bar_hidden(false);
                    h.bar_hide_at = Some(Instant::now() + Duration::from_millis(2600));
                }
            }
        }
        if items == self.taskbar.items {
            return;
        }
        let was = (self.taskbar.popout_rows(), self.taskbar.popout_preview());
        let redraw = bar_changed(&self.taskbar.items, &items, self.config.taskbar.show_labels);
        self.taskbar.items = items;
        self.taskbar.scroll_popout(0);
        if self.any_mod_flags.has_tasks() {
            self.mark_bars_dirty(redraw);
        }
        if !self.popout_open(PopoutKind::Tasks) {
            return;
        }
        // The app closed and is not pinned, so its button is gone.
        let empty = match &self.taskbar.popout {
            Some(TaskPopout::App(_)) => self.taskbar.popout_item().is_none(),
            Some(TaskPopout::Overflow(_)) => self.taskbar.popout_rows() == 0,
            None => false,
        };
        if empty {
            self.close_task_popups();
        } else {
            self.mark_popout_dirty(PopoutKind::Tasks);
            let now = (self.taskbar.popout_rows(), self.taskbar.popout_preview());
            if was != now {
                self.refit_popout(PopoutKind::Tasks);
                if let Some(hwnd) = now.1 { self.request_window_preview(hwnd); }
            }
        }
    }

    fn close_task_popups(&mut self) {
        for i in 0..self.hosts.len() {
            if self.hosts[i].popout_kind == PopoutKind::Tasks { self.close_all_panels(i); }
        }
    }

    /// The monitor to limit app buttons to, when each bar lists only its own windows.
    fn task_device(&self, mon_idx: usize) -> Option<String> {
        self.hosts.get(mon_idx).filter(|_| self.config.taskbar.this_monitor_only).map(|h| h.desc.device_name.clone())
    }

    /// Activates, minimizes, cycles or starts the app behind a button.
    fn click_task(&mut self, mon_idx: usize, id: &str) {
        let device = self.task_device(mon_idx);
        let Some(item) = self.taskbar.item_on(id, device.as_deref()) else { return };
        match item.windows.as_slice() {
            [] => {
                services::tasks::launch(&item.target);
                self.jump(id.to_string());
            }
            [only] if only.focused && !only.minimized => services::tasks::minimize(only.hwnd),
            _ => if let Some(window) = item.next_window() { services::tasks::activate(window.hwnd) },
        }
    }

    fn jump(&mut self, id: String) {
        self.task_jumps.retain(|(other, _)| *other != id);
        self.task_jumps.push((id, Instant::now()));
        for h in &mut self.hosts { h.dock_moving = true; }
    }

    /// Lets go of a button whose release Windows did not report, which can happen
    /// outside of the bar.
    fn check_task_press(&mut self, now: Instant) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
        let Some(press) = &mut self.task_press else { return };
        // Either one may be the main button. A message on its way gets time to arrive.
        let held = [VK_LBUTTON, VK_RBUTTON].into_iter().any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } < 0);
        if held {
            press.up_since = None;
        } else if now.duration_since(*press.up_since.get_or_insert(now)) >= Duration::from_millis(400) {
            self.end_task_drag();
        }
    }

    /// Slides unused bars away.
    fn check_auto_hide(&mut self, now: Instant) {
        if !self.hosts.iter().any(|h| h.auto_hides && !h.bar_hidden && !h.is_fullscreen) {
            return;
        }
        let mut pt = POINT::default();
        // Without a position (the lock screen, say) leave the bar alone.
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        let delay = Duration::from_millis(self.config.bar.auto_hide_delay_ms);
        for h in self.hosts.iter_mut().filter(|h| h.auto_hides && !h.bar_hidden && !h.is_fullscreen) {
            let (x, y) = (pt.x - h.desc.rect.left - h.bar_origin.0, pt.y - h.desc.rect.top - h.bar_origin.1);
            let inside = x >= 0 && y >= 0 && x < h.bar_surface_size.0 && y < h.bar_surface_size.1;
            let busy = inside || h.dash_open || h.popout_anim.to > 0.5 || h.pending_input_reveal
                || (h.right_anim.to > 0.5 && matches!(h.right_mode, RightPanelMode::Session | RightPanelMode::Notifications))
                || self.task_press.as_ref().is_some_and(|p| p.mon_idx == h.mon_idx);
            if busy {
                h.bar_hide_at = None;
            } else if now >= *h.bar_hide_at.get_or_insert(now + delay) {
                h.set_bar_hidden(true);
            }
        }
    }

    fn open_task_popout(&mut self, mon_idx: usize, popout: TaskPopout, center_x: f32, center_y: f32) {
        let device = self.task_device(mon_idx);
        let same = self.taskbar.popout.as_ref() == Some(&popout) && self.taskbar.popout_device == device;
        let open = self.hosts.get(mon_idx).is_some_and(|h| h.popout_kind == PopoutKind::Tasks && h.popout_anim.to > 0.5);
        if open && same {
            if let Some(h) = self.hosts.get_mut(mon_idx) { h.hover_close_at = None; }
            return;
        }
        // The popups share what they show, so one that is still closing elsewhere goes now.
        for (i, h) in self.hosts.iter_mut().enumerate() {
            if i != mon_idx && h.popout_kind == PopoutKind::Tasks { h.clear_inactive_panels(true, false, true); }
        }
        self.taskbar.popout = Some(popout);
        (self.taskbar.popout_device, self.taskbar.popout_first) = (device, 0);
        if open {
            // Slide the open popup over to the next button.
            if let Some(h) = self.hosts.get_mut(mon_idx) {
                (h.popout_center_x, h.popout_center_y) = (center_x, center_y);
                h.popout_opened_at = Instant::now();
                h.hovered_panel_idx = None;
                h.hover_close_at = None;
            }
            self.refit_popout(PopoutKind::Tasks);
        } else {
            self.open_popout_at(mon_idx, PopoutKind::Tasks, center_x, center_y);
        }
        if let Some(hwnd) = self.taskbar.popout_preview() {
            self.request_window_preview(hwnd);
        }
    }

    fn toggle_task_popout(&mut self, mon_idx: usize, popout: TaskPopout, x: f32, y: f32) {
        let close = self.taskbar.popout.as_ref() == Some(&popout) && self.hosts.get(mon_idx).is_some_and(|h| {
            h.popout_kind == PopoutKind::Tasks && h.popout_anim.to > 0.5 && h.popout_opened_at.elapsed().as_millis() > 450
        });
        // Hovering has usually opened it already; then a right click must not close it.
        if close && !self.config.taskbar.hover_preview {
            self.close_all_panels(mon_idx);
        } else {
            self.task_hover_muted = None;
            self.open_task_popout(mon_idx, popout, x, y);
        }
    }

    /// Changes the pinned apps.
    fn set_pins(&mut self, change: impl FnOnce(&mut Vec<String>) -> bool) {
        if !change(&mut self.config.taskbar.pinned) {
            return;
        }
        self.apps_changed();
    }

    /// Shows a changed pin or order now and writes it to the config shortly after.
    fn apps_changed(&mut self) {
        self.pins_unsaved = true;
        self.save_retries = 0;
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        self.rebuild_tasks();
        if let Some(win) = &mut self.settings_window { win.mark_dirty(); }
    }

    fn import_windows_pins(&mut self) {
        let found = services::tasks::windows_taskbar_pins();
        self.set_pins(|pins| {
            let before = pins.len();
            for target in found {
                if !pins.iter().any(|p| same_app(p, &target)) { pins.push(target); }
            }
            pins.len() != before
        });
    }

    fn handle_panel_wheel(&mut self, mon_idx: usize, delta: i16) {
        let Some(h) = self.hosts.get_mut(mon_idx).filter(|_| delta != 0) else { return };
        let step = -(delta.signum() as isize);
        if h.right_mode == RightPanelMode::Notifications || h.popout_kind == PopoutKind::Notifications {
            let last = notification_max_scroll(&self.notifications, &h.expanded_apps, h.notification_height);
            h.first_notification = h.first_notification.saturating_add_signed(step).min(last);
            h.hovered_panel_idx = None;
            h.panel_dirty = true;
        } else if h.popout_kind == PopoutKind::Tasks {
            if self.taskbar.scroll_popout(step) {
                h.hovered_panel_idx = None;
                h.panel_dirty = true;
            }
        } else if h.popout_kind == PopoutKind::Audio {
            if scroll_audio_apps(&mut self.audio, step) {
                // One that is still closing on another monitor shows the same list.
                for h in self.hosts.iter_mut().filter(|h| h.popout_kind == PopoutKind::Audio) {
                    h.hovered_panel_idx = None;
                    h.panel_dirty = true;
                }
            }
        } else if h.popout_kind == PopoutKind::Calendar {
            h.cal_month_offset += step as i32;
            h.hovered_panel_idx = None;
            h.panel_dirty = true;
        } else if h.dash_open && h.dashboard.tab() == 1 && h.dashboard.lyrics_open {
            let lines = self.lyrics.as_ref().and_then(|(_, l)| l.as_ref()).map_or(0, |l| l.lines.len());
            h.dashboard.lyrics_scroll = h.dashboard.lyrics_scroll.saturating_add_signed(step).min(lines.saturating_sub(1));
            h.panel_dirty = true;
        }
    }

    fn handle_bar_wheel(&mut self, mon_idx: usize, x: f32, y: f32, delta: i16) {
        let Some(h) = self.hosts.get(mon_idx) else { return };
        let (lx, ly) = (x - (h.desc.rect.left + h.bar_origin.0) as f32, y - (h.desc.rect.top + h.bar_origin.1) as f32);
        let (mon_w, mon_h, horizontal, hmon) = (h.desc.width() as f32, h.desc.height() as f32, h.bar_pos.is_horizontal(), h.desc.hmon);
        let on_ws = h.bar_hits.iter().any(|hr| matches!(hr.action, BarHitAction::Workspace(_)) && if horizontal {
            lx >= hr.rect.x - 12.0 && lx <= hr.rect.right() + 12.0
        } else {
            ly >= hr.rect.y - 12.0 && ly <= hr.rect.bottom() + 12.0
        });
        let on_kb = h.bar_hits.iter().any(|hr| {
            matches!(hr.action, BarHitAction::Status(PopoutKind::KeyboardLayout)) && hr.rect.contains(lx, ly)
        });
        if on_ws {
            if delta > 0 { self.motionwm_ctl.focus_prev_workspace(); } else { self.motionwm_ctl.focus_next_workspace(); }
        } else if on_kb {
            self.keyboard_ctl.cycle_layout(delta < 0);
        } else if (horizontal && lx < mon_w * 0.5) || (!horizontal && ly < mon_h * 0.5) {
            self.audio_ctl.delta_volume(if delta > 0 { 0.05 } else { -0.05 });
        } else {
            self.brightness_ctl.adjust(hmon, if delta > 0 { 5 } else { -5 });
        }
    }

    fn handle_panel_click(&mut self, mon_idx: usize, x: f32, y: f32, right: bool, double_click: bool) {
        let Some(h) = self.hosts.get_mut(mon_idx) else { return };
        if h.dash_open {
            let on_play = h.panel_point(x, y).is_some_and(|(u, v)| h.panel_hits.iter().any(|hit| {
                matches!(hit.action, PanelClickAction::MediaPlayPause) && hit.rect.contains(u, v)
            }));
            h.playback.pointer(on_play, false);
        }
        let Some(panel_origin) = h.panel_input_target else { return };
        let screen_pt = POINT { x: h.desc.rect.left + panel_origin.x.floor() as i32 + x as i32, y: h.desc.rect.top + panel_origin.y.floor() as i32 + y as i32 };
        let Some((x, y)) = h.panel_point(x, y) else { return };
        let Some((hit_index, hr)) = h.panel_hits.iter().position(|hr| hr.contains(x, y)).map(|i| (i, h.panel_hits[i].clone())) else { return };
        let slider_frac = |r: RectF| ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
        let is_toast = h.right_mode == RightPanelMode::Toast;
        match hr.action {
            PanelClickAction::AudioToggleMute => self.audio_ctl.toggle_mute(),
            PanelClickAction::AudioSetVolume => self.audio_ctl.set_volume(slider_frac(hr.rect)),
            PanelClickAction::MicToggleMute => self.audio_ctl.toggle_mic_mute(),
            PanelClickAction::MicSetVolume => self.audio_ctl.set_mic_volume(slider_frac(hr.rect)),
            PanelClickAction::AudioApps => self.audio_ctl.show_apps(self.audio.apps.is_none()),
            PanelClickAction::AppSetVolume(key) => self.audio_ctl.set_app_volume(key, slider_frac(hr.rect)),
            PanelClickAction::AppToggleMute(key) => self.audio_ctl.toggle_app_mute(key),
            PanelClickAction::MediaPrev => self.media_ctl.prev(),
            PanelClickAction::MediaPlayPause => self.media_ctl.play_pause(),
            PanelClickAction::MediaNext => self.media_ctl.next(),
            PanelClickAction::MediaSelectSession { app_id, occurrence } => self.media_ctl.select_session(app_id, occurrence),
            PanelClickAction::MediaCycleSession(delta) => self.media_ctl.cycle_session(delta),
            PanelClickAction::SessionAction(act) => { self.close_all_panels(mon_idx); perform_session_action(act); }
            PanelClickAction::NotifDismiss(id) => { if is_toast { self.close_all_panels(mon_idx); } self.notif_ctl.dismiss(id); }
            PanelClickAction::NotifClearAll => self.notif_ctl.clear_all(),
            PanelClickAction::TrayClick(idx) => if let Some(ic) = self.tray_icons.get(idx)
                && let Some(icon_rect) = h.panel_rect_to_screen(hr.rect)
            {
                dispatch_tray_click(mon_idx, ic, screen_pt, icon_rect, right, double_click);
            },
            PanelClickAction::DashTab(tab) if tab == SETTINGS_TAB => self.open_settings_window(mon_idx),
            PanelClickAction::DashTab(tab) => {
                let (mut entered_media, mut entered_perf) = (false, false);
                if let Some(hm) = self.hosts.get_mut(mon_idx) {
                    hm.hovered_panel_idx = None;
                    entered_media = tab == 1 && hm.dashboard.tab() != 1;
                    entered_perf = tab == 2 && hm.dashboard.tab() != 2;
                    hm.dashboard.select(tab);
                    hm.panel_dirty = true;
                }
                self.enter_dashboard_tab(tab, entered_media, entered_perf);
            }
            PanelClickAction::CalendarPrev | PanelClickAction::CalendarNext | PanelClickAction::CalendarToday => {
                if let Some(hm) = self.hosts.get_mut(mon_idx) {
                    hm.cal_month_offset = match hr.action {
                        PanelClickAction::CalendarPrev => hm.cal_month_offset - 1,
                        PanelClickAction::CalendarNext => hm.cal_month_offset + 1,
                        _ => 0,
                    };
                    hm.panel_dirty = true;
                }
            }
            PanelClickAction::OpenSettings(uri) => { self.close_all_panels(mon_idx); open_windows_settings(uri); }
            PanelClickAction::PowerProfile(mode) => {
                set_power_profile(mode, self.battery.plugged_in);
                self.handle_shell_event(ShellEvent::BatteryUpdated(read_battery_state()));
            }
            PanelClickAction::MediaSeek | PanelClickAction::MediaSeekArc { .. } => {
                if let Some(fraction) = hr.seek_fraction(x, y) { self.seek_media(fraction); }
            }
            PanelClickAction::AudioOutput(id) => self.audio_ctl.set_output(id),
            PanelClickAction::WifiSwitch => {
                let on = self.wifi_radio != Some(true);
                self.wifi_radio = Some(on);
                self.pending_wifi_radio = Some(on);
                self.radio_ctl.set(RadioSwitch::WiFi, on);
                self.move_switches();
                self.refit_popout(PopoutKind::Network);
            }
            PanelClickAction::BluetoothSwitch => {
                let on = !self.bluetooth.powered;
                self.bluetooth.powered = on;
                self.pending_bluetooth_radio = Some(on);
                self.radio_ctl.set(RadioSwitch::Bluetooth, on);
                self.mark_bars_dirty(true);
                self.move_switches();
                self.refit_popout(PopoutKind::Bluetooth);
            }
            PanelClickAction::KeepAwake => self.apply_keep_awake(!self.keep_awake),
            PanelClickAction::Setting(setting) => {
                if let Some(h) = self.hosts.get_mut(mon_idx) {
                    h.switch_anim.snap(0.);
                    h.switch_anim.set_target(1., 0.18, AnimCurve::Standard);
                    h.dashboard.switch_flip = Some((hit_index, 0.));
                    h.panel_dirty = true;
                }
                self.change_setting(setting, false);
            }
            PanelClickAction::SettingSlider(slider) => self.change_setting(slider.at(slider_frac(hr.rect)), false),
            PanelClickAction::ToggleStartup => {
                match services::startup::set_enabled(!self.startup_enabled, self.startup_method()) {
                    Ok(enabled) => {
                        self.startup_enabled = enabled;
                        if let Some(h) = self.hosts.get_mut(mon_idx) {
                            h.switch_anim.snap(0.);
                            h.switch_anim.set_target(1., 0.18, AnimCurve::Standard);
                            h.dashboard.switch_flip = Some((hit_index, 0.));
                        }
                        for h in &mut self.hosts { h.panel_dirty = true; }
                    }
                    Err(err) => {
                        eprintln!("Could not update Windows startup: {err}");
                        self.refresh_startup_state();
                        for h in &mut self.hosts { h.panel_dirty = true; }
                    }
                }
            }
            PanelClickAction::EditConfig => {
                self.close_all_panels(mon_idx);
                self.save_settings();
                let _ = std::process::Command::new("notepad.exe").arg(config_file_path()).spawn();
            }
            PanelClickAction::SettingsPage => self.open_settings_window(mon_idx),
            PanelClickAction::Screenshot => {
                self.close_all_panels(mon_idx);
                self.screenshot_at = Some(Instant::now() + Duration::from_millis(320));
            }
            PanelClickAction::NotifExpand(app) => {
                let is_popout = self.hosts.get_mut(mon_idx).is_some_and(|h| {
                    match h.expanded_apps.iter().position(|open| *open == app) {
                        Some(i) => { h.expanded_apps.remove(i); }
                        None => h.expanded_apps.push(app),
                    }
                    h.layout_notifications(&self.notifications, &self.config);
                    h.popout_kind == PopoutKind::Notifications
                });
                if is_popout { self.refit_popout(PopoutKind::Notifications); }
            }
            PanelClickAction::NotifDismissGroup(app) => {
                for item in self.notifications.iter().filter(|item| item.app_name == app) {
                    self.notif_ctl.dismiss(item.id);
                }
            }
            PanelClickAction::WifiConnect(ssid) => self.devices_ctl.connect_wifi(ssid),
            PanelClickAction::BluetoothDevice(id) => self.devices_ctl.toggle_bluetooth(id),
            PanelClickAction::LyricsToggle => if let Some(h) = self.hosts.get_mut(mon_idx) {
                h.dashboard.lyrics_open = !h.dashboard.lyrics_open;
                h.dashboard.lyrics_scroll = 0;
                h.hovered_panel_idx = None;
                h.panel_dirty = true;
            },
            PanelClickAction::LyricSeek(time) => {
                let duration = self.media.timeline.as_ref().map_or(0., |t| t.duration);
                if duration > 0. { self.seek_media((f64::from(time) / duration).clamp(0., 1.) as f32); }
            }
            PanelClickAction::ToggleBar => self.set_bar_enabled(!self.bar_enabled),
            PanelClickAction::RefreshTray => {
                if self.bar_enabled {
                    refresh_tray_icons();
                }
            }
            PanelClickAction::RestartShell => self.request_restart(),
            PanelClickAction::ExitShell => self.request_exit(),
            PanelClickAction::TaskFocus(hwnd) => { self.close_all_panels(mon_idx); services::tasks::activate(hwnd); }
            PanelClickAction::TaskClose(hwnd) => services::tasks::close(hwnd),
            PanelClickAction::TaskCloseAll(id) => {
                self.close_all_panels(mon_idx);
                let device = self.taskbar.popout_device.as_deref();
                if let Some(item) = self.taskbar.item_on(&id, device) {
                    for window in &item.windows { services::tasks::close(window.hwnd); }
                }
            }
            PanelClickAction::TaskActivate(id) => { self.close_all_panels(mon_idx); self.click_task(mon_idx, &id); }
            PanelClickAction::TaskLaunch(target) => { self.close_all_panels(mon_idx); services::tasks::launch(&target); }
            PanelClickAction::TaskPin(target) => {
                // Pinning must not move the button out from under the pointer.
                remember_order(&mut self.config.taskbar.order, &self.taskbar.items);
                self.set_pins(|pins| toggle_pin(pins, &target));
            }
            PanelClickAction::ImportPins => self.import_windows_pins(),
            PanelClickAction::SelectKeyboardLayout(hkl) => self.keyboard_ctl.select_layout(hkl),
            PanelClickAction::SettingsNav(_) | PanelClickAction::CloseSettings
            | PanelClickAction::ResetDefaults | PanelClickAction::OpenExternalUrl(_)
            | PanelClickAction::ToggleFastStartup => {}
        }
    }

    fn check_timers(&mut self, now: Instant) {
        // The dashboard it waited with is gone, so the keyboard goes back.
        if self.launcher.as_ref().is_some_and(LauncherWindow::is_waiting) && !self.hosts.iter().any(|h| h.dash_open) {
            self.close_launcher(true);
        }
        // An open panel reaches over the apps, so it is the one that could vanish behind them.
        self.hosts.iter().filter(|h| !h.panels_closed()).for_each(MonitorHost::stay_on_top);
        win_key::set_usable(self.bar_enabled && self.hosts.iter().any(|h| !h.is_fullscreen));
        if self.launcher_leaving.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.launcher_leaving = None;
        }
        if self.fullscreen_recheck_at.is_some_and(|deadline| now >= deadline) {
            self.fullscreen_recheck_at = None;
            if self.bar_enabled {
                self.refresh_fullscreen(false);
                if self.any_fullscreen() {
                    let fallback = now + FULLSCREEN_FALLBACK_RECHECK;
                    self.fullscreen_recheck_at = Some(self.fullscreen_recheck_at.map_or(fallback, |cur| cur.min(fallback)));
                }
            }
        }
        if self.input_reveal_retry_at.is_some_and(|dl| now >= dl) {
            self.input_reveal_retry_at = None;
        }
        if self.appbar_check.is_some_and(|deadline| now >= deadline) {
            if self.bar_enabled {
                self.ensure_appbars();
            } else {
                self.appbar_check = None;
            }
        }
        if self.taskbar_retry_at.is_some_and(|deadline| now >= deadline) {
            self.retry_windows_taskbar();
        }
        // Give the driver and compositor their temporary buffers back once every panel is closed.
        if self.gpu_trim_at.is_some_and(|deadline| now >= deadline) {
            self.gpu_trim_at = None;
            if self.hosts.iter().all(MonitorHost::panels_closed) {
                let mut released = false;
                for h in &mut self.hosts {
                    if h.tree.release_panel_surface().unwrap_or(false) {
                        released = true;
                    }
                    h.render_cache.trim_idle();
                    h.panel_rect = None;
                    h.panel_target_size = None;
                    h.panel_input_target = None;
                    h.sync_panel_input_hwnd(None);
                    h.panel_hits.clear();
                }
                self.fonts.trim_idle();
                services::gpu::stop();
                if released {
                    let _ = self.gfx.commit();
                }
                self.gfx.trim_gpu();
            }
        }
        if self.pending_rebuild_at.is_some_and(|deadline| now >= deadline) {
            self.pending_rebuild_at = None;
            if self.bar_enabled
                && let Err(err) = self.rebuild_monitors()
            {
                self.retry_device_recovery(err);
            }
        }
        if self.save_at.is_some_and(|deadline| now >= deadline) {
            self.save_settings();
        }
        if self.settings_saved_flash_at.is_some_and(|deadline| now >= deadline) {
            self.settings_saved_flash_at = None;
            self.settings_hub.saved_flash = 0.0;
            if let Some(win) = &mut self.settings_window {
                win.mark_dirty();
            }
        }
        if self.screenshot_at.is_some_and(|deadline| now >= deadline) {
            self.screenshot_at = None;
            open_windows_settings("ms-screenclip:");
        }
        let about_open = self.settings_window.is_some() && self.settings_hub.section == 6;
        let mut need_gauge_refresh = ((self.bar_enabled && self.any_mod_flags.has_sysmon()) || about_open)
            && now.duration_since(self.last_gauge_sample) >= Duration::from_secs(2);
        let mut need_network = false;
        services::gpu::want(self.hosts.iter().any(|h| h.dash_open && matches!(h.dashboard.tab(), 0 | 2)));
        let close_delay = Duration::from_millis(self.config.interaction.hover_close_delay_ms);
        let cursor_pt = std::cell::LazyCell::new(|| unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() { Some(pt) } else { None }
        });
        let popups_apart = self.config.bar.popup_place() != PanelPlace::Button;
        for i in 0..self.hosts.len() {
            let mut close_hover = false;
            let mut close_right = false;
            if let Some(h) = self.hosts.get_mut(i) {
                // Ground-truth cursor-outside check ONLY while a hover popout or dashboard is open
                // (zero polling when closed!). Catches fast mouse exits even if Windows drops WM_MOUSELEAVE.
                let hover_panel_open = (h.popout_anim.to > 0.5 && h.popout_kind != PopoutKind::None) || h.dash_open;
                if hover_panel_open && let Some(pt) = *cursor_pt {
                    let (lx, ly, pad) = ((pt.x - h.desc.rect.left) as f32, (pt.y - h.desc.rect.top) as f32, 12.0 * h.desc.scale());
                    let in_panel = h.panel_input_target.is_some_and(|r| {
                        lx >= r.x - pad && lx <= r.right() + pad && ly >= r.y - pad && ly <= r.bottom() + pad
                    });
                    let (mon_w, mon_h) = (h.desc.width() as f32, h.desc.height() as f32);
                    let in_edge = h.panel_input_target.is_some_and(|r| point_in_edge_strip(h.bar_pos, r, lx, ly, mon_w, mon_h, pad));
                    // A panel away from its button has to survive the way there.
                    let on_way = h.pointer_in_bar && if h.dash_open { h.bar_pos.is_horizontal() } else { popups_apart };
                    if h.dash_by_key && h.dash_open && !in_panel && !h.pointer_in_bar && mouse_pressed() {
                        h.dash_by_key = false;
                        h.dash_grace_until = None;
                        h.hover_close_at = Some(now);
                    }
                    h.dash_by_key &= !in_panel;
                    let in_trigger = on_way || if h.dash_open {
                        h.dash_by_key ||
                        h.dash_grace_until.is_some_and(|until| now < until) || in_edge
                            || (matches!(h.bar_pos, BarPosition::Left | BarPosition::Right)
                                && h.panel_input_target.is_some_and(|r| lx >= r.x - pad && lx <= r.right() + pad && ly >= 0.0 && ly <= r.y + pad))
                    } else {
                        let on_mod = h.pointer_in_bar && h.hovered_bar_idx.and_then(|idx| h.bar_hits.get(idx)).is_some_and(|hr| match hr.action {
                            BarHitAction::ActiveWindow => h.popout_kind == PopoutKind::ActiveWindow,
                            BarHitAction::TrayOverflow => h.popout_kind == PopoutKind::TrayOverflow,
                            BarHitAction::Clock => h.popout_kind == PopoutKind::Calendar,
                            BarHitAction::Notifications => h.popout_kind == PopoutKind::Notifications,
                            BarHitAction::Task(_) | BarHitAction::TaskOverflow(_) => h.popout_kind == PopoutKind::Tasks,
                            BarHitAction::Status(k) => k == h.popout_kind,
                            _ => false,
                        });
                        on_mod || in_edge
                    };
                    if in_panel || in_trigger {
                        h.hover_close_at = None;
                    } else {
                        h.pointer_in_panel = false;
                        h.hover_close_at.get_or_insert(now + close_delay);
                    }
                }
                if let Some(dl) = h.hover_close_at {
                    if !hover_panel_open { h.hover_close_at = None; }
                    else if now >= dl { close_hover = true; h.hover_close_at = None; }
                }
                if h.osd_close_at.is_some_and(|dl| now >= dl) { close_right = true; h.osd_close_at = None; }
                if h.toast_close_at.is_some_and(|dl| now >= dl) { close_right = true; h.toast_close_at = None; }
                if h.dash_open && !h.is_fullscreen && matches!(h.dashboard.tab(), 0 | 2) && now.duration_since(self.last_gauge_sample) >= Duration::from_secs(1) {
                    need_gauge_refresh = true;
                    need_network |= h.dashboard.tab() == 2;
                }
            }
            if close_hover {
                self.close_all_panels(i);
            } else if close_right && let Some(h) = self.hosts.get_mut(i) {
                h.right_anim.set_target(0.0, 0.22, AnimCurve::Standard);
                h.clip_dirty = true;
            }
        }
        if !self.settings_viz_live() && self.settings_ws_preview_live() {
            let elapsed = now.duration_since(self.last_settings_viz_frame);
            let interval = if self.settings_hub.ws_anim_trail.is_active() {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(60)
            };
            if elapsed >= interval {
                self.last_settings_viz_frame = now;
                let changed = self.settings_hub.step_ws_preview(
                    elapsed.as_secs_f32(),
                    self.config.bar.ws_anim(),
                    self.config.bar.workspace_trail,
                );
                if changed
                    && let Some(win) = &mut self.settings_window
                {
                    win.mark_dirty();
                }
            }
        }
        let watch = self.popout_open(PopoutKind::Audio);
        if watch != self.watching_app_volumes {
            self.watching_app_volumes = watch;
            self.audio_ctl.watch_apps(watch);
        }
        self.check_task_press(now);
        self.check_auto_hide(now);
        if need_gauge_refresh {
            self.last_gauge_sample = now;
            let _ = self.gauge_request.try_send((false, need_network));
        }
    }

    fn render_dirty(&mut self, dt: f32) -> Result<(bool, bool)> {
        let now = Instant::now();
        let viz_elapsed = now.duration_since(self.last_bar_media_frame);
        let bar_viz_due = viz_elapsed >= BAR_VIZ_MIN_INTERVAL
            || self.hosts.iter().any(|h| h.bar_dirty);
        let settings_viz_elapsed = now.duration_since(self.last_settings_viz_frame);
        let settings_viz_due = self.settings_viz_live()
            && settings_viz_elapsed >= Duration::from_millis(16);
        let dash_media_live = self.hosts.iter().any(|h| h.is_live_media_only(self.media.playing));

        let any_viz_rect = self.hosts.iter().any(|h| !h.is_fullscreen && h.tree.has_viz_rect());
        if self.spectrum_needed() {
            // Only drain peak-latched bands when a consumer will step this frame
            // (prevents skipped frames or hidden standalone visualizers from discarding peaks).
            if (bar_viz_due && any_viz_rect) || settings_viz_due || dash_media_live || !self.viz_animating {
                self.read_spectrum();
            }
        } else {
            self.spectrum_bands.clear();
        }
        if settings_viz_due {
            self.last_settings_viz_frame = now;
            let bar_cfg = &self.config.bar;
            self.settings_hub.viz_preview.step_preview(
                &self.spectrum_bands,
                settings_viz_elapsed.as_secs_f32().clamp(0.001, 0.05),
                bar_cfg.viz_bars,
                bar_cfg.viz_reactivity_kind(),
                bar_cfg.viz_sensitivity,
                self.media.art_bgra.as_ref(),
            );
            if let Some(win) = &mut self.settings_window {
                win.mark_dirty();
            }
        }
        let snap = RenderSnapshot {
            palette: &self.palette,
            wall_luminance: self.wall_luminance,
            config: &self.config,
            motionwm: &self.motionwm,
            audio: &self.audio,
            media: &self.media,
            network: &self.network,
            bluetooth: &self.bluetooth,
            battery: &self.battery,
            lock_keys: &self.lock_keys,
            keyboard_layout: &self.keyboard_layout,
            weather: &self.weather,
            gauges: &self.gauges,
            notifications: &self.notifications,
            tray_icons: &self.tray_icons,
            tasks: &self.taskbar,
            active_icon: self.motionwm.focused_window.as_ref().and_then(|w| {
                // Store apps all run in the same host process; the taskbar knows their own icon.
                let own = self.task_windows.iter().find(|t| t.hwnd == w.handle)
                    .and_then(|t| self.task_icons.get(&t.target)).and_then(Option::as_ref);
                own.or_else(|| self.window_icons.iter().find(|i| i.matches(w)).map(|i| &i.bgra))
            }),
            active_preview: self.active_preview.as_ref(),
            brightness_pct: self.brightness_pct,
            wifi_radio: self.wifi_radio,
            keep_awake: self.keep_awake,
            startup_enabled: self.startup_enabled,
            wifi: &self.wifi_networks,
            bluetooth_devices: &self.bluetooth_devices,
            // Never the lyrics of the track before this one.
            lyrics: self.lyrics.as_ref()
                .filter(|(key, _)| {
                    self.config.media.lyrics
                        && self.media.active
                        && key.title == self.media.title
                        && key.artist == self.media.artist
                })
                .and_then(|(_, lyrics)| lyrics.as_ref()),
            spectrum: &self.spectrum_bands,
        };

        let viz_dt = viz_elapsed.as_secs_f32().clamp(0.001, 0.05);
        // Two hops that die out. The last frame still lists them, to land exactly.
        let reach = self.config.taskbar.icon_size_dp * 0.42;
        let jumps: Vec<(String, f32)> = self.task_jumps.iter().map(|(id, since)| {
            let t = (now.duration_since(*since).as_secs_f32() / JUMP_S).min(1.0);
            (id.clone(), reach * (t * std::f32::consts::TAU).sin().abs() * (1.0 - t))
        }).collect();
        self.task_jumps.retain(|(_, since)| now.duration_since(*since).as_secs_f32() < JUMP_S);
        let (any_animating, any_viz_animating, painted_viz) =
            Self::render_hosts(&mut self.hosts, &self.gfx, &self.fonts, &snap, dt, viz_dt, bar_viz_due, &jumps)?;
        let any_animating = any_animating || !self.task_jumps.is_empty();
        if painted_viz {
            self.last_bar_media_frame = now;
        }
        if let Some(win) = &mut self.settings_window
            && win.is_dirty()
        {
            let fonts = &self.fonts;
            let cache = &self.settings_cache;
            let hub = &mut self.settings_hub;
            win.render_with(|dc, off, w_px, h_px, scale, hits| {
                draw_settings_hub(dc, off, fonts, cache, &snap, hub, w_px, h_px, scale, hits)
            })?;
            self.settings_hub.hovered = win.hovered_idx();
            win.set_max_scroll_px(self.settings_hub.max_scroll_px);
            self.gfx.commit()?;
        }
        if let Some(win) = &mut self.launcher
            && win.is_dirty()
        {
            let loading = self.launcher_apps.is_none();
            win.render(&self.gfx, &self.launcher_state, |dc, off, layout| draw_launcher(
                dc, off, &self.fonts, &self.settings_cache, &self.palette, &self.launcher_state, &self.task_icons, loading, layout,
            ))?;
            self.gfx.commit()?;
        }
        // After rendering, which is what notices a dashboard has closed.
        self.sync_spectrum();
        if self.active_preview.is_some() && !self.hosts.iter().any(|h| matches!(h.popout_kind, PopoutKind::ActiveWindow | PopoutKind::Tasks)) {
            self.active_preview = None;
        }
        Ok((any_animating, any_viz_animating))
    }

    fn render_hosts(
        hosts: &mut [MonitorHost], gfx: &GraphicsEngine, fonts: &FontEngine,
        snap: &RenderSnapshot<'_>, dt: f32, viz_dt: f32, bar_viz_due: bool, jumps: &[(String, f32)],
    ) -> Result<(bool, bool, bool)> {
        let mut any_animating = false;
        let mut any_viz_animating = false;
        let mut painted_viz = false;
        let mut needs_commit = false;
        let has_audio_energy = snap.spectrum.iter().any(|&v| v.is_finite() && v > 0.012);
        for h in hosts.iter_mut() {
            needs_commit |= h.visibility_dirty || h.pending_input_reveal;
            if h.is_fullscreen {
                continue;
            }
            let bar_was_dirty = h.bar_dirty;
            let mut bar_motion = h.bar_dirty;
            let mut tray_motion = false;
            let mut dock_motion = h.bar_dirty;
            let mut opacity_changed = false;
            let mut update_left = 0;
            let mut update_part = None;
            if dt > 0.0 {
                for channel in &mut h.bar_feedback {
                    bar_motion |= channel.step(dt);
                }
                if h.hide_anim.step(dt) {
                    h.slide_bar()?;
                    dock_motion = true;
                    h.clip_dirty |= h.right_mode != RightPanelMode::None;
                }
                dock_motion |= h.dock_amount.step(dt) || h.dock_moving || !jumps.is_empty();
                let gap = h.dock_target - h.dock_pos;
                h.dock_pos += gap * (1.0 - (-dt / 0.045).exp());
                let dash_x = h.dash_target_x(snap.config);
                if h.dash_anim.value < 0.01 {
                    if h.dash_x_anim.value != dash_x {
                        h.dash_x_anim.snap(dash_x);
                        h.place_top_trigger(dash_x);
                    }
                } else if (h.dash_x_anim.to - dash_x).abs() > 0.5 {
                    // Opened from another button, or moved in the settings.
                    h.dash_x_anim.set_target(dash_x, 0.34, AnimCurve::ExpressiveDefaultSpatial);
                    h.place_top_trigger(dash_x);
                }
                h.clip_dirty |= h.dash_x_anim.step(dt);
                if h.dash_anim.step(dt) {
                    h.clip_dirty = true;
                }
                let playback_changed = h.playback.step(dt) && h.dash_open;
                h.panel_dirty |= h.dashboard.step(dt);
                h.panel_dirty |= h.switch_anim.step(dt);
                if let Some((index, _)) = h.dashboard.switch_flip {
                    h.dashboard.switch_flip = (h.dash_open && h.switch_anim.active)
                        .then_some((index, h.switch_anim.value));
                }
                if h.hover_fade.step(dt) {
                    tray_motion = h.popout_kind == PopoutKind::TrayOverflow;
                    h.panel_dirty |= !tray_motion;
                }
                if step_all([
                    &mut h.popout_anim, &mut h.popout_x_anim, &mut h.popout_y_anim,
                    &mut h.popout_w_anim, &mut h.popout_h_anim,
                ], dt) {
                    h.clip_dirty = true;
                }
                opacity_changed = h.popout_content.step(dt);
                if h.right_anim.step(dt) {
                    h.clip_dirty = true;
                }
                // Reveal an already-painted panel. Start its live content as
                // it reaches the screen, keeping the fast part of the entrance
                // and tab slides free of repeated surface uploads.
                let moving_page = h.dash_open && (h.dash_anim.value < 0.98 || h.dashboard.active());
                let gauges_changed = !moving_page
                    && step_all([&mut h.cpu_anim, &mut h.ram_anim, &mut h.disk_anim, &mut h.gpu_anim], dt)
                    && h.dash_open && matches!(h.dashboard.tab(), 0 | 2);
                let mut playing = h.dash_open && !moving_page && h.dashboard.tab() <= 1 && snap.media.playing;
                if playing {
                    h.viz_phase += dt;
                    if h.dashboard.tab() == 1 && snap.spectrum.is_empty() {
                        let peak = sample_output_peak();
                        let tau = if peak > h.audio_peak { 0.032 } else { 0.16 };
                        h.audio_peak += (peak - h.audio_peak) * (1.0 - (-dt / tau).exp());
                    }
                    if h.dashboard.tab() == 0 {
                        // Other reasons to wake up must not make the slow wave paint more often.
                        h.overview_wait -= dt;
                        playing = h.overview_wait <= 0.002;
                        if playing { h.overview_wait = OVERVIEW_FRAME_INTERVAL.as_secs_f32(); }
                    }
                }
                if gauges_changed || playback_changed || playing {
                    if !h.panel_dirty {
                        update_left = h.dashboard.overview_update_left(gauges_changed);
                        update_part = match (gauges_changed, playing, playback_changed) {
                            (false, true, false) => Some(h.dashboard.overview_playing_part(snap.media.art_bgra.is_some())),
                            (true, false, false) => Some(h.dashboard.overview_meters_part()),
                            _ => None,
                        };
                    }
                    h.panel_dirty = true;
                } else if h.companion_wait_ms() == 0 {
                    h.panel_dirty = true;
                }
            }

            if !h.dash_anim.active && h.dash_anim.value < 0.01 {
                h.dash_open = false;
            }
            if !h.popout_anim.active && h.popout_anim.value < 0.01 {
                h.popout_kind = PopoutKind::None;
                h.hovered_tray_idx = None;
            }
            if !h.right_anim.active && h.right_anim.value < 0.01 {
                h.right_mode = RightPanelMode::None;
                h.osd_close_at = None;
                h.toast_close_at = None;
                h.active_toast = None;
            }

            needs_commit |= bar_motion || dock_motion || h.clip_dirty || h.panel_dirty || opacity_changed || tray_motion;
            if h.bar_dirty {
                let (_, _, compact, mods) =
                    snap.config.resolved_monitor(&h.desc.device_name, h.desc.is_portrait());
                let (surf_w, surf_h) = h.bar_surface_size;
                h.tree.ensure_bar_size(surf_w, surf_h)?;
                let dev_name = &h.desc.device_name;
                let scale = h.desc.scale();
                // DWM owns the workspace animation and can run it while the
                // UI thread sleeps. Sample its previous trajectory only when
                // we need a new layout or a mid-flight retarget.
                let now = Instant::now();
                h.ws_trail.step(now.duration_since(h.ws_sample).as_secs_f32());
                h.ws_sample = now;
                let prev_hits = h.bar_hits.len();
                let ws_trail = &mut h.ws_trail;
                let bar_hits = &mut h.bar_hits;
                let cache = &h.render_cache;
                cache.begin_dock();
                h.tree.draw_bar_with(fonts, |dc, off, layers| {
                    draw_bar_for_position(
                        dc, off, fonts, cache, snap, dev_name, surf_w as f32, surf_h as f32, scale, compact, mods,
                        ws_trail, Some(layers), bar_hits,
                    )
                })?;
                let zoom = snap.config.taskbar.hover_zoom;
                h.tree.set_dock(gfx, cache.take_dock(), DockLook::of(snap), zoom, h.bar_pos.is_horizontal(), |dc, off, icon, dst| {
                    paint_dock_icon(dc, off, fonts, cache, snap, icon, dst)
                })?;
                if h.bar_hits.len() != prev_hits {
                    h.hovered_bar_idx = None;
                    h.bar_feedback.clear();
                }
                let ox = h.desc.rect.left + h.bar_origin.0;
                let oy = h.desc.rect.top + h.bar_origin.1;
                let to_screen_rect = |r: RectF| (
                    ox + r.x.floor() as i32,
                    oy + r.y.floor() as i32,
                    ox + r.right().ceil() as i32,
                    oy + r.bottom().ceil() as i32,
                );
                let mut tray_rects = Vec::new();
                let mut tray_anchor = None;
                for hr in &h.bar_hits {
                    match hr.action {
                        BarHitAction::TrayIcon(idx) => {
                            if let Some(ic) = snap.tray_icons.get(idx) {
                                let sr = to_screen_rect(hr.rect);
                                tray_rects.push((ic.hwnd, ic.uid, ic.guid, sr));
                                tray_anchor.get_or_insert(sr);
                            }
                        }
                        BarHitAction::TrayOverflow => {
                            tray_anchor = Some(to_screen_rect(hr.rect));
                        }
                        _ => {}
                    }
                }
                update_tray_icon_rects(h.mon_idx, &tray_rects, tray_anchor);
                h.bar_dirty = false;
                let slots = h.bar_hits.iter().filter(|hr| matches!(hr.action, BarHitAction::Task(_))).map(|hr| hr.rect).collect();
                file_drop::set_slots(h.mon_idx, slots);
            }

            if bar_motion {
                h.tree.move_bar(gfx, &h.ws_trail, &h.bar_feedback)?;
            }

            if dock_motion {
                let gliding = h.tree.move_dock(h.bar_pos, &DockMotion {
                    pointer: h.dock_pos, amount: h.dock_amount.value, zoom: snap.config.taskbar.hover_zoom,
                    dt: dt.max(0.001), jumps,
                })?;
                h.dock_moving = gliding || (h.dock_amount.value > 0.01 && (h.dock_target - h.dock_pos).abs() > 0.3);
            }

            // Dedicated tiny visualizer overlay (never triggers bar_dirty or full-bar repaints).
            let has_standalone_viz = h.mod_flags.has_visualizer();
            let viz_signal_live = snap.media.playing || (has_standalone_viz && has_audio_energy);
            let hide_silent_cfg = has_standalone_viz && snap.config.bar.viz_hide_when_silent;
            let viz_waiting_hide = hide_silent_cfg && h.viz_state.is_audible();
            let viz_active = viz_signal_live || !h.viz_state.is_settled_silent() || viz_waiting_hide;
            let viz_has_rect = h.tree.has_viz_rect() && !h.bar_out_of_sight();
            let viz_needs_step = (viz_has_rect && (viz_active || bar_was_dirty))
                || (hide_silent_cfg && (viz_waiting_hide || !h.viz_state.is_settled_silent()));
            if viz_needs_step && (bar_viz_due || bar_was_dirty) {
                let bcfg = &snap.config.bar;
                h.viz_state.step(
                    snap.spectrum,
                    viz_dt,
                    bcfg.viz_bars,
                    bcfg.viz_reactivity_kind(),
                    bcfg.viz_sensitivity,
                    viz_signal_live,
                    snap.media.art_bgra.as_ref(),
                );
                if viz_has_rect {
                    let scale = h.desc.scale();
                    let horiz = h.tree.viz_is_horizontal();
                    let cache = &h.render_cache;
                    let viz_state = &h.viz_state;
                    if h.tree.paint_viz(|dc, _off, local| {
                        bar_visualizer::draw_bar_visualizer(
                            dc,
                            cache,
                            local,
                            scale,
                            horiz,
                            bcfg.viz_style_kind(),
                            bcfg.viz_color_kind(),
                            bcfg.viz_bars,
                            bcfg.viz_peak_hold,
                            bcfg.viz_glow,
                            viz_state,
                            snap.palette,
                        )
                    })? {
                        needs_commit = true;
                        painted_viz = true;
                    }
                } else {
                    // Advance the timer reference even when hidden so silence_secs steps accurately.
                    painted_viz = true;
                }
            }
            if hide_silent_cfg {
                let audible_now = viz_signal_live || h.viz_state.is_audible();
                if audible_now != h.viz_was_audible {
                    h.viz_was_audible = audible_now;
                    h.bar_dirty = true;
                    any_animating = true;
                }
            }
            let still_waiting_hide = hide_silent_cfg && h.viz_state.is_audible();
            if (viz_has_rect && (viz_signal_live || !h.viz_state.is_settled_silent()))
                || still_waiting_hide
            {
                any_viz_animating = true;
            }

            if h.clip_dirty || h.panel_dirty || opacity_changed || tray_motion {
                let content = PopoutContent {
                    tray_icons: snap.tray_icons.len(),
                    preview_aspect: h.preview_aspect,
                    audio_outputs: snap.audio.outputs.len(),
                    audio_apps: audio_app_rows(snap.audio),
                    wifi_switch: snap.wifi_radio.is_some(),
                    wifi_rows: wifi_rows(snap.wifi, snap.wifi_radio),
                    bluetooth_rows: bluetooth_rows(snap.bluetooth_devices, snap.bluetooth.powered),
                    keyboard_layouts: snap.keyboard_layout.layouts.len(),
                    notification_height: h.notification_height,
                    task_rows: snap.tasks.popout_rows(),
                    task_preview: snap.tasks.popout_preview().is_some(),
                    task_actions: matches!(snap.tasks.popout, Some(TaskPopout::App(_))),
                };
                let FrameLayout {
                    attached, spec, panel_rect, final_target_rect, target_size: target_sz,
                    glass_opacity, content_opacity, slide_progress: slide_prog,
                    slot, side, nudge_dir,
                } = h.compute_frame_spec(snap.config, content);
                let target_changed = h.panel_target_size != target_sz;
                if h.bar_borderless {
                    if h.clip_dirty || h.panel_rect != panel_rect || h.attached != attached || target_changed || opacity_changed {
                        h.clip_dirty = false;
                        h.attached = attached;
                        h.panel_rect = panel_rect;
                        h.panel_target_size = target_sz;
                        h.floating_panel_xform = panel_rect.map(|_| (slide_prog, nudge_dir));
                        match &attached {
                            Some(panel) => h.tree.set_attached_panel(gfx, panel, content_opacity, spec.fillet_r, spec.panel_r)?,
                            None => h.tree.set_floating_panel_bounds(
                                panel_rect,
                                slide_prog,
                                glass_opacity,
                                content_opacity,
                                nudge_dir,
                                spec.panel_r,
                            )?,
                        }
                        if target_changed {
                            update_left = 0;
                            h.panel_dirty = true;
                        }
                    }
                } else {
                    h.floating_panel_xform = None;
                    if h.clip_dirty {
                        h.tree.update_clip(gfx, &spec, panel_rect)?;
                        h.clip_dirty = false;
                    }
                    if h.panel_rect != panel_rect || target_changed || opacity_changed {
                        h.panel_rect = panel_rect;
                        h.panel_target_size = target_sz;
                        h.tree.set_panel_bounds(panel_rect, target_sz, content_opacity, slide_prog, side)?;
                        if target_changed {
                            update_left = 0;
                            h.panel_dirty = true;
                        }
                    }
                }
                // Position the Win32 input catcher ONCE at final target rect (never 60x/s SetWindowPos!)
                if h.panel_input_target != final_target_rect {
                    h.panel_input_target = final_target_rect;
                    h.sync_panel_input_hwnd(final_target_rect);
                }
                if h.panel_dirty {
                    if let Some((tw, th)) = target_sz {
                        if tw > 16.0 && th > 16.0 && slot != ActivePanelSlot::None {
                            let scale = h.desc.scale();
                            let right_mode = h.right_mode;
                            let pop_kind = h.popout_kind;
                            let hov_tray = h.hovered_tray_idx;
                            let hov_panel = h.hovered_panel_idx;
                            let hover = if slot == ActivePanelSlot::Popout && pop_kind == PopoutKind::TrayOverflow {
                                render::draw::Hover::default()
                            } else {
                                render::draw::Hover {index: hov_panel, strength: h.hover_fade.value}
                            };
                            let cal_off = h.cal_month_offset;
                            let viz = h.viz_phase;
                            let peak = h.audio_peak;
                            let s_cpu = h.cpu_anim.value;
                            let s_ram = h.ram_anim.value;
                            let s_disk = h.disk_anim.value;
                            let s_gpu = h.gpu_anim.value;
                            let toast_ref = h.active_toast.as_ref();
                            let switch = h.switch_anim.value;
                            let panel_hits = &mut h.panel_hits;
                            panel_hits.clear();
                            if slot == ActivePanelSlot::Dashboard && h.dashboard.active() {
                                h.tree.slide_dashboard(gfx, &h.dashboard, snap.palette.primary, panel_hits, |dc, off, page, hits| {
                                    draw_dashboard_panel(dc, off, 0, fonts, snap, page, &h.render_cache, &h.playback,
                                        cal_off, viz, peak, s_cpu, s_ram, s_disk, s_gpu, None, hits)
                                })?;
                            } else {
                                h.tree.draw_panel_part((tw, th), update_left, update_part, |dc, off, left| match slot {
                                    ActivePanelSlot::Dashboard => draw_dashboard_panel(
                                        dc, off, left, fonts, snap, &h.dashboard, &h.render_cache, &h.playback,
                                        cal_off, viz, peak, s_cpu, s_ram, s_disk, s_gpu, hov_panel, panel_hits,
                                    ),
                                    ActivePanelSlot::Right => match right_mode {
                                        RightPanelMode::Osd(k) => draw_osd_panel(dc, off, fonts, snap, k, tw, th, scale),
                                        RightPanelMode::Session => draw_session_panel(dc, off, fonts, snap, tw, th, scale, switch, hover, panel_hits),
                                        RightPanelMode::Notifications => draw_notifications_panel(dc, off, fonts, &h.render_cache, snap, None, &h.expanded_apps, h.first_notification, tw, th, scale, hover, panel_hits),
                                        RightPanelMode::Toast => draw_notifications_panel(dc, off, fonts, &h.render_cache, snap, toast_ref, &[], 0, tw, th, scale, hover, panel_hits),
                                        RightPanelMode::None => Ok(()),
                                    },
                                    ActivePanelSlot::Popout => {
                                        if pop_kind == PopoutKind::Calendar {
                                            draw_calendar_panel(dc, off, fonts, snap, tw, th, tw / render::draw::popout_size(pop_kind, content).0, cal_off, hov_panel, panel_hits)
                                        } else if pop_kind == PopoutKind::Notifications {
                                            draw_notifications_panel(
                                                dc, off, fonts, &h.render_cache, snap, None, &h.expanded_apps,
                                                h.first_notification, tw, th, scale, hover, panel_hits,
                                            )
                                        } else {
                                            draw_popout_panel(
                                                dc, off, fonts, &h.render_cache, snap, pop_kind, tw, th,
                                                tw / render::draw::popout_size(pop_kind, content).0,
                                                hov_tray, switch, hover, panel_hits,
                                            )
                                        }
                                    }
                                    ActivePanelSlot::None => Ok(()),
                                })?;
                            }
                            h.panel_dirty = false;
                        }
                    } else {
                        h.panel_hits.clear();
                        h.panel_dirty = false;
                    }
                }
                let tray_tile = if slot == ActivePanelSlot::Popout && h.popout_kind == PopoutKind::TrayOverflow {
                    h.hovered_panel_idx.and_then(|i| h.panel_hits.get(i)).map(|hit| hit.rect)
                } else {
                    None
                };
                h.tree.highlight_tray(gfx, tray_tile, snap.palette.primary, h.hover_fade.value)?;
            }

            if h.is_animating(snap.media.playing) {
                any_animating = true;
            }
        }
        if needs_commit {
            gfx.commit()?;
            for h in hosts {
                h.visibility_dirty = false;
                if h.pending_input_reveal && !h.is_fullscreen {
                    h.pending_input_reveal = false;
                    set_monitor_input_hidden(h.mon_idx, false);
                    show_input_hwnd(h.bar_input_hwnd, None);
                    if !h.bar_pos.is_horizontal() {
                        show_input_hwnd(h.top_trigger_hwnd, None);
                    }
                    if h.panel_input_target.is_some() {
                        h.sync_panel_input_hwnd(h.panel_input_target);
                    }
                }
            }
        }
        Ok((any_animating, any_viz_animating, painted_viz))
    }

    fn next_wait_ms(&self, now: Instant) -> u32 {
        let mut wait = if self.bar_enabled {
            ms_until_next_clock_tick(self.config.bar.clock_show_seconds)
        } else {
            60_000
        };
        let deadlines = [
            self.appbar_check, self.taskbar_retry_at, self.fullscreen_recheck_at, self.device_recovery_retry_at,
            self.input_reveal_retry_at, self.gpu_trim_at, self.pending_rebuild_at, self.save_at,
            self.screenshot_at, self.settings_saved_flash_at, self.launcher_leaving.as_ref().map(|(_, until)| *until),
        ];
        for deadline in deadlines.into_iter().flatten()
        {
            wait = wait.min((deadline.saturating_duration_since(now).as_millis() as u32).max(1));
        }
        if (self.bar_enabled && self.any_mod_flags.has_sysmon())
            || (self.settings_window.is_some() && self.settings_hub.section == 6)
        {
            wait = wait.min(2000);
        }
        if self.settings_viz_live() {
            wait = wait.min(16);
        } else if self.settings_ws_preview_live() {
            wait = wait.min(if self.settings_hub.ws_anim_trail.is_active() { 16 } else { 60 });
        }
        if self.viz_animating {
            return 0;
        } else if self.bar_has_standalone_viz() && !self.audio.muted && self.audio.volume > 0.0 {
            // Lightweight onset probe while unmuted & silent so non-SMTC audio wakes cleanly.
            wait = wait.min(100);
        }
        if self.task_press.is_some() {
            wait = wait.min(150);
        }
        if self.device_recovery_retry_at.is_some() {
            return wait;
        }
        for h in &self.hosts {
            if h.bar_dirty || h.is_animating(self.media.playing) {
                return 0;
            }
            if h.auto_hides && !h.bar_hidden && !h.is_fullscreen {
                wait = wait.min(150);
            }
            for dl in [h.hover_close_at, h.osd_close_at, h.toast_close_at].into_iter().flatten() {
                let rem = dl.saturating_duration_since(now).as_millis() as u32;
                wait = wait.min(rem.max(1));
            }
            if h.dash_open {
                wait = wait.min(120).min(h.companion_wait_ms());
                if h.is_live_media_only(self.media.playing) {
                    let frame = if h.dashboard.tab() == 0 { OVERVIEW_FRAME_INTERVAL } else { MEDIA_FRAME_INTERVAL };
                    wait = wait.min(frame.as_millis() as u32);
                }
            } else if h.popout_anim.to > 0.5 && h.popout_kind != PopoutKind::None {
                wait = wait.min(120);
            }
        }
        wait
    }

    fn drain_all_queues(&mut self, events: &mut Vec<ShellEvent>) {
        // Pump Win32 messages
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // Drain UI WndProc messages
        let ui_msgs: Vec<QueuedUiMsg> = UI_QUEUE.with(|q| q.borrow_mut().drain(..).collect());
        let signals = fullscreen::take_signals();
        // One probe covers the whole batch, including every HWND's display broadcast.
        if ui_msgs.iter().any(|m| matches!(m.msg, UiMsg::DisplayChanged)) {
            self.handle_ui_msg(UiMsg::DisplayChanged);
        } else if signals & fullscreen::PROBE != 0 || ui_msgs.iter().any(|m| matches!(m.msg, UiMsg::FullscreenProbe)) {
            self.handle_ui_msg(UiMsg::FullscreenProbe);
        }
        if signals & fullscreen::FOREGROUND != 0 || ui_msgs.iter().any(|m| matches!(m.msg, UiMsg::ForegroundChanged)) {
            self.handle_ui_msg(UiMsg::ForegroundChanged);
        } else if signals & fullscreen::TASKBAR != 0 {
            win_taskbar::reassert();
        }
        let generation = UI_TOPOLOGY_GENERATION.load(Ordering::Acquire);
        for queued in ui_msgs {
            if matches!(
                queued.msg,
                UiMsg::DisplayChanged | UiMsg::FullscreenProbe | UiMsg::ForegroundChanged
            ) {
                continue;
            }
            if queued.generation < generation && queued.msg.is_host_input() {
                continue;
            }
            self.handle_ui_msg(queued.msg);
        }
        // Drain persistent control-host events (hotkeys, CLI IPC, taskbar tray menu) without loss.
        for ev in self.control_host.drain_events() {
            self.handle_shell_event(ev);
        }
        // Drain background service events
        events.clear();
        self.bus.drain(events);
        for ev in events.drain(..) {
            self.handle_shell_event(ev);
        }
        self.process_settings_window_events();
    }

    fn run_forever(mut self) -> Result<bool> {
        let mut events = Vec::with_capacity(64);
        let mut last_tick = Instant::now();
        let mut was_animating = false;
        let mut was_vsync = false;
        let mut last_minute = current_clock_key(self.config.bar.clock_show_seconds);

        while !SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
            self.drain_all_queues(&mut events);
            if SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
                break;
            }
            let now = Instant::now();
            self.check_timers(now);

            let ck = current_clock_key(self.config.bar.clock_show_seconds);
            if ck != last_minute {
                last_minute = ck;
                self.handle_shell_event(ShellEvent::ClockTick);
            }

            let raw_dt = now.duration_since(last_tick).as_secs_f32();
            last_tick = now;
            // When waking from idle into a brand-new animation, step one exact display refresh
            // interval (supports 60Hz, 120Hz, 144Hz, 240Hz automatically!) for zero frame-0 lag.
            let dt = if !was_animating && self.hosts.iter().any(|h| h.is_animating(self.media.playing)) {
                get_refresh_interval_s()
            } else {
                raw_dt.clamp(0.001, 0.05)
            };

            let mut animating = false;
            let mut viz_animating = false;
            if self.device_recovery_retry_at.is_none() {
                match self.render_dirty(dt) {
                    Ok((a, va)) => {
                        self.input_reveal_retry_at = None;
                        self.input_reveal_failures = 0;
                        animating = a;
                        viz_animating = va;
                        self.viz_animating = va;
                    }
                    Err(e) if is_device_lost_err(&e) || self.gfx.is_device_lost() => {
                        self.input_reveal_retry_at = None;
                        self.input_reveal_failures = 0;
                        self.device_recovery_retry_at = Some(now);
                    }
                    Err(err) => {
                        if self.hosts.iter().any(|h| h.pending_input_reveal && !h.is_fullscreen) {
                            self.input_reveal_failures = self.input_reveal_failures.saturating_add(1);
                            if self.input_reveal_failures >= 3 {
                                self.input_reveal_failures = 0;
                                self.input_reveal_retry_at = None;
                                self.retry_device_recovery(err);
                            } else {
                                self.input_reveal_retry_at = Some(now + INPUT_REVEAL_RETRY_DELAY);
                            }
                        }
                        animating = self.hosts.iter().any(|h| h.is_animating(self.media.playing));
                    }
                }
            }
            if self.device_recovery_retry_at.is_some_and(|deadline| now >= deadline) {
                self.device_recovery_retry_at = None;
                if let Err(err) = self.recover_graphics_device() {
                    self.retry_device_recovery(err);
                }
            }

            // Dispatch any messages that arrived while submitting the batch.
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            if SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
                continue;
            }

            if animating {
                self.gpu_trim_at = None;
            } else if was_animating && self.gpu_trim_at.is_none() {
                self.gpu_trim_at = self.hosts.iter().all(MonitorHost::panels_closed).then(|| Instant::now() + GPU_TRIM_DELAY);
            }
            let live_vsync = animating || viz_animating || self.settings_viz_live();
            if live_vsync {
                if !was_vsync {
                    last_tick = Instant::now();
                }
                // Locked to DWM compositor VSync while springs or live visualizers are active
                // (eliminates Windows 15.6 ms timer quantization and 120 Hz pulldown judder).
                wait_for_frame();
                was_animating = animating;
                was_vsync = true;
            } else {
                was_animating = false;
                was_vsync = false;
                // The commit pump above can dispatch new pointer messages. They
                // are already in our queue, so a kernel wait would miss them.
                if fullscreen::has_signals() || UI_QUEUE.with(|q| !q.borrow().is_empty()) {
                    continue;
                }
                // Deep zero-CPU sleep until next OS event, timer, or clock boundary.
                let wait_ms = self.next_wait_ms(Instant::now());
                let handles = [self.bus.wake_handle()];
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(
                        Some(&handles),
                        wait_ms,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
                if !self.hosts.iter().any(|h| h.is_live_media_only(self.media.playing)) {
                    last_tick = Instant::now();
                }
            }
        }

        // A change made moments before quitting.
        self.close_settings_window();
        self.save_settings();
        self.destroy_hosts();
        win_taskbar::restore();
        cancel_pending_tray_start();
        Ok(self.restart_requested)
    }
}

// ============================================================================
// Helpers: Clock & DWM Timing
// ============================================================================

fn current_clock_key(show_seconds: bool) -> u32 {
    let st = unsafe { GetLocalTime() };
    if show_seconds {
        (st.wHour as u32) * 3600 + (st.wMinute as u32) * 60 + st.wSecond as u32
    } else {
        (st.wHour as u32) * 60 + st.wMinute as u32
    }
}

fn ms_until_next_clock_tick(show_seconds: bool) -> u32 {
    let st = unsafe { GetLocalTime() };
    if show_seconds {
        (1000u32.saturating_sub(st.wMilliseconds as u32)).max(16)
    } else {
        let secs_rem = 60u32.saturating_sub(st.wSecond as u32);
        let ms = secs_rem * 1000;
        ms.saturating_sub(st.wMilliseconds as u32).max(50)
    }
}

fn spawn_wallpaper_palette_resolve(app_cfg: AppearanceConfig, pal_tx: EventSender, generation: u64) {
    std::thread::Builder::new()
        .name("wallpaper-palette".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let (pal, lum) = resolve_palette(&app_cfg);
            pal_tx.send_blocking(ShellEvent::PaletteUpdated { generation, palette: pal, wall_luminance: lum });
        })
        .ok();
}

// Windows 11 provides a compositor clock independent of a particular swap chain.
// Resolve dynamically so Windows 10 (pre-22000) loads cleanly and falls back to DwmFlush.
fn wait_for_frame() {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::core::{s, w};

    type WaitFn = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;
    static WAIT_FN: OnceLock<Option<WaitFn>> = OnceLock::new();
    let func = *WAIT_FN.get_or_init(|| unsafe {
        let module = LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let proc = GetProcAddress(module, s!("DCompositionWaitForCompositorClock"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, WaitFn>(proc))
    });

    if let Some(wait) = func {
        if unsafe { wait(0, std::ptr::null(), 50) } == u32::MAX {
            std::thread::sleep(Duration::from_millis(16));
        }
    } else if unsafe { DwmFlush() }.is_err() {
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn get_refresh_interval_s() -> f32 {
    if let Some(info) = get_dwm_timing()
        && info.rateRefresh.uiNumerator > 0
    {
        let s = info.rateRefresh.uiDenominator as f32 / info.rateRefresh.uiNumerator as f32;
        if (0.002..=0.034).contains(&s) {
            return s;
        }
    }
    1.0 / 60.0
}

fn get_dwm_timing() -> Option<DWM_TIMING_INFO> {
    unsafe {
        let mut info: DWM_TIMING_INFO = zeroed();
        info.cbSize = size_of::<DWM_TIMING_INFO>() as u32;
        if DwmGetCompositionTimingInfo(HWND::default(), &mut info).is_ok() {
            Some(info)
        } else {
            None
        }
    }
}

// ============================================================================
// Entry Point
// ============================================================================

fn pick_settings_monitor<F>(host_mon: Option<MonitorDesc>, enumerate: F) -> Option<MonitorDesc>
where
    F: FnOnce() -> Vec<MonitorDesc>,
{
    host_mon.or_else(|| {
        let mons = enumerate();
        mons.iter().find(|m| m.primary).cloned().or_else(|| mons.into_iter().next())
    })
}

fn main() -> Result<()> {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--media-worker")) {
        services::media::run_worker();
        return Ok(());
    }
    let cli_args: Vec<String> = env::args().collect();
    if let [_, flag, pid] = cli_args.as_slice()
        && flag == win_taskbar::GUARD_FLAG
    {
        if let Ok(pid) = pid.parse() { win_taskbar::run_guard(pid); }
        return Ok(());
    }
    if let Some(result) = services::startup::handle_cli(&cli_args) {
        if let Err(err) = result {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("Error: {err}\n").as_bytes());
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(result) = handle_cli_control(&cli_args) {
        match result {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(err) => {
                let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("Error: {err}\n").as_bytes());
                std::process::exit(1);
            }
        }
    }
    install_safety_hooks();
    if let Err(err) = run_main() {
        log_fatal_error("main", &err);
        return Err(err);
    }
    Ok(())
}

fn run_main() -> Result<()> {
    SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
    let args: Vec<String> = env::args().collect();
    let verify_dir = args
        .iter()
        .position(|a| a == "--verify")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let idle_secs = args
        .iter()
        .position(|a| a == "--idle-secs")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(20);
    let cycles = args
        .iter()
        .position(|a| a == "--cycles")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(500);
    let no_appbar = args.iter().any(|a| a == "--no-appbar");
    let wait_pid = parse_wait_pid(&args);

    let guard = match SingleInstanceGuard::acquire_for_startup(wait_pid)? {
        Some(g) => g,
        None => {
            let _ = notify_running_instance_wake();
            return Ok(());
        }
    };

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // For files dropped on the bar. The bar works without it.
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }

    let _dq: DispatcherQueueController = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(shell_wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: w!("CaelestiaShellWnd"),
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };

    let app = ShellApp::new(hinst, !no_appbar)?;
    set_shutdown_wake_handle(app.bus.wake_handle_ref());

    if let Some(dir) = verify_dir {
        app.run_verification_suite(dir, idle_secs, cycles)
    } else {
        let restart = app.run_forever()?;
        drop(guard);
        if restart && let Err(err) = spawn_restart_self(&args) {
            log_fatal_error("restart", &err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod fullscreen_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;

    #[test]
    fn either_source_keeps_the_host_hidden_until_both_clear() {
        let mut sources = FullscreenSources::default();
        assert!(!sources.active(true));
        sources.shell = true;
        assert!(sources.active(true));
        sources.motionwm = true;
        sources.shell = false;
        assert!(sources.active(true));
        sources.shell = true;
        sources.motionwm = false;
        assert!(sources.active(true));
        assert!(!sources.active(false));
        sources.shell = false;
        assert!(!sources.active(true));
    }

    #[test]
    fn native_mode_switch_ignores_work_area_and_handle_changes() {
        let mut desc = MonitorDesc {
            device_name: "primary".into(), hmon: 1, primary: true, dpi: 144,
            rect: RECT { left: 0, top: 0, right: 2880, bottom: 1800 },
            work: RECT::default(),
        };
        let original = [MonitorTopologyKey::from(&desc)];
        desc.work = desc.rect;
        desc.hmon = 2;
        assert!(!topology_changed(&original, &[MonitorTopologyKey::from(&desc)]));
    }

    #[test]
    fn resolution_dpi_primary_device_or_monitor_count_changes_require_rebuild() {
        let key = MonitorTopologyKey {
            device_name: "primary".into(), primary: true, dpi: 144,
            rect: RECT { left: 0, top: 0, right: 2880, bottom: 1800 },
        };
        let current = std::slice::from_ref(&key);
        for next in [
            MonitorTopologyKey { rect: RECT { right: 1920, ..key.rect }, ..key.clone() },
            MonitorTopologyKey { dpi: 96, ..key.clone() },
            MonitorTopologyKey { primary: false, ..key.clone() },
            MonitorTopologyKey { device_name: "secondary".into(), ..key.clone() },
        ] {
            assert!(topology_changed(current, &[next]));
        }
        assert!(topology_changed(current, &[]));
        assert!(topology_changed(&[], current));
    }

    #[test]
    fn deferred_work_rechecks_topology_before_repairing_appbars() {
        assert_eq!(monitor_work(true, true, true), MonitorWork::Wait);
        assert_eq!(monitor_work(true, false, true), MonitorWork::Wait);
        assert_eq!(monitor_work(false, true, true), MonitorWork::Rebuild);
        assert_eq!(monitor_work(false, false, true), MonitorWork::CheckAppbars);
        assert_eq!(monitor_work(false, false, false), MonitorWork::Wait);
    }

    #[test]
    fn shell_exit_debounce_absorbs_transient_flaps_and_mode_switches() {
        let t0 = Instant::now();
        let mut sources = FullscreenSources::default();

        // Instant enter.
        assert_eq!(sources.update_shell(true, false, t0), None);
        assert!(sources.shell);
        assert_eq!(sources.shell_exit_at, None);

        // Transient false arms debounce and keeps fullscreen active.
        let dl1 = sources.update_shell(false, false, t0 + Duration::from_millis(10));
        assert_eq!(dl1, Some(t0 + Duration::from_millis(10) + FULLSCREEN_EXIT_DEBOUNCE));
        assert!(sources.shell);
        assert!(sources.active(true));

        // Bounce back to true cancels pending exit.
        assert_eq!(sources.update_shell(true, false, t0 + Duration::from_millis(100)), None);
        assert!(sources.shell);
        assert_eq!(sources.shell_exit_at, None);

        // Display change refreshes debounce deadline while staying fullscreen.
        let t1 = t0 + Duration::from_millis(200);
        let dl2 = sources.update_shell(false, true, t1);
        assert_eq!(dl2, Some(t1 + FULLSCREEN_EXIT_DEBOUNCE));
        assert!(sources.shell);

        let t2 = t1 + Duration::from_millis(100);
        let dl3 = sources.update_shell(false, true, t2);
        assert_eq!(dl3, Some(t2 + FULLSCREEN_EXIT_DEBOUNCE));
        assert!(sources.shell);

        // Sustained false before deadline still holds fullscreen.
        let t_before = t2 + FULLSCREEN_EXIT_DEBOUNCE - Duration::from_millis(1);
        assert_eq!(sources.update_shell(false, false, t_before), dl3);
        assert!(sources.shell);

        // Disabling hide_on_fullscreen exits immediately even while debouncing.
        assert!(!sources.active(false));

        // Sustained false at/after deadline confirms exit.
        let t_at = t2 + FULLSCREEN_EXIT_DEBOUNCE;
        assert_eq!(sources.update_shell(false, false, t_at), None);
        assert!(!sources.shell);
        assert_eq!(sources.shell_exit_at, None);
        assert!(!sources.active(true));
    }

    #[test]
    fn repeated_non_display_change_probes_do_not_starve_shell_exit_debounce() {
        let t0 = Instant::now();
        let mut sources = FullscreenSources::default();
        assert_eq!(sources.update_shell(true, false, t0), None);
        let initial_dl = sources.update_shell(false, false, t0 + Duration::from_millis(10));
        assert_eq!(initial_dl, Some(t0 + Duration::from_millis(10) + FULLSCREEN_EXIT_DEBOUNCE));

        for offset in [40, 80, 120, 160, 209] {
            let dl = sources.update_shell(false, false, t0 + Duration::from_millis(offset));
            assert_eq!(dl, initial_dl);
            assert!(sources.shell);
        }

        assert_eq!(
            sources.update_shell(false, false, t0 + Duration::from_millis(10) + FULLSCREEN_EXIT_DEBOUNCE),
            None
        );
        assert!(!sources.shell);
        assert_eq!(sources.shell_exit_at, None);
    }

    #[test]
    fn disabling_hide_on_fullscreen_exits_immediately_while_debounce_armed() {
        let t0 = Instant::now();
        let mut sources = FullscreenSources::default();
        assert_eq!(sources.update_shell(true, false, t0), None);
        let dl = sources.update_shell(false, false, t0 + Duration::from_millis(10));
        assert!(dl.is_some());
        assert!(sources.shell_exit_at.is_some());
        assert!(sources.active(true));
        assert!(!sources.active(false));
    }

    #[test]
    fn monitor_input_hidden_mask_tracks_bits_and_ignores_out_of_range() {
        let mask = MonitorHiddenMask::new();
        assert!(!mask.is_hidden(0));
        assert!(!mask.is_hidden(63));
        assert!(!mask.is_hidden(64));
        assert!(!mask.is_hidden(usize::MAX));

        mask.set(0, true);
        mask.set(63, true);
        mask.set(64, true);
        mask.set(usize::MAX, true);
        assert!(mask.is_hidden(0));
        assert!(!mask.is_hidden(1));
        assert!(mask.is_hidden(63));
        assert!(!mask.is_hidden(64));
        assert!(!mask.is_hidden(usize::MAX));

        mask.set(0, false);
        assert!(!mask.is_hidden(0));
        assert!(mask.is_hidden(63));

        mask.clear();
        assert!(!mask.is_hidden(63));
    }

    #[test]
    fn win32_input_hwnd_lockdown_blocks_hittest_activation_and_cursor() {
        use windows::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetCursor, SendMessageW, HTCLIENT, IDC_WAIT,
        };

        const TEST_MON_IDX: usize = 62;

        struct InputHwndGuard(HWND);
        impl Drop for InputHwndGuard {
            fn drop(&mut self) {
                set_monitor_input_hidden(TEST_MON_IDX, false);
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }

        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW").into() };
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(shell_wnd_proc),
            hInstance: hinst,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("CaelestiaShellWnd"),
            ..Default::default()
        };
        let atom = unsafe { RegisterClassW(&wc) };
        if atom == 0 {
            let err = unsafe { GetLastError() };
            assert_eq!(
                err, ERROR_CLASS_ALREADY_EXISTS,
                "RegisterClassW(CaelestiaShellWnd) failed: {err:?}"
            );
        }

        let hw = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("CaelestiaShellWnd"),
                w!("CaelestiaBarInputTest"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                48,
                100,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW(bar_input_hwnd)")
        };
        let _guard = InputHwndGuard(hw);

        unsafe {
            SetLayeredWindowAttributes(hw, COLORREF(0), 1, LWA_ALPHA)
                .expect("SetLayeredWindowAttributes");
            SetWindowLongPtrW(hw, GWLP_USERDATA, encode_userdata(TEST_MON_IDX, InputRole::BarInput));
        }

        let sentinel = unsafe { LoadCursorW(None, IDC_WAIT).expect("LoadCursorW(IDC_WAIT)") };
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW).expect("LoadCursorW(IDC_ARROW)") };
        assert_ne!(sentinel, arrow);

        // Locked-down (fullscreen hidden) state.
        set_monitor_input_hidden(TEST_MON_IDX, true);
        hide_input_hwnd(hw);
        unsafe {
            assert!(!IsWindowVisible(hw).as_bool(), "hidden input HWND must not be visible");
            assert!(!IsWindowEnabled(hw).as_bool(), "hidden input HWND must not be enabled");

            let ex = GetWindowLongW(hw, GWL_EXSTYLE) as u32;
            assert_ne!(ex & WS_EX_TRANSPARENT.0, 0, "hidden input HWND must keep WS_EX_TRANSPARENT");
            assert_eq!(ex & WS_EX_TOPMOST.0, 0, "hidden input HWND must drop WS_EX_TOPMOST");

            assert_eq!(
                SendMessageW(hw, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(0))),
                LRESULT(HTTRANSPARENT as isize),
                "hidden input HWND WM_NCHITTEST must return HTTRANSPARENT"
            );
            assert_eq!(
                SendMessageW(hw, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))),
                LRESULT(MA_NOACTIVATEANDEAT as isize),
                "hidden input HWND WM_MOUSEACTIVATE must return MA_NOACTIVATEANDEAT"
            );

            SetCursor(Some(sentinel));
            assert_eq!(
                SendMessageW(hw, WM_SETCURSOR, Some(WPARAM(hw.0 as usize)), Some(LPARAM(1))),
                LRESULT(1),
                "hidden input HWND WM_SETCURSOR must return 1"
            );
            let cur_hidden = GetCursor();
            assert_eq!(cur_hidden, sentinel, "hidden input HWND must preserve sentinel cursor");
            assert_ne!(cur_hidden, arrow, "hidden input HWND must not flash IDC_ARROW");

            assert_ne!(
                WindowFromPoint(POINT { x: 24, y: 50 }),
                hw,
                "hidden input HWND must not be returned by WindowFromPoint"
            );
        }

        // Revealed (normal) state.
        set_monitor_input_hidden(TEST_MON_IDX, false);
        show_input_hwnd(hw, None);
        unsafe {
            assert!(IsWindowVisible(hw).as_bool(), "revealed input HWND must be visible");
            assert!(IsWindowEnabled(hw).as_bool(), "revealed input HWND must be enabled");

            let ex = GetWindowLongW(hw, GWL_EXSTYLE) as u32;
            assert_ne!(ex & WS_EX_TOPMOST.0, 0, "revealed input HWND must restore WS_EX_TOPMOST");
            assert_ne!(
                ex & WS_EX_TRANSPARENT.0,
                0,
                "revealed input HWND must remain WS_EX_TRANSPARENT under #[cfg(test)]"
            );

            assert_eq!(
                SendMessageW(hw, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(0))),
                LRESULT(HTCLIENT as isize),
                "revealed input HWND WM_NCHITTEST must return HTCLIENT"
            );
            assert_eq!(
                SendMessageW(hw, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))),
                LRESULT(MA_NOACTIVATE as isize),
                "revealed input HWND WM_MOUSEACTIVATE must return MA_NOACTIVATE"
            );

            SetCursor(Some(sentinel));
            assert_eq!(
                SendMessageW(hw, WM_SETCURSOR, Some(WPARAM(hw.0 as usize)), Some(LPARAM(1))),
                LRESULT(1),
                "revealed input HWND WM_SETCURSOR must return 1"
            );
            assert_eq!(GetCursor(), arrow, "revealed input HWND must set IDC_ARROW cursor");
        }
    }

    #[test]
    fn revealed_input_ex_style_clears_transparent_in_prod_and_keeps_it_in_tests() {
        let base = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_LAYERED.0;
        let locked = base | WS_EX_TRANSPARENT.0;
        assert_eq!(revealed_input_ex_style(locked, false), base);
        assert_eq!(revealed_input_ex_style(locked, true), locked);
    }

    #[test]
    fn settings_monitor_fallback_prefers_host_then_primary_then_first() {
        let make = |name: &str, primary: bool| MonitorDesc {
            device_name: name.into(),
            hmon: 1,
            primary,
            dpi: 96,
            rect: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            work: RECT::default(),
        };
        let host = make("host", false);
        let secondary = make("secondary", false);
        let primary = make("primary", true);

        let got_host = pick_settings_monitor(Some(host.clone()), || {
            panic!("enumerate should not be called when a host monitor exists")
        });
        assert_eq!(got_host.unwrap().device_name, "host");

        let got_primary = pick_settings_monitor(None, || vec![secondary.clone(), primary.clone()]);
        assert_eq!(got_primary.unwrap().device_name, "primary");

        let got_first = pick_settings_monitor(None, || vec![secondary.clone(), make("third", false)]);
        assert_eq!(got_first.unwrap().device_name, "secondary");

        assert!(pick_settings_monitor(None, Vec::new).is_none());
    }

    #[test]
    fn side_panels_stay_on_the_screen_edge_while_they_move() {
        let (w, h) = (1920.0, 1080.0);
        for side in [BarPosition::Left, BarPosition::Right] {
            // Below a top bar, above a bottom bar, and beside a vertical one.
            for (lo, hi) in [(48.0, h), (0.0, h - 48.0), (0.0, h)] {
                for t in [0.1, 0.5, 1.0, 1.06] {
                    let at = |along| attach_panel((w, h), side, 0.0, (lo, hi), (216.0, 444.0), along, 444.0, 216.0, t);
                    let middle = at((lo + hi) * 0.5);
                    let r = middle.region;
                    let edge = if side == BarPosition::Left { r.x } else { w - r.right() };
                    assert!(edge.abs() < 1e-3, "{side:?} {t}: {r:?}");
                    assert!((middle.gaps.0 - middle.gaps.1).abs() < 1e-2 && middle.gaps.0 > 20.0);
                    let corner = at(lo + 222.0);
                    assert_eq!((corner.region.y, corner.gaps.0), (lo, 0.0), "{side:?} {t}: joins the bar or corner");
                    if t == 1.0 {
                        assert_eq!(middle.region, middle.content);
                    }
                }
            }
        }
    }

    #[test]
    fn framed_dashboard_fits_beside_a_thick_bar() {
        let none = PanelProtrusion::default();
        for side in [BarPosition::Top, BarPosition::Bottom] {
            // Border thickness, rounding and smoothing: the defaults, no border, and the most of each.
            let (usual, bare, most) = ((10.0, 25.0, 20.0), (0.0, 25.0, 20.0), (40.0, 32.0, 48.0));
            for (w, h, s, bar_dp, (border, rounding, smoothing)) in [
                (1366.0, 768.0, 2.0, 160.0, usual), (1366.0, 768.0, 2.0, 60.0, usual), (1920.0, 1080.0, 1.0, 60.0, usual),
                (1920.0, 1080.0, 2.0, 160.0, usual), (3840.0, 2160.0, 2.0, 60.0, usual),
                (1366.0, 768.0, 3.0, 160.0, bare), (1024.0, 768.0, 3.0, 60.0, most),
            ] {
                let spec = FrameGeometrySpec {
                    width: w, height: h, bar_side: side, bar_w: bar_dp * s, border_t: border * s,
                    inner_r: rounding * s, fillet_r: smoothing * s, panel_r: 28.0 * s,
                    top_panel: none, left_panel: none, right_panel: none, bottom_panel: none,
                };
                let (dash_w, dash_h) = framed_dashboard(&spec, s).size();
                let (reveal, inner) = (framed_reveal((w, h), side, spec.bar_w, 0.0, dash_w, dash_h), spec.inner_rect());
                let case = format!("{side:?} {w}x{h} at {s}, bar {bar_dp}: {reveal:?}");
                assert!(reveal.y >= inner.y && reveal.bottom() <= inner.bottom(), "{case}");
                // Between the rounded corners and the curves beside the panel.
                let avail_w = w - 2.0 * (border + rounding + smoothing) * s - 8.0 * s;
                assert!(dash_w <= avail_w, "{case}");
                // The default bar leaves enough room for the usual size.
                if bar_dp == 60.0 && border == 10.0 {
                    assert_eq!((dash_w, dash_h), Dashboard::new(w, h, s, avail_w).size(), "{case}");
                }
            }
        }
    }

    #[test]
    fn framed_panels_hang_on_their_edge_and_keep_clicks_aligned() {
        let (screen, mon) = ((1920.0, 1080.0), RECT { left: 0, top: 0, right: 1920, bottom: 1080 });
        let (base, span, depth) = (60.0, 300.0, 200.0);
        for side in [BarPosition::Left, BarPosition::Right, BarPosition::Top, BarPosition::Bottom] {
            let target = framed_reveal(screen, side, base, 400.0, span, depth);
            for t in [0.25, 0.5, 1.0] {
                let reveal = framed_reveal(screen, side, base, 400.0, span, depth * t);
                let edge = match side {
                    BarPosition::Left => reveal.x,
                    BarPosition::Right => screen.0 - reveal.right(),
                    BarPosition::Top => reveal.y,
                    BarPosition::Bottom => screen.1 - reveal.bottom(),
                };
                assert!((edge - base).abs() < 1e-3, "{side:?} at {t}: {reveal:?}");
                let xform = PanelContentXform::Framed { reveal, brush_offset: framed_content_offset(side, (target.w, target.h), t) };
                // A spot by the inner edge of the panel shows first, and takes clicks where it shows.
                let (u, v) = match side {
                    BarPosition::Left => (target.w - 20.0, 150.0),
                    BarPosition::Right => (20.0, 150.0),
                    BarPosition::Top => (150.0, target.h - 20.0),
                    BarPosition::Bottom => (150.0, 20.0),
                };
                let (l, top, r, b) = xform.content_rect_to_screen(mon, RectF::new(u - 5.0, v - 5.0, 10.0, 10.0));
                let (x, y) = ((l + r) as f32 * 0.5, (top + b) as f32 * 0.5);
                assert!(reveal.contains(x, y), "{side:?} at {t}: ({x}, {y}) outside {reveal:?}");
                let (cu, cv) = xform.input_to_content(target, x - target.x, y - target.y).unwrap();
                assert!((cu - u).abs() < 1.0 && (cv - v).abs() < 1.0, "{side:?} at {t}: ({cu}, {cv})");
            }
        }
    }

    #[test]
    fn panel_content_xform_matches_floating_and_framed_animations() {
        let mon = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        let tile = RectF::new(20.0, 60.0, 32.0, 32.0);
        let input_target = RectF::new(100.0, 100.0, 200.0, 200.0);

        // Borderless floating panel at settled progress == 1.0 matches reveal + tile.
        let settled = PanelContentXform::Floating {
            reveal: input_target,
            xform: Some((1.0, (-1.0, 0.0))),
        };
        assert_eq!(settled.content_rect_to_screen(mon, tile), (-1800, 160, -1768, 192));

        // Mid-entrance + morphed floating panel applies scale (0.965), directional nudge, and current reveal pos.
        let reveal_morphed = RectF::new(112.0, 140.0, 200.0, 200.0);
        let floating = PanelContentXform::Floating {
            reveal: reveal_morphed,
            xform: Some((0.5, (-1.0, 0.0))),
        };
        let (l, t, r, b) = floating.content_rect_to_screen(mon, tile);
        // cx=100, cy=100, s=0.965, nudge=4 => x0 = 112 - 4 + 100 + (20-100)*0.965 = 130.8
        // y0 = 140 + 100 + (60-100)*0.965 = 201.4
        assert_eq!((l, t), (mon.left + 130, 201));
        assert_eq!((r, b), (mon.left + 162, 233));
        // Clicking the center of the displayed screen rect maps back inside the tile via `input_to_content`.
        let mid_in_x = ((l + r) as f32 * 0.5) - mon.left as f32 - input_target.x.floor();
        let mid_in_y = ((t + b) as f32 * 0.5) - mon.top as f32 - input_target.y.floor();
        let (u, v) = floating.input_to_content(input_target, mid_in_x, mid_in_y).unwrap();
        assert!((u - 36.0).abs() < 1.0 && (v - 76.0).abs() < 1.0, "got ({u}, {v})");

        // Framed panel sliding in from the left shifts content by brush offset `dx`.
        let framed_reveal = RectF::new(48.0, 120.0, 100.0, 200.0);
        let framed_target = RectF::new(48.0, 100.0, 200.0, 200.0);
        let framed = PanelContentXform::Framed {
            reveal: framed_reveal,
            brush_offset: (-100.0, 0.0),
        };
        let right_tile = RectF::new(140.0, 40.0, 32.0, 32.0);
        let (fl, ft, fr, fb) = framed.content_rect_to_screen(mon, right_tile);
        assert_eq!((fl, ft, fr, fb), (mon.left + 88, 160, mon.left + 120, 192));
        let f_in_x = ((fl + fr) as f32 * 0.5) - mon.left as f32 - framed_target.x.floor();
        let f_in_y = ((ft + fb) as f32 * 0.5) - mon.top as f32 - framed_target.y.floor();
        let (fu, fv) = framed.input_to_content(framed_target, f_in_x, f_in_y).unwrap();
        assert!((fu - 156.0).abs() < 0.01 && (fv - 56.0).abs() < 0.01, "got ({fu}, {fv})");

        // Joined panel: content is placed by itself, and only the uncovered region takes clicks.
        let joined = PanelContentXform::Attached {
            region: RectF::new(48.0, 100.0, 120.0, 200.0),
            content: RectF::new(60.0, 110.0, 200.0, 200.0),
        };
        assert_eq!(joined.content_rect_to_screen(mon, tile), (mon.left + 80, 170, mon.left + 112, 202));
        assert_eq!(joined.input_to_content(framed_target, 48.0, 86.0), Some((36.0, 76.0)));
        assert_eq!(joined.input_to_content(framed_target, 150.0, 86.0), None);
    }
}
