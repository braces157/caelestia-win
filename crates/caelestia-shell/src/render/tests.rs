//! Render the actual Direct2D UI without installing an AppBar or taking over the tray.
use super::{dashboard::Dashboard, draw::*, fonts::FontEngine};
use caelestia_core::{anim::WorkspaceTrailAnim, color::M3DarkPalette, config::ShellConfig, state::*};
use windows::Win32::{
    Foundation::POINT,
    Graphics::{Direct2D::*, Imaging::*},
    System::Com::*,
};
use windows::core::{Interface, Result};

#[test]
fn render_shell() -> Result<()> {
    let config = ShellConfig::default();
    let palette = M3DarkPalette::caelestia_default();
    let light = M3DarkPalette::light();
    let mut snap = RenderSnapshot {
        palette: &palette,
        wall_luminance: 0.18,
        config: &config,
        glaze: &Default::default(),
        audio: &AudioState { volume: 0.65, mic_volume: 0.43, device_name: "Speakers".into(), ..Default::default() },
        media: &MediaState {
            active: true,
            playing: true,
            timeline: Some(MediaTimeline {
                position: 93.,
                duration: 245.,
                rate: 0.,
                sampled_at: std::time::Instant::now(),
            }),
            title: "The Moon and the Tides".into(),
            artist: "Island Radio".into(),
            ..Default::default()
        },
        network: &Default::default(),
        bluetooth: &Default::default(),
        battery: &Default::default(),
        lock_keys: &Default::default(),
        weather: &WeatherState {
            loaded: true,
            temp_c: 24.0,
            description: "Clear sky".into(),
            city: "Bangkok".into(),
            feels_like_c: 26.,
            humidity_pct: 82,
            wind_kph: 8.,
            forecast: ["Today", "Tomorrow", "Mon", "Tue", "Wed"]
                .into_iter()
                .enumerate()
                .map(|(i, day)| ForecastDay {
                    day_label: day.into(),
                    wmo_code: [0, 1, 3, 61, 2][i],
                    temp_max_c: 29. + i as f32,
                    temp_min_c: 22. + i as f32,
                    rain_prob_pct: [0, 59, 84, 100, 33][i],
                })
                .collect(),
            ..Default::default()
        },
        gauges: &SysGaugesState {
            cpu_name: "Intel Core i7".into(),
            gpu_name: "NVIDIA GeForce RTX".into(),
            uptime_secs: 6432,
            ram_used_gb: 9.8,
            ram_total_gb: 32.,
            disk_used_gb: 245.,
            disk_total_gb: 500.,
            ..Default::default()
        },
        notifications: &[],
        tray_icons: &[],
        active_icon: None,
        active_preview: None,
        brightness_pct: 0.6,
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let fonts = FontEngine::new()?;
        assert!(profile_pixels().is_none(), "offscreen renders must not load a personal portrait");
        if let Some(path) = std::env::var_os("SHELL_DEMO_PATH") {
            export_demo(&wic, &factory, &fonts, &snap, std::path::Path::new(&path))?;
        }
        let dash = (0, 0); // Use the selected page’s measured size.
        let idle_media = MediaState::default();
        let long_track = MediaState {
            title: "The Moon and the Tides (Live at the Island Radio Summer Festival, Extended Session)".into(),
            ..snap.media.clone()
        };
        let with_art = MediaState {
            art_bgra: Some(SharedBitmap::new((32, 32, [0x80, 0x41, 0x7f, 0xff].repeat(32 * 32)))),
            ..snap.media.clone()
        };
        let mut desktop = caelestia_core::glazewm::GlazeState::default();
        let monitor = |apps: &[&[&str]], active| caelestia_core::glazewm::GlazeMonitorState {
            active_workspace_idx: active,
            workspaces: apps.iter().enumerate().map(|(i, names)| caelestia_core::glazewm::GlazeWorkspace {
                name: (i + 1).to_string(),
                window_count: names.len(),
                window_processes: names.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }).collect(),
            ..Default::default()
        };
        desktop.monitors.insert("full".into(), monitor(&[&["chrome"], &[], &["T3 Code"], &["ChatGPT"]], 2));
        desktop.monitors.insert("compact".into(), monitor(&[&["Spotify"], &["Antigravity"], &["Discord"], &[]], 1));
        desktop.monitors.insert("stack".into(), monitor(&[
            &["chrome", "pwsh"], &[], &["T3 Code", "Spotify", "Discord", "explorer", "steam", "chrome"], &["ChatGPT"],
        ], 2));
        desktop.focused_window = Some(caelestia_core::glazewm::GlazeWindow {
            title: "Weekend forecast".into(),
            process_name: "Weather".into(),
            handle: 42,
            class_name: "InternalWindowClass".into(),
            ..Default::default()
        });
        // Optionally exercise a real executable's icon without starting the application.
        let icon_bgra = std::env::var("SHELL_RENDER_ICON_EXE").ok().map(|path| {
            let mut source = [0u16; 260];
            let utf16: Vec<_> = path.encode_utf16().collect();
            source[..utf16.len()].copy_from_slice(&utf16);
            desktop.focused_window.as_mut().unwrap().process_name =
                std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
            let image = crate::services::system::executable_icon(&source).expect("application icon");
            assert_eq!((image.0, image.1), (256, 256));
            assert!(image.2.chunks_exact(4).any(|p| p[3] != 0));
            SharedBitmap::new(image)
        });
        let test_logo = SharedBitmap::new((16, 16, [20, 200, 90, 255].repeat(256)));
        let stored_preview = std::cell::OnceCell::new();
        let notices = ["Calendar", "Music", "Messages"].map(|name| NotificationItem {
            id: 1,
            app_name: name.into(),
            time_label: "12:38".into(),
            title: match name {
                "Calendar" => "Design review",
                "Music" => "New release",
                _ => "Alex",
            }
            .into(),
            body: match name {
                "Calendar" => "Starts in 10 minutes",
                "Music" => "The new album is available in your library.",
                _ => "See you at the studio.",
            }
            .into(),
        });
        let rainy = WeatherState {
            night: true,
            city: "Ho Chi Minh City".into(),
            description: "Partly cloudy".into(),
            wmo_code: 2,
            humidity_pct: 93,
            wind_kph: 1.,
            feels_like_c: 30.,
            ..snap.weather.clone()
        };
        let traffic = SysGaugesState {
            cpu_name: "Intel(R) Core(TM) Ultra 5 225H".into(),
            gpu_name: "Intel Arc 130T GPU (16GB)".into(),
            net_down_bps: 6_080_000.,
            net_up_bps: 113_664.,
            net_down_hist: vec![0., 0., 0., 0., 0., 0., 0., 0., 3_800_000., 0., 0., 0., 15_600_000., 6_080_000.],
            net_up_hist: vec![0., 0., 0., 0., 0., 0., 0., 0., 170_000., 0., 0., 0., 360_000., 113_664.],
            ..snap.gauges.clone()
        };
        let unavailable = WeatherState { unavailable: true, ..Default::default() };
        let cold = WeatherState {
            temp_c: -14.5, feels_like_c: -22., wind_kph: 109., humidity_pct: 100,
            city: "Saint-Jean-sur-Richelieu".into(), description: "Snow showers".into(), wmo_code: 85,
            forecast: snap.weather.forecast.iter().map(|day| ForecastDay {
                temp_min_c: -19., temp_max_c: -12., wmo_code: 85, ..day.clone()
            }).collect(),
            ..snap.weather.clone()
        };
        let connected =
            NetworkState { connected: true, ssid: "Studio Wi-Fi".into(), signal_pct: 87, ..Default::default() };
        let long_network = NetworkState {
            connected: true,
            ssid: "Studio · Conference floor · Guest wireless network".into(),
            signal_pct: 100,
            ..Default::default()
        };
        let paused = MediaState { playing: false, ..snap.media.clone() };
        let initial_media = snap.media;
        let mut tray = Vec::new();
        for i in 0..14 {
            tray.push(TrayIconInfo {
                hwnd: 0,
                uid: i,
                pid: 0,
                callback_msg: 0,
                version: 0,
                tooltip: "Sound settings".into(),
                hidden: false,
                icon_bgra: Some(SharedBitmap::new((16, 16, [160, 118, 180, 255].repeat(256)))),
            });
        }
        let mut changed = tray.clone();
        changed[0].tooltip = "New tooltip".into();
        changed[4].icon_bgra = Some(SharedBitmap::new((1, 1, vec![0; 4])));
        assert!(!tray_bar_changed(&tray, &changed));
        assert!(!tray_bar_changed(&tray, &changed[..5]));
        assert!(tray_bar_changed(&tray, &changed[..4]));
        changed.swap(0, 4);
        assert!(tray_bar_changed(&tray, &changed));

        const BRIGHTNESS_OSD: i32 = 100;
        for (view, (w, h)) in [
            (0, dash),
            (1, dash),
            (2, dash),
            (3, dash),
            (4, (60, 1080)),
            (5, (334, 202)),
            (6, dash),
            (7, dash),
            (32, dash),
            (33, dash),
            (8, dash),
            (9, (105, 1080)),
            (38, (60, 1080)),
            (39, (105, 1800)),
            (40, (46, 1080)),
            (41, (105, 1800)),
            (29, dash),
            (30, dash),
            (31, dash),
            (10, dash),
            (11, dash),
            (12, (742, 525)),
            (13, (308, 132)),
            (14, (308, 132)),
            (15, (324, 206)),
            (16, (204, 316)),
            (17, (68, 210)),
            (BRIGHTNESS_OSD, (68, 210)),
            (18, (380, 350)),
            (19, (360, 116)),
            (20, dash),
            (21, (204, 132)),
            (22, (212, 74)),
            (23, (380, 254)),
            (24, dash),
            (34, dash),
            (25, (424, 300)),
            (26, (539, 231)),
            (27, dash),
            (28, (380, 158)),
            (35, dash),
            (36, dash),
            (37, dash),
            (42, dash),
            (43, dash),
        ] {
            if view == 42 {
                snap.media = &idle_media;
            }
            if view == 43 {
                snap.media = &long_track;
                snap.palette = &palette;
            }
            if matches!(view, 29..=31) {
                snap.media = &paused;
            }
            if view == 10 {
                snap.media = initial_media;
            }
            if view == 12 {
                snap.palette = &palette;
                snap.glaze = &desktop;
                snap.active_icon = icon_bgra.as_ref();
                snap.active_preview = stored_preview.get();
                snap.tray_icons = &tray;
                snap.network = &connected;
                snap.bluetooth = &BluetoothState { available: true, powered: true, connected_count: 2 };
                snap.battery = &BatteryState { present: true, percent: 76, charging: false, plugged_in: false };
                snap.notifications = &notices;
                snap.weather = &rainy;
            }
            if view == 23 {
                snap.notifications = &[];
            }
            if view == 26 {
                snap.network = &long_network;
            }
            if view == 28 {
                snap.notifications = &notices;
            }
            if view == 11 {
                snap.media = &with_art;
            }
            if view == 10 {
                snap.palette = &light;
            }
            if matches!(view, 34 | 36) {
                snap.gauges = &traffic;
                snap.battery = if view == 34 {
                    &BatteryState { present: true, percent: 79, plugged_in: true, charging: false }
                } else {
                    &BatteryState { present: true, percent: 100, plugged_in: true, charging: false }
                };
            }
            if view == 35 {
                snap.palette = &light;
                snap.weather = &cold;
            }
            if view == 37 {
                snap.weather = &unavailable;
            }
            let mut dashboard = match view {
                7 | 24 | 31..=34 => Dashboard::new(2880., 1800., 1.75, 2618.),
                8 | 35 | 36 | 42 | 43 => Dashboard::new(1080., 1920., 1.25, 900.),
                _ => Dashboard::new(1920., 1080., 1., 1770.),
            };
            let tab = match view {
                1 | 6 | 11 | 30 | 32 | 42 | 43 => 1,
                2 | 8 | 33 | 34 | 36 => 2,
                3 | 20 | 24 | 27 | 35 | 37 => 3,
                _ => 0,
            };
            dashboard.select(tab);
            dashboard.step(if matches!(view, 6 | 27) { 0.085 } else { 1. });
            let (dw, dh) = dashboard.size();
            let (w, h) = if (w, h) == dash { (dw as u32, dh as u32) } else { (w, h) };
            let bitmap = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let dc: ID2D1DeviceContext = target.cast()?;
            dc.BeginDraw();
            let mut hits = vec![];
            let off = POINT::default();
            let (width, height) = (w as f32, h as f32);
            let mut logo_center = None;
            match view {
                4 | 9 | 38..=41 => {
                    let device = match view {
                        38 | 39 => "full",
                        40 => "compact",
                        41 => "stack",
                        _ => "",
                    };
                    let compact = device == "compact";
                    let mut bar = RenderSnapshot { ..snap };
                    if !device.is_empty() {
                        bar.glaze = &desktop;
                        bar.active_icon = Some(icon_bgra.as_ref().unwrap_or(&test_logo));
                        assert!(bar.active_preview.is_none());
                    }
                    let mut bar_hits = vec![];
                    draw_bar(
                        &dc,
                        off,
                        &fonts,
                        &bar,
                        device,
                        width,
                        height,
                        width / if compact { 46. } else { 60. },
                        compact,
                        if compact { &config.bar.compact_modules } else { &config.bar.modules },
                        &mut WorkspaceTrailAnim::new(),
                        None,
                        &mut bar_hits,
                    )?;
                    assert!(bar_hits.iter().all(|hit| hit.rect.bottom() <= height));
                    if !device.is_empty() {
                        let slots: Vec<_> = bar_hits.iter().filter_map(|h| match &h.action {
                            BarHitAction::Workspace(name) => Some((name.as_str(), h.rect)),
                            _ => None,
                        }).collect();
                        assert_eq!(slots.iter().map(|s| s.0).collect::<Vec<_>>(), ["1", "2", "3", "4"]);
                        assert!(slots.windows(2).all(|s| s[0].1.bottom() < s[1].1.y));
                        assert!(slots.iter().all(|s| s.1.h == slots[0].1.h));
                    }
                    if matches!(view, 38 | 39) && icon_bgra.is_none() {
                        let hit = bar_hits.iter().find(|hit| matches!(hit.action, BarHitAction::ActiveWindow)).unwrap();
                        logo_center = Some((hit.rect.y + 13. * width / 60.) as i32);
                    }
                }
                12..=15 | 21 | 25 | 26 => {
                    let kind = match view {
                        13 | 26 => PopoutKind::Network,
                        14 => PopoutKind::Bluetooth,
                        15 => PopoutKind::Battery,
                        21 => PopoutKind::TrayOverflow,
                        _ => PopoutKind::ActiveWindow,
                    };
                    let scale = if matches!(view, 12 | 26) { 1.75 } else { 1. };
                    draw_popout_panel(
                        &dc,
                        off,
                        &fonts,
                        &snap,
                        kind,
                        width,
                        height,
                        scale,
                        Some(1),
                        Hover::default(),
                        &mut hits,
                    )?;
                    if kind == PopoutKind::TrayOverflow {
                        assert_eq!(popout_size(kind, tray.len(), None), (width, height));
                        assert_eq!(popout_size(kind, 27, None), (204., 192.));
                        assert_eq!(popout_size(kind, 37, None), (204., 252.));
                        for (i, hit) in hits.iter().enumerate() {
                            assert!(matches!(hit.action, PanelClickAction::TrayClick(index) if index == i));
                            assert_eq!((hit.rect.w, hit.rect.h), (30., 30.));
                        }
                    }
                    assert_eq!(
                        hits.len(),
                        match kind {
                            PopoutKind::Battery => 4,
                            PopoutKind::ActiveWindow => 0,
                            PopoutKind::TrayOverflow => 14,
                            _ => 1,
                        }
                    );
                }
                16 => {
                    draw_session_panel(
                        &dc,
                        off,
                        &fonts,
                        &snap,
                        width,
                        height,
                        1.,
                        Hover { index: Some(1), strength: 1. },
                        &mut hits,
                    )?;
                    assert_eq!(hits.len(), 5);
                }
                17 | 22 | BRIGHTNESS_OSD => draw_osd_panel(
                    &dc,
                    off,
                    &fonts,
                    &snap,
                    match view {
                        17 => OsdKind::Volume,
                        BRIGHTNESS_OSD => OsdKind::Brightness,
                        _ => OsdKind::CapsLock,
                    },
                    width,
                    height,
                    1.,
                )?,
                18 | 19 | 23 | 28 => {
                    draw_notifications_panel(
                        &dc,
                        off,
                        &fonts,
                        &snap,
                        if view == 19 { Some(&notices[0]) } else { None },
                        if view == 28 { 2 } else { 0 },
                        width,
                        height,
                        1.,
                        Hover::default(),
                        &mut hits,
                    )?;
                    assert_eq!(
                        hits.len(),
                        match view {
                            18 => 4,
                            19 => 1,
                            28 => 2,
                            _ => 0,
                        }
                    );
                }
                5 => draw_popout_panel(
                    &dc,
                    off,
                    &fonts,
                    &snap,
                    PopoutKind::Audio,
                    width,
                    height,
                    1.,
                    None,
                    Hover::default(),
                    &mut hits,
                )?,
                _ => {
                    draw_dashboard_panel(
                        &dc,
                        off,
                        0,
                        &fonts,
                        &snap,
                        &dashboard,
                        &DashboardCache::default(),
                        &PlaybackMotion::new(snap.media.playing),
                        0,
                        0.5,
                        0.4,
                        if view == 36 { 100. } else { 18. },
                        31.,
                        49.,
                        None,
                        &mut hits,
                    )?;
                    assert!(
                        hits.iter()
                            .take(4)
                            .enumerate()
                            .all(|(i, h)| matches!(h.action,PanelClickAction::DashTab(n) if n==i as u8))
                    );
                    assert!(hits.len() >= 4);
                    assert!(hits[..4].windows(2).all(|pair| pair[0].rect.right() <= pair[1].rect.x));
                    if !dashboard.active() {
                        let target = hits[tab as usize].rect;
                        let line = dashboard.underline();
                        assert!(target.x <= line.x && target.right() >= line.right());
                        assert!((target.bottom() - line.bottom()).abs() < 0.01);
                    }
                    if tab <= 1 && !dashboard.active() {
                        let controls: Vec<_> = hits
                            .iter()
                            .filter(|h| {
                                matches!(
                                    h.action,
                                    PanelClickAction::MediaPrev
                                        | PanelClickAction::MediaPlayPause
                                        | PanelClickAction::MediaNext
                                )
                            })
                            .collect();
                        assert_eq!(controls.len(), 3);
                        assert!(matches!(controls[1].action, PanelClickAction::MediaPlayPause));
                        assert!(controls.windows(2).all(|pair| pair[0].rect.right() < pair[1].rect.x));
                        assert!(controls[1].rect.w > controls[0].rect.w);
                        if tab == 1 {
                            let volume = hits.iter().find(|h| matches!(h.action, PanelClickAction::AudioSetVolume)).unwrap();
                            assert!(volume.rect.y > controls[1].rect.bottom());
                            assert!(volume.rect.right() < width && volume.rect.bottom() < height);
                        }
                    }
                    if matches!(view, 6 | 27) {
                        assert_eq!(hits.len(), 4, "Moving content should not accept clicks");
                    }
                }
            }
            dc.EndDraw(None, None)?;
            if let Some(y) = logo_center {
                let center = WICRect { X: w as i32 / 2, Y: y, Width: 1, Height: 1 };
                let mut pixel = [0; 4];
                bitmap.CopyPixels(&center, 4, &mut pixel)?;
                assert_eq!(pixel, [20, 200, 90, 255], "bar logo without a preview at width {w}");
            }
            // Repaint a different frame and restore the reference through the
            // same narrow update area. Unchanged pixels and all hit regions
            // must match a full paint at both 100% and 175% scale.
            if matches!(view, 0 | 7) {
                let read = || -> Result<Vec<u8>> {
                    let mut pixels = vec![0; (w * h * 4) as usize];
                    bitmap.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
                    Ok(pixels)
                };
                let reference = read()?;
                let cache = DashboardCache::default();
                for gauges in [false, true] {
                    let left = dashboard.overview_update_left(gauges);
                    assert!(left > 0);
                    let clip = Common::D2D_RECT_F { left: left as f32, top: 0., right: width, bottom: height };
                    for phase in [1.75, 0.5] {
                        let mut partial_hits = vec![];
                        dc.BeginDraw();
                        dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                        draw_dashboard_panel(
                            &dc, off, left, &fonts, &snap, &dashboard, &cache,
                            &PlaybackMotion::new(snap.media.playing), 0, phase, 0.4,
                            if gauges && phase > 1. { 90. } else { 18. }, 31., 49., None, &mut partial_hits,
                        )?;
                        dc.PopAxisAlignedClip();
                        dc.EndDraw(None, None)?;
                        assert_eq!(partial_hits, hits);
                        assert_eq!(read()? == reference, phase == 0.5, "view {view}, gauges {gauges}");
                    }
                }
            }
            for hit in &hits {
                assert!(
                    hit.rect.x >= 0. && hit.rect.y >= 0. && hit.rect.bottom() <= height && hit.rect.right() <= width,
                    "{view}: {hit:?}"
                );
            }
            if view == 3 || std::env::var_os("SHELL_RENDER_DIR").is_some() {
                let mut pixels = vec![0; (w * h * 4) as usize];
                bitmap.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
                for p in pixels.chunks_exact_mut(4) {
                    let a = 255 - p[3] as u16;
                    for (v, c) in
                        p.iter_mut().zip([snap.palette.surface.b, snap.palette.surface.g, snap.palette.surface.r])
                    {
                        *v = v.saturating_add((a * c as u16 / 255) as u8);
                    }
                }
                if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                    crate::write_png(&std::path::PathBuf::from(dir).join(format!("view{view}.png")), w, h, &pixels);
                }
                if view == 3 {
                    for px in pixels.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    stored_preview
                        .set(WindowPreview {
                            hwnd: 42,
                            width: w,
                            height: h,
                            bgra: pixels,
                        })
                        .unwrap();
                }
            }
        }
    }
    Ok(())
}

