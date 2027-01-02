//! Multi-monitor 4-edge `SHAppBarMessage` frame manager (`ABE_LEFT`, `ABE_TOP`,
//! `ABE_RIGHT`, `ABE_BOTTOM`) with panic-safe / Ctrl+C-safe `ABM_REMOVE` cleanup
//! and `ABN_FULLSCREENAPP` detection.
//!
//! Reserving all 4 frame edges via Windows AppBars shrinks each monitor's `rcWork`
//! to the exact inner Caelestia frame so MotionWM automatically tiles all windows
//! neatly inside the rounded shell border — and automatically restores full work
//! area on exit.

use std::mem::{size_of, zeroed};
use std::sync::Mutex;

use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, ABN_FULLSCREENAPP, ABN_POSCHANGED, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SendMessageTimeoutW,
    CS_HREDRAW, CS_VREDRAW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_APP, WM_NULL, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use caelestia_core::config::BarPosition;

use crate::platform::monitors::MonitorDesc;

pub const WM_APPBAR_CALLBACK: u32 = WM_APP + 201;

static ACTIVE_APPBARS: Mutex<Vec<(isize, bool)>> = Mutex::new(Vec::new());

/// Explorer owns the AppBar service. A hung tray window would otherwise block
/// `SHAppBarMessage` on the UI thread for several seconds.
pub fn explorer_shell_responsive() -> bool {
    let Some(tray_hwnd) = crate::services::tray::find_explorer_tray(HWND::default()) else {
        return false;
    };
    unsafe {
        SendMessageTimeoutW(
            tray_hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            250,
            None,
        )
        .0 != 0
    }
}

pub fn init_appbar_class(hinst: HINSTANCE) {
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
    if msg == WM_APPBAR_CALLBACK && wparam.0 as u32 == ABN_POSCHANGED {
        // Explorer also sends this during our own ABM_SETPOS calls. Check once
        // after the frame settles, outside the synchronous shell callback.
        crate::push_ui(crate::UiMsg::WorkAreaChanged);
        return LRESULT(0);
    }
    if msg == WM_APPBAR_CALLBACK && wparam.0 as u32 == ABN_FULLSCREENAPP {
        if ACTIVE_APPBARS.lock().is_ok_and(|bars| {
            bars.iter().any(|&(raw, watch_fs)| raw == hwnd.0 as isize && watch_fs)
        }) {
            crate::push_ui(crate::UiMsg::FullscreenProbe);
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
        if !explorer_shell_responsive() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(Error::new(E_FAIL, "Explorer Shell_TrayWnd unresponsive"));
        }
        if unsafe { SHAppBarMessage(ABM_NEW, &mut abd) } == 0 {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(Error::new(E_FAIL, "Explorer rejected ABM_NEW"));
        }

        if let Ok(mut g) = ACTIVE_APPBARS.lock() {
            g.push((hwnd.0 as isize, watch_fs));
        }

        let bar = Self { hwnd, edge, thickness };
        bar.set_pos(mon)?;
        Ok(bar)
    }

    fn set_pos(&self, mon: &MonitorDesc) -> Result<()> {
        let thickness = self.thickness;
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
        if !explorer_shell_responsive() {
            return Err(Error::new(E_FAIL, "Explorer Shell_TrayWnd unresponsive"));
        }
        unsafe {
            if SHAppBarMessage(ABM_QUERYPOS, &mut abd) == 0 {
                return Err(Error::new(E_FAIL, "Explorer rejected ABM_QUERYPOS"));
            }
        }
        match self.edge {
            ABE_LEFT => abd.rc.right = abd.rc.left + thickness,
            ABE_TOP => abd.rc.bottom = abd.rc.top + thickness,
            ABE_RIGHT => abd.rc.left = abd.rc.right - thickness,
            ABE_BOTTOM => abd.rc.top = abd.rc.bottom - thickness,
            _ => {}
        }
        if !explorer_shell_responsive() {
            return Err(Error::new(E_FAIL, "Explorer Shell_TrayWnd unresponsive"));
        }
        unsafe {
            if SHAppBarMessage(ABM_SETPOS, &mut abd) == 0 {
                return Err(Error::new(E_FAIL, "Explorer rejected ABM_SETPOS"));
            }
        }
        Ok(())
    }
}

