//! Event-driven system services:
//! - Battery / AC (`GetSystemPowerStatus` refreshed on `WM_POWERBROADCAST`)
//! - Wi-Fi (`WlanRegisterNotification` callback — zero polling!)
//! - Wi-Fi and Bluetooth radios (WinRT `Radio` state-changed events and switches)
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

use windows::core::{s, w, Owned, GUID, HSTRING, PCSTR, PCWSTR};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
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
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    SYSTEM_POWER_STATUS, SetSuspendState, SetThreadExecutionState, ES_CONTINUOUS,
    ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_FORCEIFHUNG, EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
use windows::Win32::System::Threading::{
    GetActiveProcessorCount, GetActiveProcessorGroupCount, GetSystemTimes,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL};
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;

use crate::event_bus::EventSender;
use caelestia_core::config::WeatherConfig;
use caelestia_core::state::{
    BatteryState, BluetoothState, ForecastDay, LockKeysState, NetworkState, ShellEvent,
    SharedBitmap, SysGaugesState, WeatherPlace, WeatherState, WindowIcon, WindowPreview,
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
        mode: read_power_mode(sps.ACLineStatus == 1),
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
static WLAN_HANDLE: OnceLock<isize> = OnceLock::new();

unsafe extern "system" fn wlan_callback(data: *mut L2_NOTIFICATION_DATA, ctx: *mut c_void) {
    if data.is_null() {
        return;
    }
    if let Some(tx) = WLAN_SENDER.get() {
        let state = if ctx.is_null() {
            query_network_state()
        } else {
            query_network_state_with_handle(HANDLE(ctx))
        };
        tx.send(ShellEvent::NetworkUpdated(state));
    }
}

fn ethernet_state() -> NetworkState {
    NetworkState { connected: true, is_ethernet: true, ssid: "Ethernet".into(), signal_pct: 100 }
}

fn query_network_state_with_handle(h_client: HANDLE) -> NetworkState {
    unsafe {
        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(h_client, None, &mut list_ptr) != 0 || list_ptr.is_null() {
            return ethernet_state();
        }
        let mut result = NetworkState { connected: false, is_ethernet: false, ssid: String::new(), signal_pct: 0 };
        let items = std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), (*list_ptr).dwNumberOfItems as usize);
        for iface in items {
            let (mut data_size, mut data_ptr) = (0u32, std::ptr::null_mut());
            if WlanQueryInterface(h_client, &iface.InterfaceGuid, wlan_intf_opcode_current_connection, None, &mut data_size, &mut data_ptr, None) == 0 && !data_ptr.is_null() {
                let assoc = &(*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes;
                let ssid = String::from_utf8_lossy(&assoc.dot11Ssid.ucSSID[..(assoc.dot11Ssid.uSSIDLength as usize).min(32)]).into_owned();
                let signal_pct = assoc.wlanSignalQuality.min(100) as u8;
                WlanFreeMemory(data_ptr);
                result = NetworkState { connected: true, is_ethernet: false, ssid, signal_pct };
                break;
            }
        }
        WlanFreeMemory(list_ptr.cast());
        result
    }
}

pub fn query_network_state() -> NetworkState {
    unsafe {
        let (mut neg_ver, mut h_client) = (0u32, HANDLE::default());
        if WlanOpenHandle(2, None, &mut neg_ver, &mut h_client) != 0 {
            return ethernet_state();
        }
        let result = query_network_state_with_handle(h_client);
        let _ = windows::Win32::NetworkManagement::WiFi::WlanCloseHandle(h_client, None);
        result
    }
}

