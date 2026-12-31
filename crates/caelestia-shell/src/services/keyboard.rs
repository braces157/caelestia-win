//! Windows keyboard layout / input language watcher and switcher.
//!
//! Tracks the active foreground window's keyboard layout (`HKL`) — including
//! UWP windows hosted inside `ApplicationFrameWindow` — and enumerates all
//! installed session keyboard layouts via `GetKeyboardLayoutList`.
//!
//! Emits `ShellEvent::KeyboardLayoutUpdated` only when the snapshot changes,
//! keeping UI wakeups at zero when idle while reacting immediately to focus
//! changes, `Win+Space`, and user clicks/scrolls.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SENGLISHDISPLAYNAME, LOCALE_SISO639LANGNAME,
    LOCALE_SLOCALIZEDDISPLAYNAME,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_SZ,
};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, GetKeyboardLayout, GetKeyboardLayoutList, HKL, KLF_SETFORPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowThreadProcessId, IsWindow, PostMessageW, GUITHREADINFO, INPUTLANGCHANGE_BACKWARD,
    INPUTLANGCHANGE_FORWARD, WM_INPUTLANGCHANGEREQUEST,
};

use crate::event_bus::EventSender;
use crate::platform::instance::SHUTDOWN_REQUESTED;
use caelestia_core::state::{KeyboardLayoutEntry, KeyboardLayoutState, ShellEvent};

/// Safety poll interval for catching silent same-window layout switches (`Alt+Shift` / `Ctrl+Shift`)
/// that do not fire `EVENT_SYSTEM_FOREGROUND`. Runs in the background thread (~3us per tick) and
/// only wakes the UI thread when the resolved state actually changes.
const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Follow-up confirmation delay after posting `WM_INPUTLANGCHANGEREQUEST`.
const SWITCH_CONFIRM_DELAY: Duration = Duration::from_millis(75);

/// How long an in-flight layout switch stays pending while the target window processes it.
const PENDING_SWITCH_TTL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingSwitch {
    target_hwnd: usize,
    hkl: usize,
    expires_at: Instant,
    /// `true` only when a single switch was posted from a different confirmed layout.
    /// When `false` (multiple switches posted back-to-back), observing `confirmed == hkl`
    /// may reflect the pre-switch state while earlier messages are still queued, so the
    /// pending state remains authoritative until `expires_at` or a target window change.
    unambiguous: bool,
}

impl PendingSwitch {
    fn new(target: Option<HWND>, hkl: usize, now: Instant, unambiguous: bool) -> Self {
        Self {
            target_hwnd: target.map_or(0, |h| h.0 as usize),
            hkl,
            expires_at: now + PENDING_SWITCH_TTL,
            unambiguous,
        }
    }

    fn matches_target(&self, target: Option<HWND>) -> bool {
        self.target_hwnd == target.map_or(0, |h| h.0 as usize)
    }

    fn is_live_for(&self, target: Option<HWND>, now: Instant) -> bool {
        now < self.expires_at && self.matches_target(target)
    }
}

/// Reconciles an in-flight layout switch against the observed target window and active `HKL`,
/// returning the effective active `HKL` to step from on successive `Cycle` commands.
fn reconcile_pending_active(
    pending: &mut Option<PendingSwitch>,
    target: Option<HWND>,
    confirmed_hkl: usize,
    layouts: &[KeyboardLayoutEntry],
    now: Instant,
) -> usize {
    if let Some(p) = *pending {
        let valid = p.is_live_for(target, now) && layouts.iter().any(|e| e.hkl == p.hkl);
        if !valid || (p.unambiguous && confirmed_hkl == p.hkl) {
            *pending = None;
            return confirmed_hkl;
        }
        return p.hkl;
    }
    confirmed_hkl
}

/// Delivers `next_state` only when it differs from `last_sent`, advancing `last_sent`
/// only if `EventSender::try_send` accepted the event into the queue.
fn deliver_if_changed(
    tx: &EventSender,
    last_sent: &mut Option<KeyboardLayoutState>,
    next_state: KeyboardLayoutState,
) {
    if last_sent.as_ref() != Some(&next_state)
        && tx.try_send(ShellEvent::KeyboardLayoutUpdated(next_state.clone()))
    {
        *last_sent = Some(next_state);
    }
}

#[derive(Clone, Copy, Debug)]
enum Command {
    Refresh,
    Select(usize),
    Cycle { forward: bool },
}

struct SharedWake {
    pending: Vec<Command>,
    stopped: bool,
    confirm_at: Option<Instant>,
}

