//! Pure GlazeWM 3.10.1 WebSocket JSON state reducer.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlazeWindow {
    pub id: String,
    pub handle: u64,
    pub title: String,
    pub process_name: String,
    pub class_name: String,
    pub has_focus: bool,
    pub is_fullscreen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlazeWorkspace {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub is_displayed: bool,
    pub has_focus: bool,
    pub window_count: usize,
    pub window_processes: Vec<String>,
    pub has_fullscreen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlazeMonitorState {
    pub device_name: String,
    pub has_focus: bool,
    pub workspaces: Vec<GlazeWorkspace>,
    pub active_workspace_name: String,
    pub active_workspace_idx: usize,
    pub has_fullscreen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlazeState {
    pub connected: bool,
    pub monitors: HashMap<String, GlazeMonitorState>,
    pub focused_window: Option<GlazeWindow>,
    pub tiling_direction: String,
}

impl GlazeState {
    /// Reduces a GlazeWM 3.10.1 `query monitors` response JSON into `GlazeState`.
    pub fn apply_monitors_query(&mut self, json: &str) -> bool {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
            return false;
        };
        let Some(monitors) = v["data"]["monitors"].as_array() else {
            return false;
        };

        let mut next_monitors = HashMap::new();
        let mut focused_win: Option<GlazeWindow> = None;

        for m in monitors {
            let dev = m["deviceName"].as_str().unwrap_or("").to_string();
            if dev.is_empty() {
                continue;
            }
            let mon_focus = m["hasFocus"].as_bool().unwrap_or(false);
            let mut workspaces = Vec::new();
            let mut active_ws_name = String::new();
            let mut active_ws_idx = 0usize;
            let mut mon_fs = false;

            if let Some(children) = m["children"].as_array() {
                for ws in children {
                    if ws["type"].as_str() != Some("workspace") {
                        continue;
                    }
                    let id = ws["id"].as_str().unwrap_or("").to_string();
                    let name = ws["name"].as_str().unwrap_or("").to_string();
                    let display_name = ws["displayName"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&name)
                        .to_string();
                    let is_displayed = ws["isDisplayed"].as_bool().unwrap_or(false);
                    let ws_focus = ws["hasFocus"].as_bool().unwrap_or(false);

                    let mut wins = Vec::new();
                    collect_windows(ws, &mut wins);

                    let ws_fs = wins.iter().any(|w| w.is_fullscreen);
                    if is_displayed && ws_fs {
                        mon_fs = true;
                    }
                    for w in &wins {
                        if w.has_focus {
                            focused_win = Some(w.clone());
                        }
                    }

                    let idx = workspaces.len();
                    if is_displayed {
                        active_ws_name = name.clone();
                        active_ws_idx = idx;
                    }
                    workspaces.push(GlazeWorkspace {
                        id,
                        name,
                        display_name,
                        is_displayed,
                        has_focus: ws_focus,
                        window_count: wins.len(),
                        window_processes: wins.into_iter().map(|w| w.process_name).collect(),
                        has_fullscreen: ws_fs,
                    });
                }
            }

            // Sort workspaces by display_name numerically when possible so 1,2,3,4 stay in order
            workspaces.sort_by_key(|w| {
                w.display_name.parse::<i32>().unwrap_or_else(|_| w.name.parse::<i32>().unwrap_or(999))
            });
            if let Some(pos) = workspaces.iter().position(|w| w.is_displayed) {
                active_ws_idx = pos;
                active_ws_name = workspaces[pos].name.clone();
            }

            next_monitors.insert(
                dev.clone(),
                GlazeMonitorState {
                    device_name: dev,
                    has_focus: mon_focus,
                    workspaces,
                    active_workspace_name: active_ws_name,
                    active_workspace_idx: active_ws_idx,
                    has_fullscreen: mon_fs,
                },
            );
        }

        self.connected = true;
        self.monitors = next_monitors;
        if focused_win.is_some() {
            self.focused_window = focused_win;
        }
        true
    }

    pub fn apply_focused_query(&mut self, json: &str) -> bool {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
            return false;
        };
        let f = &v["data"]["focused"];
        if f["type"].as_str() == Some("window") {
            self.focused_window = Some(parse_window(f));
            true
        } else {
            self.focused_window = None;
            true
        }
    }
}

fn collect_windows(node: &serde_json::Value, out: &mut Vec<GlazeWindow>) {
    if let Some(children) = node["children"].as_array() {
        for ch in children {
            match ch["type"].as_str() {
                Some("window") => out.push(parse_window(ch)),
                Some("split") | Some("workspace") => collect_windows(ch, out),
                _ => {}
            }
        }
    }
}

fn parse_window(w: &serde_json::Value) -> GlazeWindow {
    let state_type = w["state"]["type"].as_str().unwrap_or("");
    GlazeWindow {
        id: w["id"].as_str().unwrap_or("").to_string(),
        handle: w["handle"].as_u64().unwrap_or(0),
        title: w["title"].as_str().unwrap_or("").to_string(),
        process_name: w["processName"].as_str().unwrap_or("").to_string(),
        class_name: w["className"].as_str().unwrap_or("").to_string(),
        has_focus: w["hasFocus"].as_bool().unwrap_or(false),
        // MotionWM includes hidden windows. GlazeWM can omit isVisible.
        is_fullscreen: state_type == "fullscreen" && w["isVisible"].as_bool() != Some(false),
    }
}

