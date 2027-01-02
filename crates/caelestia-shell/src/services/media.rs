//! Event-driven WinRT SMTC (GlobalSystemMediaTransportControlsSessionManager) service.
//! Zero polling: subscribes to SessionsChanged, CurrentSessionChanged, PlaybackInfoChanged
//! across all active sessions, and MediaPropertiesChanged / TimelinePropertiesChanged on
//! the selected session.

mod cover;
mod worker;

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
pub use worker::{MediaController, run_worker, spawn_media_service};
use worker::Update;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamWithContentType};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

use caelestia_core::config::MediaConfig;
use caelestia_core::state::{
    MediaSessionInfo, MediaState, MediaTimeline, SharedBitmap, player_display_name,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersistedPin {
    pub app_id: String,
    #[serde(default)]
    pub title: String,
}

pub enum MediaCommand {
    /// Initial handshake from the supervisor with preferences and any saved pin.
    Init {
        epoch: u64,
        preferred_players: Vec<String>,
        pin: Option<PersistedPin>,
    },
    Refresh,
    Timeline,
    RebindSessions,
    ReevaluateSessions,
    PlayPause,
    Next,
    Prev,
    /// Jump to this fraction of the track.
    Seek(f32),
    /// Pin a specific session by `(app_id, occurrence)`.
    SelectSession { app_id: String, occurrence: usize },
    /// Cycle through active sessions (`+1` next, `-1` previous).
    CycleSession(i8),
    /// Update priority order from config (earlier matches win).
    SetPreferredPlayers(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SessionKey {
    app_id: String,
    occurrence: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaybackState {
    Closed,
    Opened,
    Changing,
    Stopped,
    Playing,
    Paused,
}

impl PlaybackState {
    fn from_winrt(status: Option<GlobalSystemMediaTransportControlsSessionPlaybackStatus>) -> Self {
        use GlobalSystemMediaTransportControlsSessionPlaybackStatus as S;
        match status {
            Some(S::Closed) => Self::Closed,
            Some(S::Changing) => Self::Changing,
            Some(S::Stopped) => Self::Stopped,
            Some(S::Playing) => Self::Playing,
            Some(S::Paused) => Self::Paused,
            _ => Self::Opened,
        }
    }

    fn is_playing(self) -> bool {
        self == Self::Playing
    }

    /// True while playing or mid-track transition (`Changing`), so skipping a song
    /// in a preferred player does not flicker to another playing app.
    fn is_active_playback(self) -> bool {
        matches!(self, Self::Playing | Self::Changing)
    }

    fn has_media_state(self) -> bool {
        !matches!(self, Self::Opened | Self::Stopped | Self::Closed)
    }
}

#[derive(Clone, Debug)]
struct SessionCandidate {
    key: SessionKey,
    status: PlaybackState,
    is_windows_current: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SelectionOutcome {
    selected: Option<SessionKey>,
    sessions: Vec<MediaSessionInfo>,
}

/// Priority match index for `app_id` against `preferred_players` (earlier entry wins).
fn priority_rank(app_id: &str, preferred_players: &[String]) -> Option<usize> {
    let lower = app_id.to_ascii_lowercase();
    preferred_players.iter().enumerate().find_map(|(idx, pattern)| {
        let needle = pattern.trim().to_ascii_lowercase();
        (!needle.is_empty() && lower.contains(&needle)).then_some(idx)
    })
}

struct SessionSelector {
    preferred_players: Vec<String>,
    pinned: Option<SessionKey>,
    pending_restore: Option<PersistedPin>,
}

impl SessionSelector {
    fn new(preferred_players: Vec<String>) -> Self {
        Self {
            preferred_players,
            pinned: None,
            pending_restore: None,
        }
    }

    fn set_preferred_players(&mut self, preferred_players: Vec<String>) {
        self.preferred_players = preferred_players;
    }

    fn set_pending_restore(&mut self, pin: PersistedPin) {
        self.pending_restore = Some(pin);
    }

    fn pinned_key(&self) -> Option<&SessionKey> {
        self.pinned.as_ref()
    }

    fn ordered_active<'a>(&self, candidates: &'a [SessionCandidate]) -> Vec<(&'a SessionCandidate, String, Option<usize>)> {
        let mut active: Vec<_> = candidates
            .iter()
            .filter(|c| c.status != PlaybackState::Closed)
            .map(|c| {
                let name = player_display_name(&c.key.app_id);
                let rank = priority_rank(&c.key.app_id, &self.preferred_players);
                (c, name, rank)
            })
            .collect();
        active.sort_by(|(ca, na, ra), (cb, nb, rb)| {
            ra.unwrap_or(usize::MAX)
                .cmp(&rb.unwrap_or(usize::MAX))
                .then_with(|| na.to_ascii_lowercase().cmp(&nb.to_ascii_lowercase()))
                .then_with(|| ca.key.app_id.to_ascii_lowercase().cmp(&cb.key.app_id.to_ascii_lowercase()))
                .then_with(|| ca.key.occurrence.cmp(&cb.key.occurrence))
        });
        active
    }

    fn select(&mut self, candidates: &[SessionCandidate], key: SessionKey) -> SelectionOutcome {
        self.pending_restore = None;
        let active = self.ordered_active(candidates);
        if active.len() > 1 && active.iter().any(|(c, _, _)| c.key == key) {
            self.pinned = Some(key);
        }
        self.resolve_ordered(&active)
    }

    fn cycle(&mut self, candidates: &[SessionCandidate], delta: i8) -> SelectionOutcome {
        self.pending_restore = None;
        let active = self.ordered_active(candidates);
        if active.len() > 1 {
            let current = self.resolve_ordered(&active).selected;
            let pos = current
                .as_ref()
                .and_then(|k| active.iter().position(|(c, _, _)| &c.key == k))
                .unwrap_or(0);
            let step = if delta < 0 { -1isize } else { 1isize };
            let next = (pos as isize + step).rem_euclid(active.len() as isize) as usize;
            self.pinned = Some(active[next].0.key.clone());
        }
        self.resolve_ordered(&active)
    }

    /// Resolves the active session. `resolve_title` is only queried when restoring
    /// a persisted pin across a worker restart and multiple sessions share the same `app_id`.
    fn resolve_with_titles(
        &mut self,
        candidates: &[SessionCandidate],
        mut resolve_title: impl FnMut(&SessionKey) -> Option<String>,
    ) -> SelectionOutcome {
        let active = self.ordered_active(candidates);
        if let Some(pin) = self.pending_restore.take()
            && active.len() > 1
        {
            let matching: Vec<&SessionKey> = active
                .iter()
                .filter(|(c, _, _)| c.key.app_id == pin.app_id)
                .map(|(c, _, _)| &c.key)
                .collect();
            if matching.len() == 1 {
                self.pinned = Some(matching[0].clone());
            } else if matching.len() > 1 && !pin.title.is_empty() {
                let by_title: Vec<&SessionKey> = matching
                    .into_iter()
                    .filter(|k| resolve_title(k).as_deref() == Some(pin.title.as_str()))
                    .collect();
                if by_title.len() == 1 {
                    self.pinned = Some(by_title[0].clone());
                }
            }
        }
        self.resolve_ordered(&active)
    }

    #[cfg(test)]
    fn resolve(&mut self, candidates: &[SessionCandidate]) -> SelectionOutcome {
        self.resolve_with_titles(candidates, |_| None)
    }

    fn resolve_ordered(&mut self, active: &[(&SessionCandidate, String, Option<usize>)]) -> SelectionOutcome {
        if active.is_empty() {
            self.pinned = None;
            return SelectionOutcome::default();
        }
        // Clear any manual override once there is no longer a choice or the pinned app closed.
        if active.len() <= 1 || self.pinned.as_ref().is_some_and(|k| !active.iter().any(|(c, _, _)| &c.key == k)) {
            self.pinned = None;
        }

        let selected = if let Some(ref pinned) = self.pinned {
            Some(pinned.clone())
        } else {
            active
                .iter()
                .enumerate()
                .max_by_key(|(idx, (c, _, rank))| {
                    (
                        c.status.is_active_playback(),
                        Reverse(rank.unwrap_or(usize::MAX)),
                        c.status.is_playing(),
                        c.status.has_media_state(),
                        c.is_windows_current,
                        Reverse(*idx),
                    )
                })
                .map(|(_, (c, _, _))| c.key.clone())
        };

        let sessions = active
            .iter()
            .map(|(c, name, _)| MediaSessionInfo {
                app_id: c.key.app_id.clone(),
                occurrence: c.key.occurrence,
                name: name.clone(),
                playing: c.status.is_playing(),
                selected: selected.as_ref() == Some(&c.key),
            })
            .collect();

        SelectionOutcome { selected, sessions }
    }
}

struct TrackedSession {
    key: SessionKey,
    session: GlobalSystemMediaTransportControlsSession,
    playback_token: Option<i64>,
    media_token: Option<i64>,
    timeline_token: Option<i64>,
}

impl TrackedSession {
    fn detach_selected(&mut self) {
        if let Some(id) = self.media_token.take() {
            let _ = self.session.RemoveMediaPropertiesChanged(id);
        }
        if let Some(id) = self.timeline_token.take() {
            let _ = self.session.RemoveTimelinePropertiesChanged(id);
        }
    }

    fn detach_all(&mut self) {
        self.detach_selected();
        if let Some(id) = self.playback_token.take() {
            let _ = self.session.RemovePlaybackInfoChanged(id);
        }
    }

    fn attach_selected(&mut self, tx: &Sender<MediaCommand>) {
        self.detach_selected();
        let t_media = tx.clone();
        self.media_token = self
            .session
            .MediaPropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                MediaPropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = t_media.send(MediaCommand::Refresh);
                Ok(())
            }))
            .ok();
        let t_time = tx.clone();
        self.timeline_token = self
            .session
            .TimelinePropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                TimelinePropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = t_time.send(MediaCommand::Timeline);
                Ok(())
            }))
            .ok();
    }
}

