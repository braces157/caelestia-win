//! Pure Win32 proxy `Shell_TrayWnd` system tray capture (no DLL injection).
//!
//! Incorporates all Phase 0 empirical findings:
//! 1. Forward `WM_COPYDATA` STRICTLY to `explorer.exe`'s `Shell_TrayWnd` (never to another proxy).
//! 2. Immediately downscale captured HICONs to 64x64 BGRA8 and destroy GDI handles.
//! 3. On `explorer.exe` restart, prune ONLY dead HWNDs (`!IsWindow`), reclaim `HWND_TOPMOST`,
//!    and re-broadcast `TaskbarCreated` after a 1.5s settle delay.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::mem::{offset_of, size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{w, GUID};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, SetBrushOrgEx,
    SetStretchBltMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{SHAllocShared, SHFreeShared, SHLockShared, SHUnlockShared};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, DrawIconEx, FindWindowExW, FindWindowW, GetForegroundWindow,
    GetMessageW, GetShellWindow, GetWindowThreadProcessId, IsHungAppWindow, IsWindow, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SendMessageTimeoutW,
    SetCursorPos, SetForegroundWindow, SetTimer, SetWindowPos, TranslateMessage, ASFW_ANY,
    CS_HREDRAW, CS_VREDRAW, DI_NORMAL, EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW,
    EVENT_SYSTEM_FOREGROUND, HICON, HWND_BROADCAST, HWND_TOPMOST, MSG, MSGFLT_ALLOW,
    SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_USER,
    WM_WINDOWPOSCHANGED, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::event_bus::EventSender;
use caelestia_core::state::{SharedBitmap, ShellEvent, TrayIconInfo};

const SHELL_TRAY_SIGNATURE: u32 = 0x3475_3423;
const SHELL_TRAY_NOTIFY_ICON_DATA: usize = 1;
const SHELL_TRAY_GET_RECT_DATA: usize = 3;
const TRAY_GET_RECT_POS: u32 = 1;
const TRAY_GET_RECT_SIZE: u32 = 2;
/// `SHEnableServiceObject` and `SHLoadInProc` send this to the taskbar. wParam
/// is the sender's process ID and lParam a shell shared-memory block that was
/// allocated straight into the receiving process, which here is this proxy.
const TRAY_SERVICE_OBJECT: u32 = WM_USER + 0xEE;
/// Marks the header the shell writes in front of every shared block.
const SHARED_BLOCK_MAGIC: u32 = 0xBAFF_1AFF;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;

const WM_REFRESH_TRAY: u32 = WM_USER + 1;
const TIMER_WATCHDOG: usize = 1;
const WATCHDOG_INTERVAL_MS: u32 = 1500;
const ZORDER_RECOVERY_COOLDOWN: Duration = Duration::from_secs(5);
const RECONCILE_SETTLE: Duration = Duration::from_secs(3);

const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;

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

/// Wire payload `shell32!Shell_NotifyIconGetRect` sends in `WM_COPYDATA` (`dwData == 3`).
/// `dwMessage == 1` queries `(left, top)` and `dwMessage == 2` queries `(width, height)`.
#[repr(C)]
#[derive(Clone, Copy)]
struct WinNotifyIconIdentifier {
    dwMagic: u32,
    dwMessage: u32,
    cbSize: u32,
    dwPadding: u32,
    hWnd: u32,
    uID: u32,
    guidItem: GUID,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TrayKey {
    Guid(u128),
    HwndUid(usize, u32),
}

#[derive(Clone, Debug)]
struct TrayEntry {
    stale: bool,
    info: TrayIconInfo,
}

type ScreenRect = (i32, i32, i32, i32);

/// Keep the clicked icon's rect active long enough for async click callbacks
/// (`WM_*BUTTON*` / `NIN_SELECT` / `WM_CONTEXTMENU`) and paired size+pos queries,
/// without leaving closed overflow panels or stale bar positions behind permanently.
const CLICKED_RECT_TTL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClickedIconRect {
    host_id: usize,
    key: TrayKey,
    rect: ScreenRect,
    expires_at: Instant,
}

#[derive(Clone, Debug, Default)]
struct HostTrayLayout {
    icons: HashMap<TrayKey, ScreenRect>,
    anchor: Option<ScreenRect>,
}

#[derive(Default)]
struct TrayRectStore {
    hosts: BTreeMap<usize, HostTrayLayout>,
    clicked: Option<ClickedIconRect>,
}

impl TrayRectStore {
    fn set_host_layout(
        &mut self,
        host_id: usize,
        icons: HashMap<TrayKey, ScreenRect>,
        anchor: Option<ScreenRect>,
    ) {
        if icons.is_empty() && anchor.is_none() {
            self.hosts.remove(&host_id);
        } else {
            self.hosts.insert(host_id, HostTrayLayout { icons, anchor });
        }
    }

    fn remove_host(&mut self, host_id: usize) {
        self.hosts.remove(&host_id);
        if self.clicked.is_some_and(|c| c.host_id == host_id) {
            self.clicked = None;
        }
    }

    fn clear(&mut self) {
        self.hosts.clear();
        self.clicked = None;
    }

    fn clear_key(&mut self, key: TrayKey) {
        if self.clicked.is_some_and(|c| c.key == key) {
            self.clicked = None;
        }
        for host in self.hosts.values_mut() {
            host.icons.remove(&key);
        }
    }

    fn record_click(&mut self, host_id: usize, key: TrayKey, rect: ScreenRect, now: Instant) {
        self.clicked = Some(ClickedIconRect {
            host_id,
            key,
            rect,
            expires_at: now + CLICKED_RECT_TTL,
        });
    }

    fn resolve(&self, key: TrayKey, now: Instant) -> Option<ScreenRect> {
        if let Some(clicked) = self.clicked
            && clicked.key == key
            && now < clicked.expires_at
        {
            return Some(clicked.rect);
        }
        self.hosts
            .values()
            .find_map(|host| host.icons.get(&key).copied())
            .or_else(|| self.hosts.values().find_map(|host| host.anchor))
    }
}

#[derive(Default)]
struct BroadcastLimiter {
    last_broadcast: Option<Instant>,
}

impl BroadcastLimiter {
    const fn new() -> Self {
        Self { last_broadcast: None }
    }

    fn allow_at(&mut self, now: Instant, cooldown: Duration) -> bool {
        match self.last_broadcast {
            Some(prev) if now.saturating_duration_since(prev) < cooldown => false,
            _ => {
                self.last_broadcast = Some(now);
                true
            }
        }
    }

    fn mark(&mut self, now: Instant) {
        self.last_broadcast = Some(now);
    }
}

#[derive(Clone, Copy, Default)]
struct ExplorerHooks {
    pid: u32,
    fg: isize,
    obj: isize,
}

thread_local! {
    static EXPLORER_HOOKS: Cell<ExplorerHooks> = const { Cell::new(ExplorerHooks { pid: 0, fg: 0, obj: 0 }) };
    static IN_ZORDER_CHECK: Cell<bool> = const { Cell::new(false) };
}

struct BoolGuard<'a>(&'a Cell<bool>);

impl Drop for BoolGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

static TRAY_MAP: OnceLock<Mutex<HashMap<TrayKey, TrayEntry>>> = OnceLock::new();
static TRAY_RECTS: OnceLock<Mutex<TrayRectStore>> = OnceLock::new();
static TRAY_SENDER: OnceLock<EventSender> = OnceLock::new();
static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static EXPLORER_HWND: AtomicIsize = AtomicIsize::new(0);
static PROXY_HWND: AtomicIsize = AtomicIsize::new(0);
static SELF_BROADCAST_DEPTH: AtomicU32 = AtomicU32::new(0);
static TRAY_COPYDATA_COUNT: AtomicU32 = AtomicU32::new(0);
static ZORDER_LIMITER: Mutex<BroadcastLimiter> = Mutex::new(BroadcastLimiter::new());
static STALE_RECONCILE_DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);
static MARK_STALE_ON_STOP: AtomicBool = AtomicBool::new(false);
// A full event queue must not make a dropped update look like a duplicate
// on the next tray message.
static TRAY_RETRY: AtomicBool = AtomicBool::new(false);

pub fn tray_debug_counts() -> (u32, usize) {
    let n = map().lock().map(|g| g.len()).unwrap_or(0);
    (TRAY_COPYDATA_COUNT.load(Ordering::Relaxed), n)
}

fn map() -> &'static Mutex<HashMap<TrayKey, TrayEntry>> {
    TRAY_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rect_store() -> &'static Mutex<TrayRectStore> {
    TRAY_RECTS.get_or_init(|| Mutex::new(TrayRectStore::default()))
}

#[inline]
fn sign_extend_handle(raw: u32) -> isize {
    raw as i32 as isize
}

#[inline]
fn should_skip_self_pid(pid: u32, self_pid: u32) -> bool {
    pid != 0 && pid == self_pid
}

fn is_self_broadcasting() -> bool {
    SELF_BROADCAST_DEPTH.load(Ordering::Acquire) > 0
}