/// Render sample data with the same Direct2D painters and tab motion as the desktop.
/// The demo never captures the screen or starts the shell's background services.
fn export_demo(
    wic: &IWICImagingFactory, factory: &ID2D1Factory1, fonts: &FontEngine,
    snap: &RenderSnapshot<'_>, path: &std::path::Path,
) -> Result<()> {
    use std::io::{BufWriter, Write};
    let mut output = BufWriter::new(std::fs::File::create(path).expect("create demo stream"));
    let mut dashboard = Dashboard::new(1920., 1080., 1., 1770.);
    let (w, h) = dashboard.size();
    let (width, height) = (w as u32 + 60, h as u32);
    let mut pixels = vec![0; (width * height * 4) as usize];
    let cache = DashboardCache::default();
    let motion = PlaybackMotion::new(true);
    let mut hits = Vec::new();
    let mut gauges = snap.gauges.clone();
    gauges.net_down_hist = vec![1., 2., 8., 5., 4., 14., 10., 12., 5., 6., 3., 4., 8., 7., 11.];
    gauges.net_up_hist = vec![1., 1., 2., 3., 2., 4., 3., 2., 3., 1., 2., 1., 3., 2., 2.];
    for value in gauges.net_down_hist.iter_mut().chain(&mut gauges.net_up_hist) {
        *value *= 125_000.;
    }
    gauges.net_down_bps = *gauges.net_down_hist.last().unwrap();
    gauges.net_up_bps = *gauges.net_up_hist.last().unwrap();
    let mut media = snap.media.clone();
    unsafe {
        let bitmap = wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let dc: ID2D1DeviceContext = target.cast()?;
        dc.BeginDraw();
        draw_bar(
            &dc, POINT::default(), fonts, snap, "", 60., h, 1., false, &snap.config.bar.modules,
            &mut WorkspaceTrailAnim::new(), None, &mut Vec::new(),
        )?;
        dc.EndDraw(None, None)?;
        for frame in 0..180 {
            let t = frame as f32 / 20.;
            match frame {
                32 => dashboard.select(1),
                82 => dashboard.select(2),
                122 => dashboard.select(3),
                166 => dashboard.select(0),
                _ => {}
            }
            dashboard.step(1. / 20.);
            media.timeline.as_mut().unwrap().position = 93. + t as f64;
            let sample = RenderSnapshot { gauges: &gauges, media: &media, ..*snap };
            dc.BeginDraw();
            dc.SetTransform(&windows_numerics::Matrix3x2::identity());
            let clip = Common::D2D_RECT_F { left: 60., top: 0., right: width as f32, bottom: h };
            dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            draw_dashboard_panel(
                &dc, POINT { x: 60, y: 0 }, 0, fonts, &sample, &dashboard, &cache, &motion,
                0, t, 0.38 + 0.25 * (t * 5.).sin(), 18. + 6. * (t * 2.).sin(), 31., 49., None, &mut hits,
            )?;
            dc.PopAxisAlignedClip();
            dc.EndDraw(None, None)?;
            bitmap.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            let bg = snap.palette.surface;
            for px in pixels.chunks_exact_mut(4) {
                let a = 255 - px[3] as u16;
                for (v, c) in px.iter_mut().zip([bg.b, bg.g, bg.r]) {
                    *v = v.saturating_add((a * c as u16 / 255) as u8);
                }
                px[3] = 255;
            }
            output.write_all(&pixels).expect("write demo frame");
        }
    }
    output.flush().expect("finish demo stream");
    Ok(())
}

