//! Changes made on the settings page, written back to the config file in place.

use serde_json::Value;

use crate::config::{BarConfig, ShellConfig, TaskbarConfig, DEFAULT_MODULES};

/// One change from the settings page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    Theme(&'static str),
    WallpaperColors(bool),
    FrameOpacity(f32),
    CardOpacity(f32),
    Frosted(bool),
    BlurSigma(f32),
    BarStyle(&'static str),
    BarPosition(&'static str),
    BarWidth(f32),
    BorderThickness(f32),
    BorderRounding(f32),
    PanelRounding(f32),
    PillGap(f32),
    /// Show or hide a bar module, such as "tray".
    Module(&'static str, bool),
    /// Status icons on compact (second screen) bars.
    CompactStatus(bool),
    /// App buttons on compact (second screen) bars.
    CompactTasks(bool),
    WorkspaceStyle(&'static str),
    WorkspaceAnim(&'static str),
    WorkspaceTrail(bool),
    WorkspaceMaxIcons(usize),
    LogoStyle(&'static str),
    LogoColor(&'static str),
    ClockPill(bool),
    ShowDate(bool),
    ShowBatteryPct(bool),
    ShowSignalBars(bool),
    ShowKeyboardLayout(bool),
    Clock24h(bool),
    ClockSeconds(bool),
    HoverDashboard(bool),
    HoverPopouts(bool),
    HideOnFullscreen(bool),
    Lyrics(bool),
    /// Weather for the place the IP address points to, instead of a chosen one.
    WeatherAutoLocation(bool),
    WeatherPlace { latitude: f64, longitude: f64, city: &'static str },
    VizStyle(&'static str),
    VizColor(&'static str),
    VizReactivity(&'static str),
    VizBars(usize),
    VizWidth(f32),
    VizSensitivity(f32),
    VizPeakHold(bool),
    VizGlow(bool),
    VizHideWhenSilent(bool),
    TaskGroup(bool),
    TaskLabels(bool),
    TaskThisMonitor(bool),
    TaskHoverPreview(bool),
    TaskIndicator(&'static str),
    TaskMiddleClick(&'static str),
    TaskIconSize(f32),
    TaskSpacing(f32),
    TaskLabelWidth(f32),
    TaskMaxItems(usize),
    TaskMarkColor(&'static str),
    /// App buttons in the middle of the bar (`true`) or at its start.
    TasksCentered(bool),
    TaskRounding(f32),
    TaskZoom(f32),
    TaskBadges(bool),
    ConnectedPopups(bool),
    ProfileStyle(&'static str),
    /// The app launcher, with a hotkey when it has none yet.
    BuiltinLauncher(bool),
    DashboardPosition(&'static str),
    PopupPosition(&'static str),
    ClockAction(&'static str),
    AutoHide(bool),
    LogoAction(&'static str),
    WindowsKey(&'static str),
    HideWindowsTaskbar(bool),
    /// Move the bar module at an index one place later (`true`) or earlier.
    MoveModule(usize, bool),
    /// Add a flexible gap to the end of the bar.
    AddSpacer,
    /// Remove the last flexible gap.
    RemoveSpacer,
    /// Apply a complete curated preset ("caelestia" | "oyasumi" | "focus" | "minimal" | "everything" | "taskbar").
    ApplyPreset(&'static str),
}

/// A changed `[section] key` in the config file.
pub type Field = (&'static str, &'static str);

/// Set with the built-in launcher when no other key was chosen.
const LAUNCHER_HOTKEY: &str = "Alt+Shift+Space";

/// The blur used when frosted glass is switched on.
const FROSTED_SIGMA_DP: f32 = 22.0;

/// Single authoritative preset definition shared by `apply_preset` and the Settings Hub UI.
#[derive(Clone, Copy, Debug)]
pub struct PresetSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub sub: &'static str,
    pub style: &'static str,
    pub position: &'static str,
    pub width_dp: f32,
    pub logo_style: &'static str,
    pub logo_color: &'static str,
    pub workspace_style: &'static str,
    pub workspace_anim: &'static str,
    pub clock_pill: bool,
    pub show_date: bool,
    pub show_battery_pct: bool,
    pub show_signal_bars: bool,
    pub connected_popups: bool,
    pub modules: &'static [&'static str],
}

impl PresetSpec {
    /// Applies this preset directly to `cfg.bar`.
    pub fn apply(&self, bar: &mut BarConfig) {
        bar.style = self.style.into();
        bar.position = self.position.into();
        bar.width_dp = self.width_dp;
        bar.logo_style = self.logo_style.into();
        bar.logo_color = self.logo_color.into();
        bar.workspace_style = self.workspace_style.into();
        bar.workspace_anim = self.workspace_anim.into();
        bar.clock_pill = self.clock_pill;
        bar.show_date = self.show_date;
        bar.show_battery_pct = self.show_battery_pct;
        bar.show_signal_bars = self.show_signal_bars;
        bar.connected_popups = self.connected_popups;
        bar.modules = self.modules.iter().copied().map(String::from).collect();
    }

    /// True if `cfg.bar` matches this preset's defining layout traits.
    pub fn matches(&self, bar: &BarConfig) -> bool {
        let has = |id: &str| bar.modules.iter().any(|m| m == id);
        bar.style.eq_ignore_ascii_case(self.style)
            && bar.position.eq_ignore_ascii_case(self.position)
            && bar.workspace_style.eq_ignore_ascii_case(self.workspace_style)
            && bar.clock_pill == self.clock_pill
            && bar.show_date == self.show_date
            && has("logo") == self.modules.contains(&"logo")
            && has("sysmon") == self.modules.contains(&"sysmon")
            && has("media") == self.modules.contains(&"media")
    }
}

pub const PRESETS: &[PresetSpec] = &[
    PresetSpec {
        id: "caelestia", label: "Caelestia", sub: "Classic frame",
        style: "frame", position: "left", width_dp: 60.0,
        logo_style: "windows", logo_color: "default",
        workspace_style: "apps", workspace_anim: "smooth",
        clock_pill: false, show_date: true, show_battery_pct: true, show_signal_bars: false, connected_popups: false,
        modules: DEFAULT_MODULES,
    },
    PresetSpec {
        id: "oyasumi", label: "Oyasumi", sub: "Top island",
        style: "island", position: "top", width_dp: 46.0,
        logo_style: "blackhole", logo_color: "default",
        workspace_style: "dots", workspace_anim: "bouncy",
        clock_pill: true, show_date: true, show_battery_pct: true, show_signal_bars: true, connected_popups: false,
        modules: &["logo", "workspaces", "clock", "weather", "status_icons", "power"],
    },
    PresetSpec {
        id: "focus", label: "Focus", sub: "3 quiet pills",
        style: "islands", position: "top", width_dp: 44.0,
        logo_style: "windows", logo_color: "default",
        workspace_style: "apps", workspace_anim: "snappy",
        clock_pill: true, show_date: false, show_battery_pct: true, show_signal_bars: true, connected_popups: false,
        modules: &["workspaces", "spacer", "clock", "spacer", "status_icons", "power"],
    },
    PresetSpec {
        id: "minimal", label: "Minimal", sub: "Dots & clock",
        style: "island", position: "top", width_dp: 42.0,
        logo_style: "moon", logo_color: "default",
        workspace_style: "dots", workspace_anim: "smooth",
        clock_pill: true, show_date: false, show_battery_pct: false, show_signal_bars: false, connected_popups: false,
        modules: &["workspaces", "clock", "status_icons", "power"],
    },
    PresetSpec {
        id: "everything", label: "Everything", sub: "All modules",
        style: "floating", position: "top", width_dp: 48.0,
        logo_style: "sparkles", logo_color: "theme",
        workspace_style: "apps", workspace_anim: "bouncy",
        clock_pill: true, show_date: true, show_battery_pct: true, show_signal_bars: true, connected_popups: false,
        modules: &[
            "logo", "workspaces", "media", "spacer", "clock", "weather", "spacer",
            "sysmon", "tray", "notifications", "status_icons", "power",
        ],
    },
    PresetSpec {
        id: "taskbar", label: "Taskbar", sub: "Dock & popups",
        style: "edge", position: "bottom", width_dp: 48.0,
        logo_style: "windows", logo_color: "default",
        workspace_style: "numbers", workspace_anim: "smooth",
        clock_pill: false, show_date: true, show_battery_pct: true, show_signal_bars: false, connected_popups: true,
        modules: &[
            "logo", "search", "workspaces", "spacer", "tasks", "spacer",
            "tray", "status_icons", "clock", "notifications", "power",
        ],
    },
];

const PRESET_FIELDS: &[Field] = &[
    ("bar", "style"), ("bar", "position"), ("bar", "width_dp"), ("bar", "logo_style"),
    ("bar", "logo_color"), ("bar", "workspace_style"), ("bar", "workspace_anim"),
    ("bar", "clock_pill"), ("bar", "show_date"), ("bar", "show_battery_pct"),
    ("bar", "show_signal_bars"), ("bar", "connected_popups"), ("bar", "modules"),
];

/// What the Taskbar preset sets besides the bar: how app buttons look and behave.
const TASKBAR_LOOK_FIELDS: &[Field] = &[
    ("taskbar", "group"), ("taskbar", "show_labels"), ("taskbar", "icon_size_dp"),
    ("taskbar", "spacing_dp"), ("taskbar", "indicator"), ("taskbar", "mark_color"),
    ("taskbar", "button_rounding_dp"), ("taskbar", "hover_zoom"), ("taskbar", "show_badges"),
    ("taskbar", "max_items"), ("taskbar", "hover_preview"),
];

/// Resets the look of the app buttons. Pins, their order, click actions and the
/// Windows taskbar are choices of the user, which no preset should undo.
fn reset_taskbar_look(taskbar: &mut TaskbarConfig) {
    let d = TaskbarConfig::default();
    *taskbar = TaskbarConfig {
        pinned: std::mem::take(&mut taskbar.pinned),
        order: std::mem::take(&mut taskbar.order),
        label_width_dp: taskbar.label_width_dp,
        this_monitor_only: taskbar.this_monitor_only,
        middle_click: std::mem::take(&mut taskbar.middle_click),
        logo_action: std::mem::take(&mut taskbar.logo_action),
        windows_key: std::mem::take(&mut taskbar.windows_key),
        hide_windows_taskbar: taskbar.hide_windows_taskbar,
        ..d
    };
}

const RESET_DEFAULTS_FIELDS: &[Field] = &[
    ("appearance", "profile_style"), ("appearance", "theme"), ("appearance", "dynamic_wallpaper"), ("appearance", "pinned_seed"),
    ("appearance", "blur_sigma_dp"),
    ("appearance", "surface_opacity"), ("appearance", "layer_opacity"),
    ("appearance", "border_thickness_dp"), ("appearance", "border_rounding_dp"),
    ("appearance", "border_smoothing_dp"), ("appearance", "panel_rounding_dp"),
    ("bar", "style"), ("bar", "position"), ("bar", "width_dp"), ("bar", "compact_width_dp"),
    ("bar", "pill_gap_dp"), ("bar", "modules"), ("bar", "compact_modules"),
    ("bar", "status_icons"), ("bar", "workspace_trail"), ("bar", "workspace_style"),
    ("bar", "workspace_anim"), ("bar", "workspace_max_icons"), ("bar", "logo_style"),
    ("bar", "logo_color"), ("bar", "clock_show_icon"), ("bar", "clock_24h"),
    ("bar", "clock_show_seconds"), ("bar", "clock_pill"), ("bar", "show_date"),
    ("bar", "show_battery_pct"), ("bar", "show_signal_bars"), ("bar", "show_keyboard_layout"),
    ("bar", "viz_style"),
    ("bar", "viz_color"), ("bar", "viz_reactivity"), ("bar", "viz_bars"),
    ("bar", "viz_width_dp"), ("bar", "viz_sensitivity"), ("bar", "viz_peak_hold"),
    ("bar", "viz_glow"), ("bar", "viz_hide_when_silent"),
    ("interaction", "hover_popouts"), ("interaction", "hover_dashboard"),
    ("interaction", "hover_close_delay_ms"), ("interaction", "hide_on_fullscreen"),
    ("media", "lyrics"),
    ("taskbar", "group"), ("taskbar", "show_labels"), ("taskbar", "label_width_dp"),
    ("taskbar", "icon_size_dp"), ("taskbar", "spacing_dp"), ("taskbar", "indicator"),
    ("taskbar", "mark_color"), ("taskbar", "button_rounding_dp"), ("taskbar", "hover_zoom"),
    ("taskbar", "show_badges"), ("bar", "connected_popups"),
    ("bar", "clock_action"), ("bar", "dashboard_position"), ("bar", "popup_position"), ("bar", "auto_hide"), ("bar", "auto_hide_delay_ms"),
    ("taskbar", "max_items"), ("taskbar", "this_monitor_only"), ("taskbar", "hover_preview"),
    ("taskbar", "middle_click"), ("taskbar", "logo_action"), ("taskbar", "windows_key"), ("taskbar", "hide_windows_taskbar"),
];

#[inline]
fn set_clamped(dst: &mut f32, value: f32, min: f32, max: f32) {
    if value.is_finite() {
        *dst = value.clamp(min, max);
    }
}

impl Setting {
    /// Whether "Reset defaults" leaves this change alone, so that it still has to be saved.
    pub fn survives_reset(self) -> bool {
        !self.apply_fields(&mut ShellConfig::default()).iter().any(|field| RESET_DEFAULTS_FIELDS.contains(field))
    }

    /// Applies the change and returns all config fields modified.
    pub fn apply_fields(self, cfg: &mut ShellConfig) -> Vec<Field> {
        match self {
            Self::ApplyPreset(name) => {
                let mut fields = apply_preset(cfg, name).to_vec();
                if name == "taskbar" {
                    fields.extend_from_slice(TASKBAR_LOOK_FIELDS);
                }
                fields
            }
            Self::ShowKeyboardLayout(on) => {
                apply_show_keyboard_layout(cfg, on);
                vec![("bar", "show_keyboard_layout"), ("bar", "status_icons")]
            }
            Self::BuiltinLauncher(_) => {
                self.apply(cfg);
                vec![("launcher", "mode"), ("hotkeys", "launcher")]
            }
            Self::WeatherPlace { .. } => {
                self.apply(cfg);
                ["auto_location", "latitude", "longitude", "city"].map(|key| ("weather", key)).to_vec()
            }
            Self::TasksCentered(_) => {
                self.apply(cfg);
                vec![("bar", "modules"), ("bar", "compact_modules")]
            }
            other => vec![other.apply(cfg)],
        }
    }

    /// Applies the change and returns the primary field it changed.
    pub fn apply(self, cfg: &mut ShellConfig) -> Field {
        macro_rules! set {
            ($dst:expr, $val:expr, $field:expr) => {{
                $dst = $val;
                $field
            }};
            (str $dst:expr, $val:expr, $field:expr) => {{
                $dst = $val.into();
                $field
            }};
            (f32 $dst:expr, $val:expr, $slider:expr, $field:expr) => {{
                let (lo, hi) = $slider.range();
                set_clamped(&mut $dst, $val, lo, hi);
                $field
            }};
        }
        match self {
            Self::Theme(v) => set!(str cfg.appearance.theme, v, ("appearance", "theme")),
            Self::WallpaperColors(on) => set!(cfg.appearance.dynamic_wallpaper, on, ("appearance", "dynamic_wallpaper")),
            Self::FrameOpacity(v) => {
                set_clamped(&mut cfg.appearance.surface_opacity, v, 0.0, 1.0);
                ("appearance", "surface_opacity")
            }
            Self::CardOpacity(v) => {
                set_clamped(&mut cfg.appearance.layer_opacity, v, 0.0, 1.0);
                ("appearance", "layer_opacity")
            }
            Self::Frosted(on) => set!(
                cfg.appearance.blur_sigma_dp,
                if on { FROSTED_SIGMA_DP } else { 0.0 },
                ("appearance", "blur_sigma_dp")
            ),
            Self::BlurSigma(v) => set!(f32 cfg.appearance.blur_sigma_dp, v, Slider::BlurSigma, ("appearance", "blur_sigma_dp")),
            Self::BarStyle(v) => set!(str cfg.bar.style, v, ("bar", "style")),
            Self::BarPosition(v) => set!(str cfg.bar.position, v, ("bar", "position")),
            Self::BarWidth(v) => set!(f32 cfg.bar.width_dp, v, Slider::BarWidth, ("bar", "width_dp")),
            Self::BorderThickness(v) => set!(f32 cfg.appearance.border_thickness_dp, v, Slider::BorderThickness, ("appearance", "border_thickness_dp")),
            Self::BorderRounding(v) => set!(f32 cfg.appearance.border_rounding_dp, v, Slider::BorderRounding, ("appearance", "border_rounding_dp")),
            Self::PanelRounding(v) => set!(f32 cfg.appearance.panel_rounding_dp, v, Slider::PanelRounding, ("appearance", "panel_rounding_dp")),
            Self::PillGap(v) => set!(f32 cfg.bar.pill_gap_dp, v, Slider::PillGap, ("bar", "pill_gap_dp")),
            Self::Module(name, show) => {
                show_module(&mut cfg.bar.modules, name, show);
                ("bar", "modules")
            }
            Self::CompactStatus(show) => {
                show_module(&mut cfg.bar.compact_modules, "status_icons", show);
                ("bar", "compact_modules")
            }
            Self::CompactTasks(show) => {
                show_module(&mut cfg.bar.compact_modules, "tasks", show);
                ("bar", "compact_modules")
            }
            Self::WorkspaceStyle(v) => set!(str cfg.bar.workspace_style, v, ("bar", "workspace_style")),
            Self::WorkspaceAnim(v) => set!(str cfg.bar.workspace_anim, v, ("bar", "workspace_anim")),
            Self::WorkspaceTrail(on) => set!(cfg.bar.workspace_trail, on, ("bar", "workspace_trail")),
            Self::WorkspaceMaxIcons(max) => set!(cfg.bar.workspace_max_icons, max.min(8), ("bar", "workspace_max_icons")),
            Self::LogoStyle(v) => set!(str cfg.bar.logo_style, v, ("bar", "logo_style")),
            Self::LogoColor(v) => set!(str cfg.bar.logo_color, v, ("bar", "logo_color")),
            Self::ClockPill(on) => set!(cfg.bar.clock_pill, on, ("bar", "clock_pill")),
            Self::ShowDate(on) => set!(cfg.bar.show_date, on, ("bar", "show_date")),
            Self::ShowBatteryPct(on) => set!(cfg.bar.show_battery_pct, on, ("bar", "show_battery_pct")),
            Self::ShowSignalBars(on) => set!(cfg.bar.show_signal_bars, on, ("bar", "show_signal_bars")),
            Self::ShowKeyboardLayout(on) => {
                apply_show_keyboard_layout(cfg, on);
                ("bar", "show_keyboard_layout")
            }
            Self::Clock24h(on) => set!(cfg.bar.clock_24h, on, ("bar", "clock_24h")),
            Self::ClockSeconds(on) => set!(cfg.bar.clock_show_seconds, on, ("bar", "clock_show_seconds")),
            Self::HoverDashboard(on) => set!(cfg.interaction.hover_dashboard, on, ("interaction", "hover_dashboard")),
            Self::HoverPopouts(on) => set!(cfg.interaction.hover_popouts, on, ("interaction", "hover_popouts")),
            Self::HideOnFullscreen(on) => set!(cfg.interaction.hide_on_fullscreen, on, ("interaction", "hide_on_fullscreen")),
            Self::Lyrics(on) => set!(cfg.media.lyrics, on, ("media", "lyrics")),
            Self::WeatherAutoLocation(on) => set!(cfg.weather.auto_location, on, ("weather", "auto_location")),
            Self::WeatherPlace { latitude, longitude, city } => {
                cfg.weather.auto_location = false;
                cfg.weather.latitude = Some(latitude);
                cfg.weather.longitude = Some(longitude);
                cfg.weather.city = Some(city.into());
                ("weather", "latitude")
            }
            Self::VizStyle(v) => set!(str cfg.bar.viz_style, v, ("bar", "viz_style")),
            Self::VizColor(v) => set!(str cfg.bar.viz_color, v, ("bar", "viz_color")),
            Self::VizReactivity(v) => set!(str cfg.bar.viz_reactivity, v, ("bar", "viz_reactivity")),
            Self::VizBars(n) => set!(cfg.bar.viz_bars, n.clamp(4, 24), ("bar", "viz_bars")),
            Self::VizWidth(v) => set!(f32 cfg.bar.viz_width_dp, v, Slider::VizWidth, ("bar", "viz_width_dp")),
            Self::VizSensitivity(v) => set!(f32 cfg.bar.viz_sensitivity, v, Slider::VizSensitivity, ("bar", "viz_sensitivity")),
            Self::VizPeakHold(on) => set!(cfg.bar.viz_peak_hold, on, ("bar", "viz_peak_hold")),
            Self::VizGlow(on) => set!(cfg.bar.viz_glow, on, ("bar", "viz_glow")),
            Self::VizHideWhenSilent(on) => set!(cfg.bar.viz_hide_when_silent, on, ("bar", "viz_hide_when_silent")),
            Self::TaskGroup(on) => set!(cfg.taskbar.group, on, ("taskbar", "group")),
            Self::TaskLabels(on) => set!(cfg.taskbar.show_labels, on, ("taskbar", "show_labels")),
            Self::TaskThisMonitor(on) => set!(cfg.taskbar.this_monitor_only, on, ("taskbar", "this_monitor_only")),
            Self::TaskHoverPreview(on) => set!(cfg.taskbar.hover_preview, on, ("taskbar", "hover_preview")),
            Self::TaskIndicator(v) => set!(str cfg.taskbar.indicator, v, ("taskbar", "indicator")),
            Self::TaskMiddleClick(v) => set!(str cfg.taskbar.middle_click, v, ("taskbar", "middle_click")),
            Self::TaskIconSize(v) => set!(f32 cfg.taskbar.icon_size_dp, v, Slider::TaskIconSize, ("taskbar", "icon_size_dp")),
            Self::TaskSpacing(v) => set!(f32 cfg.taskbar.spacing_dp, v, Slider::TaskSpacing, ("taskbar", "spacing_dp")),
            Self::TaskLabelWidth(v) => set!(f32 cfg.taskbar.label_width_dp, v, Slider::TaskLabelWidth, ("taskbar", "label_width_dp")),
            Self::TaskMaxItems(n) => set!(cfg.taskbar.max_items, n.clamp(3, 30), ("taskbar", "max_items")),
            Self::TaskMarkColor(v) => set!(str cfg.taskbar.mark_color, v, ("taskbar", "mark_color")),
            Self::TasksCentered(centered) => {
                show_module(&mut cfg.bar.modules, "tasks", true);
                for list in [&mut cfg.bar.modules, &mut cfg.bar.compact_modules] {
                    align_tasks(list, centered);
                }
                ("bar", "modules")
            }
            Self::TaskRounding(v) => set!(f32 cfg.taskbar.button_rounding_dp, v, Slider::TaskRounding, ("taskbar", "button_rounding_dp")),
            Self::TaskZoom(v) => set!(f32 cfg.taskbar.hover_zoom, v, Slider::TaskZoom, ("taskbar", "hover_zoom")),
            Self::TaskBadges(on) => set!(cfg.taskbar.show_badges, on, ("taskbar", "show_badges")),
            Self::ConnectedPopups(on) => set!(cfg.bar.connected_popups, on, ("bar", "connected_popups")),
            Self::DashboardPosition(v) => set!(str cfg.bar.dashboard_position, v, ("bar", "dashboard_position")),
            Self::PopupPosition(v) => set!(str cfg.bar.popup_position, v, ("bar", "popup_position")),
            Self::BuiltinLauncher(on) => {
                cfg.launcher.mode = if on { "builtin" } else { "external" }.into();
                if on && cfg.hotkeys.launcher.trim().is_empty() {
                    cfg.hotkeys.launcher = LAUNCHER_HOTKEY.into();
                } else if !on && cfg.hotkeys.launcher == LAUNCHER_HOTKEY {
                    // Free the key again, but leave one the user chose.
                    cfg.hotkeys.launcher.clear();
                }
                ("launcher", "mode")
            }
            Self::ProfileStyle(v) => set!(str cfg.appearance.profile_style, v, ("appearance", "profile_style")),
            Self::ClockAction(v) => set!(str cfg.bar.clock_action, v, ("bar", "clock_action")),
            Self::AutoHide(on) => set!(cfg.bar.auto_hide, on, ("bar", "auto_hide")),
            Self::LogoAction(v) => set!(str cfg.taskbar.logo_action, v, ("taskbar", "logo_action")),
            Self::WindowsKey(v) => set!(str cfg.taskbar.windows_key, v, ("taskbar", "windows_key")),
            Self::HideWindowsTaskbar(on) => set!(cfg.taskbar.hide_windows_taskbar, on, ("taskbar", "hide_windows_taskbar")),
            Self::MoveModule(index, later) => {
                let list = &mut cfg.bar.modules;
                let other = if later { index + 1 } else { index.wrapping_sub(1) };
                if index < list.len() && other < list.len() {
                    list.swap(index, other);
                }
                ("bar", "modules")
            }
            Self::AddSpacer => {
                cfg.bar.modules.push("spacer".into());
                ("bar", "modules")
            }
            Self::RemoveSpacer => {
                if let Some(index) = cfg.bar.modules.iter().rposition(|m| m == "spacer") {
                    cfg.bar.modules.remove(index);
                }
                ("bar", "modules")
            }
            Self::ApplyPreset(name) => {
                let _ = apply_preset(cfg, name);
                ("bar", "style")
            }
        }
    }
}

fn apply_preset(cfg: &mut ShellConfig, name: &str) -> &'static [Field] {
    let spec = PRESETS.iter().find(|p| p.id == name).unwrap_or(&PRESETS[0]);
    spec.apply(&mut cfg.bar);
    if spec.id == "taskbar" {
        reset_taskbar_look(&mut cfg.taskbar);
    }
    PRESET_FIELDS
}

/// A slider on the settings page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slider {
    FrameOpacity,
    CardOpacity,
    BlurSigma,
    BarWidth,
    BorderThickness,
    BorderRounding,
    PanelRounding,
    PillGap,
    WorkspaceMaxIcons,
    VizWidth,
    VizBars,
    VizSensitivity,
    TaskIconSize,
    TaskSpacing,
    TaskLabelWidth,
    TaskMaxItems,
    TaskRounding,
    TaskZoom,
}

impl Slider {
    /// The values at either end of the track.
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::FrameOpacity => (0.5, 1.0),
            Self::CardOpacity => (0.3, 1.0),
            Self::BlurSigma => (0.0, 32.0),
            Self::BarWidth => (40.0, 72.0),
            Self::BorderThickness => (4.0, 20.0),
            Self::BorderRounding => (0.0, 32.0),
            Self::PanelRounding => (8.0, 32.0),
            Self::PillGap => (2.0, 18.0),
            Self::WorkspaceMaxIcons => (0.0, 8.0),
            Self::VizWidth => (28.0, 160.0),
            Self::VizBars => (4.0, 24.0),
            Self::VizSensitivity => (0.5, 2.0),
            Self::TaskIconSize => (14.0, 40.0),
            Self::TaskSpacing => (0.0, 16.0),
            Self::TaskLabelWidth => (40.0, 240.0),
            Self::TaskMaxItems => (3.0, 30.0),
            Self::TaskRounding => (0.0, 20.0),
            Self::TaskZoom => (1.0, 1.6),
        }
    }

    pub fn value(self, cfg: &ShellConfig) -> f32 {
        match self {
            Self::FrameOpacity => cfg.appearance.surface_opacity,
            Self::CardOpacity => cfg.appearance.layer_opacity,
            Self::BlurSigma => cfg.appearance.blur_sigma_dp,
            Self::BarWidth => cfg.bar.width_dp,
            Self::BorderThickness => cfg.appearance.border_thickness_dp,
            Self::BorderRounding => cfg.appearance.border_rounding_dp,
            Self::PanelRounding => cfg.appearance.panel_rounding_dp,
            Self::PillGap => cfg.bar.pill_gap_dp,
            Self::WorkspaceMaxIcons => cfg.bar.workspace_max_icons.min(8) as f32,
            Self::VizWidth => cfg.bar.viz_width_dp.clamp(28.0, 160.0),
            Self::VizBars => cfg.bar.viz_bars.clamp(4, 24) as f32,
            Self::VizSensitivity => cfg.bar.viz_sensitivity.clamp(0.5, 2.0),
            Self::TaskIconSize => cfg.taskbar.icon_size_dp,
            Self::TaskSpacing => cfg.taskbar.spacing_dp,
            Self::TaskLabelWidth => cfg.taskbar.label_width_dp,
            Self::TaskMaxItems => cfg.taskbar.max_items as f32,
            Self::TaskRounding => cfg.taskbar.button_rounding_dp,
            Self::TaskZoom => cfg.taskbar.hover_zoom,
        }
    }

    /// Where the knob sits, 0 to 1.
    pub fn fraction(self, cfg: &ShellConfig) -> f32 {
        let (low, high) = self.range();
        let v = self.value(cfg);
        if !v.is_finite() || high <= low {
            return 0.0;
        }
        ((v - low) / (high - low)).clamp(0., 1.)
    }

    /// The setting for a pointer `fraction` of the way along.
    pub fn at(self, fraction: f32) -> Setting {
        let (low, high) = self.range();
        let frac = if fraction.is_finite() { fraction.clamp(0., 1.) } else { 0.0 };
        let raw = low + (high - low) * frac;
        match self {
            Self::FrameOpacity => Setting::FrameOpacity((raw * 100.).round() / 100.),
            Self::CardOpacity => Setting::CardOpacity((raw * 100.).round() / 100.),
            Self::BlurSigma => Setting::BlurSigma(raw.round()),
            Self::BarWidth => Setting::BarWidth(raw.round()),
            Self::BorderThickness => Setting::BorderThickness(raw.round()),
            Self::BorderRounding => Setting::BorderRounding(raw.round()),
            Self::PanelRounding => Setting::PanelRounding(raw.round()),
            Self::PillGap => Setting::PillGap(raw.round()),
            Self::WorkspaceMaxIcons => Setting::WorkspaceMaxIcons(raw.round().clamp(0., 8.) as usize),
            Self::VizWidth => Setting::VizWidth(raw.round()),
            Self::VizBars => Setting::VizBars(raw.round().clamp(4., 24.) as usize),
            Self::VizSensitivity => Setting::VizSensitivity((raw * 20.).round() / 20.),
            Self::TaskIconSize => Setting::TaskIconSize(raw.round()),
            Self::TaskSpacing => Setting::TaskSpacing(raw.round()),
            Self::TaskLabelWidth => Setting::TaskLabelWidth((raw / 10.).round() * 10.),
            Self::TaskRounding => Setting::TaskRounding(raw.round()),
            Self::TaskZoom => Setting::TaskZoom((raw * 20.).round() / 20.),
            Self::TaskMaxItems => Setting::TaskMaxItems(raw.round().clamp(3., 30.) as usize),
        }
    }
}

/// Every config field reset by the Settings Hub "Reset defaults" action.
pub fn reset_defaults_fields() -> &'static [Field] {
    RESET_DEFAULTS_FIELDS
}

fn apply_show_keyboard_layout(cfg: &mut ShellConfig, on: bool) {
    cfg.bar.show_keyboard_layout = on;
    if on && !cfg.bar.status_icons.iter().any(|s| s == "keyboard_layout") {
        let pos = cfg
            .bar
            .status_icons
            .iter()
            .position(|s| s == "lock_status")
            .map_or(0, |i| i + 1);
        cfg.bar.status_icons.insert(pos, "keyboard_layout".into());
    }
}

/// Whether the app buttons sit between two gaps (`Some(true)`), before the first
/// (`Some(false)`), or somewhere else.
pub fn tasks_centered(modules: &[String]) -> Option<bool> {
    let at = modules.iter().position(|m| m == "tasks")?;
    let gap = |list: &[String]| list.iter().any(|m| m == "spacer");
    match (gap(&modules[..at]), gap(&modules[at..])) {
        (true, true) => Some(true),
        (false, true) => Some(false),
        // Without any gap the whole bar sits in the middle, buttons included.
        (_, false) => None,
    }
}

/// Moves the app buttons to the middle or the start of a bar that has them.
/// Gaps decide where a module goes, so missing ones are added.
fn align_tasks(list: &mut Vec<String>, centered: bool) {
    if !list.iter().any(|m| m == "tasks") || tasks_centered(list) == Some(centered) {
        return;
    }
    list.retain(|m| m != "tasks");
    let first = list.iter().position(|m| m == "spacer");
    if !centered {
        // Without a gap the whole bar would stay in the middle.
        let at = first.unwrap_or_else(|| {
            let at = list.iter().rposition(|m| matches!(m.as_str(), "logo" | "search" | "workspaces")).map_or(0, |i| i + 1);
            list.insert(at, "spacer".into());
            at
        });
        list.insert(at, "tasks".into());
        return;
    }
    let first = first.unwrap_or_else(|| {
        let at = list.iter().rposition(|m| matches!(m.as_str(), "logo" | "search" | "workspaces")).map_or(0, |i| i + 1);
        list.insert(at, "spacer".into());
        at
    });
    list.insert(first + 1, "tasks".into());
    if !list[first + 2..].iter().any(|m| m == "spacer") {
        list.insert(first + 2, "spacer".into());
    }
}

/// Adds or removes a bar module, putting it back where the default layout has it.
fn show_module(list: &mut Vec<String>, name: &str, show: bool) {
    if !show {
        list.retain(|module| module != name);
        return;
    }
    if list.iter().any(|module| module == name) {
        return;
    }
    if name == "keyboard_layout" {
        if let Some(pos) = list.iter().position(|module| module == "status_icons") {
            list.insert(pos, name.into());
            return;
        }
    }
    if name == "tasks" {
        // Running apps belong before the tray and clock, not after the power button.
        let index = list
            .iter()
            .position(|m| matches!(m.as_str(), "active_window" | "media"))
            .or_else(|| list.iter().position(|m| m == "workspaces").map(|i| i + 1))
            .or_else(|| list.iter().rposition(|m| m == "logo" || m == "search").map(|i| i + 1))
            .unwrap_or(0);
        list.insert(index, name.into());
        return;
    }
    if name == "search" {
        let index = list.iter().position(|m| m == "logo").map_or(0, |i| i + 1);
        list.insert(index, name.into());
        return;
    }
    let at = DEFAULT_MODULES.iter().position(|&module| module == name).unwrap_or(DEFAULT_MODULES.len());
    // Just after the nearest default neighbour above it that is still listed.
    let index = (0..at)
        .rev()
        .find_map(|j| {
            let target = DEFAULT_MODULES[j];
            let nth = DEFAULT_MODULES[..=j].iter().filter(|&&module| module == target).count();
            list.iter()
                .enumerate()
                .filter(|(_, module)| module.as_str() == target)
                .take(nth)
                .last()
                .map(|(i, _)| i + 1)
        })
        .unwrap_or(0);
    // The search button stays next to the logo.
    let after_search = name != "logo" && list.get(index).is_some_and(|m| m == "search");
    list.insert((index + usize::from(after_search)).min(list.len()), name.into());
}

/// Rewrites `fields` in the config text with their values from `cfg`, keeping
/// everything else, comments included, as it was.
pub fn write_fields(text: &str, json: bool, cfg: &ShellConfig, fields: &[Field]) -> Result<String, String> {
    let values = serde_json::to_value(cfg).map_err(|err| err.to_string())?;
    let value = |section: &str, key: &str| values.get(section).and_then(|s| s.get(key)).map(rounded);
    if json {
        let mut doc: Value = serde_json::from_str(text.trim_start()).map_err(|err| err.to_string())?;
        let root = doc.as_object_mut().ok_or("the config is not an object")?;
        for &(section, key) in fields {
            let Some(new) = value(section, key) else { continue };
            let table = root.entry(section).or_insert_with(|| Value::Object(Default::default()));
            let table = table.as_object_mut().ok_or_else(|| format!("{section} is not an object"))?;
            table.insert(key.into(), new);
        }
        return Ok(serde_json::to_string_pretty(&doc).map_err(|err| err.to_string())? + "\n");
    }
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| err.to_string())?;
    for &(section, key) in fields {
        let Some(mut new) = value(section, key).as_ref().and_then(toml_value) else { continue };
        let table = doc.as_table_mut().entry(section).or_insert_with(toml_edit::table);
        let table = table.as_table_like_mut().ok_or_else(|| format!("[{section}] is not a table"))?;
        match table.get_mut(key).and_then(|item| item.as_value_mut()) {
            Some(old) => {
                keep_style(old, &mut new);
                *old = new;
            }
            None => {
                table.insert(key, toml_edit::value(new));
            }
        }
    }
    Ok(doc.to_string())
}

/// Config numbers are `f32`; drop the noise they pick up as `f64`.
fn rounded(value: &Value) -> Value {
    match value.as_f64() {
        Some(number) if !value.is_i64() && !value.is_u64() => Value::from((number * 1e4).round() / 1e4),
        _ => value.clone(),
    }
}

fn toml_value(value: &Value) -> Option<toml_edit::Value> {
    Some(match value {
        Value::Bool(flag) => (*flag).into(),
        Value::Number(number) if number.is_i64() => number.as_i64()?.into(),
        Value::Number(number) => number.as_f64()?.into(),
        Value::String(text) => text.as_str().into(),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(toml_value(item)?);
            }
            array.into()
        }
        _ => return None,
    })
}

/// Keeps the trailing comment, element comments, and one-per-line layout of the old value.
fn keep_style(old: &toml_edit::Value, new: &mut toml_edit::Value) {
    if let (Some(old), Some(new)) = (old.as_array(), new.as_array_mut()) {
        keep_array_style(old, new);
    }
    *new.decor_mut() = old.decor().clone();
}

fn same_scalar(a: &toml_edit::Value, b: &toml_edit::Value) -> bool {
    match (a, b) {
        (toml_edit::Value::String(a), toml_edit::Value::String(b)) => a.value() == b.value(),
        (toml_edit::Value::Integer(a), toml_edit::Value::Integer(b)) => a.value() == b.value(),
        (toml_edit::Value::Float(a), toml_edit::Value::Float(b)) => a.value().to_bits() == b.value().to_bits(),
        (toml_edit::Value::Boolean(a), toml_edit::Value::Boolean(b)) => a.value() == b.value(),
        _ => false,
    }
}

/// Splits an inter-element prefix into the end-of-line comment belonging to the
/// preceding item (before the first newline) and the leading whitespace/comments
/// belonging to the current item (from the first newline onward).
fn split_eol_and_leading(text: &str) -> (&str, &str) {
    match text.find('\n') {
        Some(idx) => (&text[..idx], &text[idx..]),
        None => ("", text),
    }
}

fn keep_array_style(old: &toml_edit::Array, new: &mut toml_edit::Array) {
    let multiline = old.to_string().contains('\n');
    let old_items: Vec<&toml_edit::Value> = old.iter().collect();
    let old_trailing = old.trailing().as_str().unwrap_or("");
    let (last_eol, closing_trailer) = if multiline {
        let (eol, rest) = split_eol_and_leading(old_trailing);
        (if old.trailing_comma() { eol } else { "" }, if rest.is_empty() { "\n" } else { rest })
    } else {
        ("", old_trailing)
    };

    // Extract each old element's own leading prefix, pre-comma suffix, and post-comma EOL text.
    let mut old_parts: Vec<(&str, &str, &str)> = Vec::with_capacity(old_items.len());
    for i in 0..old_items.len() {
        let raw_prefix = old_items[i].decor().prefix().and_then(|r| r.as_str()).unwrap_or("");
        let leading = if i == 0 || !multiline {
            raw_prefix
        } else {
            split_eol_and_leading(raw_prefix).1
        };
        let suffix = old_items[i].decor().suffix().and_then(|r| r.as_str()).unwrap_or("");
        let post_comma_eol = if !multiline {
            ""
        } else if i + 1 < old_items.len() {
            let next_raw = old_items[i + 1].decor().prefix().and_then(|r| r.as_str()).unwrap_or("");
            split_eol_and_leading(next_raw).0
        } else {
            last_eol
        };
        old_parts.push((leading, suffix, post_comma_eol));
    }

    // Default indentation for newly inserted items in a multiline array.
    let default_indent = if multiline {
        old_parts
            .iter()
            .filter_map(|(lead, _, _)| lead.rfind('\n').map(|pos| &lead[pos..]))
            .find(|s| s.len() > 1)
            .unwrap_or("\n    ")
    } else {
        " "
    };

    let mut used = vec![false; old_items.len()];
    let mut matched: Vec<Option<usize>> = Vec::with_capacity(new.len());
    for item in new.iter() {
        let found = old_items
            .iter()
            .enumerate()
            .find(|(idx, old_item)| !used[*idx] && same_scalar(old_item, item))
            .map(|(idx, _)| idx);
        if let Some(idx) = found {
            used[idx] = true;
        }
        matched.push(found);
    }

    let mut prev_eol = "";
    for (pos, (item, old_idx)) in new.iter_mut().zip(matched).enumerate() {
        match old_idx {
            Some(idx) => {
                let (leading, suffix, post_eol) = old_parts[idx];
                let own_leading = if !multiline && pos == 0 {
                    leading.trim_start_matches(' ')
                } else if !multiline && pos > 0 && leading.is_empty() {
                    " "
                } else if multiline && leading.is_empty() {
                    default_indent
                } else {
                    leading
                };
                item.decor_mut().set_prefix(format!("{prev_eol}{own_leading}"));
                item.decor_mut().set_suffix(suffix);
                prev_eol = post_eol;
            }
            None => {
                let own_leading = if multiline {
                    default_indent
                } else if pos == 0 {
                    ""
                } else {
                    " "
                };
                item.decor_mut().set_prefix(format!("{prev_eol}{own_leading}"));
                item.decor_mut().set_suffix("");
                prev_eol = "";
            }
        }
    }

    if new.is_empty() {
        new.set_trailing_comma(false);
        new.set_trailing("");
    } else if multiline {
        new.set_trailing_comma(true);
        new.set_trailing(format!("{prev_eol}{closing_trailer}"));
    } else {
        new.set_trailing_comma(old.trailing_comma());
        new.set_trailing(closing_trailer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_modules_return_to_their_place() {
        let default = BarConfig::default();
        for name in ["logo", "active_window", "tray", "power"] {
            let mut cfg = ShellConfig::default();
            Setting::Module(name, false).apply(&mut cfg);
            assert!(!cfg.bar.modules.iter().any(|m| m == name));
            Setting::Module(name, true).apply(&mut cfg);
            assert_eq!(cfg.bar.modules, default.modules, "{name}");
        }
        let mut cfg = ShellConfig::default();
        Setting::CompactStatus(true).apply(&mut cfg);
        assert_eq!(cfg.bar.compact_modules, ["workspaces", "spacer", "clock", "status_icons", "power"]);
    }

    #[test]
    fn a_chosen_weather_place_is_saved_and_kept_while_ip_location_is_on() {
        let mut cfg = ShellConfig::default();
        let place = Setting::WeatherPlace { latitude: 18.687, longitude: 98.9194, city: "หางดง" };
        let fields = place.apply_fields(&mut cfg);
        let text = write_fields("[weather]\nauto_location = true # mine\n", false, &cfg, &fields).unwrap();
        assert!(text.contains("auto_location = false # mine"), "{text}");
        let saved: ShellConfig = toml::from_str(&text).unwrap();
        assert_eq!(saved.weather, cfg.weather);
        Setting::WeatherAutoLocation(true).apply(&mut cfg);
        assert!(cfg.weather.auto_location);
        assert_eq!(cfg.weather.city.as_deref(), Some("หางดง"));
        assert!(place.survives_reset() && Setting::WeatherAutoLocation(false).survives_reset());
        assert!(!Setting::Lyrics(false).survives_reset() && !Setting::ApplyPreset("taskbar").survives_reset());
    }

    #[test]
    fn the_search_button_stays_next_to_the_logo() {
        let mut cfg = ShellConfig::default();
        Setting::Module("search", true).apply(&mut cfg);
        assert_eq!(cfg.bar.modules[..3], ["logo", "search", "workspaces"]);
        for name in ["workspaces", "logo"] {
            let before = cfg.bar.modules.clone();
            Setting::Module(name, false).apply(&mut cfg);
            Setting::Module(name, true).apply(&mut cfg);
            assert_eq!(cfg.bar.modules, before, "{name}");
        }
        cfg.bar.modules = vec!["logo".into(), "search".into(), "clock".into()];
        Setting::Module("tasks", true).apply(&mut cfg);
        assert_eq!(cfg.bar.modules, ["logo", "search", "tasks", "clock"]);
        cfg.bar.modules = vec!["clock".into()];
        Setting::Module("search", true).apply(&mut cfg);
        assert_eq!(cfg.bar.modules, ["search", "clock"]);
    }

    #[test]
    fn taskbar_settings_write_their_own_section_and_modules_can_be_reordered() {
        let text = "[bar]\nmodules = [\"logo\", \"spacer\", \"power\"] # mine\n";
        let mut cfg = ShellConfig::parse_str(text).unwrap();
        cfg.taskbar.pinned = vec![r"C:\Apps\a.exe".into()];
        let mut fields = vec![("taskbar", "pinned")];
        for change in [
            Setting::Module("tasks", true),
            Setting::MoveModule(1, true),
            Setting::MoveModule(0, false), // already first
            Setting::MoveModule(99, true), // gone
            Setting::TaskIndicator("line"),
            Setting::TaskMaxItems(500),
            Setting::HideWindowsTaskbar(true),
            Setting::WindowsKey("dashboard"),
        ] {
            fields.extend(change.apply_fields(&mut cfg));
        }
        assert_eq!(cfg.bar.modules, ["logo", "spacer", "tasks", "power"]);
        assert_eq!(cfg.taskbar.max_items, 30);
        assert!(ShellConfig::parse_str(text).unwrap().needs_rebuild(&cfg));
        let out = write_fields(text, false, &cfg, &fields).unwrap();
        assert!(out.contains("# mine") && out.contains("[taskbar]"), "{out}");
        assert_eq!(ShellConfig::parse_str(&out).unwrap(), cfg);

        Setting::RemoveSpacer.apply(&mut cfg);
        Setting::RemoveSpacer.apply(&mut cfg);
        assert_eq!(cfg.bar.modules, ["logo", "tasks", "power"]);
        Setting::CompactTasks(true).apply(&mut cfg);
        assert_eq!(cfg.bar.compact_modules, ["workspaces", "tasks", "spacer", "clock", "power"]);
        Setting::CompactTasks(false).apply(&mut cfg);
        assert!(!cfg.bar.compact_modules.iter().any(|m| m == "tasks"));
        Setting::AddSpacer.apply(&mut cfg);
        assert_eq!(cfg.bar.modules.last().unwrap(), "spacer");
    }

    #[test]
    fn the_taskbar_preset_sets_its_look_but_keeps_the_users_choices() {
        let mut cfg = ShellConfig::default();
        assert!(!cfg.bar.connected_popups, "existing bars keep their floating popups");
        cfg.taskbar = TaskbarConfig {
            pinned: vec![r"C:\a.exe".into()], order: vec![r"C:\a.exe".into()], hide_windows_taskbar: true,
            this_monitor_only: true, label_width_dp: 90.0, middle_click: "close".into(), logo_action: "start_menu".into(),
            windows_key: "launcher".into(),
            ..Default::default()
        };
        let want = cfg.taskbar.clone();
        for change in [
            Setting::TaskZoom(1.0), Setting::TaskBadges(false), Setting::TaskIndicator("none"), Setting::TaskGroup(false),
            Setting::TaskLabels(true), Setting::TaskIconSize(40.0), Setting::TaskSpacing(0.0), Setting::TaskMarkColor("rose"),
            Setting::TaskRounding(0.0), Setting::TaskMaxItems(3), Setting::TaskHoverPreview(false),
        ] {
            change.apply(&mut cfg);
        }
        let text = cfg.to_pretty_toml();
        let fields = Setting::ApplyPreset("taskbar").apply_fields(&mut cfg);
        assert_eq!(cfg.taskbar, want);
        assert!(cfg.bar.popups_connect());
        // Everything that changed is also written.
        let out = write_fields(&text, false, &cfg, &fields).unwrap();
        assert_eq!(ShellConfig::parse_str(&out).unwrap(), cfg);
    }

    #[test]
    fn the_launcher_brings_its_hotkey_but_respects_a_chosen_one() {
        let mut cfg = ShellConfig::default();
        assert_eq!(Setting::BuiltinLauncher(true).apply_fields(&mut cfg), [("launcher", "mode"), ("hotkeys", "launcher")]);
        assert!(cfg.launcher.is_builtin());
        assert_eq!(cfg.hotkeys.launcher, LAUNCHER_HOTKEY);
        Setting::BuiltinLauncher(false).apply(&mut cfg);
        assert!(!cfg.launcher.is_builtin() && cfg.hotkeys.launcher.is_empty());
        cfg.hotkeys.launcher = "Ctrl+F1".into();
        for on in [true, false] {
            Setting::BuiltinLauncher(on).apply(&mut cfg);
            assert_eq!(cfg.hotkeys.launcher, "Ctrl+F1");
        }
    }

    #[test]
    fn app_buttons_move_between_the_start_and_the_middle() {
        let mut cfg = ShellConfig::default();
        Setting::ApplyPreset("taskbar").apply_fields(&mut cfg);
        let preset = cfg.bar.modules.clone();
        assert_eq!(tasks_centered(&preset), Some(true));
        Setting::CompactTasks(true).apply(&mut cfg);
        let fields = Setting::TasksCentered(false).apply_fields(&mut cfg);
        assert_eq!(fields, [("bar", "modules"), ("bar", "compact_modules")]);
        assert_eq!(cfg.bar.modules[..6], ["logo", "search", "workspaces", "tasks", "spacer", "spacer"]);
        assert_eq!(tasks_centered(&cfg.bar.modules), Some(false));
        Setting::TasksCentered(true).apply(&mut cfg);
        assert_eq!(cfg.bar.modules, preset);
        assert_eq!(cfg.bar.compact_modules, ["workspaces", "spacer", "tasks", "spacer", "clock", "power"]);

        // Bars without gaps, or with the buttons at the end, work too.
        for list in [vec!["logo", "clock", "tasks"], vec!["tasks"], vec!["logo", "spacer", "clock", "tasks"], vec!["logo", "tasks", "clock"]] {
            for centered in [true, false, true] {
                cfg.bar.modules = list.iter().map(|m| m.to_string()).collect();
                Setting::TasksCentered(centered).apply(&mut cfg);
                assert_eq!(tasks_centered(&cfg.bar.modules), Some(centered), "{list:?}");
                assert!(cfg.bar.modules.iter().any(|m| m == "spacer"), "{list:?}: nothing to push the buttons aside");
                assert_eq!(cfg.bar.modules.iter().filter(|m| *m == "tasks").count(), 1);
            }
        }
    }

    #[test]
    fn writing_keeps_comments_and_other_fields() {
        let text = "# mine\n[appearance]\ntheme = \"sakura\" # pink\nsurface_opacity = 0.95\n\n[bar]\nmodules = [\n    \"logo\",\n    \"clock\",\n]\n";
        let mut cfg = ShellConfig::parse_str(text).unwrap();
        let fields = [
            Setting::FrameOpacity(0.9).apply(&mut cfg),
            Setting::Theme("light").apply(&mut cfg),
            Setting::Module("tray", true).apply(&mut cfg),
            Setting::Lyrics(false).apply(&mut cfg),
        ];
        let out = write_fields(text, false, &cfg, &fields).unwrap();
        assert!(out.starts_with("# mine\n[appearance]\ntheme = \"light\" # pink\nsurface_opacity = 0.9\n"), "{out}");
        assert!(out.contains("modules = [\n    \"logo\",\n    \"tray\",\n    \"clock\",\n]\n"), "{out}");
        assert!(out.contains("[media]\nlyrics = false\n"), "{out}");
        let parsed = ShellConfig::parse_str(&out).unwrap();
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn writing_preserves_array_element_comments_without_leaking_to_new_items() {
        let text = "\
[bar]
modules = [
    \"logo\", # keep left
    # main time display
    \"clock\", # time
]
";
        let mut cfg = ShellConfig::parse_str(text).unwrap();
        let fields = [Setting::Module("tray", true).apply(&mut cfg)];
        let out = write_fields(text, false, &cfg, &fields).unwrap();
        assert_eq!(
            out,
            "\
[bar]
modules = [
    \"logo\", # keep left
    \"tray\",
    # main time display
    \"clock\", # time
]
"
        );
        assert_eq!(ShellConfig::parse_str(&out).unwrap(), cfg);

        // Removing logo drops its comment while keeping clock's leading and trailing comments.
        let fields = [Setting::Module("logo", false).apply(&mut cfg)];
        let out2 = write_fields(&out, false, &cfg, &fields).unwrap();
        assert_eq!(
            out2,
            "\
[bar]
modules = [
    \"tray\",
    # main time display
    \"clock\", # time
]
"
        );
        assert_eq!(ShellConfig::parse_str(&out2).unwrap(), cfg);

        // Pre-comma comments (element suffix) also stay attached only to their own element.
        let inline_text = "[bar]\nmodules = [\n    \"logo\" # inline\n    ,\n    \"clock\",\n]\n";
        let mut cfg3 = ShellConfig::parse_str(inline_text).unwrap();
        let fields3 = [Setting::Module("tray", true).apply(&mut cfg3)];
        let out3 = write_fields(inline_text, false, &cfg3, &fields3).unwrap();
        assert!(out3.contains("\"logo\" # inline"), "{out3}");
        assert!(!out3.contains("\"tray\" # inline"), "{out3}");
        assert_eq!(ShellConfig::parse_str(&out3).unwrap(), cfg3);
    }

    #[test]
    fn json_configs_can_be_written_too() {
        let text = r#"{"appearance":{"profile_name":"Alex"}}"#;
        let mut cfg = ShellConfig::parse_str(text).unwrap();
        let field = Setting::Frosted(false).apply(&mut cfg);
        let out = write_fields(text, true, &cfg, &[field]).unwrap();
        assert_eq!(ShellConfig::parse_str(&out).unwrap(), cfg);
        assert!(out.contains("\"profile_name\": \"Alex\""), "{out}");
    }

    #[test]
    fn workspace_max_icons_writes_clean_toml_and_json() {
        let toml_text = "[bar]\nworkspace_trail = true # keep\n";
        let mut cfg = ShellConfig::parse_str(toml_text).unwrap();
        let field = Setting::WorkspaceMaxIcons(1).apply(&mut cfg);
        assert_eq!(field, ("bar", "workspace_max_icons"));
        assert_eq!(cfg.bar.workspace_max_icons, 1);
        let out = write_fields(toml_text, false, &cfg, &[field]).unwrap();
        assert!(out.contains("workspace_max_icons = 1"), "{out}");
        assert!(out.contains("workspace_trail = true # keep"), "{out}");
        assert_eq!(ShellConfig::parse_str(&out).unwrap().bar.workspace_max_icons, 1);

        let json_text = r#"{"bar":{"workspace_trail":true}}"#;
        let out_json = write_fields(json_text, true, &cfg, &[field]).unwrap();
        assert_eq!(ShellConfig::parse_str(&out_json).unwrap().bar.workspace_max_icons, 1);
    }

    #[test]
    fn bar_style_island_rebuilds_and_drops_screen_border() {
        let base = ShellConfig::default();
        assert!(!base.bar.is_island());
        let mut next = base.clone();
        let field = Setting::BarStyle("island").apply(&mut next);
        assert_eq!(field, ("bar", "style"));
        assert!(next.bar.is_island());
        assert!(base.needs_rebuild(&next));
        let (_, border, _, _) = next.resolved_monitor("DISPLAY1", false);
        assert_eq!(border, 0.0);
        let (_, compact_border, _, _) = next.resolved_monitor("DISPLAY2", true);
        assert_eq!(compact_border, 0.0);
    }

    #[test]
    fn geometry_changes_need_a_rebuild() {
        let base = ShellConfig::default();
        let mut next = base.clone();
        Setting::Frosted(false).apply(&mut next);
        Setting::Theme("light").apply(&mut next);
        assert!(!base.needs_rebuild(&next));
        next.bar.width_dp = 70.;
        assert!(base.needs_rebuild(&next));
    }

    #[test]
    fn pill_gap_and_borderless_border_edits_do_not_rebuild() {
        let mut island = ShellConfig::default();
        Setting::BarStyle("island").apply(&mut island);
        let mut tweaked = island.clone();
        Setting::PillGap(14.0).apply(&mut tweaked);
        Setting::BorderThickness(16.0).apply(&mut tweaked);
        Setting::BorderRounding(24.0).apply(&mut tweaked);
        assert!(!island.needs_rebuild(&tweaked));
    }

    #[test]
    fn sanitize_and_sliders_reject_extreme_and_nan_values() {
        let bad = r#"
[appearance]
blur_sigma_dp = -10.0
border_thickness_dp = 999.0

[bar]
width_dp = 1000000.0
workspace_max_icons = 99

[interaction]
hover_close_delay_ms = 9223372036854775807
"#;
        let cfg = ShellConfig::parse_str(bad).unwrap();
        assert_eq!(cfg.appearance.blur_sigma_dp, 0.0);
        assert!(cfg.appearance.border_thickness_dp <= 40.0);
        assert!(cfg.bar.width_dp <= 160.0);
        assert_eq!(cfg.bar.workspace_max_icons, 8);
        assert!(cfg.interaction.hover_close_delay_ms <= 5000);

        // NaN slider inputs must never inject NaN into ShellConfig.
        let mut live = ShellConfig::default();
        for slider in [
            Slider::FrameOpacity,
            Slider::CardOpacity,
            Slider::BlurSigma,
            Slider::BarWidth,
            Slider::BorderThickness,
            Slider::BorderRounding,
            Slider::PanelRounding,
            Slider::PillGap,
            Slider::WorkspaceMaxIcons,
        ] {
            slider.at(f32::NAN).apply(&mut live);
            assert!(slider.fraction(&live).is_finite());
        }
        assert!(live.appearance.surface_opacity.is_finite());
        assert!(live.bar.width_dp.is_finite());
        assert!(live.bar.pill_gap_dp.is_finite());

        // WorkspaceMaxIcons = 0 ("dots only") must round-trip cleanly through Slider.
        Slider::WorkspaceMaxIcons.at(0.0).apply(&mut live);
        assert_eq!(live.bar.workspace_max_icons, 0);
        assert_eq!(Slider::WorkspaceMaxIcons.value(&live), 0.0);
        assert_eq!(Slider::WorkspaceMaxIcons.fraction(&live), 0.0);
    }

    #[test]
    fn reset_defaults_persists_all_visual_and_interaction_fields() {
        let mut modified = ShellConfig::default();
        Setting::ApplyPreset("oyasumi").apply_fields(&mut modified);
        Setting::Theme("sakura").apply(&mut modified);
        Setting::FrameOpacity(0.62).apply(&mut modified);
        Setting::HoverDashboard(false).apply(&mut modified);
        Setting::Lyrics(false).apply(&mut modified);
        let modified_toml = modified.to_pretty_toml();

        let defaults = ShellConfig::default();
        let out = write_fields(&modified_toml, false, &defaults, reset_defaults_fields()).unwrap();
        let reloaded = ShellConfig::parse_str(&out).unwrap();
        assert_eq!(reloaded.bar, defaults.bar);
        assert_eq!(reloaded.appearance, defaults.appearance);
        assert_eq!(reloaded.interaction, defaults.interaction);
        assert_eq!(reloaded.media.lyrics, defaults.media.lyrics);
    }

    #[test]
    fn all_presets_set_complete_distinct_state_across_all_transitions() {
        let presets = ["caelestia", "oyasumi", "focus", "minimal", "everything", "taskbar"];
        let mut expected = Vec::new();
        for &p in &presets {
            let mut dirty = ShellConfig::default();
            dirty.bar.style = "notch".into();
            dirty.bar.position = "right".into();
            dirty.bar.width_dp = 70.0;
            dirty.bar.logo_style = "apps".into();
            dirty.bar.logo_color = "rose".into();
            dirty.bar.workspace_style = "pacman".into();
            dirty.bar.workspace_anim = "snappy".into();
            dirty.bar.clock_pill = !dirty.bar.clock_pill;
            dirty.bar.show_date = !dirty.bar.show_date;
            dirty.bar.show_battery_pct = !dirty.bar.show_battery_pct;
            dirty.bar.show_signal_bars = !dirty.bar.show_signal_bars;
            let fields = Setting::ApplyPreset(p).apply_fields(&mut dirty);
            let extra = if p == "taskbar" { TASKBAR_LOOK_FIELDS.len() } else { 0 };
            assert_eq!(fields.len(), PRESET_FIELDS.len() + extra, "preset {p} should report every field it sets");
            expected.push((p, dirty.bar.clone()));
        }

        // All presets must produce distinct BarConfigs.
        for i in 0..expected.len() {
            for j in (i + 1)..expected.len() {
                assert_ne!(
                    expected[i].1, expected[j].1,
                    "presets {} and {} must be distinct",
                    expected[i].0, expected[j].0
                );
            }
        }

        // Every (a -> b) transition must produce the exact canonical state for b.
        for &(a, _) in &expected {
            for &(b, ref want) in &expected {
                let mut cfg = ShellConfig::default();
                Setting::ApplyPreset(a).apply_fields(&mut cfg);
                Setting::ApplyPreset(b).apply_fields(&mut cfg);
                assert_eq!(&cfg.bar, want, "transition {a} -> {b} did not reach canonical state");
            }
        }

        // Focus, Minimal, Everything, and Oyasumi all explicitly anchor to top.
        for &(p, ref bar) in &expected {
            let want_pos = match p { "caelestia" => "left", "taskbar" => "bottom", _ => "top" };
            assert_eq!(bar.position, want_pos, "preset {p} position mismatch");
        }
    }

    #[test]
    fn show_keyboard_layout_updates_legacy_status_icons_and_persists_cleanly() {
        let mut cfg = ShellConfig::default();
        cfg.bar.status_icons = vec![
            "lock_status".into(),
            "audio".into(),
            "microphone".into(),
            "network".into(),
            "bluetooth".into(),
            "battery".into(),
        ];
        cfg.bar.show_keyboard_layout = false;

        let fields = Setting::ShowKeyboardLayout(true).apply_fields(&mut cfg);
        assert!(cfg.bar.show_keyboard_layout);
        assert_eq!(cfg.bar.status_icons[1], "keyboard_layout");
        assert!(fields.contains(&("bar", "show_keyboard_layout")));
        assert!(fields.contains(&("bar", "status_icons")));

        let text = cfg.to_pretty_toml();
        let written = write_fields(&text, false, &cfg, &fields).unwrap();
        let reloaded = ShellConfig::parse_str(&written).unwrap();
        assert!(reloaded.bar.show_keyboard_layout);
        assert_eq!(reloaded.bar.status_icons[1], "keyboard_layout");

        // Standalone module inserts directly before status_icons when enabled.
        Setting::Module("keyboard_layout", true).apply(&mut cfg);
        let kb_idx = cfg.bar.modules.iter().position(|m| m == "keyboard_layout").unwrap();
        let st_idx = cfg.bar.modules.iter().position(|m| m == "status_icons").unwrap();
        assert_eq!(kb_idx + 1, st_idx);
        Setting::Module("keyboard_layout", false).apply(&mut cfg);
        assert!(!cfg.bar.modules.iter().any(|m| m == "keyboard_layout"));
    }
}