fn allow_zorder_broadcast(now: Instant) -> bool {
    ZORDER_LIMITER
        .lock()
        .map(|mut lim| lim.allow_at(now, ZORDER_RECOVERY_COOLDOWN))
        .unwrap_or(false)
}

fn mark_zorder_broadcast(now: Instant) {
    if let Ok(mut lim) = ZORDER_LIMITER.lock() {
        lim.mark(now);
    }
}

fn broadcast_taskbar_created(wm_tc: u32, clear_after: Duration) {
    if wm_tc == 0 {
        return;
    }
    SELF_BROADCAST_DEPTH.fetch_add(1, Ordering::AcqRel);
    let _ = unsafe { PostMessageW(Some(HWND_BROADCAST), wm_tc, WPARAM(0), LPARAM(0)) };
    let spawned = thread::Builder::new().spawn(move || {
        thread::sleep(clear_after);
        SELF_BROADCAST_DEPTH.fetch_sub(1, Ordering::AcqRel);
    });
    if spawned.is_err() {
        SELF_BROADCAST_DEPTH.fetch_sub(1, Ordering::AcqRel);
    }
}

fn sort_tray_icons(list: &mut [TrayIconInfo]) {
    list.sort_by_cached_key(|icon| (icon.tooltip.to_lowercase(), icon.uid, icon.hwnd, icon.guid));
}

fn find_existing_key(
    map: &HashMap<TrayKey, TrayEntry>,
    hwnd: usize,
    uid: u32,
    guid: Option<u128>,
) -> Option<TrayKey> {
    if let Some(g) = guid {
        let gk = TrayKey::Guid(g);
        if map.contains_key(&gk) {
            return Some(gk);
        }
        if let Some((&k, _)) = map.iter().find(|(_, e)| e.info.guid == Some(g)) {
            return Some(k);
        }
    }
    if hwnd != 0 {
        let hk = TrayKey::HwndUid(hwnd, uid);
        if map.contains_key(&hk) {
            return Some(hk);
        }
        // Only fall back to matching a GUID-keyed entry when the incoming packet has no GUID,
        // so two distinct GUID icons sharing `(hwnd, uID = 0)` never collide.
        if guid.is_none()
            && let Some((&k, _)) = map
                .iter()
                .find(|(_, e)| e.info.hwnd == hwnd && e.info.uid == uid)
        {
            return Some(k);
        }
    }
    None
}

#[cfg(test)]
fn apply_tray_packet<F>(
    map: &mut HashMap<TrayKey, TrayEntry>,
    message: u32,
    raw_nid: &[u8],
    pid: u32,
    rasterize: F,
) -> bool
where
    F: FnMut(u32) -> Option<(u32, u32, Vec<u8>)>,
{
    apply_tray_packet_with_removed(map, message, raw_nid, pid, rasterize).0
}

fn apply_tray_packet_with_removed<F>(
    map: &mut HashMap<TrayKey, TrayEntry>,
    message: u32,
    raw_nid: &[u8],
    pid: u32,
    mut rasterize: F,
) -> (bool, Option<TrayKey>)
where
    F: FnMut(u32) -> Option<(u32, u32, Vec<u8>)>,
{
    let tip_start = offset_of!(NotifyIconData32W, szTip);
    if raw_nid.len() < tip_start {
        return (false, None);
    }

    let mut nid: NotifyIconData32W = unsafe { zeroed() };
    let copy_len = raw_nid.len().min(size_of::<NotifyIconData32W>());
    unsafe {
        std::ptr::copy_nonoverlapping(raw_nid.as_ptr(), &mut nid as *mut _ as *mut u8, copy_len);
    }

    let avail = raw_nid.len();
    let tip_chars = avail
        .saturating_sub(tip_start)
        .min(size_of::<[u16; 128]>())
        / size_of::<u16>();
    let has_state = avail >= offset_of!(NotifyIconData32W, dwStateMask) + size_of::<u32>();
    let has_version = avail >= offset_of!(NotifyIconData32W, uTimeoutOrVersion) + size_of::<u32>();
    let has_guid = avail >= offset_of!(NotifyIconData32W, guidItem) + size_of::<GUID>();

    let guid = if has_guid && (nid.uFlags & NIF_GUID) != 0 {
        let g = nid.guidItem.to_u128();
        (g != 0).then_some(g)
    } else {
        None
    };

    let hwnd = sign_extend_handle(nid.hWnd) as usize;
    let uid = nid.uID;
    let existing_key = find_existing_key(map, hwnd, uid, guid);

    match message {
        NIM_ADD | NIM_MODIFY => {
            let key = match existing_key {
                Some(k) => k,
                None if hwnd != 0 => guid.map(TrayKey::Guid).unwrap_or(TrayKey::HwndUid(hwnd, uid)),
                None => return (false, None),
            };
            let mut changed = false;
            let entry = map.entry(key).or_insert_with(|| {
                changed = true;
                TrayEntry {
                    stale: false,
                    info: TrayIconInfo {
                        hwnd,
                        uid,
                        guid,
                        pid,
                        callback_msg: 0,
                        version: 0,
                        tooltip: String::new(),
                        hidden: false,
                        icon_bgra: None,
                    },
                }
            });
            entry.stale = false;
            if let Some(g) = guid && entry.info.guid != Some(g) {
                entry.info.guid = Some(g);
                changed = true;
            }
            let replaces_owner = message == NIM_ADD && hwnd != 0 && entry.info.hwnd != hwnd;
            if hwnd != 0 {
                if entry.info.hwnd != hwnd {
                    entry.info.hwnd = hwnd;
                    changed = true;
                }
                if entry.info.uid != uid {
                    entry.info.uid = uid;
                    changed = true;
                }
            }
            if replaces_owner {
                entry.info.pid = pid;
                entry.info.callback_msg = 0;
                entry.info.hidden = false;
                entry.info.version = 0;
                changed = true;
            }
            if entry.info.pid == 0 && pid != 0 {
                entry.info.pid = pid;
                changed = true;
            }
            if (nid.uFlags & NIF_MESSAGE) != 0 {
                changed |= entry.info.callback_msg != nid.uCallbackMessage;
                entry.info.callback_msg = nid.uCallbackMessage;
            }
            if (nid.uFlags & NIF_ICON) != 0
                && nid.hIcon != 0
                && let Some(bmp) = rasterize(nid.hIcon)
            {
                changed |= update_icon_pixels(&mut entry.info, bmp);
            }
            if (nid.uFlags & NIF_TIP) != 0 && tip_chars > 0 {
                let tip_slice = &nid.szTip[..tip_chars];
                let end = tip_slice.iter().position(|&c| c == 0).unwrap_or(tip_slice.len());
                let tip = String::from_utf16_lossy(&tip_slice[..end]);
                changed |= entry.info.tooltip != tip;
                entry.info.tooltip = tip;
            }
            if has_state && (nid.uFlags & NIF_STATE) != 0 && (nid.dwStateMask & 1) != 0 {
                let hidden = (nid.dwState & 1) != 0;
                changed |= entry.info.hidden != hidden;
                entry.info.hidden = hidden;
            }
            (changed, None)
        }
        NIM_DELETE => match existing_key {
            Some(k) if map.remove(&k).is_some() => (true, Some(k)),
            _ => (false, None),
        },
        NIM_SETVERSION if has_version => {
            if let Some(k) = existing_key
                && let Some(entry) = map.get_mut(&k)
            {
                let changed = entry.info.version != nid.uTimeoutOrVersion;
                entry.info.version = nid.uTimeoutOrVersion;
                (changed, None)
            } else {
                (false, None)
            }
        }
        _ => (false, None),
    }
}

