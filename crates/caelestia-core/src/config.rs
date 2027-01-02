//! Hot-reloaded, cleanly customizable TOML/JSON configuration schema.
//! Designed so users can reorder/add/remove bar modules, customize per-monitor
//! layouts (primary full vs secondary portrait compact), tune blur/theme,
//! swap hotkeys, and configure weather & external/built-in launcher.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub appearance: AppearanceConfig,
    pub bar: BarConfig,
    pub taskbar: TaskbarConfig,
    pub monitors: HashMap<String, MonitorOverride>,
    pub interaction: InteractionConfig,
    pub hotkeys: HotkeyConfig,
    pub launcher: LauncherConfig,
    pub weather: WeatherConfig,
    pub media: MediaConfig,
    /// `[glazewm]` is the old section name; existing configs keep working.
    #[serde(alias = "glazewm")]
    pub motionwm: MotionWmConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Display name on the dashboard profile card.
    pub profile_name: String,
    /// Profile card on the dashboard: "card" | "fetch" (like fastfetch in a terminal).
    pub profile_style: String,
    /// Fixed palettes include caelestia, sakura and light.
    pub theme: String,
    /// Extract Material You HCT dark scheme from live Windows wallpaper.
    pub dynamic_wallpaper: bool,
    /// Optional hex seed override (e.g. "#a8627b") when dynamic_wallpaper = false.
    pub pinned_seed: String,
    /// Blur behind the frame and popups in dp. 0 gives plain see-through.
    pub blur_sigma_dp: f32,
    /// Dark surface tint opacity (0.0..1.0). Upstream Caelestia dark default is 0.85;
    /// 0.78 keeps high contrast while letting concave live blur shine through.
    pub surface_opacity: f32,
    /// Opacity of the pills on the bar and the cards in popups (0.0..1.0).
    pub layer_opacity: f32,
    /// Outer screen frame border thickness in dp (upstream default: 10).
    pub border_thickness_dp: f32,
    /// Inner rounded frame corner radius in dp (upstream default: 25).
    pub border_rounding_dp: f32,
    /// Concave fillet smoothing radius in dp (upstream default: 20).
    pub border_smoothing_dp: f32,
    /// Drawer / popout outer corner radius in dp (upstream default: 28).
    pub panel_rounding_dp: f32,
}

macro_rules! str_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $default:ident => $default_str:literal,
            $($variant:ident => $str:literal),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $default,
            $($variant,)*
        }

        impl $name {
            pub fn parse(raw: &str) -> Self {
                let s = raw.trim();
                $(
                    if s.eq_ignore_ascii_case($str) {
                        return Self::$variant;
                    }
                )*
                Self::$default
            }

            pub fn as_str(self) -> &'static str {
                match self {
                    Self::$default => $default_str,
                    $(Self::$variant => $str,)*
                }
            }
        }
    };
}

str_enum!(BarStyle {
    Frame => "frame",
    Island => "island",
    Floating => "floating",
    Edge => "edge",
    Islands => "islands",
    Pills => "pills",
    Notch => "notch",
});

impl BarStyle {
    /// True only for the classic Caelestia 4-edge screen frame.
    pub fn has_frame(self) -> bool {
        matches!(self, Self::Frame)
    }

    /// True for styles that float detached from the screen edges.
    pub fn is_floating(self) -> bool {
        matches!(self, Self::Island | Self::Floating | Self::Islands | Self::Pills | Self::Notch)
    }
}

str_enum!(BarPosition {
    Left => "left",
    Right => "right",
    Top => "top",
    Bottom => "bottom",
});

