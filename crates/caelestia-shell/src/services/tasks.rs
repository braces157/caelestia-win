//! Native taskbar window list: event-driven, no polling and no window manager.
//! Also resolves app icons and performs the actions of the `tasks` module.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, MonitorFromWindow, ReleaseDC, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    GetCurrentThreadId,
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_LWIN,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, IShellItem, IShellItemArray,
    IShellItemImageFactory, IShellLinkW, SHCreateShellItemArrayFromShellItem, SHCreateItemFromParsingName, ShellExecuteW, ShellLink,
    SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, RegisterClassW, RegisterShellHookWindow,
    RegisterWindowMessageW, WNDCLASSW, WS_POPUP, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, SetForegroundWindow, ShowWindowAsync,
    TranslateMessage, CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GA_ROOT,
    GA_ROOTOWNER, GWL_EXSTYLE, GW_OWNER, MSG, MWMO_INPUTAVAILABLE, OBJID_WINDOW, PM_REMOVE,
    QS_ALLINPUT, SC_CLOSE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WINEVENT_OUTOFCONTEXT,
    PostThreadMessageW, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_SYSCOMMAND, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use caelestia_core::motionwm::MotionWmWindow;
use caelestia_core::state::{SharedBitmap, ShellEvent};
use caelestia_core::tasks::{TaskWindow, APPS_FOLDER};

use crate::event_bus::EventSender;

/// Apps rename and shuffle windows in bursts; one scan covers a burst.
const SETTLE: Duration = Duration::from_millis(50);
const ICON_PX: i32 = 64;

/// `HSHELL_FLASH`: a window asked for attention.
const SHELL_FLASH: usize = 0x8006;

thread_local! {
    static FLASHED: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    static SHELL_MESSAGE: Cell<u32> = const { Cell::new(0) };
    static DIRTY: Cell<bool> = const { Cell::new(true) };
}

fn wide_str(buf: &[u16], len: usize) -> String {
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    wide_str(&buf, len)
}

unsafe extern "system" fn shell_hook_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != 0 && msg == SHELL_MESSAGE.with(Cell::get) {
        if wparam.0 == SHELL_FLASH {
            FLASHED.with(|f| f.borrow_mut().insert(lparam.0));
            DIRTY.with(|d| d.set(true));
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// A hidden window through which Windows reports flashing taskbar buttons.
fn listen_for_flashes() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(shell_hook_proc),
            hInstance: module.into(),
            lpszClassName: w!("CaelestiaTaskHook"),
            ..Default::default()
        };
        RegisterClassW(&class);
        SHELL_MESSAGE.with(|m| m.set(RegisterWindowMessageW(w!("SHELLHOOK"))));
        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW, w!("CaelestiaTaskHook"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None,
        ) {
            let _ = RegisterShellHookWindow(hwnd);
        }
    }
}

/// What decides whether a window gets a taskbar button, as for Alt+Tab.
#[derive(Clone, Copy)]
struct Traits {
    visible: bool,
    cloaked: bool,
    owned: bool,
    ex_style: u32,
}

fn belongs_on_taskbar(t: Traits, class: &str, title: &str) -> bool {
    let app = t.ex_style & WS_EX_APPWINDOW.0 != 0;
    t.visible
        && !t.cloaked
        && (app || (!t.owned && t.ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0))
        && !title.is_empty()
        && !matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow")
}

fn monitor_name(hwnd: HWND) -> String {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
            return String::new();
        }
    }
    let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
    wide_str(&info.szDevice, len)
}

/// The app id a UWP frame window carries; its process is always ApplicationFrameHost.
fn window_app_id(hwnd: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        if value.vt() != VT_LPWSTR {
            return None;
        }
        let text = value.to_string();
        (!text.is_empty()).then_some(text)
    }
}

