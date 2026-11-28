use crate::controller_state::ControllerState;
use crate::game_mode::GameMode;
use crate::pairing::PairingManager;
use crate::protocol::{ClientMessage, ServerMessage, PROTOCOL_VERSION};
use crate::ui_server::{self, EventLog};
use crate::virtual_gamepad::VirtualGamepadManager;
use futures_util::{SinkExt, StreamExt};
use local_ip_address::local_ip;
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio::time::{interval, timeout, Duration, MissedTickBehavior};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

pub struct ReceiverServer {
    pairing_manager: Arc<Mutex<PairingManager>>,
    controller_state: Arc<Mutex<ControllerState>>,
    virtual_gamepad: Arc<Mutex<VirtualGamepadManager>>,
    event_log: Arc<Mutex<EventLog>>,
    port: u16,
}

impl ReceiverServer {
    pub fn new(port: u16) -> (Self, Arc<Mutex<PairingManager>>, Arc<Mutex<ControllerState>>, Arc<Mutex<VirtualGamepadManager>>) {
        Self::new_with_mode(port, GameMode::Multiplayer)
    }

    pub fn new_with_mode(port: u16, game_mode: GameMode) -> (Self, Arc<Mutex<PairingManager>>, Arc<Mutex<ControllerState>>, Arc<Mutex<VirtualGamepadManager>>) {
        let host_ip = Self::discover_lan_ip();
        let pc_name = hostname::get()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|_| "Windows-PC".to_string());

        let pairing_mgr = Arc::new(Mutex::new(PairingManager::new(host_ip, port, pc_name)));
        let controller_st = Arc::new(Mutex::new(ControllerState::neutral()));
        let virtual_pad = Arc::new(Mutex::new(VirtualGamepadManager::new_with_mode(game_mode)));
        let event_log = Arc::new(Mutex::new(EventLog::default()));

        let server = Self {
            pairing_manager: Arc::clone(&pairing_mgr),
            controller_state: Arc::clone(&controller_st),
            virtual_gamepad: Arc::clone(&virtual_pad),
            event_log,
            port,
        };

