//! Offscreen checks of the app buttons and their popup.
use super::{draw::*, fonts::FontEngine};
use caelestia_core::{
    anim::WorkspaceTrailAnim,
    color::M3DarkPalette,
    config::{BarPosition, BarStyle, ShellConfig},
    geometry::RectF,
    settings::Setting,
    state::*,
    tasks::*,
};
use windows::core::{Interface, Result};
use windows::Win32::{
    Foundation::POINT,
    Graphics::{Direct2D::*, Imaging::*},
    System::Com::*,
};

const COLORS: [[u8; 4]; 5] = [
    [0xf0, 0x90, 0x40, 255], [0x50, 0x60, 0xf0, 255], [0x60, 0xd0, 0x70, 255], [0xd0, 0x60, 0xc0, 255], [0x40, 0xc0, 0xf0, 255],
];

fn state(count: usize) -> TaskbarState {
    let items = (0..count)
        .map(|i| {
            // Every fourth app is pinned but closed; the second has two windows.
            let windows = if i % 4 == 3 { 0 } else { 1 + usize::from(i == 1) };
            TaskItem {
                id: format!("app{i}"),
                target: format!(r"C:\Apps\App{i}.exe"),
                name: format!("App {i}"),
                pinned: i < 4,
                windows: (0..windows)
                    .map(|w| TaskWindow {
                        hwnd: (i * 10 + w + 1) as u64,
                        title: format!("Document {w} with a rather long title - App {i}"),
                        monitor: "D".into(),
                        focused: i == 0 && w == 0,
                        ..Default::default()
                    })
                    .collect(),
                badge: [0, 3, 0, 0, 128][i % 5],
                icon: Some(SharedBitmap::new((16, 16, COLORS[i % COLORS.len()].repeat(256)))),
            }
        })
        .collect();
    TaskbarState { items, ..Default::default() }
}

fn with_target(w: f32, h: f32, name: &str, draw: impl FnOnce(&ID2D1DeviceContext, &FontEngine) -> Result<()>) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let fonts = FontEngine::new()?;
        let bitmap = wic.CreateBitmap(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let dc: ID2D1DeviceContext = target.cast()?;
        dc.BeginDraw();
        let result = draw(&dc, &fonts);
        dc.EndDraw(None, None)?;
        result?;
        if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            bitmap.CopyPixels(std::ptr::null(), w as u32 * 4, &mut pixels)?;
            crate::write_png(&std::path::Path::new(&dir).join(name), w as u32, h as u32, &pixels);
        }
    }
    Ok(())
}

fn snapshot<'a>(config: &'a ShellConfig, palette: &'a M3DarkPalette, tasks: &'a TaskbarState, base: &'a Base) -> RenderSnapshot<'a> {
    RenderSnapshot {
        palette, wall_luminance: 0.18, config, motionwm: &base.0, audio: &base.1, media: &base.2, network: &base.3,
        bluetooth: &base.4, battery: &base.5, lock_keys: &base.6, keyboard_layout: &base.7, weather: &base.8, gauges: &base.9,
        notifications: &[], tray_icons: &[], tasks, active_icon: None, active_preview: None, brightness_pct: 0.5, wifi_radio: None,
        keep_awake: false, startup_enabled: false, wifi: &base.10, bluetooth_devices: &[], lyrics: None, spectrum: &[],
    }
}

type Base = (
    caelestia_core::motionwm::MotionWmState, AudioState, MediaState, NetworkState, BluetoothState, BatteryState,
    LockKeysState, KeyboardLayoutState, WeatherState, SysGaugesState, caelestia_core::devices::WifiList,
);