pub fn spawn_network_and_bluetooth_services(sender: EventSender) -> RadioController {
    let _ = WLAN_SENDER.set(sender.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("winrt-radios".into())
        .spawn(move || {
            init_wlan_notifications(&sender);
            radio_thread(sender, rx);
        })
        .ok();
    RadioController { tx }
}

fn init_wlan_notifications(sender: &EventSender) {
    if WLAN_HANDLE.get().is_some() {
        return;
    }
    unsafe {
        let mut neg = 0u32;
        let mut h = HANDLE::default();
        if WlanOpenHandle(2, None, &mut neg, &mut h) == 0 {
            sender.send(ShellEvent::NetworkUpdated(query_network_state_with_handle(h)));
            let _ = WlanRegisterNotification(
                h,
                WLAN_NOTIFICATION_SOURCE_ACM,
                true,
                Some(wlan_callback),
                Some(h.0),
                None,
                None,
            );
            // Keep the handle open for the process lifetime without dedicating a parked thread.
            let _ = WLAN_HANDLE.set(h.0 as isize);
        } else {
            sender.send(ShellEvent::NetworkUpdated(ethernet_state()));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioSwitch {
    WiFi,
    Bluetooth,
}

impl RadioSwitch {
    fn settings_page(self) -> &'static str {
        match self {
            Self::WiFi => "ms-settings:network-wifi",
            Self::Bluetooth => "ms-settings:bluetooth",
        }
    }
}

/// Turns Wi-Fi and Bluetooth on or off.
pub struct RadioController {
    tx: std::sync::mpsc::Sender<(RadioSwitch, bool)>,
}

impl RadioController {
    pub fn set(&self, switch: RadioSwitch, on: bool) {
        let _ = self.tx.send((switch, on));
    }
}

fn radio_event(switch: RadioSwitch, radio: Option<&Radio>) -> ShellEvent {
    let on = radio.map(|radio| radio.State().ok() == Some(RadioState::On));
    match switch {
        RadioSwitch::WiFi => ShellEvent::WifiRadioUpdated(on),
        RadioSwitch::Bluetooth => ShellEvent::BluetoothUpdated(BluetoothState {
            available: on.is_some(),
            powered: on == Some(true),
            connected_count: 0,
        }),
    }
}

fn set_radio(radio: &Radio, on: bool) -> bool {
    let allowed = |status: windows::core::Result<RadioAccessStatus>| status.is_ok_and(|s| s == RadioAccessStatus::Allowed);
    let state = if on { RadioState::On } else { RadioState::Off };
    allowed(Radio::RequestAccessAsync().and_then(|op| op.get()))
        && allowed(radio.SetStateAsync(state).and_then(|op| op.get()))
}

/// Watches both radios and carries out switch requests. Zero polling.
fn radio_thread(sender: EventSender, requests: std::sync::mpsc::Receiver<(RadioSwitch, bool)>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let radios: Vec<Radio> = Radio::GetRadiosAsync()
        .and_then(|op| op.get())
        .map(|list| list.into_iter().collect())
        .unwrap_or_default();
    let find = |kind| radios.iter().find(|r| r.Kind().ok() == Some(kind)).cloned();
    let (wifi, bluetooth) = (find(RadioKind::WiFi), find(RadioKind::Bluetooth));

    for (switch, radio) in [(RadioSwitch::WiFi, &wifi), (RadioSwitch::Bluetooth, &bluetooth)] {
        sender.send(radio_event(switch, radio.as_ref()));
        if let Some(radio) = radio {
            let tx = sender.clone();
            let _ = radio.StateChanged(&TypedEventHandler::<Radio, windows::core::IInspectable>::new(
                move |changed, _| {
                    tx.send(radio_event(switch, changed.as_ref()));
                    Ok(())
                },
            ));
        }
    }

    // Keeps the subscriptions alive and sleeps until a switch is flipped.
    while let Ok((switch, on)) = requests.recv() {
        let radio = match switch {
            RadioSwitch::WiFi => &wifi,
            RadioSwitch::Bluetooth => &bluetooth,
        };
        let Some(radio) = radio else { continue };
        if !set_radio(radio, on) {
            // Windows refused, for example by a privacy setting. Its own page still works.
            open_windows_settings(switch.settings_page());
        }
        sender.send(radio_event(switch, Some(radio)));
    }
}

/// Stops the PC and screen from sleeping. Windows ties this to the calling
/// thread, so call it from the UI thread, which lives as long as the app.
pub fn set_keep_awake(on: bool) -> bool {
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe { SetThreadExecutionState(flags) != EXECUTION_STATE(0) }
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
        let mut listener = BrightnessNotifications { _registration: Owned::default(), previous: None };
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
        #[repr(C)]
        struct Message { guid: GUID, length: u32, value: u32 }
        let read = |guid, length, value| {
            let msg = Message { guid, length, value };
            unsafe { brightness_level((&raw const msg).cast()) }
        };
        let guid = GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
        assert_eq!((read(guid, 4, 75), read(guid, 4, 256), read(guid, 1, 75), read(GUID::default(), 4, 75)), (Some(75), None, None, None));
        assert_eq!(unsafe { brightness_level(std::ptr::null()) }, None);
    }

    #[test]
    fn brightness_steps_preserve_clamping_and_rounding_in_order() {
        assert_eq!(apply_brightness_steps(0, 100, 100, &[5, -5]), Some(95));
        assert_eq!(apply_brightness_steps(0, 0, 100, &[-5, 5]), Some(5));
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
        assert_eq!((hmon1, deltas1.len(), apply_brightness_steps(0, 50, 100, &deltas1)), (1, 65, Some(55)));
        assert_eq!(queue.pop_front().unwrap(), (2, vec![-5]));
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

type BrightnessQueue = Arc<(Mutex<VecDeque<(isize, Vec<i32>)>>, Condvar)>;

#[derive(Clone)]
pub struct BrightnessController {
    pending: BrightnessQueue,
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
// On-Demand System Gauges (GetSystemTimes — zero PDH overhead!
// Sampled ONLY when Dashboard is visible — zero steady-state polling!)
// ============================================================================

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

/// Name of a Windows version. Both of them call themselves 10.0.
pub fn windows_name(kernel: &str) -> &'static str {
    match kernel.rsplit('.').next().and_then(|build| build.parse::<u32>().ok()) {
        Some(build) if build >= 22000 => "Windows 11",
        Some(build) if build >= 10240 => "Windows 10",
        _ => "Windows",
    }
}

/// Windows' own version, such as "NT 10.0.26100".
pub fn kernel_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let mut buf = [0u16; 32];
        let mut size = (buf.len() * 2) as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuild"),
                RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size),
            )
        };
        let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
        if read.is_ok() && end > 0 { format!("NT 10.0.{}", String::from_utf16_lossy(&buf[..end])) } else { "NT 10.0".into() }
    })
}

