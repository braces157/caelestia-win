//! Taskbar model: which app buttons exist, in what order, and what they hold.
//! Pure data, so grouping, pinning and overflow can be tested without a desktop.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::config::TaskbarConfig;
use crate::state::SharedBitmap;

/// Prefix of the launch target of a packaged (Store) app.
pub const APPS_FOLDER: &str = "shell:AppsFolder\\";

/// A top-level window that belongs on the taskbar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskWindow {
    pub hwnd: u64,
    pub title: String,
    /// Executable path, or `shell:AppsFolder\<app id>` for packaged apps.
    /// Empty when Windows does not let us see the process.
    pub target: String,
    pub process_name: String,
    pub class_name: String,
    /// GDI device name of the monitor the window is on.
    pub monitor: String,
    pub minimized: bool,
    pub focused: bool,
    /// Flashed for attention since it last had focus.
    pub attention: bool,
    /// Grows each time the window gets focus; 0 when it never did.
    pub last_focus: u64,
}

/// One app button: a pinned app, a running app, or a single window when ungrouped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskItem {
    /// Identifies the button across updates.
    pub id: String,
    pub target: String,
    pub name: String,
    pub pinned: bool,
    pub windows: Vec<TaskWindow>,
    pub icon: Option<SharedBitmap>,
    /// Unread count shown on the icon.
    pub badge: u32,
}

impl TaskItem {
    /// The button as a bar that lists only the windows on `device` shows it.
    pub fn on(&self, device: &str) -> Self {
        let windows = self.windows.iter().filter(|w| w.monitor == device).cloned().collect();
        Self { windows, ..self.clone() }
    }

    pub fn wants_attention(&self) -> bool {
        self.windows.iter().any(|w| w.attention)
    }

    pub fn focused(&self) -> bool {
        self.windows.iter().any(|w| w.focused)
    }

    /// The button's text: the window title, or the app's name for a group.
    pub fn label(&self) -> &str {
        match self.windows.as_slice() {
            [only] if !only.title.is_empty() => &only.title,
            _ => &self.name,
        }
    }

    pub fn can_pin(&self) -> bool {
        !self.target.is_empty()
    }

    /// The window a click should bring forward: the next one when the app is
    /// already in front, otherwise the one used last.
    pub fn next_window(&self) -> Option<&TaskWindow> {
        match self.windows.iter().position(|w| w.focused) {
            Some(i) => self.windows.get((i + 1) % self.windows.len()),
            None => self.windows.iter().max_by_key(|w| w.last_focus),
        }
    }
}

/// What the taskbar popup shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskPopout {
    /// Windows and actions of one button.
    App(String),
    /// Buttons that do not fit on the bar.
    Overflow(Vec<String>),
}

/// Most rows the popup lists. The popup scales down when the screen is short.
pub const POPOUT_ROWS: usize = 24;

/// A button being dragged along the bar of `device`.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskDrag {
    pub id: String,
    pub device: String,
    /// Where the button starts along the bar, in bar pixels.
    pub start: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskbarState {
    pub items: Vec<TaskItem>,
    pub popout: Option<TaskPopout>,
    /// The monitor whose windows the popup lists, or `None` for all of them.
    pub popout_device: Option<String>,
    /// First row the popup shows.
    pub popout_first: usize,
    pub drag: Option<TaskDrag>,
}