fn pack_point_lresult(x: i32, y: i32) -> LRESULT {
    let lo = (x.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as u32;
    let hi = (y.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as u32;
    LRESULT(((hi << 16) | lo) as i32 as isize)
}

fn parse_tray_rect_query(
    entries: &HashMap<TrayKey, TrayEntry>,
    raw: &[u8],
) -> Option<(u32, TrayKey)> {
    if raw.len() < size_of::<WinNotifyIconIdentifier>() {
        return None;
    }
    let req = unsafe { std::ptr::read_unaligned(raw.as_ptr() as *const WinNotifyIconIdentifier) };
    if req.dwMagic != SHELL_TRAY_SIGNATURE
        || !matches!(req.dwMessage, TRAY_GET_RECT_POS | TRAY_GET_RECT_SIZE)
    {
        return None;
    }
    let hwnd = sign_extend_handle(req.hWnd) as usize;
    let guid_u128 = req.guidItem.to_u128();
    let guid = (guid_u128 != 0).then_some(guid_u128);
    let key = find_existing_key(entries, hwnd, req.uID, guid)?;
    Some((req.dwMessage, key))
}

fn resolve_tray_rect_response(
    rects: &TrayRectStore,
    dw_message: u32,
    key: TrayKey,
    now: Instant,
) -> Option<LRESULT> {
    let (l, t, r, b) = rects.resolve(key, now)?;
    match dw_message {
        TRAY_GET_RECT_POS => Some(pack_point_lresult(l, t)),
        TRAY_GET_RECT_SIZE => Some(pack_point_lresult((r - l).max(1), (b - t).max(1))),
        _ => None,
    }
}

#[cfg(test)]
fn resolve_tray_rect_query(
    entries: &HashMap<TrayKey, TrayEntry>,
    rects: &TrayRectStore,
    raw: &[u8],
    now: Instant,
) -> Option<LRESULT> {
    let (dw_message, key) = parse_tray_rect_query(entries, raw)?;
    resolve_tray_rect_response(rects, dw_message, key, now)
}

fn resolve_host_tray_rects(
    entries: &HashMap<TrayKey, TrayEntry>,
    rects: &[(usize, u32, Option<u128>, ScreenRect)],
) -> HashMap<TrayKey, ScreenRect> {
    let mut out = HashMap::with_capacity(rects.len());
    for &(hwnd, uid, guid, rect) in rects {
        if let Some(key) = find_existing_key(entries, hwnd, uid, guid) {
            out.insert(key, rect);
        }
    }
    out
}

/// Records the live screen-space rects of tray icons rendered on one monitor host's bar so
/// `Shell_NotifyIconGetRect` queries from apps like `tray-icon` (Discord, Tauri, etc.) succeed.
/// Icons omitted from `rects` are invalidated for `host_id` while preserving other active hosts.
pub fn update_tray_icon_rects(
    host_id: usize,
    rects: &[(usize, u32, Option<u128>, ScreenRect)],
    fallback_anchor: Option<ScreenRect>,
) {
    let Ok(resolved) = map().lock().map(|g| resolve_host_tray_rects(&g, rects)) else {
        return;
    };
    if let Ok(mut store) = rect_store().lock() {
        store.set_host_layout(host_id, resolved, fallback_anchor);
    }
}

pub fn remove_tray_host_rects(host_id: usize) {
    if let Ok(mut store) = rect_store().lock() {
        store.remove_host(host_id);
    }
}

pub fn clear_tray_host_rects() {
    if let Ok(mut store) = rect_store().lock() {
        store.clear();
    }
}

fn record_clicked_icon_rect(host_id: usize, icon: &TrayIconInfo, rect: ScreenRect, now: Instant) {
    let key = map()
        .lock()
        .ok()
        .and_then(|g| find_existing_key(&g, icon.hwnd, icon.uid, icon.guid));
    if let Some(key) = key
        && let Ok(mut store) = rect_store().lock()
    {
        store.record_click(host_id, key, rect, now);
    }
}

fn unhook_explorer_events() {
    EXPLORER_HOOKS.with(|cell| {
        let prev = cell.replace(ExplorerHooks::default());
        unsafe {
            if prev.fg != 0 {
                let _ = UnhookWinEvent(HWINEVENTHOOK(prev.fg as *mut _));
            }
            if prev.obj != 0 {
                let _ = UnhookWinEvent(HWINEVENTHOOK(prev.obj as *mut _));
            }
        }
    });
}

fn sync_explorer_hooks(proxy: HWND) {
    let exp_pid = explorer_window(proxy)
        .map(|exp| {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(exp, Some(&mut pid));
            }
            pid
        })
        .unwrap_or(0);

    let current_pid = EXPLORER_HOOKS.with(|cell| cell.get().pid);
    if exp_pid == current_pid {
        return;
    }

    unhook_explorer_events();
    if exp_pid == 0 {
        return;
    }

    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let fg = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            exp_pid,
            0,
            flags,
        )
    };
    let obj = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_REORDER,
            None,
            Some(win_event_proc),
            exp_pid,
            0,
            flags,
        )
    };
    EXPLORER_HOOKS.with(|cell| {
        cell.set(ExplorerHooks {
            pid: exp_pid,
            fg: fg.0 as isize,
            obj: obj.0 as isize,
        });
    });
}

fn reclaim_zorder_and_maybe_broadcast(proxy: HWND, wm_tc: u32, allow_broadcast: bool) {
    if PROXY_STATE.load(Ordering::Acquire) != ACTIVE {
        return;
    }
    if !unsafe { IsWindow(Some(proxy)) }.as_bool() {
        return;
    }
    let entered = IN_ZORDER_CHECK.with(|flag| {
        if flag.get() {
            false
        } else {
            flag.set(true);
            true
        }
    });
    if !entered {
        return;
    }
    IN_ZORDER_CHECK.with(|flag| {
        let _guard = BoolGuard(flag);
        let Some(top_hwnd) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }).ok() else {
            return;
        };
        if top_hwnd == proxy {
            return;
        }
        // Explorer (or another Shell_TrayWnd) moved above our proxy.
        sync_explorer_hooks(proxy);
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
        // Only re-broadcast on watchdog recovery (not instantaneous WinEvent reclaims)
        // and only if reclaiming topmost actually succeeded, avoiding taskbar flicker/loops.
        if allow_broadcast {
            let verified_top = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok();
            if verified_top == Some(proxy) && wm_tc != 0 && allow_zorder_broadcast(Instant::now()) {
                broadcast_taskbar_created(wm_tc, Duration::from_millis(600));
            }
        }
    });
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if !matches!(event, EVENT_OBJECT_REORDER | EVENT_OBJECT_SHOW | EVENT_SYSTEM_FOREGROUND) {
        return;
    }
    let proxy = HWND(PROXY_HWND.load(Ordering::Acquire) as *mut _);
    if proxy.is_invalid() {
        return;
    }
    let wm_tc = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    reclaim_zorder_and_maybe_broadcast(proxy, wm_tc, false);
}

fn is_explorer_process(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        if !ok {
            return false;
        }
        const SUFFIX: &[u8] = b"\\explorer.exe";
        let path = &buf[..len as usize];
        path.len() >= SUFFIX.len()
            && path[path.len() - SUFFIX.len()..]
                .iter()
                .zip(SUFFIX)
                .all(|(&a, &b)| a < 128 && (a as u8).to_ascii_lowercase() == b)
    }
}