        (server, pairing_mgr, controller_st, virtual_pad)
    }

    pub fn virtual_gamepad(&self) -> Arc<Mutex<VirtualGamepadManager>> {
        Arc::clone(&self.virtual_gamepad)
    }

    /// Discovers active local Wi-Fi / Ethernet LAN IPv4 address
    pub fn discover_lan_ip() -> String {
        match local_ip() {
            Ok(ip) => ip.to_string(),
            Err(e) => {
                eprintln!("[WARN] Could not automatically discover LAN IP: {}. Falling back to 127.0.0.1", e);
                "127.0.0.1".to_string()
            }
        }
    }

    pub fn pairing_manager(&self) -> Arc<Mutex<PairingManager>> {
        Arc::clone(&self.pairing_manager)
    }

    pub fn controller_state(&self) -> Arc<Mutex<ControllerState>> {
        Arc::clone(&self.controller_state)
    }

    pub async fn active_player_count(&self) -> usize {
        self.virtual_gamepad.lock().await.active_player_count()
    }

    pub async fn set_game_mode(&self, mode: GameMode) -> bool {
        let mut vpad = self.virtual_gamepad.lock().await;
        vpad.set_mode(mode)
    }

    pub fn event_log(&self) -> Arc<Mutex<EventLog>> {
        Arc::clone(&self.event_log)
    }

    /// Starts the WebSocket TCP server, embedded UI dashboard, and terminal QR display
    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error>> {
        let bind_addr: SocketAddr = format!("0.0.0.0:{}", self.port).parse()?;
        let listener = TcpListener::bind(bind_addr).await?;

        // Start embedded Web UI Dashboard on 127.0.0.1:(port + 1)
        let preferred_ui_port = self.port.saturating_add(1);
        let ui_listener = match TcpListener::bind(("127.0.0.1", preferred_ui_port)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
        };
        let ui_addr = ui_listener.local_addr()?;
        let ui_pairing = Arc::clone(&self.pairing_manager);
        let ui_vpad = Arc::clone(&self.virtual_gamepad);
        let ui_log = Arc::clone(&self.event_log);
        tokio::spawn(async move {
            ui_server::run_ui_server(ui_listener, ui_pairing, ui_vpad, ui_log).await;
        });

        self.event_log
            .lock()
            .await
            .push(format!("Receiver started on ws port {}", self.port));

        // Display the interactive PC pairing banner & terminal QR code
        self.display_pairing_screen().await?;

        println!("[UI] Web Dashboard: http://127.0.0.1:{}", ui_addr.port());
        println!("[SERVER] WebSocket server listening on {}", bind_addr);
        println!("[SERVER] Waiting for mobile gamepad to scan and connect...\n");

        ui_server::open_browser(ui_addr);

        self.run_on_listener(listener).await
    }

    /// Runs the accept loop on an already bound TcpListener (useful for testing and custom bindings).
    /// Also runs a 10-second controller activity check: if no controller is active and stdin is a
    /// terminal, prompts the user to choose Single Player or Multiplayer mode.
    pub async fn run_on_listener(&self, listener: TcpListener) -> Result<(), Box<dyn std::error::Error>> {
        const CONTROLLER_PING_INTERVAL_SECS: u64 = 10;

        let mut check_tick = interval(Duration::from_secs(CONTROLLER_PING_INTERVAL_SECS));
        check_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Consume the immediate first tick at t=0 so the first check happens after 10s
        check_tick.tick().await;

        let (mode_tx, mut mode_rx) = mpsc::channel::<Option<GameMode>>(1);
        let mut prompt_in_flight = false;

        loop {
            tokio::select! {
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, peer_addr)) => {
                            println!("[NETWORK] Incoming connection from: {}", peer_addr);
                            let pairing_mgr = Arc::clone(&self.pairing_manager);
                            let controller_st = Arc::clone(&self.controller_state);
                            let virtual_pad = Arc::clone(&self.virtual_gamepad);
                            let event_log = Arc::clone(&self.event_log);

                            tokio::spawn(async move {
                                Self::handle_connection(stream, peer_addr, pairing_mgr, controller_st, virtual_pad, event_log).await;
                            });
                        }
                        Err(e) => {
                            eprintln!("[ERROR] Error accepting connection: {}", e);
                            break;
                        }
                    }
                }

                _ = check_tick.tick() => {
                    let active_count = self.active_player_count().await;
                    if active_count > 0 {
                        let msg = format!("[PING] Controller active ({} player(s) connected).", active_count);
                        println!("{}", msg);
                        self.event_log.lock().await.push(msg);
                        continue;
                    }

                    println!("[PING] No controller active (10s check).");
                    self.event_log
                        .lock()
                        .await
                        .push("[PING] No controller active (10s check).".to_string());

                    // Refresh expired pairing token while idle so the QR code stays valid
                    {
                        let mut mgr = self.pairing_manager.lock().await;
                        if mgr.remaining_seconds() == 0 {
                            mgr.refresh_token();
                        }
                    }

                    if std::io::stdin().is_terminal() && !prompt_in_flight {
                        prompt_in_flight = true;
                        let current_mode = self.virtual_gamepad.lock().await.game_mode();
                        let tx = mode_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let choice = GameMode::prompt_idle_mode_choice(current_mode);
                            let _ = tx.blocking_send(choice);
                        });
                    }
                }

                Some(choice) = mode_rx.recv() => {
                    prompt_in_flight = false;
                    if let Some(new_mode) = choice {
                        if self.active_player_count().await == 0 {
                            let changed = self.set_game_mode(new_mode).await;
                            if changed {
                                let _ = self.display_pairing_screen().await;
                            } else {
                                println!("[MODE] Already running in {}.", new_mode.display_name());
                            }
                        } else {
                            println!("[MODE] Controller connected while prompting; keeping current mode.");
                        }
                    } else {
                        println!("[MODE] Keeping current mode.");
                    }
                }
            }
        }
        Ok(())
    }

    /// Prints a sleek ASCII terminal display with the rendered QR code and connection instructions
    pub async fn display_pairing_screen(&self) -> Result<(), Box<dyn std::error::Error>> {
        let mgr = self.pairing_manager.lock().await;
        let vpad = self.virtual_gamepad.lock().await;
        let qr_art = mgr.render_qr_terminal().map_err(|e| e)?;
        let host = mgr.host();
        let port = mgr.port();
        let name = mgr.server_name();
        let token = mgr.current_token();
        let remaining = mgr.remaining_seconds();

        println!("\n==================================================================");
        println!("               LAN GAMEPAD - WINDOWS RECEIVER                     ");
        println!("==================================================================");
        println!(" PC Name      : {}", name);
        println!(" LAN Address  : {}:{}", host, port);
        println!(" WebSocket URL: ws://{}:{}", host, port);
        println!(" Pairing Token: {} (Expires in {}s)", token, remaining);
        println!(" Game Mode    : {}", vpad.game_mode().display_name());
        println!(" Game Backend : {}", if vpad.is_active() { "Virtual Xbox 360 Controller(s) Active" } else { "Standalone Network Feed (ViGEmBus not active)" });
        println!("------------------------------------------------------------------");
        println!(" Scan the QR code below using the LAN Gamepad Android app:\n");

        // Print the high-contrast dense Unicode QR code directly into stdout
        for line in qr_art.lines() {
            println!("  {}", line);
        }

        println!("\n------------------------------------------------------------------");
        println!(" Press Ctrl+C in this terminal to stop the receiver.");
        println!("==================================================================\n");

        Ok(())
    }

    async fn handle_connection(
        stream: TcpStream,
        peer_addr: SocketAddr,
        pairing_mgr: Arc<Mutex<PairingManager>>,
        controller_st: Arc<Mutex<ControllerState>>,
        virtual_pad: Arc<Mutex<VirtualGamepadManager>>,
        event_log: Arc<Mutex<EventLog>>,
    ) {
        let ws_stream = match accept_async(stream).await {
            Ok(ws) => {
                println!("[WEBSOCKET] TCP handshake established with {}", peer_addr);
                ws
            }
            Err(e) => {
                eprintln!("[ERROR] WebSocket handshake failed with {}: {}", peer_addr, e);
                return;
            }
        };

        let (mut write, mut read) = ws_stream.split();

        // 1. Enforce Authenticated Pairing Handshake with a 10s timeout
        println!("[AUTH] Awaiting pairing credentials from {}...", peer_addr);
        let first_msg_res = timeout(Duration::from_secs(10), read.next()).await;

        let client_msg = match first_msg_res {
            Ok(Some(Ok(Message::Text(text)))) => {
                match serde_json::from_str::<ClientMessage>(&text) {
                    Ok(msg) => msg,
                    Err(e) => {
                        eprintln!("[AUTH] Invalid JSON from {}: {}", peer_addr, e);
                        let err_resp = ServerMessage::Error {
                            code: 400,
                            message: format!("Malformed request JSON: {}", e),
                        };
                        let _ = write.send(Message::Text(serde_json::to_string(&err_resp).unwrap().into())).await;
                        let _ = write.close().await;
                        return;
                    }
                }
            }
            Ok(Some(Ok(Message::Close(_)))) => {
                println!("[AUTH] Client {} closed connection before pairing.", peer_addr);
                return;
            }
            Ok(Some(Err(e))) => {
                eprintln!("[AUTH] WebSocket receive error from {}: {}", peer_addr, e);
                return;
            }
            Ok(None) => {
                println!("[AUTH] Stream ended before pairing from {}", peer_addr);
                return;
            }
            Err(_) => {
                eprintln!("[AUTH] Pairing handshake timed out (10s) for {}", peer_addr);
                let err_resp = ServerMessage::Error {
                    code: 408,
                    message: "Pairing handshake timed out".to_string(),
                };
                let _ = write.send(Message::Text(serde_json::to_string(&err_resp).unwrap().into())).await;
                let _ = write.close().await;
                return;
            }
            _ => {
                eprintln!("[AUTH] Non-text handshake message from {}", peer_addr);
                let _ = write.close().await;
                return;
            }
        };

        // 2. Validate Pairing Credentials
        let (client_name, slot_id) = match client_msg {
            ClientMessage::Pair { token, client_name, client_version } => {
                let mgr = pairing_mgr.lock().await;
                let server_name = mgr.server_name().to_string();

                if client_version != PROTOCOL_VERSION {
                    eprintln!(
                        "[AUTH] Protocol version mismatch from {}: got {}, expected {}",
                        peer_addr, client_version, PROTOCOL_VERSION
                    );
                    let rej = ServerMessage::PairAck {
                        success: false,
                        message: format!("Protocol version mismatch. Server requires v{}", PROTOCOL_VERSION),
                        server_name,
                        version: PROTOCOL_VERSION,
                        player_slot: None,
                        game_mode: None,
                    };
                    let _ = write.send(Message::Text(serde_json::to_string(&rej).unwrap().into())).await;
                    let _ = write.close().await;
                    return;
                }

                if let Err(err_reason) = mgr.validate_token(&token) {
                    eprintln!("[AUTH] Pairing rejected for {}: {}", peer_addr, err_reason);
                    let rej = ServerMessage::PairAck {
                        success: false,
                        message: err_reason.to_string(),
                        server_name,
                        version: PROTOCOL_VERSION,
                        player_slot: None,
                        game_mode: None,
                    };
                    let _ = write.send(Message::Text(serde_json::to_string(&rej).unwrap().into())).await;
                    let _ = write.close().await;
                    return;
                }

                // 2. Validate Pairing Credentials & Allocate Player Slot
                drop(mgr);
                let (slot_id, max_players, mode_str) = {
                    let mut vpad = virtual_pad.lock().await;
                    let slot = vpad.acquire_slot(peer_addr, &client_name);
                    let max_p = vpad.game_mode().max_players();
                    let m_str = vpad.game_mode().as_str();
                    (slot, max_p, m_str)
                };

                let slot_id = match slot_id {
                    Some(id) => id,
                    None => {
                        eprintln!(
                            "[AUTH] Rejected connection from {}: All {} player slot(s) are currently occupied.",
                            peer_addr, max_players
                        );
                        let rej = ServerMessage::PairAck {
                            success: false,
                            message: format!("Server is full. All {} player slot(s) are occupied.", max_players),
                            server_name,
                            version: PROTOCOL_VERSION,
                            player_slot: None,
                            game_mode: Some(mode_str.to_string()),
                        };
                        let _ = write.send(Message::Text(serde_json::to_string(&rej).unwrap().into())).await;
                        let _ = write.close().await;
                        return;
                    }
                };

                {
                    let mut mgr = pairing_mgr.lock().await;
                    mgr.acquire_session(peer_addr);
                }

                // Authentication Successful!
                println!(
                    "[AUTH] Client '{}' ({}) authenticated successfully as Player {} / {} ({})!",
                    client_name, peer_addr, slot_id, max_players, mode_str
                );
                event_log.lock().await.push(format!(
                    "Player {} paired: '{}' ({})",
                    slot_id, client_name, peer_addr
                ));
                let ack = ServerMessage::PairAck {
                    success: true,
                    message: format!("Pairing authenticated successfully as Player {}", slot_id),
                    server_name,
                    version: PROTOCOL_VERSION,
                    player_slot: Some(slot_id),
                    game_mode: Some(mode_str.to_string()),
                };
                if let Err(e) = write.send(Message::Text(serde_json::to_string(&ack).unwrap().into())).await {
                    eprintln!("[AUTH] Failed to send PairAck to {}: {}", peer_addr, e);
                    let mut vpad = virtual_pad.lock().await;
                    vpad.release_slot(peer_addr);
                    let mut mgr = pairing_mgr.lock().await;
                    mgr.release_session(peer_addr);
                    return;
                }
                (client_name, slot_id)
            }
            _ => {
                eprintln!("[AUTH] First message was not 'pair' from {}", peer_addr);
                let err_resp = ServerMessage::Error {
                    code: 401,
                    message: "First message must be pairing handshake ('pair')".to_string(),
                };
                let _ = write.send(Message::Text(serde_json::to_string(&err_resp).unwrap().into())).await;
                let _ = write.close().await;
                return;
            }
        };

        // 3. Authenticated Session Loop with Inactivity Watchdog & Force Feedback Rumble
        println!("[SESSION] Session active for Player {} ('{}' - {})", slot_id, client_name, peer_addr);

        let mut rumble_rx = {
            let vpad = virtual_pad.lock().await;
            vpad.subscribe_slot_rumble(slot_id)
        };

        let mut last_large: u8 = 0;
        let mut last_small: u8 = 0;
        let mut last_rumble_send = tokio::time::Instant::now();

        const WATCHDOG_TIMEOUT_SECS: u64 = 4;
        const PING_INTERVAL_SECS: u64 = 10;
        let mut inactive_watchdog_tripped = false;
        let sleep_timeout = tokio::time::sleep(Duration::from_secs(WATCHDOG_TIMEOUT_SECS));
        tokio::pin!(sleep_timeout);

        let mut ping_tick = interval(Duration::from_secs(PING_INTERVAL_SECS));
        ping_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        ping_tick.tick().await;
        let mut last_client_activity = tokio::time::Instant::now();
        let mut awaiting_pong = false;

        loop {
            tokio::select! {
                // Every 10s check if the controller connection is still alive; send WebSocket Ping if idle
                _ = ping_tick.tick() => {
                    if last_client_activity.elapsed() >= Duration::from_secs(PING_INTERVAL_SECS) {
                        if awaiting_pong {
                            println!(
                                "[PING] Player {} ('{}' - {}) did not respond within {}s. Disconnecting dead controller.",
                                slot_id, client_name, peer_addr, PING_INTERVAL_SECS
                            );
                            break;
                        }
                        if let Err(e) = write.send(Message::Ping(Vec::new().into())).await {
                            eprintln!("[PING] Failed to send ping to Player {} ({}): {}", slot_id, peer_addr, e);
                            break;
                        }
                        awaiting_pong = true;
                    } else {
                        awaiting_pong = false;
                    }
                }

                // Incoming game force feedback / rumble notification from PC game via ViGEmBus
                rumble_item = rumble_rx.recv() => {
                    match rumble_item {
                        Ok((large, small)) => {
                            let changed = (large as i16 - last_large as i16).abs() >= 8
                                || (small as i16 - last_small as i16).abs() >= 8
                                || (large == 0 && small == 0 && (last_large != 0 || last_small != 0))
                                || (last_large == 0 && last_small == 0 && (large != 0 || small != 0));
                            let keepalive = (large > 0 || small > 0) && last_rumble_send.elapsed() >= Duration::from_millis(250);

                            if changed || keepalive {
                                last_large = large;
                                last_small = small;
                                last_rumble_send = tokio::time::Instant::now();

                                println!("[RUMBLE] Player {} force feedback -> Phone: large={}, small={}", slot_id, large, small);
                                let rumble_msg = ServerMessage::Rumble { large, small };
                                if let Ok(json) = serde_json::to_string(&rumble_msg) {
                                    if let Err(e) = write.send(Message::Text(json.into())).await {
                                        eprintln!("[RUMBLE] Failed to send rumble packet to {}: {}", peer_addr, e);
                                        break;
                                    }
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            eprintln!("[RUMBLE] Warning: Receiver lagged for Player {}, skipped {} rumble frames", slot_id, skipped);
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            break;
                        }
                    }
                }

                // Inactivity watchdog timeout triggered after 4s without client messages
                () = &mut sleep_timeout => {
                    if !inactive_watchdog_tripped {
                        println!(
                            "[WATCHDOG] Inactive for >{}s from Player {} ('{}' - {}): Neutralized for game safety.",
                            WATCHDOG_TIMEOUT_SECS, slot_id, client_name, peer_addr
                        );
                        let mut state = controller_st.lock().await;
                        state.reset();
                        let mut vpad = virtual_pad.lock().await;
                        vpad.reset_slot(slot_id);
                        inactive_watchdog_tripped = true;
                    }
                    sleep_timeout.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(WATCHDOG_TIMEOUT_SECS));
                }

                // Incoming client messages
                next_item = read.next() => {
                    match next_item {
                        None => {
                            println!("[SESSION] Client stream ended for Player {} ('{}' - {})", slot_id, client_name, peer_addr);
                            break;
                        }
                        Some(Ok(Message::Text(text))) => {
                            // Reset watchdog & ping liveness on any valid packet from the mobile client
                            last_client_activity = tokio::time::Instant::now();
                            awaiting_pong = false;
                            inactive_watchdog_tripped = false;
                            sleep_timeout.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(WATCHDOG_TIMEOUT_SECS));

                            match serde_json::from_str::<ClientMessage>(&text) {
                                Ok(ClientMessage::Ping { ts }) => {
                                    let now_ms = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_millis() as u64;
                                    let pong = ServerMessage::Pong {
                                        client_ts: ts,
                                        server_ts: now_ms,
                                    };
                                    if let Ok(json) = serde_json::to_string(&pong) {
                                        if let Err(e) = write.send(Message::Text(json.into())).await {
                                            eprintln!("[WEBSOCKET] Failed to send Pong to {}: {}", peer_addr, e);
                                            break;
                                        }
                                    }
                                }
                                Ok(ClientMessage::Input {
                                    seq,
                                    ts,
                                    left_stick,
                                    right_stick,
                                    buttons,
                                }) => {
                                    let left_x = left_stick.as_ref().map(|s| s.x);
                                    let left_y = left_stick.as_ref().map(|s| s.y);
                                    let right_x = right_stick.as_ref().map(|s| s.x);
                                    let right_y = right_stick.as_ref().map(|s| s.y);

                                    let mut state = controller_st.lock().await;
                                    let accepted = state.apply_input(
                                        seq,
                                        ts,
                                        left_x,
                                        left_y,
                                        right_x,
                                        right_y,
                                        &buttons,
                                    );

                                    if accepted {
                                        let mut vpad = virtual_pad.lock().await;
                                        vpad.update_slot(slot_id, &state);

                                        if seq % 240 == 0 && seq > 0 {
                                            println!(
                                                "[INPUT] Player {} Packet #{} from '{}': buttons={:?}, L=({:.2},{:.2}), R=({:.2},{:.2})",
                                                slot_id,
                                                seq,
                                                client_name,
                                                state.pressed_buttons,
                                                state.left_stick_x,
                                                state.left_stick_y,
                                                state.right_stick_x,
                                                state.right_stick_y
                                            );
                                        }
                                    }
                                }
                                Ok(ClientMessage::Disconnect { reason }) => {
                                    println!(
                                        "[SESSION] Player {} ('{}' - {}) disconnected intentionally: {:?}",
                                        slot_id, client_name, peer_addr, reason
                                    );
                                    break;
                                }
                                Ok(ClientMessage::Pair { .. }) => {
                                    // Already paired; respond with ack
                                    let mgr = pairing_mgr.lock().await;
                                    let ack = ServerMessage::PairAck {
                                        success: true,
                                        message: "Already authenticated".to_string(),
                                        server_name: mgr.server_name().to_string(),
                                        version: PROTOCOL_VERSION,
                                        player_slot: Some(slot_id),
                                        game_mode: None,
                                    };
                                    let _ = write.send(Message::Text(serde_json::to_string(&ack).unwrap().into())).await;
                                }
                                Err(e) => {
                                    eprintln!("[SESSION] Invalid message format from {}: {}", peer_addr, e);
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) => {
                            println!("[SESSION] Player {} ('{}' - {}) disconnected cleanly.", slot_id, client_name, peer_addr);
                            break;
                        }
                        Some(Ok(Message::Pong(_))) | Some(Ok(Message::Ping(_))) => {
                            last_client_activity = tokio::time::Instant::now();
                            awaiting_pong = false;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            eprintln!("[SESSION] Connection error with Player {} ('{}' - {}): {}", slot_id, client_name, peer_addr, e);
                            break;
                        }
                    }
                }
            }
        }

        // 4. Safety Guarantee & Session Cleanup
        {
            let mut vpad = virtual_pad.lock().await;
            vpad.release_slot(peer_addr);
        }
        let should_neutralize = {
            let mut mgr = pairing_mgr.lock().await;
            mgr.release_session(peer_addr);
            !mgr.is_session_active()
        };

        if should_neutralize {
            let mut state = controller_st.lock().await;
            state.reset();
        }
        println!(
            "[CONTROLLER] Player {} slot released for '{}' ({}).",
            slot_id, client_name, peer_addr
        );
        event_log.lock().await.push(format!(
            "Player {} disconnected: '{}' ({})",
            slot_id, client_name, peer_addr
        ));
    }
}
