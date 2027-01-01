//! The dashboard's Settings page: Look, Bar, and Behavior cards.
use super::*;
use super::super::settings_hub::THEMES;

struct ModuleChip {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    weight: f32,
}

const MODULE_ROWS: [&[ModuleChip]; 3] = [
    &[
        ModuleChip { id: "logo", label: "Logo", icon: "auto_awesome", weight: 0.39 },
        ModuleChip { id: "workspaces", label: "Workspaces", icon: "grid_view", weight: 0.61 },
    ],
    &[
        ModuleChip { id: "active_window", label: "Window", icon: "desktop_windows", weight: 0.39 },
        ModuleChip { id: "tray", label: "Tray", icon: "apps", weight: 0.28 },
        ModuleChip { id: "clock", label: "Clock", icon: "schedule", weight: 0.33 },
    ],
    &[
        ModuleChip { id: "status_icons", label: "Status icons", icon: "network_wifi", weight: 0.56 },
        ModuleChip { id: "power", label: "Power", icon: "power_settings_new", weight: 0.44 },
    ],
];

struct Ctx<'a> {
    ui: Panel<'a>,
    card_bg: Rgba,
    card_rim: Rgba,
    dashboard: &'a Dashboard,
    hovered: Option<usize>,
}

impl<'a> Ctx<'a> {
    fn card(&self, area: RectF, icon: &str, title: &str) -> Result<(f32, f32, f32)> {
        fill_m3_card(self.ui.dc, self.ui.px(area), 20. * self.ui.scale, self.card_bg, self.card_rim, self.ui.scale)?;
        let inset = if area.w < 245. { 13. } else { 16. };
        let x = area.x + inset;
        let w = area.w - inset * 2.;
        let p = self.ui.p;
        let badge = r(x, area.y + 14., 28., 28.);
        self.ui.fill(badge, 9., p.primary.with_alpha(0.14))?;
        self.ui.icon(badge, icon, 17., p.primary)?;
        self.ui.text(r(x + 37., area.y + 14., w - 37., 28.), title, 15., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        Ok((x, area.y + 52., w))
    }

    fn caption(&self, x: f32, y: f32, w: f32, text: &str) -> Result<()> {
        self.ui.text(r(x, y, w, 16.), text, 11.5, self.ui.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, true)
    }

    fn pill(&self, rect: RectF, selected: bool, hot: bool, rim_alpha: f32) -> Result<Rgba> {
        let p = self.ui.p;
        self.ui.fill(rect, 10., if selected { p.primary_container } else { p.surface_container_high })?;
        if hot {
            self.ui.fill(rect, 10., p.primary.with_alpha(if selected { 0.1 } else { 0.15 }))?;
        }
        let rim_col = if selected { p.primary.with_alpha(rim_alpha) } else { p.outline_variant.with_alpha(0.28) };
        let rim = brush(self.ui.dc, rim_col)?;
        unsafe { self.ui.dc.DrawRoundedRectangle(&rrect(self.ui.px(rect), 10. * self.ui.scale), &rim, self.ui.scale, None) };
        Ok(if selected { p.on_primary_container } else { p.on_surface_variant })
    }

    fn toggle(
        &self,
        row: RectF,
        label: &str,
        subtitle: Option<&str>,
        on: bool,
        action: PanelClickAction,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let idx = hits.len();
        let hot = if self.hovered == Some(idx) { 1. } else { 0. };
        let p = self.ui.p;
        let hit = r(row.x - 6., row.y, row.w + 12., row.h);
        if hot > 0. {
            self.ui.fill(hit, 11., p.primary.with_alpha(0.11))?;
        }
        const SW_W: f32 = 40.;
        const SW_H: f32 = 22.;
        let sw = r(row.right() - SW_W, row.y + (row.h - SW_H) * 0.5, SW_W, SW_H);
        let pos = knob_pos(self.dashboard, idx, on);
        self.ui.switch(sw, pos, hot)?;

        let text_w = (row.w - SW_W - 10.).max(20.);
        if let Some(sub) = subtitle {
            let wraps = self.ui.text_width(sub, 11.)? > text_w - 2.;
            let top = row.y + (row.h - if wraps { 46. } else { 33. }) * 0.5;
            self.ui.text(r(row.x, top, text_w, 17.), label, 12.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            if wraps {
                draw_text(self.ui.dc, self.ui.fonts, sub, FAMILY_SANS, 11. * self.ui.scale, FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, self.ui.px(r(row.x, top + 18., text_w, 28.)), p.on_surface_variant, true)?;
            } else {
                self.ui.text(r(row.x, top + 17., text_w, 15.), sub, 11., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
            }
        } else {
            self.ui.text(r(row.x, row.y, text_w, row.h), label, 12.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        }
        hits.push(PanelHitRegion { rect: self.ui.px(hit), action });
        Ok(())
    }

    fn slider(
        &self,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        slider: Slider,
        cfg: &ShellConfig,
        hits: &mut Vec<PanelHitRegion>,
    ) -> Result<()> {
        let p = self.ui.p;
        let idx = hits.len();
        let hot = if self.hovered == Some(idx) { 1. } else { 0. };
        let pct = stack_fmt!(16, "{:.0}%", slider.value(cfg) * 100.);
        self.ui.text(r(x, y, w - 48., 19.), label, 12.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        draw_text(self.ui.dc, self.ui.fonts, pct.as_str(), FAMILY_RUBIK, 12. * self.ui.scale, FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, self.ui.px(r(x + w - 48., y, 48., 19.)), p.primary, false)?;

        let frac = slider.fraction(cfg);
        let track_y = y + 32.;
        let handle = x + w * frac;
        let rad = 6. + 1.5 * hot;
        self.ui.fill(r(x, track_y - 3., w, 6.), 3., p.surface_container_highest)?;
        self.ui.fill(r(x, track_y - 3., w * frac, 6.), 3., p.primary)?;
        if hot > 0. {
            self.ui.fill(r(handle - 13., track_y - 13., 26., 26.), 13., p.primary.with_alpha(0.16))?;
        }
        let cutout = mix(p.surface, self.card_bg, cfg.appearance.layer_opacity).with_alpha(1.);
        self.ui.fill(r(handle - rad - 2., track_y - rad - 2., 2. * rad + 4., 2. * rad + 4.), rad + 2., cutout)?;
        self.ui.fill(r(handle - rad, track_y - rad, 2. * rad, 2. * rad), rad, p.primary)?;
        // Hit rect shares exact track x and width so drag fraction maps 1:1 to the rail.
        let hit = r(x, track_y - 13., w, 26.);
        hits.push(PanelHitRegion { rect: self.ui.px(hit), action: PanelClickAction::SettingSlider(slider) });
        Ok(())
    }
}

fn knob_pos(dashboard: &Dashboard, hit_index: usize, on: bool) -> f32 {
    match dashboard.switch_flip {
        Some((i, t)) if i == hit_index => {
            if on { t } else { 1. - t }
        }
        _ => {
            if on { 1. } else { 0. }
        }
    }
}

pub fn draw_settings(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
    dashboard: &Dashboard,
    hovered: Option<usize>,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = snap.palette;
    let cfg = snap.config;
    let card_bg = layered(snap).surface_container;
    let card_rim = p.outline_variant.with_alpha(0.22);
    let ctx = Ctx {
        ui: Panel::new(dc, fonts, p, bounds, scale),
        card_bg,
        card_rim,
        dashboard,
        hovered,
    };

    let (w, h) = (ctx.ui.width(), ctx.ui.height());
    let pad = 14.;
    let gap = 12.;
    let inner_w = w - pad * 2.;
    let inner_h = h - pad * 2.;
    let col_w = (inner_w - gap * 2.) / 3.;
    let col = |i: usize| r(pad + i as f32 * (col_w + gap), pad, col_w, inner_h);

    draw_look(&ctx, col(0), cfg, hits)?;
    draw_bar_card(&ctx, col(1), cfg, hits)?;
    draw_behavior(&ctx, col(2), cfg, snap.startup_enabled, hits)?;
    Ok(())
}

fn draw_look(ctx: &Ctx<'_>, card: RectF, cfg: &ShellConfig, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.ui.p;
    let (x, mut y, w) = ctx.card(card, "palette", "Look")?;
    let extra = ((card.h - 360.) / 5.).clamp(0., 11.);

    ctx.caption(x, y, w, "Theme")?;
    y += 20.;

    let chip_gap = 7.;
    let chip_w = (w - chip_gap * 2.) / 3.;
    let chip_h = 54.;
    let wallpaper_on = cfg.appearance.dynamic_wallpaper;
    for (i, choice) in THEMES.iter().enumerate() {
        let tile = r(x + i as f32 * (chip_w + chip_gap), y, chip_w, chip_h);
        let selected = !wallpaper_on && cfg.appearance.theme.eq_ignore_ascii_case(choice.id);
        let hot = ctx.hovered == Some(hits.len());
        let fill = if selected { p.primary_container } else { p.surface_container_high.with_alpha(if wallpaper_on { 0.68 } else { 1.0 }) };
        ctx.ui.fill(tile, 13., fill)?;
        if hot { ctx.ui.fill(tile, 13., p.primary.with_alpha(if selected { 0.1 } else { 0.15 }))?; }
        let rim = brush(ctx.ui.dc, if selected { p.primary } else { p.outline_variant.with_alpha(0.32) })?;
        unsafe { ctx.ui.dc.DrawRoundedRectangle(&rrect(ctx.ui.px(tile), 13. * ctx.ui.scale), &rim, if selected { 1.4 } else { 1.0 } * ctx.ui.scale, None) };
        let sw = r(tile.x + (tile.w - 28.) * 0.5, tile.y + 10., 28., 15.);
        ctx.ui.fill(sw, 7.5, choice.surface)?;
        ctx.ui.fill(r(sw.x + 3.5, sw.y + 3., 9., 9.), 4.5, choice.primary)?;
        ctx.ui.fill(r(sw.x + 15.5, sw.y + 3., 9., 9.), 4.5, choice.tertiary)?;
        let sw_rim = brush(ctx.ui.dc, p.outline.with_alpha(0.35))?;
        unsafe { ctx.ui.dc.DrawRoundedRectangle(&rrect(ctx.ui.px(sw), 7.5 * ctx.ui.scale), &sw_rim, 0.8 * ctx.ui.scale, None) };
        let label_col = if selected { p.on_primary_container } else if wallpaper_on { p.on_surface_variant } else { p.on_surface };
        ctx.ui.text(r(tile.x + 2., tile.y + 30., tile.w - 4., 18.), choice.label, 11.5, label_col, DWRITE_TEXT_ALIGNMENT_CENTER, selected)?;
        hits.push(PanelHitRegion { rect: ctx.ui.px(tile), action: PanelClickAction::Setting(Setting::Theme(choice.id)) });
    }
    y += chip_h + 10. + extra * 0.8;
    ctx.toggle(r(x, y, w, 40.), "Wallpaper colors", Some("From desktop wallpaper"), wallpaper_on, PanelClickAction::Setting(Setting::WallpaperColors(!wallpaper_on)), hits)?;
    y += 46. + extra;
    ctx.ui.line(x, y, w)?;
    y += 10. + extra * 0.8;
    ctx.slider(x, y, w, "Frame opacity", Slider::FrameOpacity, cfg, hits)?;
    y += 48. + extra * 0.9;
    ctx.slider(x, y, w, "Card opacity", Slider::CardOpacity, cfg, hits)?;
    y += 48. + extra;
    ctx.ui.line(x, y, w)?;
    y += 8. + extra * 0.6;
    let frosted = cfg.appearance.blur_sigma_dp > 0.;
    ctx.toggle(r(x, y, w, (card.bottom() - 12. - y).clamp(36., 44.)), "Frosted glass", Some("Blur behind bar and panels"), frosted, PanelClickAction::Setting(Setting::Frosted(!frosted)), hits)?;
    Ok(())
}

fn draw_bar_card(ctx: &Ctx<'_>, card: RectF, cfg: &ShellConfig, hits: &mut Vec<PanelHitRegion>) -> Result<()> {
    let p = ctx.ui.p;
    let (x, mut y, w) = ctx.card(card, "dock_to_left", "Bar")?;

    // Bar style selector: Frame (Caelestia 4-edge frame) vs Island (Oyasumi floating capsule).
    let style_h = 28.;
    let label_w = 42.;
    ctx.ui.text(r(x, y, label_w, style_h), "Style", 11.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    let seg_x = x + label_w + 4.;
    let seg_gap = 6.;
    let seg_w = (w - label_w - 4. - seg_gap) * 0.5;
    let is_island = cfg.bar.is_island();
    for (idx, (id, label, selected)) in [("frame", "Frame", !is_island), ("island", "Island", is_island)].into_iter().enumerate() {
        let pill = r(seg_x + idx as f32 * (seg_w + seg_gap), y, seg_w, style_h);
        let ink = ctx.pill(pill, selected, ctx.hovered == Some(hits.len()), 0.55)?;
        ctx.ui.text(pill, label, 11.5, ink, DWRITE_TEXT_ALIGNMENT_CENTER, selected)?;
        hits.push(PanelHitRegion { rect: ctx.ui.px(pill), action: PanelClickAction::Setting(Setting::BarStyle(id)) });
    }
    y += style_h + 8.;
    ctx.caption(x, y, w, "Modules")?;
    y += 18.;
    let (chip_h, chip_gap) = (28., 5.);
    for row_chips in MODULE_ROWS {
        let usable = w - (row_chips.len() - 1) as f32 * chip_gap;
        let mut cx = x;
        for (idx, chip) in row_chips.iter().enumerate() {
            let cw = if idx + 1 == row_chips.len() { x + w - cx } else { (usable * chip.weight).round() };
            let pill = r(cx, y, cw, chip_h);
            let shown = cfg.bar.modules.iter().any(|m| m == chip.id);
            let ink = ctx.pill(pill, shown, ctx.hovered == Some(hits.len()), 0.42)?;
            let text_w = ctx.ui.text_width(chip.label, 11.5)?.min((cw - 28.).max(16.));
            let start_x = pill.x + ((pill.w - (18. + text_w)) * 0.5).max(5.);
            ctx.ui.icon(r(start_x, pill.y, 14., pill.h), chip.icon, 14., ink)?;
            ctx.ui.text(r(start_x + 18., pill.y, pill.right() - (start_x + 18.) - 4., pill.h), chip.label, 11.5, ink, DWRITE_TEXT_ALIGNMENT_LEADING, shown)?;
            hits.push(PanelHitRegion { rect: ctx.ui.px(pill), action: PanelClickAction::Setting(Setting::Module(chip.id, !shown)) });
            cx += cw + chip_gap;
        }
        y += chip_h + chip_gap;
    }

    let extra = ((card.bottom() - 12. - y - 160.) / 5.).clamp(0., 6.);
    y += 4. + extra * 0.5;
    ctx.ui.line(x, y, w)?;
    y += 6. + extra * 0.5;

    let remaining = card.bottom() - 10. - y;
    let first_h = 35.;
    let other_h = ((remaining - first_h) / 4.).clamp(24., 31.);
    let row_gap = ((remaining - first_h - other_h * 4.) / 4.).clamp(0., 6.);

    let compact_status = cfg.bar.compact_modules.iter().any(|m| m == "status_icons");
    ctx.toggle(
        r(x, y, w, first_h),
        "Status icons",
        Some("Show on 2nd screen"),
        compact_status,
        PanelClickAction::Setting(Setting::CompactStatus(!compact_status)),
        hits,
    )?;
    y += first_h + row_gap;

    let show_all_apps = cfg.bar.workspace_max_icons > 1;
    let toggles = [
        ("24-hour clock", cfg.bar.clock_24h, Setting::Clock24h(!cfg.bar.clock_24h)),
        ("Show seconds", cfg.bar.clock_show_seconds, Setting::ClockSeconds(!cfg.bar.clock_show_seconds)),
        ("Workspace trail", cfg.bar.workspace_trail, Setting::WorkspaceTrail(!cfg.bar.workspace_trail)),
        (
            "Workspace app list",
            show_all_apps,
            Setting::WorkspaceMaxIcons(if show_all_apps { 1 } else { 5 }),
        ),
    ];
    for (label, on, action) in toggles {
        ctx.toggle(r(x, y, w, other_h), label, None, on, PanelClickAction::Setting(action), hits)?;
        y += other_h + row_gap;
    }
    Ok(())
}

fn draw_behavior(
    ctx: &Ctx<'_>,
    card: RectF,
    cfg: &ShellConfig,
    startup_enabled: bool,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ctx.ui.p;
    let (x, mut y, w) = ctx.card(card, "tune", "Behavior")?;

    let btn_h = 38.;
    let btn_y = card.bottom() - 14. - btn_h;
    let space = btn_y - y - 10.;
    let extra = ((space - 232.) / 5.).clamp(0., 10.);

    let inter = &cfg.interaction;
    let items = [
        ("Open dashboard on hover", "Reveal from top screen edge", inter.hover_dashboard, Setting::HoverDashboard(!inter.hover_dashboard)),
        ("Open popups on hover", "Preview modules on hover", inter.hover_popouts, Setting::HoverPopouts(!inter.hover_popouts)),
        ("Hide on fullscreen", "Step aside for games & video", inter.hide_on_fullscreen, Setting::HideOnFullscreen(!inter.hide_on_fullscreen)),
    ];
    for (label, sub, on, action) in items {
        ctx.toggle(r(x, y, w, 40.), label, Some(sub), on, PanelClickAction::Setting(action), hits)?;
        y += 42. + extra * 0.7;
    }

    y += 2. + extra * 0.4;
    ctx.ui.line(x, y, w)?;
    y += 8. + extra * 0.5;

    ctx.toggle(
        r(x, y, w, 40.),
        "Start with Windows",
        Some("Launch at sign-in"),
        startup_enabled,
        PanelClickAction::ToggleStartup,
        hits,
    )?;
    y += 42. + extra * 0.6;

    let lyrics = cfg.media.lyrics;
    let lyrics_h = (btn_y - 10. - y).clamp(44., 52.);
    ctx.toggle(
        r(x, y, w, lyrics_h),
        "Synced lyrics",
        Some("Sends song names to lrclib.net"),
        lyrics,
        PanelClickAction::Setting(Setting::Lyrics(!lyrics)),
        hits,
    )?;

    // Edit config file button anchored to the bottom of the card.
    let btn = r(x, btn_y, w, btn_h);
    let hot = if ctx.hovered == Some(hits.len()) { 1. } else { 0. };
    ctx.ui.fill(btn, 13., p.surface_container_high)?;
    if hot > 0. {
        ctx.ui.fill(btn, 13., p.primary.with_alpha(0.16))?;
    }
    let rim = brush(ctx.ui.dc, p.outline_variant.with_alpha(0.32))?;
    unsafe { ctx.ui.dc.DrawRoundedRectangle(&rrect(ctx.ui.px(btn), 13. * ctx.ui.scale), &rim, 1. * ctx.ui.scale, None) };
    ctx.ui.icon(r(btn.x + 12., btn.y, 18., btn.h), "description", 17., p.primary)?;
    ctx.ui.text(r(btn.x + 36., btn.y, btn.w - 68., btn.h), "Edit config file", 12.5, p.primary, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    ctx.ui.icon(r(btn.right() - 32. + hot * 1.5, btn.y - hot * 1.5, 20., btn.h), "arrow_outward", 15., p.primary)?;
    hits.push(PanelHitRegion { rect: ctx.ui.px(btn), action: PanelClickAction::EditConfig });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::state::KeyboardLayoutState;
    use windows::Win32::{
        Graphics::{Direct2D::*, Imaging::*},
        System::Com::*,
    };
    use windows::core::Interface;

    #[test]
    fn knob_animation_follows_switch_flip() {
        let mut dash = Dashboard::new(1920., 1080., 1., 1770.);
        assert_eq!(knob_pos(&dash, 7, false), 0.);
        assert_eq!(knob_pos(&dash, 7, true), 1.);
        dash.switch_flip = Some((7, 0.3));
        assert!((knob_pos(&dash, 7, true) - 0.3).abs() < 1e-6);
        assert!((knob_pos(&dash, 7, false) - 0.7).abs() < 1e-6);
        // Other switch indices stay settled.
        assert_eq!(knob_pos(&dash, 8, true), 1.);
        assert_eq!(knob_pos(&dash, 8, false), 0.);
    }

    #[test]
    fn settings_page_fits_all_bar_toggles_including_workspace_app_list() -> Result<()> {
        let cfg = ShellConfig::default();
        let palette = M3DarkPalette::caelestia_default();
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
            gauges: &Default::default(),
            notifications: &[],
            tray_icons: &[],
            tasks: &Default::default(), active_icon: None,
            active_preview: None,
            brightness_pct: 0.5,
            wifi_radio: None,
            keep_awake: false,
            startup_enabled: false,
            wifi: &Default::default(),
            bluetooth_devices: &[],
            lyrics: None,
            spectrum: &[],
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            for (mon_w, mon_h, scale, avail) in [(1920., 1080., 1., 1770.), (1080., 1920., 1.25, 900.)] {
                let mut dash = Dashboard::new(mon_w, mon_h, scale, avail);
                dash.select(4);
                dash.step(1.);
                let (dw, dh) = dash.size();
                let header_h = 48. * scale;
                let bounds = RectF::new(0., header_h, dw, dh - header_h);
                let bitmap = wic.CreateBitmap(dw as u32, dh as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let mut hits = Vec::new();
                dc.BeginDraw();
                dc.Clear(Some(&col(palette.surface)));
                let res = draw_settings(&dc, &fonts, &snap, bounds, scale, &dash, None, &mut hits);
                dc.EndDraw(None, None)?;
                res?;
                assert!(hits.iter().all(|h| h.rect.y >= bounds.y && h.rect.bottom() <= dh + 1.));
                assert!(hits.iter().any(|h| matches!(h.action, PanelClickAction::Setting(Setting::WorkspaceMaxIcons(1)))));
                if let Ok(dir) = std::env::var("SHELL_RENDER_DIR") {
                    if scale == 1. {
                        let path = std::path::Path::new(&dir).join("settings_page.png");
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
                        frame.SetSize(dw as u32, dh as u32)?;
                        frame.WriteSource(&bitmap, std::ptr::null())?;
                        frame.Commit()?;
                        encoder.Commit()?;
                    }
                }
            }
        }
        Ok(())
    }
}