/// Handle for notifying the keyboard layout service and requesting layout switches.
#[derive(Clone)]
pub struct KeyboardLayoutController {
    inner: Arc<(Mutex<SharedWake>, Condvar)>,
}

impl KeyboardLayoutController {
    /// Signals that the foreground window or input language may have changed.
    pub fn notify_foreground_changed(&self) {
        self.push_command(Command::Refresh);
    }

    /// Forces an immediate refresh (e.g. when opening the keyboard layout popout).
    pub fn refresh_now(&self) {
        self.push_command(Command::Refresh);
    }

    /// Switches the active foreground window to the specified `HKL`.
    pub fn select_layout(&self, hkl: usize) {
        if hkl != 0 {
            self.push_command(Command::Select(hkl));
        }
    }

    /// Cycles the active foreground window to the next (`forward = true`) or previous layout.
    pub fn cycle_layout(&self, forward: bool) {
        self.push_command(Command::Cycle { forward });
    }

    fn push_command(&self, cmd: Command) {
        let (lock, cvar) = &*self.inner;
        if let Ok(mut guard) = lock.lock() {
            // Coalesce duplicate Refresh commands.
            if matches!(cmd, Command::Refresh)
                && guard.pending.iter().any(|c| matches!(c, Command::Refresh))
            {
                return;
            }
            guard.pending.push(cmd);
            cvar.notify_one();
        }
    }
}

impl Drop for KeyboardLayoutController {
    fn drop(&mut self) {
        // Only stop the background thread when the last handle (ShellApp's) is dropped.
        if Arc::strong_count(&self.inner) == 2 {
            let (lock, cvar) = &*self.inner;
            if let Ok(mut guard) = lock.lock() {
                guard.stopped = true;
                cvar.notify_one();
            }
        }
    }
}

/// Extracts `(lang_id, device_id)` from a raw Win32 `HKL` (handles sign-extended 64-bit HKLs).
#[inline]
pub fn extract_hkl_ids(hkl: usize) -> (u16, u16) {
    let lang_id = (hkl & 0xFFFF) as u16;
    let device_id = ((hkl >> 16) & 0xFFFF) as u16;
    (lang_id, device_id)
}

/// Normalizes a raw ISO-639 language tag into a compact uppercase bar badge label.
pub fn format_short_label(raw: &str, lang_id: u16) -> String {
    let cleaned: String = raw
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(3)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if !cleaned.is_empty() {
        cleaned
    } else if lang_id != 0 {
        format!("{:02X}", lang_id & 0xFF)
    } else {
        String::new()
    }
}

/// Picks the next or previous `HKL` from `layouts` relative to `active_hkl`.
pub fn next_layout_hkl(
    layouts: &[KeyboardLayoutEntry],
    active_hkl: usize,
    forward: bool,
) -> Option<usize> {
    if layouts.len() < 2 {
        return None;
    }
    let idx = layouts.iter().position(|e| e.hkl == active_hkl);
    let next_idx = match idx {
        Some(i) if forward => (i + 1) % layouts.len(),
        Some(i) => (i + layouts.len() - 1) % layouts.len(),
        None => 0,
    };
    Some(layouts[next_idx].hkl)
}

/// Reads the current keyboard layout snapshot synchronously (used once at startup).
pub fn read_keyboard_layout_state() -> KeyboardLayoutState {
    let mut cache = LayoutMetadataCache::default();
    let mut last_fg = None;
    sample_state(&mut last_fg, 0, &mut cache).0
}

