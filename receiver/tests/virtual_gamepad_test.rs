use receiver::controller_state::ControllerState;
use receiver::game_mode::GameMode;
use receiver::virtual_gamepad::VirtualGamepadManager;

#[test]
fn test_virtual_gamepad_lifecycle_and_update() {
    let mut manager = VirtualGamepadManager::new();

    // Verify it initializes without panic (either active if driver installed or graceful fallback)
    let _active = manager.is_active();

    // Feed a state with deflected sticks and pressed buttons
    let mut state = ControllerState::neutral();
    state.set_left_stick(0.75, -0.75);
    state.set_right_stick(-0.5, 0.5);
    state.press_button("CROSS".to_string());
    state.press_button("R1".to_string());
    state.press_button("L2".to_string());

    // Update virtual gamepad target
    manager.update(&state);

    // Reset virtual gamepad
    manager.reset();
}

#[test]
fn test_mode_switching_between_single_and_multiplayer() {
    let mut manager = VirtualGamepadManager::new_with_mode(GameMode::Multiplayer);
    assert_eq!(manager.game_mode(), GameMode::Multiplayer);
    assert_eq!(manager.max_players(), 4);

    // Switching to same mode is a no-op
    assert!(!manager.set_mode(GameMode::Multiplayer));

    // Switch to SinglePlayer
    assert!(manager.set_mode(GameMode::SinglePlayer));
    assert_eq!(manager.game_mode(), GameMode::SinglePlayer);
    assert_eq!(manager.max_players(), 1);

    // Switch back to Multiplayer
    assert!(manager.set_mode(GameMode::Multiplayer));
    assert_eq!(manager.game_mode(), GameMode::Multiplayer);
    assert_eq!(manager.max_players(), 4);
}