/// Checks one bar and returns how many app buttons it shows and how many it folds away.
fn check_bar(config: &ShellConfig, tasks: &TaskbarState, w: f32, h: f32, name: &str) -> Result<(usize, usize)> {
    let palette = M3DarkPalette::caelestia_default();
    let base = Base::default();
    let mut layers = BarLayers::default();
    let mut hits = Vec::new();
    with_target(w, h, name, |dc, fonts| {
        draw_bar_for_position(
            dc, POINT::default(), fonts, &RenderCache::default(), &snapshot(config, &palette, tasks, &base), "D", w, h, 1.,
            false, &config.bar.modules, &mut WorkspaceTrailAnim::new(), Some(&mut layers), &mut hits,
        )
    })?;
    assert_eq!(hits.len(), layers.highlights.len(), "{name}: every hit needs its own highlight");
    let horizontal = config.bar.bar_position().is_horizontal();
    let span = |r: RectF| if horizontal { (r.x, r.right()) } else { (r.y, r.bottom()) };
    let mut spans: Vec<_> = hits.iter().map(|hit| span(hit.rect)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in spans.windows(2) {
        assert!(pair[0].1 <= pair[1].0 + 1.0, "{name}: overlapping hits {pair:?}");
    }
    assert!(spans.iter().all(|s| s.0 >= 0. && s.1 <= if horizontal { w } else { h }), "{name}: hit off the bar");
    assert!(hits.iter().any(|h| matches!(h.action, BarHitAction::Power)), "{name}: app buttons pushed out the power button");
    let shown = hits.iter().filter(|h| matches!(h.action, BarHitAction::Task(_))).count();
    let folded = hits.iter().find_map(|h| match &h.action { BarHitAction::TaskOverflow(ids) => Some(ids.len()), _ => None }).unwrap_or(0);
    let mut ids: Vec<&String> = hits.iter().flat_map(|h| match &h.action {
        BarHitAction::Task(id) => std::slice::from_ref(id),
        BarHitAction::TaskOverflow(ids) => ids.as_slice(),
        _ => &[],
    }).collect();
    let mut expected: Vec<&String> = tasks.items.iter().map(|item| &item.id).collect();
    ids.sort();
    expected.sort();
    assert_eq!(ids, expected, "{name}: an app is neither on the bar nor in the popup");
    Ok((shown, folded))
}

#[test]
fn app_buttons_fit_every_bar_style_and_edge() -> Result<()> {
    let mut config = ShellConfig::default();
    Setting::ApplyPreset("taskbar").apply_fields(&mut config);
    config.taskbar.max_items = 30;
    for style in [BarStyle::Frame, BarStyle::Island, BarStyle::Floating, BarStyle::Edge, BarStyle::Islands, BarStyle::Pills, BarStyle::Notch] {
        for pos in [BarPosition::Bottom, BarPosition::Left] {
            config.bar.style = style.as_str().into();
            config.bar.position = pos.as_str().into();
            let (w, h) = if pos.is_horizontal() { (1280., 48.) } else { (60., 900.) };
            for count in [0, 5, 30] {
                for labels in [false, true] {
                    config.taskbar.show_labels = labels;
                    let name = format!("tasks_{}_{}_{count}{}.png", pos.as_str(), style.as_str(), if labels { "_labels" } else { "" });
                    let (shown, folded) = check_bar(&config, &state(count), w, h, &name)?;
                    if count == 5 {
                        assert_eq!((shown, folded), (5, 0), "{name}");
                    }
                }
            }
        }
    }
    config.taskbar.max_items = 4;
    config.taskbar.show_labels = false;
    assert_eq!(check_bar(&config, &state(9), 60., 900., "tasks_capped.png")?, (3, 6));
    Ok(())
}

#[test]
fn a_dragged_button_keeps_its_slot_and_every_hit() -> Result<()> {
    let mut config = ShellConfig::default();
    Setting::ApplyPreset("taskbar").apply_fields(&mut config);
    for (pos, w, h) in [("bottom", 1280., 48.), ("left", 60., 900.)] {
        config.bar.position = pos.into();
        // Also far past either end, where the button stops at the edge of the strip.
        for (name, start) in [("mid", 600.), ("before", -500.), ("after", 5000.)] {
            let mut tasks = state(5);
            tasks.drag = Some(TaskDrag { id: "app1".into(), device: "D".into(), start });
            assert_eq!(check_bar(&config, &tasks, w, h, &format!("tasks_drag_{pos}_{name}.png"))?, (5, 0));
        }
    }
    Ok(())
}

/// Bar and popup as one piece, drawn flat. The live version uses the same outline as its clip.
#[test]
fn joined_popups_line_up_with_the_bar() -> Result<()> {
    use caelestia_core::geometry::{build_attached_path, PathCmd};
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows_numerics::Vector2;
    let mut config = ShellConfig::default();
    Setting::ApplyPreset("taskbar").apply_fields(&mut config);
    assert!(config.bar.popups_connect());
    let palette = M3DarkPalette::caelestia_default();
    let base = Base::default();
    let mut tasks = state(8);
    tasks.popout = Some(TaskPopout::App("app1".into()));
    let content = PopoutContent { task_rows: 2, task_actions: true, ..Default::default() };
    let (pw, ph) = popout_size(PopoutKind::Tasks, content);
    let (w, bar, h) = (1280f32, 48f32, ph + 48. + 30.);
    for (name, x, gaps) in [("joined_popup.png", (w - pw) * 0.5, (400., 400.)), ("joined_popup_left.png", 0., (0., 900.)), ("joined_popup_right.png", w - pw, (900., 0.))] {
    with_target(w, h, name, |dc, fonts| unsafe {
        // Same surface colour for both, as the shared tint brush gives.
        let fill = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.08, g: 0.07, b: 0.10, a: 1. }, None)?;
        dc.FillRectangle(&D2D_RECT_F { left: 0., top: h - bar, right: w, bottom: h }, &fill);
        let outline = build_attached_path(BarPosition::Bottom, pw, ph, gaps, 20., 28.);
        let path = dc.GetFactory()?.CreatePathGeometry()?;
        let sink = path.Open()?;
        let (ox, oy) = (x - outline.before, h - bar - ph - outline.rise);
        for cmd in outline.path {
            match cmd {
                PathCmd::BeginOuter(p) | PathCmd::BeginCutout(p) => sink.BeginFigure(Vector2::new(ox + p.x, oy + p.y), D2D1_FIGURE_BEGIN_FILLED),
                PathCmd::LineTo(p) => sink.AddLine(Vector2::new(ox + p.x, oy + p.y)),
                PathCmd::ArcTo { end, radius, clockwise } => sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: Vector2::new(ox + end.x, oy + end.y),
                    size: D2D_SIZE_F { width: radius, height: radius },
                    rotationAngle: 0.,
                    sweepDirection: if clockwise { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                    arcSize: D2D1_ARC_SIZE_SMALL,
                }),
                PathCmd::EndClosed => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
            }
        }
        sink.Close()?;
        dc.FillGeometry(&path, &fill, None);
        let _ = fonts;
        Ok(())
    })?;
    }
    // The popup itself must not paint an outline that would show as a seam.
    let count = |config: &ShellConfig| -> Result<Vec<u8>> {
        let snap = snapshot(config, &palette, &tasks, &base);
        pixels(pw, ph, |dc, fonts| {
            draw_popout_panel(
                dc, POINT::default(), fonts, &RenderCache::default(), &snap, PopoutKind::Tasks, pw, ph, 1., None, 1.,
                Hover::default(), &mut Vec::new(),
            )
        })
    };
    let edge = |px: &[u8]| px[((ph as usize - 1) * pw as usize + pw as usize / 2) * 4 + 3];
    assert_eq!(edge(&count(&config)?), 0);
    config.bar.connected_popups = false;
    assert!(edge(&count(&config)?) > 0);
    Ok(())
}

