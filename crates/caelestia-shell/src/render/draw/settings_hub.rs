//! Flagship multi-section Settings Hub renderer (left nav rail + scrollable content pane).
//! Material 3 Expressive frameless layout with live desktop bar/workspace previews,
//! smooth scroll clipping, and strict hit-region bounds hygiene.

use super::*;
use caelestia_core::config::{
    BarPosition, BarStyle, LogoStyle, VisualizerColor, VisualizerReactivity, VisualizerStyle,
    WorkspaceAnimStyle, WorkspaceStyle,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING;

use caelestia_core::settings::PRESETS;
use caelestia_core::state::WeatherPlace;
use crate::launcher_window::LauncherInput;

pub const SETTINGS_SECTIONS: usize = 8;
/// The Taskbar page, last in `SECTIONS` so the other pages keep their numbers.
const TASKBAR_SECTION: usize = 7;
const RAIL_ORDER: [usize; SETTINGS_SECTIONS] = [0, TASKBAR_SECTION, 1, 2, 3, 4, 5, 6];
/// Module chips per row on the bar order card.
const ORDER_COLS: usize = 4;

const RAIL_W: f32 = 192.0;
const HEADER_H: f32 = 60.0;
const WINDOW_RADIUS: f32 = 22.0;
const PAD_X: f32 = 24.0;
const PAD_TOP: f32 = 18.0;
const PAD_BOTTOM: f32 = 26.0;

/// Search for the weather location on the Behavior page.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PlaceSearch {
    #[default]
    Idle,
    Searching,
    Failed,
    Found(Vec<WeatherPlace>),
}

#[derive(Clone, Debug)]
pub struct SettingsHubState {
    pub section: u8,         // 0..8
    pub scroll_px: f32,      // current vertical scroll offset in physical px
    pub max_scroll_px: f32,  // updated each draw pass
    pub hovered: Option<usize>,
    pub saved_flash: f32,    // 0..1 "Saved" badge opacity
    pub bar_enabled: bool,
    pub fast_startup: bool,
    pub place_query: String,
    /// The place search has the keyboard.
    pub place_focus: bool,
    pub place_search: PlaceSearch,
    pub viz_preview: bar_visualizer::VizAnimState,
    pub ws_anim_trail: caelestia_core::anim::WorkspaceTrailAnim,
    ws_anim_step_idx: usize,
    ws_anim_hold_s: f32,
    ws_anim_last_style: Option<WorkspaceAnimStyle>,
    ws_anim_last_trail: Option<bool>,
}

const WS_PREVIEW_ORDER: [usize; 4] = [0, 2, 1, 3];
const WS_PREVIEW_SLOT_W: f32 = 22.0;
const WS_PREVIEW_PITCH: f32 = 30.0;
const WS_PREVIEW_START_X: f32 = 4.0;

impl Default for SettingsHubState {
    fn default() -> Self {
        let mut ws_anim_trail = caelestia_core::anim::WorkspaceTrailAnim::new();
        ws_anim_trail.set_bounds_styled(
            WS_PREVIEW_START_X + WS_PREVIEW_PITCH,
            WS_PREVIEW_START_X + WS_PREVIEW_PITCH + WS_PREVIEW_SLOT_W,
            true,
            WorkspaceAnimStyle::Smooth,
        );
        ws_anim_trail.step(1.0);
        Self {
            section: 0,
            scroll_px: 0.0,
            max_scroll_px: 0.0,
            hovered: None,
            saved_flash: 0.0,
            bar_enabled: true,
            fast_startup: false,
            place_query: String::new(),
            place_focus: false,
            place_search: PlaceSearch::Idle,
            viz_preview: bar_visualizer::preview_snapshot_state(12, 1.15, None),
            ws_anim_trail,
            ws_anim_step_idx: 2,
            ws_anim_hold_s: 0.65,
            ws_anim_last_style: None,
            ws_anim_last_trail: None,
        }
    }
}

impl SettingsHubState {
    /// Edits the place search. Enter returns the text to look up.
    pub fn type_place(&mut self, input: LauncherInput) -> Option<String> {
        let query = &mut self.place_query;
        match input {
            LauncherInput::Char(c) if query.chars().count() < 60 => query.push(c),
            LauncherInput::Erase => { query.pop(); }
            LauncherInput::EraseWord => query.truncate(query.trim_end().rfind(' ').map_or(0, |i| i + 1)),
            LauncherInput::Accept if !query.trim().is_empty() => {
                // Also keeps a held Enter key from asking again and again.
                if !matches!(self.place_search, PlaceSearch::Idle | PlaceSearch::Failed) { return None; }
                self.place_search = PlaceSearch::Searching;
                return Some(query.trim().to_string());
            }
            _ => return None,
        }
        // What was found is not for this text.
        self.place_search = PlaceSearch::Idle;
        None
    }

    /// Takes the answer to a place search, `None` when it failed. Returns whether it was used.
    pub fn place_answer(&mut self, query: &str, places: Option<Vec<WeatherPlace>>) -> bool {
        let wanted = match self.place_search {
            PlaceSearch::Searching => true,
            // The failure may be of an older search for the same text.
            PlaceSearch::Failed => places.is_some(),
            _ => false,
        };
        let used = wanted && self.place_query.trim() == query;
        if used {
            self.place_search = places.map_or(PlaceSearch::Failed, PlaceSearch::Found);
        }
        used
    }

    /// Steps the live Animation Feel preview pill on the Workspaces page.
    /// Returns true only when the preview visually changed (0 repaints while resting between hops).
    pub fn step_ws_preview(&mut self, dt: f32, style: WorkspaceAnimStyle, trail_on: bool) -> bool {
        let dt = dt.clamp(0.001, 0.05);
        let style_changed = self.ws_anim_last_style.is_some_and(|prev| prev != style)
            || self.ws_anim_last_trail.is_some_and(|prev| prev != trail_on);
        self.ws_anim_last_style = Some(style);
        self.ws_anim_last_trail = Some(trail_on);

        if style_changed {
            self.ws_anim_step_idx = (self.ws_anim_step_idx + 1) % WS_PREVIEW_ORDER.len();
            let slot = WS_PREVIEW_ORDER[self.ws_anim_step_idx];
            let s = WS_PREVIEW_START_X + slot as f32 * WS_PREVIEW_PITCH;
            self.ws_anim_trail.set_bounds_styled(s, s + WS_PREVIEW_SLOT_W, trail_on, style);
            self.ws_anim_hold_s = 0.95;
            return true;
        }

        if self.ws_anim_trail.is_active() {
            self.ws_anim_trail.step(dt);
            return true;
        }

        self.ws_anim_hold_s -= dt;
        if self.ws_anim_hold_s <= 0.0 {
            self.ws_anim_step_idx = (self.ws_anim_step_idx + 1) % WS_PREVIEW_ORDER.len();
            let slot = WS_PREVIEW_ORDER[self.ws_anim_step_idx];
            let s = WS_PREVIEW_START_X + slot as f32 * WS_PREVIEW_PITCH;
            self.ws_anim_trail.set_bounds_styled(s, s + WS_PREVIEW_SLOT_W, trail_on, style);
            self.ws_anim_hold_s = 0.95;
            return true;
        }
        false
    }
}

struct SectionMeta {
    icon: &'static str,
    label: &'static str,
    breadcrumb: &'static str,
}

const SECTIONS: [SectionMeta; SETTINGS_SECTIONS] = [
    SectionMeta { icon: "auto_awesome", label: "Style & Presets", breadcrumb: "SETTINGS  ›  STYLE & PRESETS" },
    SectionMeta { icon: "grid_view", label: "Workspaces", breadcrumb: "SETTINGS  ›  WORKSPACES" },
    SectionMeta { icon: "equalizer", label: "Visualizer", breadcrumb: "SETTINGS  ›  VISUALIZER" },
    SectionMeta { icon: "dock_to_left", label: "Modules & Bar", breadcrumb: "SETTINGS  ›  MODULES & BAR" },
    SectionMeta { icon: "palette", label: "Theme & Glass", breadcrumb: "SETTINGS  ›  THEME & GLASS" },
    SectionMeta { icon: "tune", label: "Behavior", breadcrumb: "SETTINGS  ›  BEHAVIOR" },
    SectionMeta { icon: "info", label: "About", breadcrumb: "SETTINGS  ›  ABOUT" },
    SectionMeta { icon: "apps", label: "Taskbar", breadcrumb: "SETTINGS  ›  TASKBAR" },
];

struct Choice<T> {
    val: T,
    label: &'static str,
    desc: &'static str,
}

const BAR_STYLES: [Choice<BarStyle>; 7] = [
    Choice { val: BarStyle::Frame, label: "Frame", desc: "4-edge concave border" },
    Choice { val: BarStyle::Island, label: "Island", desc: "Floating centered pill" },
    Choice { val: BarStyle::Floating, label: "Floating", desc: "Full floating rounded bar" },
    Choice { val: BarStyle::Edge, label: "Edge", desc: "Clean flush edge bar" },
    Choice { val: BarStyle::Islands, label: "Islands", desc: "3 split floating pills" },
    Choice { val: BarStyle::Pills, label: "Pills", desc: "Pill for every module" },
    Choice { val: BarStyle::Notch, label: "Notch", desc: "Edge notch + side pills" },
];

const WS_STYLES: [Choice<WorkspaceStyle>; 7] = [
    Choice { val: WorkspaceStyle::Apps, label: "App list", desc: "Active window icons" },
    Choice { val: WorkspaceStyle::Single, label: "Single app", desc: "One icon per space" },
    Choice { val: WorkspaceStyle::Dots, label: "Dots", desc: "Minimal pill dots" },
    Choice { val: WorkspaceStyle::Numbers, label: "Numbers", desc: "1 · 2 · 3 · 4 badges" },
    Choice { val: WorkspaceStyle::Letters, label: "Letters", desc: "A · B · C · D labels" },
    Choice { val: WorkspaceStyle::Pacman, label: "Pac-Man", desc: "Playful retro chomp" },
    Choice { val: WorkspaceStyle::Lines, label: "Lines", desc: "Sleek thin dashes" },
];

const WS_ANIMS: [Choice<WorkspaceAnimStyle>; 3] = [
    Choice { val: WorkspaceAnimStyle::Smooth, label: "Smooth", desc: "Calm glide" },
    Choice { val: WorkspaceAnimStyle::Bouncy, label: "Bouncy", desc: "Soft spring" },
    Choice { val: WorkspaceAnimStyle::Snappy, label: "Snappy", desc: "Instant snap" },
];

const ALL_MODULES: [Choice<&'static str>; 14] = [
    Choice { val: "logo", label: "Logo", desc: "auto_awesome" },
    Choice { val: "search", label: "Search", desc: "search" },
    Choice { val: "workspaces", label: "Workspaces", desc: "grid_view" },
    Choice { val: "active_window", label: "Window", desc: "desktop_windows" },
    Choice { val: "media", label: "Media", desc: "music_note" },
    Choice { val: "weather", label: "Weather", desc: "cloud" },
    Choice { val: "sysmon", label: "Sysmon", desc: "memory" },
    Choice { val: "tray", label: "Tray", desc: "apps" },
    Choice { val: "clock", label: "Clock", desc: "schedule" },
    Choice { val: "notifications", label: "Notifications", desc: "notifications" },
    Choice { val: "status_icons", label: "Status icons", desc: "network_wifi" },
    Choice { val: "power", label: "Power", desc: "power_settings_new" },
    Choice { val: "keyboard_layout", label: "Keyboard", desc: "language" },
    Choice { val: "tasks", label: "App buttons", desc: "apps" },
];

const VIZ_STYLES: [Choice<VisualizerStyle>; 8] = [
    Choice { val: VisualizerStyle::Cava, label: "Cava", desc: "Classic rising bars" },
    Choice { val: VisualizerStyle::Mirror, label: "Mirror", desc: "Dynamic Island pills" },
    Choice { val: VisualizerStyle::Ribbon, label: "Ribbon", desc: "Smooth filled wave" },
    Choice { val: VisualizerStyle::Led, label: "LED Rack", desc: "Segmented hi-fi bars" },
    Choice { val: VisualizerStyle::Matrix, label: "Dot Matrix", desc: "Nothing dot grid" },
    Choice { val: VisualizerStyle::Dual, label: "Dual Wave", desc: "Layered mirror glow" },
    Choice { val: VisualizerStyle::Pulse, label: "Bass Pulse", desc: "Living beat orb" },
    Choice { val: VisualizerStyle::Waveform, label: "Waveform", desc: "Glowing audio scope" },
];

const VIZ_COLORS: [Choice<VisualizerColor>; 6] = [
    Choice { val: VisualizerColor::Theme, label: "Theme", desc: "" },
    Choice { val: VisualizerColor::Gradient, label: "Gradient", desc: "" },
    Choice { val: VisualizerColor::Spectrum, label: "Spectrum", desc: "" },
    Choice { val: VisualizerColor::Album, label: "Album Art", desc: "" },
    Choice { val: VisualizerColor::Heat, label: "Heat", desc: "" },
    Choice { val: VisualizerColor::Mono, label: "Mono", desc: "" },
];

const VIZ_REACTIVITIES: [Choice<VisualizerReactivity>; 3] = [
    Choice { val: VisualizerReactivity::Calm, label: "Calm", desc: "Smooth ambient glide" },
    Choice { val: VisualizerReactivity::Balanced, label: "Balanced", desc: "Crisp & musical" },
    Choice { val: VisualizerReactivity::Punchy, label: "Punchy", desc: "Snappy beat response" },
];

const LOGO_STYLES: [Choice<LogoStyle>; 15] = [
    Choice { val: LogoStyle::Windows, label: "Windows", desc: "" },
    Choice { val: LogoStyle::BlackHole, label: "Black Hole", desc: "" },
    Choice { val: LogoStyle::Moon, label: "Moon", desc: "" },
    Choice { val: LogoStyle::Sparkles, label: "Sparkles", desc: "" },
    Choice { val: LogoStyle::Apps, label: "Apps", desc: "" },
    Choice { val: LogoStyle::Tux, label: "Tux", desc: "" },
    Choice { val: LogoStyle::Arch, label: "Arch", desc: "" },
    Choice { val: LogoStyle::Debian, label: "Debian", desc: "" },
    Choice { val: LogoStyle::Ubuntu, label: "Ubuntu", desc: "" },
    Choice { val: LogoStyle::Fedora, label: "Fedora", desc: "" },
    Choice { val: LogoStyle::NixOs, label: "NixOS", desc: "" },
    Choice { val: LogoStyle::Mint, label: "Mint", desc: "" },
    Choice { val: LogoStyle::Manjaro, label: "Manjaro", desc: "" },
    Choice { val: LogoStyle::OpenSuse, label: "openSUSE", desc: "" },
    Choice { val: LogoStyle::Hyprland, label: "Hyprland", desc: "" },
];

