//! Event-driven Core Audio service (`IAudioEndpointVolumeCallback` + `IMMNotificationClient`).
//! Zero polling: OS invokes COM callbacks on volume/mute/device changes and pushes
//! immutable `AudioState` snapshots over the bounded `EventSender`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{implement, interface, IUnknown, IUnknown_Vtbl, Result, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
    IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PropVariantToUInt32};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

use crate::event_bus::EventSender;
use crate::services::app_volume::AppVolumes;
use caelestia_core::state::{AudioApp, AudioOutput, AudioState, OsdKind, ShellEvent};

const fn property(fmtid: u128, pid: u32) -> PROPERTYKEY {
    PROPERTYKEY { fmtid: GUID::from_u128(fmtid), pid }
}
const DEVICE_DESCRIPTION: PROPERTYKEY = property(0xa45c254e_df1c_4efd_8020_67d146a850e0, 2);
const DEVICE_INTERFACE_NAME: PROPERTYKEY = property(0x026e516e_b814_414b_83cd_856d6fef4822, 2);
const ENDPOINT_FORM_FACTOR: PROPERTYKEY = property(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e, 0);

/// The undocumented interface behind the default-device choice in Sound
/// settings. Only `SetDefaultEndpoint` is called; the rest hold vtable slots.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn GetMixFormat(&self) -> HRESULT;
    unsafe fn GetDeviceFormat(&self) -> HRESULT;
    unsafe fn ResetDeviceFormat(&self) -> HRESULT;
    unsafe fn SetDeviceFormat(&self) -> HRESULT;
    unsafe fn GetProcessingPeriod(&self) -> HRESULT;
    unsafe fn SetProcessingPeriod(&self) -> HRESULT;
    unsafe fn GetShareMode(&self) -> HRESULT;
    unsafe fn SetShareMode(&self) -> HRESULT;
    unsafe fn GetPropertyValue(&self) -> HRESULT;
    unsafe fn SetPropertyValue(&self) -> HRESULT;
    unsafe fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Copies a COM-allocated string and frees it.
pub(crate) unsafe fn take_co_task_pwstr(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    unsafe {
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        copy
    }
}

fn device_id(device: &IMMDevice) -> Option<String> {
    unsafe { take_co_task_pwstr(device.GetId().ok()?) }
}

fn property_string(store: &IPropertyStore, key: &PROPERTYKEY) -> String {
    unsafe {
        store.GetValue(key).ok()
            .and_then(|value| PropVariantToStringAlloc(&value).ok())
            .and_then(|text| take_co_task_pwstr(text))
            .unwrap_or_default()
    }
}

/// Active playback devices, in the order Windows lists them.
fn list_outputs(enumerator: &IMMDeviceEnumerator) -> Vec<AudioOutput> {
    let current = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .ok()
        .and_then(|device| device_id(&device));
    let Ok(devices) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    (0..unsafe { devices.GetCount() }.unwrap_or(0))
        .filter_map(|index| unsafe {
            let device = devices.Item(index).ok()?;
            let id = device_id(&device)?;
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let name = property_string(&store, &DEVICE_DESCRIPTION);
            Some(AudioOutput {
                active: current.as_deref() == Some(id.as_str()),
                detail: property_string(&store, &DEVICE_INTERFACE_NAME),
                // 10 is `UnknownFormFactor`.
                form: store.GetValue(&ENDPOINT_FORM_FACTOR).ok()
                    .and_then(|value| PropVariantToUInt32(&value).ok())
                    .unwrap_or(10),
                name: if name.is_empty() { "Audio device".into() } else { name },
                id,
            })
        })
        .collect()
}

/// Makes a device the default, like picking it in Windows. Calls move with it
/// unless a different device was chosen for them.
fn set_default_output(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<()> {
    let current = |role| unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }
        .ok()
        .and_then(|device| device_id(&device));
    let calls_follow = current(eCommunications) == current(eConsole);
    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia] {
            policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role).ok()?;
        }
        if calls_follow {
            policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), eCommunications).ok()?;
        }
    }
    Ok(())
}

/// How often an open list of app volumes looks for changes.
const APP_LIST_INTERVAL: Duration = Duration::from_millis(600);

pub enum AudioCommand {
    SetVolume(f32),
    DeltaVolume(f32),
    ToggleMute,
    SetMicVolume(f32),
    ToggleMicMute,
    SetOutput(String),
    RefreshOutputs,
    RebindDevices,
    /// Open or close the list of app volumes.
    ShowApps(bool),
    /// Keep that list up to date, while someone looks at it.
    WatchApps(bool),
    SetAppVolume(String, f32),
    ToggleAppMute(String),
}