/// Spawns the background keyboard layout watcher/switcher thread.
pub fn spawn_keyboard_layout_service(tx: EventSender) -> KeyboardLayoutController {
    let inner = Arc::new((
        Mutex::new(SharedWake {
            pending: Vec::with_capacity(4),
            stopped: false,
            confirm_at: None,
        }),
        Condvar::new(),
    ));
    let worker_inner = Arc::clone(&inner);

    let _ = thread::Builder::new()
        .name("keyboard-layout".into())
        .spawn(move || {
            let mut cache = LayoutMetadataCache::default();
            let mut last_fg: Option<HWND> = None;
            let mut last_known_hkl = 0usize;
            let mut last_sent: Option<KeyboardLayoutState> = None;
            let mut pending_switch: Option<PendingSwitch> = None;
            let (initial, confirmed_hkl) = sample_state(&mut last_fg, last_known_hkl, &mut cache);
            if confirmed_hkl != 0 {
                last_known_hkl = confirmed_hkl;
            }
            if !initial.short_label.is_empty() {
                deliver_if_changed(&tx, &mut last_sent, initial);
            }

            let mut cmds = Vec::with_capacity(4);
            loop {
                if SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }

                cmds.clear();
                {
                    let (lock, cvar) = &*worker_inner;
                    let Ok(mut guard) = lock.lock() else { break };
                    if guard.stopped {
                        break;
                    }
                    if guard.pending.is_empty() {
                        let wait = match guard.confirm_at {
                            Some(deadline) => deadline
                                .saturating_duration_since(Instant::now())
                                .min(WATCH_POLL_INTERVAL),
                            None => WATCH_POLL_INTERVAL,
                        };
                        let Ok((g, _)) = cvar.wait_timeout(guard, wait) else { break };
                        guard = g;
                    }
                    if guard.stopped {
                        break;
                    }
                    if let Some(deadline) = guard.confirm_at
                        && Instant::now() >= deadline
                    {
                        guard.confirm_at = None;
                    }
                    cmds.append(&mut guard.pending);
                }

                let mut switched = false;
                for cmd in cmds.drain(..) {
                    match cmd {
                        Command::Refresh => {}
                        Command::Select(hkl) => {
                            let now = Instant::now();
                            let target = resolve_target_hwnd(&mut last_fg);
                            let (_, confirmed_hkl) =
                                sample_state(&mut last_fg, last_known_hkl, &mut cache);
                            if confirmed_hkl != 0 {
                                last_known_hkl = confirmed_hkl;
                            }
                            let had_pending = pending_switch.is_some_and(|p| p.is_live_for(target, now));
                            if request_layout_switch(target, Some(hkl), true) {
                                let unambiguous =
                                    !had_pending && confirmed_hkl != 0 && hkl != confirmed_hkl;
                                pending_switch = Some(PendingSwitch::new(target, hkl, now, unambiguous));
                                switched = true;
                            }
                        }
                        Command::Cycle { forward } => {
                            let now = Instant::now();
                            let target = resolve_target_hwnd(&mut last_fg);
                            let (current, confirmed_hkl) =
                                sample_state(&mut last_fg, last_known_hkl, &mut cache);
                            if confirmed_hkl != 0 {
                                last_known_hkl = confirmed_hkl;
                            }
                            let had_pending = pending_switch.is_some_and(|p| p.is_live_for(target, now));
                            let reconciled = reconcile_pending_active(
                                &mut pending_switch,
                                target,
                                confirmed_hkl,
                                &current.layouts,
                                now,
                            );
                            let base_hkl = if reconciled != 0 { reconciled } else { current.active_hkl };
                            let next = next_layout_hkl(&current.layouts, base_hkl, forward);
                            if request_layout_switch(target, next, forward) {
                                if let Some(hkl) = next {
                                    let unambiguous =
                                        !had_pending && confirmed_hkl != 0 && hkl != confirmed_hkl;
                                    pending_switch = Some(PendingSwitch::new(target, hkl, now, unambiguous));
                                }
                                switched = true;
                            }
                        }
                    }
                }

                if switched {
                    let (lock, _) = &*worker_inner;
                    if let Ok(mut guard) = lock.lock() {
                        guard.confirm_at = Some(Instant::now() + SWITCH_CONFIRM_DELAY);
                    }
                }

                let (next_state, confirmed_hkl) =
                    sample_state(&mut last_fg, last_known_hkl, &mut cache);
                if confirmed_hkl != 0 {
                    last_known_hkl = confirmed_hkl;
                }
                let current_target = resolve_target_hwnd(&mut last_fg);
                let _ = reconcile_pending_active(
                    &mut pending_switch,
                    current_target,
                    confirmed_hkl,
                    &next_state.layouts,
                    Instant::now(),
                );
                deliver_if_changed(&tx, &mut last_sent, next_state);
            }
        });

    KeyboardLayoutController { inner }
}

/// Samples the foreground target's layout snapshot, returning `(state, confirmed_hkl)`.
/// `confirmed_hkl` is `0` when an external target's layout could not be read and no
/// `fallback_hkl` existed, so callers do not cache a synthetic `layouts.first()` entry.
fn sample_state(
    last_fg: &mut Option<HWND>,
    fallback_hkl: usize,
    cache: &mut LayoutMetadataCache,
) -> (KeyboardLayoutState, usize) {
    let target_hwnd = resolve_target_hwnd(last_fg);
    let active_hkl = read_active_hkl(target_hwnd, fallback_hkl);
    let raw_list = read_hkl_list();
    let state = build_layout_state(active_hkl, raw_list, cache);
    (state, active_hkl)
}