/// `(launch target, process name)` of a window.
fn identify(hwnd: HWND, pid: u32, class: &str) -> (String, String) {
    if class == "ApplicationFrameWindow"
        && let Some(id) = window_app_id(hwnd)
    {
        let target = format!("{APPS_FOLDER}{id}");
        let name = caelestia_core::tasks::target_name(&target);
        return (target, name);
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), String::new());
        };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let path = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len)
            .map(|()| wide_str(&path, len as usize))
            .unwrap_or_default();
        // Packaged apps live in a protected, versioned folder and only start by id.
        let mut id = [0u16; 256];
        let mut id_len = id.len() as u32;
        let packaged = GetApplicationUserModelId(process, &mut id_len, Some(PWSTR(id.as_mut_ptr()))).is_ok() && id_len > 1;
        let _ = CloseHandle(process);
        let name = path.rsplit('\\').next().unwrap_or("");
        let name = name.strip_suffix(".exe").unwrap_or(name).to_string();
        let target = if packaged { format!("{APPS_FOLDER}{}", wide_str(&id, id_len as usize - 1)) } else { path };
        (target, name)
    }
}

#[derive(Default)]
struct Scanner {
    /// Windows already identified, with the order they appeared in.
    known: HashMap<isize, Known>,
    next_order: u64,
    focus_clock: u64,
    focused: isize,
}

struct Known {
    pid: u32,
    class: String,
    target: String,
    process_name: String,
    order: u64,
    last_focus: u64,
}

impl Scanner {
    fn scan(&mut self) -> Vec<TaskWindow> {
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            unsafe { &mut *(data.0 as *mut Vec<HWND>) }.push(hwnd);
            true.into()
        }
        let mut handles: Vec<HWND> = Vec::with_capacity(256);
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut handles as *mut _ as isize));
        }
        let own = std::process::id();
        let foreground = unsafe {
            let fg = GetForegroundWindow();
            // A dialog focuses the button of the window that owns it, unless it has its own.
            if fg.is_invalid() || eligible(fg, own).is_some() { fg } else { GetAncestor(fg, GA_ROOTOWNER) }
        };
        let mut out = Vec::new();
        for hwnd in handles {
            let Some((pid, class, title)) = eligible(hwnd, own) else { continue };
            let raw = hwnd.0 as isize;
            // Handles are reused, so a different process or class means a different window.
            if self.known.get(&raw).is_none_or(|k| k.pid != pid || k.class != class) {
                let (target, process_name) = identify(hwnd, pid, &class);
                self.next_order += 1;
                self.known.insert(raw, Known { pid, class: class.clone(), target, process_name, order: self.next_order, last_focus: 0 });
            }
            let Some(known) = self.known.get_mut(&raw) else { continue };
            // A frame can get its app id just after it appears.
            if class == "ApplicationFrameWindow" && !known.target.starts_with(APPS_FOLDER) {
                (known.target, known.process_name) = identify(hwnd, pid, &class);
            }
            let focused = hwnd == foreground;
            if focused && self.focused != raw {
                self.focus_clock += 1;
                known.last_focus = self.focus_clock;
                self.focused = raw;
            }
            let attention = FLASHED.with(|f| {
                let mut flashed = f.borrow_mut();
                if focused { flashed.remove(&raw); }
                flashed.contains(&raw)
            });
            out.push((known.order, TaskWindow {
                hwnd: raw as u64,
                title,
                target: known.target.clone(),
                process_name: known.process_name.clone(),
                class_name: class,
                monitor: monitor_name(hwnd),
                minimized: unsafe { IsIconic(hwnd) }.as_bool(),
                focused,
                attention,
                last_focus: known.last_focus,
            }));
        }
        if !out.iter().any(|(_, w)| w.focused) {
            self.focused = 0;
        }
        // Keep the order of windows that are only hidden for now.
        self.known.retain(|&raw, _| unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool());
        FLASHED.with(|f| f.borrow_mut().retain(|raw| self.known.contains_key(raw)));
        out.sort_by_key(|(order, _)| *order);
        out.into_iter().map(|(_, w)| w).collect()
    }
}

