//! Probe the current desktop on the UI thread, after shell callbacks return.
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EnumWindows,
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_MAXIMIZE,
};
use windows::core::BOOL;

use super::monitors::MonitorDesc;

pub struct FullscreenWatcher([HWINEVENTHOOK; 2]);

impl FullscreenWatcher {
    pub fn new() -> Self {
        unsafe extern "system" fn changed(
            _: HWINEVENTHOOK,
            _: u32,
            _: HWND,
            _: i32,
            _: i32,
            _: u32,
            _: u32,
        ) {
            crate::push_ui(crate::UiMsg::FullscreenProbe);
        }

        Self(
            [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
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
            }),
        )
    }
}

impl Drop for FullscreenWatcher {
    fn drop(&mut self) {
        for &hook in &self.0 {
            if !hook.is_invalid() {
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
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
        self.rect.left < monitor.right
            && self.rect.right > monitor.left
            && self.rect.top < monitor.bottom
            && self.rect.bottom > monitor.top
    }
}

pub fn is_fullscreen_window_for_monitor(
    win: &WindowCandidate,
    own_pid: u32,
    monitor_hmon: isize,
    monitor_rect: RECT,
    d3d_exclusive_active: bool,
) -> bool {
    if !win.eligible(own_pid) {
        return false;
    }
    if d3d_exclusive_active && win.monitor_hmon == monitor_hmon {
        return true;
    }
    !win.is_maximized_titled
        && win.rect.left <= monitor_rect.left
        && win.rect.top <= monitor_rect.top
        && win.rect.right >= monitor_rect.right
        && win.rect.bottom >= monitor_rect.bottom
}

pub fn resolve_monitor_fullscreen(
    monitors: &[RECT],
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
            // The D3D signal is global. Only the foreground app can claim it.
            if let Some(fg) =
                foreground.filter(|w| w.foreground_on(rect, hmon, d3d_exclusive_active))
            {
                return is_fullscreen_window_for_monitor(
                    fg,
                    own_pid,
                    hmon,
                    rect,
                    d3d_exclusive_active,
                );
            }
            top_per_monitor
                .get(i)
                .and_then(Option::as_ref)
                .is_some_and(|win| {
                    is_fullscreen_window_for_monitor(win, own_pid, hmon, rect, false)
                })
        })
        .collect()
}

fn shell_class(name: &str) -> bool {
    matches!(
        name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "EdgeUiInputTopWndClass"
            | "Shell_InputSwitchTopLevelWindow"
    )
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
            is_shell_or_desktop: shell_class(&String::from_utf16_lossy(&class[..len])),
            is_tool_or_transparent_overlay: ex & WS_EX_TRANSPARENT.0 != 0
                || (ex & WS_EX_TOOLWINDOW.0 != 0 && ex & WS_EX_NOACTIVATE.0 != 0),
            is_maximized_titled: style & WS_MAXIMIZE.0 != 0 && style & WS_CAPTION.0 == WS_CAPTION.0,
        };
        win.eligible(own_pid).then_some(win)
    }
}

