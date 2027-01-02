//! Background LRCLIB lyrics service over native WinHTTP.
//! Zero CPU when idle; latest request wins; bounded in-memory LRU cache.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use caelestia_core::lyrics::{Lyrics, parse_best_match};
pub use caelestia_core::lyrics::TrackKey;

const LRCLIB_HOST: &str = "lrclib.net";
const CACHE_CAPACITY: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    title: String,
    artist: String,
    album: String,
    duration_secs: Option<u32>,
}

impl CacheKey {
    fn from_request(req: &LyricsRequest) -> Self {
        Self {
            title: req.key.title.trim().to_string(),
            artist: req.key.artist.trim().to_string(),
            album: req.album.trim().to_string(),
            duration_secs: normalize_duration_secs(req.duration),
        }
    }
}

pub fn normalize_duration_secs(duration: f64) -> Option<u32> {
    (duration.is_finite() && duration > 0.0)
        .then(|| duration.round().min(u32::MAX as f64) as u32)
}

struct LyricsRequest {
    seq: u64,
    key: TrackKey,
    album: String,
    duration: f64,
}

#[derive(Clone)]
pub struct LyricsController {
    tx: mpsc::Sender<LyricsRequest>,
    latest_seq: Arc<AtomicU64>,
    enabled: Arc<AtomicBool>,
}

impl LyricsController {
    /// Enables or disables lyrics lookups. Disabling cancels queued and in-flight
    /// follow-up requests so no further network calls start after opt-out.
    pub fn set_enabled(&self, enabled: bool) {
        let was_enabled = self.enabled.swap(enabled, Ordering::AcqRel);
        if was_enabled && !enabled {
            self.latest_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Latest request wins (skip stale queued ones). Cache results in memory,
    /// including "nothing found" (small bounded cache). Never writes to disk.
    pub fn request(&self, key: TrackKey, album: String, duration: f64) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let seq = self.latest_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(LyricsRequest {
            seq,
            key,
            album,
            duration,
        });
    }
}

/// `deliver` runs on the worker thread with `(key, lyrics, failed)` for a requested track.
pub fn spawn_lyrics_service(
    enabled: bool,
    deliver: impl Fn(TrackKey, Option<Lyrics>, bool) + Send + 'static,
) -> LyricsController {
    spawn_lyrics_worker(
        CACHE_CAPACITY,
        enabled,
        |path| super::system::winhttp_get(LRCLIB_HOST, path, true),
        deliver,
    )
}

fn spawn_lyrics_worker<F, D>(
    cache_capacity: usize,
    enabled: bool,
    fetcher: F,
    deliver: D,
) -> LyricsController
where
    F: Fn(&str) -> Option<String> + Send + 'static,
    D: Fn(TrackKey, Option<Lyrics>, bool) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<LyricsRequest>();
    let latest_seq = Arc::new(AtomicU64::new(0));
    let enabled_flag = Arc::new(AtomicBool::new(enabled));
    let worker_seq = latest_seq.clone();
    let worker_enabled = enabled_flag.clone();

    let _ = thread::Builder::new().name("lrclib-lyrics".into()).spawn(move || {
        let mut cache = LruCache::new(cache_capacity);
        while let Ok(mut req) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                if newer.seq > req.seq {
                    req = newer;
                }
            }
            let is_current = || {
                req.seq == worker_seq.load(Ordering::Acquire)
                    && worker_enabled.load(Ordering::Acquire)
            };
            if !is_current() {
                continue;
            }
            if req.key.title.trim().is_empty() {
                deliver(req.key, None, false);
                continue;
            }
            let cache_key = CacheKey::from_request(&req);
            if let Some(cached) = cache.get(&cache_key) {
                if is_current() {
                    deliver(req.key, cached, false);
                }
                continue;
            }

            match fetch_with_retry(&req, &fetcher, is_current) {
                FetchOutcome::Resolved(lyrics) => {
                    cache.insert(cache_key, lyrics.clone());
                    if is_current() {
                        deliver(req.key, lyrics, false);
                    }
                }
                FetchOutcome::Failed => {
                    if is_current() {
                        deliver(req.key, None, true);
                    }
                }
                FetchOutcome::Superseded => {}
            }
        }
    });

    LyricsController { tx, latest_seq, enabled: enabled_flag }
}

