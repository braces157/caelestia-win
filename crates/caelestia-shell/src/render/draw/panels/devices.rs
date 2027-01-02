//! The Wi-Fi and Bluetooth popups.
use super::*;
use caelestia_core::devices::{DeviceKind, WifiNetwork};

const MAX_ROWS: usize = 5;
const ROW_STRIDE: f32 = 42.;
const ROW_H: f32 = 40.;
const LIST_HEADER: f32 = 28.;
const LIST_BOTTOM_GAP: f32 = 10.;
const SETTINGS_BLOCK: f32 = 55.;

/// How many rows the network list needs.
pub fn wifi_rows(list: &WifiList, radio: Option<bool>) -> usize {
    if radio == Some(false) {
        return 0;
    }
    match list {
        WifiList::Networks(nets) => nets.len().min(MAX_ROWS),
        WifiList::NoLocationPermission => 1,
        WifiList::Unavailable => 0,
    }
}

/// How many rows the device list needs.
pub fn bluetooth_rows(devices: &[BluetoothDevice], powered: bool) -> usize {
    if !powered {
        return 0;
    }
    devices.len().clamp(1, MAX_ROWS)
}

fn list_section_height(list_y: f32, rows: usize) -> f32 {
    let rows = rows.min(MAX_ROWS);
    // Rows occupy `rows * ROW_STRIDE - 2` (2px gap between rows), then bottom gap + settings button.
    list_y + LIST_HEADER + rows as f32 * ROW_STRIDE - 2. + LIST_BOTTOM_GAP + SETTINGS_BLOCK
}

pub(super) fn network_height(content: PopoutContent) -> f32 {
    let rows = content.wifi_rows.min(MAX_ROWS);
    if rows == 0 {
        if content.wifi_switch { 176. } else { 132. }
    } else {
        let list_y = if content.wifi_switch { 122. } else { 71. };
        list_section_height(list_y, rows)
    }
}

pub(super) fn bluetooth_height(content: PopoutContent) -> f32 {
    let rows = content.bluetooth_rows.min(MAX_ROWS);
    if rows == 0 { 132. } else { list_section_height(71., rows) }
}

fn wifi_signal_icon(signal: u8) -> &'static str {
    if signal >= 75 {
        "network_wifi"
    } else if signal >= 50 {
        "network_wifi_3_bar"
    } else if signal >= 25 {
        "network_wifi_2_bar"
    } else {
        "network_wifi_1_bar"
    }
}

fn bluetooth_kind_icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Audio => "headphones",
        DeviceKind::Input => "mouse",
        DeviceKind::Phone => "smartphone",
        DeviceKind::Computer => "computer",
        DeviceKind::Other => "bluetooth",
    }
}

fn small_battery_icon(pct: u8) -> &'static str {
    if pct >= 90 {
        "battery_full"
    } else if pct >= 75 {
        "battery_6_bar"
    } else if pct >= 60 {
        "battery_5_bar"
    } else if pct >= 45 {
        "battery_4_bar"
    } else if pct >= 30 {
        "battery_3_bar"
    } else if pct >= 15 {
        "battery_2_bar"
    } else if pct >= 5 {
        "battery_1_bar"
    } else {
        "battery_0_bar"
    }
}

fn draw_section_header(ui: &Panel<'_>, y: f32, label: &str) -> Result<()> {
    let w = ui.width();
    ui.line(18., y, w - 36.)?;
    ui.text(
        r(20., y + 7., w - 40., 18.),
        label,
        12.,
        ui.p.on_surface_variant,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
    )
}

