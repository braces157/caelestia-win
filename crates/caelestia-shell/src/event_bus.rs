use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};

use caelestia_core::state::ShellEvent;

pub(crate) struct WakeHandle(isize);

impl WakeHandle {
    pub(crate) fn raw(&self) -> isize {
        self.0
    }
}

impl Drop for WakeHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(HANDLE(self.0 as *mut _));
        }
    }
}

#[derive(Clone)]
pub struct EventSender {
    tx: SyncSender<ShellEvent>,
    wake_event: Arc<WakeHandle>,
}

impl EventSender {
    /// Wakes the UI thread without an event.
    pub fn wake(&self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.wake_event.0 as *mut _));
        }
    }

    pub fn send(&self, ev: ShellEvent) {
        self.try_send(ev);
    }

    pub fn try_send(&self, ev: ShellEvent) -> bool {
        let sent = self.tx.try_send(ev).is_ok();
        unsafe {
            let _ = SetEvent(HANDLE(self.wake_event.0 as *mut _));
        }
        sent
    }

    /// Blocking send for off-thread workers whose result must not be dropped if the queue is full.
    pub fn send_blocking(&self, ev: ShellEvent) -> bool {
        let sent = self.tx.send(ev).is_ok();
        unsafe {
            let _ = SetEvent(HANDLE(self.wake_event.0 as *mut _));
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
            sender: EventSender { tx, wake_event: Arc::new(WakeHandle(h.0 as isize)) },
        })
    }

    pub fn sender(&self) -> EventSender {
        self.sender.clone()
    }

    pub fn wake_handle(&self) -> HANDLE {
        HANDLE(self.sender.wake_event.0 as *mut _)
    }

    pub(crate) fn wake_handle_ref(&self) -> Arc<WakeHandle> {
        Arc::clone(&self.sender.wake_event)
    }

    pub fn drain(&self, out: &mut Vec<ShellEvent>) {
        unsafe {
            let _ = ResetEvent(self.wake_handle());
        }
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
    }
}
