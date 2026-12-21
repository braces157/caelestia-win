//! Event-driven system services:
//! - Battery / AC (`GetSystemPowerStatus` refreshed on `WM_POWERBROADCAST`)
//! - Wi-Fi (`WlanRegisterNotification` callback — zero polling!)
//! - Bluetooth (WinRT `Radio` state-changed event — zero polling!)
//! - Lock keys (`GetKeyState` helper triggered on keyboard/shell events)
//! - Brightness (Windows power notifications and DDC/CI monitor adjustment)
//! - On-demand System Gauges (CPU/RAM/Disk/Uptime — sampled ONLY while dashboard is open!)
//! - Free Weather via Open-Meteo over native WinHTTP (zero external TLS crate bloat!)

use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, Owned};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{HANDLE, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, HMONITOR, SRCCOPY,
};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::{
    WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
    WlanRegisterNotification, wlan_intf_opcode_current_connection, L2_NOTIFICATION_DATA,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WLAN_NOTIFICATION_SOURCE_ACM,
};
use windows::Win32::Storage::Xps::PRINT_WINDOW_FLAGS;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE,
};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_FORCEIFHUNG, EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT,
    SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL};
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;

use crate::event_bus::EventSender;
use caelestia_core::config::WeatherConfig;
use caelestia_core::state::{
    BatteryState, BluetoothState, ForecastDay, LockKeysState, NetworkState, ShellEvent,
    SharedBitmap, SysGaugesState, WeatherState, WindowIcon, WindowPreview,
};

// ============================================================================
// Battery & Lock Keys (Instant reads, invoked on WM_POWERBROADCAST / hook)
// ============================================================================

pub fn read_battery_state() -> BatteryState {
    let mut sps: SYSTEM_POWER_STATUS = unsafe { zeroed() };
    if unsafe { GetSystemPowerStatus(&mut sps) }.is_err() {
        return BatteryState::default();
    }
    let no_battery = (sps.BatteryFlag & 128) != 0 || sps.BatteryLifePercent == 255;
    BatteryState {
        present: !no_battery,
        percent: if no_battery { 100 } else { sps.BatteryLifePercent.min(100) },
        charging: (sps.BatteryFlag & 8) != 0,
        plugged_in: sps.ACLineStatus == 1,
    }
}

pub fn read_lock_keys() -> LockKeysState {
    unsafe {
        LockKeysState {
            caps_lock: (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0,
            num_lock: (GetKeyState(VK_NUMLOCK.0 as i32) & 1) != 0,
            scroll_lock: (GetKeyState(VK_SCROLL.0 as i32) & 1) != 0,
        }
    }
}

// ============================================================================
// Event-Driven Wi-Fi (WlanAPI Notification Callback)
// ============================================================================

static WLAN_SENDER: OnceLock<EventSender> = OnceLock::new();

unsafe extern "system" fn wlan_callback(data: *mut L2_NOTIFICATION_DATA, _ctx: *mut c_void) {
    if data.is_null() {
        return;
    }
    if let Some(tx) = WLAN_SENDER.get() {
        tx.send(ShellEvent::NetworkUpdated(query_network_state()));
    }
}

pub fn query_network_state() -> NetworkState {
    unsafe {
        let mut neg_ver = 0u32;
        let mut h_client = HANDLE::default();
        if WlanOpenHandle(2, None, &mut neg_ver, &mut h_client) != 0 {
            return NetworkState { connected: true, is_ethernet: true, ssid: "Ethernet".into(), signal_pct: 100 };
        }
        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let mut result = NetworkState { connected: false, is_ethernet: false, ssid: String::new(), signal_pct: 0 };
        if WlanEnumInterfaces(h_client, None, &mut list_ptr) == 0 && !list_ptr.is_null() {
            let count = (*list_ptr).dwNumberOfItems as usize;
            let items = std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count);
            for iface in items {
                let mut data_size = 0u32;
                let mut data_ptr: *mut c_void = std::ptr::null_mut();
                if WlanQueryInterface(
                    h_client,
                    &iface.InterfaceGuid,
                    wlan_intf_opcode_current_connection,
                    None,
                    &mut data_size,
                    &mut data_ptr,
                    None,
                ) == 0
                    && !data_ptr.is_null()
                {
                    let attrs = &*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES);
                    let ssid_len = (attrs.wlanAssociationAttributes.dot11Ssid.uSSIDLength as usize).min(32);
                    let ssid = String::from_utf8_lossy(
                        &attrs.wlanAssociationAttributes.dot11Ssid.ucSSID[..ssid_len],
                    )
                    .to_string();
                    let sig = attrs.wlanAssociationAttributes.wlanSignalQuality.min(100) as u8;
                    WlanFreeMemory(data_ptr);
                    result = NetworkState {
                        connected: true,
                        is_ethernet: false,
                        ssid,
                        signal_pct: sig,
                    };
                    break;
                }
            }
            WlanFreeMemory(list_ptr as *const c_void);
        } else {
            // No WLAN interfaces -> assume wired Ethernet on desktop
            result = NetworkState { connected: true, is_ethernet: true, ssid: "Ethernet".into(), signal_pct: 100 };
        }
        let _ = windows::Win32::NetworkManagement::WiFi::WlanCloseHandle(h_client, None);
        result
    }
}

