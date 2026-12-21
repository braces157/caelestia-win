//! Hot-reloaded, cleanly customizable TOML/JSON configuration schema.
//! Designed so users can reorder/add/remove bar modules, customize per-monitor
//! layouts (primary full vs secondary portrait compact), tune blur/theme,
//! swap hotkeys, and configure weather & external/built-in launcher.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub appearance: AppearanceConfig,
    pub bar: BarConfig,
    pub monitors: HashMap<String, MonitorOverride>,
    pub interaction: InteractionConfig,
    pub hotkeys: HotkeyConfig,
    pub launcher: LauncherConfig,
    pub weather: WeatherConfig,
    pub glazewm: GlazeWmConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Display name on the dashboard profile card.
    pub profile_name: String,
    /// Fixed palettes include caelestia, sakura and light.
    pub theme: String,
    /// Extract Material You HCT dark scheme from live Windows wallpaper.
    pub dynamic_wallpaper: bool,
    /// Optional hex seed override (e.g. "#a8627b") when dynamic_wallpaper = false.
    pub pinned_seed: String,
    /// Live D2D1 Gaussian blur sigma in dp.
    pub blur_sigma_dp: f32,
    /// Dark surface tint opacity (0.0..1.0). Upstream Caelestia dark default is 0.85;
    /// 0.78 keeps high contrast while letting concave live blur shine through.
    pub surface_opacity: f32,
    /// Surface container pill opacity (0.0..1.0).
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    /// Full left bar width in dp (upstream: innerWidth 40 + 2*10 padding = 60).
    pub width_dp: f32,
    /// Compact bar width in dp (used by default on secondary portrait monitor).
    pub compact_width_dp: f32,
    /// Ordered list of modules for full monitors.
    /// Supported: "logo", "workspaces", "spacer", "active_window", "tray",
    /// "clock", "status_icons", "power"
    pub modules: Vec<String>,
    /// Ordered list of modules for compact monitors.
    pub compact_modules: Vec<String>,
    /// Ordered list of status icons inside the status pill.
    /// Supported: "lock_status", "audio", "microphone", "network", "bluetooth", "battery"
    pub status_icons: Vec<String>,
    pub workspace_trail: bool,
    pub clock_show_icon: bool,
    pub clock_24h: bool,
    pub clock_show_seconds: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorOverride {
    pub enabled: bool,
    pub compact: bool,
    pub bar_width_dp: Option<f32>,
    pub border_thickness_dp: Option<f32>,
    pub modules: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub dashboard: String,
    pub session: String,
    pub notifications: String,
    /// Left empty by default when launcher.mode = "external" so it never conflicts with Flow Launcher.
    pub launcher: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    /// "external" (default, since user already runs Flow Launcher) or "builtin".
    pub mode: String,
    /// Optional command to invoke when clicking the top logo if mode == "external".
    pub external_command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherConfig {
    pub enabled: bool,
    /// Free no-key Open-Meteo provider.
    pub provider: String,
    pub auto_location: bool,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub city: Option<String>,
    pub unit: String,
    pub refresh_minutes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GlazeWmConfig {
    pub ws_url: String,
    /// Compensate for GlazeWM's `gaps.outer_gap` (in dp) so tiled windows sit flush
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
            monitors,
            interaction: InteractionConfig::default(),
            hotkeys: HotkeyConfig::default(),
            launcher: LauncherConfig::default(),
            weather: WeatherConfig::default(),
            glazewm: GlazeWmConfig::default(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            profile_name: "Caelestia".to_string(),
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

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            width_dp: 60.0,
            compact_width_dp: 46.0,
            modules: vec![
                "logo".into(),
                "workspaces".into(),
                "spacer".into(),
                "active_window".into(),
                "spacer".into(),
                "tray".into(),
                "clock".into(),
                "status_icons".into(),
                "power".into(),
            ],
            compact_modules: vec![
                "workspaces".into(),
                "spacer".into(),
                "clock".into(),
                "power".into(),
            ],
            status_icons: vec![
                "lock_status".into(),
                "audio".into(),
                "microphone".into(),
                "network".into(),
                "bluetooth".into(),
                "battery".into(),
            ],
            workspace_trail: true,
            clock_show_icon: true,
            clock_24h: true,
            clock_show_seconds: false,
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

impl Default for GlazeWmConfig {
    fn default() -> Self {
        Self {
            ws_url: "ws://127.0.0.1:6123".into(),
            outer_gap_compensation_dp: 0.0,
        }
    }
}

fn finite_f32(value: f32, default: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        default
    }
}

impl ShellConfig {
    /// Parses TOML or JSON config cleanly, falling back to defaults for any missing fields.
    pub fn parse_str(input: &str) -> Result<Self, String> {
        let trimmed = input.trim_start();
        let mut cfg: Self = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed).map_err(|e| format!("JSON config error: {e}"))?
        } else {
            toml::from_str(input).map_err(|e| format!("TOML config error: {e}"))?
        };
        cfg.sanitize();
        Ok(cfg)
    }

    fn sanitize(&mut self) {
        let appearance_default = AppearanceConfig::default();
        let appearance = &mut self.appearance;
        appearance.blur_sigma_dp = finite_f32(appearance.blur_sigma_dp, appearance_default.blur_sigma_dp);
        appearance.surface_opacity =
            finite_f32(appearance.surface_opacity, appearance_default.surface_opacity).clamp(0.0, 1.0);
        appearance.layer_opacity =
            finite_f32(appearance.layer_opacity, appearance_default.layer_opacity).clamp(0.0, 1.0);
        appearance.border_thickness_dp =
            finite_f32(appearance.border_thickness_dp, appearance_default.border_thickness_dp);
        appearance.border_rounding_dp =
            finite_f32(appearance.border_rounding_dp, appearance_default.border_rounding_dp);
        appearance.border_smoothing_dp =
            finite_f32(appearance.border_smoothing_dp, appearance_default.border_smoothing_dp);
        appearance.panel_rounding_dp =
            finite_f32(appearance.panel_rounding_dp, appearance_default.panel_rounding_dp);

        let bar_default = BarConfig::default();
        let bar = &mut self.bar;
        bar.width_dp = finite_f32(bar.width_dp, bar_default.width_dp);
        bar.compact_width_dp = finite_f32(bar.compact_width_dp, bar_default.compact_width_dp);

        for monitor in self.monitors.values_mut() {
            monitor.bar_width_dp = monitor.bar_width_dp.filter(|v| v.is_finite());
            monitor.border_thickness_dp = monitor.border_thickness_dp.filter(|v| v.is_finite());
        }

        self.weather.latitude = self.weather.latitude.filter(|v| v.is_finite());
        self.weather.longitude = self.weather.longitude.filter(|v| v.is_finite());

        let glazewm_default = GlazeWmConfig::default();
        self.glazewm.outer_gap_compensation_dp =
            finite_f32(self.glazewm.outer_gap_compensation_dp, glazewm_default.outer_gap_compensation_dp);
    }

    pub fn to_pretty_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Resolves effective (bar_width_dp, border_thickness_dp, modules) for a given monitor.
    pub fn resolved_monitor<'a>(&'a self, device_name: &str, is_portrait: bool) -> (f32, f32, bool, &'a [String]) {
        if let Some(ov) = self.monitors.get(device_name) {
            let compact = ov.compact;
            let bar_w = ov.bar_width_dp.unwrap_or(if compact {
                self.bar.compact_width_dp
            } else {
                self.bar.width_dp
            });
            let bt = ov.border_thickness_dp.unwrap_or(self.appearance.border_thickness_dp);
            let mods = ov.modules.as_deref().unwrap_or(if compact {
                &self.bar.compact_modules
            } else {
                &self.bar.modules
            });
            (bar_w, bt, compact, mods)
        } else {
            let compact = is_portrait;
            let bar_w = if compact { self.bar.compact_width_dp } else { self.bar.width_dp };
            let bt = if compact {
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

[glazewm]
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
            cfg.glazewm.outer_gap_compensation_dp,
            GlazeWmConfig::default().outer_gap_compensation_dp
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