fn cached_gpu_name() -> String {
    GPU_NAME_CACHE.get().cloned().unwrap_or_else(|| "Hardware GPU".into())
}
static PREV_CPU_TIMES: OnceLock<Mutex<(u64, u64, u64)>> = OnceLock::new();
static LAST_CPU_PCT: OnceLock<Mutex<f32>> = OnceLock::new();

struct NetSampleState {
    prev_in: u64,
    prev_out: u64,
    prev_at: Instant,
    needs_baseline: bool,
    down_bps: f32,
    up_bps: f32,
    down_hist: VecDeque<f32>,
    up_hist: VecDeque<f32>,
}

const NET_HIST_LEN: usize = 24;

impl NetSampleState {
    fn new(cur_in: u64, cur_out: u64, now: Instant) -> Self {
        Self {
            prev_in: cur_in,
            prev_out: cur_out,
            prev_at: now,
            needs_baseline: false,
            down_bps: 0.0,
            up_bps: 0.0,
            down_hist: VecDeque::with_capacity(NET_HIST_LEN),
            up_hist: VecDeque::with_capacity(NET_HIST_LEN),
        }
    }

    fn update(&mut self, cur_in: u64, cur_out: u64, now: Instant, record_point: bool) {
        if !record_point || self.needs_baseline {
            (self.prev_in, self.prev_out, self.prev_at, self.needs_baseline) = (cur_in, cur_out, now, false);
            return;
        }
        let dt = now.duration_since(self.prev_at).as_secs_f32();
        if dt >= 0.2 {
            let (din, dout) = (cur_in.saturating_sub(self.prev_in) as f32 / dt, cur_out.saturating_sub(self.prev_out) as f32 / dt);
            (self.prev_in, self.prev_out, self.prev_at, self.down_bps, self.up_bps) = (cur_in, cur_out, now, din, dout);
            for (hist, v) in [(&mut self.down_hist, din), (&mut self.up_hist, dout)] {
                if hist.len() >= NET_HIST_LEN { hist.pop_front(); }
                hist.push_back(v);
            }
        }
    }

    fn snapshot(&self) -> (f32, f32, Vec<f32>, Vec<f32>) {
        (
            self.down_bps,
            self.up_bps,
            self.down_hist.iter().copied().collect(),
            self.up_hist.iter().copied().collect(),
        )
    }
}

static NET_THROUGHPUT: OnceLock<Mutex<NetSampleState>> = OnceLock::new();

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemProcessorPerformanceInfo {
    idle_time: i64,
    kernel_time: i64,
    user_time: i64,
    dpc_time: i64,
    interrupt_time: i64,
    interrupt_count: u32,
    _pad: u32,
}

type NtQuerySystemInformationExFn = unsafe extern "system" fn(
    i32,
    *const c_void,
    u32,
    *mut c_void,
    u32,
    *mut u32,
) -> i32;

fn nt_query_system_information_ex() -> Option<NtQuerySystemInformationExFn> {
    static FN: OnceLock<Option<NtQuerySystemInformationExFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let dll = GetModuleHandleW(w!("ntdll.dll"))
            .or_else(|_| LoadLibraryW(w!("ntdll.dll")))
            .ok()?;
        let proc = GetProcAddress(dll, s!("NtQuerySystemInformationEx"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQuerySystemInformationExFn>(proc))
    })
}

fn sum_processor_times(infos: &[SystemProcessorPerformanceInfo]) -> (u64, u64, u64) {
    let mut idle = 0u64;
    let mut kernel = 0u64;
    let mut user = 0u64;
    for info in infos {
        idle = idle.saturating_add(info.idle_time.max(0) as u64);
        kernel = kernel.saturating_add(info.kernel_time.max(0) as u64);
        user = user.saturating_add(info.user_time.max(0) as u64);
    }
    (idle, kernel, user)
}

