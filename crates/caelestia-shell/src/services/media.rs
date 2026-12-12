//! Event-driven WinRT SMTC (GlobalSystemMediaTransportControlsSessionManager) service.
//! Zero polling: subscribes to CurrentSessionChanged, MediaPropertiesChanged, and
//! PlaybackInfoChanged and TimelinePropertiesChanged.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager, GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    MediaPropertiesChangedEventArgs, PlaybackInfoChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::event_bus::EventSender;
use caelestia_core::state::{MediaState, MediaTimeline, SharedBitmap, ShellEvent};

pub enum MediaCommand {
    Refresh,
    Timeline,
    RebindSession,
    PlayPause,
    Next,
    Prev,
}

#[derive(Clone)]
pub struct MediaController {
    tx: Sender<MediaCommand>,
}

impl MediaController {
    pub fn play_pause(&self) {
        let _ = self.tx.send(MediaCommand::PlayPause);
    }
    pub fn next(&self) {
        let _ = self.tx.send(MediaCommand::Next);
    }
    pub fn prev(&self) {
        let _ = self.tx.send(MediaCommand::Prev);
    }
}

pub fn spawn_media_service(sender: EventSender) -> MediaController {
    let (tx, rx) = mpsc::channel();
    let tx_clone = tx.clone();
    thread::Builder::new().name("winrt-smtc".into()).spawn(move || smtc_thread(sender, tx_clone, rx)).ok();
    MediaController { tx }
}

fn smtc_thread(sender: EventSender, tx: Sender<MediaCommand>, rx: Receiver<MediaCommand>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return;
    };
    let Ok(manager) = op.get() else {
        return;
    };

    let tx_sess = tx.clone();
    let _ = manager.CurrentSessionChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        CurrentSessionChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_sess.send(MediaCommand::RebindSession);
        Ok(())
    }));

    let attach = |mgr: &GlobalSystemMediaTransportControlsSessionManager,
                  tx_inner: &Sender<MediaCommand>|
     -> Option<(GlobalSystemMediaTransportControlsSession, [Option<i64>; 3])> {
        let sess = mgr.GetCurrentSession().ok()?;
        let t1 = tx_inner.clone();
        let media = sess.MediaPropertiesChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            MediaPropertiesChangedEventArgs,
        >::new(move |_, _| {
            let _ = t1.send(MediaCommand::Refresh);
            Ok(())
        }));
        let t2 = tx_inner.clone();
        let playback = sess.PlaybackInfoChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            PlaybackInfoChangedEventArgs,
        >::new(move |_, _| {
            let _ = t2.send(MediaCommand::Refresh);
            Ok(())
        }));
        let timeline_tx = tx_inner.clone();
        let timeline = sess.TimelinePropertiesChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            TimelinePropertiesChangedEventArgs,
        >::new(move |_, _| {
            let _ = timeline_tx.send(MediaCommand::Timeline);
            Ok(())
        }));
        Some((sess, [media.ok(), playback.ok(), timeline.ok()]))
    };

    let mut current_session = attach(&manager, &tx);
    let _ = tx.send(MediaCommand::Refresh);

    let mut last_art_key = String::new();
    let mut cached_art: Option<SharedBitmap> = None;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            MediaCommand::RebindSession => {
                if let Some((previous, [media, playback, timeline])) = current_session.take() {
                    if let Some(id) = media {
                        let _ = previous.RemoveMediaPropertiesChanged(id);
                    }
                    if let Some(id) = playback {
                        let _ = previous.RemovePlaybackInfoChanged(id);
                    }
                    if let Some(id) = timeline {
                        let _ = previous.RemoveTimelinePropertiesChanged(id);
                    }
                }
                current_session = attach(&manager, &tx);
                let _ = tx.send(MediaCommand::Refresh);
            }
            MediaCommand::PlayPause => {
                if let Some((ref s, _)) = current_session {
                    if let Ok(op) = s.TryTogglePlayPauseAsync() {
                        let _ = op.get();
                    }
                }
            }
            MediaCommand::Next => {
                if let Some((ref s, _)) = current_session {
                    if let Ok(op) = s.TrySkipNextAsync() {
                        let _ = op.get();
                    }
                }
            }
            MediaCommand::Prev => {
                if let Some((ref s, _)) = current_session {
                    if let Ok(op) = s.TrySkipPreviousAsync() {
                        let _ = op.get();
                    }
                }
            }
            MediaCommand::Timeline => {
                sender.send(ShellEvent::TimelineUpdated(current_session.as_ref().and_then(|(s, _)| read_timeline(s))));
            }
            MediaCommand::Refresh => {
                let state = if let Some((ref s, _)) = current_session {
                    let app_id = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
                    let playing = s
                        .GetPlaybackInfo()
                        .and_then(|pi| pi.PlaybackStatus())
                        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                        .unwrap_or(false);
                    if let Ok(prop_op) = s.TryGetMediaPropertiesAsync() {
                        if let Ok(props) = prop_op.get() {
                            let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
                            let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
                            let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
                            let key = format!("{app_id}|{title}|{artist}|{album}");
                            if key != last_art_key {
                                last_art_key = key;
                                cached_art = props.Thumbnail().ok().and_then(|thumb| decode_thumbnail(&thumb)).map(SharedBitmap::new);
                            }
                            MediaState {
                                active: !title.is_empty() || !artist.is_empty(),
                                playing,
                                title,
                                artist,
                                album,
                                app_id,
                                timeline: read_timeline(s),
                                art_bgra: cached_art.clone(),
                            }
                        } else {
                            MediaState::default()
                        }
                    } else {
                        MediaState::default()
                    }
                } else {
                    last_art_key.clear();
                    cached_art = None;
                    MediaState::default()
                };
                sender.send(ShellEvent::MediaUpdated(state));
            }
        }
    }
}