fn eligible(hwnd: HWND, own_pid: u32) -> Option<(u32, String, String)> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid == own_pid {
            return None;
        }
        let mut title = [0u16; 512];
        let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
        if len == 0 {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), size_of::<u32>() as u32);
        let traits = Traits {
            visible: true,
            cloaked: cloaked != 0,
            owned: GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()),
            ex_style: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
        };
        let (class, title) = (class_name(hwnd), wide_str(&title, len));
        belongs_on_taskbar(traits, &class, &title).then_some((pid, class, title))
    }
}

static WATCHER: AtomicU32 = AtomicU32::new(0);
/// Asks the watcher to look again.
const RESCAN: u32 = WM_APP + 1;

/// Looks at the windows again, for changes the watcher gets no event for.
pub fn rescan() {
    let thread = WATCHER.load(Ordering::Acquire);
    if thread != 0 {
        unsafe { let _ = PostThreadMessageW(thread, RESCAN, WPARAM(0), LPARAM(0)); }
    }
}

/// Watches windows on its own thread and reports the list whenever it changes.
pub fn spawn_task_service(sender: EventSender) {
    unsafe extern "system" fn changed(
        _: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32,
    ) {
        if hwnd.is_invalid() || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
            return;
        }
        // Destroyed windows have no ancestor any more; child windows never matter.
        if event >= EVENT_OBJECT_DESTROY && event != EVENT_OBJECT_DESTROY && unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
            return;
        }
        DIRTY.with(|d| d.set(true));
    }

    let run = move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for (min, max) in [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ] {
                // The hooks live as long as this thread, which lives as long as the shell.
                let _ = SetWinEventHook(min, max, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            }
        }
        listen_for_flashes();
        WATCHER.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
        let mut scanner = Scanner::default();
        let mut last: Option<Vec<TaskWindow>> = None;
        let mut due: Option<Instant> = None;
        loop {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.hwnd.is_invalid() && msg.message == RESCAN {
                        DIRTY.with(|d| d.set(true));
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let now = Instant::now();
            if DIRTY.with(|d| d.take()) {
                // Not pushed back by later events, so constant renaming cannot starve it.
                due.get_or_insert(now + SETTLE);
            }
            if due.is_some_and(|at| now >= at) {
                due = None;
                let windows = scanner.scan();
                if last.as_ref() != Some(&windows) {
                    if !sender.send_blocking(ShellEvent::TaskWindowsUpdated(windows.clone())) {
                        return;
                    }
                    last = Some(windows);
                }
            }
            let wait = due.map_or(u32::MAX, |at| at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1);
            unsafe {
                MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    };
    let _ = std::thread::Builder::new().name("task-windows".into()).spawn(run);
}

/// The focused window in the form the rest of the shell expects from MotionWM,
/// so the window module also works without a window manager.
pub fn focused_window(windows: &[TaskWindow]) -> Option<MotionWmWindow> {
    let w = windows.iter().find(|w| w.focused)?;
    Some(MotionWmWindow {
        id: format!("native-{}", w.hwnd),
        handle: w.hwnd,
        title: w.title.clone(),
        process_name: w.process_name.clone(),
        class_name: w.class_name.clone(),
        has_focus: true,
        is_fullscreen: false,
    })
}

// ============================================================================
// Icons
// ============================================================================

/// Loads icons off the UI thread, answering every request exactly once.
pub fn spawn_task_icons(sender: EventSender) -> Sender<String> {
    let (tx, rx) = channel::<String>();
    let run = move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        while let Ok(target) = rx.recv() {
            let icon = target_icon(&target).map(SharedBitmap::new);
            if !sender.send_blocking(ShellEvent::TaskIconReady { target, icon }) {
                return;
            }
        }
    };
    let _ = std::thread::Builder::new().name("task-icons".into()).spawn(run);
    tx
}

/// The pinned path, or the newest version folder when an update replaced it.
fn resolve_path(target: &str) -> String {
    let path = std::path::Path::new(target);
    if target.starts_with(APPS_FOLDER) || path.exists() {
        return target.to_string();
    }
    let newest = || {
        let (file, above) = (path.file_name()?, path.parent()?.parent()?);
        std::fs::read_dir(above)
            .ok()?
            .flatten()
            .map(|entry| entry.path().join(file))
            .filter(|p| caelestia_core::tasks::same_app(&p.to_string_lossy(), target) && p.is_file())
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
    };
    newest().map_or_else(|| target.to_string(), |p| p.to_string_lossy().into_owned())
}

