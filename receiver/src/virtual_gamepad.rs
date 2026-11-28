use crate::controller_state::ControllerState;
use crate::game_mode::GameMode;
use serde::Serialize;
use std::net::SocketAddr;
use std::thread::JoinHandle;
use tokio::sync::broadcast;
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};

#[derive(Debug, Clone, Serialize)]
pub struct SlotSnapshot {
    pub slot_id: u8,
    pub connected: bool,
    pub client_name: Option<String>,
    pub peer_addr: Option<String>,
    pub left_stick_x: f32,
    pub left_stick_y: f32,
    pub right_stick_x: f32,
    pub right_stick_y: f32,
    pub pressed_buttons: Vec<String>,
}

/// Represents an independent Player Slot (Player 1, Player 2, etc.)
pub struct GamepadSlot {
    pub slot_id: u8,
    pub target: Option<Xbox360Wired<Client>>,
    pub state: ControllerState,
    pub rumble_tx: broadcast::Sender<(u8, u8)>,
    pub _notification_thread: Option<JoinHandle<()>>,
    pub assigned_peer: Option<SocketAddr>,
    pub client_name: Option<String>,
}

impl GamepadSlot {
    pub fn new(slot_id: u8, target: Option<Xbox360Wired<Client>>, rumble_tx: broadcast::Sender<(u8, u8)>, notification_thread: Option<JoinHandle<()>>) -> Self {
        Self {
            slot_id,
            target,
            state: ControllerState::neutral(),
            rumble_tx,
            _notification_thread: notification_thread,
            assigned_peer: None,
            client_name: None,
        }
    }

    /// Resets the virtual gamepad slot inputs to neutral
    pub fn reset(&mut self) {
        self.state.reset();
        if let Some(target) = self.target.as_mut() {
            let report = XGamepad::default();
            let _ = target.update(&report);
        }
    }

    /// Dispatches input frame to Windows ViGEmBus driver for this slot
    pub fn update(&mut self, state: &ControllerState) {
        self.state = state.clone();

        let target = match self.target.as_mut() {
            Some(t) => t,
            None => return,
        };

        let mut report = XGamepad::default();

        // 1. Analog Sticks: [-1.0, 1.0] -> [-32768, 32767]
        report.thumb_lx = (state.left_stick_x * 32767.0).clamp(-32768.0, 32767.0) as i16;
        report.thumb_ly = (state.left_stick_y * 32767.0).clamp(-32768.0, 32767.0) as i16;
        report.thumb_rx = (state.right_stick_x * 32767.0).clamp(-32768.0, 32767.0) as i16;
        report.thumb_ry = (state.right_stick_y * 32767.0).clamp(-32768.0, 32767.0) as i16;

        // 2. Triggers: L2 / R2 (0 to 255)
        report.left_trigger = if state.is_pressed("L2") { 255 } else { 0 };
        report.right_trigger = if state.is_pressed("R2") { 255 } else { 0 };

        // 3. Digital Buttons bitmask
        let mut raw_mask: u16 = 0;
        if state.is_pressed("CROSS") { raw_mask |= XButtons::A; }
        if state.is_pressed("CIRCLE") { raw_mask |= XButtons::B; }
        if state.is_pressed("SQUARE") { raw_mask |= XButtons::X; }
        if state.is_pressed("TRIANGLE") { raw_mask |= XButtons::Y; }
        if state.is_pressed("L1") { raw_mask |= XButtons::LB; }
        if state.is_pressed("R1") { raw_mask |= XButtons::RB; }
        if state.is_pressed("L3") { raw_mask |= XButtons::LTHUMB; }
        if state.is_pressed("R3") { raw_mask |= XButtons::RTHUMB; }
        if state.is_pressed("DPAD_UP") { raw_mask |= XButtons::UP; }
        if state.is_pressed("DPAD_DOWN") { raw_mask |= XButtons::DOWN; }
        if state.is_pressed("DPAD_LEFT") { raw_mask |= XButtons::LEFT; }
        if state.is_pressed("DPAD_RIGHT") { raw_mask |= XButtons::RIGHT; }
        if state.is_pressed("OPTIONS") { raw_mask |= XButtons::START; }
        if state.is_pressed("SHARE") { raw_mask |= XButtons::BACK; }
        if state.is_pressed("GUIDE") { raw_mask |= XButtons::GUIDE; }

        report.buttons = XButtons { raw: raw_mask };
        let _ = target.update(&report);
    }
}