/// Preserves keys for surviving sessions and allocates fresh, never-reused
/// occurrences for newly arrived sessions.
fn reconcile_tracked_entries<T, FMatch, FDrop, FCreate>(
    existing: &mut Vec<(SessionKey, T)>,
    incoming: Vec<(String, T)>,
    next_occurrence: &mut HashMap<String, usize>,
    mut same_session: FMatch,
    mut on_departed: FDrop,
    mut on_created: FCreate,
) where
    FMatch: FnMut(&T, &T) -> bool,
    FDrop: FnMut(&mut T),
    FCreate: FnMut(&mut T),
{
    let mut old = std::mem::take(existing);
    let mut matched_old = vec![false; old.len()];
    let mut survivors: Vec<Option<(SessionKey, T)>> = old.drain(..).map(Some).collect();
    let mut updated = Vec::with_capacity(incoming.len());

    for (app_id, mut new_item) in incoming {
        if let Some(idx) = survivors.iter().enumerate().find_map(|(i, slot)| {
            (!matched_old[i])
                .then_some(slot.as_ref())
                .flatten()
                .filter(|(_, old_item)| same_session(old_item, &new_item))
                .map(|_| i)
        }) {
            matched_old[idx] = true;
            updated.push(survivors[idx].take().unwrap());
        } else {
            let entry = next_occurrence.entry(app_id.clone()).or_insert(0);
            let occurrence = *entry;
            *entry += 1;
            on_created(&mut new_item);
            updated.push((SessionKey { app_id, occurrence }, new_item));
        }
    }

    for mut departed in survivors.into_iter().flatten() {
        on_departed(&mut departed.1);
    }
    *existing = updated;
}