fn is_shortcut(target: &str) -> bool {
    target.to_lowercase().ends_with(".lnk")
}

pub(crate) fn target_icon(target: &str) -> Option<(u32, u32, Vec<u8>)> {
    let path = resolve_path(target);
    if !path.starts_with(APPS_FOLDER) && !is_shortcut(&path) {
        let mut wide = [0u16; 260];
        let text: Vec<u16> = path.encode_utf16().collect();
        if text.len() < wide.len() {
            wide[..text.len()].copy_from_slice(&text);
            if let Some(icon) = super::system::executable_icon(&wide) {
                return Some(icon);
            }
        }
    }
    shell_icon(&path)
}

fn shell_icon(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let size = windows::Win32::Foundation::SIZE { cx: ICON_PX, cy: ICON_PX };
        let bitmap = factory.GetImage(size, SIIGBF_ICONONLY).ok()?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ICON_PX,
                biHeight: -ICON_PX,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (ICON_PX * ICON_PX * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bitmap, 0, ICON_PX as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bitmap.into());
        // The shell already returns premultiplied pixels, which is what Direct2D wants.
        (rows == ICON_PX && pixels.chunks_exact(4).any(|p| p[3] != 0))
            .then_some((ICON_PX as u32, ICON_PX as u32, pixels))
    }
}

// ============================================================================
// Actions
// ============================================================================

fn handle(hwnd: u64) -> HWND {
    HWND(hwnd as *mut c_void)
}

/// Brings a window forward. Called for a click, which lets us set the foreground.
pub fn activate(hwnd: u64) {
    let hwnd = handle(hwnd);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn minimize(hwnd: u64) {
    unsafe {
        let _ = ShowWindowAsync(handle(hwnd), SW_MINIMIZE);
    }
}

/// Asks the window to close, as its own close button does, so it can still prompt to save.
pub fn close(hwnd: u64) {
    unsafe {
        let _ = PostMessageW(Some(handle(hwnd)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
    }
}

/// Command line arguments that open `files`, quoted the way Windows splits them.
fn file_arguments(files: &[String]) -> String {
    files.iter().map(|file| {
        // A backslash before the closing quote, as in "C:\\", would escape it.
        let end = if file.ends_with('\\') { "\\" } else { "" };
        format!("\"{file}{end}\"")
    }).collect::<Vec<_>>().join(" ")
}

/// Opens files with an app, whether or not it is already running.
pub fn open_files(target: &str, files: Vec<String>) {
    if target.is_empty() || files.is_empty() {
        return;
    }
    let target = target.to_string();
    let _ = std::thread::Builder::new().name("task-open".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Some(app_id) = target.strip_prefix(APPS_FOLDER) {
            // Store apps take files through activation, not a command line.
            let Ok(manager) = CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL) else { return };
            for file in &files {
                let items = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(file), None)
                    .and_then(|item| SHCreateShellItemArrayFromShellItem::<_, IShellItemArray>(&item));
                if let Ok(items) = items {
                    let _ = manager.ActivateForFile(&HSTRING::from(app_id), &items, w!("open"));
                }
            }
            return;
        }
        let path = resolve_path(&target);
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), &HSTRING::from(file_arguments(&files)), None, SW_SHOWNORMAL);
    });
}

/// Starts an app without blocking the bar.
pub fn launch(target: &str) {
    if target.is_empty() {
        return;
    }
    let target = target.to_string();
    let _ = std::thread::Builder::new().name("task-launch".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let path = resolve_path(&target);
        // A shortcut names its own folder.
        let folder = (!path.starts_with(APPS_FOLDER) && !is_shortcut(&path))
            .then(|| std::path::Path::new(&path).parent().map(|p| HSTRING::from(p.as_os_str())))
            .flatten()
            .unwrap_or_default();
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, &folder, SW_SHOWNORMAL);
    });
}