fn build_layout_state(
    active_hkl: usize,
    raw_list: Vec<usize>,
    cache: &mut LayoutMetadataCache,
) -> KeyboardLayoutState {
    let mut layouts = Vec::with_capacity(raw_list.len().max(1));
    for hkl in raw_list {
        if hkl != 0 && !layouts.iter().any(|e: &KeyboardLayoutEntry| e.hkl == hkl) {
            layouts.push(cache.entry_for(hkl));
        }
    }

    let active_entry = if active_hkl != 0 {
        if let Some(existing) = layouts.iter().find(|e| e.hkl == active_hkl).cloned() {
            existing
        } else {
            let entry = cache.entry_for(active_hkl);
            layouts.insert(0, entry.clone());
            entry
        }
    } else if let Some(first) = layouts.first().cloned() {
        first
    } else {
        return KeyboardLayoutState::default();
    };

    KeyboardLayoutState {
        active_hkl: active_entry.hkl,
        short_label: active_entry.short_label,
        language_name: active_entry.language_name,
        layout_name: active_entry.layout_name,
        layouts,
    }
}

fn is_ignored_shell_class(hwnd: HWND) -> bool {
    let class = window_class_name(hwnd);
    matches!(
        class.as_str(),
        "Shell_InputSwitchTopLevelWindow"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
    )
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 96];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

/// Resolves the best external foreground `HWND` to read/switch input layout on.
/// Never switches focus to our own shell windows or transient Windows taskbar popups.
fn resolve_target_hwnd(last_fg: &mut Option<HWND>) -> Option<HWND> {
    let own_pid = std::process::id();
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_invalid() {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        if pid != 0 && pid != own_pid && !is_ignored_shell_class(fg) {
            *last_fg = Some(fg);
            return Some(fg);
        }
    }
    if let Some(prev) = *last_fg {
        if unsafe { IsWindow(Some(prev)).as_bool() } {
            return Some(prev);
        }
        *last_fg = None;
    }
    None
}

/// Resolves `(message_hwnd, layout_tid)` for `hwnd`.
///
/// - For UWP `ApplicationFrameWindow`, redirects both message delivery and layout lookup to
///   the child `Windows.UI.Core.CoreWindow` thread.
/// - For classic `ConsoleWindowClass` (conhost), `GetWindowThreadProcessId(hwnd)` reports the
///   attached client thread instead of conhost's UI thread; read layout from the thread owning
///   `ImmGetDefaultIMEWnd(hwnd)` while keeping switch messages targeted at `hwnd` itself.
fn resolve_input_target(hwnd: HWND) -> (HWND, u32) {
    let mut fg_pid = 0u32;
    let fg_tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut fg_pid)) };
    let class = window_class_name(hwnd);

    if class == "ApplicationFrameWindow" {
        if let Some((child_hwnd, child_tid)) = find_uwp_core_child(hwnd, fg_pid) {
            return (child_hwnd, child_tid);
        }
    } else if class == "ConsoleWindowClass" {
        let ime_hwnd = unsafe { ImmGetDefaultIMEWnd(hwnd) };
        let ime_tid = if !ime_hwnd.is_invalid() {
            unsafe { GetWindowThreadProcessId(ime_hwnd, None) }
        } else {
            0
        };
        // Never fall back to the attached console client thread (`fg_tid`), which can
        // report a stale or zero HKL. Keep switch messages targeted at `hwnd` itself.
        return resolve_console_input_target(hwnd, ime_tid);
    }

    // Check focused child window on the foreground thread if available.
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if fg_tid != 0 && unsafe { GetGUIThreadInfo(fg_tid, &mut gui) }.is_ok() {
        let focus = if !gui.hwndFocus.is_invalid() {
            gui.hwndFocus
        } else {
            gui.hwndActive
        };
        if !focus.is_invalid() {
            let focus_tid = unsafe { GetWindowThreadProcessId(focus, None) };
            if focus_tid != 0 {
                return (focus, focus_tid);
            }
        }
    }

    (hwnd, fg_tid)
}

