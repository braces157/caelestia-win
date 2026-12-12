//! Direct in-process Rust WinRT `UserNotificationListener` service.
//! Replaces the PowerShell/WPF `NotificationPopup.ps1` host with event-driven
//! `NotificationChanged` callbacks + async `GetNotificationsAsync(Toast)` + `RemoveNotification`.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use windows::core::HSTRING;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{NotificationKinds, UserNotificationChangedEventArgs};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::event_bus::EventSender;
use caelestia_core::state::{NotificationItem, ShellEvent};

pub enum NotifCommand {
    Refresh,
    Dismiss(u32),
    ClearAll,
}

#[derive(Clone)]
pub struct NotificationController {
    tx: Sender<NotifCommand>,
}

impl NotificationController {
    pub fn refresh(&self) {
        let _ = self.tx.send(NotifCommand::Refresh);
    }
    pub fn dismiss(&self, id: u32) {
        let _ = self.tx.send(NotifCommand::Dismiss(id));
    }
    pub fn clear_all(&self) {
        let _ = self.tx.send(NotifCommand::ClearAll);
    }
}

pub fn spawn_notification_service(sender: EventSender) -> NotificationController {
    let (tx, rx) = mpsc::channel();
    let tx_clone = tx.clone();
    thread::Builder::new()
        .name("winrt-notifs".into())
        .spawn(move || notif_thread(sender, tx_clone, rx))
        .ok();
    NotificationController { tx }
}

fn notif_thread(sender: EventSender, tx: Sender<NotifCommand>, rx: Receiver<NotifCommand>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(listener) = UserNotificationListener::Current() else {
        return;
    };
    if listener.GetAccessStatus().ok() != Some(UserNotificationListenerAccessStatus::Allowed) {
        // Attempt one non-blocking status check; do not crash if denied
        return;
    }

    let tx_ev = tx.clone();
    let _ = listener.NotificationChanged(&TypedEventHandler::<
        UserNotificationListener,
        UserNotificationChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_ev.send(NotifCommand::Refresh);
        Ok(())
    }));

    let mut seen_ids: HashSet<u32> = HashSet::new();
    let mut initial_loaded = false;
    let _ = tx.send(NotifCommand::Refresh);

    while let Ok(cmd) = rx.recv() {
        match cmd {
            NotifCommand::Dismiss(id) => {
                let _ = listener.RemoveNotification(id);
                let _ = tx.send(NotifCommand::Refresh);
            }
            NotifCommand::ClearAll => {
                if let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) {
                    if let Ok(list) = op.get() {
                        for n in list {
                            if let Ok(id) = n.Id() {
                                let _ = listener.RemoveNotification(id);
                            }
                        }
                    }
                }
                let _ = tx.send(NotifCommand::Refresh);
            }
            NotifCommand::Refresh => {
                let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else {
                    continue;
                };
                let Ok(list) = op.get() else {
                    continue;
                };

                let mut items: Vec<(i64, NotificationItem)> = Vec::new();
                for n in list {
                    let Ok(id) = n.Id() else { continue };
                    let app_name = n
                        .AppInfo()
                        .and_then(|ai| ai.DisplayInfo())
                        .and_then(|di| di.DisplayName())
                        .map(|h| h.to_string())
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Notification".into());
                    let creation = n.CreationTime().map(|t| t.UniversalTime).unwrap_or(0);

                    let mut texts: Vec<String> = Vec::new();
                    if let Ok(notif) = n.Notification() {
                        if let Ok(vis) = notif.Visual() {
                            if let Ok(binding) = vis.GetBinding(&HSTRING::from("ToastGeneric")) {
                                if let Ok(els) = binding.GetTextElements() {
                                    for el in els {
                                        if let Ok(t) = el.Text() {
                                            let s = t.to_string();
                                            if !s.is_empty() {
                                                texts.push(s);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let title = texts.first().cloned().unwrap_or_else(|| app_name.clone());
                    let body = if texts.len() > 1 {
                        texts[1..].join(" ")
                    } else {
                        String::new()
                    };

                    items.push((
                        creation,
                        NotificationItem {
                            id,
                            app_name,
                            title,
                            body,
                            time_label: format_filetime_hm(creation),
                        },
                    ));
                }

                // Newest first
                items.sort_by(|a, b| b.0.cmp(&a.0));
                let items: Vec<NotificationItem> = items.into_iter().map(|(_, i)| i).collect();

                let mut newest_toast = None;
                if initial_loaded {
                    for it in &items {
                        if !seen_ids.contains(&it.id) {
                            newest_toast = Some(it.clone());
                            break;
                        }
                    }
                }
                seen_ids.clear();
                for it in &items {
                    seen_ids.insert(it.id);
                }
                initial_loaded = true;

                sender.send(ShellEvent::NotificationsUpdated { items, newest_toast });
            }
        }
    }
}

fn format_filetime_hm(universal_time_100ns: i64) -> String {
    if universal_time_100ns <= 0 {
        return String::new();
    }
    unsafe {
        let ft = windows::Win32::Foundation::FILETIME {
            dwLowDateTime: (universal_time_100ns as u64 & 0xFFFF_FFFF) as u32,
            dwHighDateTime: ((universal_time_100ns as u64) >> 32) as u32,
        };
        let mut local_ft = windows::Win32::Foundation::FILETIME::default();
        let mut st = windows::Win32::Foundation::SYSTEMTIME::default();
        if windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&ft, &mut local_ft).is_ok()
            && windows::Win32::System::Time::FileTimeToSystemTime(&local_ft, &mut st).is_ok()
        {
            return format!("{:02}:{:02}", st.wHour, st.wMinute);
        }
    }
    String::new()
}
