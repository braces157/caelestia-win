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
    // The console control callback can run on a system-created thread.  AppBars
    // and their windows must be removed by the thread that owns the windows, so
    // only signal the UI loop here and let its normal teardown do the cleanup.
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    true.into()
}

/// Installs a panic hook and a Win32 console/shutdown control handler.
pub fn install_safety_hooks() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev(info);
    }));
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}