impl TaskbarState {
    pub fn item(&self, id: &str) -> Option<&TaskItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The button the bar on `device` has, with only its windows there, or the
    /// whole one for `None`.
    pub fn item_on(&self, id: &str, device: Option<&str>) -> Option<Cow<'_, TaskItem>> {
        let item = self.item(id)?;
        let Some(device) = device else { return Some(Cow::Borrowed(item)) };
        self.shown_on(item, device).map(Cow::Owned)
    }

    /// The button with its windows on `device`, if the bar there has it. A pinned app
    /// without windows there keeps one button to start it, even when every window has its own.
    fn shown_on(&self, item: &TaskItem, device: &str) -> Option<TaskItem> {
        let local = item.on(device);
        if !local.windows.is_empty() {
            return Some(local);
        }
        let mut same = self.items.iter().filter(|other| other.id == item.id || same_app(&other.target, &item.target));
        let first = same.clone().next().is_some_and(|other| other.id == item.id);
        let runs_here = same.any(|other| other.windows.iter().any(|w| w.monitor == device));
        (item.pinned && first && !runs_here).then_some(local)
    }

    pub fn popout_item(&self) -> Option<Cow<'_, TaskItem>> {
        match self.popout.as_ref()? {
            TaskPopout::App(id) => self.item_on(id, self.popout_device.as_deref()),
            TaskPopout::Overflow(_) => None,
        }
    }

    fn popout_total(&self) -> usize {
        match &self.popout {
            Some(TaskPopout::App(_)) => self.popout_item().map_or(0, |item| item.windows.len()),
            Some(TaskPopout::Overflow(ids)) => ids.iter().filter(|id| self.item_on(id, self.popout_device.as_deref()).is_some()).count(),
            None => 0,
        }
    }

    /// Rows on screen. The rest is reached by scrolling.
    pub fn popout_rows(&self) -> usize {
        self.popout_total().min(POPOUT_ROWS)
    }

    /// Scrolls the popup, or with 0 keeps it in range. Returns whether it moved.
    pub fn scroll_popout(&mut self, by: isize) -> bool {
        let last = self.popout_total().saturating_sub(POPOUT_ROWS);
        let first = self.popout_first.saturating_add_signed(by).min(last);
        std::mem::replace(&mut self.popout_first, first) != first
    }

    /// The window to show a live thumbnail of: only when there is exactly one.
    pub fn popout_preview(&self) -> Option<u64> {
        match self.popout_item()?.windows.as_slice() {
            [only] if !only.minimized => Some(only.hwnd),
            _ => None,
        }
    }

    /// Buttons for the bar on `device`, with the windows they stand for there.
    pub fn on_monitor<'a>(&'a self, device: &'a str, cfg: &TaskbarConfig) -> impl Iterator<Item = Cow<'a, TaskItem>> + 'a {
        let all = !cfg.this_monitor_only;
        self.items
            .iter()
            .filter_map(move |item| if all { Some(Cow::Borrowed(item)) } else { self.shown_on(item, device).map(Cow::Owned) })
    }
}

/// True for folder names such as `app-1.0.9163` that change with every update.
fn is_version_folder(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit())
}

/// `(folder above, folder, file)` of a Windows path.
fn split_path(path: &str) -> Option<(&str, &str, &str)> {
    let (dir, file) = path.rsplit_once('\\')?;
    let (above, folder) = dir.rsplit_once('\\')?;
    Some((above, folder, file))
}

/// Whether two launch targets are the same app, also across versioned install folders.
pub fn same_app(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let eq = |x: &str, y: &str| x.to_lowercase() == y.to_lowercase();
    if eq(a, b) {
        return true;
    }
    match (split_path(a), split_path(b)) {
        (Some((a0, a1, a2)), Some((b0, b1, b2))) => {
            is_version_folder(a1) && is_version_folder(b1) && eq(a0, b0) && eq(a2, b2)
        }
        _ => false,
    }
}