/// Reads total `(idle, kernel, user)` 100ns CPU ticks across all active processor groups.
/// Uses `GetSystemTimes` on single-group systems (<=64 logical processors) and aggregates
/// `SystemProcessorPerformanceInformation` across all groups via `NtQuerySystemInformationEx`
/// on multi-group hosts (>64 logical processors) without loading PDH.
fn read_system_cpu_times() -> Option<(u64, u64, u64)> {
    unsafe {
        let groups = GetActiveProcessorGroupCount();
        if groups > 1
            && let Some(query_ex) = nt_query_system_information_ex()
        {
            const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: i32 = 8;
            let mut total_idle = 0u64;
            let mut total_kernel = 0u64;
            let mut total_user = 0u64;
            let mut ok_all = true;
            for group in 0..groups {
                let count = GetActiveProcessorCount(group) as usize;
                if count == 0 {
                    continue;
                }
                let mut buf = vec![SystemProcessorPerformanceInfo::default(); count];
                let mut ret_len = 0u32;
                let status = query_ex(
                    SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
                    &group as *const u16 as *const c_void,
                    size_of::<u16>() as u32,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * size_of::<SystemProcessorPerformanceInfo>()) as u32,
                    &mut ret_len,
                );
                if status < 0 {
                    ok_all = false;
                    break;
                }
                let n = (ret_len as usize / size_of::<SystemProcessorPerformanceInfo>()).min(buf.len());
                let (i, k, u) = sum_processor_times(&buf[..n]);
                total_idle = total_idle.saturating_add(i);
                total_kernel = total_kernel.saturating_add(k);
                total_user = total_user.saturating_add(u);
            }
            if ok_all {
                return Some((total_idle, total_kernel, total_user));
            }
        }

        let (mut idle, mut kernel, mut user) = (zeroed(), zeroed(), zeroed());
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let to_u64 = |ft: windows::Win32::Foundation::FILETIME| {
                ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
            };
            Some((to_u64(idle), to_u64(kernel), to_u64(user)))
        } else {
            None
        }
    }
}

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
    let lock = NET_THROUGHPUT.get_or_init(|| Mutex::new(NetSampleState::new(cur_in, cur_out, now)));
    if let Ok(mut st) = lock.lock() {
        st.update(cur_in, cur_out, now, record_point);
        st.snapshot()
    } else {
        (0.0, 0.0, Vec::new(), Vec::new())
    }
}

/// Resets the baseline right when the dashboard opens so the follow-up reading reflects
/// live CPU (and network, when `include_network` is true) rather than a stale off-tab average.
pub fn prime_cpu_tracker(include_network: bool) {
    if let Some(cur) = read_system_cpu_times() {
        let lock = PREV_CPU_TIMES.get_or_init(|| Mutex::new(cur));
        if let Ok(mut prev) = lock.lock() {
            *prev = cur;
        }
    }
    if include_network {
        let _ = sample_network_throughput(false);
    }
    if super::gpu::wanted() {
        let _ = super::gpu::sample();
    }
}

fn cached_network_throughput() -> (f32, f32, Vec<f32>, Vec<f32>) {
    let Some(lock) = NET_THROUGHPUT.get() else {
        return (0.0, 0.0, Vec::new(), Vec::new());
    };
    if let Ok(mut st) = lock.lock() {
        st.needs_baseline = true;
        st.snapshot()
    } else {
        (0.0, 0.0, Vec::new(), Vec::new())
    }
}

pub fn sample_sys_gauges() -> SysGaugesState {
    sample_sys_gauges_with_network(true)
}