#[derive(Clone)]
pub struct AudioController {
    tx: Sender<AudioCommand>,
}

impl AudioController {
    pub fn set_volume(&self, v: f32) {
        let _ = self.tx.send(AudioCommand::SetVolume(v.clamp(0.0, 1.0)));
    }
    pub fn delta_volume(&self, d: f32) {
        let _ = self.tx.send(AudioCommand::DeltaVolume(d));
    }
    pub fn toggle_mute(&self) {
        let _ = self.tx.send(AudioCommand::ToggleMute);
    }
    pub fn set_mic_volume(&self, v: f32) {
        let _ = self.tx.send(AudioCommand::SetMicVolume(v.clamp(0.0, 1.0)));
    }
    pub fn toggle_mic_mute(&self) {
        let _ = self.tx.send(AudioCommand::ToggleMicMute);
    }
    pub fn show_apps(&self, show: bool) {
        let _ = self.tx.send(AudioCommand::ShowApps(show));
    }
    pub fn watch_apps(&self, watch: bool) {
        let _ = self.tx.send(AudioCommand::WatchApps(watch));
    }
    pub fn set_app_volume(&self, key: String, v: f32) {
        let _ = self.tx.send(AudioCommand::SetAppVolume(key, v.clamp(0.0, 1.0)));
    }
    pub fn toggle_app_mute(&self, key: String) {
        let _ = self.tx.send(AudioCommand::ToggleAppMute(key));
    }
    pub fn set_output(&self, id: String) {
        let _ = self.tx.send(AudioCommand::SetOutput(id));
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    is_mic: bool,
    shared: Arc<Mutex<AudioState>>,
    sender: EventSender,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        let data = unsafe { &*pnotify };
        let snap = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_mic {
                g.mic_volume = data.fMasterVolume;
                g.mic_muted = data.bMuted.as_bool();
            } else {
                g.volume = data.fMasterVolume;
                g.muted = data.bMuted.as_bool();
            }
            g.clone()
        };
        self.sender.send(ShellEvent::AudioUpdated {
            state: snap,
            show_osd: Some(if self.is_mic { OsdKind::Microphone } else { OsdKind::Volume }),
        });
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotifyClient {
    cmd_tx: Sender<AudioCommand>,
}

impl IMMNotificationClient_Impl for DeviceNotifyClient_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        let _ = self.cmd_tx.send(AudioCommand::RefreshOutputs);
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        let _ = self.cmd_tx.send(AudioCommand::RefreshOutputs);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        let _ = self.cmd_tx.send(AudioCommand::RefreshOutputs);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if role == eConsole {
            let _ = self.cmd_tx.send(AudioCommand::RebindDevices);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

static LAST_PEAK: AtomicU32 = AtomicU32::new(0.0f32.to_bits());
static LAST_PEAK_REQUEST_MS: AtomicU64 = AtomicU64::new(0);
static PEAK_DEVICE_GENERATION: AtomicU64 = AtomicU64::new(0);
static AUDIO_NOTIFY_REGISTERED: AtomicBool = AtomicBool::new(false);
static PEAK_EPOCH: OnceLock<Instant> = OnceLock::new();
static PEAK_WAKER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();

/// Returns the default render endpoint generation when the Core Audio
/// notification client is active, or `None` if callers must fall back to polling.
pub(crate) fn output_device_generation() -> Option<u64> {
    AUDIO_NOTIFY_REGISTERED
        .load(Ordering::Acquire)
        .then(|| PEAK_DEVICE_GENERATION.load(Ordering::Acquire))
}

fn peak_now_ms() -> u64 {
    PEAK_EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn peak_waker() -> &'static mpsc::SyncSender<()> {
    PEAK_WAKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        let _ = thread::Builder::new()
            .name("audio-peak".into())
            .spawn(move || audio_peak_thread(rx));
        tx
    })
}

/// Reads live speaker peak amplitude (`0.0..=1.0`) via WASAPI `IAudioMeterInformation`
/// on demand ONLY while the Media visualiser is actively visible (0% CPU when closed!).
pub fn sample_output_peak() -> f32 {
    LAST_PEAK_REQUEST_MS.store(peak_now_ms(), Ordering::Relaxed);
    let _ = peak_waker().try_send(());
    f32::from_bits(LAST_PEAK.load(Ordering::Relaxed))
}

