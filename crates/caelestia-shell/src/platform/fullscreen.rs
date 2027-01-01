//! Probe the current desktop on the UI thread, after shell callbacks return.
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EnumWindows, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS,
    LWA_ALPHA, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CAPTION,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MAXIMIZE, DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    WM_QUIT,
};
use windows::core::BOOL;

use super::monitors::MonitorDesc;
use crate::event_bus::EventSender;

const LOCATION_PROBE_INTERVAL_MS: u64 = 90;

static FULLSCREEN_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_LOCATION_PROBE_MS: AtomicU64 = AtomicU64::new(0);

pub fn set_fullscreen_active(active: bool) {
    let prev = FULLSCREEN_ACTIVE.swap(active, Ordering::Relaxed);
    if !prev && active {
        LAST_LOCATION_PROBE_MS.store(0, Ordering::Relaxed);
    }
}

fn should_probe_location_now() -> bool {
    let now = unsafe { GetTickCount64() };
    let prev = LAST_LOCATION_PROBE_MS.load(Ordering::Relaxed);
    now.saturating_sub(prev) >= LOCATION_PROBE_INTERVAL_MS
        && LAST_LOCATION_PROBE_MS
            .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

fn rect_covers(rect: RECT, monitor: RECT) -> bool {
    rect.right > rect.left
        && rect.bottom > rect.top
        && monitor.right > monitor.left
        && monitor.bottom > monitor.top
        && rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom
}

fn window_covers_its_monitor(hwnd: HWND) -> bool {
    let mut rect = RECT::default();
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        // Cheap pre-filter via GetWindowRect (no DWM IPC) so non-covering window drags bail fast.
        if GetWindowRect(hwnd, &mut rect).is_err() || rect.right <= rect.left || rect.bottom <= rect.top {
            return false;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_invalid() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() || !rect_covers(rect, mi.rcMonitor) {
            return false;
        }
        // Confirm against DWM extended frame bounds only when the window rect actually covers a monitor.
        let mut dwm_rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut dwm_rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            rect = dwm_rect;
        }
        rect_covers(rect, mi.rcMonitor)
    }
}

/// Look for fullscreen windows again.
pub const PROBE: u8 = 1;
/// Another window has the focus.
pub const FOREGROUND: u8 = 2;
/// Explorer showed its taskbar.
pub const TASKBAR: u8 = 4;

/// What happened since the UI thread last looked. Repeats add nothing.
static SIGNALS: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static UI: RefCell<Option<EventSender>> = const { RefCell::new(None) };
}

/// Whether a window that moved is on another monitor than the last time. Programs
/// that place windows raise no event of their own for it.
fn changed_monitor(hwnd: HWND) -> bool {
    thread_local! {
        static MONITORS: RefCell<HashMap<isize, isize>> = RefCell::new(HashMap::new());
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
    }
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize;
    MONITORS.with_borrow_mut(|known| {
        // Closed windows are not worth tracking; starting over costs one scan each.
        if known.len() >= 512 {
            known.clear();
        }
        known.insert(hwnd.0 as isize, monitor) != Some(monitor)
    })
}

fn signal(what: u8) {
    if SIGNALS.fetch_or(what, Ordering::AcqRel) & what == 0 {
        UI.with_borrow(|ui| if let Some(ui) = ui { ui.wake() });
    }
}

pub fn take_signals() -> u8 {
    SIGNALS.swap(0, Ordering::AcqRel)
}

pub fn has_signals() -> bool {
    SIGNALS.load(Ordering::Acquire) != 0
}

/// Watches windows from a thread of its own. Windows reports every step of the
/// mouse pointer and of moving windows, which must not wake the UI each time.
pub struct FullscreenWatcher(Option<u32>);