impl BarPosition {
    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

str_enum!(WorkspaceStyle {
    Apps => "apps",
    Single => "single",
    Dots => "dots",
    Numbers => "numbers",
    Letters => "letters",
    Pacman => "pacman",
    Lines => "lines",
});

str_enum!(WorkspaceAnimStyle {
    Smooth => "smooth",
    Bouncy => "bouncy",
    Snappy => "snappy",
});

str_enum!(LogoStyle {
    Windows => "windows",
    BlackHole => "blackhole",
    Moon => "moon",
    Sparkles => "sparkles",
    Apps => "apps",
    Tux => "tux",
    Arch => "arch",
    Debian => "debian",
    Ubuntu => "ubuntu",
    Fedora => "fedora",
    NixOs => "nixos",
    Mint => "mint",
    Manjaro => "manjaro",
    OpenSuse => "opensuse",
    Hyprland => "hyprland",
});

impl LogoStyle {
    /// Nerd Fonts character and brand color of a Linux logo.
    pub fn distro(self) -> Option<(char, u32)> {
        Some(match self {
            Self::Tux => ('\u{f31a}', 0xF5C542),
            Self::Arch => ('\u{f303}', 0x1793D1),
            Self::Debian => ('\u{f306}', 0xE0336B),
            Self::Ubuntu => ('\u{f31b}', 0xE95420),
            Self::Fedora => ('\u{f30a}', 0x51A2DA),
            Self::NixOs => ('\u{f313}', 0x7EBAE4),
            Self::Mint => ('\u{f30e}', 0x87CF3E),
            Self::Manjaro => ('\u{f312}', 0x35BF5C),
            Self::OpenSuse => ('\u{f314}', 0x73BA25),
            Self::Hyprland => ('\u{f359}', 0x58E1FF),
            _ => return None,
        })
    }
}

str_enum!(ProfileStyle {
    Card => "card",
    Fetch => "fetch",
});

str_enum!(TaskIndicator {
    Dot => "dot",
    Line => "line",
    Pill => "pill",
    None => "none",
});

str_enum!(PanelPlace {
    Button => "button",
    Left => "left",
    Center => "center",
    Right => "right",
});

impl PanelPlace {
    /// Start of a panel `size` long between `lo` and `hi`. `anchor` is the
    /// middle of the button it belongs to.
    pub fn start(self, anchor: f32, size: f32, lo: f32, hi: f32) -> f32 {
        let last = (hi - size).max(lo);
        match self {
            Self::Button => (anchor - size * 0.5).clamp(lo, last),
            Self::Left => lo,
            Self::Center => ((lo + hi - size) * 0.5).clamp(lo, last),
            Self::Right => last,
        }
    }
}

str_enum!(MiddleClick {
    NewWindow => "new",
    Close => "close",
    None => "none",
});

str_enum!(ClockAction {
    Dashboard => "dashboard",
    Calendar => "calendar",
});

str_enum!(LogoAction {
    Dashboard => "dashboard",
    StartMenu => "start_menu",
    Launcher => "launcher",
});

str_enum!(WindowsKey {
    StartMenu => "start_menu",
    Dashboard => "dashboard",
    Launcher => "launcher",
});

str_enum!(VisualizerStyle {
    Cava => "cava",
    Mirror => "mirror",
    Ribbon => "ribbon",
    Led => "led",
    Matrix => "matrix",
    Dual => "dual",
    Pulse => "pulse",
    Waveform => "waveform",
});

str_enum!(VisualizerColor {
    Theme => "theme",
    Gradient => "gradient",
    Spectrum => "spectrum",
    Album => "album",
    Heat => "heat",
    Mono => "mono",
});

str_enum!(VisualizerReactivity {
    Balanced => "balanced",
    Calm => "calm",
    Punchy => "punchy",
});

pub const DEFAULT_MODULES: &[&str] = &[
    "logo",
    "workspaces",
    "spacer",
    "active_window",
    "spacer",
    "tray",
    "clock",
    "status_icons",
    "power",
];

pub const DEFAULT_COMPACT_MODULES: &[&str] = &["workspaces", "spacer", "clock", "power"];

pub const DEFAULT_STATUS_ICONS: &[&str] =
    &["lock_status", "keyboard_layout", "audio", "microphone", "network", "bluetooth", "battery"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    /// Visual style: "frame" | "island" | "floating" | "edge" | "islands" | "pills" | "notch".
    pub style: String,
    /// Bar screen edge: "left" | "right" | "top" | "bottom".
    pub position: String,
    /// Full bar thickness in dp (width on left/right; height on top/bottom).
    pub width_dp: f32,
    /// Compact bar width in dp (used by default on secondary portrait monitor).
    pub compact_width_dp: f32,
    /// Popups grow out of bars that touch the screen edge instead of floating beside them.
    pub connected_popups: bool,
    /// Where the dashboard opens: "button" (at what opened it) | "left" | "center" | "right".
    pub dashboard_position: String,
    /// Where the popups of bar buttons open, with the same choices. On vertical
    /// bars "left" is the top and "right" the bottom.
    pub popup_position: String,
    /// Slide the bar off screen until the pointer touches its edge. Not for the classic frame.
    pub auto_hide: bool,
    /// How long the bar stays after the pointer leaves it.
    pub auto_hide_delay_ms: u64,
    /// Floating margin from screen edge in dp for floating/island/islands/pills styles.
    pub pill_gap_dp: f32,
    /// Ordered list of modules for full monitors.
    /// Supported: "logo", "workspaces", "spacer", "active_window", "media", "visualizer",
    /// "weather", "sysmon", "tray", "clock", "notifications", "keyboard_layout", "status_icons", "power",
    /// "tasks" (pinned and running apps, see `[taskbar]`), "search" (a button that opens the app launcher)
    pub modules: Vec<String>,
    /// Ordered list of modules for compact monitors.
    pub compact_modules: Vec<String>,
    /// Ordered list of status icons inside the status pill.
    /// Supported: "lock_status", "keyboard_layout", "audio", "microphone", "network", "bluetooth", "battery"
    pub status_icons: Vec<String>,
    /// Workspace indicator style: "apps" | "single" | "dots" | "numbers" | "letters" | "pacman" | "lines".
    pub workspace_style: String,
    /// Workspace motion feel: "smooth" | "bouncy" | "snappy".
    pub workspace_anim: String,
    pub workspace_trail: bool,
    /// Maximum number of app icons stacked under each workspace (0 = dots only).
    pub workspace_max_icons: usize,
    /// Top/leading logo mark: "windows" | "blackhole" | "moon" | "sparkles" | "apps", or a Linux logo:
    /// "tux" | "arch" | "debian" | "ubuntu" | "fedora" | "nixos" | "mint" | "manjaro" | "opensuse" | "hyprland".
    pub logo_style: String,
    /// Logo accent palette: "default" | "theme" | "white" | "gold" | "ice" | "rose" | "violet".
    pub logo_color: String,
    /// Wrap the clock time in a primary accent pill (Oyasumi style).
    pub clock_pill: bool,
    /// Show compact date beside/above the clock.
    pub show_date: bool,
    /// Show battery percentage text next to/under the battery indicator.
    pub show_battery_pct: bool,
    /// Render Wi-Fi as 4 ascending signal bars instead of the arc icon.
    pub show_signal_bars: bool,
    /// Show active input language / keyboard layout badge in `status_icons`.
    pub show_keyboard_layout: bool,
    pub clock_show_icon: bool,
    pub clock_24h: bool,
    pub clock_show_seconds: bool,
    /// What the clock opens: "dashboard" | "calendar" (a popup of its own).
    pub clock_action: String,
    /// Bar audio visualizer style: "cava" | "mirror" | "ribbon" | "led" | "matrix" | "dual" | "pulse" | "waveform".
    pub viz_style: String,
    /// Bar audio visualizer color mode: "theme" | "gradient" | "spectrum" | "album" | "heat" | "mono".
    pub viz_color: String,
    /// Bar audio visualizer motion feel: "calm" | "balanced" | "punchy".
    pub viz_reactivity: String,
    /// Bar/column count for bar-based visualizer styles (4..=24).
    pub viz_bars: usize,
    /// Width of the horizontal visualizer slot in dp (28..=180).
    pub viz_width_dp: f32,
    /// Input gain multiplier for visualizer responsiveness (0.5..=2.0).
    pub viz_sensitivity: f32,
    /// Draw floating falling peak-hold caps on bar/LED styles.
    pub viz_peak_hold: bool,
    /// Draw soft ambient glow halo on waveforms, ribbons, and bass pulses.
    pub viz_glow: bool,
    /// Collapse the standalone `visualizer` module when system audio is silent.
    pub viz_hide_when_silent: bool,
}

/// The `tasks` bar module and how the bar relates to the Windows taskbar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskbarConfig {
    /// Pinned apps in order: executable paths, or "shell:AppsFolder\\<app id>" for Store apps.
    pub pinned: Vec<String>,
    /// Button order set by dragging, as launch targets. Apps not listed follow after.
    pub order: Vec<String>,
    /// One button per app instead of one per window.
    pub group: bool,
    /// Show titles beside the icons of running apps (top and bottom bars).
    pub show_labels: bool,
    pub label_width_dp: f32,
    pub icon_size_dp: f32,
    pub spacing_dp: f32,
    /// Running-app mark: "dot" | "line" | "pill" | "none".
    pub indicator: String,
    /// Color of the running mark: "theme" | "white" | "gold" | "ice" | "rose" | "violet".
    pub mark_color: String,
    /// Corner radius of the button behind an icon.
    pub button_rounding_dp: f32,
    /// How much icons grow under the pointer, like a dock (1 = not at all).
    pub hover_zoom: f32,
    /// Show unread counts on icons, and mark apps that ask for attention.
    pub show_badges: bool,
    /// Most buttons on a bar; the rest move into an overflow popup.
    pub max_items: usize,
    /// Each bar lists only the windows on its own monitor.
    pub this_monitor_only: bool,
    /// Show the window list and preview when hovering over a button.
    pub hover_preview: bool,
    /// Middle click on a button: "new" | "close" | "none".
    pub middle_click: String,
    /// Click on the bar logo: "dashboard" | "start_menu" | "launcher".
    pub logo_action: String,
    /// What a tap of the Windows key opens: "start_menu" | "dashboard" | "launcher".
    /// Shortcuts such as Win+E are not affected.
    pub windows_key: String,
    /// Hide the Windows taskbar while the bar is on. It comes back on exit.
    pub hide_windows_taskbar: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorOverride {
    pub enabled: bool,
    pub compact: bool,
    pub bar_width_dp: Option<f32>,
    pub border_thickness_dp: Option<f32>,
    pub modules: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InteractionConfig {
    /// Hover over bar modules reveals concave popouts (matches upstream Caelestia).
    pub hover_popouts: bool,
    /// Hover over top-center screen edge reveals dashboard drawer (matches upstream Caelestia).
    pub hover_dashboard: bool,
    /// Delay in ms before closing hovered popout/dashboard after pointer leaves.
    pub hover_close_delay_ms: u64,
    /// Automatically hide bar + border when a fullscreen app covers the monitor.
    pub hide_on_fullscreen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub dashboard: String,
    pub session: String,
    pub notifications: String,
    /// Left empty by default when launcher.mode = "external" so it never conflicts with Flow Launcher.
    pub launcher: String,
    pub toggle_bar: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    /// "external" (default, since user already runs Flow Launcher) or "builtin".
    pub mode: String,
    /// Optional command to invoke when clicking the top logo if mode == "external".
    pub external_command: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherConfig {
    pub enabled: bool,
    /// Free no-key Open-Meteo provider.
    pub provider: String,
    /// Estimate the location from the IP address. Off: use `latitude`, `longitude` and `city`.
    pub auto_location: bool,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub city: Option<String>,
    pub unit: String,
    pub refresh_minutes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaConfig {
    /// Show synced lyrics on the Media page. Looking them up sends the song's
    /// title and artist to lrclib.net.
    pub lyrics: bool,
    /// Media apps to prefer when multiple sessions are active, matched
    /// case-insensitively against the Windows app ID (earlier wins).
    pub preferred_players: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionWmConfig {
    pub ws_url: String,
    /// Compensate for MotionWM's outer gap (in dp) so tiled windows sit flush
    /// inside the rounded Caelestia screen border without exposing square corners.
    pub outer_gap_compensation_dp: f32,
}

impl Default for ShellConfig {
    fn default() -> Self {
        let mut monitors = HashMap::new();
        // Default portrait secondary monitor DISPLAY2 to compact per user choice
        monitors.insert(
            "\\\\.\\DISPLAY2".to_string(),
            MonitorOverride {
                enabled: true,
                compact: true,
                bar_width_dp: None,
                border_thickness_dp: Some(8.0),
                modules: None,
            },
        );
        Self {
            appearance: AppearanceConfig::default(),
            bar: BarConfig::default(),
            taskbar: TaskbarConfig::default(),
            monitors,
            interaction: InteractionConfig::default(),
            hotkeys: HotkeyConfig::default(),
            launcher: LauncherConfig::default(),
            weather: WeatherConfig::default(),
            media: MediaConfig::default(),
            motionwm: MotionWmConfig::default(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            profile_name: "Caelestia".to_string(),
            profile_style: "card".to_string(),
            theme: "caelestia".to_string(),
            dynamic_wallpaper: false,
            pinned_seed: "#8b68c8".to_string(),
            blur_sigma_dp: 22.0,
            surface_opacity: 0.95,
            layer_opacity: 0.92,
            border_thickness_dp: 10.0,
            border_rounding_dp: 20.0,
            border_smoothing_dp: 20.0,
            panel_rounding_dp: 28.0,
        }
    }
}

impl LauncherConfig {
    pub fn is_builtin(&self) -> bool {
        self.mode.trim().eq_ignore_ascii_case("builtin")
    }
}

impl AppearanceConfig {
    pub fn profile_kind(&self) -> ProfileStyle {
        ProfileStyle::parse(&self.profile_style)
    }
}

impl BarConfig {
    pub fn bar_style(&self) -> BarStyle {
        BarStyle::parse(&self.style)
    }

    pub fn bar_position(&self) -> BarPosition {
        BarPosition::parse(&self.position)
    }

    pub fn ws_style(&self) -> WorkspaceStyle {
        WorkspaceStyle::parse(&self.workspace_style)
    }

    pub fn ws_anim(&self) -> WorkspaceAnimStyle {
        WorkspaceAnimStyle::parse(&self.workspace_anim)
    }

    pub fn logo_kind(&self) -> LogoStyle {
        LogoStyle::parse(&self.logo_style)
    }

    pub fn viz_style_kind(&self) -> VisualizerStyle {
        VisualizerStyle::parse(&self.viz_style)
    }

    pub fn viz_color_kind(&self) -> VisualizerColor {
        VisualizerColor::parse(&self.viz_color)
    }

    pub fn viz_reactivity_kind(&self) -> VisualizerReactivity {
        VisualizerReactivity::parse(&self.viz_reactivity)
    }

    /// The classic frame, whose border runs around the whole screen.
    pub fn is_classic_frame(&self) -> bool {
        self.bar_style().has_frame() && self.bar_position() == BarPosition::Left
    }

    /// Whether popups join a borderless bar. The classic frame always does this its own way.
    pub fn popups_connect(&self) -> bool {
        self.connected_popups && !self.is_classic_frame() && matches!(self.bar_style(), BarStyle::Edge | BarStyle::Frame)
    }

    pub fn dashboard_place(&self) -> PanelPlace {
        PanelPlace::parse(&self.dashboard_position)
    }

    pub fn clock_action_kind(&self) -> ClockAction {
        ClockAction::parse(&self.clock_action)
    }

    pub fn popup_place(&self) -> PanelPlace {
        PanelPlace::parse(&self.popup_position)
    }

    pub fn auto_hides(&self) -> bool {
        self.auto_hide && !self.is_classic_frame()
    }

    pub fn is_island(&self) -> bool {
        !self.bar_style().has_frame()
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            style: "frame".into(),
            position: "left".into(),
            width_dp: 60.0,
            compact_width_dp: 46.0,
            connected_popups: false,
            dashboard_position: "center".into(),
            popup_position: "button".into(),
            auto_hide: false,
            auto_hide_delay_ms: 500,
            pill_gap_dp: 8.0,
            modules: DEFAULT_MODULES.iter().copied().map(String::from).collect(),
            compact_modules: DEFAULT_COMPACT_MODULES.iter().copied().map(String::from).collect(),
            status_icons: DEFAULT_STATUS_ICONS.iter().copied().map(String::from).collect(),
            workspace_style: "apps".into(),
            workspace_anim: "smooth".into(),
            workspace_trail: true,
            workspace_max_icons: 5,
            logo_style: "windows".into(),
            logo_color: "default".into(),
            clock_pill: false,
            show_date: true,
            show_battery_pct: true,
            show_signal_bars: false,
            show_keyboard_layout: true,
            clock_show_icon: true,
            clock_24h: true,
            clock_show_seconds: false,
            clock_action: "dashboard".into(),
            viz_style: "cava".into(),
            viz_color: "theme".into(),
            viz_reactivity: "balanced".into(),
            viz_bars: 12,
            viz_width_dp: 64.0,
            viz_sensitivity: 1.0,
            viz_peak_hold: true,
            viz_glow: true,
            viz_hide_when_silent: false,
        }
    }
}

impl TaskbarConfig {
    pub fn indicator_kind(&self) -> TaskIndicator {
        TaskIndicator::parse(&self.indicator)
    }

    pub fn middle_click_kind(&self) -> MiddleClick {
        MiddleClick::parse(&self.middle_click)
    }

    pub fn logo_action_kind(&self) -> LogoAction {
        LogoAction::parse(&self.logo_action)
    }

    pub fn windows_key_kind(&self) -> WindowsKey {
        WindowsKey::parse(&self.windows_key)
    }
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            order: Vec::new(),
            group: true,
            show_labels: false,
            label_width_dp: 120.0,
            icon_size_dp: 22.0,
            spacing_dp: 4.0,
            indicator: "dot".into(),
            mark_color: "theme".into(),
            button_rounding_dp: 8.0,
            hover_zoom: 1.35,
            show_badges: true,
            max_items: 14,
            this_monitor_only: false,
            hover_preview: true,
            middle_click: "new".into(),
            logo_action: "dashboard".into(),
            windows_key: "start_menu".into(),
            hide_windows_taskbar: false,
        }
    }
}

impl Default for MonitorOverride {
    fn default() -> Self {
        Self {
            enabled: true,
            compact: false,
            bar_width_dp: None,
            border_thickness_dp: None,
            modules: None,
        }
    }
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            hover_popouts: true,
            hover_dashboard: true,
            hover_close_delay_ms: 280,
            hide_on_fullscreen: true,
        }
    }
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            dashboard: "Alt+Shift+D".into(),
            session: "Alt+Shift+P".into(),
            notifications: "Alt+Shift+N".into(),
            launcher: String::new(),
            toggle_bar: "Alt+Shift+B".into(),
        }
    }
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            mode: "external".into(),
            external_command: String::new(),
        }
    }
}