fn audio_peak_thread(rx: Receiver<()>) {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
    }
    let mut enumerator: Option<IMMDeviceEnumerator> = None;
    let mut meter: Option<IAudioMeterInformation> = None;
    let mut seen_generation = PEAK_DEVICE_GENERATION.load(Ordering::Acquire);
    while rx.recv().is_ok() {
        loop {
            if peak_now_ms().saturating_sub(LAST_PEAK_REQUEST_MS.load(Ordering::Relaxed)) >= 250 {
                break;
            }
            let generation = PEAK_DEVICE_GENERATION.load(Ordering::Acquire);
            if generation != seen_generation {
                meter = None;
                seen_generation = generation;
            }
            if meter.is_none() {
                if enumerator.is_none() {
                    enumerator = unsafe {
                        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
                    };
                }
                meter = enumerator.as_ref().and_then(|e| unsafe {
                    e.GetDefaultAudioEndpoint(eRender, eConsole)
                        .ok()
                        .and_then(|d| d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok())
                });
                if meter.is_none() {
                    enumerator = None;
                }
            }
            let value = match meter.as_ref().map(|m| unsafe { m.GetPeakValue() }) {
                Some(Ok(v)) => {
                    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
                }
                _ => {
                    meter = None;
                    0.0
                }
            };
            LAST_PEAK.store(value.to_bits(), Ordering::Relaxed);
            thread::sleep(Duration::from_millis(16));
        }
        LAST_PEAK.store(0.0f32.to_bits(), Ordering::Relaxed);
    }
}

pub fn spawn_audio_service(sender: EventSender) -> AudioController {
    let (tx, rx) = mpsc::channel();
    let tx_clone = tx.clone();
    thread::Builder::new()
        .name("core-audio".into())
        .spawn(move || audio_thread(sender, tx_clone, rx))
        .ok();
    AudioController { tx }
}