pub fn spawn_network_and_bluetooth_services(sender: EventSender) {
    let _ = WLAN_SENDER.set(sender.clone());
    // Wi-Fi notification listener (stays alive with handle open; zero polling!)
    let tx_wifi = sender.clone();
    thread::Builder::new()
        .name("wlan-events".into())
        .spawn(move || {
            tx_wifi.send(ShellEvent::NetworkUpdated(query_network_state()));
            unsafe {
                let mut neg = 0u32;
                let mut h = HANDLE::default();
                if WlanOpenHandle(2, None, &mut neg, &mut h) == 0 {
                    let _ = WlanRegisterNotification(
                        h,
                        WLAN_NOTIFICATION_SOURCE_ACM,
                        true,
                        Some(wlan_callback),
                        None,
                        None,
                        None,
                    );
                    // Park thread indefinitely so the Wlan notification handle stays registered at 0% CPU
                    loop {
                        thread::park();
                    }
                }
            }
        })
        .ok();

    // Bluetooth WinRT Radio listener (zero polling!)
    let tx_bt = sender;
    thread::Builder::new()
        .name("winrt-bt".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let Ok(op) = Radio::GetRadiosAsync() else {
                tx_bt.send(ShellEvent::BluetoothUpdated(BluetoothState::default()));
                return;
            };
            let Ok(radios) = op.get() else {
                tx_bt.send(ShellEvent::BluetoothUpdated(BluetoothState::default()));
                return;
            };
            let mut bt_radio: Option<Radio> = None;
            for r in radios {
                if r.Kind().ok() == Some(RadioKind::Bluetooth) {
                    bt_radio = Some(r);
                    break;
                }
            }
            if let Some(radio) = bt_radio {
                let powered = radio.State().ok() == Some(RadioState::On);
                tx_bt.send(ShellEvent::BluetoothUpdated(BluetoothState {
                    available: true,
                    powered,
                    connected_count: 0,
                }));
                let tx_cb = tx_bt.clone();
                let _ = radio.StateChanged(&TypedEventHandler::<Radio, windows::core::IInspectable>::new(
                    move |sender_r, _| {
                        let on = sender_r
                            .as_ref()
                            .and_then(|r| r.State().ok())
                            .map(|s| s == RadioState::On)
                            .unwrap_or(false);
                        tx_cb.send(ShellEvent::BluetoothUpdated(BluetoothState {
                            available: true,
                            powered: on,
                            connected_count: 0,
                        }));
                        Ok(())
                    },
                ));
                loop {
                    thread::park();
                }
            } else {
                tx_bt.send(ShellEvent::BluetoothUpdated(BluetoothState::default()));
            }
        })
        .ok();
}

// ============================================================================
// Windows brightness notifications and DDC/CI monitor control
// ============================================================================

pub struct BrightnessNotifications {
    _registration: Owned<HPOWERNOTIFY>,
    previous: Option<u8>,
}

impl BrightnessNotifications {
    pub fn register(hwnd: HWND) -> Option<Self> {
        unsafe {
            let handle = RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
            .ok()?;
            Some(Self {
                _registration: Owned::new(handle),
                previous: None,
            })
        }
    }

    pub fn update(&mut self, level: u8) -> Option<ShellEvent> {
        // Windows sends the current value on registration, including after display changes.
        let previous = self.previous.replace(level);
        (previous != Some(level)).then_some(ShellEvent::BrightnessUpdated {
            percent: f32::from(level) / 100.0,
            show_osd: previous.is_some(),
        })
    }
}

/// Read the variable-length payload while Windows still owns the message.
///
/// # Safety
/// `setting` must be null or a live PBT_POWERSETTINGCHANGE payload.
pub unsafe fn brightness_level(setting: *const POWERBROADCAST_SETTING) -> Option<u8> {
    if setting.is_null() {
        return None;
    }
    unsafe {
        if (*setting).PowerSetting != GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS
            || (*setting).DataLength != size_of::<u32>() as u32
        {
            return None;
        }
        let value = (&raw const (*setting).Data).cast::<u32>().read_unaligned();
        (value <= 100).then_some(value as u8)
    }
}

#[cfg(test)]
mod brightness_tests {
    use super::*;
    use windows::core::GUID;

    #[test]
    fn brightness_only_pops_up_for_changes() {
        let mut listener = BrightnessNotifications {
            _registration: Owned::default(),
            previous: None,
        };
        let mut update = |level| match listener.update(level) {
            Some(ShellEvent::BrightnessUpdated { percent, show_osd }) => Some((percent, show_osd)),
            None => None,
            _ => unreachable!(),
        };
        assert_eq!(update(80), Some((0.8, false)));
        assert_eq!(update(80), None);
        assert_eq!(update(0), Some((0.0, true)));
        assert_eq!(update(0), None);
        assert_eq!(update(100), Some((1.0, true)));
    }