impl Drop for EdgeAppBar {
    fn drop(&mut self) {
        remove_appbar_hwnd(self.hwnd);
        if let Ok(mut g) = ACTIVE_APPBARS.lock() {
            g.retain(|(h, _)| *h != self.hwnd.0 as isize);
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

fn position_to_edge(position: BarPosition) -> u32 {
    match position {
        BarPosition::Left => ABE_LEFT,
        BarPosition::Right => ABE_RIGHT,
        BarPosition::Top => ABE_TOP,
        BarPosition::Bottom => ABE_BOTTOM,
    }
}

/// Computes `(edge, thickness_px, watch_fs)` reservations for a given bar position.
/// Borderless styles (`border_px <= 0`) reserve only the primary bar edge.
fn edge_specs(position: BarPosition, bar_px: i32, border_px: i32) -> [Option<(u32, i32, bool)>; 4] {
    let primary = position_to_edge(position);
    let mut specs = [None; 4];
    let mut n = 0usize;
    if bar_px > 0 {
        specs[n] = Some((primary, bar_px, true));
        n += 1;
    }
    if border_px > 0 {
        for edge in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM] {
            if edge != primary {
                specs[n] = Some((edge, border_px, false));
                n += 1;
            }
        }
    }
    specs
}

/// Reserves screen edges via Windows AppBars (`Frame`: all 4 edges;
/// borderless styles: only the primary bar edge) so MotionWM automatically
/// tiles every window inside the shell geometry.
pub struct FrameAppBars {
    bars: Vec<EdgeAppBar>,
}

impl FrameAppBars {
    pub fn register_for_position(
        hinst: HINSTANCE,
        mon: &MonitorDesc,
        position: BarPosition,
        bar_px: i32,
        border_px: i32,
    ) -> Result<Self> {
        let specs = edge_specs(position, bar_px, border_px);
        let count = specs.iter().filter(|s| s.is_some()).count();
        let mut bars = Vec::with_capacity(count);
        for (edge, thickness, watch_fs) in specs.into_iter().flatten() {
            bars.push(EdgeAppBar::register(hinst, mon, edge, thickness, watch_fs)?);
        }
        Ok(Self { bars })
    }

    /// A taskbar or another dock can reserve additional space on any edge.
    pub fn is_reserved(&self, monitor: RECT, work: RECT) -> bool {
        self.bars.iter().all(|bar| edge_reserved(monitor, work, bar.edge, bar.thickness))
    }
}

fn edge_reserved(monitor: RECT, work: RECT, edge: u32, thickness: i32) -> bool {
    match edge {
        ABE_LEFT => work.left - monitor.left >= thickness,
        ABE_TOP => work.top - monitor.top >= thickness,
        ABE_RIGHT => monitor.right - work.right >= thickness,
        ABE_BOTTOM => monitor.bottom - work.bottom >= thickness,
        _ => false,
    }
}

fn remove_appbar_hwnd(hwnd: HWND) {
    if !explorer_shell_responsive() {
        return;
    }
    let mut abd: APPBARDATA = unsafe { zeroed() };
    abd.cbSize = size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_work_area_or_partial_reservation_needs_repair() {
        let monitor = RECT { left: 0, top: 0, right: 2880, bottom: 1800 };
        let work = RECT { left: 105, top: 18, right: 2862, bottom: 1782 };
        for (edge, size) in [(ABE_LEFT, 105), (ABE_TOP, 18), (ABE_RIGHT, 18), (ABE_BOTTOM, 18)] {
            assert!(!edge_reserved(monitor, monitor, edge, size));
            assert!(!edge_reserved(monitor, work, edge, size + 1));
            assert!(edge_reserved(monitor, work, edge, size));
        }
    }

    #[test]
    fn a_portrait_display_left_of_primary_can_also_have_a_taskbar() {
        let monitor = RECT { left: -1080, top: 0, right: 0, bottom: 1920 };
        let work = RECT { left: -1022, top: 10, right: -10, bottom: 1850 };
        assert!(edge_reserved(monitor, work, ABE_LEFT, 58));
        assert!(edge_reserved(monitor, work, ABE_RIGHT, 10));
        assert!(edge_reserved(monitor, work, ABE_BOTTOM, 10));
        assert!(!edge_reserved(monitor, RECT { left: -1080, ..work }, ABE_LEFT, 58));
    }

    #[test]
    fn borderless_position_reserves_only_primary_edge() {
        let monitor = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let bar_px = 56;
        let cases = [
            (BarPosition::Left, ABE_LEFT, (0, 0, 56, 1080), RECT { left: 56, top: 0, right: 1920, bottom: 1080 }),
            (BarPosition::Right, ABE_RIGHT, (1864, 0, 56, 1080), RECT { left: 0, top: 0, right: 1864, bottom: 1080 }),
            (BarPosition::Top, ABE_TOP, (0, 0, 1920, 56), RECT { left: 0, top: 56, right: 1920, bottom: 1080 }),
            (BarPosition::Bottom, ABE_BOTTOM, (0, 1024, 1920, 56), RECT { left: 0, top: 0, right: 1920, bottom: 1024 }),
        ];

        for (pos, expected_edge, expected_xywh, work) in cases {
            let specs: Vec<_> = edge_specs(pos, bar_px, 0).into_iter().flatten().collect();
            assert_eq!(specs, vec![(expected_edge, bar_px, true)]);
            assert_eq!(edge_rect_xywh(monitor, expected_edge, bar_px), expected_xywh);
            assert!(edge_reserved(monitor, work, expected_edge, bar_px));
            assert!(!edge_reserved(monitor, monitor, expected_edge, bar_px));
        }

        // Zero bar_px and zero border_px reserves nothing.
        for pos in [BarPosition::Left, BarPosition::Right, BarPosition::Top, BarPosition::Bottom] {
            assert!(edge_specs(pos, 0, 0).into_iter().flatten().next().is_none());
        }
    }

    #[test]
    fn framed_position_reserves_primary_and_three_border_edges() {
        let monitor = RECT { left: 100, top: 50, right: 2020, bottom: 1130 };
        let bar_px = 60;
        let border_px = 12;
        let cases = [
            (BarPosition::Left, ABE_LEFT, RECT { left: 160, top: 62, right: 2008, bottom: 1118 }),
            (BarPosition::Right, ABE_RIGHT, RECT { left: 112, top: 62, right: 1960, bottom: 1118 }),
            (BarPosition::Top, ABE_TOP, RECT { left: 112, top: 110, right: 2008, bottom: 1118 }),
            (BarPosition::Bottom, ABE_BOTTOM, RECT { left: 112, top: 62, right: 2008, bottom: 1070 }),
        ];

        for (pos, primary, work) in cases {
            let specs: Vec<_> = edge_specs(pos, bar_px, border_px).into_iter().flatten().collect();
            assert_eq!(specs.len(), 4);
            assert_eq!(specs[0], (primary, bar_px, true));
            for &(edge, thickness, watch_fs) in &specs[1..] {
                assert_ne!(edge, primary);
                assert_eq!(thickness, border_px);
                assert!(!watch_fs);
            }
            for &(edge, thickness, _) in &specs {
                assert!(edge_reserved(monitor, work, edge, thickness));
                assert!(!edge_reserved(monitor, work, edge, thickness + 1));
            }
        }
    }
}
