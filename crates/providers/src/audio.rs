//! Audio provider: sink/source state via `wpctl` (PipeWire) with `pactl`
//! fallback. Publishes `audio.state` and accepts `audio.set_volume`,
//! `audio.toggle_mute` commands from the bus.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn run_cmd(args: &[&str]) -> Option<String> {
    Command::new(args[0])
        .args(&args[1..])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

/// Parse `wpctl get-volume @DEFAULT_AUDIO_SINK@` -> "Volume: 0.65 [MUTED]"
fn parse_wpctl_volume(out: &str) -> (f64, bool) {
    let muted = out.contains("MUTED");
    let vol = out
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    (vol, muted)
}

fn sink_state() -> (f64, bool) {
    if let Some(out) = run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]) {
        return parse_wpctl_volume(&out);
    }
    // pactl fallback
    let vol = run_cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"])
        .and_then(|o| {
            o.split('%')
                .next()
                .and_then(|s| s.split_whitespace().last())
                .and_then(|v| v.parse::<f64>().ok())
        })
        .map(|p| p / 100.0)
        .unwrap_or(0.0);
    let muted = run_cmd(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"])
        .map(|o| o.contains("yes"))
        .unwrap_or(false);
    (vol, muted)
}

fn source_muted() -> bool {
    run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .map(|o| o.contains("MUTED"))
        .unwrap_or(false)
}

pub fn set_volume(delta: f64) {
    let (cur, _) = sink_state();
    let next = (cur + delta).clamp(0.0, 1.5);
    let _ = Command::new("wpctl")
        .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{next:.2}")])
        .output();
}

pub fn toggle_mute() {
    let _ = Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        .output();
}

pub fn toggle_mic_mute() {
    let _ = Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
        .output();
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let (volume, muted) = sink_state();
        let mic_muted = source_muted();
        publish(
            &mut client,
            "audio.state",
            serde_json::json!({
                "volume": volume,
                "muted": muted,
                "mic_muted": mic_muted,
            }),
        );
        std::thread::sleep(Duration::from_millis(1500));
    }
}