enum FetchOutcome {
    Resolved(Option<Lyrics>),
    Failed,
    Superseded,
}

fn fetch_with_retry(
    req: &LyricsRequest,
    fetcher: &impl Fn(&str) -> Option<String>,
    is_current: impl Fn() -> bool,
) -> FetchOutcome {
    if !is_current() {
        return FetchOutcome::Superseded;
    }
    let title = req.key.title.trim();
    let artist = req.key.artist.trim();
    let album = req.album.trim();

    let first_path = build_search_path(title, artist, album);
    let Some(body) = fetcher(&first_path) else {
        return FetchOutcome::Failed;
    };
    let first_valid = match parse_best_match(&body, req.duration) {
        Ok(Some(lyrics)) => return FetchOutcome::Resolved(Some(lyrics)),
        Ok(None) => true,
        Err(_) => false,
    };

    if !is_current() {
        return FetchOutcome::Superseded;
    }

    let (clean_title, clean_artist) = cleanup_metadata(title, artist);
    let mut retry_path = build_search_path(&clean_title, &clean_artist, "");
    if retry_path == first_path && !clean_artist.is_empty() {
        retry_path = build_query_path(&clean_title, &clean_artist);
    }
    if retry_path == first_path {
        return if first_valid {
            FetchOutcome::Resolved(None)
        } else {
            FetchOutcome::Failed
        };
    }

    if !is_current() {
        return FetchOutcome::Superseded;
    }
    let Some(retry_body) = fetcher(&retry_path) else {
        return FetchOutcome::Failed;
    };
    match parse_best_match(&retry_body, req.duration) {
        Ok(Some(lyrics)) => FetchOutcome::Resolved(Some(lyrics)),
        Ok(None) if first_valid => FetchOutcome::Resolved(None),
        Ok(None) | Err(_) => FetchOutcome::Failed,
    }
}

struct LruCache {
    entries: VecDeque<(CacheKey, Option<Lyrics>)>,
    capacity: usize,
}

impl LruCache {
    fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(capacity),
            capacity: capacity.max(1),
        }
    }

    fn get(&mut self, key: &CacheKey) -> Option<Option<Lyrics>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(pos)?;
        let val = entry.1.clone();
        self.entries.push_back(entry);
        Some(val)
    }

    fn insert(&mut self, key: CacheKey, value: Option<Lyrics>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }
}

pub(super) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn build_search_path(title: &str, artist: &str, album: &str) -> String {
    let mut path = format!("/api/search?track_name={}", percent_encode(title));
    if !artist.is_empty() {
        path.push_str("&artist_name=");
        path.push_str(&percent_encode(artist));
    }
    if !album.is_empty() {
        path.push_str("&album_name=");
        path.push_str(&percent_encode(album));
    }
    path
}

fn build_query_path(title: &str, artist: &str) -> String {
    let combined = format!("{title} {artist}");
    format!("/api/search?q={}", percent_encode(&combined))
}

fn cleanup_metadata(raw_title: &str, raw_artist: &str) -> (String, String) {
    let orig_title = collapse_spaces(raw_title);
    let orig_artist = collapse_spaces(raw_artist);

    let mut artist = clean_artist(&orig_artist);
    let mut title = strip_pipe_noise(&orig_title);
    title = strip_noise_brackets(&title);
    title = strip_trailing_noise_phrases(&title);
    title = strip_trailing_feat(&title);
    title = strip_trailing_version_dash(&title, &artist);

    if let Some((left, right)) = split_artist_title(&title) {
        let cleaned_left = clean_artist(left);
        let cleaned_right = collapse_spaces(&strip_noise_brackets(right));
        if !cleaned_left.is_empty() && !cleaned_right.is_empty() {
            artist = cleaned_left;
            title = cleaned_right;
        }
    }

    title = collapse_spaces(&title);
    artist = collapse_spaces(&artist);

    if title.is_empty() {
        title = orig_title;
    }
    if artist.is_empty() {
        artist = orig_artist;
    }
    (title, artist)
}