fn pixels(w: f32, h: f32, draw: impl FnOnce(&ID2D1DeviceContext, &FontEngine) -> Result<()>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let bitmap = wic.CreateBitmap(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let dc: ID2D1DeviceContext = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?.cast()?;
        dc.BeginDraw();
        let result = draw(&dc, &FontEngine::new()?);
        dc.EndDraw(None, None)?;
        result?;
        out.resize(w as usize * h as usize * 4, 0);
        bitmap.CopyPixels(std::ptr::null(), w as u32 * 4, &mut out)?;
    }
    Ok(out)
}

/// Runs every new motion against the real compositor, in a window that is never shown.
#[test]
#[ignore = "requires Windows desktop composition and a D3D11 adapter"]
fn hidden_compositor_dock_popup_and_auto_hide() -> Result<()> {
    use super::compositor::{AttachedPanel, DockMotion, GraphicsEngine, MonitorVisualTree};
    use caelestia_core::geometry::{FrameGeometrySpec, PanelProtrusion};
    use windows::Win32::{System::WinRT::*, UI::WindowsAndMessaging::*};
    use windows::core::w;
    let palette = M3DarkPalette::caelestia_default();
    let base = Base::default();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;
        let gfx = GraphicsEngine::new()?;
        let fonts = FontEngine::new()?;
        for side in [BarPosition::Bottom, BarPosition::Top, BarPosition::Left, BarPosition::Right] {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, w!("STATIC"), w!("Test"), WS_POPUP, 0, 0, 1280, 900, None, None, None, None,
            )?;
            let mut config = ShellConfig::default();
            Setting::ApplyPreset("taskbar").apply_fields(&mut config);
            config.bar.position = side.as_str().into();
            let horizontal = side.is_horizontal();
            let (bw, bh) = if horizontal { (1280, 48) } else { (48, 900) };
            let origin = match side {
                BarPosition::Bottom => (0., 852.),
                BarPosition::Right => (1232., 0.),
                _ => (0., 0.),
            };
            let none = PanelProtrusion::default();
            let spec = FrameGeometrySpec {
                width: 1280., height: 900., bar_side: side, bar_w: 48., border_t: 0., inner_r: 20., fillet_r: 20., panel_r: 28.,
                top_panel: none, left_panel: none, right_panel: none, bottom_panel: none,
            };
            let mut tree = MonitorVisualTree::new(
                &gfx, hwnd, 1280, 900, 48, 22., palette.surface, &spec, Some(RectF::new(0., 0., bw as f32, bh as f32)),
            )?;
            tree.ensure_bar_size(bw, bh)?;
            tree.set_bar_placement(windows_numerics::Vector2::new(origin.0, origin.1), horizontal)?;
            let cache = RenderCache::default();
            let mut tasks = state(6);
            // Reordering and closing an app must keep the icons of the others.
            for round in 0..3 {
                if round == 1 { tasks.items.swap(0, 3); }
                if round == 2 { tasks.items.pop(); }
                let snap = snapshot(&config, &palette, &tasks, &base);
                cache.begin_dock();
                tree.draw_bar_with(&fonts, |dc, off, layers| {
                    draw_bar_for_position(
                        dc, off, &fonts, &cache, &snap, "D", bw as f32, bh as f32, 1., false, &config.bar.modules,
                        &mut WorkspaceTrailAnim::new(), Some(layers), &mut Vec::new(),
                    )
                })?;
                let icons = cache.take_dock();
                assert_eq!(icons.len(), tasks.items.len(), "{side:?}");
                let mut painted = 0;
                tree.set_dock(&gfx, icons.clone(), DockLook::of(&snap), config.taskbar.hover_zoom, horizontal, |dc, off, icon, dst| {
                    painted += 1;
                    paint_dock_icon(dc, off, &fonts, &cache, &snap, icon, dst)
                })?;
                assert_eq!(painted, if round == 0 { 6 } else { 0 }, "{side:?}: icons repaint only when they change");
                if round == 2 {
                    // Another theme, or badges turned off, is a change as well.
                    let light = M3DarkPalette::light();
                    let mut plain = config.clone();
                    plain.taskbar.show_badges = false;
                    for (config, palette) in [(&config, &light), (&plain, &light), (&config, &palette)] {
                        let snap = snapshot(config, palette, &tasks, &base);
                        painted = 0;
                        tree.set_dock(&gfx, icons.clone(), DockLook::of(&snap), config.taskbar.hover_zoom, horizontal, |dc, off, icon, dst| {
                            painted += 1;
                            paint_dock_icon(dc, off, &fonts, &cache, &snap, icon, dst)
                        })?;
                        assert_eq!(painted, tasks.items.len(), "{side:?}: a new look repaints every icon");
                    }
                }
                let mut frames = 0;
                while tree.move_dock(side, &DockMotion { pointer: 600., amount: 1., zoom: 1.35, dt: 1. / 60., jumps: &[("app0".into(), 9.)] })? {
                    gfx.commit()?;
                    frames += 1;
                    assert!(frames < 90, "{side:?}: icons never settle");
                }
                assert_eq!(frames > 0, round > 0, "{side:?}: only moved icons glide");
            }
            // Slightly past the end too, where the spring overshoots.
            for step in (0..=21).chain((0..21).rev()) {
                let depth = 260. * step as f32 / 20.;
                let (region, content) = match side {
                    BarPosition::Bottom => (RectF::new(400., 852. - depth, 316., depth), RectF::new(400., 852. - depth, 316., 260.)),
                    BarPosition::Top => (RectF::new(400., 48., 316., depth), RectF::new(400., 48. + depth - 260., 316., 260.)),
                    BarPosition::Left => (RectF::new(48., 300., depth, 316.), RectF::new(48. + depth - 260., 300., 260., 316.)),
                    BarPosition::Right => (RectF::new(1232. - depth, 300., depth, 316.), RectF::new(1232. - depth, 300., 260., 316.)),
                };
                tree.set_attached_panel(&gfx, &AttachedPanel { side, region, content, gaps: if step % 2 == 0 { (300., 300.) } else { (0., 300.) } }, 1., 20., 28.)?;
                // The first paint comes right after this, also while nothing shows yet.
                assert!(tree.panel_size.0 as f32 >= content.w && tree.panel_size.1 as f32 >= content.h, "{side:?} step {step}");
                let away = depth / 260. * 54.;
                let (dx, dy) = match side {
                    BarPosition::Left => (-away, 0.),
                    BarPosition::Right => (away, 0.),
                    BarPosition::Top => (0., -away),
                    BarPosition::Bottom => (0., away),
                };
                tree.set_bar_placement(windows_numerics::Vector2::new(origin.0 + dx, origin.1 + dy), horizontal)?;
                gfx.commit()?;
            }
            // And back to a floating card, as when the style changes.
            tree.set_floating_panel_bounds(Some(RectF::new(10., 10., 300., 200.)), 1., 1., 1., (0., 1.), 28.)?;
            gfx.commit()?;
            drop(tree);
            DestroyWindow(hwnd)?;
        }
    }
    Ok(())
}