/// A readable name from a launch target, used until a window provides a better one.
pub fn target_name(target: &str) -> String {
    let leaf = if let Some(id) = target.strip_prefix(APPS_FOLDER) {
        let package = id.split('!').next().unwrap_or(id).split('_').next().unwrap_or(id);
        package.rsplit('.').next().unwrap_or(package)
    } else {
        let file = target.rsplit('\\').next().unwrap_or(target);
        [".exe", ".EXE", ".lnk"].iter().find_map(|end| file.strip_suffix(end)).unwrap_or(file)
    };
    let leaf = leaf.strip_prefix("Windows").filter(|rest| !rest.is_empty()).unwrap_or(leaf);
    let mut chars = leaf.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Builds the buttons: dragged order first, then pinned apps in their saved
/// order, then other running apps in the order `windows` lists them.
pub fn build_items(
    windows: &[TaskWindow],
    cfg: &TaskbarConfig,
    icons: &HashMap<String, Option<SharedBitmap>>,
) -> Vec<TaskItem> {
    let icon = |target: &str| icons.get(target).cloned().flatten();
    let mut items: Vec<TaskItem> = Vec::with_capacity(windows.len() + cfg.pinned.len());
    for target in cfg.pinned.iter().filter(|t| !t.trim().is_empty()) {
        if items.iter().any(|item| same_app(&item.target, target)) {
            continue;
        }
        items.push(TaskItem {
            id: target.to_lowercase(),
            target: target.clone(),
            name: target_name(target),
            pinned: true,
            windows: Vec::new(),
            icon: icon(target),
            badge: 0,
        });
    }
    for window in windows {
        let found = items.iter_mut().find(|item| {
            same_app(&item.target, &window.target) && (cfg.group || item.windows.is_empty())
        });
        if let Some(item) = found {
            // The running copy's icon survives an update that moved the pinned path.
            if item.icon.is_none() {
                item.icon = icon(&window.target);
            }
            item.windows.push(window.clone());
            continue;
        }
        let base = if window.target.is_empty() { window.class_name.to_lowercase() } else { window.target.to_lowercase() };
        // A window id keeps buttons apart when they share an app.
        let id = if cfg.group && !window.target.is_empty() { base } else { format!("{base}#{}", window.hwnd) };
        items.push(TaskItem {
            id,
            target: window.target.clone(),
            name: if window.target.is_empty() { window.process_name.clone() } else { target_name(&window.target) },
            // Further windows of a pinned app keep its "Unpin" action.
            pinned: cfg.pinned.iter().any(|t| same_app(t, &window.target)),
            windows: vec![window.clone()],
            icon: icon(&window.target),
            badge: 0,
        });
    }
    // Stable, so apps without a place keep the order from above.
    items.sort_by_cached_key(|item| place(&cfg.order, &item.target).unwrap_or(usize::MAX));
    items
}

/// The unread count some apps put first in their title, as in "(3) Chat".
fn title_count(title: &str) -> u32 {
    title.strip_prefix('(').and_then(|rest| rest.split_once(')')).and_then(|(n, _)| n.trim_end_matches('+').parse().ok()).unwrap_or(0)
}

/// A browser's title belongs to a web page, so its count says nothing about the app.
fn is_browser(name: &str) -> bool {
    ["firefox", "chrome", "msedge", "brave", "opera", "vivaldi", "zen", "arc"].contains(&name.to_lowercase().as_str())
}

fn same_name(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (a, b) = (plain(a), plain(b));
    !a.is_empty() && !b.is_empty() && (a == b || (a.len().min(b.len()) >= 5 && (a.starts_with(&b) || b.starts_with(&a))))
}

/// Sets unread counts from `senders`, the app name of every waiting
/// notification, or from the app's own title when that says more.
pub fn apply_badges<'a>(items: &mut [TaskItem], senders: impl Iterator<Item = &'a str> + Clone) {
    for item in items {
        let waiting = senders.clone().filter(|s| same_name(s, &item.name)).count() as u32;
        let titled = if is_browser(&item.name) { 0 } else { item.windows.iter().map(|w| title_count(&w.title)).max().unwrap_or(0) };
        item.badge = waiting.max(titled);
    }
}

/// How large a dock icon is at `distance` from the pointer, where `pitch` is
/// the space one button takes. Falls off smoothly over two neighbours.
pub fn dock_scale(distance: f32, pitch: f32, zoom: f32) -> f32 {
    let t = (distance.abs() / (pitch.max(1.0) * 2.5)).min(1.0);
    1.0 + (zoom - 1.0) * 0.5 * (1.0 + (t * std::f32::consts::PI).cos())
}

/// Most apps whose place is remembered.
pub const MAX_ORDER: usize = 64;

fn place(order: &[String], target: &str) -> Option<usize> {
    order.iter().position(|t| same_app(t, target))
}

/// Gives every button on the bar a remembered place, where it is now. Apps
/// that are closed keep the place they had.
pub fn remember_order(order: &mut Vec<String>, items: &[TaskItem]) {
    for item in items {
        if item.can_pin() && place(order, &item.target).is_none() {
            order.push(item.target.clone());
        }
    }
    // Forget closed apps first when the list grows too long.
    while order.len() > MAX_ORDER {
        match order.iter().position(|t| !items.iter().any(|item| same_app(&item.target, t))) {
            Some(closed) => { order.remove(closed); }
            // Apps that are not listed come last, so leaving out the end keeps every place.
            None => order.truncate(MAX_ORDER),
        }
    }
}

