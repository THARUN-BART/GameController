use crate::game_mode::GameMode;
use crate::pairing::PairingManager;
use crate::virtual_gamepad::{SlotSnapshot, VirtualGamepadManager};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

const DASHBOARD_HTML: &str = include_str!("dashboard.html");
const MAX_LOG_ENTRIES: usize = 40;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub time: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct EventLog {
    entries: VecDeque<LogEntry>,
}

impl EventLog {
    pub fn push(&mut self, message: impl Into<String>) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let h = (secs / 3600) % 24;
        let m = (secs / 60) % 60;
        let s = secs % 60;
        let time = format!("{:02}:{:02}:{:02}", h, m, s);

        if self.entries.len() >= MAX_LOG_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(LogEntry {
            time,
            message: message.into(),
        });
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.entries.iter().cloned().collect()
    }
}

#[derive(Serialize)]
struct DashboardState {
    server_name: String,
    host: String,
    ws_port: u16,
    pairing_token: String,
    token_remaining_secs: u64,
    qr_width: usize,
    qr_modules: Vec<u8>,
    game_mode: String,
    game_mode_display: String,
    vigem_active: bool,
    players: Vec<SlotSnapshot>,
    logs: Vec<LogEntry>,
}

#[derive(Deserialize)]
struct ModeRequest {
    mode: String,
}

#[derive(Serialize)]
struct ApiResponse {
    ok: bool,
    message: String,
}

/// Starts the embedded HTTP dashboard server on `127.0.0.1:<ui_port>`.
pub async fn run_ui_server(
    listener: TcpListener,
    pairing_manager: Arc<Mutex<PairingManager>>,
    virtual_gamepad: Arc<Mutex<VirtualGamepadManager>>,
    event_log: Arc<Mutex<EventLog>>,
) {
    loop {
        if let Ok((stream, _)) = listener.accept().await {
            let pairing = Arc::clone(&pairing_manager);
            let vpad = Arc::clone(&virtual_gamepad);
            let log = Arc::clone(&event_log);
            tokio::spawn(async move {
                handle_http_client(stream, pairing, vpad, log).await;
            });
        }
    }
}

/// Opens the local dashboard URL in the user's default browser on Windows.
pub fn open_browser(addr: SocketAddr) {
    let url = format!("http://127.0.0.1:{}", addr.port());
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .spawn();
    }
}

async fn handle_http_client(
    mut stream: TcpStream,
    pairing_manager: Arc<Mutex<PairingManager>>,
    virtual_gamepad: Arc<Mutex<VirtualGamepadManager>>,
    event_log: Arc<Mutex<EventLog>>,
) {
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf).await {
        Ok(n) if n > 0 => n,
        _ => return,
    };

    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let body = req_str.split("\r\n\r\n").nth(1).unwrap_or("");

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            send_response(&mut stream, "200 OK", "text/html; charset=utf-8", DASHBOARD_HTML).await;
        }
        ("GET", "/api/state") => {
            let state = build_state(&pairing_manager, &virtual_gamepad, &event_log).await;
            let json = serde_json::to_string(&state).unwrap_or_else(|_| "{}".to_string());
            send_response(&mut stream, "200 OK", "application/json", &json).await;
        }
        ("POST", "/api/mode") => {
            let parsed = serde_json::from_str::<ModeRequest>(body.trim());
            let target_mode = match parsed {
                Ok(req) => GameMode::parse_choice(&req.mode),
                Err(_) => None,
            };

            let (status, resp) = match target_mode {
                Some(mode) => {
                    let mut vpad = virtual_gamepad.lock().await;
                    if vpad.active_player_count() > 0 {
                        (
                            "409 Conflict",
                            ApiResponse {
                                ok: false,
                                message: "Disconnect active controllers before switching mode.".to_string(),
                            },
                        )
                    } else {
                        let changed = vpad.set_mode(mode);
                        drop(vpad);
                        if changed {
                            event_log
                                .lock()
                                .await
                                .push(format!("Mode switched to {} via UI", mode.display_name()));
                        }
                        (
                            "200 OK",
                            ApiResponse {
                                ok: true,
                                message: format!("Active mode: {}", mode.display_name()),
                            },
                        )
                    }
                }
                None => (
                    "400 Bad Request",
                    ApiResponse {
                        ok: false,
                        message: "Invalid mode. Use 'single' or 'multiplayer'.".to_string(),
                    },
                ),
            };

            let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
            send_response(&mut stream, status, "application/json", &json).await;
        }
        ("POST", "/api/refresh-token") => {
            {
                let mut mgr = pairing_manager.lock().await;
                mgr.refresh_token();
            }
            event_log
                .lock()
                .await
                .push("Pairing token & QR refreshed via UI".to_string());
            let json = serde_json::to_string(&ApiResponse {
                ok: true,
                message: "Pairing token refreshed".to_string(),
            })
            .unwrap();
            send_response(&mut stream, "200 OK", "application/json", &json).await;
        }
        _ => {
            send_response(&mut stream, "404 Not Found", "text/plain", "Not Found").await;
        }
    }
}

async fn build_state(
    pairing_manager: &Arc<Mutex<PairingManager>>,
    virtual_gamepad: &Arc<Mutex<VirtualGamepadManager>>,
    event_log: &Arc<Mutex<EventLog>>,
) -> DashboardState {
    let (server_name, host, ws_port, pairing_token, token_remaining_secs, qr_width, qr_modules) = {
        let mgr = pairing_manager.lock().await;
        let (w, mods) = mgr.qr_matrix().unwrap_or((0, Vec::new()));
        (
            mgr.server_name().to_string(),
            mgr.host().to_string(),
            mgr.port(),
            mgr.current_token().to_string(),
            mgr.remaining_seconds(),
            w,
            mods,
        )
    };

    let (game_mode, game_mode_display, vigem_active, players) = {
        let vpad = virtual_gamepad.lock().await;
        (
            vpad.game_mode().as_str().to_string(),
            vpad.game_mode().display_name().to_string(),
            vpad.is_active(),
            vpad.slot_snapshots(),
        )
    };

    let logs = event_log.lock().await.snapshot();

    DashboardState {
        server_name,
        host,
        ws_port,
        pairing_token,
        token_remaining_secs,
        qr_width,
        qr_modules,
        game_mode,
        game_mode_display,
        vigem_active,
        players,
        logs,
    }
}

async fn send_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        content_type,
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.flush().await;
}