fn clean_artist(raw: &str) -> String {
    let mut s = collapse_spaces(raw);
    for suffix in [
        " - topic",
        " – topic",
        " — topic",
        " official channel",
        " (official)",
        " official",
        " vevo",
    ] {
        if let Some(stripped) = strip_ascii_suffix_ignore_case(&s, suffix) {
            s = stripped.trim().to_string();
        }
    }
    s = strip_trailing_feat(&s);
    if let Some((first, _)) = s.split_once(", ")
        && !first.trim().is_empty()
    {
        s = first.trim().to_string();
    }
    collapse_spaces(&s)
}

fn strip_ascii_suffix_ignore_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() < suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if !s.is_char_boundary(split) {
        return None;
    }
    s[split..].eq_ignore_ascii_case(suffix).then_some(&s[..split])
}

fn strip_pipe_noise(s: &str) -> String {
    if let Some((left, right)) = s.rsplit_once(" | ")
        && !left.trim().is_empty()
        && is_bracket_noise(right)
    {
        return left.trim().to_string();
    }
    s.to_string()
}

fn strip_noise_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut iter = s.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        let close_ch = match ch {
            '(' => ')',
            '[' => ']',
            '（' => '）',
            '【' => '】',
            '［' => '］',
            _ => {
                out.push(ch);
                continue;
            }
        };
        let inner_start = start + ch.len_utf8();
        let mut depth = 1usize;
        let mut end = None;
        let mut scan = iter.clone();
        while let Some((idx, c)) = scan.next() {
            if c == ch {
                depth += 1;
            } else if c == close_ch {
                depth -= 1;
                if depth == 0 {
                    end = Some((idx, scan));
                    break;
                }
            }
        }
        if let Some((close_idx, next_iter)) = end {
            let inner = &s[inner_start..close_idx];
            if is_bracket_noise(inner) {
                iter = next_iter;
                continue;
            }
        }
        out.push(ch);
    }
    collapse_spaces(&out)
}

