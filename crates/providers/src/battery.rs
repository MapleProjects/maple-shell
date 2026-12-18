//! Battery provider via `/sys/class/power_supply` (no subprocesses).
//! Publishes `battery.state`.

use crate::publish;
use maple_ipc::Client;
use std::time::Duration;

fn read_battery() -> Option<(u8, bool, u32)> {
    let base = std::path::Path::new("/sys/class/power_supply");
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("BAT") {
            continue;
        }
        let capacity: u8 = std::fs::read_to_string(path.join("capacity"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let status = std::fs::read_to_string(path.join("status")).unwrap_or_default();
        let charging = status.trim().eq_ignore_ascii_case("Charging");
        // Energy in µWh, power in µW -> minutes remaining.
        let minutes = std::fs::read_to_string(path.join("energy_now"))
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .and_then(|now| {
                std::fs::read_to_string(path.join("power_now"))
                    .ok()
                    .and_then(|p| p.trim().parse::<u64>().ok())
                    .filter(|p| *p > 0)
                    .map(|power| ((now as f64 / power as f64) * 60.0) as u32)
            })
            .unwrap_or(0);
        return Some((capacity, charging, minutes));
    }
    None
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let state = read_battery();
        publish(
            &mut client,
            "battery.state",
            serde_json::json!({
                "present": state.is_some(),
                "percent": state.map(|s| s.0),
                "charging": state.map(|s| s.1),
                "minutes": state.map(|s| s.2),
            }),
        );
        std::thread::sleep(Duration::from_secs(20));
    }
}
