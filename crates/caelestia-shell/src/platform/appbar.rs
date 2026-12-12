//! Multi-monitor 4-edge `SHAppBarMessage` frame manager (`ABE_LEFT`, `ABE_TOP`,
//! `ABE_RIGHT`, `ABE_BOTTOM`) with panic-safe / Ctrl+C-safe `ABM_REMOVE` cleanup
//! and `ABN_FULLSCREENAPP` detection.
//!
//! Reserving all 4 frame edges via Windows AppBars shrinks each monitor's `rcWork`
//! to the exact inner Caelestia frame so GlazeWM automatically tiles all windows
//! neatly inside the rounded shell border — and automatically restores full work
//! area on exit.

use std::mem::{size_of, zeroed};
use std::sync::{Mutex, OnceLock};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, ABN_FULLSCREENAPP, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
    WM_APP, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::event_bus::EventSender;
use crate::platform::monitors::MonitorDesc;
use caelestia_core::state::ShellEvent;

pub const WM_APPBAR_CALLBACK: u32 = WM_APP + 201;

static ACTIVE_APPBARS: OnceLock<Mutex<Vec<(isize, String, RECT, bool)>>> = OnceLock::new();
static APPBAR_SENDER: OnceLock<EventSender> = OnceLock::new();

fn registry() -> &'static Mutex<Vec<(isize, String, RECT, bool)>> {
    ACTIVE_APPBARS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn init_appbar_class(hinst: HINSTANCE, sender: EventSender) {
    let _ = APPBAR_SENDER.set(sender);
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(appbar_wnd_proc),
        hInstance: hinst,
        lpszClassName: w!("CaelestiaAppBar"),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }
}

unsafe extern "system" fn appbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APPBAR_CALLBACK && wparam.0 as u32 == ABN_FULLSCREENAPP {
        let mut is_fs = lparam.0 != 0;
        let entry = registry()
            .lock()
            .ok()
            .and_then(|g| g.iter().find(|(h, _, _, _)| *h == hwnd.0 as isize).cloned());
        if let Some((_, dev, mon_rc, watch_fs)) = entry {
            if !watch_fs {
                return LRESULT(0);
            }
            if is_fs {
                // Only treat as fullscreen if the actual foreground window belongs to ANOTHER
                // process, is not the desktop shell, and truly covers this monitor's full rect!
                let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                let mut fg_pid = 0u32;
                let mut fg_rc = RECT::default();
                let mut cls = [0u16; 64];
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(fg, &mut fg_rc);
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClassNameW(fg, &mut cls);
                }
                let cls_end = cls.iter().position(|&c| c == 0).unwrap_or(cls.len());
                let cls_name = String::from_utf16_lossy(&cls[..cls_end]);
                let is_desktop = cls_name == "Progman" || cls_name == "WorkerW" || cls_name == "Shell_TrayWnd";
                let covers_mon = fg_rc.left <= mon_rc.left
                    && fg_rc.top <= mon_rc.top
                    && fg_rc.right >= mon_rc.right
                    && fg_rc.bottom >= mon_rc.bottom;
                if fg.is_invalid() || fg_pid == std::process::id() || is_desktop || !covers_mon {
                    is_fs = false;
                }
            }
            if let Some(tx) = APPBAR_SENDER.get() {
                tx.send(ShellEvent::FullscreenChanged {
                    monitor_device: dev,
                    is_fullscreen: is_fs,
                });
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct EdgeAppBar {
    hwnd: HWND,
    edge: u32,
    thickness: i32,
}

impl EdgeAppBar {
    fn register(
        hinst: HINSTANCE,
        mon: &MonitorDesc,
        edge: u32,
        thickness: i32,
        watch_fs: bool,
    ) -> Result<Self> {
        let (x, y, w, h) = edge_rect_xywh(mon.rect, edge, thickness);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("CaelestiaAppBar"),
                w!("CaelestiaAppBar"),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst),
                None,
            )?
        };

        let mut abd: APPBARDATA = unsafe { zeroed() };
        abd.cbSize = size_of::<APPBARDATA>() as u32;
        abd.hWnd = hwnd;
        abd.uCallbackMessage = WM_APPBAR_CALLBACK;
        unsafe {
            SHAppBarMessage(ABM_NEW, &mut abd);
        }

        if let Ok(mut g) = registry().lock() {
            g.push((hwnd.0 as isize, mon.device_name.clone(), mon.rect, watch_fs));
        }

        let mut bar = Self { hwnd, edge, thickness };
        bar.set_pos(mon, thickness);
        Ok(bar)
    }

    fn set_pos(&mut self, mon: &MonitorDesc, thickness: i32) {
        self.thickness = thickness;
        let mut abd: APPBARDATA = unsafe { zeroed() };
        abd.cbSize = size_of::<APPBARDATA>() as u32;
        abd.hWnd = self.hwnd;
        abd.uEdge = self.edge;
        abd.rc = match self.edge {
            ABE_LEFT => RECT {
                left: mon.rect.left,
                top: mon.rect.top,
                right: mon.rect.left + thickness,
                bottom: mon.rect.bottom,
            },
            ABE_TOP => RECT {
                left: mon.rect.left,
                top: mon.rect.top,
                right: mon.rect.right,
                bottom: mon.rect.top + thickness,
            },
            ABE_RIGHT => RECT {
                left: mon.rect.right - thickness,
                top: mon.rect.top,
                right: mon.rect.right,
                bottom: mon.rect.bottom,
            },
            ABE_BOTTOM => RECT {
                left: mon.rect.left,
                top: mon.rect.bottom - thickness,
                right: mon.rect.right,
                bottom: mon.rect.bottom,
            },
            _ => mon.rect,
        };
        unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            match self.edge {
                ABE_LEFT => abd.rc.right = abd.rc.left + thickness,
                ABE_TOP => abd.rc.bottom = abd.rc.top + thickness,
                ABE_RIGHT => abd.rc.left = abd.rc.right - thickness,
                ABE_BOTTOM => abd.rc.top = abd.rc.bottom - thickness,
                _ => {}
            }
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
    }
}