fn find_uwp_core_child(parent: HWND, parent_pid: u32) -> Option<(HWND, u32)> {
    struct Search {
        parent_pid: u32,
        core_match: Option<(HWND, u32)>,
        other_pid_match: Option<(HWND, u32)>,
    }

    unsafe extern "system" fn enum_proc(child: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0u32;
        let tid = unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
        if tid == 0 {
            return BOOL(1);
        }
        if window_class_name(child) == "Windows.UI.Core.CoreWindow" {
            state.core_match = Some((child, tid));
            return BOOL(0);
        }
        if state.other_pid_match.is_none() && pid != 0 && pid != state.parent_pid {
            state.other_pid_match = Some((child, tid));
        }
        BOOL(1)
    }

    let mut search = Search {
        parent_pid,
        core_match: None,
        other_pid_match: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(parent),
            Some(enum_proc),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    search.core_match.or(search.other_pid_match)
}

fn resolve_console_input_target(hwnd: HWND, ime_tid: u32) -> (HWND, u32) {
    (hwnd, ime_tid)
}

fn pick_external_hkl(observed_hkl: Option<usize>, fallback_hkl: usize) -> usize {
    observed_hkl.filter(|&hkl| hkl != 0).unwrap_or(fallback_hkl)
}

fn read_active_hkl(target_hwnd: Option<HWND>, fallback_hkl: usize) -> usize {
    if let Some(hwnd) = target_hwnd {
        let tid = resolve_input_target(hwnd).1;
        let observed = (tid != 0)
            .then(|| unsafe { GetKeyboardLayout(tid) })
            .filter(|hkl| !hkl.is_invalid())
            .map(|hkl| hkl.0 as usize);
        // Never substitute our worker thread's own HKL for an external target.
        return pick_external_hkl(observed, fallback_hkl);
    }
    unsafe { GetKeyboardLayout(0) }.0 as usize
}

fn read_hkl_list() -> Vec<usize> {
    let count = unsafe { GetKeyboardLayoutList(None) };
    if count <= 0 {
        return Vec::new();
    }
    let mut hkls = vec![HKL::default(); count as usize];
    let filled = unsafe { GetKeyboardLayoutList(Some(&mut hkls)) };
    if filled <= 0 {
        return Vec::new();
    }
    hkls.truncate(filled as usize);
    hkls.into_iter().map(|h| h.0 as usize).collect()
}

fn request_layout_switch(
    target_hwnd: Option<HWND>,
    target_hkl: Option<usize>,
    forward: bool,
) -> bool {
    let mut posted = false;

    if let Some(hkl_raw) = target_hkl {
        let hkl = HKL(hkl_raw as *mut std::ffi::c_void);
        if let Some(fg) = target_hwnd {
            let (input_hwnd, _) = resolve_input_target(fg);
            if unsafe {
                PostMessageW(
                    Some(input_hwnd),
                    WM_INPUTLANGCHANGEREQUEST,
                    WPARAM(0),
                    LPARAM(hkl_raw as isize),
                )
            }
            .is_ok()
            {
                posted = true;
            }
            if input_hwnd != fg {
                let _ = unsafe {
                    PostMessageW(
                        Some(fg),
                        WM_INPUTLANGCHANGEREQUEST,
                        WPARAM(0),
                        LPARAM(hkl_raw as isize),
                    )
                };
            }
        }
        // Keep our own process layout aligned when global input sync is active or no external window exists.
        let _ = unsafe { ActivateKeyboardLayout(hkl, KLF_SETFORPROCESS) };
        return posted || target_hwnd.is_none();
    }

    if let Some(fg) = target_hwnd {
        let (input_hwnd, _) = resolve_input_target(fg);
        let dir = if forward {
            INPUTLANGCHANGE_FORWARD
        } else {
            INPUTLANGCHANGE_BACKWARD
        };
        if unsafe {
            PostMessageW(
                Some(input_hwnd),
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(dir as usize),
                LPARAM(0),
            )
        }
        .is_ok()
        {
            posted = true;
        }
    }
    posted
}

#[derive(Default)]
struct LayoutMetadataCache {
    entries: HashMap<usize, KeyboardLayoutEntry>,
    extended_layout_names: Option<HashMap<u16, String>>,
}

impl LayoutMetadataCache {
    fn entry_for(&mut self, hkl: usize) -> KeyboardLayoutEntry {
        if let Some(cached) = self.entries.get(&hkl) {
            return cached.clone();
        }
        let (lang_id, device_id) = extract_hkl_ids(hkl);
        let locale_tag = lcid_to_locale_name(lang_id as u32);
        let iso639 = locale_info(&locale_tag, LOCALE_SISO639LANGNAME);
        let short_label = format_short_label(
            if iso639.is_empty() { &locale_tag } else { &iso639 },
            lang_id,
        );

        let mut language_name = locale_info(&locale_tag, LOCALE_SLOCALIZEDDISPLAYNAME);
        if language_name.is_empty() {
            language_name = locale_info(&locale_tag, LOCALE_SENGLISHDISPLAYNAME);
        }
        if language_name.is_empty() {
            language_name = if !locale_tag.is_empty() {
                locale_tag.clone()
            } else {
                short_label.clone()
            };
        }

        let layout_name = self
            .lookup_layout_text(lang_id, device_id)
            .unwrap_or_else(|| language_name.clone());

        let entry = KeyboardLayoutEntry {
            hkl,
            short_label,
            language_name,
            layout_name,
            locale_tag,
        };
        self.entries.insert(hkl, entry.clone());
        entry
    }

    fn lookup_layout_text(&mut self, lang_id: u16, device_id: u16) -> Option<String> {
        if device_id & 0xF000 == 0xF000 {
            let layout_id = device_id & 0x0FFF;
            let map = self.extended_layout_names.get_or_insert_with(load_extended_layout_map);
            if let Some(name) = map.get(&layout_id) {
                return Some(name.clone());
            }
        }
        if device_id != 0 {
            let klid = format!("{:08x}", device_id as u32);
            if let Some(text) = read_registry_layout_text(&klid) {
                return Some(text);
            }
        }
        if lang_id != 0 {
            let klid = format!("{:08x}", lang_id as u32);
            if let Some(text) = read_registry_layout_text(&klid) {
                return Some(text);
            }
        }
        None
    }
}

fn lcid_to_locale_name(lcid: u32) -> String {
    let mut buf = [0u16; 85];
    let len = unsafe { LCIDToLocaleName(lcid, Some(&mut buf), 0) };
    if len <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(len as usize - 1)])
}