fn reconcile_sessions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    tracked: &mut Vec<TrackedSession>,
    next_occurrence: &mut HashMap<String, usize>,
    tx: &Sender<MediaCommand>,
) {
    let mut raw_sessions = Vec::new();
    if let Ok(list) = manager.GetSessions() {
        let count = list.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(session) = list.GetAt(i) {
                raw_sessions.push(session);
            }
        }
    }
    if raw_sessions.is_empty()
        && let Ok(current) = manager.GetCurrentSession()
    {
        raw_sessions.push(current);
    }

    let mut pairs: Vec<(SessionKey, TrackedSession)> = tracked
        .drain(..)
        .map(|t| (t.key.clone(), t))
        .collect();
    let incoming: Vec<(String, TrackedSession)> = raw_sessions
        .into_iter()
        .map(|session| {
            let app_id = session.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            (
                app_id.clone(),
                TrackedSession {
                    key: SessionKey { app_id, occurrence: 0 },
                    session,
                    playback_token: None,
                    media_token: None,
                    timeline_token: None,
                },
            )
        })
        .collect();

    reconcile_tracked_entries(
        &mut pairs,
        incoming,
        next_occurrence,
        |a, b| a.session == b.session,
        |departed| departed.detach_all(),
        |created| {
            let t_pb = tx.clone();
            created.playback_token = created
                .session
                .PlaybackInfoChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    PlaybackInfoChangedEventArgs,
                >::new(move |_, _| {
                    let _ = t_pb.send(MediaCommand::ReevaluateSessions);
                    Ok(())
                }))
                .ok();
        },
    );

    *tracked = pairs
        .into_iter()
        .map(|(key, mut item)| {
            item.key = key;
            item
        })
        .collect();
}

fn snapshot_candidates(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    tracked: &[TrackedSession],
) -> Vec<SessionCandidate> {
    let win_current = manager.GetCurrentSession().ok();
    tracked
        .iter()
        .map(|t| {
            let status = PlaybackState::from_winrt(
                t.session.GetPlaybackInfo().ok().and_then(|pi| pi.PlaybackStatus().ok()),
            );
            let is_windows_current = win_current.as_ref().is_some_and(|cur| cur == &t.session);
            SessionCandidate {
                key: t.key.clone(),
                status,
                is_windows_current,
            }
        })
        .collect()
}

struct SmtcLoopState {
    rebind: bool,
    reevaluate: bool,
    refresh: bool,
    /// The player says something about the track changed, maybe only its cover.
    properties: bool,
    timeline: bool,
    has_enumerated: bool,
    init_epoch: Option<u64>,
    tracked: Vec<TrackedSession>,
    next_occurrence: HashMap<String, usize>,
    selected_key: Option<SessionKey>,
    current_sessions: Vec<MediaSessionInfo>,
    selector: SessionSelector,
    rate: f64,
}

impl SmtcLoopState {
    fn new(preferred_players: Vec<String>) -> Self {
        Self {
            rebind: false,
            reevaluate: false,
            refresh: false,
            properties: false,
            timeline: false,
            has_enumerated: false,
            init_epoch: None,
            tracked: Vec::new(),
            next_occurrence: HashMap::new(),
            selected_key: None,
            current_sessions: Vec::new(),
            selector: SessionSelector::new(preferred_players),
            rate: 0.,
        }
    }