/// Moves `target` right before or after `neighbour`. Returns true when that changed the order.
pub fn move_app(order: &mut Vec<String>, items: &[TaskItem], target: &str, neighbour: &str, after: bool) -> bool {
    if target.is_empty() || neighbour.is_empty() || same_app(target, neighbour) {
        return false;
    }
    let mut next = order.clone();
    remember_order(&mut next, items);
    let Some(from) = place(&next, target) else { return false };
    let moved = next.remove(from);
    let Some(to) = place(&next, neighbour) else { return false };
    next.insert(to + usize::from(after), moved);
    if next == *order {
        return false;
    }
    *order = next;
    true
}

/// Which button a dragged one takes the place of: the farthest whose middle the
/// pointer has passed. Comparing middles keeps wide and narrow buttons from
/// swapping back and forth under a still pointer.
pub fn drag_destination(middles: &[f32], from: usize, pointer: f32) -> usize {
    let later = (from + 1..middles.len()).rev().find(|&i| pointer > middles[i]);
    let earlier = (0..from.min(middles.len())).find(|&i| pointer < middles[i]);
    later.or(earlier).unwrap_or(from)
}

/// Whether the buttons look different on the bar. Titles change constantly in
/// some apps and only matter when they are shown.
pub fn bar_changed(old: &[TaskItem], new: &[TaskItem], titles: bool) -> bool {
    let icon = |item: &TaskItem| item.icon.as_ref().map(|i| std::sync::Arc::as_ptr(i) as usize);
    // A bar that lists only its own windows shows the title of one that is alone there.
    let alone = |item: &TaskItem, w: &TaskWindow| item.windows.iter().filter(|o| o.monitor == w.monitor).count() == 1;
    let retitled = |a: &TaskItem, b: &TaskItem| a.windows.iter().zip(&b.windows).any(|(x, y)| x.title != y.title && alone(b, y));
    old.len() != new.len()
        || old.iter().zip(new).any(|(a, b)| {
            a.id != b.id
                // A bar for one monitor may only have the button because of its pin.
                || a.pinned != b.pinned
                || a.windows.len() != b.windows.len()
                || a.focused() != b.focused()
                || icon(a) != icon(b)
                || a.badge != b.badge
                || a.wants_attention() != b.wants_attention()
                || (titles && (a.label() != b.label() || retitled(a, b)))
                || a.windows.iter().zip(&b.windows).any(|(x, y)| x.monitor != y.monitor)
        })
}

