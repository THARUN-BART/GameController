use serde::{Deserialize, Serialize};
use std::env;
use std::io::{self, IsTerminal, Write};

/// ==============================================================================
/// GAME MODE LOGIC CONFIGURATION
/// ==============================================================================
/// You can customize or extend game modes here (e.g., change maximum players,
/// add specific player limits, or add new game modes like 2-Player Co-op).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    /// 1 Controller only (Phone 1 holds exclusive session)
    SinglePlayer,
    /// Up to 4 Controllers simultaneously (Phone 1 = P1, Phone 2 = P2, etc.)
    Multiplayer,
}

impl GameMode {
    /// Maximum simultaneous virtual gamepads allowed for this mode.
    /// Modify this return value if you wish to allow 2, 3, or more players.
    pub fn max_players(&self) -> usize {
        match self {
            GameMode::SinglePlayer => 1,
            GameMode::Multiplayer => 4,
        }
    }

    /// Machine-readable identifier sent to the mobile client in PairAck.
    pub fn as_str(&self) -> &'static str {
        match self {
            GameMode::SinglePlayer => "single",
            GameMode::Multiplayer => "multiplayer",
        }
    }

    /// User-friendly label displayed in the receiver console.
    pub fn display_name(&self) -> &'static str {
        match self {
            GameMode::SinglePlayer => "Single Player (1 Gamepad, 1 Phone)",
            GameMode::Multiplayer => "Multiplayer (Up to 4 Gamepads, P1 to P4)",
        }
    }

    /// Parses a user's menu choice ("1"/"single" or "2"/"multiplayer").
    /// Returns `None` for empty or unrecognized input.
    pub fn parse_choice(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed == "1"
            || trimmed.eq_ignore_ascii_case("s")
            || trimmed.eq_ignore_ascii_case("single")
        {
            Some(GameMode::SinglePlayer)
        } else if trimmed == "2"
            || trimmed.eq_ignore_ascii_case("m")
            || trimmed.eq_ignore_ascii_case("multi")
            || trimmed.eq_ignore_ascii_case("multiplayer")
        {
            Some(GameMode::Multiplayer)
        } else {
            None
        }
    }

    /// Prompts the user on stdin to choose Single Player or Multiplayer when idle.
    /// Returns `Some(GameMode)` if the user selected a mode, or `None` to keep current.
    pub fn prompt_idle_mode_choice(current: GameMode) -> Option<Self> {
        println!("\n------------------------------------------------------------------");
        println!(" [PING] No controller active. Select Game Mode:");
        println!(" [1] Single Player  - 1 Controller");
        println!(" [2] Multiplayer    - Up to 4 Controllers");
        println!(" Current mode: {}", current.display_name());
        print!(" Choose [1 or 2] (Press Enter to keep current): ");
        let _ = io::stdout().flush();

        let mut input = String::new();
        if io::stdin().read_line(&mut input).is_ok() {
            return Self::parse_choice(&input);
        }
        None
    }

    /// Interactive prompt asking the user at startup whether they want Single or Multiplayer.
    ///
    /// How it works:
    /// 1. Checks command line args: `--mode single`, `--mode multi`, `-m 1`, `-m 2`.
    /// 2. If running interactively in a terminal, prompts the user to press [1] or [2].
    /// 3. If running non-interactively (e.g., tests, background task), defaults to Multiplayer.
    pub fn prompt_mode_from_user() -> Self {
        // 1. Check CLI arguments first
        for arg in env::args() {
            let lower = arg.to_lowercase();
            if lower == "--single" || lower == "-s" || lower == "--mode=single" {
                println!("[MODE] Selected via CLI argument: Single Player Mode");
                return GameMode::SinglePlayer;
            }
            if lower == "--multi" || lower == "-m" || lower == "--mode=multi" {
                println!("[MODE] Selected via CLI argument: Multiplayer Mode");
                return GameMode::Multiplayer;
            }
        }

        // 2. If stdin is not a terminal (e.g., automated test runner or piped input), default cleanly
        if !io::stdin().is_terminal() {
            return GameMode::Multiplayer;
        }

        // 3. Interactive prompt in terminal
        println!("\n==================================================================");
        println!("               LAN GAMEPAD - MODE SELECTION                       ");
        println!("==================================================================");
        println!(" [1] Single Player  - 1 Controller (Strict single-device lock)");
        println!(" [2] Multiplayer    - Up to 4 Controllers (P1, P2, P3, P4) [Default]");
        println!("------------------------------------------------------------------");
        print!(" Select Game Mode [1 or 2] (Press Enter for [2]): ");
        let _ = io::stdout().flush();

        let mut input = String::new();
        if io::stdin().read_line(&mut input).is_ok() {
            let trimmed = input.trim();
            if trimmed == "1" || trimmed.eq_ignore_ascii_case("s") || trimmed.eq_ignore_ascii_case("single") {
                println!(">> Activated: Single Player Mode (1 Controller)\n");
                return GameMode::SinglePlayer;
            }
        }

        println!(">> Activated: Multiplayer Mode (Up to 4 Controllers)\n");
        GameMode::Multiplayer
    }
}