/// Manages multiple Windows ViGEmBus virtual gamepad backends (Player 1 to Player 4).
pub struct VirtualGamepadManager {
    slots: Vec<GamepadSlot>,
    game_mode: GameMode,
    is_active: bool,
}

impl VirtualGamepadManager {
    /// Default constructor: Initializes with Multiplayer mode
    pub fn new() -> Self {
        Self::new_with_mode(GameMode::Multiplayer)
    }

    /// Creates a manager configured for the given game mode (Single Player or Multiplayer).
    pub fn new_with_mode(game_mode: GameMode) -> Self {
        let (slots, driver_active) = Self::init_slots(game_mode);
        Self {
            slots,
            game_mode,
            is_active: driver_active,
        }
    }

    fn init_slots(game_mode: GameMode) -> (Vec<GamepadSlot>, bool) {
        let max_players = game_mode.max_players();
        let mut slots = Vec::with_capacity(max_players);
        let mut driver_active = false;

        match Client::connect() {
            Ok(client) => {
                driver_active = true;
                println!("[VIGEM] Connected to ViGEmBus driver. Initializing {} player slot(s)...", max_players);

                for i in 1..=max_players {
                    let (rumble_tx, _) = broadcast::channel(256);
                    let client_handle = match client.try_clone() {
                        Ok(c) => c,
                        Err(_) => match Client::connect() {
                            Ok(c) => c,
                            Err(e) => {
                                eprintln!("[VIGEM WARN] Could not allocate ViGEm client for slot {}: {}", i, e);
                                slots.push(GamepadSlot::new(i as u8, None, rumble_tx, None));
                                continue;
                            }
                        },
                    };
                    let mut target = Xbox360Wired::new(client_handle, TargetId::XBOX360_WIRED);

                    match target.plugin() {
                        Ok(_) => {
                            let _ = target.wait_ready();
                            println!("[VIGEM] Slot {}: Virtual Xbox 360 Controller plugged in (Player {}).", i, i);

                            let tx = rumble_tx.clone();
                            let slot_num = i;
                            let notification_thread = match target.request_notification() {
                                Ok(req) => {
                                    let handle = req.spawn_thread(move |_, data| {
                                        let _ = tx.send((data.large_motor, data.small_motor));
                                    });
                                    Some(handle)
                                }
                                Err(e) => {
                                    eprintln!("[VIGEM WARN] Slot {}: Could not hook rumble: {}", slot_num, e);
                                    None
                                }
                            };

                            slots.push(GamepadSlot::new(i as u8, Some(target), rumble_tx, notification_thread));
                        }
                        Err(e) => {
                            eprintln!("[VIGEM WARN] Slot {}: Failed to plug in virtual controller: {}", i, e);
                            slots.push(GamepadSlot::new(i as u8, None, rumble_tx, None));
                        }
                    }
                }
            }
            Err(e) => {
                println!("\n==================================================================");
                println!(" [VIGEM NOTE] ViGEmBus kernel driver not detected ({})", e);
                println!(" Windows games use ViGEmBus to recognize virtual controllers.");
                println!(" Download & install the ViGEmBus driver from:");
                println!(" https://github.com/nefarius/ViGEmBus/releases");
                println!(" (LAN Gamepad will still receive & validate all player network feeds)");
                println!("==================================================================\n");

                for i in 1..=max_players {
                    let (rumble_tx, _) = broadcast::channel(256);
                    slots.push(GamepadSlot::new(i as u8, None, rumble_tx, None));
                }
            }
        }

        (slots, driver_active)
    }

    /// Switches the game mode dynamically when no players are active.
    /// Unplugs existing virtual controllers and re-initializes slots for the new mode.
    /// Returns `true` if the mode was changed, `false` if already in that mode.
    pub fn set_mode(&mut self, game_mode: GameMode) -> bool {
        if self.game_mode == game_mode {
            return false;
        }

        for slot in &mut self.slots {
            if let Some(mut target) = slot.target.take() {
                let _ = target.unplug();
            }
        }
        self.slots.clear();

        let (slots, driver_active) = Self::init_slots(game_mode);
        self.slots = slots;
        self.game_mode = game_mode;
        self.is_active = driver_active;
        println!("[MODE] Switched to {}", game_mode.display_name());
        true
    }