    #[test]
    fn brightness_requires_a_valid_windows_percentage() {
        // POWERBROADCAST_SETTING with its trailing Data array sized for a DWORD.
        #[repr(C)]
        struct Message {
            guid: GUID,
            length: u32,
            value: u32,
        }
        let read = |guid, length, value| {
            let msg = Message { guid, length, value };
            unsafe { brightness_level((&raw const msg).cast()) }
        };
        let guid = GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
        assert_eq!(read(guid, 4, 75), Some(75));
        assert_eq!(read(guid, 4, 256), None);
        assert_eq!(read(guid, 1, 75), None);
        assert_eq!(read(GUID::default(), 4, 75), None);
        assert_eq!(unsafe { brightness_level(std::ptr::null()) }, None);
    }

    #[test]
    fn brightness_steps_preserve_clamping_and_rounding_in_order() {
        // At ceiling 100, +5 clamps to 100, then -5 reaches 95 (must not cancel to 100).
        assert_eq!(apply_brightness_steps(0, 100, 100, &[5, -5]), Some(95));
        // At floor 0, -5 clamps to 0, then +5 reaches 5.
        assert_eq!(apply_brightness_steps(0, 0, 100, &[-5, 5]), Some(5));
        // Non-100 span preserves per-step integer truncation.
        assert_eq!(apply_brightness_steps(0, 10, 50, &[5, 5]), Some(14));
        assert_eq!(apply_brightness_steps(10, 10, 10, &[5]), None);
        assert_eq!(apply_brightness_steps(0, 50, 100, &[]), None);
    }

    #[test]
    fn brightness_queue_preserves_all_steps_past_64_and_across_monitors() {
        let mut queue = VecDeque::new();
        enqueue_brightness_step(&mut queue, 1, 5);
        for _ in 0..32 {
            enqueue_brightness_step(&mut queue, 1, -5);
            enqueue_brightness_step(&mut queue, 1, 5);
        }
        enqueue_brightness_step(&mut queue, 2, -5);

        let (hmon1, deltas1) = queue.pop_front().unwrap();
        assert_eq!(hmon1, 1);
        assert_eq!(deltas1.len(), 65);
        assert_eq!(apply_brightness_steps(0, 50, 100, &deltas1), Some(55));

        let (hmon2, deltas2) = queue.pop_front().unwrap();
        assert_eq!(hmon2, 2);
        assert_eq!(deltas2, vec![-5]);
    }
}

fn apply_brightness_steps(min_b: u32, cur_b: u32, max_b: u32, deltas: &[i32]) -> Option<u32> {
    if max_b <= min_b || deltas.is_empty() {
        return None;
    }
    let span = (max_b - min_b) as i64;
    let mut cur = cur_b.clamp(min_b, max_b) as i64;
    for &delta_pct in deltas {
        let step = (span * delta_pct as i64) / 100;
        cur = (cur + step).clamp(min_b as i64, max_b as i64);
    }
    Some(cur as u32)
}

fn adjust_monitor_brightness_steps(hmon: isize, deltas: &[i32]) -> Option<f32> {
    if deltas.is_empty() {
        return None;
    }
    unsafe {
        let mut count = 0u32;
        if GetNumberOfPhysicalMonitorsFromHMONITOR(HMONITOR(hmon as *mut _), &mut count).is_err()
            || count == 0
        {
            return None;
        }
        let mut mons = vec![PHYSICAL_MONITOR::default(); count as usize];
        if GetPhysicalMonitorsFromHMONITOR(HMONITOR(hmon as *mut _), &mut mons).is_err() {
            return None;
        }
        let mut result_pct = None;
        let h_phys = mons[0].hPhysicalMonitor;
        let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 100u32);
        if GetMonitorBrightness(h_phys, &mut min_b, &mut cur_b, &mut max_b) != 0
            && let Some(next) = apply_brightness_steps(min_b, cur_b, max_b, deltas)
            && SetMonitorBrightness(h_phys, next) != 0
        {
            result_pct = Some((next - min_b) as f32 / (max_b - min_b) as f32);
        }
        let _ = DestroyPhysicalMonitors(&mons);
        result_pct
    }
}

fn enqueue_brightness_step(pending: &mut VecDeque<(isize, Vec<i32>)>, hmon: isize, delta_pct: i32) {
    if let Some((_, queued_deltas)) = pending.iter_mut().find(|(m, _)| *m == hmon) {
        queued_deltas.push(delta_pct);
    } else {
        pending.push_back((hmon, vec![delta_pct]));
    }
}

#[derive(Clone)]
pub struct BrightnessController {
    pending: Arc<(Mutex<VecDeque<(isize, Vec<i32>)>>, Condvar)>,
}

impl BrightnessController {
    pub fn adjust(&self, hmon: isize, delta_pct: i32) {
        let (lock, cvar) = &*self.pending;
        {
            let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
            enqueue_brightness_step(&mut pending, hmon, delta_pct);
        }
        cvar.notify_one();
    }
}