/// Maps a Windows process name to an upstream Caelestia Material Symbols Rounded icon ligature.
pub fn app_category_icon(process_name: &str) -> &'static str {
    let p = process_name.to_lowercase();
    if p.contains("code") || p.contains("zed") || p.contains("cursor") || p.contains("t3") || p.contains("devenv") || p.contains("idea") || p.contains("antigravity") {
        "code"
    } else if p.contains("terminal") || p.contains("wezterm") || p.contains("alacritty") || p.contains("kitty") || p.contains("pwsh") || p.contains("cmd") || p.contains("tabby") {
        "terminal"
    } else if p.contains("chrome") || p.contains("firefox") || p.contains("zen") || p.contains("msedge") || p.contains("brave") || p.contains("arc") {
        "web"
    } else if p.contains("spotify") || p.contains("music") || p.contains("vlc") || p.contains("potplayer") || p.contains("mpv") {
        "music_note"
    } else if p.contains("chatgpt") || p.contains("claude") {
        "chat"
    } else if p.contains("discord") || p.contains("telegram") || p.contains("slack") || p.contains("teams") || p.contains("wechat") {
        "forum"
    } else if p.contains("explorer") || p.contains("files") || p.contains("everything") {
        "folder"
    } else if p.contains("steam") || p.contains("game") || p.contains("overwatch") || p.contains("league") || p.contains("starrail") {
        "sports_esports"
    } else if p.contains("obsidian") || p.contains("notion") || p.contains("onenote") {
        "edit_note"
    } else {
        "desktop_windows"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_fullscreen_window_does_not_hide_the_active_workspace() {
        let mut state = GlazeState::default();
        for (visibility, expected) in [(Some(false), false), (Some(true), true), (None, true)] {
            let mut window = serde_json::json!({"type":"window", "state":{"type":"fullscreen"}});
            if let Some(visible) = visibility {
                window["isVisible"] = visible.into();
            }
            let response = serde_json::json!({"data":{"monitors":[{
                "deviceName":"primary", "children":[
                    {"type":"workspace", "name":"1", "isDisplayed":false},
                    {"type":"workspace", "name":"2", "isDisplayed":true, "children":[
                        {"type":"window", "state":{"type":"tiling"}, "hasFocus":true},
                        window
                    ]}
                ]
            }]}});
            assert!(state.apply_monitors_query(&response.to_string()));
            let monitor = &state.monitors["primary"];
            assert_eq!(monitor.active_workspace_idx, 1);
            assert_eq!(monitor.has_fullscreen, expected);
        }
    }

    #[test]
    fn parses_real_glazewm_3_10_monitors_payload() {
        let sample = r#"{
          "messageType": "client_response",
          "data": {
            "monitors": [
              {
                "type": "monitor",
                "deviceName": "\\\\.\\DISPLAY2",
                "hasFocus": false,
                "children": [
                  {
                    "type": "workspace", "id": "w4", "name": "4", "displayName": "1",
                    "isDisplayed": true, "hasFocus": false,
                    "children": [
                      {"type":"window","id":"win1","handle":134350,"title":"Linkin Park","processName":"Spotify","className":"Chrome_WidgetWin_1","hasFocus":false,"state":{"type":"tiling"}}
                    ]
                  },
                  {
                    "type": "workspace", "id": "w5", "name": "5", "displayName": "2",
                    "isDisplayed": false, "hasFocus": false, "children": []
                  }
                ]
              },
              {
                "type": "monitor",
                "deviceName": "\\\\.\\DISPLAY1",
                "hasFocus": true,
                "children": [
                  {
                    "type": "workspace", "id": "w7", "name": "7", "displayName": "4",
                    "isDisplayed": true, "hasFocus": true,
                    "children": [
                      {"type":"window","id":"win2","handle":16056732,"title":"bar","processName":"T3 Code (Beta)","className":"Chrome_WidgetWin_1","hasFocus":true,"state":{"type":"tiling"}}
                    ]
                  },
                  {
                    "type": "workspace", "id": "w1", "name": "1", "displayName": "1",
                    "isDisplayed": false, "hasFocus": false, "children": []
                  }
                ]
              }
            ]
          }
        }"#;
        let mut st = GlazeState::default();
        assert!(st.apply_monitors_query(sample));
        assert!(st.connected);
        let d1 = &st.monitors["\\\\.\\DISPLAY1"];
        assert_eq!(d1.workspaces.len(), 2);
        assert_eq!(d1.workspaces[0].display_name, "1");
        assert_eq!(d1.workspaces[1].display_name, "4");
        assert_eq!(d1.active_workspace_idx, 1);
        assert_eq!(st.focused_window.as_ref().unwrap().process_name, "T3 Code (Beta)");
    }
}
