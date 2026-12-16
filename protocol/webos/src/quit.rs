//! Asking the PC to close the running game (`/cancel`), shared by both ways out:
//! ending a stream from the Control Center (`stream::stop`) and closing it from the PC
//! list after a disconnect (`hosts::quit_app`). Both used to live separately, and only
//! the list one reported its failure: the in-stream one sent a single `/cancel`, ignored
//! a declined answer and left failures in the log, which is exactly how "Quit game" could
//! leave the game open on the PC with nothing on screen.

use std::time::{Duration, Instant};

use nightjar_core::http::HostClient;

/// Asks the PC to close the running game and verifies it actually closed.
///
/// `HostClient::cancel` answers `Ok(false)` when the host declines, and reports a 599 when
/// its follow-up serverinfo still shows a game running. Both happen in practice right after
/// the stream stops: Sunshine can still be tearing the RTSP session down when `/cancel`
/// arrives, and its state can stay `BUSY` for a moment after the game starts exiting. So a
/// declined or still-running answer is retried once, and a 599 is only final after polling
/// serverinfo for a few seconds. `/cancel` itself has no read timeout (the game may take a
/// while to exit), so the whole attempt is bounded here instead: after 60 s the in-flight
/// request is aborted through the client's canceller, which frees the caller (and the stop
/// gate, for the in-stream path) and lets a later reconnect or quit try again instead of
/// hanging forever.
pub fn quit_app(client: HostClient) -> Result<(), String> {
    let client = std::sync::Arc::new(client);
    let worker = std::sync::Arc::clone(&client);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("quit-game".into())
        .spawn(move || {
            let _ = tx.send(quit_game(&worker));
        })
        .map_err(|e| format!("Could not start the quit request: {e}"))?;
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            client.cancel_pending_requests();
            Err("The PC did not answer while closing the game. It may still be open: try closing it again from the PC list.".to_owned())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("The quit request ended without an answer. The game may still be open on the PC.".to_owned())
        }
    }
}

fn quit_game(client: &HostClient) -> Result<(), String> {
    for attempt in 0..2 {
        match client.cancel() {
            Ok(true) => return Ok(()),
            Ok(false) => {
                // Declined: the first try can race the RTSP teardown, so wait a moment
                // and try once more before telling the user the PC refused.
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                return Err("The PC did not close the game.".to_owned());
            }
            Err(e) => {
                // 599 means `/cancel` said yes but serverinfo still showed a game: the
                // game may just be exiting. Poll briefly before calling it a failure.
                if e.http_status() == Some(599) && game_closed(client) {
                    return Ok(());
                }
                if e.http_status() == Some(599) {
                    return Err(
                        "The game is still running on the PC after asking it to close.".into(),
                    );
                }
                return Err(e.to_string());
            }
        }
    }
    Err("The PC did not close the game.".to_owned())
}

/// Polls serverinfo for up to ~5 s for the PC to stop reporting a running game.
fn game_closed(client: &HostClient) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match client.server_info(true) {
            Ok(info) if info.current_game == 0 => return true,
            Ok(_) => {}
            Err(_) => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