#[test]
fn the_calendar_popup_has_working_month_buttons() -> Result<()> {
    let palette = M3DarkPalette::caelestia_default();
    let (config, base, tasks) = (ShellConfig::default(), Base::default(), TaskbarState::default());
    let (w, h) = popout_size(PopoutKind::Calendar, PopoutContent::default());
    for offset in [0, 1, -13] {
        let mut hits = Vec::new();
        with_target(w, h, &format!("calendar_{offset}.png"), |dc, fonts| {
            draw_calendar_panel(dc, POINT::default(), fonts, &snapshot(&config, &palette, &tasks, &base), w, h, 1., offset, None, &mut hits)
        })?;
        let actions: Vec<_> = hits.iter().map(|hit| hit.action.clone()).collect();
        assert_eq!(actions, [PanelClickAction::CalendarPrev, PanelClickAction::CalendarToday, PanelClickAction::CalendarNext]);
        assert!(hits.iter().all(|hit| hit.rect.x >= 0. && hit.rect.right() <= w));
    }
    Ok(())
}

#[test]
fn the_sound_popup_gives_every_app_its_own_controls() -> Result<()> {
    let palette = M3DarkPalette::caelestia_default();
    let (config, mut base, tasks) = (ShellConfig::default(), Base::default(), TaskbarState::default());
    let output = |name: &str, active| AudioOutput { id: name.into(), name: name.into(), detail: "Sample device".into(), form: 1, active };
    for (count, rows) in [(None, 0), (Some(0), 1), (Some(3), 3), (Some(12), 8)] {
        base.1 = AudioState {
            volume: 0.8, mic_volume: 0.6, outputs: vec![output("Headset", true), output("Speakers", false)],
            apps: count.map(|n| (0..n).map(|i| AudioApp {
                key: format!("app{i}"), name: format!("App {i}"), volume: 1. - i as f32 * 0.08, muted: i == 1, playing: i == 0 || i == 11,
                icon: Some(SharedBitmap::new((16, 16, COLORS[i % COLORS.len()].repeat(256)))), ..Default::default()
            }).collect()),
            ..Default::default()
        };
        assert_eq!(audio_app_rows(&base.1), rows);
        let content = PopoutContent { audio_outputs: 2, audio_apps: rows, ..Default::default() };
        let (w, h) = popout_size(PopoutKind::Audio, content);
        let mut hits = Vec::new();
        with_target(w, h, &format!("sound_{}.png", count.map_or("closed".into(), |n| n.to_string())), |dc, fonts| draw_popout_panel(
            dc, POINT::default(), fonts, &RenderCache::default(), &snapshot(&config, &palette, &tasks, &base), PopoutKind::Audio, w, h, 1., None, 1.,
            Hover::default(), &mut hits,
        ))?;
        let sliders: Vec<_> = hits.iter().filter_map(|hit| match &hit.action { PanelClickAction::AppSetVolume(key) => Some(key.as_str()), _ => None }).collect();
        assert_eq!(sliders.len(), count.unwrap_or(0).min(8));
        assert!(count != Some(12) || sliders.contains(&"app11"), "an app that plays must not be left out");
        for (i, a) in hits.iter().enumerate() {
            assert!(a.rect.y >= 0. && a.rect.bottom() <= h && a.rect.right() <= w, "{:?} outside", a.action);
            for b in &hits[i + 1..] {
                let (r, q) = (a.rect, b.rect);
                let apart = r.right() <= q.x + 0.5 || q.right() <= r.x + 0.5 || r.bottom() <= q.y + 0.5 || q.bottom() <= r.y + 0.5;
                assert!(apart, "{:?} overlaps {:?}", a.action, b.action);
            }
        }
    }
    Ok(())
}

