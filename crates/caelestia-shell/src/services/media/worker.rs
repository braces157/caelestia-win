//! Keep native SMTC callbacks and their heap in a disposable process.
use super::{MediaCommand, MediaState, MediaTimeline, SharedBitmap, smtc_thread};
use crate::event_bus::EventSender;
use caelestia_core::state::ShellEvent;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) enum Update {
    Alive,
    Timeline(Option<MediaTimeline>),
    Media(MediaState),
}

const MAX_HEADER: usize = 1024 * 1024;
const ART_BYTES: usize = 256 * 256 * 4;

fn write_update(mut out: impl Write, update: &Update) -> io::Result<()> {
    let header = serde_json::to_vec(update)?;
    let art = match update {
        Update::Media(state) => state.art_bgra.as_ref(),
        _ => None,
    };
    if header.len() > MAX_HEADER || art.is_some_and(|a| a.2.len() != ART_BYTES) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    out.write_all(&(header.len() as u32).to_le_bytes())?;
    out.write_all(&[art.is_some() as u8])?;
    out.write_all(&header)?;
    if let Some(bitmap) = art {
        out.write_all(&bitmap.2)?;
    }
    out.flush()
}

fn read_update(mut input: impl Read, cached: &mut Option<SharedBitmap>) -> io::Result<Update> {
    let mut prefix = [0; 5];
    input.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix[..4].try_into().unwrap()) as usize;
    if len > MAX_HEADER || prefix[4] > 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut header = vec![0; len];
    input.read_exact(&mut header)?;
    let mut update = serde_json::from_slice(&header)?;
    if let Update::Media(state) = &mut update {
        if prefix[4] == 1 {
            let mut pixels = vec![0; ART_BYTES];
            input.read_exact(&mut pixels)?;
            if cached.as_ref().is_none_or(|a| a.2 != pixels) {
                *cached = Some(Arc::new((256, 256, pixels)));
            }
        } else {
            *cached = None;
        }
        state.art_bgra = cached.clone();
    } else if prefix[4] != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(update)
}

pub(super) fn publish(update: Update) {
    if write_update(io::stdout().lock(), &update).is_err() {
        std::process::exit(1);
    }
}

pub fn run_worker() {
    let (tx, rx) = mpsc::channel();
    let controls = tx.clone();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut byte = [0];
        while input.read_exact(&mut byte).is_ok() {
            let cmd = match byte[0] {
                b'p' => MediaCommand::PlayPause,
                b'n' => MediaCommand::Next,
                b'b' => MediaCommand::Prev,
                _ => break,
            };
            if controls.send(cmd).is_err() {
                break;
            }
        }
        // Parent closed its pipe. A blocked WinRT call must not orphan us.
        std::process::exit(0);
    });
    smtc_thread(tx, rx);
}

#[derive(Clone, Default)]
pub struct MediaController(Arc<Mutex<Option<mpsc::SyncSender<u8>>>>);

impl MediaController {
    fn send(&self, byte: u8) {
        if let Ok(guard) = self.0.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.try_send(byte);
            }
        }
    }
    pub fn play_pause(&self) {
        self.send(b'p');
    }
    pub fn next(&self) {
        self.send(b'n');
    }
    pub fn prev(&self) {
        self.send(b'b');
    }
}

fn supervise(sender: &EventSender, controller: &MediaController) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--media-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdout.take().unwrap();
    let mut output = child.stdin.take().unwrap();
    let (tx, rx) = mpsc::sync_channel::<u8>(8);
    *controller.0.lock().unwrap() = Some(tx);
    let writer = thread::spawn(move || {
        while let Ok(byte) = rx.recv() {
            if output.write_all(&[byte]).is_err() {
                break;
            }
        }
    });
    let (updates, events) = mpsc::sync_channel(4);
    let reader = thread::spawn(move || {
        let mut cached = None;
        while let Ok(update) = read_update(&mut input, &mut cached) {
            if updates.send(update).is_err() {
                break;
            }
        }
    });
    while let Ok(update) = events.recv_timeout(Duration::from_secs(20)) {
        match update {
            Update::Alive => (),
            Update::Media(state) => sender.send(ShellEvent::MediaUpdated(state)),
            Update::Timeline(t) => sender.send(ShellEvent::TimelineUpdated(t)),
        }
    }
    *controller.0.lock().unwrap() = None;
    drop(events);
    let _ = child.kill();
    let result = child.wait();
    let _ = writer.join();
    let _ = reader.join();
    sender.send(ShellEvent::MediaUpdated(MediaState::default()));
    result.map(|_| ())
}

pub fn spawn_media_service(sender: EventSender) -> MediaController {
    let controller = MediaController::default();
    let worker = controller.clone();
    thread::Builder::new()
        .name("media-supervisor".into())
        .spawn(move || {
            let mut delay = 1;
            while Arc::strong_count(&worker.0) > 1 {
                let start = std::time::Instant::now();
                if let Err(error) = supervise(&sender, &worker) {
                    eprintln!("Media worker failed: {error}");
                }
                if start.elapsed().as_secs() >= 60 {
                    delay = 1;
                }
                thread::sleep(Duration::from_secs(delay));
                delay = (delay * 2).min(60);
            }
        })
        .ok();
    controller
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_frames_preserve_art_and_timeline_across_heartbeats() {
        let state = MediaState {
            title: "a\nb 🎵".into(),
            timeline: Some(MediaTimeline {
                position: 2.,
                duration: 10.,
                rate: 1.,
                sampled_at: std::time::Instant::now(),
            }),
            art_bgra: Some(Arc::new((256, 256, vec![42; ART_BYTES]))),
            ..Default::default()
        };
        let mut bytes = vec![];
        for update in [
            Update::Media(state.clone()),
            Update::Alive,
            Update::Timeline(None),
            Update::Media(state),
            Update::Media(MediaState::default()),
        ] {
            write_update(&mut bytes, &update).unwrap();
        }
        let mut input = bytes.as_slice();
        let mut cache = None;
        let Update::Media(first) = read_update(&mut input, &mut cache).unwrap() else {
            panic!()
        };
        assert_eq!(first.title, "a\nb 🎵");
        assert!((first.timeline.unwrap().position - 2.).abs() < 0.1);
        assert!(matches!(
            read_update(&mut input, &mut cache),
            Ok(Update::Alive)
        ));
        assert!(matches!(
            read_update(&mut input, &mut cache),
            Ok(Update::Timeline(None))
        ));
        let Update::Media(next) = read_update(&mut input, &mut cache).unwrap() else {
            panic!()
        };
        assert!(Arc::ptr_eq(
            &first.art_bgra.unwrap(),
            &next.art_bgra.unwrap()
        ));
        read_update(&mut input, &mut cache).unwrap();
        assert!(cache.is_none());
    }

    #[test]
    fn reject_oversized_or_incomplete_worker_output() {
        for data in [
            &[255, 255, 255, 255, 0][..],
            &[1, 0, 0, 0, 0],
            &[2, 0, 0, 0, 0, 123, 125],
        ] {
            assert!(read_update(data, &mut None).is_err());
        }
    }

    #[test]
    fn disconnected_controls_are_never_replayed() {
        let ctl = MediaController::default();
        ctl.next();
        let (tx, rx) = mpsc::sync_channel(1);
        *ctl.0.lock().unwrap() = Some(tx);
        ctl.prev();
        ctl.play_pause();
        assert_eq!(rx.try_recv().unwrap(), b'b');
        assert!(rx.try_recv().is_err());
    }
}