fn locale_info(locale_tag: &str, lctype: u32) -> String {
    if locale_tag.is_empty() {
        return String::new();
    }
    let wide: Vec<u16> = locale_tag.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 128];
    let len = unsafe { GetLocaleInfoEx(PCWSTR(wide.as_ptr()), lctype, Some(&mut buf)) };
    if len <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(len as usize - 1)])
}

fn read_registry_string(hkey: HKEY, value_name: &str) -> Option<String> {
    let name_w: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut reg_type = REG_SZ;
    let mut bytes = [0u8; 512];
    let mut len = bytes.len() as u32;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(bytes.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if status.is_err() || len < 2 {
        return None;
    }
    let u16_len = (len as usize) / 2;
    let mut wide = Vec::with_capacity(u16_len);
    for chunk in bytes[..u16_len * 2].chunks_exact(2) {
        wide.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    while wide.last() == Some(&0) {
        wide.pop();
    }
    let s = String::from_utf16_lossy(&wide).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn read_registry_layout_text(klid: &str) -> Option<String> {
    let path = format!("SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts\\{klid}");
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(path_w.as_ptr()), Some(0), KEY_READ, &mut hkey) }.is_err() {
        return None;
    }
    let text = read_registry_string(hkey, "Layout Text");
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    text
}

fn load_extended_layout_map() -> HashMap<u16, String> {
    let mut map = HashMap::new();
    let root = "SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts";
    let root_w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut root_key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(root_w.as_ptr()), Some(0), KEY_READ, &mut root_key) }.is_err() {
        return map;
    }

    let mut idx = 0u32;
    let mut sub_buf = [0u16; 64];
    loop {
        let mut sub_len = sub_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                root_key,
                idx,
                Some(windows::core::PWSTR(sub_buf.as_mut_ptr())),
                &mut sub_len,
                None,
                None,
                None,
                None,
            )
        };
        if res.is_err() {
            break;
        }
        idx += 1;
        let sub_name = String::from_utf16_lossy(&sub_buf[..sub_len as usize]);
        let sub_w: Vec<u16> = sub_name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sub_key = HKEY::default();
        if unsafe { RegOpenKeyExW(root_key, PCWSTR(sub_w.as_ptr()), Some(0), KEY_READ, &mut sub_key) }.is_ok() {
            if let Some(id_str) = read_registry_string(sub_key, "Layout Id")
                && let Ok(id_val) = u16::from_str_radix(id_str.trim(), 16)
                && let Some(text) = read_registry_string(sub_key, "Layout Text")
            {
                map.entry(id_val).or_insert(text);
            }
            unsafe {
                let _ = RegCloseKey(sub_key);
            }
        }
    }

    unsafe {
        let _ = RegCloseKey(root_key);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(hkl: usize, short: &str) -> KeyboardLayoutEntry {
        KeyboardLayoutEntry {
            hkl,
            short_label: short.into(),
            language_name: short.into(),
            layout_name: short.into(),
            locale_tag: String::new(),
        }
    }

    #[test]
    fn extract_hkl_ids_handles_sign_extended_64bit_handles() {
        let hkl = 0xFFFF_FFFF_F001_0409usize;
        assert_eq!(extract_hkl_ids(hkl), (0x0409, 0xF001));
        assert_eq!(extract_hkl_ids(0x042A_042A), (0x042A, 0x042A));
    }

    #[test]
    fn format_short_label_normalizes_bcp47_and_falls_back() {
        assert_eq!(format_short_label("en-US", 0x0409), "EN");
        assert_eq!(format_short_label("vi", 0x042A), "VI");
        assert_eq!(format_short_label("zh_Hans", 0x0804), "ZH");
        assert_eq!(format_short_label("", 0x0409), "09");
        assert_eq!(format_short_label("", 0), "");
    }

    #[test]
    fn next_layout_hkl_cycles_forward_and_backward_with_wraparound() {
        let list = vec![entry(0x0409, "EN"), entry(0x042A, "VI"), entry(0x0804, "ZH")];
        assert_eq!(next_layout_hkl(&list, 0x0409, true), Some(0x042A));
        assert_eq!(next_layout_hkl(&list, 0x0804, true), Some(0x0409));
        assert_eq!(next_layout_hkl(&list, 0x0409, false), Some(0x0804));
        assert_eq!(next_layout_hkl(&list, 0x042A, false), Some(0x0409));
        assert_eq!(next_layout_hkl(&list, 0x9999, true), Some(0x0409));
        assert_eq!(next_layout_hkl(&list[..1], 0x0409, true), None);
        assert_eq!(next_layout_hkl(&[], 0x0409, true), None);
    }

    #[test]
    fn queued_cycles_advance_through_pending_switch_and_reconcile() {
        let list = vec![entry(0x0409, "EN"), entry(0x042A, "VI"), entry(0x0804, "ZH")];
        let win_a = Some(HWND(0x1001 as *mut std::ffi::c_void));
        let win_b = Some(HWND(0x2002 as *mut std::ffi::c_void));
        let t0 = Instant::now();
        let mut pending = None;

        // First queued forward cycle from confirmed A -> requests B (unambiguous).
        let base1 = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t0);
        let step1 = next_layout_hkl(&list, base1, true).unwrap();
        assert_eq!(step1, 0x042A);
        pending = Some(PendingSwitch::new(win_a, step1, t0, true));

        // Second queued forward cycle before win_a processes B (still reports A) -> requests C.
        let t1 = t0 + Duration::from_millis(20);
        let had_pending = pending.is_some_and(|p| p.is_live_for(win_a, t1));
        let base2 = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t1);
        let step2 = next_layout_hkl(&list, base2, true).unwrap();
        assert_eq!(step2, 0x0804);
        pending = Some(PendingSwitch::new(win_a, step2, t1, !had_pending));

        // Switching to a different target window invalidates stale pending state.
        let other = reconcile_pending_active(&mut pending, win_b, 0x0409, &list, t1 + Duration::from_millis(10));
        assert_eq!(other, 0x0409);
        assert!(pending.is_none());

        // Single unambiguous switch clears immediately once confirmed.
        pending = Some(PendingSwitch::new(win_a, 0x0804, t1, true));
        let confirmed = reconcile_pending_active(&mut pending, win_a, 0x0804, &list, t1 + Duration::from_millis(30));
        assert_eq!(confirmed, 0x0804);
        assert!(pending.is_none());

        // Expiring past PENDING_SWITCH_TTL falls back to confirmed HKL.
        pending = Some(PendingSwitch::new(win_a, 0x042A, t1, false));
        let expired = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t1 + PENDING_SWITCH_TTL);
        assert_eq!(expired, 0x0409);
        assert!(pending.is_none());
    }

    #[test]
    fn rapid_three_forward_cycles_on_two_layouts_finish_on_second_layout() {
        let list = vec![entry(0x0409, "EN"), entry(0x042A, "VI")];
        let win_a = Some(HWND(0x1001 as *mut std::ffi::c_void));
        let t0 = Instant::now();
        let mut pending = None;

        // 1. Active A -> cycle 1 posts B (unambiguous).
        let had1 = pending.is_some_and(|p: PendingSwitch| p.is_live_for(win_a, t0));
        let base1 = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t0);
        let step1 = next_layout_hkl(&list, base1, true).unwrap();
        assert_eq!(step1, 0x042A);
        pending = Some(PendingSwitch::new(win_a, step1, t0, !had1 && step1 != 0x0409));

        // 2. Cycle 2 before B is processed (still observing A) -> posts A (ambiguous, stays until TTL).
        let t1 = t0 + Duration::from_millis(10);
        let had2 = pending.is_some_and(|p| p.is_live_for(win_a, t1));
        let base2 = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t1);
        let step2 = next_layout_hkl(&list, base2, true).unwrap();
        assert_eq!(step2, 0x0409);
        pending = Some(PendingSwitch::new(win_a, step2, t1, !had2 && step2 != 0x0409));

        // 3. Post-batch sample still observes A: must NOT clear pending A while B may still be queued.
        let still_pending = reconcile_pending_active(&mut pending, win_a, 0x0409, &list, t1 + Duration::from_millis(5));
        assert_eq!(still_pending, 0x0409);
        assert!(pending.is_some());

        // 4. Target applies B while queued A is still in flight; cycle 3 arrives and sees B.
        // Because pending A is still authoritative, cycle 3 steps from A -> posts B.
        let t2 = t1 + Duration::from_millis(20);
        let base3 = reconcile_pending_active(&mut pending, win_a, 0x042A, &list, t2);
        let step3 = next_layout_hkl(&list, base3, true).unwrap();
        assert_eq!(step3, 0x042A);
    }

    #[test]
    fn deliver_if_changed_retries_when_event_bus_is_full() {
        let bus = crate::event_bus::EventBus::new(1).expect("create test EventBus");
        let tx = bus.sender();
        // Saturate the 1-slot queue.
        assert!(tx.try_send(ShellEvent::ClockTick));

        let state = KeyboardLayoutState {
            active_hkl: 0x042A,
            short_label: "VI".into(),
            language_name: "Vietnamese".into(),
            layout_name: "Vietnamese".into(),
            layouts: vec![entry(0x042A, "VI")],
        };
        let mut last_sent = None;

        // Queue is full: delivery fails and last_sent must remain unset.
        deliver_if_changed(&tx, &mut last_sent, state.clone());
        assert!(last_sent.is_none());

        // Drain the queue: subsequent retry succeeds and records last_sent.
        let mut drained = Vec::new();
        bus.drain(&mut drained);
        assert_eq!(drained.len(), 1);

        deliver_if_changed(&tx, &mut last_sent, state.clone());
        assert_eq!(last_sent.as_ref(), Some(&state));

        drained.clear();
        bus.drain(&mut drained);
        assert_eq!(drained.len(), 1);
        assert!(matches!(drained[0], ShellEvent::KeyboardLayoutUpdated(ref kb) if kb == &state));
    }

    #[test]
    fn console_target_never_falls_back_to_client_thread_or_worker_hkl() {
        let conhost = HWND(0x3003 as *mut std::ffi::c_void);
        assert_eq!(resolve_console_input_target(conhost, 4242), (conhost, 4242));
        // When ImmGetDefaultIMEWnd fails (ime_tid == 0), keep switch target at conhost
        // and report tid 0 so read_active_hkl does not query the console client thread.
        assert_eq!(resolve_console_input_target(conhost, 0), (conhost, 0));

        // External target read failure keeps last known non-zero HKL, or 0 if none exists.
        assert_eq!(pick_external_hkl(Some(0x042A_042A), 0x0409_0409), 0x042A_042A);
        assert_eq!(pick_external_hkl(None, 0x0409_0409), 0x0409_0409);
        assert_eq!(pick_external_hkl(Some(0), 0x0409_0409), 0x0409_0409);
        assert_eq!(pick_external_hkl(None, 0), 0);
        assert_eq!(pick_external_hkl(Some(0), 0), 0);

        // Building a snapshot when active_hkl == 0 displays the first layout without
        // mutating the caller's confirmed HKL tracking.
        let mut cache = LayoutMetadataCache::default();
        let state = build_layout_state(0, vec![0x0409_0409, 0x042A_042A], &mut cache);
        assert_eq!(state.active_hkl, 0x0409_0409);
        assert_eq!(state.layouts.len(), 2);
    }

    #[test]
    fn live_windows_layout_snapshot_resolves_active_and_list() {
        let state = read_keyboard_layout_state();
        assert_ne!(state.active_hkl, 0, "Windows session should report an active HKL");
        assert!(!state.short_label.is_empty(), "Active layout should have a short label");
        assert!(!state.language_name.is_empty(), "Active layout should have a language name");
        assert!(!state.layouts.is_empty(), "Session should enumerate at least one layout");
    }
}
