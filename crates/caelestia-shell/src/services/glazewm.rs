//! Event-driven GlazeWM 3.10.1 WebSocket listener with automatic reconnect
//! and outbound command queue (workspace click/scroll switching).

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use tungstenite::Message;

use crate::event_bus::EventSender;
use caelestia_core::glazewm::GlazeState;
use caelestia_core::state::ShellEvent;

#[derive(Clone)]
pub struct GlazeController {
    cmd_tx: Sender<String>,
}

impl GlazeController {
    pub fn send_command(&self, cmd: impl Into<String>) {
        let _ = self.cmd_tx.send(cmd.into());
    }

    pub fn focus_workspace(&self, name: &str) {
        self.send_command(format!("command focus --workspace {}", name));
    }

    pub fn focus_next_workspace(&self) {
        self.send_command("command focus --next-workspace");
    }

    pub fn focus_prev_workspace(&self) {
        self.send_command("command focus --prev-workspace");
    }
}

pub fn spawn_glazewm_service(ws_url: String, sender: EventSender) -> GlazeController {
    let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
    let ctl = GlazeController { cmd_tx };

    let sub_url = ws_url.clone();
    thread::Builder::new()
        .name("glazewm-sub".into())
        .spawn(move || run_glaze_sub_loop(&sub_url, sender))
        .ok();

    thread::Builder::new()
        .name("glazewm-cmd".into())
        .spawn(move || run_glaze_cmd_loop(&ws_url, cmd_rx))
        .ok();

    ctl
}

fn run_glaze_cmd_loop(ws_url: &str, cmd_rx: Receiver<String>) {
    // Blocks completely in kernel until the user clicks/scrolls a workspace!
    while let Ok(cmd) = cmd_rx.recv() {
        if let Ok((mut ws, _)) = tungstenite::connect(ws_url) {
            let _ = ws.send(Message::Text(cmd.into()));
            let _ = ws.close(None);
        }
    }
}

fn run_glaze_sub_loop(ws_url: &str, sender: EventSender) {
    let mut backoff_ms = 500u64;
    loop {
        match tungstenite::connect(ws_url) {
            Ok((mut ws, _)) => {
                backoff_ms = 500;
                // Zero read_timeout: blocks purely in OS kernel TCP recv (0.00% idle CPU!).
                let mut state = GlazeState::default();
                let _ = ws.send(Message::Text("query monitors".into()));
                let _ = ws.send(Message::Text("query focused".into()));
                let _ = ws.send(Message::Text(
                    "sub -e workspace_activated workspace_updated workspace_deactivated window_managed window_unmanaged focus_changed focused_container_moved monitor_added monitor_removed monitor_updated tiling_direction_changed".into(),
                ));

                loop {
                    match ws.read() {
                        Ok(Message::Text(txt)) => {
                            let s = txt.as_str();
                            if s.contains("\"event_subscription\"") {
                                let _ = ws.send(Message::Text("query monitors".into()));
                                let _ = ws.send(Message::Text("query focused".into()));
                            } else if s.contains("\"query monitors\"") {
                                if state.apply_monitors_query(s) {
                                    sender.send(ShellEvent::GlazeUpdated(state.clone()));
                                }
                            } else if s.contains("\"query focused\"") {
                                if state.apply_focused_query(s) {
                                    sender.send(ShellEvent::GlazeUpdated(state.clone()));
                                }
                            }
                        }
                        Ok(Message::Ping(p)) => {
                            let _ = ws.send(Message::Pong(p));
                        }
                        Ok(Message::Close(_)) | Err(_) => break,
                        Ok(_) => {}
                    }
                }

                let mut disc = GlazeState::default();
                disc.connected = false;
                sender.send(ShellEvent::GlazeUpdated(disc));
            }
            Err(_) => {}
        }

        thread::sleep(Duration::from_millis(backoff_ms));
        backoff_ms = (backoff_ms * 2).min(4000);
    }
}