#[test]
fn scrolling_the_sound_popup_reaches_every_app() -> Result<()> {
    let palette = M3DarkPalette::caelestia_default();
    let (config, mut base, tasks) = (ShellConfig::default(), Base::default(), TaskbarState::default());
    let apps = |n: usize| Some((0..n).map(|i| AudioApp { key: format!("app{i}"), name: format!("App {i}"), playing: true, ..Default::default() }).collect());
    base.1 = AudioState { apps: apps(12), ..Default::default() };
    let (w, h) = popout_size(PopoutKind::Audio, PopoutContent { audio_apps: audio_app_rows(&base.1), ..Default::default() });
    let mut seen = std::collections::BTreeSet::new();
    assert!(!scroll_audio_apps(&mut base.1, -1));
    loop {
        let mut hits = Vec::new();
        with_target(w, h, &format!("sound_scrolled_{}.png", base.1.apps_first), |dc, fonts| draw_popout_panel(
            dc, POINT::default(), fonts, &RenderCache::default(), &snapshot(&config, &palette, &tasks, &base), PopoutKind::Audio, w, h, 1., None, 1.,
            Hover::default(), &mut hits,
        ))?;
        let keys: Vec<_> = hits.iter().filter_map(|hit| match &hit.action { PanelClickAction::AppSetVolume(key) => Some(key.clone()), _ => None }).collect();
        assert_eq!(keys.len(), 8);
        seen.extend(keys);
        if !scroll_audio_apps(&mut base.1, 1) { break; }
    }
    assert_eq!((seen.len(), base.1.apps_first), (12, 4));
    base.1.apps = apps(3);
    assert!(scroll_audio_apps(&mut base.1, 0) && base.1.apps_first == 0, "fewer apps pull the list back");
    Ok(())
}