impl WeatherConfig {
    /// Whether there is a place to ask the weather for.
    pub fn has_location(&self) -> bool {
        self.auto_location || (self.latitude.is_some() && self.longitude.is_some())
    }
}

impl Default for WeatherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: "open_meteo".into(),
            auto_location: true,
            latitude: None,
            longitude: None,
            city: None,
            unit: "celsius".into(),
            refresh_minutes: 30,
        }
    }
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            lyrics: true,
            preferred_players: vec!["spotify".into()],
        }
    }
}

impl Default for MotionWmConfig {
    fn default() -> Self {
        Self {
            ws_url: "ws://127.0.0.1:6123".into(),
            outer_gap_compensation_dp: 0.0,
        }
    }
}

fn clamp_f32(dst: &mut f32, default: f32, min: f32, max: f32) {
    *dst = if dst.is_finite() { *dst } else { default }.clamp(min, max);
}

fn clamp_opt_f32(dst: &mut Option<f32>, min: f32, max: f32) {
    *dst = dst.filter(|v| v.is_finite()).map(|v| v.clamp(min, max));
}

fn clamp_opt_f64(dst: &mut Option<f64>, min: f64, max: f64) {
    *dst = dst.filter(|v| v.is_finite()).map(|v| v.clamp(min, max));
}