fn audio_thread(sender: EventSender, cmd_tx: Sender<AudioCommand>, rx: Receiver<AudioCommand>) {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
    }
    let Ok(enumerator): Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return;
    };

    let shared = Arc::new(Mutex::new(AudioState::default()));
    let dev_client: IMMNotificationClient = DeviceNotifyClient { cmd_tx }.into();
    if unsafe { enumerator.RegisterEndpointNotificationCallback(&dev_client) }.is_ok() {
        AUDIO_NOTIFY_REGISTERED.store(true, Ordering::Release);
    }

    let render_cb: IAudioEndpointVolumeCallback = VolumeCallback {
        is_mic: false,
        shared: shared.clone(),
        sender: sender.clone(),
    }
    .into();
    let mic_cb: IAudioEndpointVolumeCallback = VolumeCallback {
        is_mic: true,
        shared: shared.clone(),
        sender: sender.clone(),
    }
    .into();

    let bind = |flow: EDataFlow, cb: &IAudioEndpointVolumeCallback| -> Option<IAudioEndpointVolume> {
        let dev = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole).ok()? };
        let ep: IAudioEndpointVolume = unsafe { dev.Activate(CLSCTX_ALL, None).ok()? };
        let _ = unsafe { ep.RegisterControlChangeNotify(cb) };
        Some(ep)
    };

    let mut render_ep = bind(eRender, &render_cb);
    let mut mic_ep = bind(eCapture, &mic_cb);

    let read_initial = |r: &Option<IAudioEndpointVolume>, m: &Option<IAudioEndpointVolume>| {
        let state = {
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ep) = r {
                g.volume = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.5) };
                g.muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                g.device_name = "Speakers".into();
            }
            if let Some(ep) = m {
                g.mic_volume = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.8) };
                g.mic_muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
            }
            g.outputs = list_outputs(&enumerator);
            g.clone()
        };
        sender.send_blocking(ShellEvent::AudioUpdated { state, show_osd: None });
    };

    read_initial(&render_ep, &mic_ep);

    let mut app_volumes = AppVolumes::default();
    // The app whose volume was set last, and when its streams were looked up for that.
    let mut adjusted: Option<(String, std::time::Instant)> = None;
    let mut watching = false;
    // Changes the open app list and reports it when that made a difference.
    let update_apps = |change: &mut dyn FnMut(&mut Option<Vec<AudioApp>>)| {
        let changed = {
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            let before = g.apps.clone();
            change(&mut g.apps);
            (g.apps != before).then(|| g.clone())
        };
        if let Some(state) = changed {
            sender.send_blocking(ShellEvent::AudioUpdated { state, show_osd: None });
        }
    };

    // Sleeps completely in kernel until an outbound command or device switch arrives!
    loop {
        let open = shared.lock().unwrap_or_else(|e| e.into_inner()).apps.is_some();
        let cmd = if watching && open {
            match rx.recv_timeout(APP_LIST_INTERVAL) {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => AudioCommand::WatchApps(true),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };
        match cmd {
            AudioCommand::ShowApps(show) => {
                let apps = show.then(|| app_volumes.list(&enumerator));
                let state = {
                    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                    g.apps = apps;
                    g.clone()
                };
                // Always answered: a volume change that was on its way may have shown
                // the old list again, and a second click has to get past that.
                sender.send_blocking(ShellEvent::AudioUpdated { state, show_osd: None });
            }
            AudioCommand::WatchApps(watch) => {
                watching = watch;
                if watch && open {
                    let apps = app_volumes.list(&enumerator);
                    update_apps(&mut |list| *list = Some(apps.clone()));
                }
            }
            AudioCommand::SetAppVolume(key, level) => {
                // Reach streams that began since, without searching at every step of a drag.
                if adjusted.as_ref().is_none_or(|(last, at)| *last != key || at.elapsed() >= APP_LIST_INTERVAL) {
                    app_volumes.refresh(&enumerator);
                    adjusted = Some((key.clone(), std::time::Instant::now()));
                }
                app_volumes.set_volume(&key, level);
                update_apps(&mut |list| if let Some(app) = list.iter_mut().flatten().find(|a| a.key == key) { app.volume = level; });
            }
            AudioCommand::ToggleAppMute(key) => {
                // The opposite of what the list shows, also for streams that began since.
                let muted = shared.lock().unwrap_or_else(|e| e.into_inner())
                    .apps.iter().flatten().find(|a| a.key == key).map(|a| !a.muted);
                if let Some(muted) = muted {
                    app_volumes.refresh(&enumerator);
                    app_volumes.set_muted(&key, muted);
                    update_apps(&mut |list| if let Some(app) = list.iter_mut().flatten().find(|a| a.key == key) { app.muted = muted; });
                }
            }
            AudioCommand::SetVolume(v) => {
                if let Some(ref ep) = render_ep {
                    let _ = unsafe { ep.SetMasterVolumeLevelScalar(v, std::ptr::null()) };
                }
            }
            AudioCommand::DeltaVolume(d) => {
                if let Some(ref ep) = render_ep {
                    let cur = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.5) };
                    let next = (cur + d).clamp(0.0, 1.0);
                    let _ = unsafe { ep.SetMasterVolumeLevelScalar(next, std::ptr::null()) };
                }
            }
            AudioCommand::ToggleMute => {
                if let Some(ref ep) = render_ep {
                    let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                    let _ = unsafe { ep.SetMute(!muted, std::ptr::null()) };
                }
            }
            AudioCommand::SetMicVolume(v) => {
                if let Some(ref ep) = mic_ep {
                    let _ = unsafe { ep.SetMasterVolumeLevelScalar(v, std::ptr::null()) };
                }
            }
            AudioCommand::ToggleMicMute => {
                if let Some(ref ep) = mic_ep {
                    let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                    let _ = unsafe { ep.SetMute(!muted, std::ptr::null()) };
                }
            }
            AudioCommand::SetOutput(id) => {
                // The default-device callback reports the change back.
                if let Err(err) = set_default_output(&enumerator, &id) {
                    eprintln!("Could not switch the output device: {err}");
                }
            }
            AudioCommand::RefreshOutputs => {
                let outputs = list_outputs(&enumerator);
                let next = {
                    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if g.outputs != outputs {
                        g.outputs = outputs;
                        Some(g.clone())
                    } else {
                        None
                    }
                };
                if let Some(state) = next {
                    sender.send_blocking(ShellEvent::AudioUpdated { state, show_osd: None });
                }
            }
            AudioCommand::RebindDevices => {
                PEAK_DEVICE_GENERATION.fetch_add(1, Ordering::Release);
                if let Some(ref ep) = render_ep {
                    let _ = unsafe { ep.UnregisterControlChangeNotify(&render_cb) };
                }
                if let Some(ref ep) = mic_ep {
                    let _ = unsafe { ep.UnregisterControlChangeNotify(&mic_cb) };
                }
                render_ep = bind(eRender, &render_cb);
                mic_ep = bind(eCapture, &mic_cb);
                read_initial(&render_ep, &mic_ep);
            }
        }
    }
}