#[test]
fn every_linux_logo_has_ink_in_the_middle_of_its_box() -> Result<()> {
    use caelestia_core::config::LogoStyle;
    let palette = M3DarkPalette::caelestia_default();
    let (base, tasks) = (Base::default(), TaskbarState::default());
    for id in ["tux", "arch", "debian", "ubuntu", "fedora", "nixos", "mint", "manjaro", "opensuse", "hyprland"] {
        assert!(LogoStyle::parse(id).distro().is_some(), "{id}");
        let mut config = ShellConfig::default();
        Setting::ApplyPreset("taskbar").apply_fields(&mut config);
        config.bar.logo_style = id.into();
        config.bar.modules = vec!["logo".into(), "spacer".into()];
        // Alone on the bar, so every painted pixel at the left belongs to the logo.
        let px = pixels(200., 48., |dc, fonts| draw_bar_for_position(
            dc, POINT::default(), fonts, &RenderCache::default(), &snapshot(&config, &palette, &tasks, &base), "D", 200., 48., 1., false,
            &config.bar.modules, &mut WorkspaceTrailAnim::new(), Some(&mut BarLayers::default()), &mut Vec::new(),
        ))?;
        let ink: Vec<(usize, usize)> = (0..48).flat_map(|y| (0..60).map(move |x| (x, y))).filter(|(x, y)| px[(y * 200 + x) * 4 + 3] > 90).collect();
        let span = |v: Vec<usize>| (*v.iter().min().unwrap() as f32, *v.iter().max().unwrap() as f32);
        let ((x0, x1), (y0, y1)) = (span(ink.iter().map(|p| p.0).collect()), span(ink.iter().map(|p| p.1).collect()));
        assert!((x1 - x0).max(y1 - y0) >= 17., "{id}: too small");
        assert!(((x0 + x1) * 0.5 - 27.5).abs() < 1.6 && ((y0 + y1) * 0.5 - 23.5).abs() < 1.6, "{id}: off center at {x0}..{x1}, {y0}..{y1}");
    }
    Ok(())
}

