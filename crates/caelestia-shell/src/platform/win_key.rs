//! Lets a tap of the Windows key open something of ours instead of the Start menu.
//!
//! Shortcuts such as Win+E keep working: only a tap of the key alone counts.
//! The hook has a thread of its own, so a busy UI never holds up typing.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, SetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, PeekMessageW, PostThreadMessageW, SetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT,
    LLKHF_UP, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT,
};

use caelestia_core::state::ShellEvent;

use crate::event_bus::EventSender;

/// Name of the action the shell gets for a tap.
pub const ACTION: &str = "windows_key";
/// Marks input of this program, which the hook leaves alone.
pub const OWN_INPUT: usize = 0xCAE1_E57A;
/// A key no keyboard has. Pressed inside the tap, it keeps the Start menu closed.
const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// Off while nothing could be shown; the Start menu opens then as usual.
static USABLE: AtomicBool = AtomicBool::new(false);

pub fn set_usable(usable: bool) {
    USABLE.store(usable, Ordering::Relaxed);
}

/// Follows the Windows key to tell a tap from a shortcut.
#[derive(Default)]
struct Tap {
    alone: Option<u32>,
}

impl Tap {
    /// Takes one key event, and says whether it ends a tap. `others` is whether a
    /// modifier or the other Windows key is down, `repeat` whether this key already was.
    fn on(&mut self, key: u32, up: bool, repeat: bool, others: bool) -> bool {
        let windows = key == VK_LWIN.0 as u32 || key == VK_RWIN.0 as u32;
        match (windows, up) {
            (true, true) => self.alone.take() == Some(key),
            (true, false) if repeat => false,
            (true, false) => {
                self.alone = (!others).then_some(key);
                false
            }
            // Letting go of a key that was down before changes nothing.
            (false, true) => false,
            (false, false) => {
                self.alone = None;
                false
            }
        }
    }
}

struct Listener {
    tap: Tap,
    events: EventSender,
}

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// Brings a window of ours to the front. Windows allows that only after input, which
/// a tap the hook took away does not count as, so this may add a key press of its own.
pub fn take_focus(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            SendInput(&[input(NO_KEY, KEYBD_EVENT_FLAGS(0)), input(NO_KEY, KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = SetFocus(Some(hwnd));
    }
}

fn input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, dwExtraInfo: OWN_INPUT, ..Default::default() } },
    }
}

/// Ends the tap for Windows with a key press inside it, which makes it a shortcut.
fn finish_quietly(key: VIRTUAL_KEY) -> bool {
    let inputs = [
        input(NO_KEY, KEYBD_EVENT_FLAGS(0)),
        input(NO_KEY, KEYEVENTF_KEYUP),
        input(key, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
    ];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if event.dwExtraInfo != OWN_INPUT {
            let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
            let key = VIRTUAL_KEY(event.vkCode as u16);
            let others = || {
                let twin = if key == VK_LWIN { VK_RWIN } else { VK_LWIN };
                [VK_CONTROL, VK_MENU, VK_SHIFT, twin].into_iter().any(down)
            };
            let taken = LISTENER.with(|l| {
                let Ok(mut l) = l.try_borrow_mut() else { return false };
                let Some(l) = l.as_mut() else { return false };
                let tapped = l.tap.on(event.vkCode, event.flags.contains(LLKHF_UP), down(key), others());
                tapped && USABLE.load(Ordering::Relaxed) && finish_quietly(key) && {
                    l.events.send(ShellEvent::HotkeyTriggered(ACTION.into()));
                    true
                }
            });
            if taken {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Listens until it is dropped.
pub struct WinKey(u32);

impl WinKey {
    pub fn listen(events: EventSender) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("windows-key".into()).spawn(move || unsafe {
            LISTENER.with(|l| *l.borrow_mut() = Some(Listener { tap: Tap::default(), events }));
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            let mut msg = MSG::default();
            // Makes the message queue, so the message that ends the thread cannot get lost.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let module = GetModuleHandleW(None).unwrap_or_default();
            let Ok(installed) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(module.into()), 0) else { return };
            let _ = tx.send(GetCurrentThreadId());
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
            let _ = UnhookWindowsHookEx(installed);
        }).ok()?;
        rx.recv().ok().map(Self)
    }
}

impl Drop for WinKey {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u32 = VK_LWIN.0 as u32;
    const E: u32 = b'E' as u32;

    #[test]
    fn only_a_tap_of_the_key_alone_counts() {
        let mut tap = Tap::default();
        assert!(!tap.on(WIN, false, false, false));
        assert!(!tap.on(WIN, false, true, false), "holding it repeats");
        assert!(tap.on(WIN, true, true, false));
        assert!(!tap.on(WIN, true, true, false), "a second release is not a second tap");
        // Win+E, with either key let go first.
        for ups in [[E, WIN], [WIN, E]] {
            tap.on(WIN, false, false, false);
            tap.on(E, false, false, false);
            assert!(!ups.map(|key| tap.on(key, true, true, false)).contains(&true));
        }
        tap.on(WIN, false, false, true);
        assert!(!tap.on(WIN, true, true, true), "Ctrl+Win and the like are not taps");
    }

    #[test]
    fn a_release_lost_to_the_lock_screen_does_not_break_the_next_tap() {
        let mut tap = Tap::default();
        tap.on(WIN, false, false, false);
        tap.on(b'L' as u32, false, false, false);
        tap.on(WIN, false, false, false);
        assert!(tap.on(WIN, true, true, false));
    }
}