    fn apply_selection(&mut self, outcome: SelectionOutcome, tx: &Sender<MediaCommand>) {
        if self.selected_key != outcome.selected {
            if let Some(old_key) = self.selected_key.as_ref()
                && let Some(old) = self.tracked.iter_mut().find(|t| &t.key == old_key)
            {
                old.detach_selected();
            }
            if let Some(new_key) = outcome.selected.as_ref()
                && let Some(new_sess) = self.tracked.iter_mut().find(|t| &t.key == new_key)
            {
                new_sess.attach_selected(tx);
            }
            self.selected_key = outcome.selected;
            self.rate = 0.;
        }
        if self.current_sessions != outcome.sessions {
            self.current_sessions = outcome.sessions;
        }
    }

    fn selected_tracked(&self) -> Option<&TrackedSession> {
        self.selected_key
            .as_ref()
            .and_then(|k| self.tracked.iter().find(|t| &t.key == k))
    }

    fn flush_pending(
        &mut self,
        manager: &GlobalSystemMediaTransportControlsSessionManager,
        tx: &Sender<MediaCommand>,
    ) {
        if self.rebind {
            reconcile_sessions(manager, &mut self.tracked, &mut self.next_occurrence, tx);
            if self
                .selected_key
                .as_ref()
                .is_some_and(|k| !self.tracked.iter().any(|t| &t.key == k))
            {
                self.selected_key = None;
            }
            self.has_enumerated = true;
            self.rebind = false;
            self.reevaluate = true;
        }
        if self.reevaluate && self.has_enumerated && self.init_epoch.is_some() {
            let candidates = snapshot_candidates(manager, &self.tracked);
            let outcome = self.selector.resolve_with_titles(&candidates, |key| {
                self.tracked
                    .iter()
                    .find(|t| &t.key == key)
                    .and_then(|t| t.session.TryGetMediaPropertiesAsync().ok())
                    .and_then(|op| op.get().ok())
                    .and_then(|props| props.Title().ok())
                    .map(|h| h.to_string())
            });
            self.apply_selection(outcome, tx);
            self.reevaluate = false;
            self.refresh = true;
        }
    }
}

