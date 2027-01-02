//! Opt-in hiding of the Windows taskbar while the bar is on.
//!
//! Explorer keeps running: the AppBar and tray code depend on it. The user's
//! original auto-hide state is written to a marker file before anything
//! changes, and a small guard process puts the taskbar back if the shell dies.

use std::mem::size_of;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, ReleaseMutex, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, IsWindowVisible, ShowWindowAsync, SW_HIDE, SW_SHOWNA,
};

use crate::platform::appbar::explorer_shell_responsive;
use crate::services::config_watch::config_dir;
use crate::services::tray::find_explorer_tray;

pub const GUARD_FLAG: &str = "--taskbar-guard";

static HIDDEN: AtomicBool = AtomicBool::new(false);
static GUARDED: AtomicBool = AtomicBool::new(false);

fn marker_path() -> PathBuf {
    config_dir().join("windows-taskbar.state")
}

/// `<pid that hid it> <original ABM state>`
fn parse_marker(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split_whitespace();
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn read_marker() -> Option<(u32, u32)> {
    parse_marker(&std::fs::read_to_string(marker_path()).ok()?)
}

/// Replaces the record in one step, so there is a whole one at any moment.
fn write_marker(path: &Path, (owner, state): (u32, u32)) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let staging = path.with_extension("state.new");
    let mut file = std::fs::File::create(&staging)?;
    write!(file, "{owner} {state}")?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&staging, path)
}

/// Held while the record is read and changed, so the guard of an old shell
/// cannot delete what a new one has just written.
struct RecordLock(HANDLE);

impl RecordLock {
    fn take() -> Option<Self> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\CaelestiaWinTaskbarRecord")).ok()?;
            let lock = Self(mutex);
            // Nobody holds it for long. One left behind by a crash counts as free.
            matches!(WaitForSingleObject(mutex, 5000), WAIT_OBJECT_0 | WAIT_ABANDONED).then_some(lock)
        }
    }
}

impl Drop for RecordLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn taskbars() -> Vec<HWND> {
    let mut found: Vec<HWND> = find_explorer_tray(HWND::default()).into_iter().collect();
    let mut last = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, last, w!("Shell_SecondaryTrayWnd"), None) } {
        if hwnd.is_invalid() {
            break;
        }
        found.push(hwnd);
        last = Some(hwnd);
    }
    found
}

fn appbar_state(set: Option<u32>) -> u32 {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: find_explorer_tray(HWND::default()).unwrap_or_default(),
        ..Default::default()
    };
    unsafe {
        match set {
            Some(state) => {
                data.lParam = LPARAM(state as isize);
                SHAppBarMessage(ABM_SETSTATE, &mut data) as u32
            }
            None => SHAppBarMessage(ABM_GETSTATE, &mut data) as u32,
        }
    }
}

/// Hides every Explorer taskbar. Call it while our tray proxy is stopped, so
/// the shell message reaches Explorer. Returns false when Explorer is not ready
/// and it is worth trying again later.
pub fn hide() -> bool {
    // A hung Explorer would block the shell messages, and could not tell the original state.
    if taskbars().is_empty() || !explorer_shell_responsive() {
        return false;
    }
    let Some(_lock) = RecordLock::take() else { return false };
    // A marker left by a crash holds the real original state; keep it.
    let marker = read_marker();
    let original = marker.map_or_else(|| appbar_state(None), |(_, state)| state);
    let record = (std::process::id(), original);
    if marker != Some(record) && write_marker(&marker_path(), record).is_err() {
        return true; // Without a record there would be no safe way back.
    }
    if !GUARDED.load(Ordering::Acquire) {
        let guard = std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe).args([GUARD_FLAG, &std::process::id().to_string()]).spawn());
        if guard.is_err() {
            let _ = std::fs::remove_file(marker_path());
            return true;
        }
        GUARDED.store(true, Ordering::Release);
    }
    HIDDEN.store(true, Ordering::Release);
    // Auto-hide gives its strip of the work area back.
    appbar_state(Some(original | ABS_AUTOHIDE));
    reassert();
    true
}

/// Explorer shows its taskbar again for some events; hide it once more.
pub fn reassert() {
    if !HIDDEN.load(Ordering::Acquire) {
        return;
    }
    for hwnd in taskbars() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }
}

pub fn is_hidden() -> bool {
    HIDDEN.load(Ordering::Acquire)
}

/// Puts the taskbar back as it was, if this or an earlier run hid it. Returns
/// false when that has to be tried again.
pub fn restore() -> bool {
    HIDDEN.store(false, Ordering::Release);
    restore_for(None)
}

/// Restores what `owner` hid, or whoever did for `None`. Returns false when that
/// has to wait for Explorer to have a taskbar and to answer.
fn restore_for(owner: Option<u32>) -> bool {
    let Some(_lock) = RecordLock::take() else { return false };
    let Some((_, original)) = read_marker().filter(|(by, _)| owner.is_none_or(|owner| owner == *by)) else { return true };
    let bars = taskbars();
    if bars.is_empty() || !explorer_shell_responsive() {
        return false; // Keep the marker until there is a taskbar to restore.
    }
    for hwnd in bars {
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOWNA);
        }
    }
    appbar_state(Some(original));
    let _ = std::fs::remove_file(marker_path());
    true
}

/// Body of the guard process: waits for the shell to end, then cleans up after
/// it unless it already did, or a newer shell has taken over.
pub fn run_guard(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
    // Explorer may be gone as well, and then needs a moment to come back.
    for _ in 0..1800 {
        if restore_for(Some(pid)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_marker, write_marker};

    #[test]
    fn a_new_record_replaces_the_old_one_whole() {
        let dir = std::env::temp_dir().join(format!("caelestia-marker-{}", std::process::id()));
        let path = dir.join("windows-taskbar.state");
        for record in [(12, 2), (345678, 3)] {
            write_marker(&path, record).unwrap();
            assert_eq!(parse_marker(&std::fs::read_to_string(&path).unwrap()), Some(record));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn marker_needs_both_the_owner_and_the_state() {
        assert_eq!(parse_marker("1234 2"), Some((1234, 2)));
        assert_eq!(parse_marker("1234"), None);
        assert_eq!(parse_marker("x 1"), None);
    }
}
