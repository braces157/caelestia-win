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
            } else if let Some(&(orig_idx, orig_ch)) = c_meta.get(ci) {
                if orig_idx > 0 {
                    let prev = c_orig[orig_idx - 1];
                    if prev == ' ' || prev == '-' || prev == '_' || (orig_ch.is_uppercase() && prev.is_lowercase()) {
                        pts += 18;
                    }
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
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
    scored.truncate(limit);
    scored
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