pub(crate) fn find_explorer_tray(exclude: HWND) -> Option<HWND> {
    unsafe {
        let mut shell_pid = 0u32;
        let shell_hwnd = GetShellWindow();
        if !shell_hwnd.is_invalid() {
            GetWindowThreadProcessId(shell_hwnd, Some(&mut shell_pid));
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
                    if shell_pid != 0 {
                        if pid == shell_pid {
                            return Some(h);
                        }
                    } else if is_explorer_process(pid) {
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

fn rasterize_tray_icon(hicon_raw: u32) -> Option<(u32, u32, Vec<u8>)> {
    rasterize_icon::<64>(HICON(sign_extend_handle(hicon_raw) as *mut _))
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
            let any_alpha = buf.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
            if !any_alpha {
                // Recover exact mask alpha by drawing the same HICON onto a white background.
                std::ptr::write_bytes(bits as *mut u8, 0xFF, buf.len());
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
                    let white = std::slice::from_raw_parts(bits as *const u8, buf.len());
                    for (b_px, w_px) in buf.as_chunks_mut::<4>().0.iter_mut().zip(white.as_chunks::<4>().0) {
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
                for px in buf.as_chunks_mut::<4>().0 {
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
        hwnd: 1, uid: 2, guid: None, pid: 3, callback_msg: 0, version: 0,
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

fn prune_stale_entries_if_due(
    map: &mut HashMap<TrayKey, TrayEntry>,
    deadline: &mut Option<Instant>,
    now: Instant,
) -> bool {
    let Some(due) = *deadline else {
        return false;
    };
    if now < due {
        return false;
    }
    *deadline = None;
    let before = map.len();
    map.retain(|_, entry| !entry.stale);
    map.len() != before
}

fn mark_entries_stale(
    entries: &mut HashMap<TrayKey, TrayEntry>,
    deadline: &mut Option<Instant>,
) {
    for entry in entries.values_mut() {
        entry.stale = true;
    }
    *deadline = None;
}

fn finalize_stale_on_proxy_stop(
    mark_on_stop: &AtomicBool,
    entries: &Mutex<HashMap<TrayKey, TrayEntry>>,
    deadline: &Mutex<Option<Instant>>,
) {
    if mark_on_stop.swap(false, Ordering::AcqRel) {
        if let Ok(mut g) = entries.lock()
            && let Ok(mut dl) = deadline.lock()
        {
            mark_entries_stale(&mut g, &mut dl);
        }
    }
}

/// Marks all cached tray icons stale after stopping the proxy for an explicit bar
/// hide so icons removed by apps while hidden are pruned after the `TaskbarCreated`
/// replay settles upon showing the bar again. Also arms `MARK_STALE_ON_STOP` so if
/// the stopping proxy is still draining a concurrent `WM_COPYDATA`, every entry is
/// re-marked stale once its window is destroyed and before any replacement starts.
pub fn mark_cached_icons_stale() {
    MARK_STALE_ON_STOP.store(true, Ordering::Release);
    if let Ok(mut g) = map().lock()
        && let Ok(mut dl) = STALE_RECONCILE_DEADLINE.lock()
    {
        mark_entries_stale(&mut g, &mut dl);
    }
}

fn arm_stale_reconcile_if_needed(now: Instant) {
    let any_stale = map()
        .lock()
        .map(|g| g.values().any(|e| e.stale))
        .unwrap_or(false);
    if any_stale && let Ok(mut dl) = STALE_RECONCILE_DEADLINE.lock() {
        *dl = Some(now + RECONCILE_SETTLE);
    }
}

fn publish_snapshot(changed: bool) {
    if let (Ok(mut g), Some(tx)) = (map().lock(), TRAY_SENDER.get()) {
        // Prune dead HWNDs (e.g. crashed apps or old explorer.exe instances)
        let previous_len = g.len();
        g.retain(|_, entry| {
            entry.info.hwnd != 0
                && unsafe { IsWindow(Some(HWND(entry.info.hwnd as *mut _))) }.as_bool()
        });
        let stale_pruned = STALE_RECONCILE_DEADLINE
            .lock()
            .map(|mut dl| prune_stale_entries_if_due(&mut g, &mut dl, Instant::now()))
            .unwrap_or(false);
        if !changed && !stale_pruned && g.len() == previous_len && !TRAY_RETRY.load(Ordering::Relaxed) {
            return;
        }
        let mut list: Vec<TrayIconInfo> = g
            .values()
            .map(|e| &e.info)
            .filter(|i| !i.hidden && i.icon_bgra.is_some())
            .cloned()
            .collect();
        sort_tray_icons(&mut list);
        TRAY_RETRY.store(!tx.try_send(ShellEvent::TrayUpdated(list)), Ordering::Relaxed);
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
        if !is_self_broadcasting() {
            // Explorer restarted! Re-discover Explorer, reclaim top Z-order, preserve living icons!
            if let Some(exp) = find_explorer_tray(hwnd) {
                EXPLORER_HWND.store(exp.0 as isize, Ordering::Relaxed);
            }
            sync_explorer_hooks(hwnd);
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
                let p = HWND(PROXY_HWND.load(Ordering::Acquire) as *mut _);
                if unsafe { IsWindow(Some(p)) }.as_bool() {
                    if let Some(exp) = find_explorer_tray(p) {
                        EXPLORER_HWND.store(exp.0 as isize, Ordering::Relaxed);
                    }
                    unsafe {
                        let _ = SetWindowPos(
                            p,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    mark_zorder_broadcast(Instant::now());
                    broadcast_taskbar_created(wm_tc, Duration::from_millis(300));
                }
            });
        }
        return LRESULT(0);
    }

    if msg == WM_REFRESH_TRAY {
        sync_explorer_hooks(hwnd);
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
        publish_snapshot(false);
        if wm_tc != 0 {
            mark_zorder_broadcast(Instant::now());
            broadcast_taskbar_created(wm_tc, Duration::from_millis(600));
        }
        return LRESULT(0);
    }

    if msg == WM_TIMER && wparam.0 == TIMER_WATCHDOG {
        sync_explorer_hooks(hwnd);
        reclaim_zorder_and_maybe_broadcast(hwnd, wm_tc, true);
        publish_snapshot(false);
        return LRESULT(0);
    }

    if msg == WM_WINDOWPOSCHANGED {
        reclaim_zorder_and_maybe_broadcast(hwnd, wm_tc, false);
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if msg == WM_CLOSE {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_WATCHDOG);
        }
        unhook_explorer_events();
        unsafe {
            let _ = DestroyWindow(hwnd);
            PostQuitMessage(0);
        }
        return LRESULT(0);
    }

    if msg == WM_COPYDATA {
        TRAY_COPYDATA_COUNT.fetch_add(1, Ordering::Relaxed);
        if lparam.0 == 0 {
            return LRESULT(0);
        }
        let cds = unsafe { std::ptr::read_unaligned(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData == SHELL_TRAY_GET_RECT_DATA && !cds.lpData.is_null() {
            let raw = unsafe {
                std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
            };
            let parsed = map().lock().ok().and_then(|g| parse_tray_rect_query(&g, raw));
            if let Some((dw_message, key)) = parsed
                && let Ok(rects) = rect_store().lock()
                && let Some(res) = resolve_tray_rect_response(&rects, dw_message, key, Instant::now())
            {
                return res;
            }
        }
        if cds.dwData == SHELL_TRAY_NOTIFY_ICON_DATA
            && !cds.lpData.is_null()
            && cds.cbData as usize >= size_of::<ShellTrayDataHeader>() + offset_of!(NotifyIconData32W, szTip)
        {
            let hdr = unsafe { std::ptr::read_unaligned(cds.lpData as *const ShellTrayDataHeader) };
            if hdr.dwSignature == SHELL_TRAY_SIGNATURE {
                let avail = cds.cbData as usize - size_of::<ShellTrayDataHeader>();
                let raw_nid = unsafe {
                    std::slice::from_raw_parts(
                        (cds.lpData as *const u8).add(size_of::<ShellTrayDataHeader>()),
                        avail,
                    )
                };
                let hwnd_raw = unsafe {
                    std::ptr::read_unaligned(
                        raw_nid.as_ptr().add(offset_of!(NotifyIconData32W, hWnd)) as *const u32,
                    )
                };
                let icon_hwnd = HWND(sign_extend_handle(hwnd_raw) as *mut _);
                let mut pid = 0u32;
                if !icon_hwnd.is_invalid() {
                    unsafe {
                        GetWindowThreadProcessId(icon_hwnd, Some(&mut pid));
                    }
                }
                // Skip Caelestia's own tray icon in TRAY_MAP, but still forward to Explorer below.
                if !should_skip_self_pid(pid, std::process::id()) {
                    let mut changed = false;
                    let mut removed_key = None;
                    if let Ok(mut g) = map().lock() {
                        (changed, removed_key) = apply_tray_packet_with_removed(
                            &mut g,
                            hdr.dwMessage,
                            raw_nid,
                            pid,
                            rasterize_tray_icon,
                        );
                    }
                    if let Some(key) = removed_key
                        && let Ok(mut rects) = rect_store().lock()
                    {
                        rects.clear_key(key);
                    }
                    if changed
                        || matches!(hdr.dwMessage, NIM_ADD | NIM_MODIFY)
                        || TRAY_RETRY.load(Ordering::Relaxed)
                    {
                        publish_snapshot(changed);
                    }
                }
            }
        }

        // Forward STRICTLY to Explorer's Shell_TrayWnd (never to another proxy!)
        let mut forward_res = 1usize;
        if let Some(exp_hwnd) = explorer_window(hwnd) {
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
        return LRESULT(forward_res as isize);
    }

    if msg == TRAY_SERVICE_OBJECT {
        return forward_service_object(explorer_window(hwnd), wparam, lparam);
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Explorer's own tray window, looked up again after Explorer restarts.
fn explorer_window(proxy: HWND) -> Option<HWND> {
    let mut raw = EXPLORER_HWND.load(Ordering::Relaxed);
    if raw == 0 || !unsafe { IsWindow(Some(HWND(raw as *mut _))) }.as_bool() {
        let found = find_explorer_tray(proxy)?;
        raw = found.0 as isize;
        EXPLORER_HWND.store(raw, Ordering::Relaxed);
    }
    Some(HWND(raw as *mut _))
}

/// Move a block addressed to the proxy into Explorer and pass the request on.
/// Ignoring it leaves one section handle open in this process for every request,
/// and Explorer never runs the request.
fn forward_service_object(explorer: Option<HWND>, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let block = HANDLE(lparam.0 as *mut c_void);
    let data = unsafe { SHLockShared(block, wparam.0 as u32) };
    if data.is_null() {
        return LRESULT(0);
    }
    // [size][magic][source pid][destination pid] come before the data.
    let header = unsafe { (data as *const u32).sub(4) };
    let (size, magic) = unsafe { (header.read_unaligned(), header.add(1).read_unaligned()) };
    let mut result = 0usize;
    if magic == SHARED_BLOCK_MAGIC && size <= 4096 && let Some(explorer) = explorer {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(explorer, Some(&mut pid)) };
        if pid != 0 {
            let copy = unsafe { SHAllocShared(Some(data), size, pid) };
            if !copy.is_invalid() {
                // Explorer frees its copy, just as it would for the sender.
                unsafe {
                    SendMessageTimeoutW(explorer, TRAY_SERVICE_OBJECT, wparam, LPARAM(copy.0 as isize),
                        SMTO_ABORTIFHUNG, 200, Some(&mut result));
                }
            }
        }
    }
    unsafe {
        let _ = SHUnlockShared(data);
        // Only close handles that really are shared blocks.
        if magic == SHARED_BLOCK_MAGIC {
            let _ = SHFreeShared(block, std::process::id());
        }
    }
    LRESULT(result as isize)
}

#[test]
fn service_object_requests_are_re_addressed_to_explorer() {
    use windows::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;
    static RECEIVED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    unsafe extern "system" fn explorer(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == TRAY_SERVICE_OBJECT {
            let block = HANDLE(lparam.0 as *mut c_void);
            unsafe {
                let data = SHLockShared(block, wparam.0 as u32) as *const u32;
                RECEIVED.lock().unwrap().extend_from_slice(std::slice::from_raw_parts(data, 5));
                let _ = SHUnlockShared(data.cast());
                let _ = SHFreeShared(block, wparam.0 as u32);
            }
            return LRESULT(1);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
    let target = unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(explorer),
            lpszClassName: w!("CaelestiaTestExplorer"),
            ..Default::default()
        });
        CreateWindowExW(Default::default(), w!("CaelestiaTestExplorer"), w!(""), WS_POPUP,
            0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap()
    };
    // Cloud Cache Invalidator's class ID and the command Explorer receives with it.
    let request: [u32; 5] = [0x5784_80AA, 0x4343_1B1C, 0xC062_BDAA, 0xB5DC_73A2, 3];
    let pid = std::process::id();
    let block = unsafe { SHAllocShared(Some(request.as_ptr().cast()), 20, pid) };
    let result = forward_service_object(Some(target), WPARAM(pid as usize), LPARAM(block.0 as isize));
    assert_eq!(result.0, 1);
    assert_eq!(*RECEIVED.lock().unwrap(), request);
    unsafe { let _ = DestroyWindow(target); }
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
        if std::ptr::eq(self.0, &PROXY_STATE) {
            // Re-mark entries stale after DestroyWindow and before IDLE/replacement start
            // so a concurrent WM_COPYDATA during proxy teardown cannot clear a stale mark.
            finalize_stale_on_proxy_stop(&MARK_STALE_ON_STOP, map(), &STALE_RECONCILE_DEADLINE);
        }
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
    // Any stale marking from an already-idle hide has already been applied to TRAY_MAP;
    // clear the flag so a later non-hide stop (e.g. ensure_appbars) does not inherit it.
    MARK_STALE_ON_STOP.store(false, Ordering::Release);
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
                let _ = ChangeWindowMessageFilterEx(proxy, WM_COPYDATA, MSGFLT_ALLOW, None);
                if wm_tc != 0 {
                    let _ = ChangeWindowMessageFilterEx(proxy, wm_tc, MSGFLT_ALLOW, None);
                }
                let _ = SetWindowPos(
                    proxy,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = SetTimer(Some(proxy), TIMER_WATCHDOG, WATCHDOG_INTERVAL_MS, None);
            }
            sync_explorer_hooks(proxy);
            // Immediately prune any icons whose windows died while the proxy was stopped.
            publish_snapshot(true);

            // Broadcast TaskbarCreated once to capture all existing tray apps
            let now = Instant::now();
            arm_stale_reconcile_if_needed(now);
            mark_zorder_broadcast(now);
            broadcast_taskbar_created(wm_tc, Duration::from_millis(600));

            // Blocking Win32 message loop — 0% CPU when idle!
            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = KillTimer(Some(proxy), TIMER_WATCHDOG);
            }
            unhook_explorer_events();
            unsafe {
                let _ = DestroyWindow(proxy);
            }
            PROXY_HWND.store(0, Ordering::Release);
        })
        .ok();
}

pub fn is_tray_service_active() -> bool {
    matches!(PROXY_STATE.load(Ordering::Acquire), STARTING | ACTIVE)
}

/// Drops any queued tray-proxy restart sender (used when hiding/exiting the bar so a
/// previously cancelled startup worker cannot spawn a replacement while the bar is off).
pub fn cancel_pending_tray_start() {
    if let Ok(mut pending) = PENDING_TRAY_SENDER.lock() {
        pending.take();
    }
}

pub fn refresh_tray_icons() {
    if PROXY_STATE.load(Ordering::Acquire) != ACTIVE {
        return;
    }
    let raw = PROXY_HWND.load(Ordering::Acquire);
    let hwnd = HWND(raw as *mut _);
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = PostMessageW(Some(hwnd), WM_REFRESH_TRAY, WPARAM(0), LPARAM(0));
        }
    }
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
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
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

pub fn dispatch_tray_click(
    host_id: usize,
    icon: &TrayIconInfo,
    screen_pt: POINT,
    icon_rect: ScreenRect,
    right_click: bool,
    double_click: bool,
) {
    let target = HWND(icon.hwnd as *mut _);
    if !unsafe { IsWindow(Some(target)) }.as_bool() || icon.callback_msg == 0 {
        return;
    }
    record_clicked_icon_rect(host_id, icon, icon_rect, Instant::now());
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
        let msgs: &[u32] = if right_click {
            if icon.version >= 4 {
                &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]
            } else {
                &[WM_RBUTTONDOWN, WM_RBUTTONUP]
            }
        } else if double_click {
            &[WM_LBUTTONDBLCLK, WM_LBUTTONUP]
        } else if icon.version >= 4 {
            &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]
        } else {
            &[WM_LBUTTONDOWN, WM_LBUTTONUP]
        };
        let xy = ((screen_pt.x as u32 & 0xFFFF) | (((screen_pt.y as u32) & 0xFFFF) << 16)) as usize;
        for &m in msgs {
            let (wp, lp) = if icon.version >= 4 {
                (WPARAM(xy), LPARAM(((m & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as isize))
            } else {
                (WPARAM(icon.uid as usize), LPARAM(m as isize))
            };
            let _ = PostMessageW(Some(target), icon.callback_msg, wp, lp);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn nid_bytes(nid: &NotifyIconData32W, len: usize) -> Vec<u8> {
        let full = unsafe {
            std::slice::from_raw_parts(
                nid as *const NotifyIconData32W as *const u8,
                size_of::<NotifyIconData32W>(),
            )
        };
        full[..len.min(full.len())].to_vec()
    }

    fn set_tip(nid: &mut NotifyIconData32W, tip: &str) {
        nid.szTip.fill(0);
        for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
    }

    #[test]
    fn nif_guid_add_modify_delete_and_shared_hwnd_uid() {
        let mut g = HashMap::new();
        let g1 = GUID::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        let g2 = GUID::from_u128(0xAAAA_BBBB_CCCC_DDDD_EEEE_FFFF_0000_1111);

        let mut n1: NotifyIconData32W = unsafe { zeroed() };
        n1.cbSize = size_of::<NotifyIconData32W>() as u32;
        n1.hWnd = 0x1001;
        n1.uID = 0;
        n1.uFlags = NIF_TIP | NIF_GUID | NIF_MESSAGE;
        n1.uCallbackMessage = 0x8001;
        n1.guidItem = g1;
        set_tip(&mut n1, "First");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&n1, size_of::<NotifyIconData32W>()), 42, |_| None));

        let mut n2 = n1;
        n2.guidItem = g2;
        n2.uCallbackMessage = 0x8002;
        set_tip(&mut n2, "Second");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&n2, size_of::<NotifyIconData32W>()), 42, |_| None));
        assert_eq!(g.len(), 2);

        // Modify by GUID alone (hWnd = 0, uID = 0) preserves hwnd and updates tooltip.
        let mut mod_n1: NotifyIconData32W = unsafe { zeroed() };
        mod_n1.uFlags = NIF_TIP | NIF_GUID;
        mod_n1.guidItem = g1;
        set_tip(&mut mod_n1, "First Updated");
        assert!(apply_tray_packet(
            &mut g,
            NIM_MODIFY,
            &nid_bytes(&mod_n1, size_of::<NotifyIconData32W>()),
            0,
            |_| None
        ));
        let e1 = g.get(&TrayKey::Guid(g1.to_u128())).unwrap();
        assert_eq!(e1.info.hwnd, 0x1001);
        assert_eq!(e1.info.tooltip, "First Updated");
        assert_eq!(g.get(&TrayKey::Guid(g2.to_u128())).unwrap().info.tooltip, "Second");

        // Unknown GUID with hWnd = 0 on NIM_MODIFY must not insert a ghost entry.
        let mut ghost: NotifyIconData32W = unsafe { zeroed() };
        ghost.uFlags = NIF_TIP | NIF_GUID;
        ghost.guidItem = GUID::from_u128(0x9999);
        set_tip(&mut ghost, "Ghost");
        assert!(!apply_tray_packet(
            &mut g,
            NIM_MODIFY,
            &nid_bytes(&ghost, size_of::<NotifyIconData32W>()),
            0,
            |_| None
        ));
        assert_eq!(g.len(), 2);

        // Delete by GUID alone leaves sibling sharing (hwnd, uID = 0) intact.
        let mut del_n1: NotifyIconData32W = unsafe { zeroed() };
        del_n1.uFlags = NIF_GUID;
        del_n1.guidItem = g1;
        assert!(apply_tray_packet(
            &mut g,
            NIM_DELETE,
            &nid_bytes(&del_n1, size_of::<NotifyIconData32W>()),
            0,
            |_| None
        ));
        assert_eq!(g.len(), 1);
        assert!(g.contains_key(&TrayKey::Guid(g2.to_u128())));
    }

    #[test]
    fn non_guid_and_guid_interop_and_sign_extension() {
        let mut g = HashMap::new();
        let guid = GUID::from_u128(0xDEAD_BEEF_1234_5678_9ABC_DEF0_1122_3344);

        // Legacy add without GUID with high-bit 32-bit wire handle.
        let mut add: NotifyIconData32W = unsafe { zeroed() };
        add.hWnd = 0xFFFF_0010;
        add.uID = 7;
        add.uFlags = NIF_TIP;
        set_tip(&mut add, "Legacy");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&add, 152), 99, |_| None));
        let expected_hwnd = (0xFFFF_0010u32 as i32 as isize) as usize;
        assert_eq!(expected_hwnd, 0xFFFF_FFFF_FFFF_0010usize);
        assert_eq!(g.get(&TrayKey::HwndUid(expected_hwnd, 7)).unwrap().info.tooltip, "Legacy");

        // Update same icon with NIF_GUID attaches GUID.
        let mut upd = add;
        upd.uFlags = NIF_TIP | NIF_GUID;
        upd.guidItem = guid;
        set_tip(&mut upd, "Upgraded");
        assert!(apply_tray_packet(
            &mut g,
            NIM_MODIFY,
            &nid_bytes(&upd, size_of::<NotifyIconData32W>()),
            99,
            |_| None
        ));
        assert_eq!(g.len(), 1);
        let entry = g.get(&TrayKey::HwndUid(expected_hwnd, 7)).unwrap();
        assert_eq!(entry.info.guid, Some(guid.to_u128()));
        assert_eq!(entry.info.tooltip, "Upgraded");

        // Subsequent delete by GUID alone removes it.
        let mut del: NotifyIconData32W = unsafe { zeroed() };
        del.uFlags = NIF_GUID;
        del.guidItem = guid;
        assert!(apply_tray_packet(
            &mut g,
            NIM_DELETE,
            &nid_bytes(&del, size_of::<NotifyIconData32W>()),
            0,
            |_| None
        ));
        assert!(g.is_empty());
    }

    #[test]
    fn short_legacy_payloads_bounds_check_tail_fields() {
        let mut g = HashMap::new();
        // Too short (< 24 bytes) is rejected cleanly.
        assert!(!apply_tray_packet(&mut g, NIM_ADD, &[0u8; 20], 10, |_| None));
        assert!(g.is_empty());

        // V1-sized payload (152 bytes = 24-byte header + 64 UTF-16 szTip chars):
        // tail flags (NIF_STATE | NIF_GUID) must be ignored safely.
        let mut nid: NotifyIconData32W = unsafe { zeroed() };
        nid.hWnd = 0x2002;
        nid.uID = 3;
        nid.uFlags = NIF_TIP | NIF_STATE | NIF_GUID;
        nid.dwState = 1;
        nid.dwStateMask = 1;
        nid.guidItem = GUID::from_u128(0xABCD);
        nid.uTimeoutOrVersion = 4;
        set_tip(&mut nid, "OldApp");
        let short = nid_bytes(&nid, offset_of!(NotifyIconData32W, szTip) + 64 * 2);
        assert!(apply_tray_packet(&mut g, NIM_ADD, &short, 10, |_| None));
        let entry = g.get(&TrayKey::HwndUid(0x2002, 3)).expect("stored under HwndUid");
        assert_eq!(entry.info.guid, None);
        assert!(!entry.info.hidden);
        assert_eq!(entry.info.tooltip, "OldApp");

        // NIM_SETVERSION with payload shorter than uTimeoutOrVersion end is ignored.
        let short_ver = nid_bytes(&nid, offset_of!(NotifyIconData32W, uTimeoutOrVersion));
        assert!(!apply_tray_packet(&mut g, NIM_SETVERSION, &short_ver, 10, |_| None));
        assert_eq!(g.get(&TrayKey::HwndUid(0x2002, 3)).unwrap().info.version, 0);

        // Full NIM_SETVERSION updates version.
        let full_ver = nid_bytes(&nid, offset_of!(NotifyIconData32W, uTimeoutOrVersion) + 4);
        assert!(apply_tray_packet(&mut g, NIM_SETVERSION, &full_ver, 10, |_| None));
        assert_eq!(g.get(&TrayKey::HwndUid(0x2002, 3)).unwrap().info.version, 4);
    }

    #[test]
    fn self_pid_filter_skips_own_process_only() {
        assert!(should_skip_self_pid(1234, 1234));
        assert!(!should_skip_self_pid(5678, 1234));
        assert!(!should_skip_self_pid(0, 1234));
    }

    #[test]
    fn broadcast_limiter_enforces_cooldown() {
        let mut lim = BroadcastLimiter::new();
        let t0 = Instant::now();
        let cd = Duration::from_secs(5);
        assert!(lim.allow_at(t0, cd));
        assert!(!lim.allow_at(t0 + Duration::from_millis(4999), cd));
        assert!(lim.allow_at(t0 + Duration::from_secs(5), cd));
    }

    #[test]
    fn sort_tray_icons_is_deterministic_across_ties() {
        let mk = |tooltip: &str, uid: u32, hwnd: usize| TrayIconInfo {
            hwnd,
            uid,
            guid: None,
            pid: 1,
            callback_msg: 0,
            version: 0,
            tooltip: tooltip.into(),
            hidden: false,
            icon_bgra: None,
        };
        let mut list = vec![
            mk("beta", 1, 20),
            mk("", 0, 50),
            mk("", 0, 10),
            mk("Alpha", 2, 5),
            mk("alpha", 1, 99),
        ];
        sort_tray_icons(&mut list);
        let order: Vec<(&str, u32, usize)> =
            list.iter().map(|i| (i.tooltip.as_str(), i.uid, i.hwnd)).collect();
        assert_eq!(
            order,
            vec![
                ("", 0, 10),
                ("", 0, 50),
                ("alpha", 1, 99),
                ("Alpha", 2, 5),
                ("beta", 1, 20),
            ]
        );
    }

    #[test]
    fn guid_replacement_with_new_hwnd_resets_hidden_and_version_before_packet_flags() {
        let mut g = HashMap::new();
        let guid = GUID::from_u128(0xCAFE_BABE_0001_0002_0003_0004_0005_0006);

        let mut old_add: NotifyIconData32W = unsafe { zeroed() };
        old_add.hWnd = 0x1000;
        old_add.uID = 1;
        old_add.uFlags = NIF_GUID | NIF_MESSAGE | NIF_STATE | NIF_TIP;
        old_add.uCallbackMessage = 0x8001;
        old_add.dwState = 1;
        old_add.dwStateMask = 1;
        old_add.guidItem = guid;
        set_tip(&mut old_add, "Old");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&old_add, size_of::<NotifyIconData32W>()), 100, |_| None));
        old_add.uTimeoutOrVersion = 4;
        assert!(apply_tray_packet(&mut g, NIM_SETVERSION, &nid_bytes(&old_add, size_of::<NotifyIconData32W>()), 100, |_| None));
        let e = g.get(&TrayKey::Guid(guid.to_u128())).unwrap();
        assert!(e.info.hidden);
        assert_eq!(e.info.version, 4);

        // Same-HWND re-add preserves existing hidden & version state.
        let mut same_owner: NotifyIconData32W = unsafe { zeroed() };
        same_owner.hWnd = 0x1000;
        same_owner.uID = 1;
        same_owner.uFlags = NIF_GUID | NIF_TIP;
        same_owner.guidItem = guid;
        set_tip(&mut same_owner, "SameOwner");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&same_owner, size_of::<NotifyIconData32W>()), 100, |_| None));
        let e = g.get(&TrayKey::Guid(guid.to_u128())).unwrap();
        assert!(e.info.hidden);
        assert_eq!(e.info.version, 4);

        // Replacement NIM_ADD from a new nonzero HWND resets hidden, version, callback_msg, and pid.
        let mut repl: NotifyIconData32W = unsafe { zeroed() };
        repl.hWnd = 0x2000;
        repl.uID = 2;
        repl.uFlags = NIF_GUID | NIF_MESSAGE | NIF_TIP;
        repl.uCallbackMessage = 0x8002;
        repl.guidItem = guid;
        set_tip(&mut repl, "Replacement");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&repl, size_of::<NotifyIconData32W>()), 200, |_| None));
        let e = g.get(&TrayKey::Guid(guid.to_u128())).unwrap();
        assert_eq!(e.info.hwnd, 0x2000);
        assert_eq!(e.info.pid, 200);
        assert_eq!(e.info.callback_msg, 0x8002);
        assert!(!e.info.hidden);
        assert_eq!(e.info.version, 0);
    }

    #[test]
    fn stale_entries_reconcile_after_settle_while_readded_icons_survive() {
        let mut g = HashMap::new();
        let mut a: NotifyIconData32W = unsafe { zeroed() };
        a.hWnd = 0x3001;
        a.uID = 1;
        a.uFlags = NIF_TIP;
        set_tip(&mut a, "Kept");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&a, size_of::<NotifyIconData32W>()), 1, |_| None));

        let mut b = a;
        b.hWnd = 0x3002;
        set_tip(&mut b, "RemovedWhileHidden");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&b, size_of::<NotifyIconData32W>()), 2, |_| None));

        // Simulate hide marking entries stale.
        for e in g.values_mut() {
            e.stale = true;
        }
        // App A re-adds after TaskbarCreated replay; App B does not.
        apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&a, size_of::<NotifyIconData32W>()), 1, |_| None);
        assert!(!g.get(&TrayKey::HwndUid(0x3001, 1)).unwrap().stale);
        assert!(g.get(&TrayKey::HwndUid(0x3002, 1)).unwrap().stale);

        let t0 = Instant::now();
        let mut deadline = Some(t0 + RECONCILE_SETTLE);
        assert!(!prune_stale_entries_if_due(&mut g, &mut deadline, t0 + Duration::from_secs(2)));
        assert_eq!(g.len(), 2);

        assert!(prune_stale_entries_if_due(&mut g, &mut deadline, t0 + RECONCILE_SETTLE));
        assert!(deadline.is_none());
        assert_eq!(g.len(), 1);
        assert!(g.contains_key(&TrayKey::HwndUid(0x3001, 1)));
    }

    #[test]
    fn concurrent_modify_during_proxy_shutdown_is_remarked_stale_on_teardown() {
        let map = Mutex::new(HashMap::new());
        let deadline = Mutex::new(None);
        let mark_on_stop = AtomicBool::new(false);

        let mut icon: NotifyIconData32W = unsafe { zeroed() };
        icon.hWnd = 0x4001;
        icon.uID = 1;
        icon.uFlags = NIF_TIP;
        set_tip(&mut icon, "Transient");
        {
            let mut g = map.lock().unwrap();
            assert!(apply_tray_packet(
                &mut g,
                NIM_ADD,
                &nid_bytes(&icon, size_of::<NotifyIconData32W>()),
                11,
                |_| None
            ));
        }

        // Hide arms mark_on_stop and marks existing entries stale while proxy is still shutting down.
        mark_on_stop.store(true, Ordering::Release);
        {
            let mut g = map.lock().unwrap();
            let mut dl = deadline.lock().unwrap();
            mark_entries_stale(&mut g, &mut dl);
        }

        // Concurrent NIM_MODIFY arrives before the proxy finishes closing and clears `stale`.
        set_tip(&mut icon, "Transient Updated");
        {
            let mut g = map.lock().unwrap();
            assert!(apply_tray_packet(
                &mut g,
                NIM_MODIFY,
                &nid_bytes(&icon, size_of::<NotifyIconData32W>()),
                11,
                |_| None
            ));
            assert!(!g.get(&TrayKey::HwndUid(0x4001, 1)).unwrap().stale);
        }

        // Proxy finishes DestroyWindow and runs teardown finalization before going IDLE.
        finalize_stale_on_proxy_stop(&mark_on_stop, &map, &deadline);
        assert!(!mark_on_stop.load(Ordering::Acquire));
        assert!(map.lock().unwrap().get(&TrayKey::HwndUid(0x4001, 1)).unwrap().stale);

        // App deletes its icon while proxy is stopped (no re-add after show) -> pruned after settle.
        let t0 = Instant::now();
        *deadline.lock().unwrap() = Some(t0 + RECONCILE_SETTLE);
        assert!(prune_stale_entries_if_due(
            &mut map.lock().unwrap(),
            &mut deadline.lock().unwrap(),
            t0 + RECONCILE_SETTLE
        ));
        assert!(map.lock().unwrap().is_empty());
    }

    #[test]
    fn win_notify_icon_identifier_layout_matches_windows_abi() {
        assert_eq!(size_of::<WinNotifyIconIdentifier>(), 40);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, dwMagic), 0);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, dwMessage), 4);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, cbSize), 8);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, dwPadding), 12);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, hWnd), 16);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, uID), 20);
        assert_eq!(offset_of!(WinNotifyIconIdentifier, guidItem), 24);
    }

    fn query_rect_at(
        g: &HashMap<TrayKey, TrayEntry>,
        store: &TrayRectStore,
        hwnd: u32,
        uid: u32,
        guid_item: GUID,
        now: Instant,
    ) -> Option<ScreenRect> {
        let ask = |dw_message: u32| {
            let req = WinNotifyIconIdentifier {
                dwMagic: SHELL_TRAY_SIGNATURE,
                dwMessage: dw_message,
                cbSize: 32,
                dwPadding: 0,
                hWnd: hwnd,
                uID: uid,
                guidItem: guid_item,
            };
            let bytes = unsafe {
                std::slice::from_raw_parts(&req as *const _ as *const u8, size_of::<WinNotifyIconIdentifier>())
            };
            resolve_tray_rect_query(g, store, bytes, now)
        };
        let pos = ask(TRAY_GET_RECT_POS)?;
        let sz = ask(TRAY_GET_RECT_SIZE)?;
        assert_ne!(sz.0, 0);
        // Mirrors shell32!Shell_NotifyIconGetRect unpacking: left/top from msg 1, width/height from msg 2.
        let p = pos.0 as u32;
        let s = sz.0 as u32;
        let left = (p & 0xFFFF) as u16 as i16 as i32;
        let top = ((p >> 16) & 0xFFFF) as u16 as i16 as i32;
        let width = (s & 0xFFFF) as u16 as i16 as i32;
        let height = ((s >> 16) & 0xFFFF) as u16 as i16 as i32;
        Some((left, top, left + width, top + height))
    }

    #[test]
    fn tray_rect_query_returns_pos_and_size_for_guid_and_hwnd_uid_including_negative_coords() {
        let mut g = HashMap::new();
        let guid = GUID::from_u128(0x11223344_5566_7788_99aa_bbccddeeff00);
        let mut nid: NotifyIconData32W = unsafe { zeroed() };
        nid.hWnd = 0x8C04EC;
        nid.uID = 1001;
        nid.uFlags = NIF_GUID | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = 6002;
        nid.guidItem = guid;
        set_tip(&mut nid, "Discord");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&nid, size_of::<NotifyIconData32W>()), 16508, |_| None));

        // Negative left coordinate on a secondary monitor to the left of primary.
        let rect = (-1040, 1870, -1012, 1898);
        let mut store = TrayRectStore::default();
        let resolved = resolve_host_tray_rects(&g, &[(0x8C04EC, 1001, Some(guid.to_u128()), rect)]);
        store.set_host_layout(0, resolved, Some(rect));
        let now = Instant::now();

        // Lookup by GUID (with hWnd/uID zeroed, as Shell_NotifyIconGetRect allows)
        assert_eq!(query_rect_at(&g, &store, 0, 0, guid, now), Some(rect));

        // Lookup by (hWnd, uID) without GUID
        assert_eq!(query_rect_at(&g, &store, 0x8C04EC, 1001, GUID::zeroed(), now), Some(rect));

        // Unknown icon returns None so proxy forwards to Explorer
        assert!(query_rect_at(&g, &store, 0x9999, 1, GUID::zeroed(), now).is_none());
    }

    #[test]
    fn shared_hwnd_uid_guid_icons_keep_distinct_bar_and_click_rects() {
        let mut g = HashMap::new();
        let g1 = GUID::from_u128(0x1111_0000_0000_0000_0000_0000_0000_0001);
        let g2 = GUID::from_u128(0x2222_0000_0000_0000_0000_0000_0000_0002);

        let mut n1: NotifyIconData32W = unsafe { zeroed() };
        n1.hWnd = 0x1001;
        n1.uID = 0;
        n1.uFlags = NIF_GUID | NIF_MESSAGE | NIF_TIP;
        n1.uCallbackMessage = 0x8001;
        n1.guidItem = g1;
        set_tip(&mut n1, "Shared");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&n1, size_of::<NotifyIconData32W>()), 42, |_| None));

        let mut n2 = n1;
        n2.guidItem = g2;
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&n2, size_of::<NotifyIconData32W>()), 42, |_| None));

        let rect1 = (10, 100, 38, 128);
        let rect2 = (10, 140, 38, 168);
        let anchor = (10, 180, 38, 208);
        let mut store = TrayRectStore::default();
        let resolved = resolve_host_tray_rects(
            &g,
            &[
                (0x1001, 0, Some(g1.to_u128()), rect1),
                (0x1001, 0, Some(g2.to_u128()), rect2),
            ],
        );
        store.set_host_layout(0, resolved, Some(anchor));
        let t0 = Instant::now();

        assert_eq!(query_rect_at(&g, &store, 0, 0, g1, t0), Some(rect1));
        assert_eq!(query_rect_at(&g, &store, 0, 0, g2, t0), Some(rect2));

        // Recording a click for g2 targets only g2, leaving g1's bar rect intact.
        let click2 = (500, 300, 540, 340);
        let k2 = find_existing_key(&g, 0x1001, 0, Some(g2.to_u128())).unwrap();
        store.record_click(0, k2, click2, t0);
        assert_eq!(query_rect_at(&g, &store, 0, 0, g2, t0), Some(click2));
        assert_eq!(query_rect_at(&g, &store, 0, 0, g1, t0), Some(rect1));

        // Sorting tie-breaks deterministically by GUID when tooltip, uid, and hwnd match.
        let mut list: Vec<TrayIconInfo> = g.values().map(|e| e.info.clone()).collect();
        sort_tray_icons(&mut list);
        assert_eq!(list[0].guid, Some(g1.to_u128()));
        assert_eq!(list[1].guid, Some(g2.to_u128()));
    }

    #[test]
    fn clicked_rect_survives_other_host_redraws_and_repeated_queries_then_expires() {
        let mut g = HashMap::new();
        let mut nid: NotifyIconData32W = unsafe { zeroed() };
        nid.hWnd = 0x5001;
        nid.uID = 7;
        nid.uFlags = NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = 0x8001;
        set_tip(&mut nid, "MultiMon");
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&nid, size_of::<NotifyIconData32W>()), 50, |_| None));

        let rect_mon0 = (10, 500, 38, 528);
        let rect_mon1 = (1930, 500, 1958, 528);
        let mut store = TrayRectStore::default();
        store.set_host_layout(0, resolve_host_tray_rects(&g, &[(0x5001, 7, None, rect_mon0)]), Some(rect_mon0));
        store.set_host_layout(1, resolve_host_tray_rects(&g, &[(0x5001, 7, None, rect_mon1)]), Some(rect_mon1));

        let t0 = Instant::now();
        let key = find_existing_key(&g, 0x5001, 7, None).unwrap();
        store.record_click(1, key, rect_mon1, t0);

        // Monitor 0 redraws before the app processes the async click callback.
        store.set_host_layout(0, resolve_host_tray_rects(&g, &[(0x5001, 7, None, rect_mon0)]), Some(rect_mon0));

        // Multiple separate pos+size queries (e.g. WM_RBUTTONUP then WM_CONTEXTMENU) keep monitor 1's rect.
        assert_eq!(query_rect_at(&g, &store, 0x5001, 7, GUID::zeroed(), t0 + Duration::from_millis(10)), Some(rect_mon1));
        assert_eq!(query_rect_at(&g, &store, 0x5001, 7, GUID::zeroed(), t0 + Duration::from_millis(50)), Some(rect_mon1));

        // Once CLICKED_RECT_TTL elapses, resolution returns to the active bar layout (host 0).
        assert_eq!(query_rect_at(&g, &store, 0x5001, 7, GUID::zeroed(), t0 + CLICKED_RECT_TTL), Some(rect_mon0));
    }

    #[test]
    fn overflow_panel_click_expires_and_never_pollutes_anchor_or_survives_host_removal() {
        let mut g = HashMap::new();
        for (uid, tip) in [(1, "Inline"), (2, "OverflowA"), (3, "OverflowB")] {
            let mut nid: NotifyIconData32W = unsafe { zeroed() };
            nid.hWnd = 0x6001;
            nid.uID = uid;
            nid.uFlags = NIF_TIP;
            set_tip(&mut nid, tip);
            assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&nid, size_of::<NotifyIconData32W>()), 60, |_| None));
        }

        let inline_0 = (10, 400, 38, 428);
        let anchor_0 = (10, 440, 38, 468);
        let anchor_1 = (1930, 440, 1958, 468);
        let panel_tile_1 = (2020, 360, 2060, 400);

        let mut store = TrayRectStore::default();
        store.set_host_layout(0, resolve_host_tray_rects(&g, &[(0x6001, 1, None, inline_0)]), Some(anchor_0));
        store.set_host_layout(1, HashMap::new(), Some(anchor_1));

        let t0 = Instant::now();
        let key_overflow_a = find_existing_key(&g, 0x6001, 2, None).unwrap();
        store.record_click(1, key_overflow_a, panel_tile_1, t0);

        // Clicked overflow icon gets its panel tile during callback window; sibling overflow icon still gets bar anchor.
        assert_eq!(query_rect_at(&g, &store, 0x6001, 2, GUID::zeroed(), t0 + Duration::from_millis(100)), Some(panel_tile_1));
        assert_eq!(query_rect_at(&g, &store, 0x6001, 3, GUID::zeroed(), t0 + Duration::from_millis(100)), Some(anchor_0));

        // After TTL expires (closed/moved panel), overflow icon reverts to the bar anchor.
        assert_eq!(query_rect_at(&g, &store, 0x6001, 2, GUID::zeroed(), t0 + CLICKED_RECT_TTL), Some(anchor_0));

        // Removing the host that owned the click immediately invalidates it even before TTL.
        store.record_click(1, key_overflow_a, panel_tile_1, t0);
        store.remove_host(1);
        assert_eq!(query_rect_at(&g, &store, 0x6001, 2, GUID::zeroed(), t0 + Duration::from_millis(10)), Some(anchor_0));

        // Clearing all hosts (e.g. bar hidden / display rebuild) leaves no stale rects or anchors.
        store.clear();
        assert!(query_rect_at(&g, &store, 0x6001, 1, GUID::zeroed(), t0 + Duration::from_millis(10)).is_none());
    }

    #[test]
    fn per_host_layout_invalidates_omitted_icons_while_preserving_other_hosts() {
        let mut g = HashMap::new();
        for (uid, tip) in [(1, "A"), (2, "B"), (3, "C")] {
            let mut nid: NotifyIconData32W = unsafe { zeroed() };
            nid.hWnd = 0x7001;
            nid.uID = uid;
            nid.uFlags = NIF_TIP;
            set_tip(&mut nid, tip);
            assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&nid, size_of::<NotifyIconData32W>()), 70, |_| None));
        }

        let r_a0 = (10, 100, 38, 128);
        let r_b0 = (10, 136, 38, 164);
        let anchor_0 = (10, 172, 38, 200);
        let r_a1 = (1930, 100, 1958, 128);
        let r_b1 = (1930, 136, 1958, 164);
        let r_c1 = (1930, 172, 1958, 200);
        let anchor_1 = (1930, 208, 1958, 236);

        let mut store = TrayRectStore::default();
        store.set_host_layout(
            0,
            resolve_host_tray_rects(&g, &[(0x7001, 1, None, r_a0), (0x7001, 2, None, r_b0)]),
            Some(anchor_0),
        );
        store.set_host_layout(
            1,
            resolve_host_tray_rects(&g, &[(0x7001, 1, None, r_a1), (0x7001, 2, None, r_b1), (0x7001, 3, None, r_c1)]),
            Some(anchor_1),
        );
        let now = Instant::now();

        // Host 0 redraws omitting B (pushed into overflow on host 0), while host 1 still renders B inline.
        store.set_host_layout(0, resolve_host_tray_rects(&g, &[(0x7001, 1, None, r_a0)]), Some(anchor_0));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 1, GUID::zeroed(), now), Some(r_a0));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 2, GUID::zeroed(), now), Some(r_b1));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 3, GUID::zeroed(), now), Some(r_c1));

        // Host 1 redraws omitting B and C -> both now fall back to the overflow anchor rather than stale slots.
        store.set_host_layout(1, resolve_host_tray_rects(&g, &[(0x7001, 1, None, r_a1)]), Some(anchor_1));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 2, GUID::zeroed(), now), Some(anchor_0));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 3, GUID::zeroed(), now), Some(anchor_0));

        // Disabling tray on host 0 removes its rects and anchor while preserving host 1.
        store.set_host_layout(0, HashMap::new(), None);
        assert_eq!(query_rect_at(&g, &store, 0x7001, 1, GUID::zeroed(), now), Some(r_a1));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 2, GUID::zeroed(), now), Some(anchor_1));

        // Deleting an icon clears its cached click and bar rects so a fresh re-add does not inherit them.
        let key_a = find_existing_key(&g, 0x7001, 1, None).unwrap();
        store.record_click(1, key_a, (999, 999, 1020, 1020), now);
        let mut del: NotifyIconData32W = unsafe { zeroed() };
        del.hWnd = 0x7001;
        del.uID = 1;
        let (changed, removed) = apply_tray_packet_with_removed(&mut g, NIM_DELETE, &nid_bytes(&del, size_of::<NotifyIconData32W>()), 70, |_| None);
        assert!(changed);
        store.clear_key(removed.unwrap());
        assert!(apply_tray_packet(&mut g, NIM_ADD, &nid_bytes(&del, size_of::<NotifyIconData32W>()), 70, |_| None));
        assert_eq!(query_rect_at(&g, &store, 0x7001, 1, GUID::zeroed(), now), Some(anchor_1));
    }
}
