//! Opt-in, visible presentation check using the production renderer and synthetic state.
//! Never switches real workspaces, registers hotkeys, reserves work areas or reads desktop content.
use super::*;
use caelestia_core::motionwm::{MotionWmMonitorState, MotionWmWindow, MotionWmWorkspace};
use caelestia_core::state::{KeyboardLayoutState, MediaTimeline, SharedBitmap};
use windows::UI::Color;
use windows_numerics::Vector2;

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[test]
#[ignore = "shows a temporary click-through overlay on the desktop"]
fn visible_motion() -> Result<()> {
    if std::env::var_os("CAELESTIA_MOTION_TEST").is_none() {
        return Ok(());
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _dq = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(shell_wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("CaelestiaShellWnd"),
            ..Default::default()
        });
    }
    let gfx = GraphicsEngine::new()?;
    let fonts = FontEngine::new()?;
    let config = ShellConfig::default();
    let palette = M3DarkPalette::caelestia_default();
    let mut hosts = Vec::new();
    let mut motionwm = MotionWmState::default();
    let compare = std::env::var_os("CAELESTIA_COMPARE_WORKSPACE").is_some();
    for (i, desc) in enumerate_monitors().into_iter().enumerate() {
        // The reference moves down from a short slot into a taller one.
        let first = if compare { "" } else { "chrome" };
        let workspaces = [first, "code", "", ""]
            .into_iter()
            .enumerate()
            .map(|(j, app)| MotionWmWorkspace {
                name: (j + 1).to_string(),
                window_count: usize::from(!app.is_empty()),
                window_processes: if app.is_empty() {
                    vec![]
                } else {
                    vec![app.into()]
                },
                ..Default::default()
            })
            .collect();
        motionwm.monitors.insert(
            desc.device_name.clone(),
            MotionWmMonitorState {
                workspaces,
                ..Default::default()
            },
        );
        hosts.push(MonitorHost::create(
            i, desc, hinst, &gfx, &config, &palette, false,
        )?);
    }
    let index = std::env::var("CAELESTIA_MOTION_MONITOR")
        .map(|v| v.parse::<usize>().expect("zero-based monitor index"))
        .unwrap_or(0);
    let device = hosts[index].desc.device_name.clone();
    let notices = ["Calendar", "Music", "Messages"].map(|name| NotificationItem {
        id: 1,
        app_name: name.into(),
        time_label: "12:38".into(),
        title: "Sample notification".into(),
        body: "Motion test".into(),
        icon: None,
    });
    let tray = (0..12)
        .map(|i| TrayIconInfo {
            hwnd: 0,
            uid: i,
            guid: None,
            pid: 0,
            callback_msg: 0,
            version: 0,
            hidden: false,
            tooltip: format!("Item {i}"),
            icon_bgra: Some(SharedBitmap::new((
                64,
                64,
                [195, 147 + i as u8 * 6, 173, 255].repeat(64 * 64),
            ))),
        })
        .collect::<Vec<_>>();
    let media = MediaState {
        active: true,
        playing: true,
        title: "The Moon and the Tides".into(),
        artist: "Island Radio".into(),
        timeline: Some(MediaTimeline {
            position: 92.,
            duration: 245.,
            rate: 1.,
            sampled_at: Instant::now(),
        }),
        art_bgra: Some(SharedBitmap::new((
            256,
            256,
            [112, 85, 142, 255].repeat(256 * 256),
        ))),
        ..Default::default()
    };
    let preview = WindowPreview {
        hwnd: 42,
        width: 1000,
        height: 740,
        bgra: [77, 58, 33, 255].repeat(740000),
    };
    let marker = gfx.compositor.CreateSpriteVisual()?;
    marker.SetSize(Vector2::new(10., 8.))?;
    let ink = gfx.compositor.CreateColorBrush()?;
    marker.SetBrush(&ink)?;
    hosts[index].tree.root.Children()?.InsertAtTop(&marker)?;
    let refresh = get_refresh_interval_s();
    let mut previous = Instant::now();
    let mut times = Vec::new();
    let mut id = 0u32;
    let scenes = [
        ("warm", 24),
        ("workspace", 192),
        ("hover", 48),
        ("audio", 40),
        ("network", 40),
        ("bluetooth", 30),
        ("battery", 32),
        ("tray", 52),
        ("preview", 44),
        ("pop_close", 32),
        ("dashboard", 90),
        ("media", 72),
        ("performance", 60),
        ("weather", 60),
        ("overview", 60),
        ("reverse", 90),
        ("dash_close", 34),
        ("session", 50),
        ("session_close", 34),
        ("notifications", 50),
        ("notifications_close", 34),
        ("toast", 50),
        ("toast_close", 34),
        ("osd", 50),
        ("osd_close", 34),
    ];
    let hold = (0.6 / refresh).ceil() as usize;
    let comparison = [("warm", 2 * hold), ("adjacent", 9 * hold)];
    let sequence = if compare {
        let host = &hosts[index];
        println!(
            "CAPTURE {} {} {}",
            host.visual_hwnd.0 as usize,
            host.bar_w_px,
            host.desc.scale()
        );
        std::io::Write::flush(&mut std::io::stdout()).unwrap();
        &comparison[..]
    } else {
        &scenes[..]
    };
    for &(scene, steps) in sequence {
        for step in 0..steps {
            let start = Instant::now();
            let dt = if step == 0 {
                refresh
            } else {
                start
                    .duration_since(previous)
                    .as_secs_f32()
                    .clamp(0.001, 0.05)
            };
            previous = start;
            pump();
            let h = &mut hosts[index];
            match scene {
                "workspace" | "adjacent" if step % (if compare { hold } else { 48 }) == 0 => {
                    let index = if compare {
                        1 - (step / hold) % 2
                    } else {
                        [1, 3, 0, 2][step / 48]
                    };
                    motionwm
                        .monitors
                        .get_mut(&device)
                        .unwrap()
                        .active_workspace_idx = index;
                    motionwm.focused_window = Some(MotionWmWindow {
                        handle: 42,
                        title: format!("Sample window {index}"),
                        process_name: "code".into(),
                        ..Default::default()
                    });
                    h.hover_bar(Some(index + 1));
                    for host in &mut hosts {
                        host.bar_dirty = true;
                    }
                }
                "hover" if step % 8 == 0 => h.hover_bar(Some(1 + step / 8 % 4)),
                "audio" | "network" | "bluetooth" | "battery" | "tray" | "preview" if step == 0 => {
                    h.hover_bar(None);
                    let kind = match scene {
                        "audio" => PopoutKind::Audio,
                        "network" => PopoutKind::Network,
                        "bluetooth" => PopoutKind::Bluetooth,
                        "battery" => PopoutKind::Battery,
                        "tray" => PopoutKind::TrayOverflow,
                        _ => PopoutKind::ActiveWindow,
                    };
                    // The snapshot below has a Wi-Fi radio, so the popout carries its switch.
                    let content = PopoutContent { tray_icons: tray.len(), wifi_switch: true, ..Default::default() };
                    let (w, height) = h.popout_target_dims_px(kind, &config, content);
                    let y = h.desc.height() as f32 * if scene == "preview" { 0.24 } else { 0.58 };
                    let open = h.popout_kind != PopoutKind::None;
                    h.popout_kind = kind;
                    h.popout_center_y = y;
                    let top = h.clamped_popout_y(y, height, &config);
                    for (a, x) in [
                        (&mut h.popout_y_anim, top),
                        (&mut h.popout_w_anim, w),
                        (&mut h.popout_h_anim, height),
                    ] {
                        if open {
                            a.set_target(x, 0.30, AnimCurve::ExpressiveDefaultSpatial);
                        } else {
                            a.snap(x);
                        }
                    }
                    h.popout_anim
                        .set_target(1., 0.36, AnimCurve::ExpressiveDefaultSpatial);
                    h.popout_content.snap(if open { 0. } else { 1. });
                    h.popout_content.set_target(1., 0.21, AnimCurve::Standard);
                    h.panel_dirty = true;
                }
                "tray" if step % 10 == 0 => {
                    h.panel_dirty = true;
                    h.hovered_tray_idx = Some(step / 10);
                    h.hovered_panel_idx = h.hovered_tray_idx;
                    h.hover_fade.snap(0.);
                    h.hover_fade
                        .set_target(1., 0.15, AnimCurve::ExpressiveFastEffects);
                }
                "pop_close" if step == 0 => h.popout_anim.set_target(0., 0.2, AnimCurve::Standard),
                "dashboard" if step == 0 => {
                    h.dash_open = true;
                    h.dash_anim
                        .set_target(1., 0.5, AnimCurve::ExpressiveDefaultSpatial);
                    h.cpu_anim.set_target(38., 0.36, AnimCurve::StandardDecel);
                    h.playback = PlaybackMotion::new(true);
                    h.render_cache.prewarm_media();
                    h.hovered_panel_idx = None;
                    h.panel_dirty = true;
                }
                "media" | "performance" | "weather" | "overview" if step == 0 => {
                    h.dashboard.select(match scene {
                        "media" => 1,
                        "performance" => 2,
                        "weather" => 3,
                        _ => 0,
                    });
                    h.panel_dirty = true;
                }
                "reverse" if step < 40 && step % 8 == 0 => {
                    h.dashboard.select([3, 0, 1, 2, 0][step / 8]);
                }
                "dash_close" if step == 0 => {
                    h.dash_open = false;
                    h.dash_anim.set_target(0., 0.22, AnimCurve::Standard);
                }
                "session" | "osd" | "toast" | "notifications" if step == 0 => {
                    h.layout_notifications(&notices, &config);
                    h.right_mode = match scene {
                        "osd" => RightPanelMode::Osd(OsdKind::Volume),
                        "notifications" => RightPanelMode::Notifications,
                        "toast" => {
                            h.active_toast = Some(notices[0].clone());
                            RightPanelMode::Toast
                        }
                        _ => RightPanelMode::Session,
                    };
                    h.right_anim
                        .set_target(1., 0.36, AnimCurve::ExpressiveDefaultSpatial);
                    h.panel_dirty = true;
                }
                "session_close" | "osd_close" | "toast_close" | "notifications_close"
                    if step == 0 =>
                {
                    h.right_anim.set_target(0., 0.2, AnimCurve::Standard)
                }
                _ => {}
            }
            let snap = RenderSnapshot {
                palette: &palette,
                wall_luminance: 0.18,
                config: &config,
                motionwm: &motionwm,
                audio: &AudioState {
                    volume: 0.65,
                    ..Default::default()
                },
                media: &media,
                network: &NetworkState::default(),
                bluetooth: &BluetoothState::default(),
                battery: &BatteryState::default(),
                lock_keys: &LockKeysState::default(),
                keyboard_layout: &KeyboardLayoutState::default(),
                weather: &WeatherState {
                    loaded: true,
                    city: "Sample".into(),
                    ..Default::default()
                },
                gauges: &SysGaugesState::default(),
                notifications: &notices,
                tray_icons: &tray,
                tasks: &Default::default(), active_icon: None,
                active_preview: Some(&preview),
                brightness_pct: 0.7,
                wifi_radio: Some(true),
                keep_awake: false,
                startup_enabled: false,
                wifi: &Default::default(), bluetooth_devices: &[], lyrics: None, spectrum: &[],
            };
            // A frame code in the corner lets a desktop-duplication trace detect missed commits.
            ink.SetColor(Color {
                A: 255,
                R: ((id * 67) % 256) as u8,
                G: 229,
                B: if compare {
                    // Mark each change of target independently of the moving pixels.
                    26 + 40 * motionwm.monitors[&device].active_workspace_idx as u8
                } else {
                    ((id / 256) * 40 + 26) as u8
                },
            })?;
            ShellApp::render_hosts(&mut hosts, &gfx, &fonts, &snap, dt, dt, true, &[])?;
            // The marker is owned by this test caller, so commit it even when
            // production render dirtiness is otherwise idle.
            gfx.commit()?;
            if hosts[index].dashboard.active() && hosts[index].dash_open {
                assert_eq!(hosts[index].panel_hits.len(), 4);
            }
            let host = &hosts[index];
            if let Some(r) = host.panel_input_target {
                assert!(r.x >= 0. && r.y >= 0.);
                assert!(
                    r.right() <= host.desc.width() as f32
                        && r.bottom() <= host.desc.height() as f32
                );
            }
            let work = start.elapsed().as_secs_f64() * 1000.;
            pump();
            let submit = start.elapsed().as_secs_f64() * 1000.;
            wait_for_frame();
            times.push((
                id,
                scene,
                step,
                work,
                submit,
                start.elapsed().as_secs_f64() * 1000.,
            ));
            id += 1;
        }
    }
    for h in hosts {
        h.destroy();
    }
    for (id, scene, step, work, submit, total) in times {
        println!("FRAME {id} {scene} {step} {work:.3} {submit:.3} {total:.3}");
    }
    Ok(())
}