pub fn sample_sys_gauges_with_network(include_network: bool) -> SysGaugesState {
    let mut cpu_pct = LAST_CPU_PCT.get_or_init(|| Mutex::new(0.0)).lock().map(|g| *g).unwrap_or(0.0);
    if let Some((i, k, u)) = read_system_cpu_times() {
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
    let cpu_pct = cpu_pct.clamp(0.0, 100.0);
    if let Ok(mut last) = LAST_CPU_PCT.get_or_init(|| Mutex::new(0.0)).lock() {
        *last = cpu_pct;
    }

    let mut ms: MEMORYSTATUSEX = unsafe { zeroed() };
    ms.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    const GIB: f32 = 1024.0 * 1024.0 * 1024.0;
    let (ram_used_gb, ram_total_gb) = if unsafe { GlobalMemoryStatusEx(&mut ms) }.is_ok() {
        ((ms.ullTotalPhys - ms.ullAvailPhys) as f32 / GIB, ms.ullTotalPhys as f32 / GIB)
    } else {
        (0.0, 0.0)
    };

    let (mut free_avail, mut total_bytes, mut total_free) = (0u64, 0u64, 0u64);
    let (disk_used_pct, disk_used_gb, disk_total_gb) = if unsafe {
        GetDiskFreeSpaceExW(w!("C:\\"), Some(&mut free_avail), Some(&mut total_bytes), Some(&mut total_free))
    }.is_ok() && total_bytes > 0 {
        let used = total_bytes.saturating_sub(total_free);
        const GIB: f32 = 1024.0 * 1024.0 * 1024.0;
        (((used as f64 / total_bytes as f64) * 100.0) as f32, used as f32 / GIB, total_bytes as f32 / GIB)
    } else {
        (0.0, 0.0, 0.0)
    };

    let (net_down_bps, net_up_bps, net_down_hist, net_up_hist) = if include_network {
        sample_network_throughput(true)
    } else {
        cached_network_throughput()
    };
    let gpu = if super::gpu::wanted() {
        super::gpu::sample()
    } else {
        super::gpu::stop();
        None
    };

    SysGaugesState {
        cpu_pct,
        ram_used_gb,
        ram_total_gb,
        disk_used_pct: disk_used_pct.clamp(0.0, 100.0),
        disk_used_gb,
        disk_total_gb,
        uptime_secs: unsafe { GetTickCount64() / 1000 },
        cpu_name: read_cpu_name().to_string(),
        gpu_name: cached_gpu_name(),
        gpu_pct: gpu.map(|g| g.load_pct),
        gpu_temp_c: if super::gpu::wanted() { super::gpu::temperature() } else { None },
        cpu_temp_c: if include_network { super::temperature::cpu() } else { None },
        gpu_mem_used_gb: gpu.map_or(0.0, |g| g.memory_used as f32 / GIB),
        gpu_mem_total_gb: gpu.map_or(0.0, |g| if g.memory_total as f32 >= 0.5 * GIB { g.memory_total as f32 / GIB } else { 0.0 }),
        net_down_bps,
        net_up_bps,
        net_down_hist,
        net_up_hist,
    }
}

/// Keep executable I/O and WM_GETICON timeouts off the UI and MotionWM threads.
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
        if PrivateExtractIconsW(path, 0, 128, 128, Some(&mut icons), None, 0) != 1 || icons[0].is_invalid() {
            return None;
        }
        let image = super::tray::rasterize_icon::<128>(icons[0]);
        let _ = DestroyIcon(icons[0]);
        image
    }
}

/// Capture the scaled window off-thread only when the popout opens.
pub fn capture_window_preview(hwnd_raw: u64, max_w: u32, max_h: u32) -> Option<WindowPreview> {
    use windows::Win32::Graphics::Gdi::{HBITMAP, HDC, HGDIOBJ};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow};

    enum GdiGuard {
        ScreenDc(HDC),
        MemDc(HDC),
        Bmp(HBITMAP),
        Sel(HDC, HGDIOBJ),
    }
    impl Drop for GdiGuard {
        fn drop(&mut self) {
            unsafe {
                match *self {
                    Self::ScreenDc(dc) => { let _ = ReleaseDC(None, dc); }
                    Self::MemDc(dc) => { let _ = DeleteDC(dc); }
                    Self::Bmp(bm) => { let _ = DeleteObject(bm.into()); }
                    Self::Sel(dc, old) => { let _ = SelectObject(dc, old); }
                }
            }
        }
    }

    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut wr = RECT::default();
        GetWindowRect(hwnd, &mut wr).ok()?;
        // Windows stretches apps that are not DPI-aware. They draw at their own, smaller
        // size, and capturing the stretched size would leave black bars.
        let own_dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        let monitor = windows::Win32::Graphics::Gdi::MonitorFromWindow(hwnd, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
        let (mut dpi_x, mut dpi_y) = (0, 0);
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(monitor, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let drawn = |px: i32| if own_dpi > 0 && dpi_x > own_dpi {
            (px as f32 * own_dpi as f32 / dpi_x as f32).round() as u32
        } else {
            px.max(0) as u32
        };
        let (sw, sh) = (drawn(wr.right - wr.left), drawn(wr.bottom - wr.top));
        if sw < 32 || sh < 32 {
            return None;
        }
        let scale = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32).min(1.0);
        let (dw, dh) = (((sw as f32 * scale).round() as u32).max(16), ((sh as f32 * scale).round() as u32).max(16));

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() { return None; }
        let _screen_dc = GdiGuard::ScreenDc(screen_dc);

        let src_dc = CreateCompatibleDC(Some(screen_dc));
        if src_dc.is_invalid() { return None; }
        let _src_dc = GdiGuard::MemDc(src_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, sw as i32, sh as i32);
        if src_bmp.is_invalid() { return None; }
        let _src_bmp = GdiGuard::Bmp(src_bmp);
        let _src_sel = GdiGuard::Sel(src_dc, SelectObject(src_dc, src_bmp.into()));

        // PW_RENDERFULLCONTENT (2) captures DirectComposition/Electron/Chromium GPU windows on Win11.
        if !windows::Win32::Storage::Xps::PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool() {
            return None;
        }

        let dst_dc = CreateCompatibleDC(Some(screen_dc));
        if dst_dc.is_invalid() { return None; }
        let _dst_dc = GdiGuard::MemDc(dst_dc);
        let dst_bmp = CreateCompatibleBitmap(screen_dc, dw as i32, dh as i32);
        if dst_bmp.is_invalid() { return None; }
        let _dst_bmp = GdiGuard::Bmp(dst_bmp);

        let _dst_sel = GdiGuard::Sel(dst_dc, SelectObject(dst_dc, dst_bmp.into()));
        let _ = SetStretchBltMode(dst_dc, HALFTONE);
        let _ = SetBrushOrgEx(dst_dc, 0, 0, None);
        let _ = StretchBlt(dst_dc, 0, 0, dw as i32, dh as i32, Some(src_dc), 0, 0, sw as i32, sh as i32, SRCCOPY);
        drop(_dst_sel);

        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dw as i32,
            biHeight: -(dh as i32), // top-down BGRA
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bgra = vec![0u8; (dw * dh * 4) as usize];
        if GetDIBits(dst_dc, dst_bmp, 0, dh, Some(bgra.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS) == 0 {
            return None;
        }
        // Force opaque alpha = 255 and reject empty all-black frames.
        let mut non_zero = 0u32;
        for px in bgra.as_chunks_mut::<4>().0 {
            if px[0] > 4 || px[1] > 4 || px[2] > 4 {
                non_zero += 1;
            }
            px[3] = 255;
        }
        (non_zero >= 16).then_some(WindowPreview { hwnd: hwnd_raw, width: dw, height: dh, bgra })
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
                // Direct powrprof.dll call avoids spawning rundll32.exe.
                let _ = SetSuspendState(false, false, false);
            }
            "logout" => {
                let _ = ExitWindowsEx(EWX_LOGOFF | EWX_FORCEIFHUNG, SHTDN_REASON_MAJOR_OTHER);
            }
            "reboot" => {
                let _ = std::process::Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
            }
            "shutdown" => {
                let _ = std::process::Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
            }
            _ => {}
        }
    }
}

