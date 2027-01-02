//! Volume of each app that plays sound, as in the Windows volume mixer.

use std::collections::HashMap;

use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use caelestia_core::state::{AudioApp, SharedBitmap};

/// Key of Windows' own sounds, which belong to no program.
const SYSTEM: &str = "system";

/// One stream of an app. Browsers, for example, open several.
struct Session {
    key: String,
    path: String,
    volume: ISimpleAudioVolume,
    level: f32,
    muted: bool,
    playing: bool,
}

#[derive(Default)]
pub struct AppVolumes {
    sessions: Vec<Session>,
    icons: HashMap<String, Option<SharedBitmap>>,
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        found.ok()?;
        Some(String::from_utf16_lossy(&path[..len as usize]))
    }
}

/// Joins the streams of an app into one row. The level is that of a stream
/// that plays right now, if there is one; it counts as muted when all are.
fn rows(streams: impl Iterator<Item = (String, String, f32, bool, bool)>) -> Vec<AudioApp> {
    let mut apps: Vec<AudioApp> = Vec::new();
    for (key, path, level, muted, playing) in streams {
        match apps.iter_mut().find(|app| app.key == key) {
            Some(app) => {
                if playing && !app.playing {
                    app.volume = level;
                }
                app.playing |= playing;
                app.muted &= muted;
            }
            None => apps.push(AudioApp {
                name: if key == SYSTEM { "System sounds".into() } else { caelestia_core::tasks::target_name(&path) },
                key, path, volume: level, muted, playing, icon: None,
            }),
        }
    }
    // By name, so rows do not jump around as apps start and stop playing.
    apps.sort_by_cached_key(|app| (app.key == SYSTEM, app.name.to_lowercase()));
    apps
}

impl AppVolumes {
    /// Finds the streams there are right now on any active playback device.
    pub fn refresh(&mut self, enumerator: &IMMDeviceEnumerator) {
        self.sessions.clear();
        unsafe {
            let Ok(devices) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return };
            for i in 0..devices.GetCount().unwrap_or(0) {
                let sessions = devices.Item(i)
                    .and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                    .and_then(|manager| manager.GetSessionEnumerator());
                let Ok(sessions) = sessions else { continue };
                for n in 0..sessions.GetCount().unwrap_or(0) {
                    if let Some(session) = sessions.GetSession(n).ok().and_then(|s| Session::read(s.cast().ok()?)) {
                        self.sessions.push(session);
                    }
                }
            }
        }
    }

    /// Lists the apps that have a stream.
    pub fn list(&mut self, enumerator: &IMMDeviceEnumerator) -> Vec<AudioApp> {
        self.refresh(enumerator);
        let mut apps = rows(self.sessions.iter().map(|s| (s.key.clone(), s.path.clone(), s.level, s.muted, s.playing)));
        for app in apps.iter_mut().filter(|app| !app.path.is_empty()) {
            app.icon = self.icons.entry(app.key.clone())
                .or_insert_with(|| super::tasks::target_icon(&app.path).map(SharedBitmap::new))
                .clone();
        }
        apps
    }

    pub fn set_volume(&self, key: &str, level: f32) {
        for session in self.sessions.iter().filter(|s| s.key == key) {
            unsafe {
                let _ = session.volume.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null());
            }
        }
    }

    pub fn set_muted(&self, key: &str, muted: bool) {
        for session in self.sessions.iter().filter(|s| s.key == key) {
            unsafe {
                let _ = session.volume.SetMute(muted, std::ptr::null());
            }
        }
    }
}

impl Session {
    fn read(control: IAudioSessionControl2) -> Option<Self> {
        unsafe {
            let state = control.GetState().ok()?;
            if state == AudioSessionStateExpired {
                return None;
            }
            let (key, path) = if control.IsSystemSoundsSession() == S_OK {
                (SYSTEM.to_string(), String::new())
            } else {
                let path = process_path(control.GetProcessId().ok()?)?;
                (path.to_lowercase(), path)
            };
            let volume: ISimpleAudioVolume = control.cast().ok()?;
            Some(Self {
                key,
                path,
                level: volume.GetMasterVolume().ok()?,
                muted: volume.GetMute().is_ok_and(|m| m.as_bool()),
                playing: state == AudioSessionStateActive,
                volume,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_of_one_app_become_one_row() {
        let stream = |path: &str, level, muted, playing| (path.to_lowercase(), path.to_string(), level, muted, playing);
        let apps = rows([
            (SYSTEM.to_string(), String::new(), 1.0, false, false),
            stream(r"C:\a\firefox.exe", 1.0, true, false),
            stream(r"C:\a\Discord.exe", 0.5, true, false),
            stream(r"C:\A\Firefox.exe", 0.3, false, true),
        ].into_iter());
        assert_eq!(apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Discord", "Firefox", "System sounds"]);
        assert_eq!((apps[1].volume, apps[1].muted, apps[1].playing), (0.3, false, true));
        assert!(apps[0].muted && !apps[0].playing);
    }

    /// Reads the real mixer and sets one app to the volume it already has.
    #[test]
    #[ignore = "requires a playback device"]
    fn live_mixer_lists_apps() {
        use windows::Win32::Media::Audio::MMDeviceEnumerator;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, COINIT_MULTITHREADED};
        let enumerator: IMMDeviceEnumerator = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap()
        };
        let mut volumes = AppVolumes::default();
        let started = std::time::Instant::now();
        let apps = volumes.list(&enumerator);
        println!("{} apps, {} with icons, in {:?}", apps.len(), apps.iter().filter(|a| a.icon.is_some()).count(), started.elapsed());
        assert!(!apps.is_empty());
        // Setting a row sets all its streams, so put each one back before checking.
        let app = apps[0].clone();
        let before: Vec<_> = volumes.sessions.iter().filter(|s| s.key == app.key).map(|s| (s.volume.clone(), s.level)).collect();
        volumes.set_volume(&app.key, app.volume);
        let levels: Vec<_> = before.iter().map(|(stream, _)| unsafe { stream.GetMasterVolume() }).collect();
        for (stream, level) in &before {
            unsafe { let _ = stream.SetMasterVolume(*level, std::ptr::null()); }
        }
        assert!(!levels.is_empty());
        assert!(levels.iter().all(|level| level.as_ref().is_ok_and(|level| (level - app.volume).abs() < 1e-3)), "{levels:?}");
    }
}
