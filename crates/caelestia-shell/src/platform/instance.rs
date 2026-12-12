use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, Result};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::CreateMutexW;

pub static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Option<Self>> {
        let h = unsafe { CreateMutexW(None, false, w!("Local\\CaelestiaWinShellSingleInstance"))? };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(h);
            }
            return Ok(None);
        }
        Ok(Some(Self { handle: h }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> windows::core::BOOL {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    // Immediately clean up all registered AppBars even if process is terminated by Ctrl+C / logoff
    crate::platform::appbar::emergency_remove_all_appbars();
    true.into()
}

/// Installs both a panic hook (which runs even under `panic = "abort"`) and a
/// Win32 console/shutdown control handler to guarantee zero orphaned AppBars.
pub fn install_safety_hooks() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::platform::appbar::emergency_remove_all_appbars();
        prev(info);
    }));
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}