pub fn open_windows_settings(uri: &str) {
    let uri = HSTRING::from(uri);
    // ShellExecute, unlike `cmd /C start`, flashes no console window, which
    // would otherwise also show up in a screenshot. Activation can take a
    // while, so it happens off the UI thread.
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), &uri, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if com.is_ok() {
            CoUninitialize();
        }
    });
}

/// The "Power mode" choices in Windows Settings, in the order of the battery
/// popout: efficiency, balanced, performance.
const POWER_MODES: [GUID; 3] = [
    GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a),
    GUID::from_u128(0),
    GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238),
];

/// `PowerGet/SetUserConfigured{AC,DC}PowerMode`.
type PowerModeApi = unsafe extern "system" fn(*mut GUID) -> u32;

struct PowerModeApis {
    get_ac: Option<PowerModeApi>,
    get_dc: Option<PowerModeApi>,
    set_ac: Option<PowerModeApi>,
    set_dc: Option<PowerModeApi>,
}

/// Looked up once at run time so Windows builds without these functions still start.
fn power_mode_apis() -> &'static PowerModeApis {
    static APIS: OnceLock<PowerModeApis> = OnceLock::new();
    APIS.get_or_init(|| unsafe {
        let Ok(dll) = LoadLibraryW(w!("powrprof.dll")) else {
            return PowerModeApis {
                get_ac: None,
                get_dc: None,
                set_ac: None,
                set_dc: None,
            };
        };
        let resolve = |name: PCSTR| {
            GetProcAddress(dll, name).map(|proc| {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, PowerModeApi>(proc)
            })
        };
        PowerModeApis {
            get_ac: resolve(s!("PowerGetUserConfiguredACPowerMode")),
            get_dc: resolve(s!("PowerGetUserConfiguredDCPowerMode")),
            set_ac: resolve(s!("PowerSetUserConfiguredACPowerMode")),
            set_dc: resolve(s!("PowerSetUserConfiguredDCPowerMode")),
        }
    })
}

/// The mode chosen for the current power source.
fn read_power_mode(plugged_in: bool) -> Option<u8> {
    let apis = power_mode_apis();
    let get = if plugged_in { apis.get_ac } else { apis.get_dc }?;
    let mut mode = GUID::zeroed();
    if unsafe { get(&mut mode) } != 0 {
        return None;
    }
    POWER_MODES.iter().position(|known| *known == mode).map(|i| i as u8)
}

/// Sets the power mode for the current power source
/// (`0` = efficiency, `1` = balanced, `2` = performance).
pub fn set_power_profile(mode: u8, plugged_in: bool) {
    let index = usize::from(mode).min(2);
    let apis = power_mode_apis();
    let set = if plugged_in { apis.set_ac } else { apis.set_dc };
    if let Some(set) = set {
        let mut guid = POWER_MODES[index];
        unsafe { set(&mut guid) };
        return;
    }
    // Without power modes, fall back to the classic plans where they exist.
    let plan = [
        "a1841308-3541-4fab-bc81-f71556f20b4a",
        "381b4222-f694-41f0-9685-ff5bb260df2e",
        "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c",
    ][index];
    let _ = std::process::Command::new("powercfg")
        .args(["/setactive", plan])
        .spawn();
}

