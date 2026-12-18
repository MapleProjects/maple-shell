//! MPRIS provider: current media player state via `playerctl`.
//! Publishes `media.state` with title, artist, album, status, position and art.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn run(args: &[&str]) -> Option<String> {
    Command::new("playerctl")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn run_provider() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let status = run(&["status"]).unwrap_or_default();
        let playing = status == "Playing";

        if status.is_empty() {
            publish(
                &mut client,
                "media.state",
                serde_json::json!({ "active": false }),
            );
        } else {
            let title = run(&["metadata", "title"]).unwrap_or_default();
            let artist = run(&["metadata", "artist"]).unwrap_or_default();
            let album = run(&["metadata", "album"]).unwrap_or_default();
            let art = run(&["metadata", "mpris:artUrl"]).unwrap_or_default();
            let player = run(&["metadata", "--format", "{{playerName}}"]).unwrap_or_default();
            let position = run(&["position"])
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let length = run(&["metadata", "mpris:length"])
                .and_then(|s| s.parse::<f64>().ok())
                .map(|us| us / 1_000_000.0)
                .unwrap_or(0.0);

            publish(
                &mut client,
                "media.state",
                serde_json::json!({
                    "active": true,
                    "playing": playing,
                    "status": status,
                    "title": title,
                    "artist": artist,
                    "album": album,
                    "art": art,
                    "player": player,
                    "position": position,
                    "length": length,
                }),
            );
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Media control commands used by the mediaControls module.
pub fn play_pause() {
    let _ = Command::new("playerctl").arg("play-pause").output();
}

pub fn next() {
    let _ = Command::new("playerctl").arg("next").output();
}

pub fn previous() {
    let _ = Command::new("playerctl").arg("previous").output();
}