const LOGO_COLORS: [Choice<(&'static str, Rgba)>; 7] = [
    Choice { val: ("default", Rgba::from_rgb(0x8e, 0xa2, 0xff)), label: "Default", desc: "" },
    Choice { val: ("theme", Rgba::from_rgb(0xce, 0xb8, 0xf8)), label: "Theme", desc: "" },
    Choice { val: ("white", Rgba::from_rgb(0xf4, 0xf4, 0xf8)), label: "White", desc: "" },
    Choice { val: ("gold", Rgba::from_rgb(0xf6, 0xc4, 0x53)), label: "Gold", desc: "" },
    Choice { val: ("ice", Rgba::from_rgb(0x7d, 0xd3, 0xfc)), label: "Ice", desc: "" },
    Choice { val: ("rose", Rgba::from_rgb(0xf4, 0x72, 0xb6)), label: "Rose", desc: "" },
    Choice { val: ("violet", Rgba::from_rgb(0xa7, 0x8b, 0xfa)), label: "Violet", desc: "" },
];

pub(super) struct ThemeChoice {
    pub id: &'static str,
    pub label: &'static str,
    pub sub: &'static str,
    pub surface: Rgba,
    pub card: Rgba,
    pub primary: Rgba,
    pub tertiary: Rgba,
}

pub(super) const THEMES: [ThemeChoice; 3] = [
    ThemeChoice {
        id: "caelestia",
        label: "Caelestia",
        sub: "Obsidian violet",
        surface: Rgba::from_rgb(0x12, 0x11, 0x16),
        card: Rgba::from_rgb(0x28, 0x25, 0x30),
        primary: Rgba::from_rgb(0xce, 0xb8, 0xf8),
        tertiary: Rgba::from_rgb(0xef, 0xb8, 0xc8),
    },
    ThemeChoice {
        id: "sakura",
        label: "Sakura",
        sub: "Warm cherry dusk",
        surface: Rgba::from_rgb(0x1b, 0x13, 0x16),
        card: Rgba::from_rgb(0x31, 0x23, 0x28),
        primary: Rgba::from_rgb(0xff, 0xb0, 0xca),
        tertiary: Rgba::from_rgb(0xf0, 0xbc, 0x95),
    },
    ThemeChoice {
        id: "light",
        label: "Light",
        sub: "Soft daylight",
        surface: Rgba::from_rgb(0xff, 0xf8, 0xf6),
        card: Rgba::from_rgb(0xf2, 0xe6, 0xe2),
        primary: Rgba::from_rgb(0x88, 0x48, 0x3f),
        tertiary: Rgba::from_rgb(0x6c, 0x5b, 0x29),
    },
];

// ============================================================================
// Drawing Helpers
// ============================================================================

use super::mix_rgba as mix;

#[inline]
fn r(x: f32, y: f32, w: f32, h: f32) -> RectF { RectF::new(x, y, w, h) }

fn fill_left_rounded_rect(dc: &ID2D1DeviceContext, rect: RectF, rad: f32, color: Rgba) -> Result<()> {
    let rad = rad.min(rect.w).min(rect.h * 0.5).max(0.5);
    let factory = unsafe { dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let sz = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: rad, height: rad };
    unsafe {
        sink.BeginFigure(Vector2::new(rect.right(), rect.y), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(Vector2::new(rect.x + rad, rect.y));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(rect.x, rect.y + rad),
            size: sz,
            rotationAngle: 0.0,
            sweepDirection: windows::Win32::Graphics::Direct2D::D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(Vector2::new(rect.x, rect.bottom() - rad));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(rect.x + rad, rect.bottom()),
            size: sz,
            rotationAngle: 0.0,
            sweepDirection: windows::Win32::Graphics::Direct2D::D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(Vector2::new(rect.right(), rect.bottom()));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        let br = brush(dc, color)?;
        dc.FillGeometry(&path, &br, None);
    }
    Ok(())
}

struct HubCtx<'a> {
    dc: &'a ID2D1DeviceContext,
    fonts: &'a FontEngine,
    cache: &'a RenderCache,
    p: &'a M3DarkPalette,
    scale: f32,
    hovered: Option<usize>,
    /// Optional physical-pixel clip rect for scrollable pane hit regions.
    clip_px: Option<RectF>,
    /// Physical-pixel window bounds for clamping.
    win_w_px: f32,
    win_h_px: f32,
}

impl<'a> HubCtx<'a> {
    #[inline]
    fn px(&self, b: RectF) -> RectF {
        let s = self.scale;
        r(b.x * s, b.y * s, b.w * s, b.h * s)
    }

    fn fill(&self, b: RectF, rad: f32, color: Rgba) -> Result<()> {
        if b.w <= 0.0 || b.h <= 0.0 { return Ok(()); }
        let br = brush(self.dc, color)?;
        unsafe { self.dc.FillRoundedRectangle(&rrect(self.px(b), rad.min(b.w.min(b.h) * 0.5).max(0.0) * self.scale), &br) };
        Ok(())
    }

    fn stroke(&self, b: RectF, rad: f32, width_dp: f32, color: Rgba) -> Result<()> {
        if b.w <= 0.0 || b.h <= 0.0 { return Ok(()); }
        let br = brush(self.dc, color)?;
        let rr = rad.min(b.w.min(b.h) * 0.5).max(0.0) * self.scale;
        unsafe { self.dc.DrawRoundedRectangle(&rrect(self.px(b), rr), &br, (width_dp * self.scale).max(0.75), None) };
        Ok(())
    }

    fn circle(&self, cx: f32, cy: f32, rad: f32, color: Rgba) -> Result<()> {
        let (br, s) = (brush(self.dc, color)?, self.scale);
        unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(cx * s, cy * s), radiusX: rad * s, radiusY: rad * s }, &br) };
        Ok(())
    }

    fn circle_stroke(&self, cx: f32, cy: f32, rad: f32, width_dp: f32, color: Rgba) -> Result<()> {
        let (br, s) = (brush(self.dc, color)?, self.scale);
        unsafe { self.dc.DrawEllipse(&D2D1_ELLIPSE { point: Vector2::new(cx * s, cy * s), radiusX: rad * s, radiusY: rad * s }, &br, (width_dp * s).max(0.75), None) };
        Ok(())
    }

    fn line(&self, x: f32, y: f32, w: f32, color: Rgba) -> Result<()> {
        let (br, s) = (brush(self.dc, color)?, self.scale);
        unsafe { self.dc.FillRectangle(&rect_d2d(r(x * s, y * s, w * s, 1.0)), &br) };
        Ok(())
    }

    fn grad_fill(&self, b: RectF, rad: f32, from: Rgba, to: Rgba, diag: bool) -> Result<()> {
        let pb = self.px(b);
        let ramp = self.cache.ramp(self.dc, &[D2D1_GRADIENT_STOP { position: 0.0, color: col(from) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(to) }])?;
        let end = if diag { Vector2::new(pb.right(), pb.bottom()) } else { Vector2::new(pb.right(), pb.y) };
        let br = unsafe { self.dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(pb.x, pb.y), endPoint: end }, None, &ramp)? };
        unsafe { self.dc.FillRoundedRectangle(&rrect(pb, rad.min(b.w.min(b.h) * 0.5).max(0.0) * self.scale), &br) };
        Ok(())
    }

    fn radial_glow(&self, cx: f32, cy: f32, rad: f32, center_col: Rgba) -> Result<()> {
        let s = self.scale;
        let ramp = self.cache.ramp(self.dc, &[D2D1_GRADIENT_STOP { position: 0.0, color: col(center_col) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(center_col.with_alpha(0.0)) }])?;
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: Vector2::new(cx * s, cy * s), gradientOriginOffset: Vector2::new(0.0, 0.0), radiusX: rad * s, radiusY: rad * s };
        let br = unsafe { self.dc.CreateRadialGradientBrush(&props, None, &ramp)? };
        unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: props.center, radiusX: props.radiusX, radiusY: props.radiusY }, &br) };
        Ok(())
    }

    fn draw_txt(&self, family: PCWSTR, b: RectF, txt: &str, size: f32, color: Rgba, align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT, weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT) -> Result<()> {
        draw_text(self.dc, self.fonts, txt, family, size * self.scale, weight, align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, self.px(b), color, false)
    }

    fn text(&self, b: RectF, txt: &str, size: f32, color: Rgba, align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT, weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT) -> Result<()> {
        self.draw_txt(FAMILY_SANS, b, txt, size, color, align, weight)
    }

    fn rubik(&self, b: RectF, txt: &str, size: f32, color: Rgba, align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT, weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT) -> Result<()> {
        self.draw_txt(FAMILY_RUBIK, b, txt, size, color, align, weight)
    }

    fn icon(&self, b: RectF, glyph: &str, size: f32, color: Rgba) -> Result<()> {
        self.draw_txt(FAMILY_ICONS, b, glyph, size, color, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_normal())
    }

    fn card(&self, area: RectF, rad: f32) -> Result<()> {
        let bg = self.p.surface_container.with_alpha(if cfg!(test) { 1.0 } else { 0.92 });
        let rim = self.p.outline_variant.with_alpha(0.28);
        fill_m3_card(self.dc, self.px(area), rad * self.scale, bg, rim, self.scale)
    }

    fn card_header(&self, x: f32, y: f32, w: f32, icon: &str, title: &str, subtitle: Option<&str>) -> Result<f32> {
        let badge = r(x, y, 28.0, 28.0);
        self.fill(badge, 9.0, self.p.primary.with_alpha(0.14))?;
        self.icon(badge, icon, 16.0, self.p.primary)?;
        if let Some(sub) = subtitle {
            self.text(r(x + 38.0, y - 1.0, w - 38.0, 17.0), title, 14.0, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
            self.text(r(x + 38.0, y + 15.0, w - 38.0, 14.0), sub, 11.0, self.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
            Ok(y + 40.0)
        } else {
            self.text(r(x + 38.0, y, w - 38.0, 28.0), title, 14.0, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
            Ok(y + 38.0)
        }
    }

    fn section_heading(&self, x: f32, y: f32, w: f32, title: &str, sub: &str) -> Result<f32> {
        self.text(r(x, y, w, 20.0), title, 14.0, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        self.text(r(x, y + 19.0, w, 15.0), sub, 11.2, self.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        Ok(y + 42.0)
    }

    fn check_badge(&self, cx: f32, cy: f32, rad: f32) -> Result<()> {
        self.circle(cx, cy, rad + 1.5, self.p.surface_container)?;
        self.circle(cx, cy, rad, self.p.primary)?;
        self.icon(r(cx - rad, cy - rad, rad * 2.0, rad * 2.0), "check", rad * 1.45, self.p.on_primary)
    }

    fn switch(&self, b: RectF, on: bool, hot: bool) -> Result<()> {
        let t = if on { 1.0 } else { 0.0 };
        self.fill(b, b.h * 0.5, mix(self.p.surface_container_highest, self.p.primary, t))?;
        if !on {
            self.stroke(b, b.h * 0.5, 1.0, self.p.outline.with_alpha(0.45))?;
        }
        let cx = b.x + b.h * 0.5 + (b.w - b.h) * t;
        let cy = b.y + b.h * 0.5;
        if hot {
            self.circle(cx, cy, 14.0, self.p.primary.with_alpha(0.15))?;
        }
        let kr = if on { 8.0 } else { 6.0 };
        self.circle(cx, cy, kr, mix(self.p.outline, self.p.on_primary, t))
    }

    fn is_hot(&self, idx: usize) -> bool {
        self.hovered == Some(idx)
    }

    /// Emits a hit region clamped strictly to the scroll viewport (if active) and window bounds.
    fn push_hit(&self, hits: &mut Vec<PanelHitRegion>, logical: RectF, action: PanelClickAction) {
        let mut rect = self.px(logical);
        if let Some(clip) = self.clip_px {
            let x0 = rect.x.max(clip.x);
            let y0 = rect.y.max(clip.y);
            let x1 = rect.right().min(clip.right());
            let y1 = rect.bottom().min(clip.bottom());
            if y1 - y0 < 4.0 * self.scale || x1 - x0 < 4.0 * self.scale {
                return;
            }
            rect = RectF::new(x0, y0, x1 - x0, y1 - y0);
        }
        let x0 = rect.x.max(0.0);
        let y0 = rect.y.max(0.0);
        let x1 = rect.right().min(self.win_w_px);
        let y1 = rect.bottom().min(self.win_h_px);
        if x1 > x0 + 1.0 && y1 > y0 + 1.0 {
            hits.push(PanelHitRegion { rect: RectF::new(x0, y0, x1 - x0, y1 - y0), action });
        }
    }

    /// Tracks whether `logical` is visible inside the scroll clip for hover index accounting.
    fn hit_visible(&self, logical: RectF) -> bool {
        let rect = self.px(logical);
        if let Some(clip) = self.clip_px {
            let x0 = rect.x.max(clip.x);
            let y0 = rect.y.max(clip.y);
            let x1 = rect.right().min(clip.right());
            let y1 = rect.bottom().min(clip.bottom());
            y1 - y0 >= 4.0 * self.scale && x1 - x0 >= 4.0 * self.scale
        } else {
            true
        }
    }

    fn selectable_card(&self, card: RectF, rad: f32, selected: bool, hot: bool, mix_t: f32, sel_stroke: f32) -> Result<()> {
        let alpha = if cfg!(test) { 1.0 } else { 0.92 };
        let bg = if selected { mix(self.p.surface_container, self.p.primary_container, mix_t) }
            else if hot { self.p.surface_container_high }
            else { self.p.surface_container }.with_alpha(alpha);
        let rim = if selected { self.p.primary }
            else if hot { self.p.primary.with_alpha(0.45) }
            else { self.p.outline_variant.with_alpha(0.28) };
        self.fill(card, rad, bg)?;
        self.stroke(card, rad, if selected { sel_stroke } else { 1.0 }, rim)
    }

    fn selectable_tile(&self, tile: RectF, rad: f32, selected: bool, hot: bool, sel_alpha: f32, sel_stroke: f32) -> Result<()> {
        let bg = if selected { self.p.primary_container.with_alpha(sel_alpha) }
            else if hot { self.p.surface_container_highest }
            else { self.p.surface_container_high };
        let rim = if selected { self.p.primary } else { self.p.outline_variant.with_alpha(0.28) };
        self.fill(tile, rad, bg)?;
        self.stroke(tile, rad, if selected { sel_stroke } else { 1.0 }, rim)
    }

    #[allow(clippy::too_many_arguments)]
    fn action_button(&self, btn: RectF, rad: f32, icon: &str, label: &str, trail_icon: Option<&str>, font_sz: f32, destructive: bool, hits: &mut Vec<PanelHitRegion>, action: PanelClickAction) -> Result<()> {
        let p = self.p;
        let hot = self.hit_visible(btn) && self.is_hot(hits.len());
        let (bg, rim, icon_col, text_col) = match (destructive, hot) {
            (true, true) => (p.error.with_alpha(0.16), p.error.with_alpha(0.55), p.error, p.error),
            (true, false) => (p.surface_container_high, p.outline_variant.with_alpha(0.32), p.on_surface_variant, p.on_surface),
            (false, true) => (p.primary_container, p.primary.with_alpha(0.6), p.primary, p.on_primary_container),
            (false, false) => (p.surface_container_high, p.outline_variant.with_alpha(0.32), p.primary, p.on_surface),
        };
        self.fill(btn, rad, bg)?;
        self.stroke(btn, rad, 1.0, rim)?;
        self.icon(r(btn.x + 12.0, btn.y, 18.0, btn.h), icon, 16.5, icon_col)?;
        self.text(r(btn.x + 36.0, btn.y, btn.w - if trail_icon.is_some() { 64.0 } else { 48.0 }, btn.h), label, font_sz, text_col, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        if let Some(tr) = trail_icon { self.icon(r(btn.right() - 26.0, btn.y, 18.0, btn.h), tr, 14.5, p.primary)?; }
        self.push_hit(hits, btn, action);
        Ok(())
    }

    fn toggle_list(&self, x: f32, mut y: f32, w: f32, row_h: f32, items: &[(&str, &str, bool, PanelClickAction)], hits: &mut Vec<PanelHitRegion>) -> Result<f32> {
        for (i, (label, sub, on, action)) in items.iter().enumerate() {
            self.toggle_row(r(x, y, w, row_h), label, Some(sub), *on, action.clone(), hits)?;
            y += row_h;
            if i + 1 < items.len() { self.line(x, y, w, self.p.outline_variant.with_alpha(0.16))?; }
        }
        Ok(y)
    }

    #[allow(clippy::too_many_arguments)]
    fn stat_card(&self, card: RectF, icon: &str, icon_col: Rgba, label: &str, value: &str, value_sz: f32, bar_frac: Option<f32>, badge: Option<&str>, sub: Option<&str>) -> Result<()> {
        let p = self.p;
        self.card(card, 16.0)?;
        self.icon(r(card.x + 16.0, card.y + 16.0, 20.0, 20.0), icon, 17.0, icon_col)?;
        self.rubik(r(card.x + 42.0, card.y + 17.0, 140.0, 18.0), label, 10.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        if let Some(bdg) = badge {
            let bp = r(card.right() - 60.0, card.y + 15.0, 44.0, 20.0);
            self.fill(bp, 10.0, p.primary.with_alpha(0.14))?;
            self.rubik(bp, bdg, 10.2, p.primary, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_semibold())?;
        }
        self.text(r(card.x + 16.0, card.y + 43.0, card.w - 32.0, 22.0), value, value_sz, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        if let Some(frac) = bar_frac {
            let f = frac.clamp(0.0, 1.0);
            self.fill(r(card.x + 16.0, card.y + 72.0, card.w - 32.0, 5.0), 2.5, p.surface_container_highest)?;
            if f > 0.01 { self.fill(r(card.x + 16.0, card.y + 72.0, (card.w - 32.0) * f, 5.0), 2.5, p.primary)?; }
        } else if let Some(s) = sub {
            self.text(r(card.x + 16.0, card.y + 64.0, card.w - 32.0, 16.0), s, 11.0, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        }
        Ok(())
    }

    fn toggle_row(
        &self,
        row: RectF,
        label: &str,
        sub: Option<&str>,
        on: bool,
        action: PanelClickAction,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let hit = r(row.x - 8.0, row.y, row.w + 16.0, row.h);
        let hot = self.hit_visible(hit) && self.is_hot(hits.len());
        if hot {
            self.fill(hit, 11.0, self.p.primary.with_alpha(0.09))?;
        }
        let sw_w = 40.0;
        let sw_h = 22.0;
        let sw = r(row.right() - sw_w, row.y + (row.h - sw_h) * 0.5, sw_w, sw_h);
        self.switch(sw, on, hot)?;
        let tw = (row.w - sw_w - 14.0).max(40.0);
        if let Some(s) = sub {
            let top = row.y + (row.h - 33.0) * 0.5;
            self.text(r(row.x, top, tw, 17.0), label, 12.6, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
            self.text(r(row.x, top + 17.0, tw, 15.0), s, 11.0, self.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        } else {
            self.text(r(row.x, row.y, tw, row.h), label, 12.6, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
        }
        self.push_hit(hits, hit, action);
        Ok(())
    }

    fn slider_row(
        &self,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        slider: Slider,
        cfg: &ShellConfig,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let track_y = y + 31.0;
        let hit = r(x, track_y - 12.0, w, 24.0);
        let hot = self.hit_visible(hit) && self.is_hot(hits.len());

        let val_buf = match slider {
            Slider::FrameOpacity | Slider::CardOpacity | Slider::VizSensitivity | Slider::TaskZoom => {
                stack_fmt!(16, "{:.0}%", slider.value(cfg) * 100.0)
            }
            Slider::WorkspaceMaxIcons => stack_fmt!(16, "{}", cfg.bar.workspace_max_icons.min(8)),
            Slider::TaskMaxItems => stack_fmt!(16, "{}", cfg.taskbar.max_items),
            Slider::VizBars => stack_fmt!(16, "{}", cfg.bar.viz_bars.clamp(4, 24)),
            _ => stack_fmt!(16, "{:.0} dp", slider.value(cfg)),
        };
        self.text(r(x, y, w - 62.0, 18.0), label, 12.4, self.p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
        self.rubik(r(x + w - 62.0, y, 62.0, 18.0), val_buf.as_str(), 11.8, self.p.primary, DWRITE_TEXT_ALIGNMENT_TRAILING, FontEngine::weight_medium())?;

        let frac = slider.fraction(cfg);
        let handle_x = x + w * frac;
        self.fill(r(x, track_y - 3.0, w, 6.0), 3.0, self.p.surface_container_highest)?;
        if frac > 0.005 {
            self.fill(r(x, track_y - 3.0, w * frac, 6.0), 3.0, self.p.primary)?;
        }
        if hot {
            self.circle(handle_x, track_y, 12.0, self.p.primary.with_alpha(0.16))?;
        }
        let rad = if hot { 7.5 } else { 6.2 };
        self.circle(handle_x, track_y, rad + 2.0, self.p.surface_container)?;
        self.circle(handle_x, track_y, rad, self.p.primary)?;
        self.push_hit(hits, hit, PanelClickAction::SettingSlider(slider));
        Ok(())
    }
}

// ============================================================================
// Public Entry Point
// ============================================================================

pub fn draw_settings_hub(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    state: &mut SettingsHubState,
    width_px: f32,
    height_px: f32,
    scale: f32,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    let _brushes = BrushScope::enter(dc);
    let raw_scale = scale.max(0.5);
    // Proportionally shrink logical dp scale on cramped/portrait/high-DPI monitors so
    // the rail, segmented controls, and cards never overlap or clip.
    let fit = (width_px / (960.0 * raw_scale))
        .min(height_px / (620.0 * raw_scale))
        .min(1.0);
    let scale = (raw_scale * fit).max(0.5);
    let w = width_px / scale;
    let h = height_px / scale;
    let pal = snap.palette;
    let section = (state.section as usize).min(SETTINGS_SECTIONS - 1);
    state.section = section as u8;

    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F::default()));
    }

    let base_ctx = HubCtx {
        dc,
        fonts,
        cache,
        p: pal,
        scale,
        hovered: state.hovered,
        clip_px: None,
        win_w_px: width_px,
        win_h_px: height_px,
    };

    // 1. Frosted-glass base veil inside the rounded window (solid in offscreen tests).
    // Live SettingsWindow keeps DWM HostBackdrop blur underneath for edge depth & tinting
    // while this veil guarantees crisp, high-contrast readability over any desktop window.
    base_ctx.fill(
        r(0.0, 0.0, w, h),
        WINDOW_RADIUS,
        pal.surface.with_alpha(if cfg!(test) { 1.0 } else { 0.78 }),
    )?;

    // 2. Left Navigation Rail (single pre-mixed frosted tonal fill + divider).
    let rail_base = mix(pal.surface_container_low, pal.on_surface, 0.015);
    let rail_tint = mix(rail_base, pal.on_surface, 0.02)
        .with_alpha(if cfg!(test) { 1.0 } else { 0.84 });
    fill_left_rounded_rect(dc, r(0.0, 0.0, RAIL_W * scale, height_px), WINDOW_RADIUS * scale, rail_tint)?;
    let v_div = brush(dc, pal.outline_variant.with_alpha(0.28))?;
    unsafe {
        dc.FillRectangle(&rect_d2d(r(RAIL_W * scale, 0.0, 1.0, height_px)), &v_div);
    }

    draw_rail(&base_ctx, snap.config, section, h, hits)?;

    // 3. Top Content Header (56-60dp draggable zone + Saved badge + Close button).
    draw_header(&base_ctx, section, w, state.saved_flash, hits)?;

    // 4. Scrollable Right Content Pane.
    let view_x = RAIL_W;
    let view_y = HEADER_H;
    let view_w = (w - RAIL_W).max(120.0);
    let view_h = (h - HEADER_H).max(80.0);
    let content_x = view_x + PAD_X;
    let content_w = (view_w - PAD_X * 2.0).max(100.0);

    let total_content_h = page_content_height(section, snap.config, &state.place_search);
    let max_scroll_dp = (total_content_h + PAD_TOP + PAD_BOTTOM - view_h).max(0.0);
    state.max_scroll_px = (max_scroll_dp * scale).max(0.0);
    state.scroll_px = state.scroll_px.clamp(0.0, state.max_scroll_px);

    let scroll_dp = state.scroll_px / scale;
    let start_y = view_y + PAD_TOP - scroll_dp;

    let clip_rect_px = RectF::new(view_x * scale, view_y * scale, view_w * scale, view_h * scale);
    let scroll_ctx = HubCtx {
        dc,
        fonts,
        cache,
        p: pal,
        scale,
        hovered: state.hovered,
        clip_px: Some(clip_rect_px),
        win_w_px: width_px,
        win_h_px: height_px,
    };

    let content_res = unsafe {
        dc.PushAxisAlignedClip(&rect_d2d(clip_rect_px), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let res = match section {
            0 => draw_page_style(&scroll_ctx, content_x, start_y, content_w, snap.config, hits),
            1 => draw_page_workspaces(&scroll_ctx, content_x, start_y, content_w, snap.config, &state.ws_anim_trail, hits),
            2 => draw_page_visualizer(&scroll_ctx, content_x, start_y, content_w, snap, &state.viz_preview, hits),
            3 => draw_page_modules(&scroll_ctx, content_x, start_y, content_w, snap.config, hits),
            4 => draw_page_theme(&scroll_ctx, content_x, start_y, content_w, snap.config, hits),
            5 => draw_page_behavior(&scroll_ctx, content_x, start_y, content_w, snap.config, snap.startup_enabled, state, hits),
            TASKBAR_SECTION => draw_page_taskbar(&scroll_ctx, content_x, start_y, content_w, snap.config, hits),
            _ => draw_page_about(&scroll_ctx, content_x, start_y, content_w, snap),
        };
        dc.PopAxisAlignedClip();
        res
    };
    content_res?;

    // 5. Sleek thin scrollbar thumb on right edge when content overflows.
    if state.max_scroll_px > 1.0 {
        let track_margin = 10.0;
        let track_h = (view_h - track_margin * 2.0).max(24.0);
        let total_dp = total_content_h + PAD_TOP + PAD_BOTTOM;
        let thumb_h = ((view_h / total_dp) * track_h).clamp(28.0, track_h);
        let frac = (state.scroll_px / state.max_scroll_px).clamp(0.0, 1.0);
        let thumb_y = view_y + track_margin + (track_h - thumb_h) * frac;
        let thumb_x = w - 8.0;
        base_ctx.fill(r(thumb_x, view_y + track_margin, 3.5, track_h), 1.75, pal.on_surface.with_alpha(0.04))?;
        base_ctx.fill(r(thumb_x, thumb_y, 3.5, thumb_h), 1.75, pal.on_surface.with_alpha(0.24))?;
    }

    // 6. Outer hairline rim drawn last so it stays crisp over the rail seam.
    let inset = 0.5 / scale;
    base_ctx.stroke(
        r(inset, inset, w - inset * 2.0, h - inset * 2.0),
        WINDOW_RADIUS - inset,
        1.0 / scale,
        pal.on_surface.with_alpha(0.13),
    )?;
    Ok(())
}

/// Exact logical height of each section's inner content (excluding top/bottom viewport padding).
fn page_content_height(section: usize, cfg: &ShellConfig, places: &PlaceSearch) -> f32 {
    match section {
        // Style & Presets: presets (112) + gap (14) + pos card (76) + gap (18) + heading (42) + 3 rows*(134+12) - 12
        0 => 112.0 + 14.0 + 76.0 + 18.0 + 42.0 + 3.0 * 134.0 + 2.0 * 12.0,
        // Workspaces: heading (42) + 3 rows*(114+12) - 12 + gap (18) + anim card (118) + gap (14) + slider/trail card (128)
        1 => 42.0 + 3.0 * 114.0 + 2.0 * 12.0 + 18.0 + 118.0 + 14.0 + 128.0,
        // Visualizer: hero (96) + gap (16) + heading (42) + 2 rows*(104+12) - 12 + gap (16) + color (120) + gap (14) + react (112) + gap (14) + tuning (260)
        2 => 96.0 + 16.0 + 42.0 + 2.0 * 104.0 + 12.0 + 16.0 + 120.0 + 14.0 + 112.0 + 14.0 + 260.0,
        // Modules & Bar: modules card (275) + gap (14) + logo card (366) + gap (14) + clock & status card (397)
        3 => 275.0 + 14.0 + LOGO_CARD_H + 14.0 + 397.0,
        // Theme & Glass: theme card (202) + gap (14) + glass card (260) + gap (14) + geometry card (218)
        4 => 202.0 + 14.0 + 260.0 + 14.0 + 218.0,
        // Behavior: bar card (166) + gap (14) + interaction card (288) + gap (14) + media card (108) + gap (14) + weather card + gap (14) + utility card (106)
        5 => 166.0 + 14.0 + 288.0 + 14.0 + 108.0 + 14.0 + weather_card_height(cfg, places) + 14.0 + 106.0,
        TASKBAR_SECTION => TASK_BUTTONS_H + 14.0 + TASK_BAR_H + 14.0 + TASK_LOOK_H + 14.0 + TASK_CLICKS_H + 14.0 + order_card_height(cfg),
        // About: hero (130) + gap (16) + 2x2 hw cards (2*92+12) + gap (16) + shortcuts card (202)
        _ => 130.0 + 16.0 + 196.0 + 16.0 + 202.0,
    }
}

// ============================================================================
// Left Navigation Rail & Top Header
// ============================================================================

fn draw_rail(ctx: &HubCtx<'_>, cfg: &ShellConfig, active: usize, h: f32, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.p;

    // Brand mark + title + version badge.
    let emblem = r(16.0, 19.0, 34.0, 34.0);
    ctx.fill(emblem, 11.0, p.primary_container.with_alpha(0.55))?;
    ctx.stroke(emblem, 11.0, 1.0, p.primary.with_alpha(0.28))?;
    let _ = bar_marks::draw_bar_logo(
        ctx.dc,
        ctx.cache,
        ctx.fonts,
        ctx.px(emblem),
        ctx.scale,
        false,
        cfg.bar.logo_kind(),
        &cfg.bar.logo_color,
        p,
    );

    ctx.text(r(58.0, 18.0, 122.0, 20.0), "Caelestia Win", 14.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_bold())?;
    let badge = r(58.0, 39.0, 34.0, 15.0);
    ctx.fill(badge, 5.0, p.primary.with_alpha(0.16))?;
    ctx.rubik(badge, "v0.3", 9.2, p.primary, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_semibold())?;
    ctx.text(r(98.0, 39.0, 82.0, 15.0), "Settings", 10.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;

    ctx.line(14.0, 68.0, RAIL_W - 28.0, p.outline_variant.with_alpha(0.22))?;

    // Clean pill nav items (adaptive pitch ensures zero overlap with bottom buttons).
    let reset_y = h - 46.0;
    let edit_y = reset_y - 40.0;
    let avail_nav = (edit_y - 98.0).max(200.0);
    let pitch = (avail_nav / SETTINGS_SECTIONS as f32).clamp(32.0, 42.0);
    let item_h = (pitch - 4.0).clamp(28.0, 38.0);
    let mut y = 80.0;
    for i in RAIL_ORDER {
        let sec = &SECTIONS[i];
        let pill = r(10.0, y, RAIL_W - 20.0, item_h);
        let selected = i == active;
        let hot = ctx.is_hot(hits.len());
        if selected {
            ctx.fill(pill, 12.0, p.primary_container)?;
            // Sleek left accent pill bar inside the active item.
            ctx.fill(r(pill.x + 3.0, pill.y + (item_h - 18.0) * 0.5, 3.0, 18.0), 1.5, p.primary)?;
        } else if hot {
            ctx.fill(pill, 12.0, p.on_surface.with_alpha(0.065))?;
        }
        let icon_col = if selected { p.primary } else if hot { p.on_surface } else { p.on_surface_variant };
        let text_col = if selected { p.on_primary_container } else if hot { p.on_surface } else { p.on_surface_variant };
        ctx.icon(r(pill.x + 12.0, pill.y, 20.0, pill.h), sec.icon, 17.5, icon_col)?;
        ctx.text(
            r(pill.x + 39.0, pill.y, pill.w - 48.0, pill.h),
            sec.label,
            12.6,
            text_col,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            if selected { FontEngine::weight_semibold() } else { FontEngine::weight_medium() },
        )?;
        ctx.push_hit(hits, pill, PanelClickAction::SettingsNav(i as u8));
        y += pitch;
    }

    // Bottom quick utility pills.
    ctx.line(14.0, edit_y - 12.0, RAIL_W - 28.0, p.outline_variant.with_alpha(0.22))?;

    let edit_btn = r(12.0, edit_y, RAIL_W - 24.0, 33.0);
    let edit_hot = ctx.is_hot(hits.len());
    ctx.fill(edit_btn, 10.0, if edit_hot { p.surface_container_highest } else { p.surface_container_high })?;
    ctx.stroke(edit_btn, 10.0, 1.0, p.outline_variant.with_alpha(0.32))?;
    ctx.icon(r(edit_btn.x + 9.0, edit_btn.y, 17.0, edit_btn.h), "description", 15.0, p.primary)?;
    ctx.text(r(edit_btn.x + 30.0, edit_btn.y, edit_btn.w - 52.0, edit_btn.h), "Edit config.toml", 11.4, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    ctx.icon(r(edit_btn.right() - 22.0, edit_btn.y, 16.0, edit_btn.h), "arrow_outward", 13.5, p.primary)?;
    ctx.push_hit(hits, edit_btn, PanelClickAction::EditConfig);

    let reset_btn = r(12.0, reset_y, RAIL_W - 24.0, 30.0);
    let reset_hot = ctx.is_hot(hits.len());
    if reset_hot {
        ctx.fill(reset_btn, 10.0, p.error.with_alpha(0.12))?;
    }
    let reset_col = if reset_hot { p.error } else { p.on_surface_variant };
    ctx.icon(r(reset_btn.x + 9.0, reset_btn.y, 17.0, reset_btn.h), "restart_alt", 15.0, reset_col)?;
    ctx.text(r(reset_btn.x + 30.0, reset_btn.y, reset_btn.w - 38.0, reset_btn.h), "Reset defaults", 11.2, reset_col, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    ctx.push_hit(hits, reset_btn, PanelClickAction::ResetDefaults);

    Ok(())
}

fn draw_header(ctx: &HubCtx<'_>, section: usize, w: f32, saved_flash: f32, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.p;
    let sec = &SECTIONS[section];
    let x = RAIL_W + PAD_X;
    ctx.rubik(r(x, 11.0, 320.0, 14.0), sec.breadcrumb, 9.6, p.primary.with_alpha(0.88), DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    ctx.text(r(x, 25.0, 360.0, 26.0), sec.label, 19.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_bold())?;

    // Crisp circular Close button (top-right).
    let close_sz = 32.0;
    let close_btn = r(w - 16.0 - close_sz, (HEADER_H - close_sz) * 0.5, close_sz, close_sz);
    let close_hot = ctx.is_hot(hits.len());
    ctx.fill(
        close_btn,
        close_sz * 0.5,
        if close_hot { p.error.with_alpha(0.18) } else { p.on_surface.with_alpha(0.06) },
    )?;
    ctx.icon(close_btn, "close", 17.0, if close_hot { p.error } else { p.on_surface_variant })?;
    ctx.push_hit(hits, close_btn, PanelClickAction::CloseSettings);

    // Subtle "Saved" pill badge left of close button when saved_flash > 0.05.
    if saved_flash > 0.05 {
        let a = saved_flash.clamp(0.0, 1.0);
        let pill = r(close_btn.x - 86.0, (HEADER_H - 26.0) * 0.5, 76.0, 26.0);
        let saved_tint = Rgba::from_rgb(0x4a, 0xde, 0x80);
        ctx.fill(pill, 13.0, saved_tint.with_alpha(0.16 * a))?;
        ctx.stroke(pill, 13.0, 1.0, saved_tint.with_alpha(0.42 * a))?;
        ctx.icon(r(pill.x + 8.0, pill.y, 16.0, pill.h), "check", 14.0, saved_tint.with_alpha(a))?;
        ctx.text(r(pill.x + 25.0, pill.y, 44.0, pill.h), "Saved", 11.4, saved_tint.with_alpha(a), DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
    }

    ctx.line(RAIL_W, HEADER_H - 1.0, w - RAIL_W, p.outline_variant.with_alpha(0.24))?;
    Ok(())
}

// ============================================================================
// Page 0: Style & Presets
// ============================================================================

fn active_preset(cfg: &ShellConfig) -> Option<&'static str> {
    PRESETS.iter().find(|p| p.matches(&cfg.bar)).map(|p| p.id)
}

fn draw_page_style(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    cfg: &ShellConfig,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.p;

    // 1. One-Click Curated Presets.
    y = ctx.section_heading(x, y, w, "Quick Presets", "Apply a curated desktop layout in one click")?;
    let p_gap = 10.0;
    let count = PRESETS.len() as f32;
    let p_w = (w - p_gap * (count - 1.0)) / count;
    let p_h = 70.0;
    let cur_preset = active_preset(cfg);
    for (i, preset) in PRESETS.iter().enumerate() {
        let card = r(x + i as f32 * (p_w + p_gap), y, p_w, p_h);
        let selected = cur_preset == Some(preset.id);
        let hot = ctx.hit_visible(card) && ctx.is_hot(hits.len());
        ctx.selectable_card(card, 14.0, selected, hot, 0.72, 1.6)?;
        draw_preset_glyph(ctx, r(card.x + 12.0, card.y + 11.0, card.w - 24.0, 20.0), preset.id, selected)?;
        ctx.text(
            r(card.x + 10.0, card.y + 34.0, card.w - 20.0, 17.0),
            preset.label,
            12.4,
            if selected { p.on_primary_container } else { p.on_surface },
            DWRITE_TEXT_ALIGNMENT_CENTER,
            FontEngine::weight_semibold(),
        )?;
        ctx.text(
            r(card.x + 6.0, card.y + 50.0, card.w - 12.0, 14.0),
            preset.sub,
            9.9,
            if selected { p.on_primary_container.with_alpha(0.8) } else { p.on_surface_variant },
            DWRITE_TEXT_ALIGNMENT_CENTER,
            FontEngine::weight_normal(),
        )?;
        ctx.push_hit(hits, card, PanelClickAction::Setting(Setting::ApplyPreset(preset.id)));
    }
    y += p_h + 14.0;

    // 2. Bar Position segmented selector.
    let pos_card = r(x, y, w, 76.0);
    ctx.card(pos_card, 16.0)?;
    ctx.icon(r(x + 16.0, y + 24.0, 28.0, 28.0), "dock_to_left", 18.0, p.primary)?;
    ctx.text(r(x + 52.0, y + 20.0, 220.0, 18.0), "Bar position", 13.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
    ctx.text(r(x + 52.0, y + 38.0, 260.0, 16.0), "Anchor edge for your primary monitor", 11.0, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;

    let seg_w = 340.0;
    let seg_h = 40.0;
    let seg_box = r(pos_card.right() - 16.0 - seg_w, y + (pos_card.h - seg_h) * 0.5, seg_w, seg_h);
    ctx.fill(seg_box, 12.0, p.surface_container_low)?;
    ctx.stroke(seg_box, 12.0, 1.0, p.outline_variant.with_alpha(0.25))?;

    let cur_pos = cfg.bar.bar_position();
    let item_w = (seg_box.w - 8.0) / 4.0;
    for (i, (pos, label)) in [
        (BarPosition::Left, "Left"),
        (BarPosition::Top, "Top"),
        (BarPosition::Right, "Right"),
        (BarPosition::Bottom, "Bottom"),
    ]
    .into_iter()
    .enumerate()
    {
        let pill = r(seg_box.x + 4.0 + i as f32 * item_w, seg_box.y + 4.0, item_w, seg_box.h - 8.0);
        let selected = cur_pos == pos;
        let hot = ctx.hit_visible(pill) && ctx.is_hot(hits.len());
        if selected {
            ctx.fill(pill, 9.0, p.primary_container)?;
        } else if hot {
            ctx.fill(pill, 9.0, p.on_surface.with_alpha(0.06))?;
        }
        let ink = if selected { p.on_primary_container } else { p.on_surface_variant };
        draw_mini_edge_icon(ctx, pill.x + 9.0, pill.y + (pill.h - 11.0) * 0.5, 14.0, 11.0, pos, if selected { p.primary } else { ink })?;
        ctx.text(r(pill.x + 28.0, pill.y, pill.w - 30.0, pill.h), label, 11.2, ink, DWRITE_TEXT_ALIGNMENT_LEADING, if selected { FontEngine::weight_semibold() } else { FontEngine::weight_medium() })?;
        ctx.push_hit(hits, pill, PanelClickAction::Setting(Setting::BarPosition(pos.as_str())));
    }
    y += pos_card.h + 18.0;

    // 3. Bar Style 7 Live Mini-Desktop Preview Cards (3-column grid).
    y = ctx.section_heading(x, y, w, "Bar Style", "7 live mini-desktop previews — click to switch immediately")?;
    let gap = 12.0;
    let cw = (w - gap * 2.0) / 3.0;
    let ch = 134.0;
    let cur_style = cfg.bar.bar_style();

    for (idx, meta) in BAR_STYLES.iter().enumerate() {
        let col_i = idx % 3;
        let row_i = idx / 3;
        let card = r(x + col_i as f32 * (cw + gap), y + row_i as f32 * (ch + gap), cw, ch);
        let selected = cur_style == meta.val;
        let hot = ctx.hit_visible(card) && ctx.is_hot(hits.len());
        ctx.selectable_card(card, 16.0, selected, hot, 0.36, 1.8)?;
        let preview = r(card.x + 9.0, card.y + 9.0, card.w - 18.0, 78.0);
        draw_mini_desktop_preview(ctx, preview, meta.val, cur_pos)?;
        if selected { ctx.check_badge(preview.right() - 12.0, preview.y + 12.0, 8.5)?; }
        let desc = if meta.val == BarStyle::Frame && cur_pos != BarPosition::Left { "Flush edge bar (Left for frame)" } else { meta.desc };
        ctx.text(r(card.x + 12.0, card.y + 94.0, card.w - 24.0, 18.0), meta.label, 12.8, if selected { p.primary } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(card.x + 12.0, card.y + 111.0, card.w - 24.0, 14.0), desc, 10.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, card, PanelClickAction::Setting(Setting::BarStyle(meta.val.as_str())));
    }

    // Balance remaining 2 columns of row 3 with a sleek quick-jump hint card to Theme & Glass.
    let tip_x = x + cw + gap;
    let tip_y = y + 2.0 * (ch + gap);
    let tip_w = cw * 2.0 + gap;
    let tip = r(tip_x, tip_y, tip_w, ch);
    ctx.grad_fill(tip, 16.0, p.surface_container, p.primary_container.with_alpha(0.22), true)?;
    ctx.stroke(tip, 16.0, 1.0, p.outline_variant.with_alpha(0.25))?;
    let tip_badge = r(tip.x + 18.0, tip.y + 22.0, 36.0, 36.0);
    ctx.fill(tip_badge, 11.0, p.primary.with_alpha(0.15))?;
    ctx.icon(tip_badge, "palette", 19.0, p.primary)?;
    ctx.text(r(tip.x + 66.0, tip.y + 21.0, tip.w - 86.0, 19.0), "Tune glass, thickness & rounding", 13.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
    ctx.text(r(tip.x + 66.0, tip.y + 41.0, tip.w - 86.0, 16.0), "Customize blur sigma, pill spacing, opacity, and corner radii.", 11.0, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;

    let jump = r(tip.x + 18.0, tip.bottom() - 46.0, 168.0, 30.0);
    let jump_hot = ctx.hit_visible(jump) && ctx.is_hot(hits.len());
    ctx.fill(jump, 15.0, if jump_hot { p.primary } else { p.primary_container })?;
    ctx.text(
        r(jump.x + 14.0, jump.y, jump.w - 36.0, jump.h),
        "Open Theme & Glass",
        11.2,
        if jump_hot { p.on_primary } else { p.on_primary_container },
        DWRITE_TEXT_ALIGNMENT_LEADING,
        FontEngine::weight_semibold(),
    )?;
    ctx.icon(r(jump.right() - 26.0, jump.y, 18.0, jump.h), "arrow_forward", 14.0, if jump_hot { p.on_primary } else { p.on_primary_container })?;
    ctx.push_hit(hits, jump, PanelClickAction::SettingsNav(4));

    Ok(())
}

fn draw_preset_glyph(ctx: &HubCtx<'_>, area: RectF, id: &str, selected: bool) -> Result<()> {
    let p = ctx.p;
    let accent = if selected { p.primary } else { p.primary.with_alpha(0.78) };
    let dim = if selected { p.on_primary_container.with_alpha(0.32) } else { p.outline.with_alpha(0.32) };
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    match id {
        "oyasumi" => {
            ctx.fill(r(cx - 24.0, cy - 4.0, 48.0, 8.0), 4.0, dim)?;
            ctx.fill(r(cx - 18.0, cy - 2.0, 5.0, 4.0), 2.0, accent)?;
            ctx.circle(cx - 6.0, cy, 2.0, p.on_surface_variant)?;
            ctx.circle(cx, cy, 2.0, p.on_surface_variant)?;
            ctx.fill(r(cx + 6.0, cy - 2.0, 12.0, 4.0), 2.0, accent)?;
        }
        "focus" => {
            ctx.fill(r(cx - 26.0, cy - 4.0, 14.0, 8.0), 4.0, accent)?;
            ctx.fill(r(cx - 7.0, cy - 4.0, 14.0, 8.0), 4.0, dim)?;
            ctx.fill(r(cx + 12.0, cy - 4.0, 14.0, 8.0), 4.0, dim)?;
        }
        "minimal" => {
            ctx.fill(r(cx - 18.0, cy - 3.5, 36.0, 7.0), 3.5, dim)?;
            ctx.circle(cx - 10.0, cy, 1.8, p.on_surface_variant)?;
            ctx.circle(cx - 4.0, cy, 2.2, accent)?;
            ctx.fill(r(cx + 3.0, cy - 1.5, 9.0, 3.0), 1.5, accent)?;
        }
        "everything" => {
            ctx.fill(r(cx - 28.0, cy - 4.5, 56.0, 9.0), 4.5, dim)?;
            for i in 0..5 {
                let bx = cx - 22.0 + i as f32 * 10.0;
                ctx.fill(r(bx, cy - 2.0, 7.0, 4.0), 2.0, if i == 1 || i == 4 { accent } else { p.on_surface.with_alpha(0.55) })?;
            }
        }
        "taskbar" => {
            ctx.fill(r(cx - 28.0, cy - 4.5, 56.0, 9.0), 2.5, dim)?;
            for i in 0..4 {
                let color = if i == 1 { accent } else { p.on_surface.with_alpha(0.6) };
                ctx.fill(r(cx - 14.0 + i as f32 * 7.5, cy - 2.5, 5.0, 5.0), 1.5, color)?;
            }
        }
        _ => {
            // Classic Caelestia left-edge frame glyph.
            ctx.stroke(r(cx - 16.0, cy - 8.0, 32.0, 16.0), 4.0, 1.3, dim)?;
            ctx.fill(r(cx - 16.0, cy - 8.0, 6.0, 16.0), 3.0, accent)?;
        }
    }
    Ok(())
}

fn draw_mini_edge_icon(
    ctx: &HubCtx<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pos: BarPosition,
    accent: Rgba,
) -> Result<()> {
    ctx.stroke(r(x, y, w, h), 2.5, 1.0, ctx.p.outline.with_alpha(0.65))?;
    let strip = match pos {
        BarPosition::Left => r(x + 1.5, y + 1.5, 3.0, h - 3.0),
        BarPosition::Right => r(x + w - 4.5, y + 1.5, 3.0, h - 3.0),
        BarPosition::Top => r(x + 1.5, y + 1.5, w - 3.0, 3.0),
        BarPosition::Bottom => r(x + 1.5, y + h - 4.5, w - 3.0, 3.0),
    };
    ctx.fill(strip, 1.0, accent)
}

fn draw_mini_desktop_preview(ctx: &HubCtx<'_>, area: RectF, style: BarStyle, pos: BarPosition) -> Result<()> {
    let p = ctx.p;
    let wall_a = mix(p.surface_container_lowest, p.primary, 0.34);
    let wall_b = mix(p.surface_container_low, p.tertiary, 0.36);
    ctx.grad_fill(area, 10.0, wall_a, wall_b, true)?;
    unsafe {
        ctx.dc.PushAxisAlignedClip(&rect_d2d(ctx.px(area)), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }
    let glow_res = ctx.radial_glow(area.x + area.w * 0.70, area.y + area.h * 0.48, 34.0, p.primary.with_alpha(0.30));
    unsafe {
        ctx.dc.PopAxisAlignedClip();
    }
    glow_res?;

    let bar_t = 9.0;
    let horiz = pos.is_horizontal();
    let pad = 6.0;
    let (win_area, bar_strip) = match pos {
        BarPosition::Left => (r(area.x + bar_t + pad, area.y + pad, area.w - bar_t - pad * 2.0, area.h - pad * 2.0), r(area.x, area.y, bar_t, area.h)),
        BarPosition::Right => (r(area.x + pad, area.y + pad, area.w - bar_t - pad * 2.0, area.h - pad * 2.0), r(area.right() - bar_t, area.y, bar_t, area.h)),
        BarPosition::Top => (r(area.x + pad, area.y + bar_t + pad, area.w - pad * 2.0, area.h - bar_t - pad * 2.0), r(area.x, area.y, area.w, bar_t)),
        BarPosition::Bottom => (r(area.x + pad, area.y + pad, area.w - pad * 2.0, area.h - bar_t - pad * 2.0), r(area.x, area.bottom() - bar_t, area.w, bar_t)),
    };

    let w1 = r(win_area.x, win_area.y, win_area.w * 0.62, win_area.h);
    let w2 = r(w1.right() + 4.0, win_area.y, win_area.w - w1.w - 4.0, win_area.h);
    for (win, accent_dot) in [(w1, p.primary), (w2, p.tertiary)] {
        ctx.fill(win, 4.5, p.surface.with_alpha(0.55))?;
        ctx.stroke(win, 4.5, 0.7, p.on_surface.with_alpha(0.14))?;
        ctx.circle(win.x + 5.0, win.y + 5.0, 1.5, accent_dot.with_alpha(0.85))?;
        ctx.fill(r(win.x + 9.0, win.y + 4.0, (win.w - 16.0).min(24.0), 2.0), 1.0, p.on_surface.with_alpha(0.28))?;
        ctx.fill(r(win.x + 5.0, win.y + 12.0, (win.w - 10.0).max(6.0), 2.5), 1.2, p.on_surface.with_alpha(0.14))?;
        ctx.fill(r(win.x + 5.0, win.y + 17.5, (win.w * 0.68).max(6.0), 2.5), 1.2, p.on_surface.with_alpha(0.1))?;
    }

    let bar_bg = mix(p.surface, p.surface_container_high, 0.55).with_alpha(0.95);
    let bar_rim = p.on_surface.with_alpha(0.28);
    let dot_col = p.on_surface.with_alpha(0.62);
    let edge_pill = |len: f32, full: bool| {
        if horiz {
            let py = if pos == BarPosition::Top { area.y + 3.0 } else { area.bottom() - 10.5 };
            let pw = if full { area.w - 10.0 } else { area.w * len };
            r(area.x + (area.w - pw) * 0.5, py, pw, 7.5)
        } else {
            let px = if pos == BarPosition::Left { area.x + 3.0 } else { area.right() - 10.5 };
            let ph = if full { area.h - 10.0 } else { area.h * len };
            r(px, area.y + (area.h - ph) * 0.5, 7.5, ph)
        }
    };
    match style {
        BarStyle::Frame if pos == BarPosition::Left => {
            let inset_strip = r(area.x + 1.5, area.y + 1.5, bar_t - 0.5, area.h - 3.0);
            ctx.fill(inset_strip, 7.0, p.surface.with_alpha(0.95))?;
            ctx.stroke(area, 10.0, 3.8, p.surface.with_alpha(0.95))?;
            ctx.stroke(r(area.x + bar_t + 0.5, area.y + 2.2, area.w - bar_t - 2.7, area.h - 4.4), 5.5, 0.75, p.on_surface.with_alpha(0.12))?;
            draw_mini_bar_dots(ctx, inset_strip, false, p.primary, dot_col)?;
        }
        BarStyle::Frame => {
            ctx.fill(bar_strip, 0.0, p.surface.with_alpha(0.95))?;
            draw_mini_bar_dots(ctx, bar_strip, horiz, p.primary, dot_col)?;
        }
        BarStyle::Island | BarStyle::Floating => {
            let pill = edge_pill(0.56, style == BarStyle::Floating);
            ctx.fill(pill, 4.0, bar_bg)?;
            ctx.stroke(pill, 4.0, 0.8, bar_rim)?;
            draw_mini_bar_dots(ctx, pill, horiz, p.primary, dot_col)?;
        }
        BarStyle::Edge => {
            ctx.fill(bar_strip, 0.0, bar_bg)?;
            let div = match pos {
                BarPosition::Left => r(bar_strip.right() - 0.8, bar_strip.y, 0.8, bar_strip.h),
                BarPosition::Right => r(bar_strip.x, bar_strip.y, 0.8, bar_strip.h),
                BarPosition::Top => r(bar_strip.x, bar_strip.bottom() - 0.8, bar_strip.w, 0.8),
                BarPosition::Bottom => r(bar_strip.x, bar_strip.y, bar_strip.w, 0.8),
            };
            ctx.fill(div, 0.0, p.on_surface.with_alpha(0.24))?;
            draw_mini_bar_dots(ctx, bar_strip, horiz, p.primary, dot_col)?;
        }
        BarStyle::Islands => {
            let (segs, n) = split_mini_rects(area, bar_strip, pos, horiz, 3, 4.0, 4.0);
            for (i, &seg) in segs[..n].iter().enumerate() {
                ctx.fill(seg, 3.8, bar_bg)?;
                ctx.stroke(seg, 3.8, 0.7, bar_rim)?;
                let (cx, cy) = (seg.x + seg.w * 0.5, seg.y + seg.h * 0.5);
                if i == 1 {
                    let (bar, dot) = if horiz { (r(cx - 5.5, cy - 1.3, 6.0, 2.6), (cx + 3.5, cy)) } else { (r(cx - 1.3, cy - 5.5, 2.6, 6.0), (cx, cy + 3.5)) };
                    ctx.fill(bar, 1.3, p.primary)?;
                    ctx.circle(dot.0, dot.1, 1.2, dot_col)?;
                } else {
                    let (d1, d2) = if horiz { ((cx - 3.5, cy), (cx + 3.5, cy)) } else { ((cx, cy - 3.5), (cx, cy + 3.5)) };
                    ctx.circle(d1.0, d1.1, 1.2, dot_col)?;
                    ctx.circle(d2.0, d2.1, 1.2, dot_col)?;
                }
            }
        }
        BarStyle::Pills => {
            let (segs, n) = split_mini_rects(area, bar_strip, pos, horiz, 5, 4.0, 3.0);
            for (i, &seg) in segs[..n].iter().enumerate() {
                ctx.fill(seg, 3.5, bar_bg)?;
                ctx.stroke(seg, 3.5, 0.7, if i == 2 { p.primary.with_alpha(0.6) } else { bar_rim })?;
                ctx.circle(seg.x + seg.w * 0.5, seg.y + seg.h * 0.5, 1.3, if i == 2 { p.primary } else { dot_col })?;
            }
        }
        BarStyle::Notch => {
            let (notch, pill_r, side_pills) = if horiz {
                let ny = if pos == BarPosition::Top { area.y } else { area.bottom() - 8.5 };
                let py = if pos == BarPosition::Top { area.y + 2.5 } else { area.bottom() - 9.0 };
                let (n, pw) = (r(area.x + area.w * 0.31, ny, area.w * 0.38, 8.5), area.w * 0.18);
                (n, r(n.x + n.w * 0.32, n.y + 3.0, n.w * 0.36, 2.5), [r(area.x + 6.0, py, pw, 6.5), r(area.right() - 6.0 - pw, py, pw, 6.5)])
            } else {
                let nx = if pos == BarPosition::Left { area.x } else { area.right() - 8.5 };
                let px = if pos == BarPosition::Left { area.x + 2.5 } else { area.right() - 9.0 };
                let (n, ph) = (r(nx, area.y + area.h * 0.28, 8.5, area.h * 0.44), area.h * 0.16);
                (n, r(n.x + 3.0, n.y + n.h * 0.32, 2.5, n.h * 0.36), [r(px, area.y + 5.0, 6.5, ph), r(px, area.bottom() - 5.0 - ph, 6.5, ph)])
            };
            ctx.fill(notch, 4.0, p.surface.with_alpha(0.96))?;
            ctx.fill(pill_r, 1.2, p.primary)?;
            for sp in side_pills {
                ctx.fill(sp, 3.2, bar_bg)?;
                ctx.stroke(sp, 3.2, 0.7, bar_rim)?;
                ctx.circle(sp.x + sp.w * 0.5, sp.y + sp.h * 0.5, 1.2, dot_col)?;
            }
        }
    }
    ctx.stroke(area, 10.0, 0.8, p.on_surface.with_alpha(0.14))
}

fn draw_mini_bar_dots(ctx: &HubCtx<'_>, strip: RectF, horiz: bool, accent: Rgba, dim: Rgba) -> Result<()> {
    let cx = strip.x + strip.w * 0.5;
    let cy = strip.y + strip.h * 0.5;
    if horiz {
        ctx.circle(strip.x + 6.0, cy, 1.5, accent)?;
        ctx.fill(r(cx - 8.0, cy - 1.3, 6.0, 2.6), 1.3, accent)?;
        ctx.circle(cx + 2.0, cy, 1.2, dim)?;
        ctx.circle(cx + 7.0, cy, 1.2, dim)?;
        ctx.circle(strip.right() - 6.0, cy, 1.5, dim)?;
    } else {
        ctx.circle(cx, strip.y + 6.0, 1.5, accent)?;
        ctx.fill(r(cx - 1.3, cy - 8.0, 2.6, 6.0), 1.3, accent)?;
        ctx.circle(cx, cy + 2.0, 1.2, dim)?;
        ctx.circle(cx, cy + 7.0, 1.2, dim)?;
        ctx.circle(cx, strip.bottom() - 6.0, 1.5, dim)?;
    }
    Ok(())
}

fn split_mini_rects(
    area: RectF,
    strip: RectF,
    pos: BarPosition,
    horiz: bool,
    count: usize,
    edge_pad: f32,
    gap: f32,
) -> ([RectF; 5], usize) {
    let n = count.min(5);
    let mut out = [RectF::new(0.0, 0.0, 0.0, 0.0); 5];
    let thick = 7.0;
    if horiz {
        let y = if pos == BarPosition::Top { area.y + 2.5 } else { area.bottom() - thick - 2.5 };
        let total = area.w - edge_pad * 2.0 - gap * (n - 1) as f32;
        let seg = total / n as f32;
        for (i, slot) in out[..n].iter_mut().enumerate() {
            let x = area.x + edge_pad + i as f32 * (seg + gap);
            let (sx, sw) = if n == 3 && i == 1 {
                let mid = seg * 0.9;
                (x + (seg - mid) * 0.5, mid)
            } else {
                (x, seg)
            };
            *slot = r(sx, y, sw, thick);
        }
    } else {
        let x = if pos == BarPosition::Left { strip.x + 2.5 } else { strip.right() - thick - 2.5 };
        let total = area.h - edge_pad * 2.0 - gap * (n - 1) as f32;
        let seg = total / n as f32;
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot = r(x, area.y + edge_pad + i as f32 * (seg + gap), thick, seg);
        }
    }
    (out, n)
}

// ============================================================================
// Page 1: Workspaces
// ============================================================================

fn draw_page_workspaces(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    cfg: &ShellConfig,
    ws_preview: &caelestia_core::anim::WorkspaceTrailAnim,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.p;
    y = ctx.section_heading(x, y, w, "Workspace Style", "Choose how active desktops appear inside your bar")?;

    let gap = 12.0;
    let cw = (w - gap * 2.0) / 3.0;
    let ch = 114.0;
    let cur_ws = cfg.bar.ws_style();

    for (idx, meta) in WS_STYLES.iter().enumerate() {
        let col_i = idx % 3;
        let row_i = idx / 3;
        let card = r(x + col_i as f32 * (cw + gap), y + row_i as f32 * (ch + gap), cw, ch);
        let selected = cur_ws == meta.val;
        let hot = ctx.hit_visible(card) && ctx.is_hot(hits.len());
        ctx.selectable_card(card, 16.0, selected, hot, 0.36, 1.8)?;
        let stage = r(card.x + 12.0, card.y + 12.0, card.w - 24.0, 50.0);
        ctx.fill(stage, 12.0, p.surface_container_low)?;
        ctx.stroke(stage, 12.0, 0.8, p.outline_variant.with_alpha(0.24))?;
        draw_mini_ws_preview(ctx, stage, meta.val)?;
        if selected { ctx.check_badge(card.right() - 16.0, card.y + 16.0, 8.5)?; }
        ctx.text(r(card.x + 14.0, card.y + 69.0, card.w - 28.0, 18.0), meta.label, 12.8, if selected { p.primary } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(card.x + 14.0, card.y + 87.0, card.w - 28.0, 14.0), meta.desc, 10.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, card, PanelClickAction::Setting(Setting::WorkspaceStyle(meta.val.as_str())));
    }

    // Balance row 3 with a compact live summary card.
    let sum_card = r(x + cw + gap, y + 2.0 * (ch + gap), cw * 2.0 + gap, ch);
    ctx.grad_fill(sum_card, 16.0, p.surface_container, p.primary_container.with_alpha(0.18), true)?;
    ctx.stroke(sum_card, 16.0, 1.0, p.outline_variant.with_alpha(0.25))?;
    let sb = r(sum_card.x + 18.0, sum_card.y + 20.0, 34.0, 34.0);
    ctx.fill(sb, 10.0, p.primary.with_alpha(0.14))?;
    ctx.icon(sb, "grid_view", 18.0, p.primary)?;
    ctx.text(r(sum_card.x + 62.0, sum_card.y + 20.0, sum_card.w - 78.0, 18.0), "Active Workspace Config", 13.0, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
    let summary = stack_fmt!(
        96,
        "Style: {}  ·  Feel: {}  ·  Max icons: {}  ·  Trail: {}",
        cur_ws.as_str(),
        cfg.bar.ws_anim().as_str(),
        cfg.bar.workspace_max_icons.min(8),
        if cfg.bar.workspace_trail { "on" } else { "off" }
    );
    ctx.text(r(sum_card.x + 62.0, sum_card.y + 40.0, sum_card.w - 78.0, 16.0), summary.as_str(), 11.2, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
    ctx.text(
        r(sum_card.x + 18.0, sum_card.bottom() - 34.0, sum_card.w - 36.0, 18.0),
        "Changes apply live across all connected monitors with zero restart.",
        10.8,
        p.primary.with_alpha(0.88),
        DWRITE_TEXT_ALIGNMENT_LEADING,
        FontEngine::weight_medium(),
    )?;

    y += 3.0 * ch + 2.0 * gap + 18.0;

    // 2. Animation Feel 3-way segmented control with live animated preview pill + easing sparklines.
    let anim_card = r(x, y, w, 118.0);
    ctx.card(anim_card, 18.0)?;
    let ay = ctx.card_header(x + 18.0, y + 16.0, w - 230.0, "auto_awesome", "Animation Feel", Some("Motion curve used when switching between workspaces"))?;

    // Live Workspace Trail preview pill in the top-right of the Animation Feel card.
    let track_w = WS_PREVIEW_START_X * 2.0 + 3.0 * WS_PREVIEW_PITCH + WS_PREVIEW_SLOT_W;
    let demo_pill = r(x + w - 18.0 - track_w - 16.0, y + 14.0, track_w + 16.0, 32.0);
    ctx.fill(demo_pill, 16.0, mix(p.surface, p.surface_container_low, 0.35))?;
    ctx.stroke(demo_pill, 16.0, 0.9, p.on_surface.with_alpha(0.11))?;
    let tx0 = demo_pill.x + 8.0;
    let ty_mid = demo_pill.y + demo_pill.h * 0.5;
    for slot_i in 0..4 {
        let sx = tx0 + WS_PREVIEW_START_X + slot_i as f32 * WS_PREVIEW_PITCH + WS_PREVIEW_SLOT_W * 0.5;
        ctx.circle(sx, ty_mid, 3.0, p.on_surface_variant.with_alpha(0.36))?;
    }
    let a = ws_preview.start.value.clamp(0.0, track_w - 6.0);
    let b = ws_preview.end.value.clamp(a + 6.0, track_w);
    let active_w = (b - a).max(10.0);
    let active_h = 10.0;
    let glow_pill = r(tx0 + a - 3.0, ty_mid - active_h * 0.5 - 3.0, active_w + 6.0, active_h + 6.0);
    ctx.fill(glow_pill, (active_h + 6.0) * 0.5, p.primary.with_alpha(0.22))?;
    ctx.fill(r(tx0 + a, ty_mid - active_h * 0.5, active_w, active_h), active_h * 0.5, p.primary)?;

    let live_lbl = r(demo_pill.x - 48.0, demo_pill.y, 42.0, demo_pill.h);
    ctx.circle(live_lbl.x + 4.0, ty_mid, 2.5, p.primary)?;
    ctx.rubik(r(live_lbl.x + 11.0, live_lbl.y, 32.0, live_lbl.h), "LIVE", 8.6, p.primary.with_alpha(0.88), DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;

    let seg_gap = 10.0;
    let sw = (w - 36.0 - seg_gap * 2.0) / 3.0;
    let cur_anim = cfg.bar.ws_anim();
    for (i, meta) in WS_ANIMS.iter().enumerate() {
        let btn = r(x + 18.0 + i as f32 * (sw + seg_gap), ay + 6.0, sw, 42.0);
        let selected = cur_anim == meta.val;
        let hot = ctx.hit_visible(btn) && ctx.is_hot(hits.len());
        ctx.selectable_tile(btn, 12.0, selected, hot, 1.0, 1.4)?;
        draw_easing_sparkline(ctx, r(btn.x + 12.0, btn.y + 11.0, 32.0, 20.0), meta.val, if selected { p.primary } else { p.on_surface_variant })?;
        ctx.text(r(btn.x + 54.0, btn.y + 6.0, btn.w - 64.0, 16.0), meta.label, 12.4, if selected { p.on_primary_container } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(btn.x + 54.0, btn.y + 21.0, btn.w - 64.0, 14.0), meta.desc, 10.2, if selected { p.on_primary_container.with_alpha(0.78) } else { p.on_surface_variant }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, btn, PanelClickAction::Setting(Setting::WorkspaceAnim(meta.val.as_str())));
    }
    y += anim_card.h + 14.0;

    // 3. Max App Icons slider + Workspace Trail switch.
    let trail_card = r(x, y, w, 128.0);
    ctx.card(trail_card, 18.0)?;
    ctx.slider_row(x + 18.0, y + 18.0, w - 36.0, "Max app icons per workspace", Slider::WorkspaceMaxIcons, cfg, hits)?;
    ctx.line(x + 18.0, y + 66.0, w - 36.0, p.outline_variant.with_alpha(0.24))?;
    ctx.toggle_row(
        r(x + 18.0, y + 74.0, w - 36.0, 44.0),
        "Workspace trail",
        Some("Elastic pill stretches between workspaces as you switch"),
        cfg.bar.workspace_trail,
        PanelClickAction::Setting(Setting::WorkspaceTrail(!cfg.bar.workspace_trail)),
        hits,
    )?;

    Ok(())
}

fn draw_mini_ws_preview(ctx: &HubCtx<'_>, stage: RectF, style: WorkspaceStyle) -> Result<()> {
    let p = ctx.p;
    let cx = stage.x + stage.w * 0.5;
    let cy = stage.y + stage.h * 0.5;
    // Outer miniature bar pill inside stage.
    let pill = r(cx - 56.0, cy - 13.0, 112.0, 26.0);
    ctx.fill(pill, 13.0, p.surface_container_high)?;
    ctx.stroke(pill, 13.0, 0.8, p.outline_variant.with_alpha(0.26))?;

    match style {
        WorkspaceStyle::Apps => {
            // Active primary pill with multi-app icons + inactive icon/dots (matches workspaces.rs).
            ctx.icon(r(cx - 46.0, cy - 6.0, 12.0, 12.0), "terminal", 10.5, p.on_surface_variant.with_alpha(0.75))?;
            let active_pill = r(cx - 28.0, cy - 9.0, 48.0, 18.0);
            ctx.fill(active_pill, 9.0, p.primary)?;
            for (dx, glyph) in [(-16.0, "code"), (-4.0, "language"), (8.0, "terminal")] {
                ctx.icon(r(cx + dx - 5.5, cy - 5.5, 11.0, 11.0), glyph, 10.5, p.on_primary)?;
            }
            ctx.circle(cx + 30.0, cy, 2.8, p.on_surface_variant.with_alpha(0.55))?;
            ctx.circle(cx + 41.0, cy, 2.2, p.outline.with_alpha(0.42))?;
        }
        WorkspaceStyle::Single => {
            // Active primary circle with 1 icon + inactive dots (matches workspaces.rs).
            ctx.circle(cx - 28.0, cy, 3.0, p.on_surface_variant.with_alpha(0.58))?;
            ctx.circle(cx - 7.0, cy, 9.0, p.primary)?;
            ctx.icon(r(cx - 13.0, cy - 6.0, 12.0, 12.0), "code", 11.0, p.on_primary)?;
            ctx.circle(cx + 15.0, cy, 2.8, p.on_surface_variant.with_alpha(0.48))?;
            ctx.circle(cx + 29.0, cy, 2.2, p.outline.with_alpha(0.4))?;
        }
        WorkspaceStyle::Dots => {
            // •  ━━  •  • (elongated glowing primary pill on active, clean dots on inactive).
            ctx.circle(cx - 30.0, cy, 3.2, p.on_surface_variant.with_alpha(0.48))?;
            let glow = r(cx - 21.0, cy - 6.5, 30.0, 13.0);
            ctx.fill(glow, 6.5, p.primary.with_alpha(0.24))?;
            ctx.fill(r(cx - 18.0, cy - 4.0, 24.0, 8.0), 4.0, p.primary)?;
            ctx.circle(cx + 16.0, cy, 3.2, p.on_surface_variant.with_alpha(0.48))?;
            ctx.circle(cx + 29.0, cy, 2.8, p.outline.with_alpha(0.38))?;
        }
        WorkspaceStyle::Numbers => {
            for (i, (dx, txt)) in [(-32.0, "1"), (-11.0, "2"), (11.0, "3"), (32.0, "4")].into_iter().enumerate() {
                let b = r(cx + dx - 9.0, cy - 9.0, 18.0, 18.0);
                if i == 1 {
                    ctx.fill(b, 6.0, p.primary)?;
                }
                ctx.rubik(
                    b,
                    txt,
                    11.0,
                    if i == 1 { p.on_primary } else { p.on_surface_variant },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    if i == 1 { FontEngine::weight_bold() } else { FontEngine::weight_medium() },
                )?;
            }
        }
        WorkspaceStyle::Letters => {
            for (i, (dx, txt)) in [(-32.0, "A"), (-11.0, "B"), (11.0, "C"), (32.0, "D")].into_iter().enumerate() {
                let b = r(cx + dx - 9.0, cy - 9.0, 18.0, 18.0);
                if i == 1 {
                    ctx.fill(b, 6.0, p.primary)?;
                }
                ctx.rubik(
                    b,
                    txt,
                    10.5,
                    if i == 1 { p.on_primary } else { p.on_surface_variant },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    if i == 1 { FontEngine::weight_bold() } else { FontEngine::weight_medium() },
                )?;
            }
        }
        WorkspaceStyle::Pacman => {
            // •  ᗧ  •  • (primary-colored Pac-Man chomping among dots, no background circle).
            ctx.circle(cx - 34.0, cy, 2.3, p.outline.with_alpha(0.46))?;
            draw_pacman_glyph(ctx, cx - 12.0, cy, 8.2, p.primary)?;
            ctx.circle(cx + 8.0, cy, 2.5, p.on_surface_variant.with_alpha(0.75))?;
            ctx.circle(cx + 22.0, cy, 2.5, p.on_surface_variant.with_alpha(0.58))?;
            ctx.circle(cx + 36.0, cy, 2.3, p.outline.with_alpha(0.42))?;
        }
        WorkspaceStyle::Lines => {
            // —  ━━━  —  — (elongated glowing primary dash on active, thin dashes on inactive).
            ctx.fill(r(cx - 42.0, cy - 1.5, 12.0, 3.0), 1.5, p.on_surface_variant.with_alpha(0.42))?;
            ctx.fill(r(cx - 27.0, cy - 4.8, 36.0, 9.6), 4.8, p.primary.with_alpha(0.24))?;
            ctx.fill(r(cx - 24.0, cy - 2.3, 30.0, 4.6), 2.3, p.primary)?;
            ctx.fill(r(cx + 12.0, cy - 1.5, 12.0, 3.0), 1.5, p.on_surface_variant.with_alpha(0.42))?;
            ctx.fill(r(cx + 30.0, cy - 1.5, 12.0, 3.0), 1.5, p.outline.with_alpha(0.32))?;
        }
    }
    Ok(())
}

fn draw_pacman_glyph(ctx: &HubCtx<'_>, cx: f32, cy: f32, rad: f32, body: Rgba) -> Result<()> {
    // True 300° arc wedge (matches workspaces.rs) with no backdrop cutout color dependency.
    let s = ctx.scale;
    let cx_px = cx * s;
    let cy_px = cy * s;
    let r_px = rad * s;
    let half_mouth = std::f32::consts::FRAC_PI_6;
    let p_start = Vector2::new(cx_px + r_px * half_mouth.cos(), cy_px + r_px * half_mouth.sin());
    let p_end = Vector2::new(cx_px + r_px * (-half_mouth).cos(), cy_px + r_px * (-half_mouth).sin());
    let factory = unsafe { ctx.dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    unsafe {
        sink.BeginFigure(Vector2::new(cx_px, cy_px), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p_start);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p_end,
            size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F { width: r_px, height: r_px },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_LARGE,
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        let br = brush(ctx.dc, body)?;
        ctx.dc.FillGeometry(&path, &br, None);
    }
    Ok(())
}

fn draw_easing_sparkline(ctx: &HubCtx<'_>, b: RectF, style: WorkspaceAnimStyle, color: Rgba) -> Result<()> {
    let s = ctx.scale;
    let factory = unsafe { ctx.dc.GetFactory()? };
    let path = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let steps = 14;
    unsafe {
        sink.BeginFigure(Vector2::new(b.x * s, b.bottom() * s), D2D1_FIGURE_BEGIN_HOLLOW);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let eased = match style {
                WorkspaceAnimStyle::Smooth => t * t * (3.0 - 2.0 * t),
                WorkspaceAnimStyle::Bouncy => {
                    // Damped overshoot spring curve so Bouncy visibly peaks past target then settles.
                    let y = 1.0 - (-5.2 * t).exp() * (t * 8.5).cos();
                    y.clamp(0.0, 1.28)
                }
                WorkspaceAnimStyle::Snappy => 1.0 - (1.0 - t).powi(4),
            };
            let px = (b.x + b.w * t) * s;
            let py = (b.bottom() - b.h * 0.68 * eased) * s;
            sink.AddLine(Vector2::new(px, py));
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        let br = brush(ctx.dc, color)?;
        ctx.dc.DrawGeometry(&path, &br, 1.6 * s, ctx.cache.round_stroke(ctx.dc).ok());
    }
    Ok(())
}

// ============================================================================
// Page 2: Audio Visualizer (Live Preview + 8 Styles + 6 Color Modes + Tuning)
// ============================================================================

fn draw_page_visualizer(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    snap: &RenderSnapshot<'_>,
    live_state: &bar_visualizer::VizAnimState,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.p;
    let cfg = snap.config;
    let cur_style = cfg.bar.viz_style_kind();
    let cur_color = cfg.bar.viz_color_kind();
    let cur_react = cfg.bar.viz_reactivity_kind();
    let live_audio = snap.spectrum.iter().any(|&v| v.is_finite() && v > 0.04);

    // 1. Live Bar Preview Hero Card (only animates while user is viewing this page!).
    let hero = r(x, y, w, 96.0);
    ctx.grad_fill(hero, 18.0, p.surface_container, mix(p.surface_container, p.primary_container, 0.28), true)?;
    ctx.stroke(hero, 18.0, 1.0, p.primary.with_alpha(0.32))?;

    let left_w = (w - 360.0).max(200.0);
    ctx.text(
        r(x + 18.0, y + 22.0, left_w - 108.0, 20.0),
        "Live Bar Preview",
        14.5,
        p.on_surface,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        FontEngine::weight_semibold(),
    )?;

    // Status pill ("LIVE AUDIO" vs "DEMO WAVE")
    let badge_w = 88.0;
    let badge = r(x + 18.0 + left_w - badge_w - 6.0, y + 23.0, badge_w, 19.0);
    let live_green = Rgba::from_rgb(0x4a, 0xde, 0x80);
    let badge_col = if live_audio { live_green } else { p.primary };
    ctx.fill(badge, 9.5, badge_col.with_alpha(0.16))?;
    ctx.stroke(badge, 9.5, 0.9, badge_col.with_alpha(0.40))?;
    ctx.circle(badge.x + 10.0, badge.y + badge.h * 0.5, 3.0, badge_col)?;
    ctx.rubik(
        r(badge.x + 17.0, badge.y, badge.w - 20.0, badge.h),
        if live_audio { "LIVE AUDIO" } else { "DEMO WAVE" },
        8.6,
        badge_col,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        FontEngine::weight_semibold(),
    )?;

    let summary = stack_fmt!(
        96,
        "{} · {} · {} bars · {}",
        VIZ_STYLES.iter().find(|s| s.val == cur_style).map_or("Cava", |s| s.label),
        VIZ_COLORS.iter().find(|c| c.val == cur_color).map_or("Theme", |c| c.label),
        cfg.bar.viz_bars,
        VIZ_REACTIVITIES.iter().find(|rm| rm.val == cur_react).map_or("Balanced", |rm| rm.label),
    );
    ctx.text(r(x + 18.0, y + 50.0, left_w, 16.0), summary.as_str(), 11.6, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;

    let stage = r(hero.right() - 336.0, y + 12.0, 318.0, 72.0);
    ctx.fill(stage, 16.0, mix(p.surface, p.surface_container_low, 0.35))?;
    ctx.stroke(stage, 16.0, 1.0, p.on_surface.with_alpha(0.11))?;
    let bar_pill_w = (cfg.bar.viz_width_dp * 1.65 + 48.0).clamp(132.0, stage.w - 28.0);
    let bar_pill_h = 42.0;
    let bar_pill = r(stage.x + (stage.w - bar_pill_w) * 0.5, stage.y + (stage.h - bar_pill_h) * 0.5, bar_pill_w, bar_pill_h);
    ctx.fill(bar_pill, bar_pill_h * 0.5, p.surface_container_highest.with_alpha(0.95))?;
    ctx.stroke(bar_pill, bar_pill_h * 0.5, 1.0, p.on_surface.with_alpha(0.14))?;
    let viz_slot = r(bar_pill.x + 16.0, bar_pill.y + 5.0, (bar_pill.w - 32.0).max(40.0), bar_pill_h - 10.0);
    bar_visualizer::draw_bar_visualizer(ctx.dc, ctx.cache, ctx.px(viz_slot), ctx.scale, true, cur_style, cur_color, cfg.bar.viz_bars, cfg.bar.viz_peak_hold, cfg.bar.viz_glow, live_state, p)?;
    y += hero.h + 16.0;

    // 2. Visualizer Style Grid (8 real 1-to-1 preview cards in 4 cols x 2 rows).
    y = ctx.section_heading(x, y, w, "Visualizer Style", "8 native 60 FPS styles rendered live inside your bar's Media slot")?;
    let (gap, ch) = (12.0, 104.0);
    let cw = (w - gap * 3.0) / 4.0;
    let card_snap = bar_visualizer::preview_snapshot_state(cfg.bar.viz_bars, 1.15, live_state.album_accent);
    for (i, meta) in VIZ_STYLES.iter().enumerate() {
        let card = r(x + (i % 4) as f32 * (cw + gap), y + (i / 4) as f32 * (ch + gap), cw, ch);
        let selected = cur_style == meta.val;
        ctx.selectable_card(card, 15.0, selected, ctx.hit_visible(card) && ctx.is_hot(hits.len()), 0.34, 1.8)?;
        let prev = r(card.x + 10.0, card.y + 10.0, card.w - 20.0, 44.0);
        ctx.fill(prev, 11.0, mix(p.surface, p.surface_container_low, 0.45))?;
        ctx.stroke(prev, 11.0, 0.8, p.on_surface.with_alpha(0.08))?;
        bar_visualizer::draw_bar_visualizer(ctx.dc, ctx.cache, ctx.px(r(prev.x + 8.0, prev.y + 4.0, prev.w - 16.0, prev.h - 8.0)), ctx.scale, true, meta.val, cur_color, cfg.bar.viz_bars.min(14), cfg.bar.viz_peak_hold, cfg.bar.viz_glow, &card_snap, p)?;
        if selected { ctx.check_badge(prev.right() - 10.0, prev.y + 10.0, 8.5)?; }
        ctx.text(r(card.x + 12.0, card.y + 60.0, card.w - 24.0, 17.0), meta.label, 12.4, if selected { p.on_primary_container } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(card.x + 12.0, card.y + 78.0, card.w - 24.0, 14.0), meta.desc, 10.2, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, card, PanelClickAction::Setting(Setting::VizStyle(meta.val.as_str())));
    }
    y += 2.0 * ch + gap + 16.0;

    // 3. Color Mode Card (6 rich visual gradient swatches).
    let color_card = r(x, y, w, 120.0);
    ctx.card(color_card, 18.0)?;
    let cy = ctx.card_header(x + 18.0, y + 14.0, w - 36.0, "palette", "Color Mode", Some("Choose how bars and waves are tinted"))?;
    let (cg, sw_h) = (8.0, 52.0);
    let sw_w = (w - 36.0 - cg * 5.0) / 6.0;
    for (i, cm) in VIZ_COLORS.iter().enumerate() {
        let tile = r(x + 18.0 + i as f32 * (sw_w + cg), cy + 2.0, sw_w, sw_h);
        let selected = cur_color == cm.val;
        ctx.selectable_tile(tile, 12.0, selected, ctx.hit_visible(tile) && ctx.is_hot(hits.len()), 0.65, 1.6)?;
        let bw = ((tile.w - 22.0).max(24.0) - 12.0) / 5.0;
        let bx0 = tile.x + (tile.w - (bw * 5.0 + 12.0)) * 0.5;
        for (bi, &bh) in [0.48, 0.85, 1.0, 0.72, 0.55].iter().enumerate() {
            let h_px = 16.0 * bh;
            ctx.fill(r(bx0 + bi as f32 * (bw + 3.0), tile.y + 24.0 - h_px, bw, h_px), bw * 0.45, bar_visualizer::viz_color_at(cm.val, bi as f32 / 4.0, bh, p, live_state.album_accent))?;
        }
        ctx.text(r(tile.x + 4.0, tile.y + 29.0, tile.w - 8.0, 16.0), cm.label, 10.8, if selected { p.on_primary_container } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_CENTER, if selected { FontEngine::weight_semibold() } else { FontEngine::weight_medium() })?;
        ctx.push_hit(hits, tile, PanelClickAction::Setting(Setting::VizColor(cm.val.as_str())));
    }
    y += color_card.h + 14.0;

    // 4. Reactivity Feel Card (Calm / Balanced / Punchy).
    let react_card = r(x, y, w, 112.0);
    ctx.card(react_card, 18.0)?;
    let ry = ctx.card_header(x + 18.0, y + 14.0, w - 36.0, "waves", "Reactivity Feel", Some("Tune attack speed, falloff, and beat punch"))?;
    let rg = 10.0;
    let rw = (w - 36.0 - rg * 2.0) / 3.0;
    for (i, rm) in VIZ_REACTIVITIES.iter().enumerate() {
        let tile = r(x + 18.0 + i as f32 * (rw + rg), ry + 2.0, rw, 44.0);
        let selected = cur_react == rm.val;
        ctx.selectable_tile(tile, 12.0, selected, ctx.hit_visible(tile) && ctx.is_hot(hits.len()), 1.0, 1.5)?;
        ctx.text(r(tile.x + 12.0, tile.y + 5.0, tile.w - 24.0, 17.0), rm.label, 12.2, if selected { p.on_primary_container } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(tile.x + 12.0, tile.y + 22.0, tile.w - 24.0, 15.0), rm.desc, 10.4, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, tile, PanelClickAction::Setting(Setting::VizReactivity(rm.val.as_str())));
    }
    y += react_card.h + 14.0;

    // 5. Tuning & Effects Card (3 sliders + 2 switches).
    let tune_card = r(x, y, w, 260.0);
    ctx.card(tune_card, 18.0)?;
    let mut ty = ctx.card_header(x + 18.0, y + 14.0, w - 36.0, "tune", "Tuning & Effects", Some("Size, bar density, gain, peak caps, and glow"))?;
    let col_gap = 20.0;
    let col_w = (w - 36.0 - col_gap) * 0.5;
    ctx.slider_row(x + 18.0, ty + 2.0, col_w, "Slot width", Slider::VizWidth, cfg, hits)?;
    ctx.slider_row(x + 18.0 + col_w + col_gap, ty + 2.0, col_w, "Bar density", Slider::VizBars, cfg, hits)?;
    ty += 52.0;
    ctx.slider_row(x + 18.0, ty, w - 36.0, "Sensitivity", Slider::VizSensitivity, cfg, hits)?;
    ty += 52.0;
    ctx.line(x + 18.0, ty, w - 36.0, p.outline_variant.with_alpha(0.22))?;
    ty += 6.0;
    ctx.toggle_row(
        r(x + 18.0, ty, w - 36.0, 44.0),
        "Floating peak caps",
        Some("Gravity-falling peak markers on Cava, Mirror, and LED styles"),
        cfg.bar.viz_peak_hold,
        PanelClickAction::Setting(Setting::VizPeakHold(!cfg.bar.viz_peak_hold)),
        hits,
    )?;
    ty += 46.0;
    ctx.toggle_row(
        r(x + 18.0, ty, w - 36.0, 44.0),
        "Ambient glow halo",
        Some("Soft luminous aura on waveforms, ribbons, matrix crests, and bass pulse"),
        cfg.bar.viz_glow,
        PanelClickAction::Setting(Setting::VizGlow(!cfg.bar.viz_glow)),
        hits,
    )?;

    Ok(())
}

// ============================================================================
// Page 3: Modules & Bar
// ============================================================================

const LOGO_CARD_H: f32 = 366.0;

fn draw_page_modules(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    cfg: &ShellConfig,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.p;

    // 1. All 14 bar modules toggle chip grid (3 cols x 5 rows).
    let mod_card = r(x, y, w, 275.0);
    ctx.card(mod_card, 18.0)?;
    let my = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "grid_view", "Bar Modules", Some("Toggle which modules appear on your primary monitor"))?;
    let chip_gap = 8.0;
    let chip_w = (w - 36.0 - chip_gap * 2.0) / 3.0;
    let chip_h = 33.0;
    for (i, m) in ALL_MODULES.iter().enumerate() {
        let chip = r(x + 18.0 + (i % 3) as f32 * (chip_w + chip_gap), my + 4.0 + (i / 3) as f32 * (chip_h + chip_gap), chip_w, chip_h);
        let on = cfg.bar.modules.iter().any(|it| it == m.val);
        ctx.selectable_tile(chip, 10.0, on, ctx.hit_visible(chip) && ctx.is_hot(hits.len()), 1.0, 1.2)?;
        let ink = if on { p.on_primary_container } else { p.on_surface_variant };
        ctx.icon(r(chip.x + 10.0, chip.y, 18.0, chip.h), m.desc, 15.5, if on { p.primary } else { ink })?;
        ctx.text(r(chip.x + 33.0, chip.y, chip.w - 60.0, chip.h), m.label, 11.8, ink, DWRITE_TEXT_ALIGNMENT_LEADING, if on { FontEngine::weight_semibold() } else { FontEngine::weight_medium() })?;
        if on { ctx.icon(r(chip.right() - 24.0, chip.y, 16.0, chip.h), "check", 13.5, p.primary)?; }
        ctx.push_hit(hits, chip, PanelClickAction::Setting(Setting::Module(m.val, !on)));
    }
    y += mod_card.h + 14.0;

    // 2. Logo Style (3 rows of 5 mini cards) + Logo Color (7 swatches).
    let logo_card = r(x, y, w, LOGO_CARD_H);
    ctx.card(logo_card, 18.0)?;
    let ly = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "auto_awesome", "Logo Style & Color", Some("Customize the leading brand mark on your bar"))?;
    let lg_gap = 10.0;
    let lg_w = (w - 36.0 - lg_gap * 4.0) / 5.0;
    let lg_h = 66.0;
    let cur_logo = cfg.bar.logo_kind();
    for (i, meta) in LOGO_STYLES.iter().enumerate() {
        let tile = r(x + 18.0 + (i % 5) as f32 * (lg_w + lg_gap), ly + 2.0 + (i / 5) as f32 * (lg_h + lg_gap), lg_w, lg_h);
        let selected = cur_logo == meta.val;
        ctx.selectable_tile(tile, 13.0, selected, ctx.hit_visible(tile) && ctx.is_hot(hits.len()), 0.65, 1.6)?;
        let icon_box = r(tile.x + (tile.w - 30.0) * 0.5, tile.y + 8.0, 30.0, 30.0);
        let _ = bar_marks::draw_bar_logo(ctx.dc, ctx.cache, ctx.fonts, ctx.px(icon_box), ctx.scale, false, meta.val, &cfg.bar.logo_color, p);
        ctx.text(r(tile.x + 4.0, tile.y + 42.0, tile.w - 8.0, 16.0), meta.label, 11.2, if selected { p.on_primary_container } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_CENTER, if selected { FontEngine::weight_semibold() } else { FontEngine::weight_medium() })?;
        ctx.push_hit(hits, tile, PanelClickAction::Setting(Setting::LogoStyle(meta.val.as_str())));
    }

    let swatch_row_y = ly + 3.0 * lg_h + 2.0 * lg_gap + 18.0;
    ctx.text(r(x + 18.0, swatch_row_y, 100.0, 44.0), "Logo color", 12.2, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    let sw_start_x = x + 114.0;
    let sw_step = ((w - 132.0) / 7.0).clamp(36.0, 68.0);
    for (i, sc) in LOGO_COLORS.iter().enumerate() {
        let (id, swatch) = sc.val;
        let cx = sw_start_x + i as f32 * sw_step + sw_step * 0.5;
        let cy = swatch_row_y + 15.0;
        let selected = cfg.bar.logo_color.eq_ignore_ascii_case(id);
        let hit = r(cx - 24.0, swatch_row_y - 2.0, 48.0, 50.0);
        let hot = ctx.hit_visible(hit) && ctx.is_hot(hits.len());
        let color = if id == "theme" { p.primary } else { swatch };
        if selected { ctx.circle_stroke(cx, cy, 14.8, 1.8, p.primary)?; }
        else if hot { ctx.circle_stroke(cx, cy, 14.2, 1.2, p.on_surface.with_alpha(0.35))?; }
        ctx.circle(cx, cy, 10.2, color)?;
        ctx.circle_stroke(cx, cy, 10.2, 0.8, p.on_surface.with_alpha(0.22))?;
        ctx.text(r(cx - 26.0, swatch_row_y + 32.0, 52.0, 14.0), sc.label, 9.8, if selected { p.primary } else { p.on_surface_variant }, DWRITE_TEXT_ALIGNMENT_CENTER, if selected { FontEngine::weight_semibold() } else { FontEngine::weight_normal() })?;
        ctx.push_hit(hits, hit, PanelClickAction::Setting(Setting::LogoColor(id)));
    }
    y += logo_card.h + 14.0;

    // 3. Clock & Status toggles card.
    let cs_card = r(x, y, w, 397.0);
    ctx.card(cs_card, 18.0)?;
    let cy = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "schedule", "Clock & Status", Some("Time formatting, date display, and status indicators"))?;
    let compact_status = cfg.bar.compact_modules.iter().any(|m| m == "status_icons");
    let rows: [(&str, &str, bool, PanelClickAction); 8] = [
        ("Lavender time pill", "Wrap the clock time in a primary accent pill", cfg.bar.clock_pill, PanelClickAction::Setting(Setting::ClockPill(!cfg.bar.clock_pill))),
        ("Show date", "Display compact date beside or above the time", cfg.bar.show_date, PanelClickAction::Setting(Setting::ShowDate(!cfg.bar.show_date))),
        ("24-hour clock", "Use 00:00–23:59 instead of AM/PM", cfg.bar.clock_24h, PanelClickAction::Setting(Setting::Clock24h(!cfg.bar.clock_24h))),
        ("Show seconds", "Include ticking seconds on the clock", cfg.bar.clock_show_seconds, PanelClickAction::Setting(Setting::ClockSeconds(!cfg.bar.clock_show_seconds))),
        ("Battery %", "Show numeric battery percentage next to the icon", cfg.bar.show_battery_pct, PanelClickAction::Setting(Setting::ShowBatteryPct(!cfg.bar.show_battery_pct))),
        ("Signal bars", "Render Wi-Fi as 4 ascending strength bars", cfg.bar.show_signal_bars, PanelClickAction::Setting(Setting::ShowSignalBars(!cfg.bar.show_signal_bars))),
        ("Keyboard layout", "Show input language badge in status icons", cfg.bar.show_keyboard_layout, PanelClickAction::Setting(Setting::ShowKeyboardLayout(!cfg.bar.show_keyboard_layout))),
        ("2nd screen status", "Show status icons on compact portrait monitors", compact_status, PanelClickAction::Setting(Setting::CompactStatus(!compact_status))),
    ];
    ctx.toggle_list(x + 18.0, cy, w - 36.0, 41.0, &rows, hits)?;
    Ok(())
}

// ============================================================================
// Taskbar page
// ============================================================================

const TASK_BUTTONS_H: f32 = 420.0;
const TASK_BAR_H: f32 = 252.0;
const TASK_LOOK_H: f32 = 332.0;
const TASK_CLICKS_H: f32 = 452.0;

fn order_card_height(cfg: &ShellConfig) -> f32 {
    112.0 + cfg.bar.modules.len().div_ceil(ORDER_COLS).max(1) as f32 * 42.0
}

impl HubCtx<'_> {
    /// A labelled row with a segmented picker on the right.
    #[allow(clippy::too_many_arguments)]
    fn segmented_row(
        &self, row: RectF, label: &str, sub: &str, seg_w: f32, options: &[(&str, bool, Setting)], hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let p = self.p;
        let text_w = (row.w - seg_w - 14.0).max(40.0);
        let top = row.y + (row.h - 33.0) * 0.5;
        self.text(r(row.x, top, text_w, 17.0), label, 12.6, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
        self.text(r(row.x, top + 17.0, text_w, 15.0), sub, 11.0, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        let seg = r(row.right() - seg_w, row.y + (row.h - 34.0) * 0.5, seg_w, 34.0);
        self.fill(seg, 11.0, p.surface_container_low)?;
        self.stroke(seg, 11.0, 1.0, p.outline_variant.with_alpha(0.25))?;
        let item_w = (seg.w - 6.0) / options.len().max(1) as f32;
        for (i, &(name, selected, setting)) in options.iter().enumerate() {
            let pill = r(seg.x + 3.0 + i as f32 * item_w, seg.y + 3.0, item_w, seg.h - 6.0);
            if selected {
                self.fill(pill, 8.5, p.primary_container)?;
            } else if self.hit_visible(pill) && self.is_hot(hits.len()) {
                self.fill(pill, 8.5, p.on_surface.with_alpha(0.06))?;
            }
            let (ink, weight) = if selected {
                (p.on_primary_container, FontEngine::weight_semibold())
            } else {
                (p.on_surface_variant, FontEngine::weight_medium())
            };
            self.text(pill, name, 11.4, ink, DWRITE_TEXT_ALIGNMENT_CENTER, weight)?;
            self.push_hit(hits, pill, PanelClickAction::Setting(setting));
        }
        Ok(())
    }
}

fn draw_page_taskbar(
    ctx: &HubCtx<'_>, x: f32, mut y: f32, w: f32, cfg: &ShellConfig, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    use caelestia_core::config::{ClockAction, LogoAction, MiddleClick, PanelPlace, ProfileStyle, TaskIndicator, WindowsKey};
    let t = &cfg.taskbar;
    let (ix, iw) = (x + 18.0, w - 36.0);

    // 1. What the buttons show.
    let card = r(x, y, w, TASK_BUTTONS_H);
    ctx.card(card, 18.0)?;
    let cy = ctx.card_header(ix, y + 16.0, iw, "apps", "App Buttons", Some("Pinned and running apps on the bar. Right-click one to pin or close it"))?;
    let shown = cfg.bar.modules.iter().any(|m| m == "tasks");
    let set = PanelClickAction::Setting;
    let compact = cfg.bar.compact_modules.iter().any(|m| m == "tasks");
    let rows: [(&str, &str, bool, PanelClickAction); 7] = [
        ("Show app buttons", "Works with or without a tiling window manager", shown, set(Setting::Module("tasks", !shown))),
        ("Also on compact bars", "Second screens that use the short layout", compact, set(Setting::CompactTasks(!compact))),
        ("Group windows by app", "One button per app instead of one per window", t.group, set(Setting::TaskGroup(!t.group))),
        ("Show titles", "Window titles beside icons, on top and bottom bars", t.show_labels, set(Setting::TaskLabels(!t.show_labels))),
        ("Only this monitor's windows", "Each bar lists the windows on its own screen", t.this_monitor_only, set(Setting::TaskThisMonitor(!t.this_monitor_only))),
        ("Badges and attention", "Unread counts from notifications, and a hop when an app calls", t.show_badges, set(Setting::TaskBadges(!t.show_badges))),
        ("Preview on hover", "Window list and live thumbnail under the pointer", t.hover_preview, set(Setting::TaskHoverPreview(!t.hover_preview))),
    ];
    let end = ctx.toggle_list(ix, cy, iw, 43.0, &rows, hits)?;
    let place = caelestia_core::settings::tasks_centered(&cfg.bar.modules);
    let start = if cfg.bar.bar_position().is_horizontal() { "Left" } else { "Top" };
    let places = [
        (start, place == Some(false), Setting::TasksCentered(false)),
        ("Center", place == Some(true), Setting::TasksCentered(true)),
    ];
    ctx.segmented_row(r(ix, end + 2.0, iw, 44.0), "Icon position", "Where app icons sit. Island bars always center them", 300.0, &places, hits)?;
    y += card.h + 14.0;

    // The bar itself.
    let card = r(x, y, w, TASK_BAR_H);
    ctx.card(card, 18.0)?;
    let cy = ctx.card_header(ix, y + 16.0, iw, "dock_to_left", "Bar & Popups", Some("Not for the classic frame on the left, which has its own motion"))?;
    let rows: [(&str, &str, bool, PanelClickAction); 2] = [
        ("Popups grow out of the bar", "One piece with Edge and Frame bars, instead of floating", cfg.bar.connected_popups, set(Setting::ConnectedPopups(!cfg.bar.connected_popups))),
        ("Hide the bar automatically", "Touch the screen edge to bring it back", cfg.bar.auto_hide, set(Setting::AutoHide(!cfg.bar.auto_hide))),
    ];
    let end = ctx.toggle_list(ix, cy, iw, 43.0, &rows, hits)?;
    let horizontal = cfg.bar.bar_position().is_horizontal();
    let choices = |now: PanelPlace, along_top: bool, set: fn(&'static str) -> Setting| {
        let (first, last) = if along_top { ("Left", "Right") } else { ("Top", "Bottom") };
        [("At button", PanelPlace::Button), (first, PanelPlace::Left), ("Center", PanelPlace::Center), (last, PanelPlace::Right)]
            .map(|(name, place)| (name, now == place, set(place.as_str())))
    };
    // The dashboard always opens along the top or bottom edge.
    ctx.segmented_row(
        r(ix, end + 2.0, iw, 46.0), "Dashboard position", "Calendar, media, performance and weather", 340.0,
        &choices(cfg.bar.dashboard_place(), true, Setting::DashboardPosition), hits,
    )?;
    ctx.segmented_row(
        r(ix, end + 50.0, iw, 46.0), "Popup position", "App windows, sound, network and the rest", 340.0,
        &choices(cfg.bar.popup_place(), horizontal, Setting::PopupPosition), hits,
    )?;
    y += card.h + 14.0;

    // 2. Size and running mark.
    let card = r(x, y, w, TASK_LOOK_H);
    ctx.card(card, 18.0)?;
    let cy = ctx.card_header(ix, y + 16.0, iw, "tune", "Look", Some("Extra buttons move into a \"more\" popup"))?;
    let cw = (iw - 28.0) * 0.5;
    let sliders = [
        ("Icon size", Slider::TaskIconSize), ("Spacing", Slider::TaskSpacing),
        ("Growth under the pointer", Slider::TaskZoom), ("Button rounding", Slider::TaskRounding),
        ("Most buttons on the bar", Slider::TaskMaxItems), ("Title width", Slider::TaskLabelWidth),
    ];
    for (i, (label, slider)) in sliders.into_iter().enumerate() {
        ctx.slider_row(ix + (i % 2) as f32 * (cw + 28.0), cy + 2.0 + (i / 2) as f32 * 54.0, cw, label, slider, cfg, hits)?;
    }
    let mark = t.indicator_kind();
    let marks = [("Dots", TaskIndicator::Dot), ("Line", TaskIndicator::Line), ("Filled", TaskIndicator::Pill), ("None", TaskIndicator::None)]
        .map(|(name, kind)| (name, mark == kind, Setting::TaskIndicator(kind.as_str())));
    ctx.segmented_row(r(ix, cy + 170.0, iw, 44.0), "Running mark", "How open apps stand out", 300.0, &marks, hits)?;
    let colors = [("Theme", "theme"), ("White", "white"), ("Gold", "gold"), ("Ice", "ice"), ("Rose", "rose"), ("Violet", "violet")]
        .map(|(name, id)| (name, t.mark_color.eq_ignore_ascii_case(id), Setting::TaskMarkColor(id)));
    ctx.segmented_row(r(ix, cy + 216.0, iw, 44.0), "Mark color", "For the app in front", 390.0, &colors, hits)?;
    y += card.h + 14.0;

    // 3. Clicks and the Windows taskbar.
    let card = r(x, y, w, TASK_CLICKS_H);
    ctx.card(card, 18.0)?;
    let cy = ctx.card_header(ix, y + 16.0, iw, "desktop_windows", "Clicks & Windows Taskbar", Some("Replace the Windows taskbar, or keep both"))?;
    let middle = t.middle_click_kind();
    let clicks = [("New window", MiddleClick::NewWindow), ("Close", MiddleClick::Close), ("Nothing", MiddleClick::None)]
        .map(|(name, kind)| (name, middle == kind, Setting::TaskMiddleClick(kind.as_str())));
    ctx.segmented_row(r(ix, cy, iw, 46.0), "Middle click", "On an app button", 300.0, &clicks, hits)?;
    let logo = t.logo_action_kind();
    let logos = [("Dashboard", LogoAction::Dashboard), ("Start menu", LogoAction::StartMenu), ("Launcher", LogoAction::Launcher)]
        .map(|(name, kind)| (name, logo == kind, Setting::LogoAction(kind.as_str())));
    ctx.segmented_row(r(ix, cy + 48.0, iw, 46.0), "Logo click", "Right-click always opens Settings", 300.0, &logos, hits)?;
    let key = t.windows_key_kind();
    let keys = [("Dashboard", WindowsKey::Dashboard), ("Start menu", WindowsKey::StartMenu), ("Launcher", WindowsKey::Launcher)]
        .map(|(name, kind)| (name, key == kind, Setting::WindowsKey(kind.as_str())));
    ctx.segmented_row(r(ix, cy + 96.0, iw, 46.0), "Windows key", "Pressed alone. Ctrl+Esc always opens Start", 300.0, &keys, hits)?;
    let clock = cfg.bar.clock_action_kind();
    let clocks = [("Dashboard", ClockAction::Dashboard), ("Calendar", ClockAction::Calendar)]
        .map(|(name, kind)| (name, clock == kind, Setting::ClockAction(kind.as_str())));
    ctx.segmented_row(r(ix, cy + 144.0, iw, 46.0), "Clock click", "Calendar opens as a small popup of its own", 300.0, &clocks, hits)?;
    let fetch = cfg.appearance.profile_kind();
    let cards = [("Card", ProfileStyle::Card), ("Fetch", ProfileStyle::Fetch)]
        .map(|(name, kind)| (name, fetch == kind, Setting::ProfileStyle(kind.as_str())));
    ctx.segmented_row(r(ix, cy + 192.0, iw, 46.0), "Dashboard profile", "Fetch lists the system like a Linux terminal", 300.0, &cards, hits)?;
    let launcher = cfg.launcher.is_builtin();
    let key = if launcher && !cfg.hotkeys.launcher.is_empty() { format!("Type to find and start apps ({})", cfg.hotkeys.launcher) } else { "Type to find and start apps, like Rofi".into() };
    ctx.toggle_row(r(ix, cy + 242.0, iw, 44.0), "App launcher", Some(&key), launcher, set(Setting::BuiltinLauncher(!launcher)), hits)?;
    ctx.toggle_row(
        r(ix, cy + 290.0, iw, 44.0), "Hide the Windows taskbar", Some("Comes back when the bar is off, exits or crashes"),
        t.hide_windows_taskbar, set(Setting::HideWindowsTaskbar(!t.hide_windows_taskbar)), hits,
    )?;
    let import = r(ix, cy + 342.0, 268.0, 36.0);
    ctx.action_button(import, 12.0, "add", "Import Windows taskbar pins", None, 12.2, false, hits, PanelClickAction::ImportPins)?;
    let pins = match t.pinned.len() {
        0 => "No pinned apps yet".to_string(),
        1 => "1 pinned app".to_string(),
        n => format!("{n} pinned apps"),
    };
    ctx.text(r(import.right() + 14.0, import.y, iw - 282.0, import.h), &pins, 11.6, ctx.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    y += card.h + 14.0;

    draw_order_card(ctx, r(x, y, w, order_card_height(cfg)), cfg, hits)
}

/// Every module in bar order, each with arrows that move it one place.
fn draw_order_card(ctx: &HubCtx<'_>, card: RectF, cfg: &ShellConfig, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.p;
    ctx.card(card, 18.0)?;
    let (ix, iw) = (card.x + 18.0, card.w - 36.0);
    let cy = ctx.card_header(ix, card.y + 16.0, iw, "dock_to_left", "Bar Order", Some("First to last along the bar. Gaps push modules apart"))?;
    let gap = 8.0;
    let chip_w = (iw - gap * (ORDER_COLS - 1) as f32) / ORDER_COLS as f32;
    let count = cfg.bar.modules.len();
    for (i, id) in cfg.bar.modules.iter().enumerate() {
        let chip = r(ix + (i % ORDER_COLS) as f32 * (chip_w + gap), cy + (i / ORDER_COLS) as f32 * 42.0, chip_w, 34.0);
        let spacer = id == "spacer";
        ctx.fill(chip, 10.0, if spacer { p.surface_container_low } else { p.surface_container_high })?;
        ctx.stroke(chip, 10.0, 1.0, p.outline_variant.with_alpha(0.28))?;
        let label = if spacer { "Gap" } else { ALL_MODULES.iter().find(|m| m.val == id).map_or(id.as_str(), |m| m.label) };
        ctx.text(r(chip.x + 28.0, chip.y, chip.w - 56.0, chip.h), label, 11.6, if spacer { p.on_surface_variant } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_medium())?;
        for (enabled, later, glyph, at) in [(i > 0, false, "chevron_left", chip.x), (i + 1 < count, true, "chevron_right", chip.right() - 28.0)] {
            if !enabled { continue; }
            let arrow = r(at, chip.y, 28.0, chip.h);
            let hot = ctx.hit_visible(arrow) && ctx.is_hot(hits.len());
            if hot { ctx.fill(arrow, 10.0, p.primary.with_alpha(0.18))?; }
            ctx.icon(arrow, glyph, 17.0, if hot { p.primary } else { p.on_surface_variant })?;
            ctx.push_hit(hits, arrow, PanelClickAction::Setting(Setting::MoveModule(i, later)));
        }
    }
    let by = card.bottom() - 52.0;
    let add = r(ix, by, 130.0, 36.0);
    ctx.action_button(add, 12.0, "add", "Add gap", None, 12.2, false, hits, PanelClickAction::Setting(Setting::AddSpacer))?;
    if cfg.bar.modules.iter().any(|m| m == "spacer") {
        let remove = r(add.right() + 10.0, by, 160.0, 36.0);
        ctx.action_button(remove, 12.0, "close", "Remove last gap", None, 12.2, false, hits, PanelClickAction::Setting(Setting::RemoveSpacer))?;
    }
    Ok(())
}

// ============================================================================
// Page 3: Theme & Glass
// ============================================================================

fn draw_page_theme(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    cfg: &ShellConfig,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.p;

    // 1. Theme 3 swatch cards + Wallpaper colors toggle.
    let theme_card = r(x, y, w, 202.0);
    ctx.card(theme_card, 18.0)?;
    let ty = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "palette", "Theme", Some("Pick a fixed palette or follow your wallpaper colors"))?;
    let tg = 12.0;
    let tw = (w - 36.0 - tg * 2.0) / 3.0;
    let th = 84.0;
    let wall_on = cfg.appearance.dynamic_wallpaper;
    for (i, choice) in THEMES.iter().enumerate() {
        let tile = r(x + 18.0 + i as f32 * (tw + tg), ty, tw, th);
        let selected = !wall_on && cfg.appearance.theme.eq_ignore_ascii_case(choice.id);
        let hot = ctx.hit_visible(tile) && ctx.is_hot(hits.len());
        ctx.selectable_tile(tile, 14.0, selected, hot, 0.45, 1.7)?;
        // Mini swatch card inside tile.
        let sw = r(tile.x + 12.0, tile.y + 12.0, tile.w - 24.0, 32.0);
        ctx.fill(sw, 9.0, choice.surface)?;
        ctx.fill(r(sw.x + 7.0, sw.y + 7.0, sw.w * 0.44, 18.0), 6.0, choice.card)?;
        ctx.fill(r(sw.x + 12.0, sw.y + 12.0, 26.0, 8.0), 4.0, choice.primary)?;
        ctx.circle(sw.right() - 16.0, sw.y + 16.0, 6.0, choice.primary)?;
        ctx.circle(sw.right() - 32.0, sw.y + 16.0, 5.0, choice.tertiary)?;
        ctx.stroke(sw, 9.0, 0.8, p.outline.with_alpha(0.28))?;
        if selected {
            ctx.check_badge(tile.right() - 14.0, tile.y + 14.0, 7.5)?;
        }
        ctx.text(r(tile.x + 14.0, tile.y + 49.0, tile.w - 28.0, 17.0), choice.label, 12.6, if selected { p.primary } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_semibold())?;
        ctx.text(r(tile.x + 14.0, tile.y + 65.0, tile.w - 28.0, 13.0), choice.sub, 10.2, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
        ctx.push_hit(hits, tile, PanelClickAction::Setting(Setting::Theme(choice.id)));
    }
    ctx.line(x + 18.0, ty + th + 10.0, w - 36.0, p.outline_variant.with_alpha(0.2))?;
    ctx.toggle_row(
        r(x + 18.0, ty + th + 14.0, w - 36.0, 40.0),
        "Wallpaper dynamic colors",
        Some("Extract Material You HCT palette from your desktop wallpaper"),
        wall_on,
        PanelClickAction::Setting(Setting::WallpaperColors(!wall_on)),
        hits,
    )?;
    y += theme_card.h + 14.0;

    // 2. Glass & Opacity card.
    let glass_card = r(x, y, w, 260.0);
    ctx.card(glass_card, 18.0)?;
    let gy = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "auto_awesome", "Glass & Opacity", Some("Tune frosted acrylic blur and translucent surface layers"))?;
    let frosted = cfg.appearance.blur_sigma_dp > 0.0;
    ctx.toggle_row(
        r(x + 18.0, gy, w - 36.0, 42.0),
        "Frosted glass",
        Some("Enable live backdrop blur behind the bar and panels"),
        frosted,
        PanelClickAction::Setting(Setting::Frosted(!frosted)),
        hits,
    )?;
    ctx.line(x + 18.0, gy + 46.0, w - 36.0, p.outline_variant.with_alpha(0.2))?;
    ctx.slider_row(x + 18.0, gy + 54.0, w - 36.0, "Frame opacity", Slider::FrameOpacity, cfg, hits)?;
    ctx.slider_row(x + 18.0, gy + 100.0, w - 36.0, "Card opacity", Slider::CardOpacity, cfg, hits)?;
    ctx.slider_row(x + 18.0, gy + 146.0, w - 36.0, "Blur sigma", Slider::BlurSigma, cfg, hits)?;
    y += glass_card.h + 14.0;

    // 3. Bar & Frame Geometry card (2-column grid of 5 sliders).
    let geo_card = r(x, y, w, 218.0);
    ctx.card(geo_card, 18.0)?;
    let jy = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "tune", "Bar & Frame Geometry", Some("Fine-tune dimensions, corners, and floating pill margins"))?;
    let sg = 28.0;
    let sw = (w - 36.0 - sg) * 0.5;
    let left_x = x + 18.0;
    let right_x = left_x + sw + sg;
    ctx.slider_row(left_x, jy + 4.0, sw, "Bar width", Slider::BarWidth, cfg, hits)?;
    ctx.slider_row(right_x, jy + 4.0, sw, "Border thickness", Slider::BorderThickness, cfg, hits)?;
    ctx.slider_row(left_x, jy + 56.0, sw, "Border rounding", Slider::BorderRounding, cfg, hits)?;
    ctx.slider_row(right_x, jy + 56.0, sw, "Panel rounding", Slider::PanelRounding, cfg, hits)?;
    ctx.slider_row(left_x, jy + 108.0, sw, "Pill gap", Slider::PillGap, cfg, hits)?;
    Ok(())
}

// ============================================================================
// Page 4: Behavior
// ============================================================================

const PLACE_ROW_H: f32 = 40.0;

fn weather_card_height(cfg: &ShellConfig, places: &PlaceSearch) -> f32 {
    let search = match places {
        _ if cfg.weather.auto_location => 0.0,
        PlaceSearch::Idle => 46.0,
        PlaceSearch::Found(found) if !found.is_empty() => 52.0 + found.len() as f32 * PLACE_ROW_H,
        _ => 74.0,
    };
    112.0 + search
}

fn draw_weather_card(ctx: &HubCtx<'_>, card: RectF, cfg: &ShellConfig, state: &SettingsHubState, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.p;
    let weather = &cfg.weather;
    let (x, w) = (card.x + 18.0, card.w - 36.0);
    ctx.card(card, 18.0)?;
    let current = if !weather.enabled {
        "Weather is off in config.toml".to_string()
    } else if weather.auto_location {
        "Uses the location of your IP address".to_string()
    } else if weather.has_location() {
        format!("Forecast for {}", weather.city.as_deref().unwrap_or("the coordinates in config.toml"))
    } else {
        "No location chosen yet".to_string()
    };
    let y = ctx.card_header(x, card.y + 16.0, w, "cloud", "Weather", Some(&current))?;
    ctx.toggle_row(
        r(x, y, w, 44.0),
        "Location from IP address",
        Some("Asks ipwho.is where you are. Turn off to choose a place yourself"),
        weather.auto_location,
        PanelClickAction::Setting(Setting::WeatherAutoLocation(!weather.auto_location)),
        hits,
    )?;
    if weather.auto_location {
        return Ok(());
    }

    let field = r(x, y + 48.0, w, 38.0);
    let focus = state.place_focus;
    let hot = ctx.hit_visible(field) && ctx.is_hot(hits.len());
    ctx.fill(field, 12.0, if focus { p.surface_container_highest } else { p.surface_container_high })?;
    let rim = if focus { p.primary } else if hot { p.primary.with_alpha(0.45) } else { p.outline_variant.with_alpha(0.32) };
    ctx.stroke(field, 12.0, if focus { 2.0 } else { 1.0 }, rim)?;
    ctx.push_hit(hits, field, PanelClickAction::WeatherField);
    ctx.icon(r(field.x + 12.0, field.y, 18.0, field.h), "search", 16.5, if focus { p.primary } else { p.on_surface_variant })?;
    let mut text = r(field.x + 40.0, field.y, field.w - 52.0, field.h);
    if focus {
        let hint = r(field.right() - 192.0, field.y, 180.0, field.h);
        ctx.text(hint, "Typing · Enter to search", 11.0, p.primary, DWRITE_TEXT_ALIGNMENT_TRAILING, FontEngine::weight_medium())?;
        text.w -= 180.0;
    }
    if state.place_query.is_empty() {
        let hint = if focus { "| District or city" } else { "Click to type a district or city" };
        ctx.text(text, hint, 12.6, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
    } else {
        // A caret that does not blink, so an open window stays idle.
        let caret = if focus { "|" } else { "" };
        ctx.text(text, &format!("{}{caret}", state.place_query), 12.6, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
    }

    let mut y = field.bottom() + 6.0;
    let note = match &state.place_search {
        PlaceSearch::Idle => return Ok(()),
        PlaceSearch::Searching => "Searching…",
        PlaceSearch::Failed => "The search did not work. Check the connection and press Enter again",
        PlaceSearch::Found(places) if places.is_empty() => "Nothing found. Try the English spelling, such as Mae Rim",
        PlaceSearch::Found(places) => {
            for (i, place) in places.iter().enumerate() {
                let row = r(x, y, w, PLACE_ROW_H);
                if ctx.hit_visible(row) && ctx.is_hot(hits.len()) {
                    ctx.fill(row, 11.0, p.primary.with_alpha(0.09))?;
                }
                ctx.icon(r(x + 12.0, y, 18.0, row.h), "location_on", 16.0, p.primary)?;
                ctx.text(r(x + 40.0, y + 4.0, w - 52.0, 17.0), &place.name, 12.6, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
                ctx.text(r(x + 40.0, y + 20.0, w - 52.0, 15.0), &place.area, 11.0, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;
                if weather.latitude == Some(place.latitude) && weather.longitude == Some(place.longitude) {
                    ctx.check_badge(row.right() - 20.0, y + row.h * 0.5, 8.0)?;
                }
                ctx.push_hit(hits, row, PanelClickAction::WeatherPlace(i));
                y += PLACE_ROW_H;
            }
            return Ok(());
        }
    };
    ctx.text(r(x + 12.0, y, w - 24.0, 18.0), note, 11.6, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())
}

fn draw_page_behavior(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    cfg: &ShellConfig,
    startup_enabled: bool,
    state: &SettingsHubState,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    // 1. Caelestia Bar controls card.
    let bar_card = r(x, y, w, 166.0);
    ctx.card(bar_card, 18.0)?;
    let by = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "dock_to_left", "Caelestia Bar", Some("Turn the bar on or off, refresh tray icons, restart, or exit the shell"))?;
    let toggle_hk = cfg.hotkeys.toggle_bar.trim();
    let toggle_sub = if toggle_hk.is_empty() {
        "Turn the bar on or off without quitting (Windows tray icon or CLI)".to_string()
    } else {
        format!("Turn the bar on or off without quitting ({toggle_hk} or Windows tray icon)")
    };
    ctx.toggle_row(
        r(x + 18.0, by, w - 36.0, 44.0),
        "Desktop bar",
        Some(toggle_sub.as_str()),
        state.bar_enabled,
        PanelClickAction::ToggleBar,
        hits,
    )?;
    ctx.line(x + 18.0, by + 48.0, w - 36.0, ctx.p.outline_variant.with_alpha(0.2))?;
    let act_gap = 10.0;
    let act_w = (w - 36.0 - act_gap * 2.0) / 3.0;
    let act_y = by + 56.0;
    let refresh_btn = r(x + 18.0, act_y, act_w, 38.0);
    ctx.action_button(refresh_btn, 12.0, "refresh", "Refresh tray", None, 12.2, false, hits, PanelClickAction::RefreshTray)?;
    let restart_btn = r(refresh_btn.right() + act_gap, act_y, act_w, 38.0);
    ctx.action_button(restart_btn, 12.0, "restart_alt", "Restart bar", None, 12.2, false, hits, PanelClickAction::RestartShell)?;
    let exit_btn = r(restart_btn.right() + act_gap, act_y, act_w, 38.0);
    ctx.action_button(exit_btn, 12.0, "close", "Exit bar", None, 12.2, true, hits, PanelClickAction::ExitShell)?;
    y += bar_card.h + 14.0;

    // 2. Interaction & Startup.
    let card1 = r(x, y, w, 288.0);
    ctx.card(card1, 18.0)?;
    let cy = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "tune", "Interaction & Startup", Some("Hover triggers, fullscreen behavior, and Windows launch"))?;
    let inter = &cfg.interaction;
    let items: [(&str, &str, bool, PanelClickAction); 5] = [
        ("Open dashboard on hover", "Reveal the bento dashboard from the top screen edge", inter.hover_dashboard, PanelClickAction::Setting(Setting::HoverDashboard(!inter.hover_dashboard))),
        ("Open popups on hover", "Preview bar modules on pointer hover without clicking", inter.hover_popouts, PanelClickAction::Setting(Setting::HoverPopouts(!inter.hover_popouts))),
        ("Hide on fullscreen", "Step aside automatically for borderless games and video", inter.hide_on_fullscreen, PanelClickAction::Setting(Setting::HideOnFullscreen(!inter.hide_on_fullscreen))),
        ("Start with Windows", "Launch Caelestia Win automatically when you sign in", startup_enabled, PanelClickAction::ToggleStartup),
        ("Fast sign-in startup", "Launch via Task Scheduler at logon (hidden from Task Manager)", state.fast_startup, PanelClickAction::ToggleFastStartup),
    ];
    ctx.toggle_list(x + 18.0, cy, w - 36.0, 44.0, &items, hits)?;
    y += card1.h + 14.0;

    // 2. Media & Lyrics card.
    let card2 = r(x, y, w, 108.0);
    ctx.card(card2, 18.0)?;
    let my = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "music_note", "Media", None)?;
    ctx.toggle_row(
        r(x + 18.0, my - 2.0, w - 36.0, 42.0),
        "Synced lyrics",
        Some("Fetches timed lyrics from lrclib.net using song title & artist"),
        cfg.media.lyrics,
        PanelClickAction::Setting(Setting::Lyrics(!cfg.media.lyrics)),
        hits,
    )?;
    y += card2.h + 14.0;

    // 3. Weather location card.
    let weather_card = r(x, y, w, weather_card_height(cfg, &state.place_search));
    draw_weather_card(ctx, weather_card, cfg, state, hits)?;
    y += weather_card.h + 14.0;

    // 4. Config Utility card.
    let card3 = r(x, y, w, 106.0);
    ctx.card(card3, 18.0)?;
    let uy = ctx.card_header(x + 18.0, y + 16.0, w - 36.0, "description", "Configuration File", None)?;
    let bgap = 12.0;
    let bw = (w - 36.0 - bgap) * 0.5;
    let edit_btn = r(x + 18.0, uy, bw, 38.0);
    ctx.action_button(edit_btn, 12.0, "description", "Open config.toml", Some("arrow_outward"), 12.4, false, hits, PanelClickAction::EditConfig)?;
    let reset_btn = r(edit_btn.right() + bgap, uy, bw, 38.0);
    ctx.action_button(reset_btn, 12.0, "restart_alt", "Reset all to defaults", None, 12.4, true, hits, PanelClickAction::ResetDefaults)?;
    Ok(())
}

// ============================================================================
// Page 5: About
// ============================================================================

fn draw_page_about(
    ctx: &HubCtx<'_>,
    x: f32,
    mut y: f32,
    w: f32,
    snap: &RenderSnapshot<'_>,
) -> Result<()> {
    let p = ctx.p;

    // 1. Hero Banner.
    let hero = r(x, y, w, 130.0);
    ctx.grad_fill(hero, 20.0, p.primary_container.with_alpha(0.58), p.surface_container, true)?;
    ctx.radial_glow(hero.x + 76.0, hero.y + hero.h * 0.5, 86.0, p.primary.with_alpha(0.24))?;
    ctx.stroke(hero, 20.0, 1.0, p.primary.with_alpha(0.28))?;

    let emblem = r(hero.x + 28.0, hero.y + 28.0, 74.0, 74.0);
    ctx.fill(emblem, 22.0, p.surface.with_alpha(0.65))?;
    ctx.stroke(emblem, 22.0, 1.0, p.primary.with_alpha(0.32))?;
    let _ = bar_marks::draw_bar_logo(
        ctx.dc,
        ctx.cache,
        ctx.fonts,
        ctx.px(emblem),
        ctx.scale * 1.9,
        false,
        LogoStyle::BlackHole,
        &snap.config.bar.logo_color,
        p,
    );

    let tx = hero.x + 124.0;
    ctx.text(r(tx, hero.y + 24.0, hero.w - 148.0, 30.0), "Caelestia Win", 24.0, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_bold())?;
    ctx.text(r(tx, hero.y + 55.0, hero.w - 148.0, 19.0), "Native Rust + Direct2D Material 3 desktop shell for Windows 11", 12.6, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_normal())?;

    let mut bx = tx;
    for (label, primary_style) in [("v0.3", true), ("GPL-3.0 License", false), ("Direct2D 1.1", false), ("Open Source", false)] {
        let bw = (label.len() as f32 * 6.8 + 20.0).max(50.0);
        let pill = r(bx, hero.y + 84.0, bw, 22.0);
        ctx.fill(pill, 11.0, if primary_style { p.primary } else { p.surface.with_alpha(0.55) })?;
        if !primary_style {
            ctx.stroke(pill, 11.0, 0.8, p.outline_variant.with_alpha(0.32))?;
        }
        ctx.rubik(pill, label, 10.2, if primary_style { p.on_primary } else { p.on_surface }, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_semibold())?;
        bx += bw + 8.0;
    }
    y += hero.h + 16.0;

    // 2. Hardware & System 2x2 grid.
    let gap = 12.0;
    let cw = (w - gap) * 0.5;
    let ch = 92.0;
    let g = snap.gauges;
    let cpu_name = if g.cpu_name.trim().is_empty() { "System Processor" } else { g.cpu_name.trim() };
    let gpu_name = if g.gpu_name.trim().is_empty() { "Graphics Adapter" } else { g.gpu_name.trim() };
    let ram_label = if g.ram_total_gb > 0.0 {
        stack_fmt!(32, "{:.1} / {:.1} GiB", g.ram_used_gb, g.ram_total_gb)
    } else {
        stack_fmt!(32, "{:.1} GiB", g.ram_used_gb)
    };
    let mins = g.uptime_secs / 60;
    let uptime = if mins >= 1440 {
        stack_fmt!(32, "{}d {}h uptime", mins / 1440, (mins / 60) % 24)
    } else {
        stack_fmt!(32, "{}h {}m uptime", mins / 60, mins % 60)
    };
    let wm_title = if snap.motionwm.connected { "MotionWM Connected" } else { "Standalone Mode" };
    let cpu_pct = stack_fmt!(16, "{:.0}%", g.cpu_pct.clamp(0.0, 100.0));
    let cpu_frac = (g.cpu_pct / 100.0).clamp(0.0, 1.0);
    let ram_frac = if g.ram_total_gb > 0.0 { (g.ram_used_gb / g.ram_total_gb).clamp(0.0, 1.0) } else { 0.0 };
    ctx.stat_card(r(x, y, cw, ch), "memory", p.primary, "CPU", cpu_name, 13.0, Some(cpu_frac), Some(cpu_pct.as_str()), None)?;
    ctx.stat_card(r(x + cw + gap, y, cw, ch), "desktop_windows", p.tertiary, "GPU", gpu_name, 13.0, None, None, Some("Direct2D 1.1 hardware acceleration"))?;
    ctx.stat_card(r(x, y + ch + gap, cw, ch), "memory", p.secondary, "MEMORY", ram_label.as_str(), 14.0, Some(ram_frac), None, None)?;
    ctx.stat_card(r(x + cw + gap, y + ch + gap, cw, ch), "grid_view", p.primary, "WINDOW MANAGER", wm_title, 13.5, None, None, Some(uptime.as_str()))?;

    y += ch * 2.0 + gap + 16.0;

    // 3. Keyboard Shortcuts card.
    let sc_card = r(x, y, w, 202.0);
    ctx.card(sc_card, 18.0)?;
    let mut sy = ctx.card_header(x + 18.0, y + 14.0, w - 36.0, "terminal", "Keyboard Shortcuts", None)?;
    let hk = &snap.config.hotkeys;
    let bindings = [
        ("Dashboard", hk.dashboard.trim()),
        ("Notifications", hk.notifications.trim()),
        ("Session Drawer", hk.session.trim()),
        ("Toggle Bar", hk.toggle_bar.trim()),
    ];
    for (i, (label, raw_keys)) in bindings.into_iter().enumerate() {
        let disabled = raw_keys.is_empty();
        let keys = if disabled { "Disabled" } else { raw_keys };
        ctx.text(r(x + 18.0, sy, 220.0, 32.0), label, 12.6, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, FontEngine::weight_medium())?;
        let kw = (keys.len() as f32 * 7.2 + 24.0).max(96.0);
        let kbd = r(x + w - 18.0 - kw, sy + 4.0, kw, 24.0);
        ctx.fill(kbd, 7.0, p.surface_container_high)?;
        ctx.stroke(kbd, 7.0, 1.0, p.outline_variant.with_alpha(0.45))?;
        ctx.rubik(kbd, keys, 11.0, if disabled { p.on_surface_variant } else { p.primary }, DWRITE_TEXT_ALIGNMENT_CENTER, FontEngine::weight_semibold())?;
        sy += 34.0;
        if i + 1 < bindings.len() {
            ctx.line(x + 18.0, sy, w - 36.0, p.outline_variant.with_alpha(0.16))?;
            sy += 2.0;
        }
    }
    Ok(())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::state::KeyboardLayoutState;
    use windows::Win32::{
        Graphics::{Direct2D::*, Imaging::*},
        System::Com::*,
    };

    #[test]
    fn all_25_preset_transitions_highlight_exact_preset() {
        let ids = ["caelestia", "oyasumi", "focus", "minimal", "everything"];
        for &a in &ids {
            for &b in &ids {
                let mut cfg = ShellConfig::default();
                Setting::ApplyPreset(a).apply_fields(&mut cfg);
                assert_eq!(
                    active_preset(&cfg),
                    Some(a),
                    "after applying {a}, active_preset returned {:?}",
                    active_preset(&cfg)
                );
                Setting::ApplyPreset(b).apply_fields(&mut cfg);
                assert_eq!(
                    active_preset(&cfg),
                    Some(b),
                    "transition {a} -> {b}: active_preset returned {:?}",
                    active_preset(&cfg)
                );
            }
        }
    }

    #[test]
    fn an_edit_drops_the_place_results_and_enter_searches_once() {
        let mut hub = SettingsHubState::default();
        assert_eq!(hub.type_place(LauncherInput::Accept), None);
        for c in "แม่ ริม ".chars() { hub.type_place(LauncherInput::Char(c)); }
        assert_eq!(hub.type_place(LauncherInput::Accept).as_deref(), Some("แม่ ริม"));
        assert_eq!(hub.type_place(LauncherInput::Accept), None);
        hub.place_search = PlaceSearch::Failed;
        assert!(hub.type_place(LauncherInput::Accept).is_some(), "a failed search can be tried again");
        hub.place_search = PlaceSearch::Found(Vec::new());
        assert_eq!(hub.type_place(LauncherInput::Accept), None);
        hub.type_place(LauncherInput::EraseWord);
        assert_eq!((hub.place_query.as_str(), &hub.place_search), ("แม่ ", &PlaceSearch::Idle));
    }

    #[test]
    fn a_late_failure_does_not_hide_the_places_of_a_repeated_search() {
        let mut hub = SettingsHubState { place_query: "Berlin ".into(), place_search: PlaceSearch::Searching, ..Default::default() };
        assert!(!hub.place_answer("Bern", Some(Vec::new())));
        assert!(hub.place_answer("Berlin", None));
        assert_eq!(hub.place_search, PlaceSearch::Failed);
        assert!(hub.place_answer("Berlin", Some(Vec::new())));
        assert!(!hub.place_answer("Berlin", None));
        assert_eq!(hub.place_search, PlaceSearch::Found(Vec::new()));
    }

    #[test]
    fn settings_hub_renders_all_pages_with_bounded_hits() -> Result<()> {
        let mut cfg = ShellConfig::default();
        cfg.bar.modules.push("media".into());
        Setting::WeatherPlace { latitude: 18.687, longitude: 98.9194, city: "หางดง" }.apply(&mut cfg);
        let palette = M3DarkPalette::caelestia_default();
        let gauges = SysGaugesState {
            cpu_pct: 23.0,
            ram_used_gb: 14.2,
            ram_total_gb: 32.0,
            uptime_secs: 3 * 3600 + 42 * 60,
            cpu_name: "AMD Ryzen 9 7950X".into(),
            gpu_name: "NVIDIA GeForce RTX 4090".into(),
            ..Default::default()
        };
        let snap = RenderSnapshot {
            palette: &palette,
            wall_luminance: 0.18,
            config: &cfg,
            motionwm: &Default::default(),
            audio: &Default::default(),
            media: &Default::default(),
            network: &Default::default(),
            bluetooth: &Default::default(),
            battery: &Default::default(),
            lock_keys: &Default::default(),
            keyboard_layout: &KeyboardLayoutState::default(),
            weather: &Default::default(),
            gauges: &gauges,
            notifications: &[],
            tray_icons: &[],
            tasks: &Default::default(), active_icon: None,
            active_preview: None,
            brightness_pct: 0.5,
            wifi_radio: None,
            keep_awake: false,
            startup_enabled: true,
            wifi: &Default::default(),
            bluetooth_devices: &[],
            lyrics: None,
            spectrum: &[],
        };

        let w = 960.0;
        let h = 620.0;
        let scale = 1.0;

        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            for sec in 0..SETTINGS_SECTIONS {
                let bitmap = wic.CreateBitmap(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let mut state = SettingsHubState {
                    section: sec as u8,
                    scroll_px: 0.0,
                    max_scroll_px: 0.0,
                    hovered: Some(0),
                    saved_flash: if sec == 0 { 1.0 } else { 0.0 },
                    place_query: "หางดง".into(),
                    place_focus: true,
                    place_search: PlaceSearch::Found(vec![WeatherPlace {
                        name: "หางดง".into(), area: "หางดง, จังหวัดเชียงใหม่, ไทย".into(), latitude: 18.687, longitude: 98.9194,
                    }; 5]),
                    ..Default::default()
                };
                let mut hits = Vec::new();
                dc.BeginDraw();
                let res = draw_settings_hub(
                    &dc,
                    POINT { x: 0, y: 0 },
                    &fonts,
                    &cache,
                    &snap,
                    &mut state,
                    w,
                    h,
                    scale,
                    &mut hits,
                );
                dc.EndDraw(None, None)?;
                res?;

                assert!(!hits.is_empty(), "section {sec} emitted no hit regions");
                for hit in &hits {
                    assert!(
                        hit.rect.x >= 0.0 && hit.rect.y >= 0.0 && hit.rect.right() <= w + 0.5 && hit.rect.bottom() <= h + 0.5,
                        "section {sec} hit out of bounds: {:?}",
                        hit.rect
                    );
                }
                assert!(
                    hits.iter().any(|h| matches!(h.action, PanelClickAction::CloseSettings)),
                    "section {sec} missing CloseSettings hit"
                );
                assert!(
                    hits.iter().filter(|h| matches!(h.action, PanelClickAction::SettingsNav(_))).count() >= SETTINGS_SECTIONS,
                    "section {sec} missing nav rail hits"
                );
                if let Ok(dir) = std::env::var("SHELL_RENDER_DIR") {
                    let path = std::path::Path::new(&dir).join(format!("settings_hub_{sec}.png"));
                    let stream = wic.CreateStream()?;
                    stream.InitializeFromFilename(
                        &windows::core::HSTRING::from(path.as_os_str()),
                        windows::Win32::Foundation::GENERIC_WRITE.0,
                    )?;
                    let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
                    encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
                    let mut frame = None;
                    encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
                    let frame = frame.unwrap();
                    frame.Initialize(None)?;
                    frame.SetSize(w as u32, h as u32)?;
                    frame.WriteSource(&bitmap, std::ptr::null())?;
                    frame.Commit()?;
                    encoder.Commit()?;
                }

                if sec == 5 {
                    for expected in [
                        PanelClickAction::ToggleBar,
                        PanelClickAction::RefreshTray,
                        PanelClickAction::RestartShell,
                        PanelClickAction::ExitShell,
                    ] {
                        assert!(
                            hits.iter().any(|h| h.action == expected),
                            "Behavior page missing hit {expected:?}"
                        );
                    }
                    let startup_idx = hits
                        .iter()
                        .position(|h| h.action == PanelClickAction::ToggleStartup)
                        .expect("Behavior page missing ToggleStartup hit");
                    let fast_startup_idx = hits
                        .iter()
                        .position(|h| h.action == PanelClickAction::ToggleFastStartup)
                        .expect("Behavior page missing ToggleFastStartup hit");
                    let startup_rect = hits[startup_idx].rect;
                    let fast_startup_rect = hits[fast_startup_idx].rect;
                    assert!(
                        startup_rect.w > 0.0 && startup_rect.h > 0.0,
                        "empty ToggleStartup hit rect: {startup_rect:?}"
                    );
                    assert!(
                        fast_startup_rect.w > 0.0 && fast_startup_rect.h > 0.0,
                        "empty ToggleFastStartup hit rect: {fast_startup_rect:?}"
                    );
                    assert_eq!(
                        fast_startup_idx,
                        startup_idx + 1,
                        "expected ToggleFastStartup directly after ToggleStartup"
                    );
                    assert!(
                        (fast_startup_rect.y - startup_rect.bottom()).abs() < 0.5,
                        "expected ToggleFastStartup directly below ToggleStartup (startup={startup_rect:?}, fast={fast_startup_rect:?})"
                    );
                }
                if sec != 6 {
                    assert!(state.max_scroll_px > 1.0, "expected section {sec} to be scrollable, got {}", state.max_scroll_px);
                    // Re-render scrolled down and verify clamping & bounded hit regions.
                    state.scroll_px = 9999.0;
                    hits.clear();
                    dc.BeginDraw();
                    let res2 = draw_settings_hub(
                        &dc,
                        POINT { x: 0, y: 0 },
                        &fonts,
                        &cache,
                        &snap,
                        &mut state,
                        w,
                        h,
                        scale,
                        &mut hits,
                    );
                    dc.EndDraw(None, None)?;
                    res2?;
                    assert!((state.scroll_px - state.max_scroll_px).abs() < 0.5);
                    if sec == 5 {
                        let rows = hits.iter().filter(|h| matches!(h.action, PanelClickAction::WeatherPlace(_))).count();
                        assert_eq!(rows, 5);
                        assert!(hits.iter().any(|h| h.action == PanelClickAction::WeatherField));
                        let reset = hits.iter().rfind(|h| h.action == PanelClickAction::ResetDefaults).expect("the last card is cut off");
                        assert!(reset.rect.x > RAIL_W && reset.rect.h > 37.0, "{:?}", reset.rect);
                    }
                    if matches!(sec, 0 | 1 | 2 | 5 | TASKBAR_SECTION)
                        && let Ok(dir) = std::env::var("SHELL_RENDER_DIR")
                    {
                        let path = std::path::Path::new(&dir).join(format!("settings_hub_{sec}_scrolled.png"));
                        let stream = wic.CreateStream()?;
                        stream.InitializeFromFilename(
                            &windows::core::HSTRING::from(path.as_os_str()),
                            windows::Win32::Foundation::GENERIC_WRITE.0,
                        )?;
                        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
                        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
                        let mut frame = None;
                        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
                        let frame = frame.unwrap();
                        frame.Initialize(None)?;
                        frame.SetSize(w as u32, h as u32)?;
                        frame.WriteSource(&bitmap, std::ptr::null())?;
                        frame.Commit()?;
                        encoder.Commit()?;
                    }
                    for hit in &hits {
                        assert!(
                            hit.rect.x >= 0.0 && hit.rect.y >= 0.0 && hit.rect.right() <= w + 0.5 && hit.rect.bottom() <= h + 0.5,
                            "scrolled section {sec} hit out of bounds: {:?}",
                            hit.rect
                        );
                    }
                }
            }

            // Also render Page 0 under Top position when exporting screenshots so all
            // horizontal bar style previews (including Frame's flush fallback) are verified.
            if let Ok(dir) = std::env::var("SHELL_RENDER_DIR") {
                let mut top_cfg = cfg.clone();
                Setting::ApplyPreset("oyasumi").apply_fields(&mut top_cfg);
                let top_snap = RenderSnapshot { config: &top_cfg, ..snap };
                let bitmap = wic.CreateBitmap(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let mut state = SettingsHubState {
                    section: 0,
                    scroll_px: 0.0,
                    max_scroll_px: 0.0,
                    hovered: None,
                    saved_flash: 0.0,
                    ..Default::default()
                };
                let mut hits = Vec::new();
                dc.BeginDraw();
                let res = draw_settings_hub(
                    &dc,
                    POINT { x: 0, y: 0 },
                    &fonts,
                    &cache,
                    &top_snap,
                    &mut state,
                    w,
                    h,
                    scale,
                    &mut hits,
                );
                dc.EndDraw(None, None)?;
                res?;
                let path = std::path::Path::new(&dir).join("settings_hub_0_top.png");
                let stream = wic.CreateStream()?;
                stream.InitializeFromFilename(
                    &windows::core::HSTRING::from(path.as_os_str()),
                    windows::Win32::Foundation::GENERIC_WRITE.0,
                )?;
                let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
                encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
                let mut frame = None;
                encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
                let frame = frame.unwrap();
                frame.Initialize(None)?;
                frame.SetSize(w as u32, h as u32)?;
                frame.WriteSource(&bitmap, std::ptr::null())?;
                frame.Commit()?;
                encoder.Commit()?;
            }
        }
        Ok(())
    }
}
