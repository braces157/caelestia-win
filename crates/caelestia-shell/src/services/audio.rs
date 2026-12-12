//! Event-driven Core Audio service (`IAudioEndpointVolumeCallback` + `IMMNotificationClient`).
//! Zero polling: OS invokes COM callbacks on volume/mute/device changes and pushes
//! immutable `AudioState` snapshots over the bounded `EventSender`.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
    IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA,
    DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::Foundation::PROPERTYKEY;

use crate::event_bus::EventSender;
use caelestia_core::state::{AudioState, OsdKind, ShellEvent};

pub enum AudioCommand {
    SetVolume(f32),
    DeltaVolume(f32),
    ToggleMute,
    SetMicVolume(f32),
    ToggleMicMute,
    RebindDevices,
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
            let mut g = self.shared.lock().unwrap();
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
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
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

/// Reads live speaker peak amplitude (`0.0..=1.0`) via WASAPI `IAudioMeterInformation`
/// on demand ONLY while the Media visualiser is actively visible (0% CPU when closed!).
pub fn sample_output_peak() -> f32 {
    thread_local! {
        static METER: std::cell::RefCell<Option<IAudioMeterInformation>> = const { std::cell::RefCell::new(None) };
    }
    METER.with(|cell| {
        if cell.borrow().is_none() {
            let meter = unsafe {
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .ok()
                    .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole).ok())
                    .and_then(|d| d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok())
            };
            *cell.borrow_mut() = meter;
        }
        if let Some(ref m) = *cell.borrow() {
            unsafe { m.GetPeakValue().unwrap_or(0.0).clamp(0.0, 1.0) }
        } else {
            0.0
        }
    })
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
    let _ = unsafe { enumerator.RegisterEndpointNotificationCallback(&dev_client) };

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
        let mut g = shared.lock().unwrap();
        if let Some(ep) = r {
            g.volume = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.5) };
            g.muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
            g.device_name = "Speakers".into();
        }
        if let Some(ep) = m {
            g.mic_volume = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.8) };
            g.mic_muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
        }
        sender.send(ShellEvent::AudioUpdated { state: g.clone(), show_osd: None });
    };

    read_initial(&render_ep, &mic_ep);

    // Sleeps completely in kernel until an outbound command or device switch arrives!
    while let Ok(cmd) = rx.recv() {
        match cmd {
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
            AudioCommand::RebindDevices => {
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