#[test]
fn the_fetch_card_and_launcher_render() -> Result<()> {
    use super::dashboard::Dashboard;
    use caelestia_core::launcher::{AppEntry, LauncherState};
    use launcher::{draw_launcher, LauncherLayout, LAUNCHER_HEIGHT};
    let palette = M3DarkPalette::caelestia_default();
    let mut base = Base::default();
    base.9 = SysGaugesState {
        cpu_name: "11th Gen Intel(R) Core(TM) i5-11400F @ 2.60GHz".into(), gpu_name: "NVIDIA GeForce RTX 5060 Ti".into(), uptime_secs: 17520, ..Default::default()
    };
    let tasks = TaskbarState::default();
    let mut config = ShellConfig::default();
    config.appearance.profile_style = "fetch".into();
    for logo in ["arch", "hyprland", "windows", "blackhole"] {
        config.bar.logo_style = logo.into();
        let dash = Dashboard::new(1280., 900., 1., 1130.);
        let (w, h) = dash.size();
        let mut hits = Vec::new();
        with_target(w, h, &format!("fetch_{logo}.png"), |dc, fonts| draw_dashboard_panel(
            dc, POINT::default(), 0, fonts, &snapshot(&config, &palette, &tasks, &base), &dash, &RenderCache::default(), &PlaybackMotion::new(false),
            0, 0., 0., 14., 38., 41., 27., None, &mut hits,
        ))?;
        assert!(hits.iter().any(|hit| matches!(hit.action, PanelClickAction::SettingsPage)), "the logo still opens the settings");
    }
    let apps: Vec<AppEntry> = ["Firefox", "Files", "Visual Studio Code", "Spotify", "Steam", "Terminal", "Discord", "Blender", "Calculator", "Paint"]
        .iter().enumerate().map(|(i, name)| AppEntry { name: name.to_string(), path: format!("app{i}"), launch_count: 0 }).collect();
    let icons = (0..10).map(|i| (format!("app{i}"), Some(SharedBitmap::new((16, 16, COLORS[i % COLORS.len()].repeat(256)))))).collect();
    for (name, query, loading) in [("all", "", false), ("typed", "st", false), ("long", "a very long command line that does not fit into the field of the launcher at all", false), ("loading", "", true)] {
        let mut state = LauncherState { query: query.into(), ..Default::default() };
        state.refresh(if loading { &[] } else { &apps });
        let layout = LauncherLayout::new(1.);
        assert_eq!(layout.height(100), LAUNCHER_HEIGHT);
        assert!(layout.height(0) == layout.height(1) && layout.height(1) < layout.height(2));
        let mut cursor = 0.;
        with_target(layout.width, layout.picture_height(), &format!("launcher_{name}.png"), |dc, fonts| {
            cursor = draw_launcher(dc, POINT::default(), fonts, &RenderCache::default(), &palette, &state, &icons, loading, &layout)?;
            Ok(())
        })?;
        assert!(cursor >= 50. && cursor < layout.width - 16., "{name}: cursor at {cursor}");
    }
    Ok(())
}