pub fn spawn_brightness_service(sender: EventSender) -> BrightnessController {
    let pending = Arc::new((Mutex::new(VecDeque::<(isize, Vec<i32>)>::new()), Condvar::new()));
    let worker_pending = pending.clone();
    let _ = thread::Builder::new()
        .name("brightness-ddc".into())
        .spawn(move || {
            let (lock, cvar) = &*worker_pending;
            loop {
                let (hmon, deltas) = {
                    let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(job) = queue.pop_front() {
                            break job;
                        }
                        queue = cvar.wait(queue).unwrap_or_else(|e| e.into_inner());
                    }
                };
                if let Some(percent) = adjust_monitor_brightness_steps(hmon, &deltas) {
                    sender.send(ShellEvent::BrightnessUpdated {
                        percent,
                        show_osd: true,
                    });
                }
            }
        });
    BrightnessController { pending }
}

// ============================================================================
// On-Demand System Gauges (PDH % Processor Utility matching Windows Task Manager!
// Sampled ONLY when Dashboard is visible — zero steady-state polling!)
// ============================================================================

struct PdhCpuState {
    query: isize,
    counter: isize,
    primed: bool,
}

static GPU_NAME_CACHE: OnceLock<String> = OnceLock::new();
static CPU_NAME_CACHE: OnceLock<String> = OnceLock::new();

pub fn set_detected_gpu_name(name: String) {
    let _ = GPU_NAME_CACHE.set(name);
}

fn read_cpu_name() -> &'static str {
    CPU_NAME_CACHE.get_or_init(|| {
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let mut buf = [0u16; 128];
        let mut sz = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                windows::core::w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                windows::core::w!("ProcessorNameString"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut sz),
            )
            .is_ok()
        };
        if ok {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
        "Processor".into()
    })
}

fn cached_gpu_name() -> String {
    GPU_NAME_CACHE.get().cloned().unwrap_or_else(|| "Hardware GPU".into())
}
static PDH_CPU: OnceLock<Mutex<Option<PdhCpuState>>> = OnceLock::new();
static PREV_CPU_TIMES: OnceLock<Mutex<(u64, u64, u64)>> = OnceLock::new();
static LAST_CPU_PCT: OnceLock<Mutex<f32>> = OnceLock::new();

struct NetSampleState {
    prev_in: u64,
    prev_out: u64,
    prev_at: Instant,
    down_bps: f32,
    up_bps: f32,
    down_hist: Vec<f32>,
    up_hist: Vec<f32>,
}

static NET_THROUGHPUT: OnceLock<Mutex<NetSampleState>> = OnceLock::new();

fn read_total_net_octets() -> (u64, u64) {
    unsafe {
        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table_ptr).is_err() || table_ptr.is_null() {
            return (0, 0);
        }
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        let mut total_in = 0u64;
        let mut total_out = 0u64;
        for row in rows {
            // Skip software loopback (24) and down/tunnel interfaces so numbers match Task Manager!
            if row.OperStatus == IfOperStatusUp
                && row.Type != 24
                && row.Type != 131
                && row.InterfaceAndOperStatusFlags._bitfield & 0x01 != 0
            {
                total_in = total_in.saturating_add(row.InOctets);
                total_out = total_out.saturating_add(row.OutOctets);
            }
        }
        FreeMibTable(table_ptr as *const c_void);
        (total_in, total_out)
    }
}

fn sample_network_throughput(record_point: bool) -> (f32, f32, Vec<f32>, Vec<f32>) {
    let (cur_in, cur_out) = read_total_net_octets();
    let now = Instant::now();
    let lock = NET_THROUGHPUT.get_or_init(|| {
        Mutex::new(NetSampleState {
            prev_in: cur_in,
            prev_out: cur_out,
            prev_at: now,
            down_bps: 0.0,
            up_bps: 0.0,
            down_hist: Vec::with_capacity(28),
            up_hist: Vec::with_capacity(28),
        })
    });
    if let Ok(mut st) = lock.lock() {
        let dt = now.duration_since(st.prev_at).as_secs_f32();
        if dt >= 0.2 {
            let din = cur_in.saturating_sub(st.prev_in) as f32 / dt;
            let dout = cur_out.saturating_sub(st.prev_out) as f32 / dt;
            st.prev_in = cur_in;
            st.prev_out = cur_out;
            st.prev_at = now;
            st.down_bps = din;
            st.up_bps = dout;
            if record_point {
                st.down_hist.push(din);
                st.up_hist.push(dout);
                if st.down_hist.len() > 24 {
                    st.down_hist.remove(0);
                }
                if st.up_hist.len() > 24 {
                    st.up_hist.remove(0);
                }
            }
        }
        (st.down_bps, st.up_bps, st.down_hist.clone(), st.up_hist.clone())
    } else {
        (0.0, 0.0, Vec::new(), Vec::new())
    }
}