/// Runs typed text like the Run dialog: a program, folder or address, and arguments.
pub fn run_command(command: &str) {
    let (file, arguments) = split_command(command);
    let _ = std::thread::Builder::new().name("task-run".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let home = std::env::var_os("USERPROFILE").map(HSTRING::from).unwrap_or_default();
        ShellExecuteW(None, w!("open"), &HSTRING::from(file), &HSTRING::from(arguments), &home, SW_SHOWNORMAL);
    });
}

fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some((file, rest)) = command.strip_prefix('"').and_then(|rest| rest.split_once('"')) {
        return (file.into(), rest.trim().into());
    }
    // A path may contain spaces without being quoted.
    if std::path::Path::new(command).exists() {
        return (command.into(), String::new());
    }
    let (file, rest) = command.split_once(char::is_whitespace).unwrap_or((command, ""));
    (file.into(), rest.trim().into())
}

/// Opens the Start menu by tapping the Windows key.
pub fn open_start_menu() {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_LWIN, dwFlags: flags, dwExtraInfo: crate::platform::win_key::OWN_INPUT, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// Desktop apps pinned to the Windows taskbar. Needs COM on the calling thread.
pub fn windows_taskbar_pins() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let dir = std::path::PathBuf::from(appdata).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut links: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))).collect();
    links.sort();
    let kept = crate::services::config_watch::config_dir().join("pins");
    links.iter().filter_map(|link| link_target(link, &kept)).collect()
}

/// What to start for a pinned shortcut: its program, or a copy of the shortcut in
/// `kept` when it passes arguments, such as a browser profile or a web app.
/// Windows deletes the original when the app is unpinned there.
fn link_target(link: &std::path::Path, kept: &std::path::Path) -> Option<String> {
    let (path, arguments) = read_link(link)?;
    // File Explorer's own pin has no path.
    if path.is_empty() && link.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("File Explorer")) {
        return Some(format!(r"{}\explorer.exe", std::env::var("SystemRoot").ok()?));
    }
    if !path.to_lowercase().ends_with(".exe") || !std::path::Path::new(&path).is_file() {
        return None;
    }
    if arguments.is_empty() {
        return Some(path);
    }
    std::fs::create_dir_all(kept).ok()?;
    let name = link.file_stem()?.to_string_lossy();
    for n in 1..100 {
        // Another shortcut of that name is a pin of its own and must keep what it opens.
        let copy = kept.join(if n == 1 { format!("{name}.lnk") } else { format!("{name} ({n}).lnk") });
        if !copy.exists() {
            std::fs::copy(link, &copy).ok()?;
        } else if read_link(&copy).is_none_or(|(p, a)| !p.eq_ignore_ascii_case(&path) || a != arguments) {
            continue;
        }
        return Some(copy.to_string_lossy().into_owned());
    }
    None
}

