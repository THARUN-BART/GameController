<p align="center">
  <img src="assets/game_icon.jpg" alt="LAN Gamepad Logo" width="140" />
</p>

<h1 align="center">LAN Gamepad</h1>

<p align="center">
  Turn your Android/mobile device into a low-latency wireless Xbox 360 / PlayStation-style PC game controller over local Wi-Fi.
</p>

---

## Features

- **Instant QR Pairing** — Scan the QR code displayed by the Windows receiver (in the terminal or the Web Dashboard) to connect over WebSocket (`ws://<lan-ip>:8080`).
- **Single Player & Multiplayer (1–4 Players)** — Emulate 1 virtual Xbox 360 controller in Single Player mode or up to 4 simultaneous controllers (`P1`–`P4`) in Multiplayer mode via **ViGEmBus**.
- **Receiver Web Dashboard UI** — Auto-opens a dark gaming dashboard at `http://127.0.0.1:8081` showing the scannable QR code, mode switcher, paired devices with live dual-stick & button visualizers, and activity logs.
- **10s Connection Ping & Safety Watchdog** — Checks controller liveness every 10 seconds, lets you switch between Single Player and Multiplayer when idle, and neutralizes inputs after 4 seconds of inactivity.
- **Haptic Rumble Feedback** — Forwards force-feedback motor events from PC games back to your phone.
- **Customizable Layouts** — Switch between PlayStation (`△ ○ ✕ □`) and Xbox (`ABXY`) styles, resize/reposition controls, and save custom layout profiles.
- **Auto-Reconnect** — Automatically recovers the WebSocket session when returning to the app.

---

## Project Structure

```text
game_controller/
├── assets/
│   └── game_icon.jpg          # App logo
├── lib/                       # Flutter mobile controller app
│   ├── models/                # ConnectionInfo, ControllerState, LayoutProfile, QrPayload
│   ├── pages/                 # HomeScreen, QrScannerScreen, ControllerScreen
│   ├── providers/             # Riverpod state notifiers
│   ├── services/              # WebSocketService, HapticService, ProfileStorageService
│   └── widgets/               # Joysticks, D-Pad, ActionButtons, ConnectionIndicator
├── receiver/                  # Rust Windows receiver & ViGEmBus backend
│   ├── src/
│   │   ├── main.rs            # CLI entrypoint
│   │   ├── server.rs          # WebSocket server, auth, 10s ping & watchdog
│   │   ├── ui_server.rs       # Embedded HTTP dashboard server
│   │   ├── dashboard.html     # Receiver Web Dashboard UI
│   │   ├── virtual_gamepad.rs # ViGEmBus multi-slot Xbox 360 controller manager
│   │   ├── pairing.rs         # QR payload & token management
│   │   ├── controller_state.rs# Input validation & button canonicalization
│   │   └── game_mode.rs       # Single Player / Multiplayer mode configuration
│   └── tests/                 # Rust integration tests
└── test/                      # Flutter unit & widget tests
```

---

## Prerequisites

- **Windows PC:**
  - [ViGEmBus Driver](https://github.com/nefarius/ViGEmBus/releases) (for virtual Xbox 360 controller emulation; without it, the receiver still runs in network-only mode)
  - [Rust toolchain](https://rustup.rs/) (to build/run `receiver`)
- **Mobile App:**
  - [Flutter SDK](https://docs.flutter.dev/get-started/install)

---

## Getting Started

### 1. Start the Windows Receiver

```powershell
cd receiver
cargo run --release
```

Or use the included helper script from the repository root:

```powershell
.\run_receiver.ps1
```

Once started:
- Select **Single Player** or **Multiplayer** in the terminal.
- The **Web Dashboard** opens automatically at `http://127.0.0.1:8081` (or scan the QR code printed in the terminal).

### 2. Run the Flutter Mobile App

```powershell
flutter pub get
flutter run
```

Tap **Scan QR Code** on the phone, scan the PC receiver's QR code, and start playing!

---

## Running Tests

```powershell
# Flutter tests
flutter test

# Rust receiver tests
cargo test --manifest-path receiver\Cargo.toml
```
