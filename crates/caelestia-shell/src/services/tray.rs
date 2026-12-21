//! Pure Win32 proxy `Shell_TrayWnd` system tray capture (no DLL injection).
//!
//! Incorporates all Phase 0 empirical findings:
//! 1. Forward `WM_COPYDATA` STRICTLY to `explorer.exe`'s `Shell_TrayWnd` (never to another proxy).
//! 2. Immediately downscale captured HICONs to 64x64 BGRA8 and destroy GDI handles.
//! 3. On `explorer.exe` restart, prune ONLY dead HWNDs (`!IsWindow`), reclaim `HWND_TOPMOST`,
//!    and re-broadcast `TaskbarCreated` after a 1.5s settle delay.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows::core::{w, GUID};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, SetBrushOrgEx,
    SetStretchBltMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    DrawIconEx, FindWindowExW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    IsHungAppWindow, IsWindow, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SendMessageTimeoutW, SetCursorPos, SetForegroundWindow, SetWindowPos, TranslateMessage, ASFW_ANY, CS_HREDRAW,
    CS_VREDRAW, DI_NORMAL, HICON, HWND_BROADCAST, HWND_TOPMOST, MSG, SMTO_ABORTIFHUNG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WM_CONTEXTMENU, WM_COPYDATA, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::event_bus::EventSender;
use caelestia_core::state::{SharedBitmap, ShellEvent, TrayIconInfo};

const SHELL_TRAY_SIGNATURE: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;

const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;

#[repr(C)]
#[derive(Clone, Copy)]
struct NotifyIconData32W {
    cbSize: u32,
    hWnd: u32,
    uID: u32,
    uFlags: u32,
    uCallbackMessage: u32,
    hIcon: u32,
    szTip: [u16; 128],
    dwState: u32,
    dwStateMask: u32,
    szInfo: [u16; 256],
    uTimeoutOrVersion: u32,
    szInfoTitle: [u16; 64],
    dwInfoFlags: u32,
    guidItem: GUID,
    hBalloonIcon: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ShellTrayDataHeader {
    dwSignature: u32,
    dwMessage: u32,
}

static TRAY_MAP: OnceLock<Mutex<HashMap<(usize, u32), TrayIconInfo>>> = OnceLock::new();
static TRAY_SENDER: OnceLock<EventSender> = OnceLock::new();
static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static EXPLORER_HWND: AtomicIsize = AtomicIsize::new(0);
static PROXY_HWND: AtomicIsize = AtomicIsize::new(0);
static SELF_BROADCASTING: AtomicBool = AtomicBool::new(false);
static TRAY_COPYDATA_COUNT: AtomicU32 = AtomicU32::new(0);

pub fn tray_debug_counts() -> (u32, usize) {
    let n = map().lock().map(|g| g.len()).unwrap_or(0);
    (TRAY_COPYDATA_COUNT.load(Ordering::Relaxed), n)
}

fn map() -> &'static Mutex<HashMap<(usize, u32), TrayIconInfo>> {
    TRAY_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn find_explorer_tray(exclude: HWND) -> Option<HWND> {
    let mut explorer_pids = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe: PROCESSENTRY32W = zeroed();
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                    if String::from_utf16_lossy(&pe.szExeFile[..end]).eq_ignore_ascii_case("explorer.exe") {
                        explorer_pids.push(pe.th32ProcessID);
                    }
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }

        let mut cur = HWND::default();
        loop {
            match FindWindowExW(None, Some(cur), w!("Shell_TrayWnd"), None) {
                Ok(h) if !h.is_invalid() => {
                    cur = h;
                    if h == exclude {
                        continue;
                    }
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if explorer_pids.contains(&pid) {
                        return Some(h);
                    }
                }
                _ => break,
            }
        }
    }
    None
}

pub fn explorer_tray_ready() -> bool {
    find_explorer_tray(HWND::default()).is_some()
}

fn rasterize_tray_icon(hicon_raw: u32) -> Option<(u32,u32,Vec<u8>)> {
    rasterize_icon::<64>(HICON(hicon_raw as usize as *mut _))
}

