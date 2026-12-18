//! Bluetooth provider via `bluetoothctl`. Publishes `bluetooth.state`.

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

pub fn available() -> bool {
    run_cmd(&["bluetoothctl", "list"]).map(|o| !o.trim().is_empty()).unwrap_or(false)
}

pub fn powered() -> bool {
    run_cmd(&["bluetoothctl", "show"])
        .map(|o| o.lines().any(|l| l.contains("Powered: yes")))
        .unwrap_or(false)
}

pub fn connected_count() -> usize {
    run_cmd(&["bluetoothctl", "devices", "Connected"])
        .map(|o| o.lines().filter(|l| l.starts_with("Device")).count())
        .unwrap_or(0)
}

pub fn toggle_power() {
    let on = powered();
    let _ = Command::new("bluetoothctl")
        .args(["power", if on { "off" } else { "on" }])
        .output();
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let avail = available();
        let on = if avail { powered() } else { false };
        let connected = if on { connected_count() } else { 0 };
        publish(
            &mut client,
            "bluetooth.state",
            serde_json::json!({
                "available": avail,
                "enabled": on,
                "connected": connected,
                "icon": if !avail {
                    "bluetooth_disabled"
                } else if connected > 0 {
                    "bluetooth_connected"
                } else if on {
                    "bluetooth"
                } else {
                    "bluetooth_disabled"
                },
            }),
        );
        std::thread::sleep(Duration::from_secs(3));
    }
}
