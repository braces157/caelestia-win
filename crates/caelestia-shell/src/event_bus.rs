use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};

use caelestia_core::state::ShellEvent;

#[derive(Clone)]
pub struct EventSender {
    tx: SyncSender<ShellEvent>,
    wake_event: isize,
}

impl EventSender {
    pub fn send(&self, ev: ShellEvent) {
        self.try_send(ev);
    }

    pub fn try_send(&self, ev: ShellEvent) -> bool {
        let sent = self.tx.try_send(ev).is_ok();
        unsafe {
            let _ = SetEvent(HANDLE(self.wake_event as *mut _));
        }
        sent
    }
}

pub struct EventBus {
    rx: Receiver<ShellEvent>,
    sender: EventSender,
}

impl EventBus {
    pub fn new(capacity: usize) -> windows::core::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(capacity);
        let h = unsafe { CreateEventW(None, true, false, None)? };
        Ok(Self {
            rx,
            sender: EventSender { tx, wake_event: h.0 as isize },
        })
    }

    pub fn sender(&self) -> EventSender {
        self.sender.clone()
    }

    pub fn wake_handle(&self) -> HANDLE {
        HANDLE(self.sender.wake_event as *mut _)
    }

    pub fn drain(&self, out: &mut Vec<ShellEvent>) {
        unsafe {
            let _ = ResetEvent(self.wake_handle());
        }
        loop {
            match self.rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
    }
}

impl Drop for EventBus {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.wake_handle());
        }
    }
}