/// Keep the source resolution for large application icons; tray tiles use 64px.
pub(super) fn rasterize_icon<const SZ:i32>(icon:HICON) -> Option<(u32, u32, Vec<u8>)> {
    if icon.is_invalid() {
        return None;
    }
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        SetStretchBltMode(hdc, HALFTONE);
        let _ = SetBrushOrgEx(hdc, 0, 0, None);
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = SZ;
        bmi.bmiHeader.biHeight = -SZ; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(hbm) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc);
            return None;
        }
        std::ptr::write_bytes(bits as *mut u8, 0, (SZ * SZ * 4) as usize);
        let old = SelectObject(hdc, hbm.into());
        let ok = DrawIconEx(
            hdc,
            0,
            0,
            icon,
            SZ,
            SZ,
            0,
            None,
            DI_NORMAL,
        )
        .is_ok();
        let mut buf = vec![0u8; (SZ * SZ * 4) as usize];
        if ok {
            std::ptr::copy_nonoverlapping(bits as *const u8, buf.as_mut_ptr(), buf.len());
            // Detect legacy GDI icons where DrawIconEx writes RGB but leaves alpha=0 everywhere.
            let any_alpha = buf.chunks_exact(4).any(|px| px[3] != 0);
            if !any_alpha {
                // Recover exact mask alpha by drawing the same HICON onto a white background.
                let mut white = vec![0xFFu8; (SZ * SZ * 4) as usize];
                std::ptr::copy_nonoverlapping(white.as_ptr(), bits as *mut u8, white.len());
                if DrawIconEx(
                    hdc,
                    0,
                    0,
                    icon,
                    SZ,
                    SZ,
                    0,
                    None,
                    DI_NORMAL,
                )
                .is_ok()
                {
                    std::ptr::copy_nonoverlapping(bits as *const u8, white.as_mut_ptr(), white.len());
                    for (b_px, w_px) in buf.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
                        // On black bg: C*a; on white bg: C*a + 255*(1-a) => a = 255 - (W - B)
                        let ab = 255i32 - (w_px[0] as i32 - b_px[0] as i32);
                        let ag = 255i32 - (w_px[1] as i32 - b_px[1] as i32);
                        let ar = 255i32 - (w_px[2] as i32 - b_px[2] as i32);
                        let a = ((ab + ag + ar) / 3).clamp(0, 255) as u8;
                        b_px[3] = a; // RGB in b_px is already premultiplied against black!
                    }
                }
            } else {
                // Premultiply straight alpha for Direct2D B8G8R8A8_UNORM premultiplied surfaces
                for px in buf.chunks_exact_mut(4) {
                    let a = px[3] as u32;
                    if a < 255 {
                        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                    }
                }
            }
        }
        SelectObject(hdc, old);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(hdc);
        if ok { Some((SZ as u32, SZ as u32, buf)) } else { None }
    }
}

fn update_icon_pixels(entry: &mut TrayIconInfo, bmp: (u32, u32, Vec<u8>)) -> bool {
    // An HICON can be reused with new contents. Compare the actual pixels.
    if entry.icon_bgra.as_deref() == Some(&bmp) {
        return false;
    }
    entry.icon_bgra = Some(SharedBitmap::new(bmp));
    true
}

#[test]
fn duplicate_pixels_keep_the_shared_snapshot() {
    let mut entry = TrayIconInfo {
        hwnd: 1, uid: 2, pid: 3, callback_msg: 0, version: 0,
        tooltip: String::new(), hidden: false, icon_bgra: None,
    };
    let pixels = (1, 1, vec![0, 0, 0, 255]);
    assert!(update_icon_pixels(&mut entry, pixels.clone()));
    let snapshot = entry.clone();
    assert!(!update_icon_pixels(&mut entry, pixels));
    assert!(SharedBitmap::ptr_eq(snapshot.icon_bgra.as_ref().unwrap(), entry.icon_bgra.as_ref().unwrap()));
    assert!(update_icon_pixels(&mut entry, (1, 1, vec![1, 0, 0, 255])));
    assert_eq!(snapshot.icon_bgra.unwrap().2[0], 0);
}

