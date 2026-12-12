//! Hot-reloaded config loader & zero-polling `ReadDirectoryChangesW` watcher.
//! Reads `%APPDATA%\caelestia-win\config.toml` (or `.json`); creates default
//! config once on first run and performs zero steady-state disk writes.

use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::event_bus::EventSender;
use caelestia_core::config::ShellConfig;
use caelestia_core::state::ShellEvent;

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("caelestia-win")
}

pub fn config_file_path() -> PathBuf {
    let dir = config_dir();
    let json = dir.join("config.json");
    if json.exists() {
        json
    } else {
        dir.join("config.toml")
    }
}

pub fn load_or_create_config() -> ShellConfig {
    let dir = config_dir();
    let path = config_file_path();
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(cfg) = ShellConfig::parse_str(&content) {
            return cfg;
        }
    }
    let cfg = ShellConfig::default();
    if !path.exists() {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(&path, cfg.to_pretty_toml());
    }
    cfg
}

pub fn spawn_config_watcher(sender: EventSender) {
    let dir = config_dir();
    let _ = fs::create_dir_all(&dir);
    thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let dir_h = HSTRING::from(dir.as_os_str());
            let Ok(handle) = (unsafe {
                CreateFileW(
                    &dir_h,
                    FILE_LIST_DIRECTORY.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS,
                    None,
                )
            }) else {
                return;
            };
            let mut buf = [0u8; 4096];
            loop {
                let mut returned = 0u32;
                let ok = unsafe {
                    ReadDirectoryChangesW(
                        handle,
                        buf.as_mut_ptr() as *mut c_void,
                        buf.len() as u32,
                        false,
                        FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE,
                        Some(&mut returned),
                        None,
                        None,
                    )
                };
                if ok.is_err() {
                    break;
                }
                // Brief debounce for atomic editor saves
                thread::sleep(Duration::from_millis(80));
                let path = config_file_path();
                if let Ok(content) = fs::read_to_string(&path) {
                    if let Ok(cfg) = ShellConfig::parse_str(&content) {
                        sender.send(ShellEvent::ConfigReloaded(Box::new(cfg)));
                    }
                }
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
        })
        .ok();
}