pub fn detect_fullscreen_monitors(monitors: &[MonitorDesc]) -> Vec<bool> {
    struct Scan<'a> {
        own_pid: u32,
        rects: &'a [RECT],
        top: &'a mut [Option<WindowCandidate>],
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // EnumWindows invokes this callback synchronously in Z order.
        let scan = unsafe { &mut *(data.0 as *mut Scan<'_>) };
        if let Some(win) = candidate(hwnd, scan.own_pid) {
            for (&rect, slot) in scan.rects.iter().zip(scan.top.iter_mut()) {
                if slot.is_none() && win.intersects(rect) {
                    *slot = Some(win);
                }
            }
        }
        scan.top.iter().any(Option::is_none).into()
    }

    let own_pid = std::process::id();
    let exclusive =
        unsafe { SHQueryUserNotificationState() }.ok() == Some(QUNS_RUNNING_D3D_FULL_SCREEN);
    let fg = candidate(unsafe { GetForegroundWindow() }, own_pid);
    let rects: Vec<_> = monitors.iter().map(|m| m.rect).collect();
    let hmons: Vec<_> = monitors.iter().map(|m| m.hmon).collect();
    let mut top: Vec<_> = monitors
        .iter()
        .map(|m| fg.filter(|w| w.foreground_on(m.rect, m.hmon, exclusive)))
        .collect();
    if top.iter().any(Option::is_none) {
        let mut scan = Scan {
            own_pid,
            rects: &rects,
            top: &mut top,
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut scan as *mut _ as isize));
        }
    }
    resolve_monitor_fullscreen(&rects, &hmons, fg.as_ref(), &top, own_pid, exclusive)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: RECT = RECT {
        left: 0,
        top: 0,
        right: 2880,
        bottom: 1800,
    };
    const SECONDARY: RECT = RECT {
        left: -1080,
        top: 0,
        right: 0,
        bottom: 1920,
    };

    fn game() -> WindowCandidate {
        WindowCandidate {
            pid: 2,
            rect: PRIMARY,
            monitor_hmon: 10,
            visible: true,
            ..Default::default()
        }
    }

    #[test]
    fn exclusive_uses_foreground_monitor_before_bounds_settle() {
        let fg = WindowCandidate {
            rect: RECT::default(),
            ..game()
        };
        let other = WindowCandidate {
            monitor_hmon: 20,
            rect: RECT {
                top: 10,
                ..SECONDARY
            },
            ..game()
        };
        assert_eq!(
            resolve_monitor_fullscreen(
                &[PRIMARY, SECONDARY],
                &[10, 20],
                Some(&fg),
                &[None, Some(other)],
                1,
                true
            ),
            [true, false]
        );
        assert!(!is_fullscreen_window_for_monitor(
            &fg, 1, 10, PRIMARY, false
        ));
    }

    #[test]
    fn borderless_stays_hidden_when_focus_moves_to_secondary() {
        let fg = WindowCandidate {
            monitor_hmon: 20,
            rect: RECT {
                top: 10,
                ..SECONDARY
            },
            ..game()
        };
        assert_eq!(
            resolve_monitor_fullscreen(
                &[PRIMARY, SECONDARY],
                &[10, 20],
                Some(&fg),
                &[Some(game()), None],
                1,
                false
            ),
            [true, false]
        );
    }

    #[test]
    fn foreground_window_blocks_a_covered_game() {
        let fg = WindowCandidate {
            rect: RECT {
                bottom: 1799,
                ..PRIMARY
            },
            ..game()
        };
        assert_eq!(
            resolve_monitor_fullscreen(&[PRIMARY], &[10], Some(&fg), &[Some(game())], 1, false),
            [false]
        );
        assert_eq!(
            resolve_monitor_fullscreen(&[PRIMARY], &[10], Some(&game()), &[None], 1, false),
            [true]
        );
    }

    #[test]
    fn desktop_minimized_hidden_cloaked_own_and_overlay_windows_never_qualify() {
        for name in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "EdgeUiInputTopWndClass",
            "Shell_InputSwitchTopLevelWindow",
        ] {
            assert!(shell_class(name));
        }
        assert!(!shell_class("RiotWindowClass"));
        for win in [
            WindowCandidate {
                is_shell_or_desktop: true,
                ..game()
            },
            WindowCandidate {
                iconic: true,
                ..game()
            },
            WindowCandidate {
                visible: false,
                ..game()
            },
            WindowCandidate {
                cloaked: true,
                ..game()
            },
            WindowCandidate { pid: 1, ..game() },
            WindowCandidate {
                is_tool_or_transparent_overlay: true,
                ..game()
            },
        ] {
            assert!(!is_fullscreen_window_for_monitor(
                &win, 1, 10, PRIMARY, true
            ));
            assert_eq!(
                resolve_monitor_fullscreen(&[PRIMARY], &[10], Some(&win), &[Some(win)], 1, false),
                [false]
            );
        }
    }

    #[test]
    fn maximized_titled_window_is_not_borderless_fullscreen() {
        let win = WindowCandidate {
            is_maximized_titled: true,
            ..game()
        };
        assert!(!is_fullscreen_window_for_monitor(
            &win, 1, 10, PRIMARY, false
        ));
        assert!(is_fullscreen_window_for_monitor(&win, 1, 10, PRIMARY, true));
    }
}