#[test]
fn icon_position_moves_the_buttons() -> Result<()> {
    let mut config = ShellConfig::default();
    Setting::ApplyPreset("taskbar").apply_fields(&mut config);
    check_bar(&config, &state(5), 1280., 48., "tasks_place_center.png")?;
    Setting::TasksCentered(false).apply_fields(&mut config);
    check_bar(&config, &state(5), 1280., 48., "tasks_place_left.png")?;
    Ok(())
}

#[test]
fn every_running_mark_renders() -> Result<()> {
    let mut config = ShellConfig::default();
    Setting::ApplyPreset("taskbar").apply_fields(&mut config);
    for mark in ["dot", "line", "pill", "none"] {
        config.taskbar.indicator = mark.into();
        check_bar(&config, &state(8), 1280., 48., &format!("tasks_mark_{mark}.png"))?;
    }
    Ok(())
}

#[test]
fn the_popup_has_a_target_for_every_window_and_action() -> Result<()> {
    let config = ShellConfig::default();
    let palette = M3DarkPalette::caelestia_default();
    let base = Base::default();
    let overflow = TaskPopout::Overflow((0..12).map(|i| format!("app{i}")).collect());
    let cases = [
        ("one_window", TaskPopout::App("app0".into()), 2 + 1 + 3),
        ("two_windows", TaskPopout::App("app1".into()), 4 + 3),
        ("closed", TaskPopout::App("app3".into()), 2),
        ("overflow", overflow, 12),
        ("long_overflow", TaskPopout::Overflow((0..30).map(|i| format!("app{i}")).collect()), POPOUT_ROWS),
    ];
    for (name, popout, expected) in cases {
        let mut tasks = state(30);
        tasks.popout = Some(popout);
        tasks.scroll_popout(99);
        let content = PopoutContent {
            task_rows: tasks.popout_rows(),
            task_preview: tasks.popout_preview().is_some(),
            task_actions: matches!(tasks.popout, Some(TaskPopout::App(_))),
            ..Default::default()
        };
        let (w, h) = popout_size(PopoutKind::Tasks, content);
        let mut hits = Vec::new();
        with_target(w, h, &format!("tasks_popup_{name}.png"), |dc, fonts| {
            draw_popout_panel(
                dc, POINT::default(), fonts, &RenderCache::default(), &snapshot(&config, &palette, &tasks, &base),
                PopoutKind::Tasks, w, h, 1., None, 1., Hover::default(), &mut hits,
            )
        })?;
        assert_eq!(hits.len(), expected, "{name}");
        if name == "two_windows" {
            use PanelClickAction::*;
            let actions: Vec<_> = hits.iter().map(|hit| hit.action.clone()).collect();
            let target = tasks.items[1].target.clone();
            assert_eq!(actions, [
                TaskFocus(11), TaskClose(11), TaskFocus(12), TaskClose(12),
                TaskLaunch(target.clone()), TaskPin(target), TaskCloseAll("app1".into()),
            ]);
        }
        if name == "long_overflow" {
            assert!(matches!(&hits.last().unwrap().action, PanelClickAction::TaskActivate(id) if id == "app29"), "the last app can be reached");
        }
        for (i, hit) in hits.iter().enumerate() {
            assert!(hit.rect.x >= 0. && hit.rect.right() <= w && hit.rect.bottom() <= h, "{name}: hit {i} outside");
            for other in &hits[i + 1..] {
                let (a, b) = (hit.rect, other.rect);
                let apart = a.right() <= b.x + 0.5 || b.right() <= a.x + 0.5 || a.bottom() <= b.y + 0.5 || b.bottom() <= a.y + 0.5;
                assert!(apart, "{name}: {:?} overlaps {:?}", hit.action, other.action);
            }
        }
    }
    Ok(())
}