impl FullscreenWatcher {
    pub fn new(ui: EventSender) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new().name("window-watch".into()).spawn(move || unsafe {
            UI.set(Some(ui));
            let hooks = Self::hook();
            let mut msg = MSG::default();
            // Makes the message queue, so the message that ends the thread cannot get lost.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = tx.send(GetCurrentThreadId());
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
            for hook in hooks.into_iter().filter(|hook| !hook.is_invalid()) {
                let _ = UnhookWinEvent(hook);
            }
        });
        if let Err(err) = started {
            eprintln!("Could not watch for fullscreen windows: {err}");
        }
        Self(rx.recv().ok())
    }

    fn hook() -> [HWINEVENTHOOK; 5] {
        unsafe extern "system" fn changed(
            _: HWINEVENTHOOK,
            event: u32,
            hwnd: HWND,
            id_object: i32,
            id_child: i32,
            _: u32,
            _: u32,
        ) {
            match event {
                EVENT_SYSTEM_FOREGROUND => {
                    signal(PROBE);
                    signal(FOREGROUND);
                }
                EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
                    signal(PROBE);
                }
                EVENT_OBJECT_LOCATIONCHANGE
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_CLOAKED
                | EVENT_OBJECT_UNCLOAKED => {
                    if id_object != OBJID_WINDOW.0
                        || id_child != CHILDID_SELF as i32
                        || hwnd.is_invalid()
                    {
                        return;
                    }
                    if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
                        return;
                    }
                    if matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE) {
                        let mut class = [0u16; 64];
                        let len = unsafe { GetClassNameW(hwnd, &mut class) };
                        if len > 0 {
                            const SWITCHER: &str = "Shell_InputSwitchTopLevelWindow";
                            let slice = &class[..len as usize];
                            if event == EVENT_OBJECT_SHOW && super::win_taskbar::is_hidden() && is_taskbar_class(slice) {
                                signal(TASKBAR);
                            }
                            if slice.len() == SWITCHER.len()
                                && slice.iter().zip(SWITCHER.bytes()).all(|(&w, b)| w == u16::from(b))
                            {
                                signal(FOREGROUND);
                            }
                        }
                    }
                    if event == EVENT_OBJECT_LOCATIONCHANGE && changed_monitor(hwnd) {
                        crate::services::tasks::rescan();
                    }
                    match event {
                        EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                            if FULLSCREEN_ACTIVE.load(Ordering::Relaxed) {
                                signal(PROBE);
                            }
                        }
                        EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
                            // Never throttle a covering fullscreen-entry probe; only throttle
                            // non-covering LOCATIONCHANGE noise while fullscreen is already active.
                            if window_covers_its_monitor(hwnd)
                                || (FULLSCREEN_ACTIVE.load(Ordering::Relaxed)
                                    && (event != EVENT_OBJECT_LOCATIONCHANGE || should_probe_location_now()))
                            {
                                signal(PROBE);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

            [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ]
            .map(|(first, last)| {
                let hook = unsafe {
                    SetWinEventHook(
                        first,
                        last,
                        None,
                        Some(changed),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                if hook.is_invalid() {
                    eprintln!("Failed to watch fullscreen events {first}..={last}");
                }
                hook
            })
    }
}

impl Drop for FullscreenWatcher {
    fn drop(&mut self) {
        if let Some(thread) = self.0 {
            unsafe {
                let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct WindowCandidate {
    pub pid: u32,
    pub rect: RECT,
    pub monitor_hmon: isize,
    pub visible: bool,
    pub iconic: bool,
    pub cloaked: bool,
    pub is_shell_or_desktop: bool,
    pub is_tool_or_transparent_overlay: bool,
    pub is_maximized_titled: bool,
    pub is_topmost: bool,
}

impl WindowCandidate {
    fn eligible(&self, own_pid: u32) -> bool {
        self.pid != own_pid
            && self.visible
            && !self.iconic
            && !self.cloaked
            && !self.is_shell_or_desktop
            && !self.is_tool_or_transparent_overlay
    }

    fn foreground_on(&self, rect: RECT, hmon: isize, exclusive: bool) -> bool {
        self.intersects(rect) || (exclusive && self.monitor_hmon == hmon)
    }

    fn intersects(&self, monitor: RECT) -> bool {
        self.rect.right > self.rect.left
            && self.rect.bottom > self.rect.top
            && self.rect.left < monitor.right
            && self.rect.right > monitor.left
            && self.rect.top < monitor.bottom
            && self.rect.bottom > monitor.top
    }
}

pub fn work_area_is_inset(monitor: RECT, work: RECT) -> bool {
    work.left.saturating_sub(monitor.left) >= 4
        || work.top.saturating_sub(monitor.top) >= 4
        || monitor.right.saturating_sub(work.right) >= 4
        || monitor.bottom.saturating_sub(work.bottom) >= 4
}

pub fn is_fullscreen_window_for_monitor(
    win: &WindowCandidate,
    own_pid: u32,
    monitor_hmon: isize,
    monitor_rect: RECT,
    monitor_work: RECT,
    d3d_exclusive_active: bool,
) -> bool {
    if !win.eligible(own_pid) {
        return false;
    }
    if d3d_exclusive_active && win.monitor_hmon == monitor_hmon {
        return true;
    }
    (!win.is_maximized_titled || work_area_is_inset(monitor_rect, monitor_work))
        && rect_covers(win.rect, monitor_rect)
}

pub fn resolve_monitor_fullscreen(
    monitors: &[RECT],
    monitor_works: &[RECT],
    monitor_hmons: &[isize],
    foreground: Option<&WindowCandidate>,
    top_per_monitor: &[Option<WindowCandidate>],
    own_pid: u32,
    d3d_exclusive_active: bool,
) -> Vec<bool> {
    let foreground = foreground.filter(|w| w.eligible(own_pid));
    monitors
        .iter()
        .zip(monitor_hmons)
        .enumerate()
        .map(|(i, (&rect, &hmon))| {
            let work = monitor_works.get(i).copied().unwrap_or(rect);
            // The D3D signal is global. Only the foreground app can claim it.
            if let Some(fg) =
                foreground.filter(|w| w.foreground_on(rect, hmon, d3d_exclusive_active))
            {
                return is_fullscreen_window_for_monitor(
                    fg,
                    own_pid,
                    hmon,
                    rect,
                    work,
                    d3d_exclusive_active,
                );
            }
            top_per_monitor
                .get(i)
                .and_then(Option::as_ref)
                .is_some_and(|win| {
                    is_fullscreen_window_for_monitor(win, own_pid, hmon, rect, work, false)
                })
        })
        .collect()
}

const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "EdgeUiInputTopWndClass",
    "Shell_InputSwitchTopLevelWindow",
];

#[cfg(test)]
fn shell_class(name: &str) -> bool {
    SHELL_CLASSES.contains(&name)
}

fn is_taskbar_class(name: &[u16]) -> bool {
    ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"].iter().any(|cls| name.iter().copied().eq(cls.encode_utf16()))
}

fn shell_class_utf16(name: &[u16]) -> bool {
    SHELL_CLASSES.iter().any(|&cls| {
        name.len() == cls.len()
            && name.iter().zip(cls.bytes()).all(|(&w, b)| w == u16::from(b))
    })
}

fn candidate(hwnd: HWND, own_pid: u32) -> Option<WindowCandidate> {
    let mut pid = 0;
    let mut rect = RECT::default();
    let mut cloaked = 0u32;
    let mut class = [0u16; 128];
    unsafe {
        if hwnd.is_invalid()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
            || pid == own_pid
        {
            return None;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_LAYERED.0 != 0 {
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();
            if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                && (flags.0 & LWA_ALPHA.0) != 0
                && alpha == 0
            {
                return None;
            }
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        );
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        let win = WindowCandidate {
            pid,
            rect,
            visible: true,
            iconic: false,
            cloaked: cloaked != 0,
            monitor_hmon: MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0 as isize,
            is_shell_or_desktop: shell_class_utf16(&class[..len]),
            is_tool_or_transparent_overlay: ex
                & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)
                != 0,
            is_maximized_titled: style & WS_MAXIMIZE.0 != 0 && style & WS_CAPTION.0 == WS_CAPTION.0,
            is_topmost: ex & WS_EX_TOPMOST.0 != 0,
        };
        win.eligible(own_pid).then_some(win)
    }
}

fn record_z_order_candidate(
    win: WindowCandidate,
    rects: &[RECT],
    top: &mut [Option<WindowCandidate>],
) {
    for (&rect, slot) in rects.iter().zip(top.iter_mut()) {
        // Skip non-foreground, non-covering topmost overlays/HUDs so they do not
        // hide a borderless fullscreen window underneath them in Z order.
        if slot.is_none()
            && win.intersects(rect)
            && (!win.is_topmost || rect_covers(win.rect, rect))
        {
            *slot = Some(win);
        }
    }
}

fn scan_z_order_monitors(rects: &[RECT], top: &mut [Option<WindowCandidate>], own_pid: u32) {
    struct Scan<'a> {
        own_pid: u32,
        rects: &'a [RECT],
        top: &'a mut [Option<WindowCandidate>],
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // EnumWindows invokes this callback synchronously in Z order.
        let scan = unsafe { &mut *(data.0 as *mut Scan<'_>) };
        if let Some(win) = candidate(hwnd, scan.own_pid) {
            record_z_order_candidate(win, scan.rects, scan.top);
        }
        scan.top.iter().any(Option::is_none).into()
    }

    if top.iter().any(Option::is_none) {
        let mut scan = Scan {
            own_pid,
            rects,
            top,
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut scan as *mut _ as isize));
        }
    }
}

pub fn detect_fullscreen_monitors(monitors: &[MonitorDesc]) -> Vec<bool> {
    let own_pid = std::process::id();
    let exclusive =
        unsafe { SHQueryUserNotificationState() }.ok() == Some(QUNS_RUNNING_D3D_FULL_SCREEN);
    let fg = candidate(unsafe { GetForegroundWindow() }, own_pid);
    let run = |rects: &[RECT], works: &[RECT], hmons: &[isize], top: &mut [Option<WindowCandidate>]| {
        scan_z_order_monitors(rects, top, own_pid);
        resolve_monitor_fullscreen(rects, works, hmons, fg.as_ref(), top, own_pid, exclusive)
    };
    let n = monitors.len();
    if n <= 8 {
        let (mut rects, mut works, mut hmons, mut top) =
            ([RECT::default(); 8], [RECT::default(); 8], [0isize; 8], [None; 8]);
        for (i, m) in monitors.iter().enumerate() {
            (rects[i], works[i], hmons[i]) = (m.rect, m.work, m.hmon);
            top[i] = fg.filter(|w| w.foreground_on(m.rect, m.hmon, exclusive));
        }
        return run(&rects[..n], &works[..n], &hmons[..n], &mut top[..n]);
    }
    let rects: Vec<_> = monitors.iter().map(|m| m.rect).collect();
    let works: Vec<_> = monitors.iter().map(|m| m.work).collect();
    let hmons: Vec<_> = monitors.iter().map(|m| m.hmon).collect();
    let mut top: Vec<_> = monitors
        .iter()
        .map(|m| fg.filter(|w| w.foreground_on(m.rect, m.hmon, exclusive)))
        .collect();
    run(&rects, &works, &hmons, &mut top)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: RECT = RECT { left: 0, top: 0, right: 2880, bottom: 1800 };
    const SECONDARY: RECT = RECT { left: -1080, top: 0, right: 0, bottom: 1920 };

    fn game() -> WindowCandidate {
        WindowCandidate { pid: 2, rect: PRIMARY, monitor_hmon: 10, visible: true, ..Default::default() }
    }

    #[test]
    fn signals_wait_for_the_ui_and_repeats_merge() {
        take_signals();
        for what in [PROBE, FOREGROUND, PROBE] {
            signal(what);
        }
        assert!(has_signals());
        assert_eq!(take_signals(), PROBE | FOREGROUND);
        assert!(!has_signals());
    }

    #[test]
    fn exclusive_uses_foreground_monitor_before_bounds_settle() {
        let fg = WindowCandidate { rect: RECT::default(), ..game() };
        let other = WindowCandidate { monitor_hmon: 20, rect: RECT { top: 10, ..SECONDARY }, ..game() };
        assert_eq!(
            resolve_monitor_fullscreen(&[PRIMARY, SECONDARY], &[PRIMARY, SECONDARY], &[10, 20], Some(&fg), &[None, Some(other)], 1, true),
            [true, false]
        );
        assert!(!is_fullscreen_window_for_monitor(&fg, 1, 10, PRIMARY, PRIMARY, false));
    }

    #[test]
    fn borderless_stays_hidden_when_focus_moves_to_secondary() {
        let fg = WindowCandidate { monitor_hmon: 20, rect: RECT { top: 10, ..SECONDARY }, ..game() };
        assert_eq!(
            resolve_monitor_fullscreen(&[PRIMARY, SECONDARY], &[PRIMARY, SECONDARY], &[10, 20], Some(&fg), &[Some(game()), None], 1, false),
            [true, false]
        );
    }

    #[test]
    fn foreground_window_blocks_a_covered_game() {
        let fg = WindowCandidate { rect: RECT { bottom: 1799, ..PRIMARY }, ..game() };
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&fg), &[Some(game())], 1, false), [false]);
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&game()), &[None], 1, false), [true]);
    }

    #[test]
    fn desktop_minimized_hidden_cloaked_own_and_overlay_windows_never_qualify() {
        for name in SHELL_CLASSES {
            assert!(shell_class(name));
        }
        assert!(!shell_class("RiotWindowClass"));
        for win in [
            WindowCandidate { is_shell_or_desktop: true, ..game() },
            WindowCandidate { iconic: true, ..game() },
            WindowCandidate { visible: false, ..game() },
            WindowCandidate { cloaked: true, ..game() },
            WindowCandidate { pid: 1, ..game() },
            WindowCandidate { is_tool_or_transparent_overlay: true, ..game() },
        ] {
            assert!(!is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, PRIMARY, true));
            assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&win), &[Some(win)], 1, false), [false]);
        }
    }

    #[test]
    fn maximized_titled_window_is_not_borderless_fullscreen() {
        let win = WindowCandidate { is_maximized_titled: true, ..game() };
        assert!(!is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, PRIMARY, false));
        assert!(is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, PRIMARY, true));
    }

    #[test]
    fn zero_area_window_does_not_intersect_or_block_fullscreen() {
        let zero = WindowCandidate { rect: RECT { left: 100, top: 100, right: 100, bottom: 100 }, ..game() };
        assert!(!zero.intersects(PRIMARY));
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&zero), &[Some(game())], 1, false), [true]);
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&zero), &[None], 1, false), [false]);
    }

    #[test]
    fn maximized_titled_covering_monitor_with_inset_work_area_is_fullscreen() {
        for work in [
            RECT { left: 48, ..PRIMARY },
            RECT { top: 4, ..PRIMARY },
            RECT { right: PRIMARY.right - 4, ..PRIMARY },
            RECT { bottom: PRIMARY.bottom - 48, ..PRIMARY },
        ] {
            assert!(work_area_is_inset(PRIMARY, work));
            assert!(is_fullscreen_window_for_monitor(&WindowCandidate { is_maximized_titled: true, rect: PRIMARY, ..game() }, 1, 10, PRIMARY, work, false));
            assert!(!is_fullscreen_window_for_monitor(&WindowCandidate { is_maximized_titled: true, rect: work, ..game() }, 1, 10, PRIMARY, work, false));
        }
    }

    #[test]
    fn maximized_titled_without_inset_work_area_is_not_fullscreen() {
        let tiny_inset = RECT { left: PRIMARY.left + 3, top: PRIMARY.top + 3, right: PRIMARY.right - 3, bottom: PRIMARY.bottom - 3 };
        let win = WindowCandidate { is_maximized_titled: true, rect: PRIMARY, ..game() };
        for work in [PRIMARY, tiny_inset] {
            assert!(!work_area_is_inset(PRIMARY, work));
            assert!(!is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, work, false));
            assert!(is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, work, true));
        }
    }

    #[test]
    fn non_covering_topmost_overlay_in_z_order_does_not_block_fullscreen() {
        let overlay = WindowCandidate { is_topmost: true, rect: RECT { left: 100, top: 100, right: 400, bottom: 200 }, ..game() };
        let one_px_short = WindowCandidate { is_topmost: true, rect: RECT { bottom: 1799, ..PRIMARY }, ..game() };
        let mut top = [None];
        record_z_order_candidate(overlay, &[PRIMARY], &mut top);
        record_z_order_candidate(one_px_short, &[PRIMARY], &mut top);
        assert!(top[0].is_none());
        record_z_order_candidate(game(), &[PRIMARY], &mut top);
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], None, &top, 1, false), [true]);

        let mut blocked = [None];
        record_z_order_candidate(WindowCandidate { is_topmost: false, ..overlay }, &[PRIMARY], &mut blocked);
        record_z_order_candidate(game(), &[PRIMARY], &mut blocked);
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], None, &blocked, 1, false), [false]);
    }

    #[test]
    fn non_covering_topmost_foreground_exits_fullscreen() {
        let fg = WindowCandidate { is_topmost: true, rect: RECT { bottom: 1799, ..PRIMARY }, ..game() };
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&fg), &[Some(game())], 1, false), [false]);
        let mut top = [Some(fg)];
        record_z_order_candidate(game(), &[PRIMARY], &mut top);
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], Some(&fg), &top, 1, false), [false]);
    }

    #[test]
    fn covering_topmost_window_counts_as_fullscreen() {
        let topmost_full = WindowCandidate { is_topmost: true, ..game() };
        let normal_under = WindowCandidate { rect: RECT { top: 100, bottom: 900, ..PRIMARY }, ..game() };
        let mut top = [None];
        record_z_order_candidate(topmost_full, &[PRIMARY], &mut top);
        record_z_order_candidate(normal_under, &[PRIMARY], &mut top);
        assert!(top[0].is_some_and(|w| w.is_topmost));
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], None, &top, 1, false), [true]);
    }

    #[test]
    fn non_covering_topmost_overlay_over_normal_desktop_stays_false() {
        let overlay = WindowCandidate { is_topmost: true, rect: RECT { left: 100, top: 100, right: 400, bottom: 200 }, ..game() };
        let normal = WindowCandidate { rect: RECT { top: 100, bottom: 900, ..PRIMARY }, ..game() };
        let mut desktop_only = [None];
        record_z_order_candidate(overlay, &[PRIMARY], &mut desktop_only);
        assert!(desktop_only[0].is_none());
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], None, &desktop_only, 1, false), [false]);

        let mut over_normal = [None];
        record_z_order_candidate(overlay, &[PRIMARY], &mut over_normal);
        record_z_order_candidate(normal, &[PRIMARY], &mut over_normal);
        assert!(over_normal[0].is_some_and(|w| !w.is_topmost));
        assert_eq!(resolve_monitor_fullscreen(&[PRIMARY], &[PRIMARY], &[10], None, &over_normal, 1, false), [false]);
    }

    #[test]
    fn straddling_non_covering_topmost_overlay_resolves_per_monitor() {
        let straddling_overlay = WindowCandidate { is_topmost: true, rect: RECT { left: -200, top: 100, right: 200, bottom: 300 }, ..game() };
        let secondary_normal = WindowCandidate { monitor_hmon: 20, rect: RECT { top: 100, bottom: 900, ..SECONDARY }, ..game() };
        let rects = [PRIMARY, SECONDARY];
        let mut top = [None, None];
        record_z_order_candidate(straddling_overlay, &rects, &mut top);
        record_z_order_candidate(game(), &rects, &mut top);
        record_z_order_candidate(secondary_normal, &rects, &mut top);
        assert_eq!(resolve_monitor_fullscreen(&rects, &rects, &[10, 20], None, &top, 1, false), [true, false]);
    }

    #[test]
    #[ignore = "creates temporary live desktop windows to verify Win32 fullscreen & overlay detection"]
    fn live_win32_borderless_fullscreen_ignores_overlays() {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SW_SHOWNA, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
            WS_POPUP,
        };
        use windows::core::w;

        struct DpiContextGuard(DPI_AWARENESS_CONTEXT);

        impl Drop for DpiContextGuard {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = SetThreadDpiAwarenessContext(self.0);
                    }
                }
            }
        }

        struct WindowGuard(HWND);

        impl Drop for WindowGuard {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = DestroyWindow(self.0);
                    }
                }
            }
        }

        // Match GetMonitorInfoW, CreateWindowExW, and DWM extended frame bounds in physical pixels.
        let _dpi = DpiContextGuard(unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        });

        let monitors = super::super::monitors::enumerate_monitors();
        let primary = monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .expect("at least one monitor");

        let create_popup = |ex_style: WINDOW_EX_STYLE, x: i32, y: i32, w: i32, h: i32| {
            let hwnd = unsafe {
                CreateWindowExW(
                    ex_style,
                    w!("STATIC"),
                    w!("CaelestiaFullscreenTest"),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("create temporary Win32 test window");
            WindowGuard(hwnd)
        };
        let show_topmost = |hwnd: HWND| unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .expect("raise temporary Win32 test window to topmost");
        };

        let left = primary.rect.left;
        let top_y = primary.rect.top;
        let width = primary.width();
        let height = primary.height();

        // Bottom-to-top Z order: borderless game, then 3 topmost overlays above it.
        let game_hwnd = create_popup(WS_EX_TOPMOST, left, top_y, width, height);
        show_topmost(game_hwnd.0);

        let topmost_hud_hwnd = create_popup(WS_EX_TOPMOST, left, top_y, 300, 100);
        show_topmost(topmost_hud_hwnd.0);

        let noactivate_overlay_hwnd =
            create_popup(WS_EX_TOPMOST | WS_EX_NOACTIVATE, left, top_y, 400, 200);
        show_topmost(noactivate_overlay_hwnd.0);

        let zero_alpha_overlay_hwnd =
            create_popup(WS_EX_TOPMOST | WS_EX_LAYERED, left, top_y, width, height);
        unsafe {
            SetLayeredWindowAttributes(zero_alpha_overlay_hwnd.0, COLORREF(0), 0, LWA_ALPHA)
                .expect("set zero alpha on layered overlay");
        }
        show_topmost(zero_alpha_overlay_hwnd.0);

        assert!(candidate(noactivate_overlay_hwnd.0, 0).is_none());
        assert!(candidate(zero_alpha_overlay_hwnd.0, 0).is_none());

        let hud = candidate(topmost_hud_hwnd.0, 0).expect("hud candidate");
        assert!(hud.is_topmost);
        assert!(!rect_covers(hud.rect, primary.rect));

        let game = candidate(game_hwnd.0, 0).expect("game candidate");
        assert!(rect_covers(game.rect, primary.rect));

        let mut top = [None];
        scan_z_order_monitors(&[primary.rect], &mut top, 0);
        assert_eq!(
            resolve_monitor_fullscreen(
                &[primary.rect],
                &[primary.work],
                &[primary.hmon],
                None,
                &top,
                0,
                false,
            ),
            [true]
        );
        assert_eq!(
            resolve_monitor_fullscreen(
                &[primary.rect],
                &[primary.work],
                &[primary.hmon],
                Some(&hud),
                &top,
                0,
                false,
            ),
            [false]
        );
    }
}