/// Pins or unpins an app. Returns true when the list changed.
pub fn toggle_pin(pinned: &mut Vec<String>, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let before = pinned.len();
    pinned.retain(|t| !same_app(t, target));
    if pinned.len() == before {
        pinned.push(target.to_string());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: u64, target: &str) -> TaskWindow {
        TaskWindow { hwnd, title: format!("w{hwnd}"), target: target.into(), monitor: "D1".into(), ..Default::default() }
    }

    fn cfg(pinned: &[&str], group: bool) -> TaskbarConfig {
        TaskbarConfig { pinned: pinned.iter().map(|s| s.to_string()).collect(), group, ..Default::default() }
    }

    const FOX: &str = r"C:\Program Files\Mozilla Firefox\firefox.exe";
    const CODE: &str = r"C:\Apps\Code\Code.exe";

    #[test]
    fn pinned_apps_come_first_and_collect_their_windows() {
        let windows = [win(1, CODE), win(2, &FOX.to_uppercase()), win(3, CODE)];
        let items = build_items(&windows, &cfg(&[FOX], true), &HashMap::new());
        assert_eq!(items.len(), 2);
        assert!(items[0].pinned && !items[1].pinned);
        assert_eq!(items[0].windows.len(), 1);
        assert_eq!(items[1].windows.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(items[0].name, "Firefox");
    }

    #[test]
    fn ungrouped_windows_get_their_own_unique_buttons() {
        let windows = [win(1, CODE), win(2, CODE), win(3, FOX)];
        let items = build_items(&windows, &cfg(&[CODE], false), &HashMap::new());
        assert_eq!(items.iter().map(|i| i.windows[0].hwnd).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(items[0].pinned && items[1].pinned && !items[2].pinned);
        let mut ids: Vec<_> = items.iter().map(|i| &i.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn a_pin_survives_an_update_to_a_new_version_folder() {
        let old = r"C:\Users\a\AppData\Local\Discord\app-1.0.1\Discord.exe";
        let new = r"C:\Users\a\AppData\Local\Discord\app-1.0.22\Discord.exe";
        assert!(same_app(old, new));
        assert!(!same_app(r"C:\a\one\x.exe", r"C:\a\two\x.exe"));
        assert!(!same_app("", ""));
        let items = build_items(&[win(1, new)], &cfg(&[old], true), &HashMap::new());
        assert_eq!(items.len(), 1);
        let mut pins = vec![old.to_string()];
        assert!(toggle_pin(&mut pins, new));
        assert!(pins.is_empty());
    }

    #[test]
    fn windows_of_unknown_processes_are_never_merged() {
        let items = build_items(&[win(1, ""), win(2, "")], &cfg(&[], true), &HashMap::new());
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| !i.can_pin()));
    }

    #[test]
    fn clicking_a_group_cycles_or_returns_to_the_last_used_window() {
        let mut item = TaskItem { windows: vec![win(1, CODE), win(2, CODE), win(3, CODE)], ..Default::default() };
        item.windows[1].last_focus = 9;
        assert_eq!(item.next_window().unwrap().hwnd, 2);
        item.windows[2].focused = true;
        assert_eq!(item.next_window().unwrap().hwnd, 1);
    }

    #[test]
    fn a_bar_can_be_limited_to_its_own_monitor() {
        let mut other = win(2, FOX);
        other.monitor = "D2".into();
        let mut c = cfg(&[r"C:\p\pin.exe"], true);
        let state = TaskbarState { items: build_items(&[win(1, CODE), other], &c, &HashMap::new()), ..Default::default() };
        assert_eq!(state.on_monitor("D1", &c).count(), 3);
        c.this_monitor_only = true;
        assert_eq!(state.on_monitor("D1", &c).map(|i| i.name.clone()).collect::<Vec<_>>(), ["Pin", "Code"]);
    }

    #[test]
    fn a_bar_for_one_monitor_leaves_the_windows_of_others_alone() {
        let on = |hwnd, monitor: &str| TaskWindow { monitor: monitor.into(), last_focus: hwnd, ..win(hwnd, CODE) };
        let mut c = cfg(&[], true);
        c.this_monitor_only = true;
        let mut state = TaskbarState { items: build_items(&[on(1, "D1"), on(2, "D2"), on(3, "D2")], &c, &HashMap::new()), ..Default::default() };
        let id = state.items[0].id.clone();
        let hwnds = |item: &TaskItem| item.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>();
        assert_eq!(hwnds(&state.on_monitor("D2", &c).next().unwrap()), [2, 3]);
        assert_eq!(state.item_on(&id, Some("D1")).unwrap().next_window().unwrap().hwnd, 1, "not the one used last, on the other screen");
        state.popout = Some(TaskPopout::App(id));
        assert_eq!((state.popout_rows(), state.popout_preview()), (3, None));
        state.popout_device = Some("D1".into());
        assert_eq!((state.popout_rows(), state.popout_preview()), (1, Some(1)));
        // Its last window here went to the other screen, and with it the button.
        let id = state.items[0].id.clone();
        state.items[0].windows[0].monitor = "D2".into();
        assert!(state.popout_item().is_none());
        state.popout = Some(TaskPopout::Overflow(vec![id]));
        assert_eq!(state.popout_rows(), 0);
        state.items[0].pinned = true;
        assert_eq!(state.popout_rows(), 1, "a pinned app can still be started here");
    }

    #[test]
    fn a_pinned_app_keeps_one_empty_button_on_a_monitor_without_its_windows() {
        let on = |hwnd, monitor: &str| TaskWindow { monitor: monitor.into(), ..win(hwnd, CODE) };
        let mut c = cfg(&[CODE], false);
        c.this_monitor_only = true;
        let shown = |windows: &[TaskWindow], device: &str| {
            let state = TaskbarState { items: build_items(windows, &c, &HashMap::new()), ..Default::default() };
            let bar: Vec<_> = state.on_monitor(device, &c).map(|i| (i.id.clone(), i.windows.len())).collect();
            let popups = state.items.iter().filter(|i| state.item_on(&i.id, Some(device)).is_some()).count();
            assert_eq!(popups, bar.len(), "popups and clicks know the same buttons");
            bar.into_iter().map(|(_, windows)| windows).collect::<Vec<_>>()
        };
        let away = [on(1, "D2"), on(2, "D2"), on(3, "D2")];
        assert_eq!(shown(&away, "D1"), [0]);
        assert_eq!(shown(&away, "D2"), [1, 1, 1]);
        // The pin's own window is away, but another one is here.
        assert_eq!(shown(&[on(1, "D2"), on(2, "D1")], "D1"), [1]);
    }

    #[test]
    fn unpinning_redraws_bars_that_only_had_the_pin() {
        let windows = [win(1, CODE)];
        let build = |pins: &[&str]| build_items(&windows, &cfg(pins, true), &HashMap::new());
        let (pinned, unpinned) = (build(&[&CODE.to_lowercase()]), build(&[]));
        assert_eq!(pinned[0].id, unpinned[0].id);
        assert!(bar_changed(&pinned, &unpinned, false));
    }

    #[test]
    fn more_apps_than_can_be_remembered_stay_in_place() {
        let paths: Vec<String> = (0..MAX_ORDER + 1).map(|i| format!(r"C:\p\app{i}.exe")).collect();
        let mut c = cfg(&paths.iter().map(String::as_str).collect::<Vec<_>>(), true);
        let items = build_items(&[], &c, &HashMap::new());
        remember_order(&mut c.order, &items);
        assert_eq!(c.order.len(), MAX_ORDER);
        let again = build_items(&[], &c, &HashMap::new());
        assert!(items.iter().zip(&again).all(|(a, b)| a.id == b.id));
    }

    #[test]
    fn a_long_popup_scrolls_to_its_last_row() {
        let windows: Vec<_> = (1..=30).map(|i| win(i, CODE)).collect();
        let mut state = TaskbarState { items: build_items(&windows, &cfg(&[], false), &HashMap::new()), ..Default::default() };
        state.popout = Some(TaskPopout::Overflow(state.items.iter().map(|i| i.id.clone()).collect()));
        assert_eq!(state.popout_rows(), POPOUT_ROWS);
        assert!(!state.scroll_popout(-1));
        for _ in 0..50 { state.scroll_popout(1); }
        assert_eq!(state.popout_first + state.popout_rows(), 30);
        state.items.truncate(5);
        assert!(state.scroll_popout(0) && state.popout_first == 0, "fewer rows pull the list back");
    }

    #[test]
    fn title_changes_redraw_the_bar_only_when_titles_show() {
        let build = |w: TaskWindow| build_items(&[w], &cfg(&[], true), &HashMap::new());
        let old = build(win(1, CODE));
        let renamed = build(TaskWindow { title: "other".into(), ..win(1, CODE) });
        assert!(!bar_changed(&old, &renamed, false));
        assert!(bar_changed(&old, &renamed, true));
        assert!(bar_changed(&old, &build(TaskWindow { focused: true, ..win(1, CODE) }), false));
        // Grouped, but each of two monitors can show the title of its own window.
        let pair = |title: &str, monitor: &str| {
            let other = TaskWindow { title: title.into(), monitor: monitor.into(), ..win(2, CODE) };
            build_items(&[win(1, CODE), other], &cfg(&[], true), &HashMap::new())
        };
        assert!(bar_changed(&pair("a", "D2"), &pair("b", "D2"), true));
        let here = win(1, CODE).monitor;
        assert!(!bar_changed(&pair("a", &here), &pair("b", &here), true), "the group shows its name");
    }

    #[test]
    fn dragged_apps_keep_their_place_while_closed() {
        let pin = r"C:\p\pin.exe";
        let mut c = cfg(&[pin], true);
        let names = |c: &TaskbarConfig, w: &[TaskWindow]| {
            build_items(w, c, &HashMap::new()).iter().map(|i| i.name.clone()).collect::<Vec<_>>()
        };
        let windows = [win(1, CODE), win(2, FOX)];
        assert_eq!(names(&c, &windows), ["Pin", "Code", "Firefox"]);
        let items = build_items(&windows, &c, &HashMap::new());
        // An app that is not pinned may go in front of pinned ones.
        assert!(move_app(&mut c.order, &items, FOX, pin, false));
        assert_eq!(names(&c, &windows), ["Firefox", "Pin", "Code"]);
        assert!(!move_app(&mut c.order, &items, FOX, pin, false), "already there");
        assert!(!move_app(&mut c.order, &items, FOX, FOX, true));
        assert_eq!(names(&c, &windows[..1]), ["Pin", "Code"]);
        assert_eq!(names(&c, &windows), ["Firefox", "Pin", "Code"]);
        // New apps join at the end.
        assert_eq!(names(&c, &[win(3, r"C:\n\new.exe"), win(1, CODE)]), ["Pin", "Code", "New"]);
    }

    #[test]
    fn pinning_leaves_a_button_where_it_is() {
        let mut c = cfg(&[r"C:\p\pin.exe"], true);
        let windows = [win(1, CODE), win(2, FOX)];
        let before = build_items(&windows, &c, &HashMap::new());
        remember_order(&mut c.order, &before);
        toggle_pin(&mut c.pinned, FOX);
        let after = build_items(&windows, &c, &HashMap::new());
        assert_eq!(before.iter().map(|i| &i.id).collect::<Vec<_>>(), after.iter().map(|i| &i.id).collect::<Vec<_>>());
        assert!(after[2].pinned);
    }

    #[test]
    fn remembered_places_are_bounded_and_forget_closed_apps_first() {
        let mut order: Vec<String> = (0..MAX_ORDER).map(|i| format!(r"C:\old\{i}.exe")).collect();
        order[0] = CODE.into();
        remember_order(&mut order, &build_items(&[win(1, CODE), win(2, FOX)], &cfg(&[], true), &HashMap::new()));
        assert_eq!(order.len(), MAX_ORDER);
        assert_eq!((order[0].as_str(), order[MAX_ORDER - 1].as_str()), (CODE, FOX));
    }

    #[test]
    fn a_drag_swaps_only_past_the_middle_of_a_button() {
        let middles = [20., 60., 100.];
        assert_eq!(drag_destination(&middles, 0, 59.), 0);
        assert_eq!(drag_destination(&middles, 0, 61.), 1);
        assert_eq!(drag_destination(&middles, 0, 500.), 2);
        assert_eq!(drag_destination(&middles, 2, 59.), 1);
        assert_eq!(drag_destination(&middles, 2, -9.), 0);
        // After a swap with a much wider button the pointer does not swap back.
        assert_eq!(drag_destination(&[80., 180.], 1, 110.), 1);
    }

    #[test]
    fn badges_count_notifications_and_titles_but_not_web_pages() {
        let titled = |hwnd, target: &str, title: &str| TaskWindow { title: title.into(), ..win(hwnd, target) };
        let windows = [
            titled(1, r"C:\a\Discord.exe", "(2) Discord | general"),
            titled(2, FOX, "(7) Video - Mozilla Firefox"),
            titled(3, r"C:\a\Steam.exe", "Steam"),
        ];
        let mut items = build_items(&windows, &cfg(&[], true), &HashMap::new());
        apply_badges(&mut items, ["Discord", "steam", "Steam", "Mail"].into_iter());
        assert_eq!(items.iter().map(|i| i.badge).collect::<Vec<_>>(), [2, 0, 2]);
        assert_eq!(title_count("(99+) x"), 99);
        assert_eq!(title_count("(draft) x"), 0);
    }

    #[test]
    fn dock_icons_grow_under_the_pointer_and_settle_further_out() {
        assert!((dock_scale(0., 36., 1.5) - 1.5).abs() < 1e-4);
        assert!((dock_scale(500., 36., 1.5) - 1.).abs() < 1e-4);
        let steps: Vec<f32> = (0..=90).map(|d| dock_scale(d as f32, 36., 1.5)).collect();
        assert!(steps.windows(2).all(|p| p[1] <= p[0] && p[0] - p[1] < 0.02));
    }

    #[test]
    fn names_are_readable() {
        assert_eq!(target_name(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), "Calculator");
        assert_eq!(target_name(r"C:\Windows\explorer.exe"), "Explorer");
        assert_eq!(target_name(r"C:\pins\Work mail.lnk"), "Work mail");
    }
}