fn pdh_state() -> &'static Mutex<Option<PdhCpuState>> {
    PDH_CPU.get_or_init(|| {
        let init = unsafe {
            let mut query = PDH_HQUERY::default();
            let mut counter = PDH_HCOUNTER::default();
            if PdhOpenQueryW(None, 0, &mut query) == 0 {
                // Windows 11 Build 26100+ Task Manager uses % Processor Time (not turbo-inflated % Processor Utility!)
                let status = PdhAddEnglishCounterW(
                    query,
                    windows::core::w!("\\Processor Information(_Total)\\% Processor Time"),
                    0,
                    &mut counter,
                );
                let ok = if status == 0 {
                    true
                } else {
                    PdhAddEnglishCounterW(
                        query,
                        windows::core::w!("\\Processor(_Total)\\% Processor Time"),
                        0,
                        &mut counter,
                    ) == 0
                };
                if ok {
                    let _ = PdhCollectQueryData(query);
                    Some(PdhCpuState {
                        query: query.0 as isize,
                        counter: counter.0 as isize,
                        primed: false,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        };
        Mutex::new(init)
    })
}

/// Resets the baseline right when the dashboard opens so the follow-up reading reflects
/// live CPU right now rather than a stale multi-minute average since the previous open.
pub fn prime_cpu_tracker() {
    if let Ok(mut g) = pdh_state().lock() {
        if let Some(ref mut st) = *g {
            unsafe {
                let _ = PdhCollectQueryData(PDH_HQUERY(st.query as *mut _));
            }
            st.primed = true;
        }
    }
    unsafe {
        let (mut idle, mut kernel, mut user) = (zeroed(), zeroed(), zeroed());
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let to_u64 = |ft: windows::Win32::Foundation::FILETIME| {
                ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
            };
            let cur = (to_u64(idle), to_u64(kernel), to_u64(user));
            let lock = PREV_CPU_TIMES.get_or_init(|| Mutex::new(cur));
            if let Ok(mut prev) = lock.lock() {
                *prev = cur;
            }
        }
    }
    // Also refresh baseline network octets so first delta after dashboard opens is live!
    let _ = sample_network_throughput(false);
}

pub fn sample_sys_gauges() -> SysGaugesState {
    let mut cpu_pct = LAST_CPU_PCT.get_or_init(|| Mutex::new(0.0)).lock().map(|g| *g).unwrap_or(0.0);
    let mut got_pdh = false;
    if let Ok(mut g) = pdh_state().lock() {
        if let Some(ref mut st) = *g {
            unsafe {
                if PdhCollectQueryData(PDH_HQUERY(st.query as *mut _)) == 0 && st.primed {
                    let mut val: PDH_FMT_COUNTERVALUE = zeroed();
                    if PdhGetFormattedCounterValue(
                        PDH_HCOUNTER(st.counter as *mut _),
                        PDH_FMT_DOUBLE,
                        None,
                        &mut val,
                    ) == 0
                    {
                        let v = val.Anonymous.doubleValue;
                        if v.is_finite() {
                            cpu_pct = (v as f32).clamp(0.0, 100.0);
                            got_pdh = true;
                        }
                    }
                }
                st.primed = true;
            }
        }
    }
    if !got_pdh {
        unsafe {
            let (mut idle, mut kernel, mut user) = (zeroed(), zeroed(), zeroed());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let to_u64 = |ft: windows::Win32::Foundation::FILETIME| {
                    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
                };
                let (i, k, u) = (to_u64(idle), to_u64(kernel), to_u64(user));
                let lock = PREV_CPU_TIMES.get_or_init(|| Mutex::new((i, k, u)));
                if let Ok(mut prev) = lock.lock() {
                    let di = i.saturating_sub(prev.0);
                    let dk = k.saturating_sub(prev.1);
                    let du = u.saturating_sub(prev.2);
                    let total = dk + du;
                    if total > 0 {
                        cpu_pct = (((total.saturating_sub(di)) as f64 / total as f64) * 100.0) as f32;
                    }
                    *prev = (i, k, u);
                }
            }
        }
    }
    if let Ok(mut last) = LAST_CPU_PCT.get_or_init(|| Mutex::new(0.0)).lock() {
        *last = cpu_pct.clamp(0.0, 100.0);
    }

    let mut ms: MEMORYSTATUSEX = unsafe { zeroed() };
    ms.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    let (ram_used_gb, ram_total_gb) = if unsafe { GlobalMemoryStatusEx(&mut ms) }.is_ok() {
        let total = ms.ullTotalPhys as f32 / (1024.0 * 1024.0 * 1024.0);
        let used = (ms.ullTotalPhys - ms.ullAvailPhys) as f32 / (1024.0 * 1024.0 * 1024.0);
        (used, total)
    } else {
        (0.0, 0.0)
    };

    let mut free_avail = 0u64;
    let mut total_bytes = 0u64;
    let mut total_free = 0u64;
    let (disk_used_pct, disk_used_gb, disk_total_gb) = if unsafe {
        GetDiskFreeSpaceExW(
            windows::core::w!("C:\\"),
            Some(&mut free_avail),
            Some(&mut total_bytes),
            Some(&mut total_free),
        )
    }
    .is_ok()
        && total_bytes > 0
    {
        let used = total_bytes.saturating_sub(total_free);
        let pct = ((used as f64 / total_bytes as f64) * 100.0) as f32;
        let used_gb = used as f32 / (1024.0 * 1024.0 * 1024.0);
        let total_gb = total_bytes as f32 / (1024.0 * 1024.0 * 1024.0);
        (pct, used_gb, total_gb)
    } else {
        (0.0, 0.0, 0.0)
    };

    let (net_down_bps, net_up_bps, net_down_hist, net_up_hist) = sample_network_throughput(true);

    SysGaugesState {
        cpu_pct: cpu_pct.clamp(0.0, 100.0),
        ram_used_gb,
        ram_total_gb,
        disk_used_pct: disk_used_pct.clamp(0.0, 100.0),
        disk_used_gb,
        disk_total_gb,
        uptime_secs: unsafe { GetTickCount64() / 1000 },
        cpu_name: read_cpu_name().to_string(),
        gpu_name: cached_gpu_name(),
        net_down_bps,
        net_up_bps,
        net_down_hist,
        net_up_hist,
    }
}

/// Keep executable I/O and WM_GETICON timeouts off the UI and GlazeWM threads.
pub fn spawn_window_icons(sender: EventSender) -> std::sync::mpsc::Sender<(String, u64)> {
    let (tx, requests) = std::sync::mpsc::channel::<(String, u64)>();
    std::thread::Builder::new()
        .name("window-icons".into())
        .spawn(move || {
            while let Ok(request) = requests.recv() {
                let (window_id, handle) = requests.try_iter().last().unwrap_or(request);
                let hwnd = HWND(handle as *mut c_void);
                if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool() {
                    continue;
                }
                if let Some(image) = application_icon(hwnd).or_else(|| window_icon(hwnd)) {
                    sender.send(ShellEvent::WindowIconReady(WindowIcon {
                        window_id, hwnd: handle, bgra: SharedBitmap::new(image),
                    }));
                }
            }
        })
        .ok();
    tx
}

// Browser window icons can be small, profile-badged variants. Prefer a large
// resource from the running app, keeping the window icon for inaccessible apps.
fn application_icon(hwnd: HWND) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0;
    let mut path = [0u16; 260];
    let mut len = path.len() as u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len);
        let _ = windows::Win32::Foundation::CloseHandle(process);
        result.ok()?;
    }
    executable_icon(&path)
}