fn smtc_thread(tx: Sender<MediaCommand>, rx: Receiver<MediaCommand>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return;
    };
    let Ok(manager) = op.get() else {
        return;
    };

    let tx_cur = tx.clone();
    let _ = manager.CurrentSessionChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        CurrentSessionChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_cur.send(MediaCommand::ReevaluateSessions);
        Ok(())
    }));

    let tx_all = tx.clone();
    let _ = manager.SessionsChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        SessionsChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_all.send(MediaCommand::RebindSessions);
        Ok(())
    }));

    let mut st = SmtcLoopState::new(MediaConfig::default().preferred_players);
    let mut last_published_pin: Option<(u64, Option<PersistedPin>)> = None;
    let mut cover = cover::Cover::default();
    // The cover changed while the player gave no track to show it with.
    let mut cover_changed = false;
    let mut sent_art: Option<SharedBitmap> = None;
    let mut wic_cache: Option<IWICImagingFactory> = None;
    let mut write_buf: Vec<u8> = Vec::with_capacity(512);

    let _ = tx.send(MediaCommand::RebindSessions);

    loop {
        let look = cover.next_look().map(|at| at.saturating_duration_since(std::time::Instant::now()));
        let idle = std::time::Duration::from_secs(5);
        let cmd = match rx.recv_timeout(look.unwrap_or(idle).min(idle)) {
            Ok(cmd) => Some(cmd),
            Err(mpsc::RecvTimeoutError::Timeout) if look.is_some_and(|wait| wait <= idle) => {
                // Looking for a cover may take a while, and the shell restarts a silent worker.
                worker::publish(Update::Alive, &mut sent_art, &mut write_buf);
                None
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                worker::publish(Update::Alive, &mut sent_art, &mut write_buf);
                continue;
            }
            Err(_) => {
                for t in &mut st.tracked {
                    t.detach_all();
                }
                return;
            }
        };
        // A track change raises several events at once. Coalesce reads while
        // preserving order for explicit user selection and transport commands.
        st.refresh = false;
        st.properties = false;
        st.timeline = false;
        st.rebind = false;
        st.reevaluate = false;

        for cmd in cmd.into_iter().chain(rx.try_iter()) {
            match cmd {
                MediaCommand::Init { epoch, preferred_players, pin } => {
                    st.init_epoch = Some(epoch);
                    st.selector.set_preferred_players(preferred_players);
                    if let Some(pin) = pin {
                        st.selector.set_pending_restore(pin);
                    }
                    st.reevaluate = true;
                }
                MediaCommand::RebindSessions => st.rebind = true,
                MediaCommand::ReevaluateSessions => st.reevaluate = true,
                MediaCommand::SetPreferredPlayers(players) => {
                    st.selector.set_preferred_players(players);
                    st.reevaluate = true;
                }
                MediaCommand::SelectSession { app_id, occurrence } => {
                    if st.rebind {
                        st.flush_pending(&manager, &tx);
                    }
                    let candidates = snapshot_candidates(&manager, &st.tracked);
                    let outcome = st.selector.select(&candidates, SessionKey { app_id, occurrence });
                    st.apply_selection(outcome, &tx);
                    st.reevaluate = false;
                    st.refresh = true;
                }
                MediaCommand::CycleSession(delta) => {
                    if st.rebind {
                        st.flush_pending(&manager, &tx);
                    }
                    let candidates = snapshot_candidates(&manager, &st.tracked);
                    let outcome = st.selector.cycle(&candidates, delta);
                    st.apply_selection(outcome, &tx);
                    st.reevaluate = false;
                    st.refresh = true;
                }
                MediaCommand::PlayPause | MediaCommand::Next | MediaCommand::Prev => {
                    st.flush_pending(&manager, &tx);
                    if let Some(t) = st.selected_tracked() {
                        let res = match cmd {
                            MediaCommand::PlayPause => t.session.TryTogglePlayPauseAsync(),
                            MediaCommand::Next => t.session.TrySkipNextAsync(),
                            MediaCommand::Prev => t.session.TrySkipPreviousAsync(),
                            _ => unreachable!(),
                        };
                        if let Ok(op) = res {
                            let _ = op.get();
                        }
                    }
                }
                MediaCommand::Seek(fraction) => {
                    st.flush_pending(&manager, &tx);
                    // The player announces the new position itself. Reading it
                    // back now could return the old one and jump the bar back,
                    // unless the player rejects the seek or no session exists.
                    if st.selected_tracked().and_then(|t| seek(&t.session, fraction)).is_none() {
                        st.timeline = true;
                    }
                }
                MediaCommand::Timeline => st.timeline = true,
                MediaCommand::Refresh => (st.refresh, st.properties) = (true, true),
            }
        }

        st.flush_pending(&manager, &tx);

        let selected_idx = st
            .selected_key
            .as_ref()
            .and_then(|k| st.tracked.iter().position(|t| &t.key == k));

        let look_again = cover.next_look().is_some_and(|at| std::time::Instant::now() >= at);
        if (st.refresh || look_again) && let Some(epoch) = st.init_epoch {
            // Looking for a late cover is no news by itself.
            let mut news = st.refresh || st.timeline;
            // Whether the title is known, which a saved choice of player includes.
            let mut read = st.refresh;
            let state = if let Some(idx) = selected_idx {
                let t = &st.tracked[idx];
                let s = &t.session;
                let app_id = t.key.app_id.clone();
                let occurrence = t.key.occurrence;
                let playback = s.GetPlaybackInfo();
                let can_seek = playback
                    .as_ref()
                    .ok()
                    .and_then(|pi| pi.Controls().ok())
                    .and_then(|controls| controls.IsPlaybackPositionEnabled().ok())
                    .unwrap_or(false);
                let playing = playback
                    .as_ref()
                    .ok()
                    .and_then(|pi| pi.PlaybackStatus().ok())
                    .map(|ps| ps == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                    .unwrap_or(false);
                let rate = if playing {
                    playback.and_then(|pi| pi.PlaybackRate()).and_then(|v| v.Value()).unwrap_or(1.)
                } else {
                    0.
                };
                st.rate = rate;
                let s = &st.tracked[idx].session;
                if let Ok(prop_op) = s.TryGetMediaPropertiesAsync()
                    && let Ok(props) = prop_op.get()
                {
                    let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
                    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
                    let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
                    let key = format!("{app_id}#{occurrence}|{title}|{artist}|{album}");
                    read = true;
                    let changed = cover.set_track(&key, std::time::Instant::now());
                    let mut state = MediaState {
                        active: !title.is_empty() || !artist.is_empty(),
                        playing,
                        title,
                        artist,
                        album,
                        app_id,
                        timeline: read_timeline(s, rate),
                        can_seek,
                        sessions: st.current_sessions.clone(),
                        art_bgra: cover.art(),
                    };
                    if changed {
                        // The title need not wait for a cover that is slow to load.
                        worker::publish(Update::Media(state.clone()), &mut sent_art, &mut write_buf);
                        news = false;
                    }
                    if changed || st.properties || look_again {
                        let picture = props.Thumbnail().ok().and_then(|thumb| read_thumbnail(&thumb));
                        news |= std::mem::take(&mut cover_changed);
                        news |= cover.offer(picture.as_deref(), std::time::Instant::now(), |bytes| {
                            decode_image_with_wic(&mut wic_cache, bytes, (256, 256), false).map(SharedBitmap::new)
                        });
                        state.art_bgra = cover.art();
                    }
                    state
                } else {
                    // Counts as a look, or a player that stopped answering would be asked nonstop.
                    cover_changed |= cover.offer(None, std::time::Instant::now(), |_| None);
                    if st.refresh {
                        // This blanks the track, so the next look that works has to send it again.
                        cover_changed = true;
                    } else {
                        // Only the cover was wanted: the shell keeps the track it shows.
                        news = false;
                        if st.timeline {
                            worker::publish(Update::Timeline(read_timeline(s, rate)), &mut sent_art, &mut write_buf);
                        }
                    }
                    MediaState {
                        sessions: st.current_sessions.clone(),
                        ..Default::default()
                    }
                }
            } else {
                cover.clear();
                (news, read) = (true, true);
                MediaState::default()
            };
            let effective_pin = st.selector.pinned_key().map(|k| PersistedPin {
                app_id: k.app_id.clone(),
                title: state.title.clone(),
            });
            let tagged_pin = (epoch, effective_pin.clone());
            if read && last_published_pin.as_ref() != Some(&tagged_pin) {
                last_published_pin = Some(tagged_pin);
                worker::publish(Update::Pin { epoch, pin: effective_pin }, &mut sent_art, &mut write_buf);
            }
            if news {
                worker::publish(Update::Media(state), &mut sent_art, &mut write_buf);
            }
        } else if st.timeline && st.init_epoch.is_some() {
            let timeline = selected_idx.and_then(|idx| read_timeline(&st.tracked[idx].session, st.rate));
            worker::publish(Update::Timeline(timeline), &mut sent_art, &mut write_buf);
        }
    }
}

