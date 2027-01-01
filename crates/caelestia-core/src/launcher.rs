//! Pure fuzzy app launcher ranking engine (subsequence + word-boundary +
//! prefix + frecency bonus), active when `launcher.mode = "builtin"`.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub launch_count: u32,
}

pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim();
    if q.is_empty() {
        return Some(0);
    }
    let q_chars: Vec<char> = q.to_lowercase().chars().collect();
    let c_orig: Vec<char> = candidate.chars().collect();
    let c_low: Vec<char> = candidate.to_lowercase().chars().collect();
    let mut c_meta: Vec<(usize, char)> = Vec::with_capacity(c_low.len());
    for (orig_idx, orig_ch) in c_orig.iter().copied().enumerate() {
        for _ in orig_ch.to_lowercase() {
            c_meta.push((orig_idx, orig_ch));
        }
    }

    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_low.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            let mut pts = 10;
            if ci == 0 {
                pts += 25;
            } else if prev_match == Some(ci - 1) {
                pts += 15;
            } else if let Some(&(orig_idx, orig_ch)) = c_meta.get(ci)
                && orig_idx > 0
            {
                let prev = c_orig[orig_idx - 1];
                if prev == ' ' || prev == '-' || prev == '_' || (orig_ch.is_uppercase() && prev.is_lowercase()) {
                    pts += 18;
                }
            }
            score += pts;
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        // Mild penalty for longer non-matching tails so exact/short matches win
        score -= (c_low.len().saturating_sub(q_chars.len()) as i32).min(20);
        Some(score)
    } else {
        None
    }
}

pub fn rank_apps<'a>(query: &str, entries: &'a [AppEntry], limit: usize) -> Vec<(&'a AppEntry, i32)> {
    let mut scored: Vec<(&'a AppEntry, i32)> = entries
        .iter()
        .filter_map(|e| {
            let s = fuzzy_score(query, &e.name)?;
            let frecency = (e.launch_count.min(20) as i32) * 3;
            Some((e, s + frecency))
        })
        .collect();
    scored.sort_by_cached_key(|(app, score)| (std::cmp::Reverse(*score), app.name.to_lowercase()));
    scored.truncate(limit);
    scored
}

/// One line of the launcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherRow {
    App(AppEntry),
    /// Run what was typed as a command, like the Run dialog.
    Run(String),
}

/// Rows the launcher shows at once.
pub const VISIBLE_ROWS: usize = 8;
/// Rows that are drawn: those on screen and one on either side, which scrolling slides in.
pub const ROW_SLOTS: usize = VISIBLE_ROWS + 2;
const MAX_ROWS: usize = 1000;

/// What the launcher holds while it is open.
#[derive(Clone, Debug, Default)]
pub struct LauncherState {
    pub query: String,
    pub rows: Vec<LauncherRow>,
    pub selected: usize,
    /// First row on screen.
    pub first: usize,
}

impl LauncherState {
    /// Searches again after the query or the apps changed.
    pub fn refresh(&mut self, apps: &[AppEntry]) {
        let query = self.query.trim();
        self.rows = rank_apps(query, apps, MAX_ROWS).into_iter().map(|(app, _)| LauncherRow::App(app.clone())).collect();
        if !query.is_empty() {
            self.rows.push(LauncherRow::Run(query.to_string()));
        }
        (self.selected, self.first) = (0, 0);
    }

    /// Takes a newly read list of apps without moving the selection to another app.
    pub fn replace_apps(&mut self, apps: &[AppEntry]) {
        let chosen = self.rows.get(self.selected).cloned();
        let first = self.first;
        self.refresh(apps);
        let same = |row: &LauncherRow| match (row, &chosen) {
            (LauncherRow::App(a), Some(LauncherRow::App(b))) => a.path == b.path,
            (LauncherRow::Run(_), Some(LauncherRow::Run(_))) => true,
            _ => false,
        };
        if let Some(at) = self.rows.iter().position(same) {
            self.selected = at;
            self.first = first.clamp(at.saturating_sub(VISIBLE_ROWS - 1), at);
        }
    }

    pub fn type_char(&mut self, c: char) -> bool {
        if c.is_control() || self.query.chars().count() >= 120 {
            return false;
        }
        self.query.push(c);
        true
    }

    pub fn erase_char(&mut self) -> bool {
        self.query.pop().is_some()
    }

    pub fn erase_word(&mut self) -> bool {
        let before = self.query.len();
        let kept = self.query.trim_end();
        let kept = kept.rfind(char::is_whitespace).map_or(0, |i| i + kept[i..].chars().next().map_or(1, char::len_utf8));
        self.query.truncate(kept);
        self.query.len() != before
    }

    /// Moves the selection, around the ends for single steps.
    pub fn step(&mut self, by: isize) {
        let count = self.rows.len() as isize;
        if count == 0 {
            return;
        }
        let next = self.selected as isize + by;
        self.selected = if by.abs() == 1 { next.rem_euclid(count) } else { next.clamp(0, count - 1) } as usize;
        self.first = self.first.clamp(self.selected.saturating_sub(VISIBLE_ROWS - 1), self.selected);
    }

    /// The rows on screen with their index.
    pub fn visible(&self) -> impl Iterator<Item = (usize, &LauncherRow)> {
        self.rows.iter().enumerate().skip(self.first).take(VISIBLE_ROWS)
    }