impl Drop for EdgeAppBar {
    fn drop(&mut self) {
        remove_appbar_hwnd(self.hwnd);
        if let Ok(mut g) = registry().lock() {
            g.retain(|(h, _, _, _)| *h != self.hwnd.0 as isize);
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn edge_rect_xywh(r: RECT, edge: u32, t: i32) -> (i32, i32, i32, i32) {
    let w = (r.right - r.left).max(1);
    let h = (r.bottom - r.top).max(1);
    match edge {
        ABE_LEFT => (r.left, r.top, t.max(1), h),
        ABE_TOP => (r.left, r.top, w, t.max(1)),
        ABE_RIGHT => (r.right - t, r.top, t.max(1), h),
        ABE_BOTTOM => (r.left, r.bottom - t, w, t.max(1)),
        _ => (r.left, r.top, t.max(1), h),
    }
}

/// Reserves all 4 edges of the Caelestia frame (left bar + top/right/bottom border)
/// so GlazeWM automatically tiles every window inside the rounded shell border.
pub struct FrameAppBars {
    bars: Vec<EdgeAppBar>,
}

impl FrameAppBars {
    pub fn register(hinst: HINSTANCE, mon: &MonitorDesc, left_px: i32, border_px: i32) -> Result<Self> {
        let mut bars = Vec::with_capacity(4);
        if left_px > 0 {
            bars.push(EdgeAppBar::register(hinst, mon, ABE_LEFT, left_px, true)?);
        }
        if border_px > 0 {
            bars.push(EdgeAppBar::register(hinst, mon, ABE_TOP, border_px, false)?);
            bars.push(EdgeAppBar::register(hinst, mon, ABE_RIGHT, border_px, false)?);
            bars.push(EdgeAppBar::register(hinst, mon, ABE_BOTTOM, border_px, false)?);
        }
        Ok(Self { bars })
    }

    pub fn set_pos(&mut self, mon: &MonitorDesc, left_px: i32, border_px: i32) {
        for bar in &mut self.bars {
            let t = if bar.edge == ABE_LEFT { left_px } else { border_px };
            bar.set_pos(mon, t);
        }
    }
}

fn remove_appbar_hwnd(hwnd: HWND) {
    let mut abd: APPBARDATA = unsafe { zeroed() };
    abd.cbSize = size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

/// Called from panic hook and Ctrl+C handler to guarantee zero orphaned work-area strips.
pub fn emergency_remove_all_appbars() {
    crate::services::tray::stop_tray_service();
    if let Ok(mut g) = registry().lock() {
        for (raw, _, _, _) in g.drain(..) {
            remove_appbar_hwnd(HWND(raw as *mut _));
        }
    }
}