    pub fn max_players(&self) -> usize {
        self.slots.len()
    }

    pub fn game_mode(&self) -> GameMode {
        self.game_mode
    }

    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// Attempts to allocate an available player slot (1..=max_players) for a connecting peer.
    /// Returns Some(slot_id) (1-indexed: 1 = P1, 2 = P2, etc.) or None if full.
    pub fn acquire_slot(&mut self, peer: SocketAddr, client_name: &str) -> Option<u8> {
        // If peer already holds a slot (reconnecting), maintain that assignment
        for slot in &mut self.slots {
            if slot.assigned_peer == Some(peer) {
                slot.client_name = Some(client_name.to_string());
                return Some(slot.slot_id);
            }
        }

        // Find first free slot
        for slot in &mut self.slots {
            if slot.assigned_peer.is_none() {
                slot.assigned_peer = Some(peer);
                slot.client_name = Some(client_name.to_string());
                println!("[SLOT] Assigned Player {} to '{}' ({})", slot.slot_id, client_name, peer);
                return Some(slot.slot_id);
            }
        }

        None
    }

    /// Releases a player slot when a client disconnects.
    pub fn release_slot(&mut self, peer: SocketAddr) -> Option<u8> {
        for slot in &mut self.slots {
            if slot.assigned_peer == Some(peer) {
                let slot_id = slot.slot_id;
                let name = slot.client_name.take().unwrap_or_else(|| "Unknown".to_string());
                slot.assigned_peer = None;
                slot.reset();
                println!("[SLOT] Released Player {} (was '{}' - {})", slot_id, name, peer);
                return Some(slot_id);
            }
        }
        None
    }

    /// Dispatches input state to the controller at the given slot (1..=max_players)
    pub fn update_slot(&mut self, slot_id: u8, state: &ControllerState) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.slot_id == slot_id) {
            slot.update(state);
        }
    }

    /// Neutralizes the controller state at the given slot
    pub fn reset_slot(&mut self, slot_id: u8) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.slot_id == slot_id) {
            slot.reset();
        }
    }

    /// Subscribes to force feedback / rumble notifications for a specific player slot
    pub fn subscribe_slot_rumble(&self, slot_id: u8) -> broadcast::Receiver<(u8, u8)> {
        if let Some(slot) = self.slots.iter().find(|s| s.slot_id == slot_id) {
            slot.rumble_tx.subscribe()
        } else {
            let (tx, _) = broadcast::channel(16);
            tx.subscribe()
        }
    }

    /// Backward compatibility helper for single-controller calls
    pub fn update(&mut self, state: &ControllerState) {
        self.update_slot(1, state);
    }

    /// Backward compatibility helper: resets all active slots
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            slot.reset();
        }
    }

    /// Backward compatibility helper: subscribes to Player 1 rumble
    pub fn subscribe_rumble(&self) -> broadcast::Receiver<(u8, u8)> {
        self.subscribe_slot_rumble(1)
    }

    /// Returns the number of currently active player connections
    pub fn active_player_count(&self) -> usize {
        self.slots.iter().filter(|s| s.assigned_peer.is_some()).count()
    }

    /// Returns a serializable snapshot of every player slot for the UI dashboard
    pub fn slot_snapshots(&self) -> Vec<SlotSnapshot> {
        self.slots
            .iter()
            .map(|s| {
                let mut buttons: Vec<String> = s.state.pressed_buttons.iter().cloned().collect();
                buttons.sort();
                SlotSnapshot {
                    slot_id: s.slot_id,
                    connected: s.assigned_peer.is_some(),
                    client_name: s.client_name.clone(),
                    peer_addr: s.assigned_peer.map(|p| p.to_string()),
                    left_stick_x: s.state.left_stick_x,
                    left_stick_y: s.state.left_stick_y,
                    right_stick_x: s.state.right_stick_x,
                    right_stick_y: s.state.right_stick_y,
                    pressed_buttons: buttons,
                }
            })
            .collect()
    }
}

impl Drop for VirtualGamepadManager {
    fn drop(&mut self) {
        for slot in &mut self.slots {
            if let Some(mut target) = slot.target.take() {
                let _ = target.unplug();
            }
        }
        println!("[VIGEM] All virtual controllers unplugged cleanly.");
    }
}