pub(crate) fn executable_icon(path: &[u16; 260]) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON, PrivateExtractIconsW};
    if !path.contains(&0) { return None; }
    let mut icons = [HICON::default()];
    unsafe {
        if PrivateExtractIconsW(path, 0, 256, 256, Some(&mut icons), None, 0) != 1 || icons[0].is_invalid() {
            return None;
        }
        let image = super::tray::rasterize_icon::<256>(icons[0]);
        let _ = DestroyIcon(icons[0]);
        image
    }
}

/// Capture the scaled window off-thread only when the popout opens.
pub fn capture_window_preview(hwnd_raw: u64, max_w: u32, max_h: u32) -> Option<WindowPreview> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow};
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let sw = (wr.right - wr.left).max(0) as u32;
        let sh = (wr.bottom - wr.top).max(0) as u32;
        if sw < 32 || sh < 32 {
            return None;
        }
        let scale = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32).min(1.0);
        let dw = ((sw as f32 * scale).round() as u32).max(16);
        let dh = ((sh as f32 * scale).round() as u32).max(16);

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let src_dc = CreateCompatibleDC(Some(screen_dc));
        if src_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let src_bmp = CreateCompatibleBitmap(screen_dc, sw as i32, sh as i32);
        if src_bmp.is_invalid() {
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let old_src = SelectObject(src_dc, src_bmp.into());

        // PW_RENDERFULLCONTENT (2) captures DirectComposition/Electron/Chromium GPU windows on Win11!
        let printed = windows::Win32::Storage::Xps::PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool();
        if !printed {
            let _ = SelectObject(src_dc, old_src);
            let _ = DeleteObject(src_bmp.into());
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }

        let dst_dc = CreateCompatibleDC(Some(screen_dc));
        if dst_dc.is_invalid() {
            let _ = SelectObject(src_dc, old_src);
            let _ = DeleteObject(src_bmp.into());
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let dst_bmp = CreateCompatibleBitmap(screen_dc, dw as i32, dh as i32);
        if dst_bmp.is_invalid() {
            let _ = DeleteDC(dst_dc);
            let _ = SelectObject(src_dc, old_src);
            let _ = DeleteObject(src_bmp.into());
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let old_dst = SelectObject(dst_dc, dst_bmp.into());
        let _ = SetStretchBltMode(dst_dc, HALFTONE);
        let _ = SetBrushOrgEx(dst_dc, 0, 0, None);
        let _ = StretchBlt(
            dst_dc, 0, 0, dw as i32, dh as i32,
            Some(src_dc), 0, 0, sw as i32, sh as i32,
            SRCCOPY,
        );

        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = dw as i32;
        bi.bmiHeader.biHeight = -(dh as i32); // top-down BGRA
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;

        let mut bgra = vec![0u8; (dw * dh * 4) as usize];
        let _ = SelectObject(dst_dc, old_dst);
        let lines = GetDIBits(dst_dc, dst_bmp, 0, dh, Some(bgra.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);

        let _ = DeleteObject(dst_bmp.into());
        let _ = DeleteDC(dst_dc);
        let _ = SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp.into());
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(None, screen_dc);

        if lines == 0 {
            return None;
        }
        // Force opaque alpha = 255 and check it's not an empty all-black frame
        let mut non_zero = 0u32;
        for px in bgra.chunks_exact_mut(4) {
            if px[0] > 4 || px[1] > 4 || px[2] > 4 {
                non_zero += 1;
            }
            px[3] = 255;
        }
        if non_zero < 16 {
            return None;
        }
        Some(WindowPreview { hwnd: hwnd_raw, width: dw, height: dh, bgra })
    }
}

fn window_icon(hwnd: HWND) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassLongPtrW, SendMessageTimeoutW, GCLP_HICON, WM_GETICON, ICON_BIG, SMTO_ABORTIFHUNG,
        };
        let mut icon = 0usize;
        let _ = SendMessageTimeoutW(hwnd, WM_GETICON, windows::Win32::Foundation::WPARAM(ICON_BIG as usize),
            Default::default(), SMTO_ABORTIFHUNG, 40, Some(&mut icon));
        if icon == 0 { icon = GetClassLongPtrW(hwnd, GCLP_HICON); }
        super::tray::rasterize_icon::<64>(windows::Win32::UI::WindowsAndMessaging::HICON(icon as *mut _))
    }
}