impl ShellConfig {
    /// Parses TOML or JSON config cleanly, falling back to defaults for any missing fields.
    pub fn parse_str(input: &str) -> Result<Self, String> {
        let body = input.strip_prefix('\u{feff}').unwrap_or(input);
        let trimmed = body.trim_start();
        let mut cfg: Self = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed).map_err(|e| format!("JSON config error: {e}"))?
        } else {
            toml::from_str(body).map_err(|e| format!("TOML config error: {e}"))?
        };
        cfg.sanitize();
        Ok(cfg)
    }

    fn sanitize(&mut self) {
        let ad = AppearanceConfig::default();
        let a = &mut self.appearance;
        clamp_f32(&mut a.blur_sigma_dp, ad.blur_sigma_dp, 0.0, 64.0);
        clamp_f32(&mut a.surface_opacity, ad.surface_opacity, 0.0, 1.0);
        clamp_f32(&mut a.layer_opacity, ad.layer_opacity, 0.0, 1.0);
        clamp_f32(&mut a.border_thickness_dp, ad.border_thickness_dp, 0.0, 40.0);
        clamp_f32(&mut a.border_rounding_dp, ad.border_rounding_dp, 0.0, 32.0);
        clamp_f32(&mut a.border_smoothing_dp, ad.border_smoothing_dp, 0.0, 48.0);
        clamp_f32(&mut a.panel_rounding_dp, ad.panel_rounding_dp, 8.0, 32.0);

        let bd = BarConfig::default();
        let b = &mut self.bar;
        clamp_f32(&mut b.width_dp, bd.width_dp, 24.0, 160.0);
        clamp_f32(&mut b.compact_width_dp, bd.compact_width_dp, 24.0, 160.0);
        clamp_f32(&mut b.pill_gap_dp, bd.pill_gap_dp, 2.0, 20.0);
        b.workspace_max_icons = b.workspace_max_icons.min(8);
        b.viz_bars = b.viz_bars.clamp(4, 24);
        b.auto_hide_delay_ms = b.auto_hide_delay_ms.min(5000);
        clamp_f32(&mut b.viz_width_dp, bd.viz_width_dp, 28.0, 180.0);
        clamp_f32(&mut b.viz_sensitivity, bd.viz_sensitivity, 0.5, 2.0);

        let td = TaskbarConfig::default();
        let t = &mut self.taskbar;
        clamp_f32(&mut t.icon_size_dp, td.icon_size_dp, 14.0, 40.0);
        clamp_f32(&mut t.spacing_dp, td.spacing_dp, 0.0, 16.0);
        clamp_f32(&mut t.label_width_dp, td.label_width_dp, 40.0, 240.0);
        clamp_f32(&mut t.button_rounding_dp, td.button_rounding_dp, 0.0, 20.0);
        clamp_f32(&mut t.hover_zoom, td.hover_zoom, 1.0, 1.6);
        t.max_items = t.max_items.clamp(3, 30);
        t.order.truncate(crate::tasks::MAX_ORDER);

        self.interaction.hover_close_delay_ms = self.interaction.hover_close_delay_ms.min(5000);

        for m in self.monitors.values_mut() {
            clamp_opt_f32(&mut m.bar_width_dp, 24.0, 160.0);
            clamp_opt_f32(&mut m.border_thickness_dp, 0.0, 40.0);
        }
        clamp_opt_f64(&mut self.weather.latitude, -90.0, 90.0);
        clamp_opt_f64(&mut self.weather.longitude, -180.0, 180.0);
        clamp_f32(
            &mut self.motionwm.outer_gap_compensation_dp,
            MotionWmConfig::default().outer_gap_compensation_dp,
            0.0,
            48.0,
        );
    }

    /// Whether moving to `next` changes window or reserved screen space, so the
    /// bar has to be built again. Everything else can change in place.
    pub fn needs_rebuild(&self, next: &Self) -> bool {
        let (a, b) = (&self.appearance, &next.appearance);
        let framed_now = self.bar.bar_style().has_frame() && self.bar.bar_position() == BarPosition::Left;
        let framed_next = next.bar.bar_style().has_frame() && next.bar.bar_position() == BarPosition::Left;
        let frame_geom_changed = (framed_now || framed_next)
            && (a.border_thickness_dp != b.border_thickness_dp
                || a.border_rounding_dp != b.border_rounding_dp
                || a.border_smoothing_dp != b.border_smoothing_dp);
        self.monitors != next.monitors
            || framed_now != framed_next
            || self.bar.bar_position() != next.bar.bar_position()
            || self.bar.width_dp != next.bar.width_dp
            || self.bar.auto_hides() != next.bar.auto_hides()
            || self.bar.compact_width_dp != next.bar.compact_width_dp
            || frame_geom_changed
            || a.panel_rounding_dp != b.panel_rounding_dp
            || self.taskbar.hide_windows_taskbar != next.taskbar.hide_windows_taskbar
            || self.motionwm.outer_gap_compensation_dp != next.motionwm.outer_gap_compensation_dp
    }

    pub fn to_pretty_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Resolves effective (bar_width_dp, border_thickness_dp, modules) for a given monitor.
    pub fn resolved_monitor<'a>(&'a self, device_name: &str, is_portrait: bool) -> (f32, f32, bool, &'a [String]) {
        let island = !self.bar.bar_style().has_frame() || self.bar.bar_position() != BarPosition::Left;
        if let Some(ov) = self.monitors.get(device_name) {
            let compact = ov.compact;
            let bar_w = ov.bar_width_dp.unwrap_or(if compact {
                self.bar.compact_width_dp
            } else {
                self.bar.width_dp
            });
            let bt = if island { 0.0 } else { ov.border_thickness_dp.unwrap_or(self.appearance.border_thickness_dp) };
            let mods = ov.modules.as_deref().unwrap_or(if compact {
                &self.bar.compact_modules
            } else {
                &self.bar.modules
            });
            (bar_w, bt, compact, mods)
        } else {
            let compact = is_portrait;
            let bar_w = if compact { self.bar.compact_width_dp } else { self.bar.width_dp };
            let bt = if island {
                0.0
            } else if compact {
                (self.appearance.border_thickness_dp * 0.8).max(6.0)
            } else {
                self.appearance.border_thickness_dp
            };
            let mods = if compact { &self.bar.compact_modules } else { &self.bar.modules };
            (bar_w, bt, compact, mods)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_toml_and_json_and_monitor_resolution() {
        let cfg = ShellConfig::default();
        let toml_str = cfg.to_pretty_toml();
        let parsed = ShellConfig::parse_str(&toml_str).unwrap();
        assert_eq!(parsed.appearance.theme, "caelestia");
        assert!(parsed.interaction.hover_popouts);
        assert!(parsed.interaction.hover_dashboard);
        assert_eq!(parsed.launcher.mode, "external");
        assert_eq!(parsed.weather.provider, "open_meteo");
        assert_eq!(parsed.media.preferred_players, vec!["spotify"]);

        let custom_media = ShellConfig::parse_str("[media]\npreferred_players = [\"spotify\", \"vlc\"]\n").unwrap();
        assert_eq!(custom_media.media.preferred_players, vec!["spotify", "vlc"]);
        assert_eq!(parsed.hotkeys.toggle_bar, "Alt+Shift+B");

        let default_hotkey = ShellConfig::parse_str("[hotkeys]\ndashboard = \"Alt+D\"\n").unwrap();
        assert_eq!(default_hotkey.hotkeys.toggle_bar, "Alt+Shift+B");

        let custom_hotkey =
            ShellConfig::parse_str("[hotkeys]\ntoggle_bar = \"Ctrl+Alt+B\"\n").unwrap();
        assert_eq!(custom_hotkey.hotkeys.toggle_bar, "Ctrl+Alt+B");

        let (w1, _, c1, m1) = parsed.resolved_monitor("\\\\.\\DISPLAY1", false);
        assert_eq!(w1, 60.0);
        assert!(!c1);
        assert!(m1.iter().any(|m| m == "active_window"));

        let (w2, _, c2, m2) = parsed.resolved_monitor("\\\\.\\DISPLAY2", true);
        assert_eq!(w2, 46.0);
        assert!(c2);
        assert_eq!(m2, &["workspaces", "spacer", "clock", "power"]);

        // Also test JSON override
        let json = r#"{"appearance":{"blur_sigma_dp":24.0},"bar":{"modules":["workspaces","clock"]}}"#;
        let jcfg = ShellConfig::parse_str(json).unwrap();
        assert_eq!(jcfg.appearance.blur_sigma_dp, 24.0);
        assert_eq!(jcfg.bar.modules, vec!["workspaces", "clock"]);
    }

    #[test]
    fn panels_stay_on_screen_wherever_they_are_placed() {
        use PanelPlace::*;
        for (place, anchor, want) in [
            (Button, 500.0, 400.0), (Button, 5.0, 20.0), (Button, 990.0, 780.0),
            (Left, 500.0, 20.0), (Center, 5.0, 400.0), (Right, 5.0, 780.0),
        ] {
            assert_eq!(place.start(anchor, 200.0, 20.0, 980.0), want, "{place:?} at {anchor}");
            // A panel wider than the room starts at the near end.
            assert_eq!(place.start(anchor, 2000.0, 20.0, 980.0), 20.0);
        }
        let bar = BarConfig::default();
        assert_eq!((bar.dashboard_place(), bar.popup_place()), (Center, Button));
    }

    #[test]
    fn old_glazewm_section_still_configures_motionwm() {
        for name in ["glazewm", "motionwm"] {
            let toml = format!("[{name}]\nws_url = \"ws://127.0.0.1:7000\"\n");
            assert_eq!(ShellConfig::parse_str(&toml).unwrap().motionwm.ws_url, "ws://127.0.0.1:7000");
        }
        assert!(ShellConfig::default().to_pretty_toml().contains("[motionwm]"));
    }

    #[test]
    fn parse_str_sanitizes_non_finite_floats_and_clamps_opacity() {
        let toml = r#"
[appearance]
surface_opacity = nan
layer_opacity = inf
blur_sigma_dp = nan
border_thickness_dp = -inf

[bar]
width_dp = nan
compact_width_dp = inf

[weather]
latitude = nan
longitude = inf

[motionwm]
outer_gap_compensation_dp = nan

[monitors."\\\\.\\DISPLAY1"]
bar_width_dp = nan
border_thickness_dp = inf
"#;
        let cfg = ShellConfig::parse_str(toml).unwrap();
        assert_eq!(cfg.appearance.surface_opacity, AppearanceConfig::default().surface_opacity);
        assert_eq!(cfg.appearance.layer_opacity, AppearanceConfig::default().layer_opacity);
        assert!(cfg.appearance.surface_opacity.is_finite());
        assert!(cfg.appearance.layer_opacity.is_finite());
        assert!((0.0..=1.0).contains(&cfg.appearance.surface_opacity));
        assert!((0.0..=1.0).contains(&cfg.appearance.layer_opacity));
        assert_eq!(cfg.appearance.blur_sigma_dp, AppearanceConfig::default().blur_sigma_dp);
        assert_eq!(
            cfg.appearance.border_thickness_dp,
            AppearanceConfig::default().border_thickness_dp
        );
        assert_eq!(cfg.bar.width_dp, BarConfig::default().width_dp);
        assert_eq!(cfg.bar.compact_width_dp, BarConfig::default().compact_width_dp);
        assert!(cfg.weather.latitude.is_none());
        assert!(cfg.weather.longitude.is_none());
        assert_eq!(
            cfg.motionwm.outer_gap_compensation_dp,
            MotionWmConfig::default().outer_gap_compensation_dp
        );
        let monitor = cfg.monitors.get("\\\\.\\DISPLAY1").unwrap();
        assert!(monitor.bar_width_dp.is_none());
        assert!(monitor.border_thickness_dp.is_none());

        let clamped =
            ShellConfig::parse_str("[appearance]\nsurface_opacity = 5.0\nlayer_opacity = -1.0\n")
                .unwrap();
        assert_eq!(clamped.appearance.surface_opacity, 1.0);
        assert_eq!(clamped.appearance.layer_opacity, 0.0);
    }
}