// ============================================================================
// Free Open-Meteo Weather Client over Native WinHTTP (Zero Extra Crates)
// ============================================================================

/// Fetches the weather now, every `refresh_minutes`, and for each config sent to it.
pub fn spawn_weather_service(mut cfg: WeatherConfig, sender: EventSender) -> std::sync::mpsc::Sender<WeatherConfig> {
    use std::sync::mpsc::{channel, RecvTimeoutError, TryRecvError};
    let (tx, rx) = channel::<WeatherConfig>();
    thread::Builder::new()
        .name("open-meteo".into())
        .spawn(move || {
            let mut has_weather = false;
            loop {
                let next = if cfg.enabled {
                    let weather = fetch_open_meteo(&cfg);
                    match rx.try_recv() {
                        // The answer is for a place that is no longer wanted.
                        Ok(newer) => Ok(newer),
                        Err(TryRecvError::Disconnected) => return,
                        Err(TryRecvError::Empty) => {
                            if let Some(w) = weather {
                                has_weather = true;
                                sender.send_blocking(ShellEvent::WeatherUpdated(w));
                            } else if !has_weather {
                                sender.send_blocking(ShellEvent::WeatherUpdated(WeatherState {
                                    unavailable: true, ..Default::default()
                                }));
                            }
                            rx.recv_timeout(Duration::from_secs(cfg.refresh_minutes.max(10).saturating_mul(60)))
                        }
                    }
                } else {
                    sender.send_blocking(ShellEvent::WeatherUpdated(WeatherState::default()));
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match next {
                    Ok(newer) => {
                        cfg = rx.try_iter().last().unwrap_or(newer);
                        has_weather = false;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .ok();
    tx
}

/// Looks up towns and districts by name, and reports `ShellEvent::WeatherPlaces`.
pub fn search_weather_places(query: String, sender: EventSender) {
    thread::spawn(move || {
        // Names are only matched in the language asked for.
        let thai = query.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c));
        let path = format!(
            "/v1/search?name={}&count=10&language={}&format=json",
            super::lyrics::percent_encode(&query),
            if thai { "th" } else { "en" }
        );
        let places = winhttp_get("geocoding-api.open-meteo.com", &path, true).and_then(|body| parse_places(&body));
        sender.send_blocking(ShellEvent::WeatherPlaces { query, places });
    });
}

fn parse_places(body: &str) -> Option<Vec<WeatherPlace>> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    if v["error"].as_bool() == Some(true) {
        return None;
    }
    // Without matches there is no `results` at all.
    let Some(results) = v["results"].as_array() else { return Some(Vec::new()) };
    let round = |degrees: f64| (degrees * 1e4).round() / 1e4; // as the config file keeps them
    Some(results.iter()
        // Airports, mountains and the like share names with towns.
        .filter(|p| p["feature_code"].as_str().is_some_and(|code| code.starts_with("PPL")))
        .filter_map(|p| {
            let name = p["name"].as_str()?.to_string();
            let mut area: Vec<&str> = ["admin2", "admin1", "country"].iter().filter_map(|key| p[*key].as_str()).collect();
            area.dedup();
            Some(WeatherPlace {
                area: area.join(", "),
                latitude: round(p["latitude"].as_f64()?),
                longitude: round(p["longitude"].as_f64()?),
                name,
            })
        })
        .take(5)
        .collect())
}

fn fetch_open_meteo(cfg: &WeatherConfig) -> Option<WeatherState> {
    let (lat, lon, city) = if cfg.auto_location {
        // Free no-key IP geolocation via ipwho.is
        let geo_json = winhttp_get("ipwho.is", "/", true)?;
        let v: serde_json::Value = serde_json::from_str(&geo_json).ok()?;
        let la = v["latitude"].as_f64()?;
        let lo = v["longitude"].as_f64()?;
        (la, lo, v["city"].as_str().unwrap_or("Local").to_string())
    } else {
        (cfg.latitude?, cfg.longitude?, cfg.city.clone().unwrap_or_else(|| "Local".into()))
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
        for (i, date) in dates.iter().take(5).enumerate() {
            let day_label = match i {
                0 => "Today",
                1 => "Tomorrow",
                _ => weekday_short_from_iso(date.as_str().unwrap_or("")),
            }
            .to_string();
            forecast.push(ForecastDay {
                day_label,
                wmo_code: codes.get(i).and_then(|x| x.as_u64()).unwrap_or(0) as u16,
                temp_max_c: maxs.get(i).and_then(|x| x.as_f64()).unwrap_or(temp_c as f64) as f32,
                temp_min_c: mins.get(i).and_then(|x| x.as_f64()).unwrap_or(temp_c as f64) as f32,
                rain_prob_pct: rains.and_then(|r| r.get(i)).and_then(|x| x.as_u64()).unwrap_or(0) as u8,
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

pub(crate) fn winhttp_get(host: &str, path: &str, https: bool) -> Option<String> {
    struct WinHttpHandle(*mut c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() { unsafe { let _ = WinHttpCloseHandle(self.0); } }
        }
    }
    unsafe {
        let h_sess = WinHttpOpen(&HSTRING::from("caelestia-win/0.1"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0);
        if h_sess.is_null() { return None; }
        let _sess = WinHttpHandle(h_sess);
        let _ = WinHttpSetTimeouts(h_sess, 5_000, 5_000, 5_000, 10_000);
        let h_conn = WinHttpConnect(h_sess, &HSTRING::from(host), if https { 443 } else { 80 }, 0);
        if h_conn.is_null() { return None; }
        let _conn = WinHttpHandle(h_conn);
        let flags = if https { WINHTTP_FLAG_SECURE } else { windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let h_req = WinHttpOpenRequest(h_conn, &HSTRING::from("GET"), &HSTRING::from(path), None, None, std::ptr::null(), flags);
        if h_req.is_null() { return None; }
        let _req = WinHttpHandle(h_req);
        if WinHttpSendRequest(h_req, None, None, 0, 0, 0).is_err()
            || WinHttpReceiveResponse(h_req, std::ptr::null_mut()).is_err()
        {
            return None;
        }
        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let (mut avail, mut read) = (0u32, 0u32);
            if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 { break; }
            let to_read = (avail as usize).min(chunk.len()) as u32;
            if WinHttpReadData(h_req, chunk.as_mut_ptr().cast(), to_read, &mut read).is_err() || read == 0 { break; }
            out.extend_from_slice(&chunk[..read as usize]);
            if out.len() > 1024 * 1024 { break; }
        }
        (!out.is_empty()).then(|| String::from_utf8(out).ok()).flatten()
    }
}

#[cfg(test)]
mod gauge_tests {
    use super::*;

    #[test]
    fn place_search_keeps_towns_and_tells_no_match_from_failure() {
        let body = r#"{"results":[
            {"name":"หางดง","feature_code":"PPLA2","admin2":"หางดง","admin1":"จังหวัดเชียงใหม่","country":"ไทย","latitude":18.687034,"longitude":98.91939},
            {"name":"Airport","feature_code":"AIRP","latitude":1.0,"longitude":2.0}]}"#;
        assert_eq!(parse_places(body), Some(vec![WeatherPlace {
            name: "หางดง".into(), area: "หางดง, จังหวัดเชียงใหม่, ไทย".into(), latitude: 18.687, longitude: 98.9194,
        }]));
        assert_eq!(parse_places(r#"{"generationtime_ms":0.5}"#), Some(Vec::new()));
        assert_eq!(parse_places(r#"{"error":true,"reason":"busy"}"#), None);
        assert_eq!(parse_places("<html>"), None);
    }

    #[test]
    fn resuming_network_sampling_resets_baseline_without_recording_off_tab_average() {
        let t0 = Instant::now();
        let mut st = NetSampleState::new(1_000, 500, t0);
        // Active sample 1s later: 2000 B/s down, 1000 B/s up.
        st.update(3_000, 1_500, t0 + Duration::from_secs(1), true);
        assert_eq!(st.down_hist.len(), 1);
        assert!((st.down_bps - 2_000.0).abs() < 1.0);

        // Simulate inactive Overview phase marking baseline stale, while 99 MB transfers off-tab.
        st.needs_baseline = true;
        st.update(99_003_000, 1_500, t0 + Duration::from_secs(100), true);
        // Resuming must reset the baseline and NOT push the ~990 KB/s off-tab average!
        assert!(!st.needs_baseline);
        assert_eq!(st.down_hist.len(), 1);
        assert_eq!(st.prev_in, 99_003_000);

        // Next active sample 1s later with 0 bytes transferred records 0 B/s cleanly.
        st.update(99_003_000, 1_500, t0 + Duration::from_secs(101), true);
        assert_eq!(st.down_hist.len(), 2);
        assert_eq!(st.down_bps, 0.0);
        assert_eq!(*st.down_hist.back().unwrap(), 0.0);
    }

    #[test]
    fn processor_performance_info_matches_windows_abi_and_sums_groups() {
        assert_eq!(size_of::<SystemProcessorPerformanceInfo>(), 48);
        let group0 = [
            SystemProcessorPerformanceInfo { idle_time: 100, kernel_time: 150, user_time: 50, ..Default::default() },
            SystemProcessorPerformanceInfo { idle_time: 80, kernel_time: 120, user_time: 80, ..Default::default() },
        ];
        let (i, k, u) = sum_processor_times(&group0);
        assert_eq!((i, k, u), (180, 270, 130));
    }
}
