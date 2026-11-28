use receiver::game_mode::GameMode;
use receiver::server::ReceiverServer;
use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let port: u16 = if args.len() > 1 && !args[1].starts_with('-') {
        args[1].parse().unwrap_or(8080)
    } else {
        8080
    };

    // Prompt user at startup: Single Player or Multiplayer
    let game_mode = GameMode::prompt_mode_from_user();

    let (server, _pairing_mgr, _controller_st, _virtual_pad) = ReceiverServer::new_with_mode(port, game_mode);

    if let Err(e) = server.run().await {
        eprintln!("[FATAL] Server terminated with error: {}", e);
    }

    Ok(())
}