/// Program and arguments of a shortcut.
fn read_link(link: &std::path::Path) -> Option<(String, String)> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link.as_os_str()), STGM_READ).ok()?;
        let mut path = [0u16; 1024];
        shell.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        let len = path.iter().position(|&c| c == 0)?;
        let path = wide_str(&path, len);
        // Long enough for any command line, as a cut one would start something else.
        let mut arguments = vec![0u16; 32768];
        shell.GetArguments(&mut arguments).ok()?;
        let len = arguments.iter().position(|&c| c == 0)?;
        Some((path, wide_str(&arguments, len)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_windows_follow_the_alt_tab_rules() {
        let normal = Traits { visible: true, cloaked: false, owned: false, ex_style: 0 };
        let ok = |t, class: &str| belongs_on_taskbar(t, class, "Title");
        assert!(ok(normal, "Chrome_WidgetWin_1"));
        assert!(!ok(Traits { visible: false, ..normal }, "X"));
        assert!(!ok(Traits { cloaked: true, ..normal }, "X"), "suspended Store apps and other desktops");
        assert!(!ok(Traits { owned: true, ..normal }, "#32770"), "dialogs");
        assert!(!ok(Traits { ex_style: WS_EX_TOOLWINDOW.0, ..normal }, "X"));
        assert!(ok(Traits { owned: true, ex_style: WS_EX_APPWINDOW.0, ..normal }, "X"), "asks for a button");
        assert!(!ok(normal, "Progman"));
        assert!(!belongs_on_taskbar(normal, "X", ""));
    }

    #[test]
    fn dropped_files_reach_the_app_as_separate_arguments() {
        let files = [r"C:\My files\a b.txt".to_string(), r"D:\".to_string(), r"C:\รูป\1.png".to_string()];
        let line = file_arguments(&files);
        // Let Windows itself split the line, as the started app will.
        let wide = HSTRING::from(format!("app.exe {line}"));
        let mut count = 0;
        let args: Vec<String> = unsafe {
            let list = windows::Win32::UI::Shell::CommandLineToArgvW(&wide, &mut count);
            (0..count as usize).map(|i| (*list.add(i)).to_string().unwrap()).collect()
        };
        assert_eq!(args[1..], files);
    }

    #[test]
    fn commands_split_into_program_and_arguments() {
        let split = |text: &str| { let (a, b) = split_command(text); format!("{a}|{b}") };
        assert_eq!(split("notepad  a.txt b"), "notepad|a.txt b");
        assert_eq!(split(r#""C:\My App\x.exe" -v"#), r"C:\My App\x.exe|-v");
        assert_eq!(split("cmd"), "cmd|");
        assert_eq!(split(r"C:\Program Files"), r"C:\Program Files|");
    }

    #[test]
    fn a_shortcut_with_arguments_is_kept_whole() {
        let base = std::env::temp_dir().join(format!("caelestia-links-{}", std::process::id()));
        let kept = base.join("pins");
        std::fs::create_dir_all(&base).unwrap();
        let program = std::env::current_exe().unwrap();
        let make = |name: &str, arguments: &str| unsafe {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shell.SetPath(&HSTRING::from(program.as_os_str())).unwrap();
            shell.SetArguments(&HSTRING::from(arguments)).unwrap();
            let link = base.join(name);
            shell.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(link.as_os_str()), true).unwrap();
            link
        };
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        let plain = link_target(&make("Plain.lnk", ""), &kept).unwrap();
        assert_eq!(std::fs::canonicalize(plain).unwrap(), std::fs::canonicalize(&program).unwrap());
        assert!(!kept.exists());
        let (work, home) = (make("Work.lnk", "--profile=work"), make("Home.lnk", "--profile=home"));
        let pins = [link_target(&work, &kept).unwrap(), link_target(&home, &kept).unwrap()];
        assert!(!caelestia_core::tasks::same_app(&pins[0], &pins[1]), "two profiles are two pins");
        // Importing again adds nothing, and a new pin of the same name leaves the old one alone.
        assert_eq!(link_target(&work, &kept).as_ref(), Some(&pins[0]));
        make("Work.lnk", "--profile=other");
        let other = link_target(&work, &kept).unwrap();
        assert!(!pins.contains(&other));
        assert_eq!(link_target(&work, &kept), Some(other));
        assert_eq!(read_link(std::path::Path::new(&pins[0])).unwrap().1, "--profile=work");
        // Unpinned in Windows, which takes the original away.
        std::fs::remove_file(work).unwrap();
        assert!(std::path::Path::new(&pins[0]).is_file());
        assert!(target_icon(&pins[0]).is_some());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_missing_pin_resolves_to_the_new_version_folder() {
        let base = std::env::temp_dir().join(format!("caelestia-pin-{}", std::process::id()));
        let new = base.join("app-1.0.2");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("App.exe"), b"").unwrap();
        let old = base.join("app-1.0.1").join("App.exe");
        assert_eq!(resolve_path(&old.to_string_lossy()), new.join("App.exe").to_string_lossy());
        let gone = base.join("plain").join("Other.exe").to_string_lossy().into_owned();
        assert_eq!(resolve_path(&gone), gone);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