fn publish_snapshot(changed: bool) {
    // A full event queue must not make a dropped update look like a duplicate
    // on the next tray message. Accessed under the tray map lock.
    static RETRY: AtomicBool = AtomicBool::new(false);
    if let (Ok(mut g), Some(tx)) = (map().lock(), TRAY_SENDER.get()) {
        // Prune dead HWNDs (e.g. crashed apps or old explorer.exe instances)
        let previous_len = g.len();
        g.retain(|&(h, _), _| unsafe { IsWindow(Some(HWND(h as *mut _))) }.as_bool());
        if !changed && g.len() == previous_len && !RETRY.load(Ordering::Relaxed) {
            return;
        }
        let mut list: Vec<TrayIconInfo> = g.values().filter(|i| !i.hidden && i.icon_bgra.is_some()).cloned().collect();
        list.sort_by_cached_key(|icon| (icon.tooltip.to_lowercase(), icon.uid));
        RETRY.store(!tx.try_send(ShellEvent::TrayUpdated(list)), Ordering::Relaxed);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let wm_tc = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if wm_tc != 0 && msg == wm_tc {
        if !SELF_BROADCASTING.load(Ordering::Relaxed) {
            // Explorer restarted! Re-discover Explorer, reclaim top Z-order, preserve living icons!
            if let Some(exp) = find_explorer_tray(hwnd) {
                EXPLORER_HWND.store(exp.0 as isize, Ordering::Relaxed);
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            publish_snapshot(true);
            if let Some(tx) = TRAY_SENDER.get() {
                tx.send(ShellEvent::ExplorerRestarted);
            }
            // Schedule a delayed settle re-broadcast so newly restarted Explorer & apps synchronize
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(1500));
                let p = HWND(PROXY_HWND.load(Ordering::Relaxed) as *mut _);
                if unsafe { IsWindow(Some(p)) }.as_bool() {
                    if let Some(exp) = find_explorer_tray(p) {
                        EXPLORER_HWND.store(exp.0 as isize, Ordering::Relaxed);
                    }
                    unsafe {
                        let _ = SetWindowPos(p, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                    SELF_BROADCASTING.store(true, Ordering::Relaxed);
                    let _ = unsafe { PostMessageW(Some(HWND_BROADCAST), wm_tc, WPARAM(0), LPARAM(0)) };
                    thread::sleep(Duration::from_millis(300));
                    SELF_BROADCASTING.store(false, Ordering::Relaxed);
                }
            });
        }
        return LRESULT(0);
    }

    if msg == windows::Win32::UI::WindowsAndMessaging::WM_CLOSE {
        unsafe {
            let _ = DestroyWindow(hwnd);
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
        }
        return LRESULT(0);
    }

    if msg == WM_COPYDATA {
        TRAY_COPYDATA_COUNT.fetch_add(1, Ordering::Relaxed);
        if lparam.0 == 0 {
            return LRESULT(0);
        }
        let cds = unsafe { std::ptr::read_unaligned(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData == 1
            && !cds.lpData.is_null()
            && cds.cbData as usize >= size_of::<ShellTrayDataHeader>() + 24
        {
            let hdr = unsafe { std::ptr::read_unaligned(cds.lpData as *const ShellTrayDataHeader) };
            if hdr.dwSignature == SHELL_TRAY_SIGNATURE {
                let mut nid: NotifyIconData32W = unsafe { zeroed() };
                let avail = cds.cbData as usize - size_of::<ShellTrayDataHeader>();
                let copy_len = avail.min(size_of::<NotifyIconData32W>());
                unsafe {
                    let src = (cds.lpData as *const u8).add(size_of::<ShellTrayDataHeader>());
                    std::ptr::copy_nonoverlapping(src, &mut nid as *mut _ as *mut u8, copy_len);
                }
                let key = (nid.hWnd as usize, nid.uID);
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(HWND(nid.hWnd as usize as *mut _), Some(&mut pid));
                }
                let mut changed = false;
                if let Ok(mut g) = map().lock() {
                    match hdr.dwMessage {
                        NIM_ADD | NIM_MODIFY => {
                            let entry = g.entry(key).or_insert_with(|| TrayIconInfo {
                                hwnd: nid.hWnd as usize,
                                uid: nid.uID,
                                pid,
                                callback_msg: 0,
                                version: 0,
                                tooltip: String::new(),
                                hidden: false,
                                icon_bgra: None,
                            });
                            if entry.pid == 0 && pid != 0 {
                                entry.pid = pid;
                                changed = true;
                            }
                            if (nid.uFlags & NIF_MESSAGE) != 0 {
                                changed |= entry.callback_msg != nid.uCallbackMessage;
                                entry.callback_msg = nid.uCallbackMessage;
                            }
                            if (nid.uFlags & NIF_ICON) != 0 && nid.hIcon != 0 {
                                if let Some(bmp) = rasterize_tray_icon(nid.hIcon) {
                                    changed |= update_icon_pixels(entry, bmp);
                                }
                            }
                            if (nid.uFlags & NIF_TIP) != 0 {
                                let end = nid.szTip.iter().position(|&c| c == 0).unwrap_or(nid.szTip.len());
                                let tip = String::from_utf16_lossy(&nid.szTip[..end]);
                                changed |= entry.tooltip != tip;
                                entry.tooltip = tip;
                            }
                            if (nid.uFlags & NIF_STATE) != 0 && (nid.dwStateMask & 1) != 0 {
                                let hidden = (nid.dwState & 1) != 0;
                                changed |= entry.hidden != hidden;
                                entry.hidden = hidden;
                            }
                        }
                        NIM_DELETE => {
                            changed = g.remove(&key).is_some();
                        }
                        NIM_SETVERSION => {
                            if let Some(entry) = g.get_mut(&key) {
                                changed = entry.version != nid.uTimeoutOrVersion;
                                entry.version = nid.uTimeoutOrVersion;
                            }
                        }
                        _ => {}
                    }
                }
                if changed || matches!(hdr.dwMessage, NIM_ADD | NIM_MODIFY) {
                    publish_snapshot(changed);
                }
            }
        }

        // Forward STRICTLY to Explorer's Shell_TrayWnd (never to another proxy!)
        let mut forward_res = 1usize;
        let mut exp_raw = EXPLORER_HWND.load(Ordering::Relaxed);
        if exp_raw == 0 || !unsafe { IsWindow(Some(HWND(exp_raw as *mut _))) }.as_bool() {
            if let Some(exp) = find_explorer_tray(hwnd) {
                exp_raw = exp.0 as isize;
                EXPLORER_HWND.store(exp_raw, Ordering::Relaxed);
            }
        }
        if exp_raw != 0 {
            let exp_hwnd = HWND(exp_raw as *mut _);
            if unsafe { IsWindow(Some(exp_hwnd)) }.as_bool() {
                let mut res = 0usize;
                let _ = unsafe {
                    SendMessageTimeoutW(
                        exp_hwnd,
                        WM_COPYDATA,
                        wparam,
                        lparam,
                        SMTO_ABORTIFHUNG,
                        200,
                        Some(&mut res),
                    )
                };
                forward_res = res;
            }
        }
        return LRESULT(forward_res as isize);
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// Never wait on window creation from the UI thread. A rebuild may cancel a
// starting proxy, but its slot stays reserved until its HWND is destroyed.
const IDLE: u8 = 0;
const STARTING: u8 = 1;
const ACTIVE: u8 = 2;
const CANCELLED: u8 = 3;
static PROXY_STATE: AtomicU8 = AtomicU8::new(IDLE);
static PENDING_TRAY_SENDER: Mutex<Option<EventSender>> = Mutex::new(None);

struct ProxySlot<'a>(&'a AtomicU8);

impl<'a> ProxySlot<'a> {
    fn acquire(state: &'a AtomicU8) -> Option<Self> {
        state.compare_exchange(IDLE, STARTING, Ordering::AcqRel, Ordering::Acquire)
            .ok().map(|_| Self(state))
    }

    fn activate(&self) -> bool {
        self.0.compare_exchange(STARTING, ACTIVE, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
}

impl Drop for ProxySlot<'_> {
    fn drop(&mut self) {
        self.0.store(IDLE, Ordering::Release);
        let pending = PENDING_TRAY_SENDER.lock().ok().and_then(|mut sender| sender.take());
        if let Some(sender) = pending {
            spawn_tray_service(sender);
        }
    }
}

fn cancel_start(state: &AtomicU8) -> u8 {
    match state.compare_exchange(STARTING, CANCELLED, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => CANCELLED,
        Err(current) => current,
    }
}

pub fn spawn_tray_service(sender: EventSender) {
    let Some(slot) = ProxySlot::acquire(&PROXY_STATE) else {
        if let Ok(mut pending) = PENDING_TRAY_SENDER.lock() {
            *pending = Some(sender);
        }
        return;
    };
    let _ = TRAY_SENDER.set(sender);
    thread::Builder::new()
        .name("tray-proxy".into())
        .spawn(move || {
            let hinst: HINSTANCE = match unsafe { GetModuleHandleW(None) } {
                Ok(h) => h.into(),
                Err(_) => return,
            };
            let wm_tc = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
            WM_TASKBAR_CREATED.store(wm_tc, Ordering::Relaxed);

            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst,
                lpszClassName: w!("Shell_TrayWnd"),
                ..Default::default()
            };
            unsafe { RegisterClassW(&wc) };

            // Discover real explorer.exe Shell_TrayWnd BEFORE creating our proxy so
            // WM_COPYDATA (including SHAppBarMessage) is NEVER dropped!
            if let Some(exp) = find_explorer_tray(HWND::default()) {
                EXPLORER_HWND.store(exp.0 as isize, Ordering::Relaxed);
            }

            let Ok(proxy) = (unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("Shell_TrayWnd"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
            }) else {
                return;
            };
            PROXY_HWND.store(proxy.0 as isize, Ordering::Release);
            if !slot.activate() {
                unsafe { let _ = DestroyWindow(proxy); }
                PROXY_HWND.store(0, Ordering::Release);
                return;
            }
            unsafe {
                let _ = SetWindowPos(
                    proxy,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }

            // Broadcast TaskbarCreated once to capture all existing tray apps
            SELF_BROADCASTING.store(true, Ordering::Relaxed);
            let _ = unsafe { PostMessageW(Some(HWND_BROADCAST), wm_tc, WPARAM(0), LPARAM(0)) };
            thread::spawn(|| {
                thread::sleep(Duration::from_millis(600));
                SELF_BROADCASTING.store(false, Ordering::Relaxed);
            });

            // Blocking Win32 message loop — 0% CPU when idle!
            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(proxy);
            }
            PROXY_HWND.store(0, Ordering::Release);
        })
        .ok();
}

/// Keep the handle published until the window is gone, even on timeout.
pub fn stop_tray_service() -> bool {
    match cancel_start(&PROXY_STATE) {
        IDLE => return true,
        ACTIVE => (),
        _ => return false,
    }
    let raw = PROXY_HWND.load(Ordering::Acquire);
    let hwnd = HWND(raw as *mut _);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = PostMessageW(
                Some(hwnd),
                windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    for _ in 0..30 {
        if PROXY_STATE.load(Ordering::Acquire) == IDLE {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    PROXY_STATE.load(Ordering::Acquire) == IDLE
}

pub fn dispatch_tray_click(icon: &TrayIconInfo, screen_pt: POINT, right_click: bool, double_click: bool) {
    let target = HWND(icon.hwnd as *mut _);
    if !unsafe { IsWindow(Some(target)) }.as_bool() || icon.callback_msg == 0 {
        return;
    }
    unsafe {
        let _ = SetCursorPos(screen_pt.x, screen_pt.y);
        // Grant foreground rights even when invoked from a WS_EX_NOACTIVATE bar/panel window:
        // AttachThreadInput to current foreground window briefly so SetForegroundWindow(target) succeeds!
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = AllowSetForegroundWindow(icon.pid);
        let fg = GetForegroundWindow();
        let cur_tid = windows::Win32::System::Threading::GetCurrentThreadId();
        let fg_tid = if !fg.is_invalid() && !IsHungAppWindow(fg).as_bool() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached = fg_tid != 0 && fg_tid != cur_tid
            && windows::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = SetForegroundWindow(target);
        if attached {
            let _ = windows::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, false);
        }

        const NIN_SELECT: u32 = WM_USER; // 0x0400
        if icon.version >= 4 {
            let xy = ((screen_pt.x as u32 & 0xFFFF) | (((screen_pt.y as u32) & 0xFFFF) << 16)) as usize;
            if right_click {
                let lp_down = ((WM_RBUTTONDOWN & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let lp_up = ((WM_RBUTTONUP & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let lp_ctx = ((WM_CONTEXTMENU & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_down));
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_up));
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_ctx));
            } else if double_click {
                let lp_dbl = ((WM_LBUTTONDBLCLK & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let lp_up = ((WM_LBUTTONUP & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_dbl));
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_up));
            } else {
                let lp_down = ((WM_LBUTTONDOWN & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let lp_up = ((WM_LBUTTONUP & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let lp_sel = ((NIN_SELECT & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize;
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_down));
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_up));
                let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(xy), LPARAM(lp_sel));
            }
        } else if right_click {
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_RBUTTONDOWN as isize));
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_RBUTTONUP as isize));
        } else if double_click {
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_LBUTTONDBLCLK as isize));
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_LBUTTONUP as isize));
        } else {
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_LBUTTONDOWN as isize));
            let _ = PostMessageW(Some(target), icon.callback_msg, WPARAM(icon.uid as usize), LPARAM(WM_LBUTTONUP as isize));
        }
    }
}

#[test]
fn late_tray_start_cannot_overlap_replacement() {
    let state = AtomicU8::new(IDLE);
    let first = ProxySlot::acquire(&state).unwrap();
    assert_eq!(cancel_start(&state), CANCELLED);
    assert!(!first.activate());
    assert!(ProxySlot::acquire(&state).is_none());
    drop(first);
    let second = ProxySlot::acquire(&state).unwrap();
    assert!(second.activate());
    assert_eq!(cancel_start(&state), ACTIVE);
    assert!(ProxySlot::acquire(&state).is_none());
    drop(second);
    assert_eq!(cancel_start(&state), IDLE);
}