fn draw_wifi_row(
    ui: &Panel<'_>,
    y: f32,
    net: &WifiNetwork,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let row = r(14., y, w - 28., ROW_H);
    ui.row_bg(row, net.connected, if net.connected { 0. } else { hover.at(hits.len()) })?;

    let icon_color = if net.connected { p.primary } else { p.on_surface_variant };
    ui.icon(r(row.x + 10., row.y, 24., row.h), wifi_signal_icon(net.signal), 19., icon_color)?;

    let mut right_edge = row.right() - 12.;
    if net.connected {
        ui.icon(r(row.right() - 32., row.y, 20., row.h), "check", 17., p.primary)?;
        right_edge = row.right() - 36.;
    }
    if net.secured {
        let lock_x = if net.connected { row.right() - 52. } else { row.right() - 31. };
        let lock_color = if net.connected { p.primary.with_alpha(0.75) } else { p.on_surface_variant.with_alpha(0.8) };
        ui.icon(r(lock_x, row.y, 18., row.h), "lock", 13.5, lock_color)?;
        right_edge = lock_x - 4.;
    }

    let text_x = row.x + 42.;
    let text_w = (right_edge - text_x).max(0.);
    if net.connected {
        ui.text(r(text_x, row.y + 4., text_w, 18.), &net.ssid, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        ui.text(r(text_x, row.y + 21., text_w, 16.), "Connected", 11., p.primary, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
    } else if net.known {
        ui.text(r(text_x, row.y + 4., text_w, 18.), &net.ssid, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        ui.text(
            r(text_x, row.y + 21., text_w, 16.),
            "Saved",
            11.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
    } else {
        ui.text(r(text_x, row.y, text_w, row.h), &net.ssid, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    }

    if !net.connected {
        let action = if net.known {
            PanelClickAction::WifiConnect(net.ssid.clone())
        } else {
            PanelClickAction::OpenSettings("ms-availablenetworks:")
        };
        hits.push(PanelHitRegion { rect: ui.px(row), action });
    }
    Ok(())
}

fn draw_location_permission_row(
    ui: &Panel<'_>,
    y: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let row = r(14., y, w - 28., ROW_H);
    let hot = hover.at(hits.len());
    ui.fill(row, 14., p.surface_container)?;
    ui.fill(row, 14., p.primary.with_alpha(0.12 * hot))?;
    ui.icon(r(row.x + 10., row.y, 24., row.h), "location_off", 18., p.primary)?;
    draw_text(
        ui.dc,
        ui.fonts,
        "Allow location access to list networks",
        FAMILY_SANS,
        12. * ui.scale,
        FontEngine::weight_medium(),
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        ui.px(r(row.x + 42., row.y + 2., row.w - 78., row.h - 4.)),
        p.on_surface,
        true,
    )?;
    ui.icon(r(row.right() - 32. + hot * 1.5, row.y - hot * 1.5, 20., row.h), "arrow_outward", 15., p.primary)?;
    hits.push(PanelHitRegion {
        rect: ui.px(row),
        action: PanelClickAction::OpenSettings("ms-settings:privacy-location"),
    });
    Ok(())
}

fn draw_bluetooth_row(
    ui: &Panel<'_>,
    y: f32,
    dev: &BluetoothDevice,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let row = r(14., y, w - 28., ROW_H);
    ui.row_bg(row, dev.connected, hover.at(hits.len()))?;

    let icon_color = if dev.connected { p.primary } else { p.on_surface_variant };
    ui.icon(r(row.x + 10., row.y, 24., row.h), bluetooth_kind_icon(dev.kind), 19., icon_color)?;

    let right_edge = if let Some(pct) = dev.battery {
        let pct = pct.min(100);
        let bat_color = if pct <= 20 { p.error } else { p.on_surface_variant };
        let pct_label = stack_fmt!(8, "{pct}%");
        ui.text(r(row.right() - 67., row.y, 36., row.h), pct_label.as_str(), 11.5, bat_color, DWRITE_TEXT_ALIGNMENT_TRAILING, true)?;
        ui.icon(r(row.right() - 29., row.y, 14., row.h), small_battery_icon(pct), 14.5, bat_color)?;
        row.right() - 71.
    } else if dev.connected {
        ui.icon(r(row.right() - 32., row.y, 20., row.h), "check", 17., p.primary)?;
        row.right() - 36.
    } else {
        row.right() - 12.
    };

        let text_x = row.x + 42.;
        let text_w = (right_edge - text_x).max(0.);
        if dev.connected {
            ui.text(r(text_x, row.y + 4., text_w, 18.), &dev.name, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            ui.text(r(text_x, row.y + 21., text_w, 16.), "Connected", 11., p.primary, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
        } else {
            ui.text(r(text_x, row.y, text_w, row.h), &dev.name, 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        }

    let action = match dev.kind {
        DeviceKind::Audio => PanelClickAction::BluetoothDevice(dev.id.clone()),
        _ => PanelClickAction::OpenSettings("ms-settings:bluetooth"),
    };
    hits.push(PanelHitRegion { rect: ui.px(row), action });
    Ok(())
}

pub(super) fn network(
    ui: &Panel<'_>, snap: &RenderSnapshot<'_>, switch: f32, hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let n = snap.network;
    let (title, sub) = if !n.connected {
        let wifi_off = snap.wifi_radio == Some(false);
        ("Network", if wifi_off { "Wi-Fi is off" } else { "Disconnected" }.into())
    } else if n.is_ethernet {
        ("Ethernet", "Connected".into())
    } else {
        (
            if n.ssid.is_empty() { "Wi-Fi" } else { n.ssid.as_str() },
            format!("Connected  ·  {}% signal", n.signal_pct),
        )
    };
    ui.summary(network_icon(n), title, &sub, n.connected)?;
    if snap.wifi_radio.is_some() {
        let row = r(14., 72., w - 28., 40.);
        let hot = hover.at(hits.len());
        ui.fill(row, 14., p.surface_container)?;
        ui.fill(row, 14., p.primary.with_alpha(0.12 * hot))?;
        ui.text(r(28., 72., w - 110., 40.), "Wi-Fi", 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        ui.switch(r(w - 68., 80., 42., 24.), switch, hot)?;
        hits.push(PanelHitRegion { rect: ui.px(row), action: PanelClickAction::WifiSwitch });
    }

    let rows = wifi_rows(snap.wifi, snap.wifi_radio);
    let list_y = if snap.wifi_radio.is_some() { 122. } else { 71. };
    let settings_y = ui.height() - SETTINGS_BLOCK;
    if rows > 0 && list_y + LIST_HEADER + ROW_H <= settings_y {
        draw_section_header(ui, list_y, "Networks")?;
        let rows_y = list_y + LIST_HEADER;
        match snap.wifi {
            WifiList::Networks(nets) => {
                for (i, net) in nets.iter().take(MAX_ROWS).enumerate() {
                    let y = rows_y + i as f32 * ROW_STRIDE;
                    if y + ROW_H > settings_y {
                        break;
                    }
                    draw_wifi_row(ui, y, net, hover, hits)?;
                }
            }
            WifiList::NoLocationPermission => {
                draw_location_permission_row(ui, rows_y, hover, hits)?;
            }
            WifiList::Unavailable => {}
        }
    }

    ui.settings(
        "Network settings",
        if n.is_ethernet { "ms-settings:network-ethernet" } else { "ms-settings:network-wifi" },
        hover,
        hits,
    )?;
    Ok(())
}

pub(super) fn bluetooth(
    ui: &Panel<'_>, snap: &RenderSnapshot<'_>, switch: f32, hover: Hover, hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    let b = snap.bluetooth;
    let detail = match (b.available, b.powered, b.connected_count) {
        (false, _, _) => "No adapter detected".into(),
        (_, false, _) => "Off".into(),
        (_, true, 0) => "On".into(),
        (_, true, 1) => "1 device connected".into(),
        (_, true, n) => format!("{n} devices connected"),
    };
    ui.summary(if b.powered { "bluetooth" } else { "bluetooth_disabled" }, "Bluetooth", &detail, b.powered)?;
    if b.available {
        ui.switch(r(w - 64., 27., 42., 24.), switch, hover.at(hits.len()))?;
        hits.push(PanelHitRegion { rect: ui.px(r(w - 72., 19., 58., 40.)), action: PanelClickAction::BluetoothSwitch });
    }

    let list_y = 71.;
    let settings_y = ui.height() - SETTINGS_BLOCK;
    if b.available && b.powered && list_y + LIST_HEADER + ROW_H <= settings_y {
        draw_section_header(ui, list_y, "Devices")?;
        let rows_y = list_y + LIST_HEADER;
        if snap.bluetooth_devices.is_empty() {
            let row = r(14., rows_y, w - 28., ROW_H);
            ui.icon(r(row.x + 10., row.y, 24., row.h), "bluetooth_searching", 18., p.outline)?;
            ui.text(
                r(row.x + 42., row.y, row.w - 54., row.h),
                "No paired devices",
                12.5,
                p.on_surface_variant,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            )?;
        } else {
            for (i, dev) in snap.bluetooth_devices.iter().take(MAX_ROWS).enumerate() {
                let y = rows_y + i as f32 * ROW_STRIDE;
                if y + ROW_H > settings_y {
                    break;
                }
                draw_bluetooth_row(ui, y, dev, hover, hits)?;
            }
        }
    }

    ui.settings("Bluetooth settings", "ms-settings:bluetooth", hover, hits)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::state::KeyboardLayoutState;
    use windows::Win32::{Graphics::{Direct2D::*, Imaging::*}, System::Com::*};
    use windows::core::Interface;

    fn sample_wifi() -> Vec<WifiNetwork> {
        vec![
            WifiNetwork {
                ssid: "Studio · Conference floor · Guest wireless network".into(),
                signal: 92,
                secured: true,
                connected: true,
                known: true,
            },
            WifiNetwork {
                ssid: "Home Fiber 5GHz".into(),
                signal: 68,
                secured: true,
                connected: false,
                known: true,
            },
            WifiNetwork {
                ssid: "Coffee Shop Open Guest Wi-Fi Extreme Length Name".into(),
                signal: 48,
                secured: false,
                connected: false,
                known: true,
            },
            WifiNetwork {
                ssid: "Neighbor-Mesh-6E-Ultra-Long-SSID-For-Ellipsis".into(),
                signal: 30,
                secured: true,
                connected: false,
                known: false,
            },
            WifiNetwork {
                ssid: "Lobby Free Wi-Fi".into(),
                signal: 12,
                secured: false,
                connected: false,
                known: false,
            },
            WifiNetwork {
                ssid: "Sixth Network Should Be Hidden".into(),
                signal: 8,
                secured: true,
                connected: false,
                known: false,
            },
        ]
    }

    fn sample_bluetooth() -> Vec<BluetoothDevice> {
        vec![
            BluetoothDevice {
                id: "bt-audio-1".into(),
                name: "WH-1000XM5 Noise Cancelling Studio Headphones".into(),
                connected: true,
                battery: Some(85),
                kind: DeviceKind::Audio,
            },
            BluetoothDevice {
                id: "bt-input-1".into(),
                name: "MX Master 3S Wireless Mouse".into(),
                connected: true,
                battery: Some(15),
                kind: DeviceKind::Input,
            },
            BluetoothDevice {
                id: "bt-phone-1".into(),
                name: "Pixel 9 Pro".into(),
                connected: true,
                battery: None,
                kind: DeviceKind::Phone,
            },
            BluetoothDevice {
                id: "bt-audio-2".into(),
                name: "AirPods Pro (Desk)".into(),
                connected: false,
                battery: None,
                kind: DeviceKind::Audio,
            },
            BluetoothDevice {
                id: "bt-comp-1".into(),
                name: "Workstation Laptop Ultra-Long-Name-Check".into(),
                connected: false,
                battery: Some(100),
                kind: DeviceKind::Computer,
            },
            BluetoothDevice {
                id: "bt-other-1".into(),
                name: "Sixth Device Hidden".into(),
                connected: false,
                battery: None,
                kind: DeviceKind::Other,
            },
        ]
    }

    #[test]
    fn row_counts_cover_all_states() {
        let nets = sample_wifi();
        assert_eq!(wifi_rows(&WifiList::Networks(nets.clone()), Some(true)), 5);
        assert_eq!(wifi_rows(&WifiList::Networks(nets.clone()), Some(false)), 0);
        assert_eq!(wifi_rows(&WifiList::Networks(vec![]), Some(true)), 0);
        assert_eq!(wifi_rows(&WifiList::NoLocationPermission, Some(true)), 1);
        assert_eq!(wifi_rows(&WifiList::NoLocationPermission, Some(false)), 0);
        assert_eq!(wifi_rows(&WifiList::Unavailable, Some(true)), 0);

        let devs = sample_bluetooth();
        assert_eq!(bluetooth_rows(&devs, true), 5);
        assert_eq!(bluetooth_rows(&devs, false), 0);
        assert_eq!(bluetooth_rows(&[], true), 1);
        assert_eq!(bluetooth_rows(&[], false), 0);
    }

    #[test]
    fn render_device_popups() -> Result<()> {
        let config = ShellConfig::default();
        let palette = M3DarkPalette::caelestia_default();
        let light = M3DarkPalette::light();
        let wifi_many = WifiList::Networks(sample_wifi());
        let wifi_perm = WifiList::NoLocationPermission;
        let wifi_empty = WifiList::Networks(vec![]);
        let bt_many = sample_bluetooth();
        let bt_other = vec![BluetoothDevice {
            id: "bt-other-only".into(),
            name: "Smart Tracker Tag".into(),
            connected: false,
            battery: Some(62),
            kind: DeviceKind::Other,
        }];

        let net_connected = NetworkState {
            connected: true,
            ssid: "Studio · Conference floor · Guest wireless network".into(),
            signal_pct: 92,
            ..Default::default()
        };
        let net_off = NetworkState::default();
        let bt_on = BluetoothState { available: true, powered: true, connected_count: 3 };
        let bt_on_empty = BluetoothState { available: true, powered: true, connected_count: 0 };
        let bt_off = BluetoothState { available: true, powered: false, connected_count: 0 };
        let bt_unavail = BluetoothState { available: false, powered: false, connected_count: 0 };

        let base = RenderSnapshot {
            palette: &palette,
            wall_luminance: 0.18,
            config: &config,
            motionwm: &Default::default(),
            audio: &Default::default(),
            media: &Default::default(),
            network: &net_connected,
            bluetooth: &bt_on,
            battery: &Default::default(),
            lock_keys: &Default::default(),
            keyboard_layout: &KeyboardLayoutState::default(),
            weather: &Default::default(),
            gauges: &Default::default(),
            notifications: &[],
            tray_icons: &[],
            tasks: &Default::default(), active_icon: None,
            active_preview: None,
            brightness_pct: 0.6,
            wifi_radio: Some(true),
            keep_awake: false,
            startup_enabled: false,
            wifi: &wifi_empty,
            bluetooth_devices: &[],
            lyrics: None,
            spectrum: &[],
        };
        type PopupCase<'a> = (&'a str, PopoutKind, f32, Hover, RenderSnapshot<'a>, Vec<PanelClickAction>);
        let cases: Vec<PopupCase<'_>> = vec![
                (
                    "wifi_many_1x",
                    PopoutKind::Network,
                    1.0,
                    Hover { index: Some(1), strength: 1.0 },
                    RenderSnapshot { wifi: &wifi_many, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::WifiConnect("Home Fiber 5GHz".into()),
                        PanelClickAction::WifiConnect("Coffee Shop Open Guest Wi-Fi Extreme Length Name".into()),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
                (
                    "wifi_many_175x",
                    PopoutKind::Network,
                    1.75,
                    Hover { index: Some(3), strength: 1.0 },
                    RenderSnapshot { wifi: &wifi_many, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::WifiConnect("Home Fiber 5GHz".into()),
                        PanelClickAction::WifiConnect("Coffee Shop Open Guest Wi-Fi Extreme Length Name".into()),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
                (
                    "wifi_permission_1x",
                    PopoutKind::Network,
                    1.0,
                    Hover { index: Some(1), strength: 1.0 },
                    RenderSnapshot { wifi: &wifi_perm, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::OpenSettings("ms-settings:privacy-location"),
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
                (
                    "wifi_permission_175x",
                    PopoutKind::Network,
                    1.75,
                    Hover::default(),
                    RenderSnapshot { wifi: &wifi_perm, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::OpenSettings("ms-settings:privacy-location"),
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
                (
                    "wifi_off_1x",
                    PopoutKind::Network,
                    1.0,
                    Hover::default(),
                    RenderSnapshot { network: &net_off, wifi_radio: Some(false), wifi: &wifi_many, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
                (
                    "bt_many_1x",
                    PopoutKind::Bluetooth,
                    1.0,
                    Hover { index: Some(1), strength: 1.0 },
                    RenderSnapshot { bluetooth_devices: &bt_many, ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::BluetoothDevice("bt-audio-1".into()),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::BluetoothDevice("bt-audio-2".into()),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "bt_many_175x",
                    PopoutKind::Bluetooth,
                    1.75,
                    Hover { index: Some(4), strength: 1.0 },
                    RenderSnapshot { bluetooth_devices: &bt_many, ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::BluetoothDevice("bt-audio-1".into()),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::BluetoothDevice("bt-audio-2".into()),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "bt_empty_1x",
                    PopoutKind::Bluetooth,
                    1.0,
                    Hover::default(),
                    RenderSnapshot { bluetooth: &bt_on_empty, bluetooth_devices: &[], ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "bt_empty_175x",
                    PopoutKind::Bluetooth,
                    1.75,
                    Hover::default(),
                    RenderSnapshot { bluetooth: &bt_on_empty, bluetooth_devices: &[], ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "bt_off_1x",
                    PopoutKind::Bluetooth,
                    1.0,
                    Hover::default(),
                    RenderSnapshot { bluetooth: &bt_off, bluetooth_devices: &bt_many, ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "bt_unavail_1x",
                    PopoutKind::Bluetooth,
                    1.0,
                    Hover::default(),
                    RenderSnapshot { bluetooth: &bt_unavail, bluetooth_devices: &bt_many, ..base },
                    vec![PanelClickAction::OpenSettings("ms-settings:bluetooth")],
                ),
                (
                    "bt_other_1x",
                    PopoutKind::Bluetooth,
                    1.0,
                    Hover::default(),
                    RenderSnapshot { bluetooth: &bt_on_empty, bluetooth_devices: &bt_other, ..base },
                    vec![
                        PanelClickAction::BluetoothSwitch,
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                        PanelClickAction::OpenSettings("ms-settings:bluetooth"),
                    ],
                ),
                (
                    "wifi_light_1x",
                    PopoutKind::Network,
                    1.0,
                    Hover { index: Some(1), strength: 1.0 },
                    RenderSnapshot { palette: &light, wifi: &wifi_many, ..base },
                    vec![
                        PanelClickAction::WifiSwitch,
                        PanelClickAction::WifiConnect("Home Fiber 5GHz".into()),
                        PanelClickAction::WifiConnect("Coffee Shop Open Guest Wi-Fi Extreme Length Name".into()),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-availablenetworks:"),
                        PanelClickAction::OpenSettings("ms-settings:network-wifi"),
                    ],
                ),
        ];

        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            for (name, kind, scale, hover, snap, expected) in cases {
                let content = PopoutContent {
                    wifi_switch: snap.wifi_radio.is_some(),
                    wifi_rows: wifi_rows(snap.wifi, snap.wifi_radio),
                    bluetooth_rows: bluetooth_rows(snap.bluetooth_devices, snap.bluetooth.powered),
                    ..Default::default()
                };
                let (lw, lh) = popout_size(kind, content);
                let (w, h) = ((lw * scale).round() as u32, (lh * scale).round() as u32);
                let bitmap = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let switch = match kind {
                    PopoutKind::Network => f32::from(u8::from(snap.wifi_radio == Some(true))),
                    PopoutKind::Bluetooth => f32::from(u8::from(snap.bluetooth.powered)),
                    _ => 0.,
                };
                let mut hits = Vec::new();
                dc.BeginDraw();
                draw_popout_panel(
                    &dc,
                    POINT::default(),
                    &fonts,
                    &cache,
                    &snap,
                    kind,
                    w as f32,
                    h as f32,
                    scale,
                    None,
                    switch,
                    hover,
                    &mut hits,
                )?;
                dc.EndDraw(None, None)?;

                let actions: Vec<_> = hits.iter().map(|h| h.action.clone()).collect();
                assert_eq!(actions, expected, "{name}");
                for hit in &hits {
                    assert!(
                        hit.rect.x >= 0.
                            && hit.rect.y >= 0.
                            && hit.rect.right() <= w as f32 + 0.5
                            && hit.rect.bottom() <= h as f32 + 0.5,
                        "{name}: out of bounds {hit:?} in ({w}, {h})"
                    );
                }
                assert!(
                    hits.windows(2).all(|pair| pair[0].rect.bottom() <= pair[1].rect.y + 0.5),
                    "{name}: overlapping hits {hits:?}"
                );

                if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                    let mut pixels = vec![0; (w * h * 4) as usize];
                    bitmap.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
                    for px in pixels.as_chunks_mut::<4>().0 {
                        let a = 255 - px[3] as u16;
                        for (v, c) in px.iter_mut().zip([snap.palette.surface.b, snap.palette.surface.g, snap.palette.surface.r]) {
                            *v = v.saturating_add((a * c as u16 / 255) as u8);
                        }
                    }
                    crate::write_png(&std::path::PathBuf::from(dir).join(format!("{name}.png")), w, h, &pixels);
                }
            }
        }
        Ok(())
    }
}