    /// The row in one of the `ROW_SLOTS`. Slot 0 is just above the screen.
    pub fn slot(&self, slot: usize) -> Option<(usize, &LauncherRow)> {
        let index = (self.first + slot).checked_sub(1)?;
        self.rows.get(index).filter(|_| slot < ROW_SLOTS).map(|row| (index, row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ranker_prefers_prefix_and_camel_case() {
        let apps = vec![
            AppEntry { name: "Visual Studio Code".into(), path: "code.exe".into(), launch_count: 5 },
            AppEntry { name: "VLC Media Player".into(), path: "vlc.exe".into(), launch_count: 1 },
            AppEntry { name: "Volume Control".into(), path: "sndvol.exe".into(), launch_count: 0 },
        ];
        let res = rank_apps("vsc", &apps, 5);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].0.name, "Visual Studio Code");

        let res2 = rank_apps("vlc", &apps, 5);
        assert_eq!(res2[0].0.name, "VLC Media Player");
    }

    #[test]
    fn launcher_searches_as_you_type_and_keeps_the_selection_in_view() {
        let apps: Vec<AppEntry> = (0..20).map(|i| AppEntry { name: format!("App {i:02}"), path: format!("{i}"), launch_count: u32::from(i == 7) * 5 }).collect();
        let mut s = LauncherState::default();
        s.refresh(&apps);
        assert_eq!(s.rows.len(), 20, "nothing to run without a query");
        assert!(matches!(&s.rows[0], LauncherRow::App(a) if a.name == "App 07"), "apps used most come first");
        s.step(-1);
        assert_eq!((s.selected, s.first), (19, 12));
        s.step(1);
        assert_eq!((s.selected, s.first), (0, 0));
        s.step(9);
        assert_eq!(s.visible().map(|(i, _)| i).collect::<Vec<_>>(), (2..10).collect::<Vec<_>>());
        let slots: Vec<_> = (0..ROW_SLOTS + 1).map(|n| s.slot(n).map(|(i, _)| i)).collect();
        assert_eq!((slots[0], slots[1], slots[9], slots[10]), (Some(1), Some(2), Some(10), None));
        s.first = 0;
        assert!(s.slot(0).is_none(), "nothing above the first row");
        for c in "app 1".chars() { assert!(s.type_char(c)); }
        assert!(!s.type_char('\r'));
        s.refresh(&apps);
        assert_eq!((s.selected, s.first), (0, 0));
        assert_eq!(s.rows.last(), Some(&LauncherRow::Run("app 1".into())));
    }

    #[test]
    fn a_new_list_of_apps_keeps_the_chosen_one() {
        let app = |name: &str| AppEntry { name: name.into(), path: format!("{name}.exe"), launch_count: 0 };
        let mut s = LauncherState::default();
        s.refresh(&[app("Calculator"), app("Firefox")]);
        s.step(1);
        s.replace_apps(&[app("Blender"), app("Calculator"), app("Firefox")]);
        assert!(matches!(&s.rows[s.selected], LauncherRow::App(a) if a.name == "Firefox"));
        s.replace_apps(&[app("Blender")]);
        assert_eq!((s.selected, s.first), (0, 0), "the chosen app is gone");
    }

    #[test]
    fn the_whole_start_menu_can_be_browsed_in_alphabetical_order() {
        let mut apps: Vec<AppEntry> = (0..150).map(|i| AppEntry { name: format!("x{i:03}"), path: String::new(), launch_count: 0 }).collect();
        apps.extend(["CPU-Z", "Calculator"].map(|name| AppEntry { name: name.into(), path: String::new(), launch_count: 0 }));
        let mut s = LauncherState::default();
        s.refresh(&apps);
        assert_eq!(s.rows.len(), 152);
        assert!(matches!(&s.rows[0], LauncherRow::App(a) if a.name == "Calculator"));
    }

    #[test]
    fn erasing_respects_words_and_characters() {
        let mut s = LauncherState { query: "visual  studio ".into(), ..Default::default() };
        assert!(s.erase_word());
        assert_eq!(s.query, "visual  ");
        assert!(s.erase_word());
        assert_eq!(s.query, "");
        assert!(!s.erase_word() && !s.erase_char());
        s.query = "ก ข".into();
        assert!(s.erase_char() && s.erase_word());
        assert_eq!(s.query, "");
    }

    #[test]
    fn fuzzy_score_handles_unicode_case_expansion() {
        // 'İ' lowercases to two chars ("i\u{307}"), so the lowercased index
        // diverges from the original char index.
        assert!(fuzzy_score("ix", "\u{0130}x").is_some());
        assert!(fuzzy_score("\u{0130}", "\u{0130}x").is_some());
        assert_eq!(fuzzy_score("", "\u{0130}x"), Some(0));

        assert!(fuzzy_score("straße", "Straße").is_some());
        assert!(fuzzy_score("str", "Straße").is_some());
        assert!(fuzzy_score("strasse", "Straße").is_none());

        // Greek final sigma lowercases contextually ("ΟΣ" -> "ος").
        assert!(fuzzy_score("ΟΣ", "ΟΣ").is_some());
        assert!(fuzzy_score("ος", "ΟΣ").is_some());
    }
}