fn seek(session: &GlobalSystemMediaTransportControlsSession, fraction: f32) -> Option<()> {
    let timeline = session.GetTimelineProperties().ok()?;
    let start = timeline.StartTime().ok()?.Duration;
    let length = timeline.EndTime().ok()?.Duration.checked_sub(start)?;
    if length <= 0 {
        return None;
    }
    let target = start.saturating_add((length as f64 * f64::from(fraction.clamp(0., 1.))) as i64);
    let accepted = session.TryChangePlaybackPositionAsync(target).ok()?.get().ok()?;
    accepted.then_some(())
}

fn read_timeline(session: &GlobalSystemMediaTransportControlsSession, rate: f64) -> Option<MediaTimeline> {
    let timeline = session.GetTimelineProperties().ok()?;
    let start = timeline.StartTime().ok()?.Duration;
    let ticks = timeline.EndTime().ok()?.Duration.checked_sub(start)?;
    if ticks <= 0 {
        return None;
    }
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

pub(crate) fn read_winrt_stream_bytes(
    stream: &IRandomAccessStreamWithContentType,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let size = stream.Size().ok()?;
    if size == 0 || size > max_bytes {
        return None;
    }
    let total = size as usize;
    let reader = DataReader::CreateDataReader(stream).ok()?;
    let mut bytes = Vec::with_capacity(total);
    while bytes.len() < total {
        let remaining = (total - bytes.len()) as u32;
        let loaded = reader.LoadAsync(remaining).ok()?.get().ok()? as usize;
        if loaded == 0 {
            break;
        }
        let start = bytes.len();
        bytes.resize(start + loaded, 0);
        reader.ReadBytes(&mut bytes[start..]).ok()?;
    }
    (!bytes.is_empty()).then_some(bytes)
}

pub(crate) fn fit_logo_size(w: u32, h: u32, max_px: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 || max_px == 0 {
        return None;
    }
    if w <= max_px && h <= max_px {
        return Some((w, h));
    }
    if w >= h {
        let scaled_h =
            ((u64::from(h) * u64::from(max_px) + u64::from(w) / 2) / u64::from(w)).max(1) as u32;
        Some((max_px, scaled_h))
    } else {
        let scaled_w =
            ((u64::from(w) * u64::from(max_px) + u64::from(h) / 2) / u64::from(h)).max(1) as u32;
        Some((scaled_w, max_px))
    }
}

fn read_thumbnail(thumb: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<Vec<u8>> {
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    read_winrt_stream_bytes(&stream, 16 * 1024 * 1024)
}

/// Decode embedded profile images and media thumbnails at the same texture size.
pub(crate) fn decode_square(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    decode_texture(bytes, 256, 256)
}

pub(crate) fn decode_texture(bytes: &[u8], width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    decode_image_with_wic(&mut None, bytes, (width, height), false)
}

/// Decodes image bytes to premultiplied 32bpp BGRA using a cached `IWICImagingFactory`.
/// When `preserve_aspect` is true, fits inside `target.0.max(target.1)` without upscaling.
pub(crate) fn decode_image_with_wic(
    wic_cache: &mut Option<IWICImagingFactory>,
    bytes: &[u8],
    target: (u32, u32),
    preserve_aspect: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    unsafe {
        if wic_cache.is_none() {
            *wic_cache =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
        }
        let wic = wic_cache.as_ref()?;
        let mem = SHCreateMemStream(Some(bytes))?;
        let dec = wic
            .CreateDecoderFromStream(&mem, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut orig_w, mut orig_h) = (0u32, 0u32);
        frame.GetSize(&mut orig_w, &mut orig_h).ok()?;
        let (dst_w, dst_h) = if preserve_aspect {
            fit_logo_size(orig_w, orig_h, target.0.max(target.1))?
        } else {
            target
        };

        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let stride = dst_w.checked_mul(4)?;
        let mut bgra = vec![0u8; stride.checked_mul(dst_h)? as usize];
        if dst_w != orig_w || dst_h != orig_h {
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&conv, dst_w, dst_h, WICBitmapInterpolationModeFant)
                .ok()?;
            scaler.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        } else {
            conv.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        }
        Some((dst_w, dst_h, bgra))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(app_id: &str, playing: bool, is_windows_current: bool) -> SessionCandidate {
        SessionCandidate {
            key: SessionKey { app_id: app_id.into(), occurrence: 0 },
            status: if playing { PlaybackState::Playing } else { PlaybackState::Paused },
            is_windows_current,
        }
    }

    #[test]
    fn spotify_wins_when_both_spotify_and_chrome_are_playing() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let candidates = vec![
            candidate("Chrome", true, true),
            candidate("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", true, false),
        ];
        let out = selector.resolve(&candidates);
        assert_eq!(
            out.selected.as_ref().map(|k| k.app_id.as_str()),
            Some("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify")
        );
        // Display order stays stable with Spotify first, Chrome second.
        let names: Vec<_> = out.sessions.iter().map(|s| (s.name.as_str(), s.selected)).collect();
        assert_eq!(names, [("Spotify", true), ("Chrome", false)]);
    }

    #[test]
    fn playing_session_beats_paused_preferred_player_until_preferred_plays() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let paused_spotify = vec![
            candidate("Chrome", true, true),
            candidate("Spotify.exe", false, false),
        ];
        let out = selector.resolve(&paused_spotify);
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("Chrome"));

        // As soon as Spotify starts playing too, Spotify immediately takes priority.
        let both_playing = vec![
            candidate("Chrome", true, true),
            candidate("Spotify.exe", true, false),
        ];
        let out = selector.resolve(&both_playing);
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("Spotify.exe"));

        // When both are paused, Spotify still wins over Chrome.
        let both_paused = vec![
            candidate("Chrome", false, true),
            candidate("Spotify.exe", false, false),
        ];
        let out = selector.resolve(&both_paused);
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("Spotify.exe"));
    }

    #[test]
    fn manual_switch_pins_until_closed_or_single_session() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let both_playing = vec![
            candidate("Chrome", true, true),
            candidate("Spotify.exe", true, false),
        ];
        assert_eq!(
            selector.resolve(&both_playing).selected.unwrap().app_id,
            "Spotify.exe"
        );

        // User explicitly switches to Chrome.
        let out = selector.select(
            &both_playing,
            SessionKey { app_id: "Chrome".into(), occurrence: 0 },
        );
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("Chrome"));
        // Stays pinned to Chrome on subsequent updates even though Spotify is playing.
        assert_eq!(
            selector.resolve(&both_playing).selected.unwrap().app_id,
            "Chrome"
        );

        // Cycling moves back to Spotify, then Chrome again.
        assert_eq!(selector.cycle(&both_playing, 1).selected.unwrap().app_id, "Spotify.exe");
        assert_eq!(selector.cycle(&both_playing, -1).selected.unwrap().app_id, "Chrome");

        // When Spotify closes, only Chrome remains -> pin clears.
        let only_chrome = vec![candidate("Chrome", true, true)];
        assert_eq!(selector.resolve(&only_chrome).selected.unwrap().app_id, "Chrome");

        // When Spotify later reopens and plays, it automatically takes priority again.
        assert_eq!(
            selector.resolve(&both_playing).selected.unwrap().app_id,
            "Spotify.exe"
        );
    }

    #[test]
    fn non_preferred_players_follow_windows_current_and_ignore_closed() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let candidates = vec![
            candidate("firefox.exe", true, false),
            candidate("Chrome", true, true),
            SessionCandidate {
                key: SessionKey { app_id: "Spotify.exe".into(), occurrence: 0 },
                status: PlaybackState::Closed,
                is_windows_current: false,
            },
        ];
        let out = selector.resolve(&candidates);
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("Chrome"));
        assert_eq!(out.sessions.len(), 2);

        // Updating preferred_players dynamically switches priority.
        selector.set_preferred_players(vec!["firefox".into()]);
        let out = selector.resolve(&candidates);
        assert_eq!(out.selected.as_ref().map(|k| k.app_id.as_str()), Some("firefox.exe"));
    }

    #[test]
    fn duplicate_app_ids_have_distinct_occurrences() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let candidates = vec![
            SessionCandidate { key: SessionKey { app_id: "Chrome".into(), occurrence: 0 }, status: PlaybackState::Playing, is_windows_current: true },
            SessionCandidate { key: SessionKey { app_id: "Chrome".into(), occurrence: 1 }, status: PlaybackState::Playing, is_windows_current: false },
        ];
        assert_eq!(selector.resolve(&candidates).selected.unwrap().occurrence, 0);
        assert_eq!(selector.cycle(&candidates, 1).selected.unwrap().occurrence, 1);
    }

    #[test]
    fn track_change_in_spotify_does_not_flicker_to_chrome() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        let candidates = vec![
            candidate("Chrome", true, true),
            SessionCandidate { key: SessionKey { app_id: "Spotify.exe".into(), occurrence: 0 }, status: PlaybackState::Changing, is_windows_current: false },
        ];
        assert_eq!(selector.resolve(&candidates).selected.as_ref().map(|k| k.app_id.as_str()), Some("Spotify.exe"));
    }

    #[test]
    fn reconciling_sessions_preserves_surviving_keys_and_never_reuses_departed_occurrences() {
        let (mut tracked, mut next_occ, mut dropped, mut created) = (Vec::<(SessionKey, u32)>::new(), HashMap::new(), Vec::new(), Vec::new());
        let key = |app: &str, occurrence| SessionKey { app_id: app.into(), occurrence };
        let to_cands = |items: &[(SessionKey, u32)]| -> Vec<SessionCandidate> {
            items.iter().map(|(k, _)| SessionCandidate { key: k.clone(), status: PlaybackState::Playing, is_windows_current: false }).collect()
        };

        // Chrome A (id=10), Chrome B (id=20), Spotify (id=30).
        reconcile_tracked_entries(&mut tracked, vec![("Chrome".into(), 10), ("Chrome".into(), 20), ("Spotify.exe".into(), 30)], &mut next_occ, |a, b| a == b, |d| dropped.push(*d), |c| created.push(*c));
        assert_eq!((&tracked[0].0, &tracked[1].0, created.as_slice()), (&key("Chrome", 0), &key("Chrome", 1), [10, 20, 30].as_slice()));

        // Pin Chrome B (occurrence 1), then Chrome A closes.
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        assert_eq!(selector.select(&to_cands(&tracked), key("Chrome", 1)).selected, Some(key("Chrome", 1)));
        reconcile_tracked_entries(&mut tracked, vec![("Chrome".into(), 20), ("Spotify.exe".into(), 30)], &mut next_occ, |a, b| a == b, |d| dropped.push(*d), |c| created.push(*c));
        assert_eq!((dropped.as_slice(), &tracked[0].0), ([10].as_slice(), &key("Chrome", 1)));
        assert_eq!(selector.resolve(&to_cands(&tracked)).selected, Some(key("Chrome", 1)));

        // If Chrome A (occurrence 0) was pinned instead and closes, surviving Chrome B does not inherit it.
        let mut selector_a = SessionSelector::new(vec!["spotify".into()]);
        selector_a.select(&[
            SessionCandidate { key: key("Chrome", 0), status: PlaybackState::Playing, is_windows_current: false },
            SessionCandidate { key: key("Chrome", 1), status: PlaybackState::Playing, is_windows_current: false },
            candidate("Spotify.exe", true, false),
        ], key("Chrome", 0));
        assert_eq!(selector_a.resolve(&to_cands(&tracked)).selected.as_ref().map(|k| k.app_id.as_str()), Some("Spotify.exe"));

        // A new Chrome session gets occurrence 2 (never reuses 0 or 1).
        reconcile_tracked_entries(&mut tracked, vec![("Chrome".into(), 20), ("Chrome".into(), 40), ("Spotify.exe".into(), 30)], &mut next_occ, |a, b| a == b, |d| dropped.push(*d), |c| created.push(*c));
        assert_eq!(tracked[1].0, key("Chrome", 2));
    }

    #[test]
    fn persisted_pin_restores_safely_after_restart() {
        let mut selector = SessionSelector::new(vec!["spotify".into()]);
        selector.set_pending_restore(PersistedPin { app_id: "Chrome".into(), title: "Podcast".into() });
        let both = vec![candidate("Chrome", true, true), candidate("Spotify.exe", true, false)];
        assert_eq!(selector.resolve_with_titles(&both, |_| Some("Podcast".into())).selected.as_ref().map(|k| k.app_id.as_str()), Some("Chrome"));
        assert_eq!(selector.pinned_key().map(|k| k.app_id.as_str()), Some("Chrome"));

        let dups = vec![
            SessionCandidate { key: SessionKey { app_id: "Chrome".into(), occurrence: 0 }, status: PlaybackState::Playing, is_windows_current: true },
            SessionCandidate { key: SessionKey { app_id: "Chrome".into(), occurrence: 1 }, status: PlaybackState::Playing, is_windows_current: false },
            candidate("Spotify.exe", true, false),
        ];
        // Duplicate app_ids disambiguate by title; ambiguous duplicates fall back to priority.
        let mut dup_selector = SessionSelector::new(vec!["spotify".into()]);
        dup_selector.set_pending_restore(PersistedPin { app_id: "Chrome".into(), title: "Video B".into() });
        assert_eq!(
            dup_selector.resolve_with_titles(&dups, |k| Some(if k.occurrence == 1 { "Video B" } else { "Video A" }.into())).selected,
            Some(SessionKey { app_id: "Chrome".into(), occurrence: 1 })
        );
        let mut ambiguous = SessionSelector::new(vec!["spotify".into()]);
        ambiguous.set_pending_restore(PersistedPin { app_id: "Chrome".into(), title: "Same Title".into() });
        assert_eq!(ambiguous.resolve_with_titles(&dups, |_| Some("Same Title".into())).selected.as_ref().map(|k| k.app_id.as_str()), Some("Spotify.exe"));
    }
}
