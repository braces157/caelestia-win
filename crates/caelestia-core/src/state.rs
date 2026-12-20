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
        let position = (wire.position + wire.rate * wire.sampled_age_secs.max(0.0))
            .clamp(0.0, wire.duration);
        Ok(Self {
            position,
            duration: wire.duration,
            rate: wire.rate,
            sampled_at,
        })
    }
}

impl MediaTimeline {
    pub fn elapsed(&self) -> f64 {
        (self.position + self.rate * self.sampled_at.elapsed().as_secs_f64()).clamp(0., self.duration)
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
    PaletteUpdated { palette: M3DarkPalette, wall_luminance: f32 },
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
}