// ============================================================================
// Session / Power Actions
// ============================================================================

pub fn perform_session_action(action: &str) {
    unsafe {
        match action {
            "lock" => {
                let _ = LockWorkStation();
            }
            "sleep" => {
                // Suspend via rundll32 powrprof.dll,SetSuspendState 0,1,0
                let _ = std::process::Command::new("rundll32.exe")
                    .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                    .spawn();
            }
            "logout" => {
                let _ = ExitWindowsEx(EWX_LOGOFF | EWX_FORCEIFHUNG, SHTDN_REASON_MAJOR_OTHER);
            }
            "reboot" => {
                let _ = std::process::Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
                let _ = EWX_REBOOT;
            }
            "shutdown" => {
                let _ = std::process::Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
                let _ = EWX_POWEROFF;
            }
            _ => {}
        }
    }
}

pub fn open_windows_settings(uri: &str) {
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", uri])
        .spawn();
}

/// Switches Windows power scheme (`0` = Power Saver, `1` = Balanced, `2` = High Performance).
pub fn set_power_profile(mode: u8) {
    let guid = match mode {
        0 => "a1841308-3541-4fab-bc81-f71556f20b4a",
        2 => "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c",
        _ => "381b4222-f694-41f0-9685-ff5bb260df2e",
    };
    let _ = std::process::Command::new("powercfg")
        .args(["/setactive", guid])
        .spawn();
}

// ============================================================================
// Free Open-Meteo Weather Client over Native WinHTTP (Zero Extra Crates)
// ============================================================================

pub fn spawn_weather_service(cfg: WeatherConfig, sender: EventSender) {
    if !cfg.enabled {
        return;
    }
    thread::Builder::new()
        .name("open-meteo".into())
        .spawn(move || {
            let interval = Duration::from_secs(cfg.refresh_minutes.max(10).saturating_mul(60));
            let mut has_weather = false;
            loop {
                if let Some(w) = fetch_open_meteo(&cfg) {
                    has_weather = true;
                    sender.send(ShellEvent::WeatherUpdated(w));
                } else if !has_weather {
                    sender.send(ShellEvent::WeatherUpdated(WeatherState {
                        unavailable: true, ..Default::default()
                    }));
                }
                thread::sleep(interval);
            }
        })
        .ok();
}