#[test]
#[ignore = "requires Windows desktop composition and a D3D11 adapter"]
fn hidden_compositor_reveal() -> Result<()> {
    use super::compositor::{GraphicsEngine, MonitorVisualTree};
    use caelestia_core::geometry::{FrameGeometrySpec, PanelProtrusion, RectF};
    use windows::Win32::{System::WinRT::*, UI::WindowsAndMessaging::*};
    use windows::core::w;
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _controller = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("Test"),
            WS_POPUP,
            0,
            0,
            1280,
            900,
            None,
            None,
            None,
            None,
        )?;
        let gfx = GraphicsEngine::new()?;
        let mut spec = FrameGeometrySpec {
            width: 1280.,
            height: 900.,
            bar_w: 60.,
            border_t: 10.,
            inner_r: 20.,
            fillet_r: 20.,
            panel_r: 28.,
            top_dashboard: PanelProtrusion::default(),
            left_popout: PanelProtrusion::default(),
            right_panel: PanelProtrusion::default(),
            bottom_launcher: PanelProtrusion::default(),
        };
        let mut tree =
            MonitorVisualTree::new(&gfx, hwnd, 1280, 900, 60, 22., M3DarkPalette::caelestia_default().surface, &spec)?;
        // Retarget the highlight before the first move has settled.
        let fonts = FontEngine::new()?;
        let mut glaze = caelestia_core::glazewm::GlazeState::default();
        let mut trail = WorkspaceTrailAnim::new();
        let monitor = glaze.monitors.entry("test".into()).or_default();
        monitor.workspaces = vec![Default::default(); 3];
        monitor.workspaces[1].window_processes = vec!["chrome".into(), "pwsh".into()];
        monitor.workspaces[1].window_count = 2;
        for index in [0, 1, 1, 0, 2] {
            glaze.monitors.get_mut("test").unwrap().active_workspace_idx = index;
            let snap = RenderSnapshot {
                palette: &M3DarkPalette::caelestia_default(), wall_luminance: 0.18,
                config: &ShellConfig::default(), glaze: &glaze, audio: &Default::default(),
                media: &Default::default(), network: &Default::default(), bluetooth: &Default::default(),
                battery: &Default::default(), lock_keys: &Default::default(), weather: &Default::default(),
                gauges: &Default::default(), notifications: &[], tray_icons: &[],
                active_icon: None, active_preview: None, brightness_pct: 0.5,
            };
            trail.step(0.04);
            tree.draw_bar_with(&fonts, |dc, off, layers| {
                draw_bar(dc, off, &fonts, &snap, "test", 60., 900., 1., false, &snap.config.bar.modules,
                    &mut trail, Some(layers), &mut Vec::new())?;
                assert_eq!(trail.start.to, 6. + 30. * index as f32);
                assert_eq!(trail.end.to - trail.start.to, 28.);
                Ok(())
            })?;
            tree.move_bar(&gfx, &trail, &[])?;
        }
        let mut dashboard = Dashboard::new(1280., 900., 1., 1130.);
        let (dash_w, dash_h) = dashboard.size();
        let mut backing = None;
        for step in (1..=60).chain((1..60).rev()) {
            let p = step as f32 / 60.;
            let rect = RectF::new((1330. - dash_w) * 0.5, 10., dash_w, dash_h * p);
            spec.top_dashboard = PanelProtrusion { span_start: rect.x, span_end: rect.right(), depth: rect.h };
            tree.update_clip(&gfx, &spec)?;
            tree.set_panel_bounds(Some(rect), Some((dash_w, dash_h)), p, p, false, true)?;
            if backing.is_none() {
                assert!(tree.panel_update_rect(dashboard.size(), 100).is_none());
                tree.draw_panel_from(dashboard.size(), 100, |dc, _, left| {
                    assert_eq!(left, 0);
                    dc.Clear(None);
                    Ok(())
                })?;
                backing = Some(tree.panel_size);
            }
            assert_eq!(Some(tree.panel_size), backing);
            assert!((tree.panel_visual.Size()?.Y - rect.h).abs() < 0.01);
        }
        let open = RectF::new((1330. - dash_w) * 0.5, 10., dash_w, dash_h);
        tree.set_panel_bounds(Some(open), Some(dashboard.size()), 1., 1., false, true)?;
        let origin = tree.panel_visual.Offset()?;
        for gauges in [true, false] {
            let left = dashboard.overview_update_left(gauges);
            assert!(left > 0);
            tree.draw_panel_from(dashboard.size(), left, |dc, _, origin| {
                assert_eq!(origin, left);
                dc.Clear(None);
                Ok(())
            })?;
        }
        for tab in [1, 2, 3, 0] {
            dashboard.select(tab);
            assert_eq!(dashboard.overview_update_left(true), 0);
            while dashboard.step(1. / 144.) {
                assert_eq!(dashboard.size(), (dash_w, dash_h));
                assert_eq!(Some(tree.panel_size), backing);
                assert_eq!(tree.panel_visual.Offset()?, origin);
                assert_eq!(tree.panel_visual.Size()?.X, dash_w);
                assert_eq!(tree.panel_visual.Size()?.Y, dash_h);
            }
        }
        // Keep the same page surfaces through a reversal and a third tab.
        // Body controls are disabled until the final full paint.
        let mut paints = [0; 4];
        let mut hits = Vec::new();
        for tab in [1, 0, 2, 3, 1] {
            dashboard.select(tab);
            for _ in 0..8 {
                dashboard.step(1. / 120.);
                tree.slide_dashboard(&gfx, &dashboard, M3DarkPalette::caelestia_default().primary,
                    &mut hits, |dc, _, page, regions| {
                        assert!(!page.active());
                        paints[page.tab() as usize] += 1;
                        dc.Clear(None);
                        for i in 0..5 {
                            regions.push(PanelHitRegion {
                                rect: open,
                                action: if i < 4 { PanelClickAction::DashTab(i) } else { PanelClickAction::MediaNext },
                            });
                        }
                        Ok(())
                    })?;
                assert_eq!(hits.len(), 4);
                assert!(tree.panel_visual.Clip().is_ok());
                assert_eq!(tree.panel_visual.Size()?.X, dash_w);
                gfx.commit()?;
            }
        }
        assert_eq!(paints, [1; 4]);
        tree.draw_panel_from(dashboard.size(), 0, |dc, _, _| {
            dc.Clear(None);
            Ok(())
        })?;
        assert!(tree.panel_visual.Brush().is_ok());
        assert_eq!(tree.panel_visual.Children()?.Count()?, 0);
        tree.set_panel_bounds(None, None, 0., 0., false, false)?;
        assert!(!tree.panel_visual.IsVisible()?);
        // Draw a partially revealed popout after the large dashboard. Its
        // hidden portion must also be ready when only the brush offset changes.
        let small = (212.5, 74.);
        let reveal = RectF::new(60., 100., 40., small.1);
        tree.set_panel_bounds(Some(reveal), Some(small), 0.3, 0.2, false, false)?;
        let update = tree.panel_update_rect(small, 0).unwrap();
        assert_eq!((update.left, update.top, update.right, update.bottom), (0, 0, 215, 76));
        tree.draw_panel_from(small, 0, |dc, _, _| {
            dc.Clear(None);
            Ok(())
        })?;
        assert_eq!(Some(tree.panel_size), backing);
        let large = (dash_w + 128., dash_h);
        tree.set_panel_bounds(Some(open), Some(large), 1., 1., false, true)?;
        assert!(tree.panel_update_rect(large, 100).is_none());
        tree.draw_panel_from(large, 100, |dc, _, left| {
            assert_eq!(left, 0);
            dc.Clear(None);
            Ok(())
        })?;
        drop(tree);
        DestroyWindow(hwnd)?;
    }
    Ok(())
}
