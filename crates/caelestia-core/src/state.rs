//! Immutable state snapshots and bounded-channel event messages pushed from
//! event-driven OS listeners into the single UI thread.

use crate::color::M3DarkPalette;
use crate::config::ShellConfig;
use crate::glazewm::GlazeState;
use std::sync::Arc;

/// Immutable (width, height, BGRA pixels) shared by services and UI snapshots.
pub type SharedBitmap = Arc<(u32, u32, Vec<u8>)>;

#[derive(Clone, Debug, Default)]
pub struct AudioState {
    pub volume: f32,      // 0.0..1.0
    pub muted: bool,
    pub mic_volume: f32,  // 0.0..1.0
    pub mic_muted: bool,
    pub device_name: String,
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
        let duration = if wire.duration.is_finite() && wire.duration > 0.0 {
            wire.duration
        } else {
            0.0
        };
        let rate = if wire.rate.is_finite() { wire.rate } else { 0.0 };
        let position = if wire.position.is_finite() { wire.position } else { 0.0 };
        let age = if wire.sampled_age_secs.is_finite() {
            wire.sampled_age_secs.max(0.0)
        } else {
            0.0
        };
        let position = if duration > 0.0 {
            let advanced = position + rate * age;
            if advanced.is_nan() {
                0.0
            } else {
                advanced.clamp(0.0, duration)
            }
        } else {
            0.0
        };
        Ok(Self {
            position,
            duration,
            rate,
            sampled_at,
        })
    }
}

impl MediaTimeline {
    pub fn elapsed(&self) -> f64 {
        if !self.duration.is_finite() || self.duration <= 0.0 {
            return 0.0;
        }
        let position = if self.position.is_finite() { self.position } else { 0.0 };
        let rate = if self.rate.is_finite() { self.rate } else { 0.0 };
        let advanced = position + rate * self.sampled_at.elapsed().as_secs_f64();
        if advanced.is_nan() {
            0.0
        } else {
            advanced.clamp(0.0, self.duration)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NetworkState {
    pub connected: bool,
    pub is_ethernet: bool,
    pub ssid: String,
    pub signal_pct: u8,
}

#[derive(Clone, Debug, Default)]
pub struct BluetoothState {
    pub available: bool,
    pub powered: bool,
    pub connected_count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct BatteryState {
    pub present: bool,
    pub percent: u8,
    pub charging: bool,
    pub plugged_in: bool,
}

#[derive(Clone, Debug, Default)]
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

#[derive(Clone, Debug)]
pub struct WindowIcon {
    pub window_id: String,
    pub hwnd: u64,
    pub bgra: SharedBitmap,
}

impl WindowIcon {
    pub fn matches(&self, window: &crate::glazewm::GlazeWindow) -> bool {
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
}

#[derive(Clone, Debug)]
pub struct TrayIconInfo {
    pub hwnd: usize,
    pub uid: u32,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoutKind {
    None,
    ActiveWindow,
    Audio,
    Network,
    Bluetooth,
    Battery,
    TrayOverflow,
}

#[derive(Clone, Debug)]
pub enum ShellEvent {
    PaletteUpdated { generation: u64, palette: M3DarkPalette, wall_luminance: f32 },
    ConfigReloaded(Box<ShellConfig>),
    GlazeUpdated(GlazeState),
    AudioUpdated { state: AudioState, show_osd: Option<OsdKind> },
    BrightnessUpdated { percent: f32, show_osd: bool },
    LockKeysUpdated { state: LockKeysState, show_osd: Option<OsdKind> },
    MediaUpdated(MediaState),
    TimelineUpdated(Option<MediaTimeline>),
    NetworkUpdated(NetworkState),
    BluetoothUpdated(BluetoothState),
    BatteryUpdated(BatteryState),
    WeatherUpdated(WeatherState),
    SysGaugesUpdated(SysGaugesState),
    NotificationsUpdated { items: Vec<NotificationItem>, newest_toast: Option<NotificationItem> },
    TrayUpdated(Vec<TrayIconInfo>),
    WindowIconReady(WindowIcon),
    WindowPreviewReady(WindowPreview),
    FullscreenChanged { monitor_device: String, is_fullscreen: bool },
    HotkeyTriggered(String),
    ClockTick,
    ExplorerRestarted,
}

#[cfg(test)]
mod tests {
    use super::MediaTimeline;
    use std::time::{Duration, Instant};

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
        let zero = MediaTimeline {
            position: 5.0,
            duration: 0.0,
            rate: 1.0,
            sampled_at: Instant::now(),
        };
        assert_eq!(zero.elapsed(), 0.0);

        let negative = MediaTimeline {
            position: 5.0,
            duration: -5.0,
            rate: 1.0,
            sampled_at: Instant::now(),
        };
        assert_eq!(negative.elapsed(), 0.0);

        let all_nan = MediaTimeline {
            position: f64::NAN,
            duration: f64::NAN,
            rate: f64::NAN,
            sampled_at: Instant::now(),
        };
        assert_eq!(all_nan.elapsed(), 0.0);

        let nan_position = MediaTimeline {
            position: f64::NAN,
            duration: 10.0,
            rate: 1.0,
            sampled_at: Instant::now(),
        };
        assert!(nan_position.elapsed().is_finite());

        let nan_rate = MediaTimeline {
            position: 1.0,
            duration: 10.0,
            rate: f64::NAN,
            sampled_at: Instant::now(),
        };
        assert!(nan_rate.elapsed().is_finite());

        let infinite_duration = MediaTimeline {
            position: 1.0,
            duration: f64::INFINITY,
            rate: 1.0,
            sampled_at: Instant::now(),
        };
        assert_eq!(infinite_duration.elapsed(), 0.0);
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
