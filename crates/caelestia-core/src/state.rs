//! Immutable state snapshots and bounded-channel event messages pushed from
//! event-driven OS listeners into the single UI thread.

use crate::devices::DeviceUpdate;
use crate::lyrics::{Lyrics, TrackKey};
use crate::color::M3DarkPalette;
use crate::config::ShellConfig;
use crate::motionwm::MotionWmState;
use std::sync::Arc;

/// Immutable (width, height, BGRA pixels) shared by services and UI snapshots.
pub type SharedBitmap = Arc<(u32, u32, Vec<u8>)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub volume: f32,      // 0.0..1.0
    pub muted: bool,
    pub mic_volume: f32,  // 0.0..1.0
    pub mic_muted: bool,
    pub device_name: String,
    /// Playback devices that are plugged in, for the output picker.
    pub outputs: Vec<AudioOutput>,
    /// Apps with sound, while the list of app volumes is open.
    pub apps: Option<Vec<AudioApp>>,
    /// First app the popup shows when there are more than fit.
    pub apps_first: usize,
}

/// The volume of one app, relative to the main volume.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioApp {
    /// Identifies the app across updates.
    pub key: String,
    pub name: String,
    /// Executable, empty for the sounds of Windows itself.
    pub path: String,
    pub volume: f32,
    pub muted: bool,
    pub playing: bool,
    pub icon: Option<SharedBitmap>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioOutput {
    /// Windows endpoint ID.
    pub id: String,
    /// What the device is, such as "Speakers".
    pub name: String,
    /// The hardware behind it, such as "Realtek(R) Audio".
    pub detail: String,
    /// Windows `EndpointFormFactor` value.
    pub form: u32,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MediaSessionInfo {
    /// Raw Windows `SourceAppUserModelId`.
    pub app_id: String,
    /// Occurrence index among sessions with the same `app_id`.
    #[serde(default)]
    pub occurrence: usize,
    /// Human-friendly app name (e.g. "Spotify", "Chrome").
    pub name: String,
    /// Whether this session is currently playing.
    pub playing: bool,
    /// Whether this session is currently selected and controlled.
    pub selected: bool,
}

enum PlayerMatch {
    Token(&'static str),
    Prefix(&'static str),
    Seq(&'static [&'static str]),
}

const PLAYER_NAMES: &[(&[PlayerMatch], &str)] = &[
    (&[PlayerMatch::Prefix("spotify")], "Spotify"),
    (&[PlayerMatch::Prefix("applemusic"), PlayerMatch::Seq(&["apple", "music"])], "Apple Music"),
    (&[PlayerMatch::Prefix("youtubemusic"), PlayerMatch::Seq(&["youtube", "music"])], "YouTube Music"),
    (&[PlayerMatch::Token("tidal")], "TIDAL"),
    (&[PlayerMatch::Token("musicbee")], "MusicBee"),
    (&[PlayerMatch::Token("foobar2000")], "foobar2000"),
    (&[PlayerMatch::Token("zunemusic"), PlayerMatch::Seq(&["microsoft", "media", "player"])], "Media Player"),
    (&[PlayerMatch::Token("vlc")], "VLC"),
    (&[PlayerMatch::Token("discord")], "Discord"),
    (&[PlayerMatch::Token("chrome"), PlayerMatch::Prefix("googlechrome")], "Chrome"),
    (&[PlayerMatch::Token("msedge"), PlayerMatch::Prefix("microsoftedge")], "Edge"),
    (&[PlayerMatch::Token("firefox")], "Firefox"),
    (&[PlayerMatch::Token("brave")], "Brave"),
    (&[PlayerMatch::Token("vivaldi")], "Vivaldi"),
    (&[PlayerMatch::Token("opera"), PlayerMatch::Token("operagx"), PlayerMatch::Token("operabrowser")], "Opera"),
    (&[PlayerMatch::Token("zen"), PlayerMatch::Token("zenbrowser")], "Zen"),
    (&[PlayerMatch::Token("arc"), PlayerMatch::Token("arcbrowser")], "Arc"),
];

fn strip_exe(s: &str) -> &str {
    if s.len() >= 4 && s.as_bytes()[s.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &s[..s.len() - 4]
    } else {
        s
    }
}

/// Iterates ASCII-alphanumeric tokens across up to two leaf segments without allocating.
fn leaf_tokens<'a>(first: &'a str, second: Option<&'a str>) -> impl Iterator<Item = &'a str> + Clone {
    let split = |s: &'a str| s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty());
    split(first).chain(second.into_iter().flat_map(split))
}

fn match_player_rule(first: &str, second: Option<&str>, matcher: &PlayerMatch) -> bool {
    let tokens = leaf_tokens(first, second);
    match *matcher {
        PlayerMatch::Token(target) => tokens.clone().any(|t| t.eq_ignore_ascii_case(target)),
        PlayerMatch::Prefix(prefix) => {
            let pb = prefix.as_bytes();
            tokens.clone().any(|t| t.len() >= pb.len() && t.as_bytes()[..pb.len()].eq_ignore_ascii_case(pb))
        }
        PlayerMatch::Seq(seq) => {
            let mut matched = 0usize;
            for tok in tokens {
                if tok.eq_ignore_ascii_case(seq[matched]) {
                    matched += 1;
                    if matched == seq.len() {
                        return true;
                    }
                } else if tok.eq_ignore_ascii_case(seq[0]) {
                    matched = 1;
                } else {
                    matched = 0;
                }
            }
            false
        }
    }
}

/// Converts a Windows SMTC `SourceAppUserModelId` into a short readable player name.
pub fn player_display_name(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return "Media".into();
    }

    // Match known players only against the executable / package leaf, never parent directories.
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    let leaf_no_exe = strip_exe(base);
    let (tok_a, tok_b) = if let Some((pkg, app)) = leaf_no_exe.split_once('!') {
        (pkg.split('_').next().unwrap_or(pkg), Some(app))
    } else {
        (leaf_no_exe.split('_').next().unwrap_or(leaf_no_exe), None)
    };

    for &(matchers, display) in PLAYER_NAMES {
        if matchers.iter().any(|m| match_player_rule(tok_a, tok_b, m)) {
            return display.into();
        }
    }

    // Handle UWP AUMIDs (`Pkg_hash!AppId`) and reverse-DNS IDs.
    let candidate = if let Some((pkg, app)) = base.split_once('!') {
        let app_clean = app.trim();
        if !app_clean.is_empty() && !app_clean.eq_ignore_ascii_case("app") {
            app_clean
        } else {
            pkg.split('_').next().unwrap_or(pkg)
        }
    } else {
        base.split('_').next().unwrap_or(base)
    };
    let short = strip_exe(candidate).rsplit('.').next().unwrap_or(candidate).trim();
    if short.is_empty() {
        return "Media".into();
    }
    let mut chars = short.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            let mut out = String::with_capacity(short.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        _ => short.into(),
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct MediaState {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app_id: String,
    pub timeline: Option<MediaTimeline>,
    /// The player accepts position changes.
    #[serde(default)]
    pub can_seek: bool,
    /// Available SMTC sessions in stable display order.
    #[serde(default)]
    pub sessions: Vec<MediaSessionInfo>,
    /// Downscaled BGRA8 album art thumbnail.
    #[serde(skip)]
    pub art_bgra: Option<SharedBitmap>,
}

#[derive(Clone, Debug)]
pub struct MediaTimeline {
    pub position: f64,
    pub duration: f64,
    pub rate: f64,
    pub sampled_at: std::time::Instant,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MediaTimelineWire {
    position: f64,
    duration: f64,
    rate: f64,
    #[serde(default)]
    sampled_age_secs: f64,
}

impl serde::Serialize for MediaTimeline {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serde::Serialize::serialize(
            &MediaTimelineWire {
            position: self.position,
            duration: self.duration,
            rate: self.rate,
            sampled_age_secs: self.sampled_at.elapsed().as_secs_f64(),
            },
            serializer,
        )
    }
}

impl<'de> serde::Deserialize<'de> for MediaTimeline {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire: MediaTimelineWire = serde::Deserialize::deserialize(deserializer)?;
        let sampled_at = std::time::Instant::now();
        let duration = if wire.duration.is_finite() && wire.duration > 0.0 { wire.duration } else { 0.0 };
        let rate = if wire.rate.is_finite() { wire.rate } else { 0.0 };
        let position = sanitize_timeline(wire.position, duration, rate, wire.sampled_age_secs);
        Ok(Self { position, duration, rate, sampled_at })
    }
}

impl MediaTimeline {
    pub fn elapsed(&self) -> f64 {
        sanitize_timeline(self.position, self.duration, self.rate, self.sampled_at.elapsed().as_secs_f64())
    }
}

fn sanitize_timeline(position: f64, duration: f64, rate: f64, age: f64) -> f64 {
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let pos = if position.is_finite() { position } else { 0.0 };
    let r = if rate.is_finite() { rate } else { 0.0 };
    let a = if age.is_finite() { age.max(0.0) } else { 0.0 };
    let adv = pos + r * a;
    if adv.is_nan() { 0.0 } else { adv.clamp(0.0, duration) }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkState {
    pub connected: bool,
    pub is_ethernet: bool,
    pub ssid: String,
    pub signal_pct: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BluetoothState {
    pub available: bool,
    pub powered: bool,
    pub connected_count: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatteryState {
    pub present: bool,
    pub percent: u8,
    pub charging: bool,
    pub plugged_in: bool,
    /// Windows power mode for the current power source: 0 efficiency, 1 balanced,
    /// 2 performance. `None` when Windows does not report one.
    pub mode: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LockKeysState {
    pub caps_lock: bool,
    pub num_lock: bool,
    pub scroll_lock: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ForecastDay {
    pub day_label: String,
    pub wmo_code: u16,
    pub temp_max_c: f32,
    pub temp_min_c: f32,
    pub rain_prob_pct: u8,
}

#[derive(Clone, Debug, Default)]
pub struct WeatherState {
    pub night: bool,
    pub unavailable: bool,
    pub loaded: bool,
    pub city: String,
    pub temp_c: f32,
    pub feels_like_c: f32,
    pub wmo_code: u16,
    pub description: String,
    pub humidity_pct: u8,
    pub wind_kph: f32,
    pub forecast: Vec<ForecastDay>,
}

/// A search result for the weather location.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherPlace {
    pub name: String,
    /// District, province and country, as far as they are known.
    pub area: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Debug)]
pub struct WindowIcon {
    pub window_id: String,
    pub hwnd: u64,
    pub bgra: SharedBitmap,
}

impl WindowIcon {
    pub fn matches(&self, window: &crate::motionwm::MotionWmWindow) -> bool {
        self.hwnd == window.handle && self.window_id == window.id
    }
}

#[derive(Clone, Debug)]
pub struct WindowPreview {
    pub hwnd: u64,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct SysGaugesState {
    pub cpu_pct: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub disk_used_pct: f32,
    pub disk_used_gb: f32,
    pub disk_total_gb: f32,
    pub uptime_secs: u64,
    pub cpu_name: String,
    pub gpu_name: String,
    /// `None` until measured, or when Windows cannot tell.
    pub gpu_pct: Option<f32>,
    pub gpu_mem_used_gb: f32,
    pub gpu_temp_c: Option<f32>,
    /// Only while a tool that can read it is running.
    pub cpu_temp_c: Option<f32>,
    /// Zero for GPUs that share system memory.
    pub gpu_mem_total_gb: f32,
    pub net_down_bps: f32,
    pub net_up_bps: f32,
    pub net_down_hist: Vec<f32>,
    pub net_up_hist: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct NotificationItem {
    pub id: u32,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub time_label: String,
    /// The sending app's icon, premultiplied BGRA.
    pub icon: Option<SharedBitmap>,
}

#[derive(Clone, Debug)]
pub struct TrayIconInfo {
    pub hwnd: usize,
    pub uid: u32,
    pub guid: Option<u128>,
    pub pid: u32,
    pub callback_msg: u32,
    pub version: u32,
    pub tooltip: String,
    pub hidden: bool,
    /// Rasterized at 64x64 for high-DPI tray tiles.
    pub icon_bgra: Option<SharedBitmap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Microphone,
    Brightness,
    CapsLock,
    NumLock,
    ScrollLock,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardLayoutEntry {
    /// Raw Win32 `HKL` handle stored as `usize`.
    pub hkl: usize,
    /// Short uppercase language tag shown on the bar badge (e.g. "EN", "VI", "ZH").
    pub short_label: String,
    /// Human-readable language name (e.g. "English (United States)", "Vietnamese").
    pub language_name: String,
    /// Specific keyboard layout or IME name (e.g. "US", "Vietnamese").
    pub layout_name: String,
    /// BCP-47 locale tag when available (e.g. "en-US", "vi-VN").
    pub locale_tag: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardLayoutState {
    /// Active foreground window's `HKL` (`0` when unavailable).
    pub active_hkl: usize,
    /// Short uppercase label for the bar badge (empty when unavailable).
    pub short_label: String,
    /// Human-readable active language name.
    pub language_name: String,
    /// Human-readable active keyboard layout name.
    pub layout_name: String,
    /// All installed session keyboard layouts in Windows order.
    pub layouts: Vec<KeyboardLayoutEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoutKind {
    None,
    ActiveWindow,
    Audio,
    Network,
    Bluetooth,
    Battery,
    KeyboardLayout,
    TrayOverflow,
    Notifications,
    /// Windows of an app button, or the buttons that do not fit.
    Tasks,
    Calendar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellControlCommand {
    ToggleBar,
    ShowBar,
    HideBar,
    WakeIfHidden,
    Restart,
    Exit,
    RefreshTray,
    OpenSettings,
}

#[derive(Clone, Debug)]
pub enum ShellEvent {
    /// Lyrics for a track, or `None` when there are none (`failed` is true on transient/parse error).
    Lyrics { key: TrackKey, lyrics: Option<Lyrics>, failed: bool },
    Devices(DeviceUpdate),
    PaletteUpdated { generation: u64, palette: M3DarkPalette, wall_luminance: f32 },
    ConfigReloaded { config: Box<ShellConfig>, save_revision: u64 },
    MotionWmUpdated(MotionWmState),
    AudioUpdated { state: AudioState, show_osd: Option<OsdKind> },
    BrightnessUpdated { percent: f32, show_osd: bool },
    LockKeysUpdated { state: LockKeysState, show_osd: Option<OsdKind> },
    KeyboardLayoutUpdated(KeyboardLayoutState),
    MediaUpdated(MediaState),
    TimelineUpdated(Option<MediaTimeline>),
    NetworkUpdated(NetworkState),
    BluetoothUpdated(BluetoothState),
    /// `None` when the PC has no Wi-Fi radio.
    WifiRadioUpdated(Option<bool>),
    BatteryUpdated(BatteryState),
    WeatherUpdated(WeatherState),
    /// Answer to a place search, `None` when the request failed.
    WeatherPlaces { query: String, places: Option<Vec<WeatherPlace>> },
    SysGaugesUpdated(SysGaugesState),
    NotificationsUpdated { items: Vec<NotificationItem>, newest_toast: Option<NotificationItem> },
    TrayUpdated(Vec<TrayIconInfo>),
    WindowIconReady(WindowIcon),
    /// Every window that belongs on a taskbar, in the order they appeared.
    TaskWindowsUpdated(Vec<crate::tasks::TaskWindow>),
    /// Every app in the Start menu.
    LauncherApps(Vec<crate::launcher::AppEntry>),
    /// The icon of a launch target, `None` when it has none.
    TaskIconReady { target: String, icon: Option<SharedBitmap> },
    WindowPreviewReady(WindowPreview),
    FullscreenChanged { monitor_device: String, is_fullscreen: bool },
    HotkeyTriggered(String),
    ControlCommand(ShellControlCommand),
    ClockTick,
    ExplorerRestarted,
}

#[cfg(test)]
mod tests {
    use super::{player_display_name, MediaTimeline};
    use std::time::{Duration, Instant};

    #[test]
    fn player_display_names_are_friendly() {
        assert_eq!(player_display_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(player_display_name("Spotify.exe"), "Spotify");
        assert_eq!(player_display_name("Chrome"), "Chrome");
        assert_eq!(player_display_name("chrome.exe"), "Chrome");
        assert_eq!(player_display_name("MSEdge"), "Edge");
        assert_eq!(player_display_name("firefox.exe"), "Firefox");
        assert_eq!(player_display_name("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"), "Apple Music");
        assert_eq!(player_display_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(player_display_name("C:\\Tools\\mpv.exe"), "Mpv");
        assert_eq!(player_display_name("Vendor.CustomPlayer_1234!App"), "CustomPlayer");
        // Directory-only and incidental substring matches must not misidentify players.
        assert_eq!(player_display_name("C:\\Tools\\Spotify\\other.exe"), "Other");
        assert_eq!(player_display_name("Vendor.SearchApp_1234!App"), "SearchApp");
        assert_eq!(player_display_name("Vendor.FrozenPlayer_1234!App"), "FrozenPlayer");
        assert_eq!(player_display_name("TheBrowserCompany.Arc_1234!App"), "Arc");
        assert_eq!(player_display_name("com.github.th-ch.youtube-music"), "YouTube Music");
        assert_eq!(player_display_name(""), "Media");
    }

    #[test]
    fn timeline_wire_age_is_advanced_at_receipt() {
        let timeline = MediaTimeline {
            position: 1.0,
            duration: 20.0,
            rate: 1.0,
            sampled_at: Instant::now()
                .checked_sub(Duration::from_secs(2))
                .unwrap(),
        };
        let encoded = serde_json::to_vec(&timeline).unwrap();
        let decoded: MediaTimeline = serde_json::from_slice(&encoded).unwrap();
        assert!(decoded.position >= 2.0);
        assert!(decoded.sampled_at.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn timeline_elapsed_handles_zero_negative_and_non_finite_values() {
        let now = Instant::now();
        for (pos, dur, rate) in [(5.0, 0.0, 1.0), (5.0, -5.0, 1.0), (f64::NAN, f64::NAN, f64::NAN), (1.0, f64::INFINITY, 1.0)] {
            assert_eq!((MediaTimeline { position: pos, duration: dur, rate, sampled_at: now }).elapsed(), 0.0);
        }
        assert!((MediaTimeline { position: f64::NAN, duration: 10.0, rate: 1.0, sampled_at: now }).elapsed().is_finite());
        assert!((MediaTimeline { position: 1.0, duration: 10.0, rate: f64::NAN, sampled_at: now }).elapsed().is_finite());
    }

    #[test]
    fn timeline_deserialize_sanitizes_invalid_numbers() {
        let zero: MediaTimeline = serde_json::from_str(
            r#"{"position":3.0,"duration":0.0,"rate":1.0,"sampled_age_secs":2.0}"#,
        )
        .unwrap();
        assert_eq!(zero.duration, 0.0);
        assert_eq!(zero.position, 0.0);
        assert_eq!(zero.elapsed(), 0.0);

        let negative: MediaTimeline = serde_json::from_str(
            r#"{"position":3.0,"duration":-5.0,"rate":1.0,"sampled_age_secs":2.0}"#,
        )
        .unwrap();
        assert_eq!(negative.duration, 0.0);
        assert_eq!(negative.position, 0.0);
        assert_eq!(negative.elapsed(), 0.0);

        let all_nan: MediaTimeline =
            toml::from_str("position = nan\nduration = nan\nrate = inf\nsampled_age_secs = -inf\n")
                .unwrap();
        assert_eq!(all_nan.duration, 0.0);
        assert_eq!(all_nan.position, 0.0);
        assert_eq!(all_nan.rate, 0.0);
        assert_eq!(all_nan.elapsed(), 0.0);

        let bad_rate: MediaTimeline =
            toml::from_str("position = 4.0\nduration = 10.0\nrate = nan\nsampled_age_secs = inf\n")
                .unwrap();
        assert_eq!(bad_rate.rate, 0.0);
        assert_eq!(bad_rate.position, 4.0);
        assert!((bad_rate.elapsed() - 4.0).abs() < 0.5);
    }
}
