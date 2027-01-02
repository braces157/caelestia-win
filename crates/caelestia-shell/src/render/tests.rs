//! Render the actual Direct2D UI without installing an AppBar or taking over the tray.
use super::{dashboard::{Dashboard, HEADER_TABS, TABS}, draw::*, fonts::FontEngine};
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
        motionwm: &Default::default(),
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
        keyboard_layout: &KeyboardLayoutState::default(),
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
            gpu_pct: Some(27.),
            gpu_mem_used_gb: 2.6,
            gpu_temp_c: Some(46.),
            cpu_temp_c: Some(54.),
            gpu_mem_total_gb: 8.,
            uptime_secs: 6432,
            ram_used_gb: 9.8,
            ram_total_gb: 32.,
            disk_used_gb: 245.,
            disk_total_gb: 500.,
            ..Default::default()
        },
        notifications: &[],
        tray_icons: &[],
        tasks: &Default::default(), active_icon: None,
        active_preview: None,
        brightness_pct: 0.6,
        wifi_radio: None,
        keep_awake: false,
        startup_enabled: false,
        wifi: &Default::default(), bluetooth_devices: &[], lyrics: None, spectrum: &[],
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
        let mut desktop = caelestia_core::motionwm::MotionWmState::default();
        let monitor = |apps: &[&[&str]], active| caelestia_core::motionwm::MotionWmMonitorState {
            active_workspace_idx: active,
            workspaces: apps.iter().enumerate().map(|(i, names)| caelestia_core::motionwm::MotionWmWorkspace {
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
        desktop.focused_window = Some(caelestia_core::motionwm::MotionWmWindow {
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
            assert_eq!((image.0, image.1), (128, 128));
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
            icon: None,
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
        let seekable = MediaState { can_seek: true, ..snap.media.clone() };
        let with_outputs = AudioState {
            outputs: [("Speakers", "Realtek(R) Audio", 1), ("Headphones", "WH-1000XM4", 3), ("DELL U2720Q", "Display Audio", 9)]
                .into_iter()
                .enumerate()
                .map(|(i, (name, detail, form))| AudioOutput {
                    id: name.into(), name: name.into(), detail: detail.into(), form, active: i == 1,
                })
                .collect(),
            ..snap.audio.clone()
        };
        let initial_media = snap.media;
        let mut tray = Vec::new();
        for i in 0..14 {
            tray.push(TrayIconInfo {
                hwnd: 0,
                uid: i,
                guid: None,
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
        assert!(!tray_bar_changed(&tray, &changed, false));
        assert!(tray_bar_changed(&tray, &changed, true));
        assert!(!tray_bar_changed(&tray, &changed[..5], false));
        assert!(tray_bar_changed(&tray, &changed[..4], false));
        changed.swap(0, 4);
        assert!(tray_bar_changed(&tray, &changed, false));
        let mut same_bmp_diff_uid = tray.clone();
        same_bmp_diff_uid[0].uid = 999;
        assert!(tray_bar_changed(&tray, &same_bmp_diff_uid, false));
        assert!(tray_bar_changed(&tray, &same_bmp_diff_uid, true));
        let mut same_bmp_diff_hwnd = tray.clone();
        same_bmp_diff_hwnd[1].hwnd = 42;
        assert!(tray_bar_changed(&tray, &same_bmp_diff_hwnd, false));
        let mut same_bmp_diff_guid = tray.clone();
        same_bmp_diff_guid[1].guid = Some(0x1234);
        assert!(tray_bar_changed(&tray, &same_bmp_diff_guid, false));

        const BRIGHTNESS_OSD: i32 = 100;
        for (view, (w, h)) in [
            (0, dash),
            (1, dash),
            (2, dash),
            (3, dash),
            (4, (60, 1080)),
            (5, (334, 248)),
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
            (13, (308, 176)),
            (14, (308, 132)),
            (15, (324, 206)),
            (16, (216, 444)),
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
            (26, (539, 308)),
            (27, dash),
            (28, (380, 158)),
            (35, dash),
            (36, dash),
            (37, dash),
            (42, dash),
            (43, dash),
            (44, (334, 397)),
            (45, (308, 176)),
            (46, dash),
            (47, dash),
            (48, (204, 372)),
            (49, (60, 1080)),
        ] {
            if view == 44 {
                snap.palette = &palette;
                snap.audio = &with_outputs;
                snap.media = &seekable;
                snap.network = &connected;
            }
            if view == 48 {
                snap.keep_awake = true;
            }
            if view == 49 {
                snap.active_preview = None;
            }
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
                snap.motionwm = &desktop;
                snap.active_icon = icon_bgra.as_ref();
                snap.active_preview = stored_preview.get();
                snap.tray_icons = &tray;
                snap.network = &connected;
                snap.bluetooth = &BluetoothState { available: true, powered: true, connected_count: 2 };
                snap.battery = &BatteryState { present: true, percent: 76, charging: false, plugged_in: false, mode: Some(1) };
                snap.notifications = &notices;
                snap.weather = &rainy;
                snap.wifi_radio = Some(true);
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
                    &BatteryState { present: true, percent: 79, plugged_in: true, charging: false, mode: Some(2) }
                } else {
                    &BatteryState { present: true, percent: 100, plugged_in: true, charging: false, mode: Some(2) }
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
                47 => 1,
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
                4 | 9 | 38..=41 | 49 => {
                    let device = match view {
                        38 | 39 | 49 => "full",
                        40 => "compact",
                        41 => "stack",
                        _ => "",
                    };
                    let compact = device == "compact";
                    let mut bar = RenderSnapshot { ..snap };
                    if !device.is_empty() {
                        bar.motionwm = &desktop;
                        bar.active_icon = Some(icon_bgra.as_ref().unwrap_or(&test_logo));
                        assert!(bar.active_preview.is_none());
                    }
                    let mut bar_hits = vec![];
                    draw_bar(
                        &dc,
                        off,
                        &fonts,
                        &RenderCache::default(),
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
                        let counts: Vec<_> = bar.motionwm.monitors[device]
                            .workspaces
                            .iter()
                            .map(|w| w.app_icons(config.bar.workspace_max_icons).len().max(1))
                            .collect();
                        for i in 0..slots.len() {
                            for j in 0..slots.len() {
                                if counts[i] == counts[j] {
                                    assert!((slots[i].1.h - slots[j].1.h).abs() < 1e-2);
                                } else if counts[i] > counts[j] {
                                    assert!(slots[i].1.h > slots[j].1.h);
                                }
                            }
                        }
                    } else {
                        assert!(
                            bar_hits.iter().all(|h| !matches!(h.action, BarHitAction::Workspace(_))),
                            "view {view}: disconnected bar must not emit workspace hits",
                        );
                    }
                    let awake = bar_hits.iter().any(|hit| matches!(hit.action, BarHitAction::KeepAwake));
                    assert_eq!(awake, view == 49, "the cup shows only while keep awake is on");
                    if matches!(view, 38 | 39) && icon_bgra.is_none() {
                        let hit = bar_hits.iter().find(|hit| matches!(hit.action, BarHitAction::ActiveWindow)).unwrap();
                        logo_center = Some((hit.rect.y + 13. * width / 60.) as i32);
                    }
                }
                12..=15 | 21 | 25 | 26 | 45 => {
                    let kind = match view {
                        13 | 26 | 45 => PopoutKind::Network,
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
                        &RenderCache::default(),
                        &snap,
                        kind,
                        width,
                        height,
                        scale,
                        Some(1),
                        1.,
                        Hover::default(),
                        &mut hits,
                    )?;
                    if kind == PopoutKind::TrayOverflow {
                        let tiles = |tray_icons| popout_size(kind, PopoutContent { tray_icons, ..Default::default() });
                        assert_eq!(tiles(tray.len()), (width, height));
                        assert_eq!(tiles(27), (204., 192.));
                        assert_eq!(tiles(37), (204., 252.));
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
                            // A radio switch and the link to Windows settings.
                            _ => 2,
                        }
                    );
                }
                16 | 48 => {
                    draw_session_panel(
                        &dc,
                        off,
                        &fonts,
                        &snap,
                        width,
                        height,
                        1.,
                        f32::from(u8::from(snap.keep_awake)),
                        Hover { index: Some(1), strength: 1. },
                        &mut hits,
                    )?;
                    assert_eq!(hits.len(), 9);
                    assert!(matches!(hits[0].action, PanelClickAction::KeepAwake));
                    for expected in [
                        PanelClickAction::ToggleBar,
                        PanelClickAction::RestartShell,
                        PanelClickAction::ExitShell,
                        PanelClickAction::SessionAction("lock"),
                        PanelClickAction::SessionAction("sleep"),
                        PanelClickAction::SessionAction("logout"),
                        PanelClickAction::SessionAction("reboot"),
                        PanelClickAction::SessionAction("shutdown"),
                    ] {
                        assert!(
                            hits.iter().any(|h| h.action == expected),
                            "view {view} ({width}x{height}) missing {expected:?}"
                        );
                    }
                    for (i, a) in hits.iter().enumerate() {
                        assert!(
                            a.rect.x >= 0.0 && a.rect.y >= 0.0 && a.rect.right() <= width + 0.5 && a.rect.bottom() <= height + 0.5,
                            "view {view} hit out of bounds: {:?}",
                            a.rect
                        );
                        for b in &hits[i + 1..] {
                            let overlap = a.rect.x < b.rect.right()
                                && b.rect.x < a.rect.right()
                                && a.rect.y < b.rect.bottom()
                                && b.rect.y < a.rect.bottom();
                            assert!(
                                !overlap,
                                "view {view} ({width}x{height}) overlapping hits: {:?} vs {:?}",
                                a, b
                            );
                        }
                    }
                    // Also verify short screens: 768p @ 200% scale => 284 dp, less in a frame with a thick bar.
                    if view == 48 {
                        for short in [284., 194., 120.] {
                            let mut tight_hits = Vec::new();
                            draw_session_panel(
                                &dc,
                                off,
                                &fonts,
                                &snap,
                                204.,
                                short,
                                1.,
                                f32::from(u8::from(snap.keep_awake)),
                                Hover::default(),
                                &mut tight_hits,
                            )?;
                            assert_eq!(tight_hits.len(), 9);
                            for (i, a) in tight_hits.iter().enumerate() {
                                assert!(
                                    a.rect.x >= 0.0 && a.rect.y >= 0.0 && a.rect.right() <= 204.5 && a.rect.bottom() <= short + 0.5,
                                    "tight session hit out of bounds at {short}: {:?}",
                                    a.rect
                                );
                                for b in &tight_hits[i + 1..] {
                                    let overlap = a.rect.x < b.rect.right()
                                        && b.rect.x < a.rect.right()
                                        && a.rect.y < b.rect.bottom()
                                        && b.rect.y < a.rect.bottom();
                                    assert!(!overlap, "tight session overlapping hits at {short}: {:?} vs {:?}", a, b);
                                }
                            }
                        }
                    }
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
                        &RenderCache::default(),
                        &snap,
                        if view == 19 { Some(&notices[0]) } else { None },
                        &[],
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
                            18 => 9,
                            19 => 1,
                            28 => 3,
                            _ => 6,
                        }
                    );
                }
                5 => draw_popout_panel(
                    &dc,
                    off,
                    &fonts,
                    &RenderCache::default(),
                    &snap,
                    PopoutKind::Audio,
                    width,
                    height,
                    1.,
                    None,
                    0.,
                    Hover::default(),
                    &mut hits,
                )?,
                44 => {
                    let content = PopoutContent { audio_outputs: 3, ..Default::default() };
                    assert_eq!(popout_size(PopoutKind::Audio, content), (width, height));
                    draw_popout_panel(
                        &dc, off, &fonts, &RenderCache::default(), &snap, PopoutKind::Audio,
                        width, height, 1., None, 0., Hover { index: Some(4), strength: 1. }, &mut hits,
                    )?;
                    let ids: Vec<_> = hits.iter().filter_map(|hit| match &hit.action {
                        PanelClickAction::AudioOutput(id) => Some(id.as_str()),
                        _ => None,
                    }).collect();
                    assert_eq!(ids, ["Speakers", "Headphones", "DELL U2720Q"]);
                    assert!(hits.windows(2).all(|pair| pair[0].rect.y < pair[1].rect.y));
                }
                _ => {
                    let seek = |hit: &PanelHitRegion| {
                        matches!(hit.action, PanelClickAction::MediaSeek | PanelClickAction::MediaSeekArc { .. })
                    };
                    let mut hovered = None;
                    // Views 46 and 47 find the seek control, then paint it hovered.
                    for _ in 0..if matches!(view, 46 | 47) { 2 } else { 1 } {
                        draw_dashboard_panel(
                            &dc,
                            off,
                            0,
                            &fonts,
                            &snap,
                            &dashboard,
                            &RenderCache::default(),
                            &PlaybackMotion::new(snap.media.playing),
                            0,
                            0.5,
                            0.4,
                            if view == 36 { 100. } else { 18. },
                            31.,
                            49.,
                            27.,
                            hovered,
                            &mut hits,
                        )?;
                        hovered = hits.iter().position(seek);
                    }
                    if view == 46 {
                        let arc = &hits[hovered.expect("the arc over the cover seeks")];
                        let PanelClickAction::MediaSeekArc { cx, cy, r, .. } = arc.action else { panic!("{arc:?}") };
                        for (x, y, fraction) in [(cx - r, cy, 0.), (cx, cy - r, 0.5), (cx + r, cy, 1.)] {
                            assert!(arc.contains(x, y));
                            assert!((arc.seek_fraction(x, y).unwrap() - fraction).abs() < 0.001);
                        }
                        // The cover still opens the Media page, and the ends do not wrap.
                        assert!(!arc.contains(cx, cy));
                        assert_eq!(arc.seek_fraction(cx - r, cy + 3.), Some(0.));
                        assert_eq!(hits.iter().position(|hit| hit.contains(cx, cy - r)), hovered);
                    }
                    if view == 47 {
                        let bar = &hits[hovered.expect("the progress bar seeks")];
                        assert_eq!(bar.seek_fraction(bar.rect.x, bar.rect.y), Some(0.));
                        let middle = bar.seek_fraction(bar.rect.x + bar.rect.w * 0.5, bar.rect.y).unwrap();
                        assert!((middle - 0.5).abs() < 0.001);
                        assert_eq!(bar.seek_fraction(bar.rect.right() + 50., bar.rect.y), Some(1.));
                    }
                    assert!(
                        hits.iter()
                            .take(HEADER_TABS)
                            .enumerate()
                            .all(|(i, h)| matches!(h.action,PanelClickAction::DashTab(n) if n==i as u8))
                    );
                    assert!(hits.len() >= HEADER_TABS);
                    assert!(hits[..HEADER_TABS].windows(2).all(|pair| pair[0].rect.right() <= pair[1].rect.x));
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
                        assert!(
                            hits.iter().all(|h| matches!(h.action, PanelClickAction::DashTab(_))),
                            "Moving content should not accept clicks",
                        );
                    }
                    assert_eq!(hits.iter().any(seek), matches!(view, 46 | 47), "view {view}");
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
                let cache = RenderCache::default();
                for gauges in [false, true] {
                    let left = dashboard.overview_update_left(gauges);
                    assert!(left > 0);
                    let part = if gauges { dashboard.overview_meters_part() } else { dashboard.overview_playing_part(snap.media.art_bgra.is_some()) };
                    assert_eq!(part.left, left);
                    let clip = Common::D2D_RECT_F { left: left as f32, top: part.top as f32, right: width.min(part.right as f32), bottom: height.min(part.bottom as f32) };
                    // The meters change without the wave, which has a part of its own.
                    for phase in [1.75, 0.5] {
                        let wave = if gauges { 0.5 } else { phase };
                        let mut partial_hits = vec![];
                        dc.BeginDraw();
                        dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                        draw_dashboard_panel(
                            &dc, off, left, &fonts, &snap, &dashboard, &cache,
                            &PlaybackMotion::new(snap.media.playing), 0, wave, 0.4,
                            if gauges && phase > 1. { 90. } else { 18. }, 31., 49., 27., None, &mut partial_hits,
                        )?;
                        dc.PopAxisAlignedClip();
                        dc.EndDraw(None, None)?;
                        assert_eq!(partial_hits, hits);
                        assert_eq!(read()? == reference, phase == 0.5, "view {view}, gauges {gauges}");
                        if phase > 1. {
                            // Nothing that moves may be outside of the repainted part.
                            let partial = read()?;
                            dc.BeginDraw();
                            draw_dashboard_panel(
                                &dc, off, 0, &fonts, &snap, &dashboard, &cache,
                                &PlaybackMotion::new(snap.media.playing), 0, wave, 0.4,
                                if gauges { 90. } else { 18. }, 31., 49., 27., None, &mut vec![],
                            )?;
                            dc.EndDraw(None, None)?;
                            assert!(read()? == partial, "view {view}, gauges {gauges}: something moved outside");
                        }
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
                    for px in pixels.as_chunks_mut::<4>().0 {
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
    let cache = RenderCache::default();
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
            &dc, POINT::default(), fonts, &cache, snap, "", 60., h, 1., false, &snap.config.bar.modules,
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
                0, t, 0.38 + 0.25 * (t * 5.).sin(), 18. + 6. * (t * 2.).sin(), 31., 49., 27., None, &mut hits,
            )?;
            dc.PopAxisAlignedClip();
            dc.EndDraw(None, None)?;
            bitmap.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            let bg = snap.palette.surface;
            for px in pixels.as_chunks_mut::<4>().0 {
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
fn workspaces_pill_hides_when_empty_and_snaps_on_reopen() -> Result<()> {
    let config = ShellConfig::default();
    let palette = M3DarkPalette::caelestia_default();
    let make_motionwm = |active: usize, count: usize| {
        let mut state = caelestia_core::motionwm::MotionWmState::default();
        let monitor = caelestia_core::motionwm::MotionWmMonitorState {
            active_workspace_idx: active,
            workspaces: (0..count)
                .map(|i| caelestia_core::motionwm::MotionWmWorkspace {
                    name: (i + 1).to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        state.connected = count > 0;
        state.monitors.insert("mon0".into(), monitor);
        state
    };

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let fonts = FontEngine::new()?;
        let bitmap = wic.CreateBitmap(60, 1080, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let dc: ID2D1DeviceContext = target.cast()?;
        let cache = RenderCache::default();
        let mut ws_trail = WorkspaceTrailAnim::new();
        let mut layers = BarLayers::default();
        let mut hits = Vec::new();

        let render = |motionwm: &caelestia_core::motionwm::MotionWmState,
                      ws_trail: &mut WorkspaceTrailAnim,
                      layers: &mut BarLayers,
                      hits: &mut Vec<HitRegion>|
         -> Result<Vec<(String, caelestia_core::geometry::RectF)>> {
            let snap = RenderSnapshot {
                palette: &palette,
                wall_luminance: 0.18,
                config: &config,
                motionwm,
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
            dc.BeginDraw();
            let res = draw_bar(
                &dc,
                POINT::default(),
                &fonts,
                &cache,
                &snap,
                "mon0",
                60.,
                1080.,
                1.,
                false,
                &config.bar.modules,
                ws_trail,
                Some(layers),
                hits,
            );
            dc.EndDraw(None, None)?;
            res?;
            Ok(hits
                .iter()
                .filter_map(|h| match &h.action {
                    BarHitAction::Workspace(name) => Some((name.clone(), h.rect)),
                    _ => None,
                })
                .collect())
        };

        // 1. Disconnected / empty MotionWmState: hidden, zero workspace hits, trail uninitialized.
        let ws_hits = render(&Default::default(), &mut ws_trail, &mut layers, &mut hits)?;
        assert!(layers.workspace.is_none());
        assert!(ws_hits.is_empty());
        assert!(!ws_trail.initialized);

        // 2. Workspaces appear (3 workspaces, active index 1): visible, 3 hits, trail snapped to slot 1.
        let ws_hits = render(&make_motionwm(1, 3), &mut ws_trail, &mut layers, &mut hits)?;
        let pill_top = layers.workspace.as_ref().expect("workspace layer should be present").bounds.y;
        assert_eq!(ws_hits.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        assert!(ws_trail.initialized);
        assert!(!ws_trail.is_active());
        let expected_slot_1 = (ws_hits[1].1.y - pill_top, ws_hits[1].1.bottom() - pill_top);
        assert_eq!((ws_trail.start.value, ws_trail.end.value), expected_slot_1);

        // 3. Workspaces disappear (empty monitor entry): hidden again and reset.
        let ws_hits = render(&make_motionwm(0, 0), &mut ws_trail, &mut layers, &mut hits)?;
        assert!(layers.workspace.is_none());
        assert!(ws_hits.is_empty());
        assert!(!ws_trail.initialized);

        // 4. Workspaces reappear with active index 2: reopens and snaps cleanly to slot 2.
        let ws_hits = render(&make_motionwm(2, 3), &mut ws_trail, &mut layers, &mut hits)?;
        let pill_top = layers.workspace.as_ref().expect("workspace layer should reopen").bounds.y;
        assert_eq!(ws_hits.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        assert!(ws_trail.initialized);
        assert!(!ws_trail.is_active());
        let expected_slot_2 = (ws_hits[2].1.y - pill_top, ws_hits[2].1.bottom() - pill_top);
        assert_eq!((ws_trail.start.value, ws_trail.end.value), expected_slot_2);
        assert_ne!(expected_slot_2, expected_slot_1);
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows desktop composition and a D3D11 adapter"]
fn hidden_compositor_reveal() -> Result<()> {
    use super::compositor::{GraphicsEngine, MonitorVisualTree};
    use caelestia_core::config::BarPosition;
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
            bar_side: BarPosition::Left,
            bar_w: 60.,
            border_t: 10.,
            inner_r: 20.,
            fillet_r: 20.,
            panel_r: 28.,
            top_panel: PanelProtrusion::default(),
            left_panel: PanelProtrusion::default(),
            right_panel: PanelProtrusion::default(),
            bottom_panel: PanelProtrusion::default(),
        };
        let mut tree =
            MonitorVisualTree::new(&gfx, hwnd, 1280, 900, 60, 22., M3DarkPalette::caelestia_default().surface, &spec, None)?;
        // Retarget the highlight before the first move has settled.
        let fonts = FontEngine::new()?;
        let mut motionwm = caelestia_core::motionwm::MotionWmState::default();
        let mut trail = WorkspaceTrailAnim::new();
        let monitor = motionwm.monitors.entry("test".into()).or_default();
        monitor.workspaces = vec![Default::default(); 3];
        monitor.workspaces[1].window_processes = vec!["chrome".into(), "pwsh".into()];
        monitor.workspaces[1].window_count = 2;
        // Workspace 0: empty (28dp), Workspace 1: 2 apps (28 + 20 = 48dp), Workspace 2: empty (28dp), 10dp group gaps.
        let expected_bounds = [(6., 34.), (44., 92.), (102., 130.)];
        for index in [0, 1, 1, 0, 2] {
            motionwm.monitors.get_mut("test").unwrap().active_workspace_idx = index;
            let snap = RenderSnapshot {
                palette: &M3DarkPalette::caelestia_default(), wall_luminance: 0.18,
                config: &ShellConfig::default(), motionwm: &motionwm, audio: &Default::default(),
                media: &Default::default(), network: &Default::default(), bluetooth: &Default::default(),
                battery: &Default::default(), lock_keys: &Default::default(), keyboard_layout: &KeyboardLayoutState::default(), weather: &Default::default(),
                gauges: &Default::default(), notifications: &[], tray_icons: &[],
                tasks: &Default::default(), active_icon: None, active_preview: None, brightness_pct: 0.5, wifi_radio: None, keep_awake: false, startup_enabled: false,
                wifi: &Default::default(), bluetooth_devices: &[], lyrics: None, spectrum: &[],
            };
            trail.step(0.04);
            tree.draw_bar_with(&fonts, |dc, off, layers| {
                draw_bar(dc, off, &fonts, &RenderCache::default(), &snap, "test", 60., 900., 1., false, &snap.config.bar.modules,
                    &mut trail, Some(layers), &mut Vec::new())?;
                assert_eq!((trail.start.to, trail.end.to), expected_bounds[index]);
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
            spec.top_panel = PanelProtrusion { span_start: rect.x, span_end: rect.right(), depth: rect.h };
            tree.update_clip(&gfx, &spec, Some(rect))?;
            tree.set_panel_bounds(Some(rect), Some((dash_w, dash_h)), p, p, BarPosition::Top)?;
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
        tree.set_panel_bounds(Some(open), Some(dashboard.size()), 1., 1., BarPosition::Top)?;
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
        let mut paints = [0; TABS];
        let mut hits = Vec::new();
        for tab in [1, 0, 2, 3, 4, 1] {
            dashboard.select(tab);
            for _ in 0..8 {
                dashboard.step(1. / 120.);
                tree.slide_dashboard(&gfx, &dashboard, M3DarkPalette::caelestia_default().primary,
                    &mut hits, |dc, _, page, regions| {
                        assert!(!page.active());
                        paints[page.tab() as usize] += 1;
                        dc.Clear(None);
                        let header_rect = RectF::new(0., 0., 60., page.body_top() - 1.);
                        let body_rect = RectF::new(0., page.body_top() + 14., 200., 120.);
                        for i in 0..TABS as u8 {
                            regions.push(PanelHitRegion {
                                rect: header_rect,
                                action: PanelClickAction::DashTab(i),
                            });
                        }
                        // Body hits (including overview DashTab tiles) must not survive during a slide.
                        regions.push(PanelHitRegion {
                            rect: body_rect,
                            action: PanelClickAction::DashTab(1),
                        });
                        regions.push(PanelHitRegion {
                            rect: body_rect,
                            action: PanelClickAction::MediaNext,
                        });
                        Ok(())
                    })?;
                assert_eq!(hits.len(), TABS);
                assert!(tree.panel_visual.Clip().is_ok());
                assert_eq!(tree.panel_visual.Size()?.X, dash_w);
                gfx.commit()?;
            }
        }
        assert_eq!(paints, [1; TABS]);
        tree.draw_panel_from(dashboard.size(), 0, |dc, _, _| {
            dc.Clear(None);
            Ok(())
        })?;
        assert!(tree.panel_visual.Brush().is_ok());
        assert_eq!(tree.panel_visual.Children()?.Count()?, 0);
        tree.set_panel_bounds(None, None, 0., 0., BarPosition::Left)?;
        assert!(!tree.panel_visual.IsVisible()?);
        // Draw a partially revealed popout after the large dashboard. Switching to
        // a much smaller panel shrinks the retained backing and requires a full
        // initialization paint first; subsequent paints use the bounded update rect.
        let small = (212.5, 74.);
        let reveal = RectF::new(60., 100., 40., small.1);
        // The first paint comes right after this, also while under a pixel shows.
        let sliver = RectF { w: 0.5, ..reveal };
        tree.set_panel_bounds(Some(sliver), Some(small), 0.3, 0.01, BarPosition::Left)?;
        assert_eq!(tree.panel_size, (256, 128));
        assert!(!tree.panel_visual.IsVisible()?);
        // A panel without a size leaves the surface alone.
        tree.set_panel_bounds(Some(sliver), Some((0., 0.)), 0.3, 0.01, BarPosition::Left)?;
        assert_eq!(tree.panel_size, (256, 128));
        tree.set_panel_bounds(Some(reveal), Some(small), 0.3, 0.2, BarPosition::Left)?;
        assert_eq!(tree.panel_size, (256, 128));
        assert_ne!(Some(tree.panel_size), backing);
        assert!(tree.panel_update_rect(small, 0).is_none());
        tree.draw_panel_from(small, 0, |dc, _, _| {
            dc.Clear(None);
            Ok(())
        })?;
        let update = tree.panel_update_rect(small, 0).unwrap();
        assert_eq!((update.left, update.top, update.right, update.bottom), (0, 0, 215, 76));
        let large = (dash_w + 128., dash_h);
        tree.set_panel_bounds(Some(open), Some(large), 1., 1., BarPosition::Top)?;
        assert!(tree.panel_update_rect(large, 100).is_none());
        tree.draw_panel_from(large, 100, |dc, _, left| {
            assert_eq!(left, 0);
            dc.Clear(None);
            Ok(())
        })?;
        drop(tree);
        // The frame and a popout build on every edge the bar can take.
        for side in [BarPosition::Left, BarPosition::Right, BarPosition::Top, BarPosition::Bottom] {
            let none = PanelProtrusion::default();
            let mut spec = FrameGeometrySpec { bar_side: side, top_panel: none, left_panel: none, right_panel: none, bottom_panel: none, ..spec };
            let mut tree =
                MonitorVisualTree::new(&gfx, hwnd, 1280, 900, 60, 22., M3DarkPalette::caelestia_default().surface, &spec, None)?;
            *spec.panel_mut(side) = PanelProtrusion { span_start: 300., span_end: 500., depth: 120. };
            let rect = match side {
                BarPosition::Left => RectF::new(60., 300., 120., 200.),
                BarPosition::Right => RectF::new(1100., 300., 120., 200.),
                BarPosition::Top => RectF::new(300., 60., 200., 120.),
                BarPosition::Bottom => RectF::new(300., 720., 200., 120.),
            };
            tree.update_clip(&gfx, &spec, Some(rect))?;
            tree.set_panel_bounds(Some(rect), Some((rect.w, rect.h)), 1., 1., side)?;
            let (at, size) = (tree.panel_visual.Offset()?, tree.panel_visual.Size()?);
            assert_eq!((at.X, at.Y, size.X, size.Y), (rect.x, rect.y, rect.w, rect.h), "{side:?}");
            gfx.commit()?;
        }
        DestroyWindow(hwnd)?;
    }
    Ok(())
}

#[test]
fn all_app_category_icons_ligate_in_bundled_material_symbols_font() -> Result<()> {
    use super::fonts::{FAMILY_ICONS, FontEngine};
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    };
    let fonts = FontEngine::new()?;
    let format = fonts.create_format(
        FAMILY_ICONS,
        20.0,
        FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        false,
    )?;
    let measure = |text: &str| -> Result<f32> {
        let layout = fonts.layout(&format, text, 400.0, 40.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok(metrics.width)
    };
    // Control: a non-existent ligature renders multiple ASCII glyphs wider than one em-box.
    assert!(measure("definitely_not_a_glyph")? > 40.0);
    for &icon in caelestia_core::motionwm::ALL_APP_CATEGORY_ICONS {
        let w = measure(icon)?;
        assert!(
            w > 0.0 && w <= 26.0,
            "icon ligature `{icon}` did not collapse to a single Material Symbols glyph (width={w})"
        );
    }
    Ok(())
}

#[test]
fn island_bar_renders_floating_capsule_with_clock_weather_and_battery() -> Result<()> {
    let mut config = ShellConfig::default();
    config.bar.style = "island".into();
    let palette = M3DarkPalette::caelestia_default();
    let mut motionwm = caelestia_core::motionwm::MotionWmState { connected: true, ..Default::default() };
    motionwm.monitors.insert(
        "mon0".into(),
        caelestia_core::motionwm::MotionWmMonitorState {
            active_workspace_idx: 2,
            workspaces: [
                vec!["chrome", "pwsh"],
                vec![],
                vec!["T3 Code", "Spotify", "Discord"],
                vec!["Obsidian"],
            ]
            .into_iter()
            .enumerate()
            .map(|(i, procs)| caelestia_core::motionwm::MotionWmWorkspace {
                name: (i + 1).to_string(),
                window_count: procs.len(),
                window_processes: procs.into_iter().map(Into::into).collect(),
                ..Default::default()
            })
            .collect(),
            ..Default::default()
        },
    );
    motionwm.focused_window = Some(caelestia_core::motionwm::MotionWmWindow {
        title: "caelestia-win".into(),
        process_name: "T3 Code (Beta)".into(),
        ..Default::default()
    });
    let weather = WeatherState {
        loaded: true,
        temp_c: 20.0,
        wmo_code: 1,
        description: "Mostly clear".into(),
        city: "Bangkok".into(),
        ..Default::default()
    };
    let battery = BatteryState { present: true, percent: 42, plugged_in: false, charging: false, mode: Some(1) };
    let snap = RenderSnapshot {
        palette: &palette,
        wall_luminance: 0.18,
        config: &config,
        motionwm: &motionwm,
        audio: &AudioState { volume: 0.65, ..Default::default() },
        media: &Default::default(),
        network: &NetworkState { connected: true, signal_pct: 80, ..Default::default() },
        bluetooth: &BluetoothState { powered: true, ..Default::default() },
        battery: &battery,
        lock_keys: &Default::default(),
        keyboard_layout: &KeyboardLayoutState::default(),
        weather: &weather,
        gauges: &Default::default(),
        notifications: &[],
        tray_icons: &[],
        tasks: &Default::default(), active_icon: None,
        active_preview: None,
        brightness_pct: 0.5,
        wifi_radio: Some(true),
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
        let (w, h) = (60u32, 1080u32);
        let bitmap = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let dc: ID2D1DeviceContext = target.cast()?;
        let mut hits = Vec::new();
        dc.BeginDraw();
        let res = draw_bar(
            &dc,
            POINT::default(),
            &fonts,
            &RenderCache::default(),
            &snap,
            "mon0",
            w as f32,
            h as f32,
            1.,
            false,
            &config.bar.modules,
            &mut WorkspaceTrailAnim::new(),
            None,
            &mut hits,
        );
        dc.EndDraw(None, None)?;
        res?;
        assert!(hits.iter().all(|hit| hit.rect.bottom() <= h as f32));
        assert!(hits.iter().any(|hit| matches!(hit.action, BarHitAction::Clock)));
        if let Ok(dir) = std::env::var("SHELL_RENDER_DIR") {
            let path = std::path::Path::new(&dir).join("island_bar.png");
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
            frame.SetSize(w, h)?;
            frame.WriteSource(&bitmap, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
    }
    Ok(())
}

#[test]
fn keyboard_layout_badge_and_popout_render_with_bounded_hits() -> Result<()> {
    let palette = M3DarkPalette::caelestia_default();
    let keyboard_layout = KeyboardLayoutState {
        active_hkl: 0x042A_042A,
        short_label: "VI".into(),
        language_name: "Vietnamese".into(),
        layout_name: "Vietnamese".into(),
        layouts: vec![
            KeyboardLayoutEntry {
                hkl: 0x0409_0409,
                short_label: "EN".into(),
                language_name: "English (United States)".into(),
                layout_name: "US".into(),
                locale_tag: "en-US".into(),
            },
            KeyboardLayoutEntry {
                hkl: 0x042A_042A,
                short_label: "VI".into(),
                language_name: "Vietnamese".into(),
                layout_name: "Vietnamese".into(),
                locale_tag: "vi-VN".into(),
            },
            KeyboardLayoutEntry {
                hkl: 0x0804_0804,
                short_label: "ZH".into(),
                language_name: "Chinese (Simplified)".into(),
                layout_name: "Microsoft Pinyin".into(),
                locale_tag: "zh-CN".into(),
            },
        ],
    };
    let motionwm = caelestia_core::motionwm::MotionWmState::default();
    let audio = AudioState { volume: 0.6, ..Default::default() };
    let media = MediaState::default();
    let network = NetworkState { connected: true, signal_pct: 80, ..Default::default() };
    let bluetooth = BluetoothState { powered: true, ..Default::default() };
    let battery = BatteryState { present: true, percent: 72, ..Default::default() };
    let lock_keys = LockKeysState::default();
    let weather = WeatherState::default();
    let gauges = SysGaugesState::default();
    let wifi = caelestia_core::devices::WifiList::default();
    macro_rules! make_snap {
        ($config:expr) => {
            RenderSnapshot {
                palette: &palette,
                wall_luminance: 0.18,
                config: $config,
                motionwm: &motionwm,
                audio: &audio,
                media: &media,
                network: &network,
                bluetooth: &bluetooth,
                battery: &battery,
                lock_keys: &lock_keys,
                keyboard_layout: &keyboard_layout,
                weather: &weather,
                gauges: &gauges,
                notifications: &[],
                tray_icons: &[],
                tasks: &Default::default(), active_icon: None,
                active_preview: None,
                brightness_pct: 0.5,
                wifi_radio: Some(true),
                keep_awake: false,
                startup_enabled: false,
                wifi: &wifi,
                bluetooth_devices: &[],
                lyrics: None,
                spectrum: &[],
            }
        };
    }
    let is_kb = |hit: &&HitRegion| matches!(hit.action, BarHitAction::Status(PopoutKind::KeyboardLayout));

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let fonts = FontEngine::new()?;
        let cache = RenderCache::default();

        let (bar_w, bar_h) = (60u32, 1080u32);
        let bar_bmp = wic.CreateBitmap(bar_w, bar_h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let bar_rt = factory.CreateWicBitmapRenderTarget(&bar_bmp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let bar_dc: ID2D1DeviceContext = bar_rt.cast()?;

        let render_bar = |config: &ShellConfig, modules: &[String]| -> Result<Vec<HitRegion>> {
            let snap = make_snap!(config);
            let mut hits = Vec::new();
            bar_dc.BeginDraw();
            let res = draw_bar(
                &bar_dc,
                POINT::default(),
                &fonts,
                &cache,
                &snap,
                "mon0",
                bar_w as f32,
                bar_h as f32,
                1.,
                false,
                modules,
                &mut WorkspaceTrailAnim::new(),
                None,
                &mut hits,
            );
            bar_dc.EndDraw(None, None)?;
            res?;
            assert!(
                hits.iter().all(|h| h.rect.x >= 0.0
                    && h.rect.y >= 0.0
                    && h.rect.right() <= bar_w as f32 + 0.5
                    && h.rect.bottom() <= bar_h as f32 + 0.5),
                "bar hit out of bounds: {hits:?}"
            );
            Ok(hits)
        };

        // 1. Default config (show_keyboard_layout == true): exactly 1 hit inside status_icons.
        let default_cfg = ShellConfig::default();
        assert!(default_cfg.bar.show_keyboard_layout);
        let default_hits = render_bar(&default_cfg, &default_cfg.bar.modules)?;
        let kb_default: Vec<_> = default_hits.iter().filter(is_kb).collect();
        assert_eq!(kb_default.len(), 1, "expected 1 keyboard_layout hit with default config");

        // 2. Legacy status_icons list lacking "keyboard_layout" still renders it when show_keyboard_layout == true.
        let mut legacy_cfg = ShellConfig::default();
        legacy_cfg.bar.status_icons = ["lock_status", "audio", "microphone", "network", "bluetooth", "battery"]
            .into_iter()
            .map(Into::into)
            .collect();
        legacy_cfg.bar.show_keyboard_layout = true;
        let legacy_hits = render_bar(&legacy_cfg, &legacy_cfg.bar.modules)?;
        let kb_legacy: Vec<_> = legacy_hits.iter().filter(is_kb).collect();
        assert_eq!(kb_legacy.len(), 1, "expected 1 keyboard_layout hit with legacy status_icons");
        let audio_legacy = legacy_hits
            .iter()
            .find(|h| matches!(h.action, BarHitAction::Status(PopoutKind::Audio)))
            .expect("audio hit present in status_icons");
        assert!(
            kb_legacy[0].rect.bottom() <= audio_legacy.rect.y + 0.5,
            "legacy injected keyboard_layout should sit inside status_icons ahead of audio"
        );

        // 3. show_keyboard_layout == false hides it from status_icons (both default and legacy lists).
        let mut hidden_cfg = ShellConfig::default();
        hidden_cfg.bar.show_keyboard_layout = false;
        let hidden_hits = render_bar(&hidden_cfg, &hidden_cfg.bar.modules)?;
        assert_eq!(hidden_hits.iter().filter(is_kb).count(), 0, "show_keyboard_layout=false must hide status icon");
        let mut hidden_legacy_cfg = legacy_cfg.clone();
        hidden_legacy_cfg.bar.show_keyboard_layout = false;
        let hidden_legacy_hits = render_bar(&hidden_legacy_cfg, &hidden_legacy_cfg.bar.modules)?;
        assert_eq!(
            hidden_legacy_hits.iter().filter(is_kb).count(),
            0,
            "show_keyboard_layout=false must hide legacy status icon"
        );

        // 4. Standalone "keyboard_layout" in bar.modules emits exactly 1 hit and suppresses status_icons copy.
        let mut standalone_cfg = ShellConfig::default();
        standalone_cfg.bar.show_keyboard_layout = true;
        let clock_idx = standalone_cfg
            .bar
            .modules
            .iter()
            .position(|m| m == "clock")
            .expect("default modules contain clock");
        standalone_cfg.bar.modules.insert(clock_idx, "keyboard_layout".into());
        let standalone_hits = render_bar(&standalone_cfg, &standalone_cfg.bar.modules)?;
        let kb_standalone: Vec<_> = standalone_hits.iter().filter(is_kb).collect();
        assert_eq!(kb_standalone.len(), 1, "standalone keyboard_layout must not duplicate inside status_icons");
        let clock_hit = standalone_hits
            .iter()
            .find(|h| matches!(h.action, BarHitAction::Clock))
            .expect("clock hit present");
        assert!(
            kb_standalone[0].rect.bottom() <= clock_hit.rect.y + 0.5,
            "standalone keyboard_layout placed before clock should render above clock"
        );

        // 5. PopoutKind::KeyboardLayout renders with bounded, non-overlapping hit regions and expected actions.
        let (pw, ph) = popout_size(
            PopoutKind::KeyboardLayout,
            PopoutContent { keyboard_layouts: 3, ..Default::default() },
        );
        assert!(pw > 0.0 && ph > 0.0, "KeyboardLayout popout must have positive size, got {pw}x{ph}");
        let pop_bmp = wic.CreateBitmap(
            pw.ceil() as u32,
            ph.ceil() as u32,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapCacheOnLoad,
        )?;
        let pop_rt = factory.CreateWicBitmapRenderTarget(&pop_bmp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
        let pop_dc: ID2D1DeviceContext = pop_rt.cast()?;
        let pop_snap = make_snap!(&default_cfg);
        let mut pop_hits = Vec::new();
        pop_dc.BeginDraw();
        let pop_res = draw_popout_panel(
            &pop_dc,
            POINT::default(),
            &fonts,
            &cache,
            &pop_snap,
            PopoutKind::KeyboardLayout,
            pw,
            ph,
            1.,
            None,
            0.,
            Hover::default(),
            &mut pop_hits,
        );
        pop_dc.EndDraw(None, None)?;
        pop_res?;

        for (i, a) in pop_hits.iter().enumerate() {
            assert!(
                a.rect.x >= 0.0
                    && a.rect.y >= 0.0
                    && a.rect.right() <= pw + 0.5
                    && a.rect.bottom() <= ph + 0.5,
                "KeyboardLayout popout hit out of bounds ({pw}x{ph}): {a:?}"
            );
            for b in &pop_hits[i + 1..] {
                let vertical_overlap = a.rect.y < b.rect.bottom() && b.rect.y < a.rect.bottom();
                assert!(
                    !vertical_overlap,
                    "KeyboardLayout popout hits overlap vertically: {a:?} vs {b:?}"
                );
            }
        }
        for expected in [
            PanelClickAction::SelectKeyboardLayout(0x0409_0409),
            PanelClickAction::SelectKeyboardLayout(0x042A_042A),
            PanelClickAction::SelectKeyboardLayout(0x0804_0804),
            PanelClickAction::OpenSettings("ms-settings:regionlanguage"),
        ] {
            assert!(
                pop_hits.iter().any(|h| h.action == expected),
                "KeyboardLayout popout missing expected hit {expected:?}; got {pop_hits:?}"
            );
        }
    }
    Ok(())
}