fn fetch_open_meteo(cfg: &WeatherConfig) -> Option<WeatherState> {
    let (lat, lon, city) = match (cfg.latitude, cfg.longitude) {
        (Some(la), Some(lo)) => (la, lo, cfg.city.clone().unwrap_or_else(|| "Local".into())),
        _ if cfg.auto_location => {
            // Free no-key IP geolocation via ipwho.is
            let geo_json = winhttp_get("ipwho.is", "/", true)?;
            let v: serde_json::Value = serde_json::from_str(&geo_json).ok()?;
            let la = v["latitude"].as_f64()?;
            let lo = v["longitude"].as_f64()?;
            let c = v["city"].as_str().unwrap_or("Local").to_string();
            (la, lo, c)
        }
        _ => return None,
    };

    let path = format!(
        "/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max&forecast_days=5&timezone=auto",
        lat, lon
    );
    let body = winhttp_get("api.open-meteo.com", &path, true)?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let cur = &v["current"];
    let temp_c = cur["temperature_2m"].as_f64()? as f32;
    let feels_like_c = cur["apparent_temperature"].as_f64().unwrap_or(temp_c as f64) as f32;
    let humidity_pct = cur["relative_humidity_2m"].as_u64().unwrap_or(0) as u8;
    let wind_kph = cur["wind_speed_10m"].as_f64().unwrap_or(0.0) as f32;
    let wmo_code = cur["weather_code"].as_u64().unwrap_or(0) as u16;

    let mut forecast = Vec::with_capacity(5);
    let daily = &v["daily"];
    if let (Some(dates), Some(codes), Some(maxs), Some(mins)) = (
        daily["time"].as_array(),
        daily["weather_code"].as_array(),
        daily["temperature_2m_max"].as_array(),
        daily["temperature_2m_min"].as_array(),
    ) {
        let rains = daily["precipitation_probability_max"].as_array();
        for i in 0..dates.len().min(5) {
            let date_s = dates[i].as_str().unwrap_or("");
            let day_label = if i == 0 {
                "Today".to_string()
            } else if i == 1 {
                "Tomorrow".to_string()
            } else {
                weekday_short_from_iso(date_s).to_string()
            };
            forecast.push(ForecastDay {
                day_label,
                wmo_code: codes.get(i).and_then(|x| x.as_u64()).unwrap_or(0) as u16,
                temp_max_c: maxs.get(i).and_then(|x| x.as_f64()).unwrap_or(temp_c as f64) as f32,
                temp_min_c: mins.get(i).and_then(|x| x.as_f64()).unwrap_or(temp_c as f64) as f32,
                rain_prob_pct: rains
                    .and_then(|r| r.get(i))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0) as u8,
            });
        }
    }

    Some(WeatherState {
        night: cur["is_day"].as_u64() == Some(0),
        unavailable: false,
        loaded: true,
        city,
        temp_c,
        feels_like_c,
        wmo_code,
        description: wmo_description(wmo_code).into(),
        humidity_pct,
        wind_kph,
        forecast,
    })
}

fn weekday_short_from_iso(iso: &str) -> &'static str {
    let mut parts = iso.split('-');
    let y: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(2026);
    let m: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let d: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let yr = if m < 3 { y - 1 } else { y };
    let dow = (yr + yr / 4 - yr / 100 + yr / 400 + T[(m.clamp(1, 12) - 1) as usize] + d).rem_euclid(7);
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][dow as usize]
}

pub fn wmo_description(code: u16) -> &'static str {
    match code {
        0 => "Clear sky",
        1 | 2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 => "Rain",
        71..=77 => "Snow",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95..=99 => "Thunderstorm",
        _ => "Cloudy",
    }
}

pub fn wmo_icon(code: u16) -> &'static str {
    match code {
        0 => "sunny",
        1 | 2 => "partly_cloudy_day",
        3 => "cloud",
        45 | 48 => "foggy",
        51..=67 | 80..=82 => "rainy",
        71..=77 | 85 | 86 => "ac_unit",
        95..=99 => "thunderstorm",
        _ => "cloud",
    }
}

fn winhttp_get(host: &str, path: &str, https: bool) -> Option<String> {
    unsafe {
        let ua = HSTRING::from("caelestia-win/0.1");
        let h_sess = WinHttpOpen(
            &ua,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        );
        if h_sess.is_null() {
            return None;
        }
        let host_h = HSTRING::from(host);
        let port = if https { 443 } else { 80 };
        let h_conn = WinHttpConnect(h_sess, &host_h, port, 0);
        if h_conn.is_null() {
            let _ = WinHttpCloseHandle(h_sess);
            return None;
        }
        let path_h = HSTRING::from(path);
        let verb = HSTRING::from("GET");
        let flags = if https { WINHTTP_FLAG_SECURE } else { windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let h_req = WinHttpOpenRequest(
            h_conn,
            &verb,
            &path_h,
            None,
            None,
            std::ptr::null(),
            flags,
        );
        if h_req.is_null() {
            let _ = WinHttpCloseHandle(h_conn);
            let _ = WinHttpCloseHandle(h_sess);
            return None;
        }
        let ok = WinHttpSendRequest(h_req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(h_req, std::ptr::null_mut()).is_ok();
        let mut out = Vec::new();
        if ok {
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = avail.min(16384) as usize;
                let mut chunk = vec![0u8; to_read];
                let mut read = 0u32;
                if WinHttpReadData(h_req, chunk.as_mut_ptr() as *mut c_void, to_read as u32, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
                if out.len() > 256 * 1024 {
                    break;
                }
            }
        }
        let _ = WinHttpCloseHandle(h_req);
        let _ = WinHttpCloseHandle(h_conn);
        let _ = WinHttpCloseHandle(h_sess);
        if ok && !out.is_empty() {
            String::from_utf8(out).ok()
        } else {
            None
        }
    }
}
