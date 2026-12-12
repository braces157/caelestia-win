use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

use caelestia_core::config::HotkeyConfig;

pub const HK_DASHBOARD: i32 = 1;
pub const HK_SESSION: i32 = 2;
pub const HK_NOTIFICATIONS: i32 = 3;
pub const HK_LAUNCHER: i32 = 4;

pub fn parse_hotkey(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    let mut mods = MOD_NOREPEAT;
    let mut vk: Option<u32> = None;

    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "alt" => mods |= MOD_ALT,
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            "space" => vk = Some(0x20),
            "tab" => vk = Some(0x09),
            "esc" | "escape" => vk = Some(0x1B),
            "enter" | "return" => vk = Some(0x0D),
            k if k.len() == 1 => {
                let ch = k.as_bytes()[0].to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() {
                    vk = Some(ch as u32);
                }
            }
            k if k.starts_with('f') => {
                if let Ok(n) = k[1..].parse::<u32>() {
                    if (1..=24).contains(&n) {
                        vk = Some(0x6F + n);
                    }
                }
            }
            _ => {}
        }
    }
    vk.map(|v| (mods, v))
}

pub fn register_all(hwnd: HWND, cfg: &HotkeyConfig) {
    unregister_all(hwnd);
    let pairs = [
        (HK_DASHBOARD, &cfg.dashboard),
        (HK_SESSION, &cfg.session),
        (HK_NOTIFICATIONS, &cfg.notifications),
        (HK_LAUNCHER, &cfg.launcher),
    ];
    for (id, spec) in pairs {
        if let Some((mods, vk)) = parse_hotkey(spec) {
            unsafe {
                let _ = RegisterHotKey(Some(hwnd), id, mods, vk);
            }
        }
    }
}

pub fn unregister_all(hwnd: HWND) {
    for id in [HK_DASHBOARD, HK_SESSION, HK_NOTIFICATIONS, HK_LAUNCHER] {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

pub fn hotkey_action_name(id: i32) -> Option<&'static str> {
    match id {
        HK_DASHBOARD => Some("dashboard"),
        HK_SESSION => Some("session"),
        HK_NOTIFICATIONS => Some("notifications"),
        HK_LAUNCHER => Some("launcher"),
        _ => None,
    }
}
