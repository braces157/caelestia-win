//! Every app in the Start menu, for the launcher, and how often each was used.

use std::collections::HashMap;
use std::path::PathBuf;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem, KF_FLAG_DEFAULT,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use caelestia_core::launcher::AppEntry;
use caelestia_core::state::ShellEvent;
use caelestia_core::tasks::APPS_FOLDER;

use crate::event_bus::EventSender;
use crate::services::audio::take_co_task_pwstr;
use crate::services::config_watch::config_dir;

fn history_path() -> PathBuf {
    config_dir().join("launcher-history.json")
}

fn read_history() -> HashMap<String, u32> {
    std::fs::read_to_string(history_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Counts a launch, so apps used often come first.
pub fn remember_launch(path: &str) {
    let mut history = read_history();
    *history.entry(path.to_string()).or_default() += 1;
    if let Ok(text) = serde_json::to_string_pretty(&history) {
        let _ = std::fs::write(history_path(), text);
    }
}

/// Lists the apps of the Start menu. Takes long enough to stay off the UI thread.
fn installed_apps() -> windows::core::Result<Vec<AppEntry>> {
    let history = read_history();
    let mut apps = Vec::new();
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            if items.Next(&mut next, None).is_err() {
                break;
            }
            let Some(item) = next[0].take() else { break };
            let text = |kind| item.GetDisplayName(kind).ok().and_then(|text| take_co_task_pwstr(text));
            let (Some(name), Some(id)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING)) else { continue };
            // Web links that installers leave in the Start menu are no apps.
            if id.starts_with("http:") || id.starts_with("https:") {
                continue;
            }
            let path = format!("{APPS_FOLDER}{id}");
            apps.push(AppEntry { launch_count: history.get(&path).copied().unwrap_or(0), name, path });
        }
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    Ok(apps)
}

pub fn load(sender: EventSender) {
    let _ = std::thread::Builder::new().name("app-list".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        match installed_apps() {
            Ok(apps) => {
                sender.send_blocking(ShellEvent::LauncherApps(apps));
            }
            Err(err) => {
                eprintln!("Could not list the installed apps: {err}");
                // Ends the loading message. An earlier list stays.
                sender.send_blocking(ShellEvent::LauncherApps(Vec::new()));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads the Start menu of this machine"]
    fn live_start_menu_has_apps() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let started = std::time::Instant::now();
        let apps = installed_apps().unwrap();
        println!("{} apps in {:?}", apps.len(), started.elapsed());
        assert!(apps.len() > 5);
        assert!(apps.iter().all(|app| !app.name.is_empty() && app.path.len() > APPS_FOLDER.len()));
    }
}
