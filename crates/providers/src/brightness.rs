//! Brightness provider: reads and writes the backlight via `brightnessctl`.
//! Publishes `brightness.state` with `{percent}`.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn read_percent() -> Option<u8> {
    let cur = Command::new("brightnessctl").arg("g").output().ok()?;
    let max = Command::new("brightnessctl").arg("m").output().ok()?;
    let cur: f64 = String::from_utf8_lossy(&cur.stdout).trim().parse().ok()?;
    let max: f64 = String::from_utf8_lossy(&max.stdout).trim().parse().ok()?;
    if max <= 0.0 {
        return None;
    }
    Some(((cur / max) * 100.0).round().clamp(0.0, 100.0) as u8)
}

pub fn set_percent(pct: u8) {
    let _ = Command::new("brightnessctl")
        .args(["set", &format!("{}%", pct.min(100))])
        .output();
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let percent = read_percent();
        publish(
            &mut client,
            "brightness.state",
            serde_json::json!({
                "available": percent.is_some(),
                "percent": percent,
            }),
        );
        std::thread::sleep(Duration::from_secs(3));
    }
}
