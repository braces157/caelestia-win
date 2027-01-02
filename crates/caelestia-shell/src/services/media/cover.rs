//! Keeps the cover in step with the track.
//!
//! Players often announce a new title first and its picture later, or still hand
//! out the picture of the track before. One look per track would miss it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use caelestia_core::state::SharedBitmap;

/// Pauses between looks at a track whose picture has not come yet.
const RETRIES: [u64; 7] = [120, 180, 300, 500, 900, 2000, 4000];
/// How long the cover before stands in for one that is still on its way.
const HOLD: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct Cover {
    track: String,
    art: Option<SharedBitmap>,
    /// Tells the encoded picture behind `art` from others without decoding it.
    digest: Option<u64>,
    since: Option<Instant>,
    /// The picture was first seen with an earlier track.
    inherited: bool,
    /// It belongs to this track, as far as the last look could tell.
    own: bool,
    tries: usize,
    next: Option<Instant>,
}

impl Cover {
    pub fn art(&self) -> Option<SharedBitmap> {
        self.art.clone()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Notes which track plays. Returns whether it is another one.
    pub fn set_track(&mut self, track: &str, now: Instant) -> bool {
        if self.track == track {
            return false;
        }
        self.track = track.into();
        (self.since, self.own, self.tries, self.next) = (Some(now), false, 0, Some(now));
        self.inherited = true;
        true
    }

    /// When to look at the picture again without being told to.
    pub fn next_look(&self) -> Option<Instant> {
        self.next
    }

    /// Takes the picture the player has now, if any. Returns whether the cover changed.
    pub fn offer(
        &mut self, picture: Option<&[u8]>, now: Instant, decode: impl FnOnce(&[u8]) -> Option<SharedBitmap>,
    ) -> bool {
        let digest = picture.map(|bytes| {
            let mut hasher = DefaultHasher::new();
            bytes.hash(&mut hasher);
            hasher.finish()
        });
        if digest.is_some() && digest != self.digest
            && let Some(art) = picture.and_then(decode)
        {
            (self.art, self.digest, self.own, self.next) = (Some(art), digest, true, None);
            self.inherited = false;
            return true;
        }
        // The same picture can be right, for the next song of an album, or only late.
        if self.inherited {
            self.own = digest.is_some() && digest == self.digest;
        }
        if self.next.is_some_and(|at| now >= at) {
            self.next = RETRIES.get(self.tries).map(|ms| now + Duration::from_millis(*ms));
            self.tries += 1;
        }
        let waited = self.since.is_some_and(|since| now.duration_since(since) >= HOLD);
        if !self.own && waited && self.art.is_some() {
            (self.art, self.digest) = (None, None);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Option<SharedBitmap> {
        (bytes != b"broken").then(|| SharedBitmap::new((1, 1, bytes.to_vec())))
    }

    fn shown(cover: &Cover) -> Option<Vec<u8>> {
        cover.art().map(|art| art.2.clone())
    }

    /// Looks whenever the cover wants to, until it stops asking.
    fn run(cover: &mut Cover, start: Instant, picture: impl Fn(Duration) -> Option<&'static [u8]>) -> Duration {
        let mut now = start;
        while let Some(at) = cover.next_look() {
            now = now.max(at);
            cover.offer(picture(now - start), now, decode);
        }
        now - start
    }

    #[test]
    fn a_picture_that_comes_late_is_found_and_the_old_one_stands_in() {
        let (mut cover, t) = (Cover::default(), Instant::now());
        assert!(cover.set_track("a", t) && cover.offer(Some(b"one"), t, decode));
        assert!(cover.next_look().is_none(), "nothing left to wait for");

        let t = t + Duration::from_secs(60);
        assert!(cover.set_track("b", t));
        assert!(!cover.offer(None, t, decode));
        assert_eq!(shown(&cover).unwrap(), b"one", "no gap while the next one loads");
        let took = run(&mut cover, t, |after| (after.as_millis() >= 500).then_some(b"two"));
        assert_eq!(shown(&cover).unwrap(), b"two");
        assert!(took < Duration::from_millis(900), "{took:?}");
    }

    #[test]
    fn a_picture_of_the_track_before_is_replaced_but_may_also_stay() {
        let (mut cover, t) = (Cover::default(), Instant::now());
        cover.set_track("a", t);
        cover.offer(Some(b"one"), t, decode);
        cover.set_track("b", t);
        run(&mut cover, t, |after| Some(if after.as_millis() < 1000 { b"one" } else { b"two" }));
        assert_eq!(shown(&cover).unwrap(), b"two");
        // Another song of the same album.
        cover.set_track("c", t);
        let took = run(&mut cover, t, |_| Some(b"two"));
        assert_eq!(shown(&cover).unwrap(), b"two");
        assert!(took < Duration::from_secs(10), "does not look forever");
        // Players may still change it later, and say so.
        assert!(cover.offer(Some(b"three"), t, decode));
    }

    #[test]
    fn a_track_without_a_picture_lets_go_of_the_old_one() {
        let (mut cover, t) = (Cover::default(), Instant::now());
        cover.set_track("a", t);
        cover.offer(Some(b"one"), t, decode);
        cover.set_track("b", t);
        run(&mut cover, t, |_| None);
        assert!(shown(&cover).is_none());
        // Nor does a player that only hands out the old one at first.
        cover.set_track("a2", t);
        cover.offer(Some(b"one"), t, decode);
        cover.set_track("b2", t);
        run(&mut cover, t, |after| (after.as_millis() < 200).then_some(b"one"));
        assert!(shown(&cover).is_none());
        cover.set_track("c", t);
        run(&mut cover, t, |after| Some(if after.as_millis() < 400 { b"broken" } else { b"whole" }));
        assert_eq!(shown(&cover).unwrap(), b"whole", "half a file is tried again");
    }
}