fn read_timeline(session: &GlobalSystemMediaTransportControlsSession) -> Option<MediaTimeline> {
    let timeline = session.GetTimelineProperties().ok()?;
    let start = timeline.StartTime().ok()?.Duration;
    let ticks = timeline.EndTime().ok()?.Duration.checked_sub(start)?;
    if ticks <= 0 {
        return None;
    }
    let info = session.GetPlaybackInfo().ok()?;
    let rate = if info.PlaybackStatus().ok()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing {
        info.PlaybackRate().and_then(|v| v.Value()).unwrap_or(1.)
    } else {
        0.
    };
    let pos = timeline.Position().ok()?.Duration.saturating_sub(start);
    let age = timeline
        .LastUpdatedTime()
        .ok()
        .and_then(|t| {
            // WinRT timestamps use 100 ns ticks since 1601, including the epoch offset.
            let ticks = t.UniversalTime.checked_sub(116_444_736_000_000_000)?;
            let nanos = u64::try_from(ticks).ok()?.checked_mul(100)?;
            let stamp = std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_nanos(nanos))?;
            stamp.elapsed().ok()
        })
        .map_or(0., |age| age.as_secs_f64());
    Some(MediaTimeline {
        position: pos as f64 / 1e7 + age * rate,
        duration: ticks as f64 / 1e7,
        rate,
        sampled_at: std::time::Instant::now(),
    })
}

fn decode_thumbnail(thumb: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<(u32, u32, Vec<u8>)> {
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?.min(4 * 1024 * 1024) as u32;
    if size == 0 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size).ok()?.get().ok()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;

    decode_square(&bytes)
}

/// Decode embedded profile images and media thumbnails at the same texture size.
pub(crate) fn decode_square(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    decode_texture(bytes, 256, 256)
}

pub(crate) fn decode_texture(bytes: &[u8], width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mem = SHCreateMemStream(Some(bytes))?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = wic.CreateDecoderFromStream(&mem, std::ptr::null(), WICDecodeMetadataCacheOnLoad).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, width, height, WICBitmapInterpolationModeFant).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let stride = width.checked_mul(4)?;
        let mut bgra = vec![0u8; stride.checked_mul(height)? as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        Some((width, height, bgra))
    }
}