fn strip_trailing_noise_phrases(s: &str) -> String {
    let mut cur = s.trim().to_string();
    loop {
        let mut changed = false;
        for phrase in [
            " official music video",
            " official lyric video",
            " official video",
            " official audio",
            " official visualizer",
            " official visualiser",
            " official mv",
            " official m/v",
            " music video",
            " lyric video",
        ] {
            if let Some(stripped) = strip_ascii_suffix_ignore_case(&cur, phrase) {
                cur = stripped.trim().to_string();
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    cur
}

fn strip_trailing_feat(s: &str) -> String {
    let bytes = s.as_bytes();
    for needle in [" feat. ", " ft. ", " feat ", " ft ", " featuring "] {
        let nlen = needle.len();
        if bytes.len() <= nlen {
            continue;
        }
        for i in 1..=(bytes.len() - nlen) {
            if s.is_char_boundary(i)
                && s.is_char_boundary(i + nlen)
                && s[i..i + nlen].eq_ignore_ascii_case(needle)
            {
                return s[..i].trim().to_string();
            }
        }
    }
    s.to_string()
}

fn strip_trailing_version_dash(s: &str, artist: &str) -> String {
    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = s.rsplit_once(sep) {
            let left = left.trim();
            if left.is_empty() {
                continue;
            }
            // If `left` is the artist prefix (e.g. "Artist - Live Forever"), do not treat `right` as a version suffix.
            if !artist.is_empty() && clean_artist(left).eq_ignore_ascii_case(artist) {
                continue;
            }
            if is_version_dash_suffix(right) {
                return left.to_string();
            }
        }
    }
    s.to_string()
}

fn split_artist_title(s: &str) -> Option<(&str, &str)> {
    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = s.split_once(sep) {
            let left = left.trim();
            let right = right.trim();
            if !left.is_empty() && !right.is_empty() {
                return Some((left, right));
            }
        }
    }
    None
}

const SHARED_EXACT_NOISE: &[&str] = &[
    "clean", "explicit", "live", "acoustic", "demo", "mono", "stereo",
];

const SHARED_SUBSTR_NOISE: &[&str] = &[
    "m/v",
    "radio edit",
    "single version",
    "album version",
    "bonus track",
    "live at ",
    "live from ",
    "live in ",
];

const BRACKET_ONLY_SUBSTR_NOISE: &[&str] = &["full ver", "tv size", "clean version", "color coded"];

const DASH_ONLY_EXACT_NOISE: &[&str] = &[
    "remix", "remaster", "remastered", "instrumental", "karaoke", "mv", "m/v",
];

const DASH_ONLY_SUBSTR_NOISE: &[&str] = &[
    "remaster",
    "official",
    "music video",
    "lyric video",
    "extended mix",
    "acoustic version",
    "deluxe",
    "feat.",
    "ft.",
    "featuring",
    "remix",
    "instrumental",
    "karaoke",
];

const BRACKET_TOKENS: &[&str] = &[
    "official", "video", "audio", "lyric", "lyrics", "mv", "pv", "hd", "4k", "hq",
    "visualizer", "visualiser", "remaster", "remastered", "feat", "ft", "featuring",
    "prod", "explicit", "acoustic", "remix", "ver", "deluxe", "topic", "karaoke", "instrumental",
];

fn is_bracket_noise(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    if SHARED_EXACT_NOISE.contains(&lower.as_str())
        || SHARED_SUBSTR_NOISE.iter().any(|p| lower.contains(p))
        || BRACKET_ONLY_SUBSTR_NOISE.iter().any(|p| lower.contains(p))
    {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| BRACKET_TOKENS.contains(&tok))
}

fn is_version_dash_suffix(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    SHARED_EXACT_NOISE.contains(&lower.as_str())
        || DASH_ONLY_EXACT_NOISE.contains(&lower.as_str())
        || SHARED_SUBSTR_NOISE.iter().any(|p| lower.contains(p))
        || DASH_ONLY_SUBSTR_NOISE.iter().any(|p| lower.contains(p))
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, Mutex};
    use std::time::Duration;

    #[test]
    fn percent_encodes_ascii_reserved_and_utf8() {
        assert_eq!(percent_encode("Hello World!"), "Hello%20World%21");
        assert_eq!(percent_encode("A&B=C+D%E"), "A%26B%3DC%2BD%25E");
        assert_eq!(percent_encode("a-z_0.9~"), "a-z_0.9~");
        // Japanese and Thai UTF-8 multi-byte sequences.
        assert_eq!(percent_encode("あ"), "%E3%81%82");
        assert_eq!(percent_encode("ก"), "%E0%B8%81");
    }

    #[test]
    fn metadata_cleanup_handles_video_tags_topic_and_artist_title() {
        assert_eq!(
            cleanup_metadata("Example Artist - Song Name (Official Video)", "Example Artist - Topic"),
            ("Song Name".into(), "Example Artist".into())
        );
        assert_eq!(
            cleanup_metadata("Track One [MV] (feat. Guest)", "Main Artist, Guest"),
            ("Track One".into(), "Main Artist".into())
        );
        assert_eq!(
            cleanup_metadata("Classic Song - Remastered 2011", "Classic Band"),
            ("Classic Song".into(), "Classic Band".into())
        );
        assert_eq!(
            cleanup_metadata("สายฝน 【Official MV】", "ศิลปิน - Topic"),
            ("สายฝน".into(), "ศิลปิน".into())
        );
        assert_eq!(
            cleanup_metadata("(Don't Fear) The Reaper", "Band"),
            ("(Don't Fear) The Reaper".into(), "Band".into())
        );
        assert_eq!(
            cleanup_metadata("Artist X - Song Y | Official Audio", "Some Channel"),
            ("Song Y".into(), "Artist X".into())
        );
        assert_eq!(
            cleanup_metadata("Oasis - Live Forever", ""),
            ("Live Forever".into(), "Oasis".into())
        );
    }

    #[test]
    fn worker_skips_stale_requests_and_caches_hits_and_misses() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let gate = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel();

        let calls_f = calls.clone();
        let gate_f = gate.clone();
        let ctl = spawn_lyrics_worker(
            2,
            true,
            move |path| {
                calls_f.lock().unwrap().push(path.to_string());
                if path.contains("Slow") {
                    gate_f.wait();
                    gate_f.wait();
                    return Some(r#"[{"duration":100,"syncedLyrics":"[00:01.00]Slow"}]"#.into());
                }
                if path.contains("Missing") {
                    return Some("[]".into());
                }
                Some(r#"[{"duration":120,"syncedLyrics":"[00:02.00]Fast"}]"#.into())
            },
            move |key, lyrics, failed| {
                let _ = done_tx.send((key, lyrics, failed));
            },
        );

        // Start Slow, wait until worker is inside the HTTP call, then queue Skipped and Latest.
        ctl.request(TrackKey { title: "Slow".into(), artist: "A".into() }, String::new(), 100.0);
        gate.wait();
        ctl.request(TrackKey { title: "Skipped".into(), artist: "B".into() }, String::new(), 100.0);
        ctl.request(TrackKey { title: "Latest".into(), artist: "C".into() }, String::new(), 120.0);
        gate.wait();

        let (key, lyrics, failed) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(key.title, "Latest");
        assert!(lyrics.is_some());
        assert!(!failed);
        assert!(done_rx.try_recv().is_err());

        // Skipped must never have been fetched.
        {
            let log = calls.lock().unwrap();
            assert!(!log.iter().any(|p| p.contains("Skipped")), "log: {log:?}");
        }

        // Requesting Latest again hits the cache without a new HTTP call.
        let before = calls.lock().unwrap().len();
        ctl.request(TrackKey { title: "Latest".into(), artist: "C".into() }, String::new(), 120.0);
        let (key2, lyrics2, failed2) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(key2.title, "Latest");
        assert!(lyrics2.is_some());
        assert!(!failed2);
        assert_eq!(calls.lock().unwrap().len(), before);

        // "Nothing found" is cached too (with a single retry at most).
        ctl.request(TrackKey { title: "Missing".into(), artist: "".into() }, String::new(), 100.0);
        let (key3, lyrics3, failed3) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(key3.title, "Missing");
        assert!(lyrics3.is_none());
        assert!(!failed3);
        let after_miss = calls.lock().unwrap().len();
        ctl.request(TrackKey { title: "Missing".into(), artist: "".into() }, String::new(), 100.0);
        let (_, lyrics4, failed4) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(lyrics4.is_none());
        assert!(!failed4);
        assert_eq!(calls.lock().unwrap().len(), after_miss);
    }

    #[test]
    fn worker_retries_once_with_cleaned_metadata() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let (done_tx, done_rx) = mpsc::channel();
        let calls_f = calls.clone();

        let ctl = spawn_lyrics_worker(
            8,
            true,
            move |path| {
                calls_f.lock().unwrap().push(path.to_string());
                if path == "/api/search?track_name=Clean%20Title&artist_name=Real%20Artist" {
                    Some(r#"[{"duration":180,"syncedLyrics":"[00:05.00]Found on retry"}]"#.into())
                } else {
                    Some("[]".into())
                }
            },
            move |key, lyrics, failed| {
                let _ = done_tx.send((key, lyrics, failed));
            },
        );

        ctl.request(
            TrackKey {
                title: "Real Artist - Clean Title (Official Video)".into(),
                artist: "Real Artist - Topic".into(),
            },
            "Deluxe Album".into(),
            180.0,
        );

        let (_, lyrics, failed) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!failed);
        let lyrics = lyrics.expect("retry should succeed");
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "Found on retry");
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn disabling_lyrics_cancels_queued_work_and_fallback_retry() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let gate = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel();
        let calls_f = calls.clone();
        let gate_f = gate.clone();

        let ctl = spawn_lyrics_worker(
            8,
            true,
            move |path| {
                calls_f.lock().unwrap().push(path.to_string());
                if path.contains("First") {
                    gate_f.wait();
                    gate_f.wait();
                    // Empty response would normally trigger a fallback retry without album.
                    return Some("[]".into());
                }
                Some(r#"[{"duration":180,"syncedLyrics":"[00:01.00]Should not run"}]"#.into())
            },
            move |key, lyrics, failed| {
                let _ = done_tx.send((key, lyrics, failed));
            },
        );

        ctl.request(
            TrackKey { title: "First".into(), artist: "Artist".into() },
            "Album".into(),
            180.0,
        );
        gate.wait();
        // Queue another track, then disable lyrics before the first call finishes.
        ctl.request(
            TrackKey { title: "Second".into(), artist: "Artist".into() },
            String::new(),
            180.0,
        );
        ctl.set_enabled(false);
        gate.wait();

        // Give the worker a moment to drain; neither fallback nor Second may run or deliver.
        assert!(done_rx.recv_timeout(Duration::from_millis(120)).is_err());
        let log = calls.lock().unwrap().clone();
        assert_eq!(log.len(), 1, "unexpected extra requests after opt-out: {log:?}");
    }

    #[test]
    fn cache_key_includes_album_and_duration_and_does_not_cache_parse_errors() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let fail_parse = Arc::new(AtomicBool::new(true));
        let (done_tx, done_rx) = mpsc::channel();
        let calls_f = calls.clone();
        let fail_f = fail_parse.clone();

        let ctl = spawn_lyrics_worker(
            8,
            true,
            move |path| {
                calls_f.lock().unwrap().push(path.to_string());
                if path.contains("Flaky") {
                    if fail_f.load(Ordering::Acquire) {
                        return Some("<html>502 Bad Gateway</html>".into());
                    }
                    return Some(r#"[{"duration":180,"syncedLyrics":"[00:01.00]Recovered"}]"#.into());
                }
                if path.contains("Live%20Album") {
                    Some(r#"[{"duration":260,"syncedLyrics":"[00:01.00]Live version"}]"#.into())
                } else {
                    Some(r#"[{"duration":200,"syncedLyrics":"[00:01.00]Studio version"}]"#.into())
                }
            },
            move |key, lyrics, failed| {
                let _ = done_tx.send((key, lyrics, failed));
            },
        );

        // Same title and artist, different album and duration -> must not collide in cache.
        let track = TrackKey { title: "Echo".into(), artist: "Band".into() };
        ctl.request(track.clone(), "Studio Album".into(), 200.0);
        let (_, l1, f1) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!f1);
        assert_eq!(l1.unwrap().lines[0].text, "Studio version");

        ctl.request(track.clone(), "Live Album".into(), 260.0);
        let (_, l2, f2) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!f2);
        assert_eq!(l2.unwrap().lines[0].text, "Live version");

        // Parse failure must report `failed = true` and must NOT be cached as a miss.
        let flaky = TrackKey { title: "Flaky".into(), artist: "".into() };
        ctl.request(flaky.clone(), String::new(), 180.0);
        let (_, l3, f3) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(f3);
        assert!(l3.is_none());

        fail_parse.store(false, Ordering::Release);
        ctl.request(flaky, String::new(), 180.0);
        let (_, l4, f4) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!f4);
        assert_eq!(l4.unwrap().lines[0].text, "Recovered");
    }

    #[test]
    fn lru_cache_evicts_least_recently_used_entry() {
        let mut cache = LruCache::new(2);
        let k1 = CacheKey { title: "1".into(), artist: "A".into(), album: String::new(), duration_secs: None };
        let k2 = CacheKey { title: "2".into(), artist: "A".into(), album: String::new(), duration_secs: None };
        let k3 = CacheKey { title: "3".into(), artist: "A".into(), album: String::new(), duration_secs: None };

        cache.insert(k1.clone(), None);
        cache.insert(k2.clone(), None);
        assert!(cache.get(&k1).is_some()); // k1 is now MRU, k2 is LRU
        cache.insert(k3.clone(), None);    // evicts k2
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k3).is_some());
    }

    #[test]
    #[ignore = "hits live lrclib.net API"]
    fn live_lrclib_famous_song_returns_synced_lyrics() {
        let (tx, rx) = mpsc::channel();
        let ctl = spawn_lyrics_service(true, move |key, lyrics, failed| {
            let _ = tx.send((key, lyrics, failed));
        });
        ctl.request(
            TrackKey {
                title: "Bohemian Rhapsody".into(),
                artist: "Queen".into(),
            },
            "A Night at the Opera".into(),
            354.0,
        );
        let (key, lyrics, failed) = rx.recv_timeout(Duration::from_secs(15)).expect("worker response");
        assert!(!failed);
        assert_eq!(key.title, "Bohemian Rhapsody");
        let lyrics = lyrics.expect("expected lyrics from LRCLIB");
        assert!(lyrics.synced, "expected synced lyrics");
        assert!(lyrics.lines.len() > 20, "expected full synced lyrics");
        assert!(lyrics.line_at(10.0).is_some() || lyrics.line_at(60.0).is_some());
    }
}
