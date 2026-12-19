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

/// Start a discovery session. `bluetoothctl scan on` blocks, so it runs
/// detached; BlueZ keeps scanning until `scan off` or the process dies.
pub fn start_scan() {
    let _ = Command::new("bluetoothctl")
        .args(["--timeout", "30", "scan", "on"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// One device as reported by `bluetoothctl devices`.
#[derive(Debug, Clone)]
pub struct Device {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

/// Parse `bluetoothctl devices` output:
/// `Device AA:BB:CC:DD:EE:FF Some Name`
fn parse_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("Device ")?;
            let (mac, name) = rest.split_once(' ')?;
            if mac.len() != 17 {
                return None;
            }
            Some((mac.to_string(), name.trim().to_string()))
        })
        .collect()
}

/// Every device BlueZ knows about, with its paired/connected state.
///
/// `bluetoothctl devices` alone does not say whether a device is paired or
/// connected, so each one is queried with `info`. That is a handful of
/// subprocesses per refresh, which is why the provider only does it when the
/// list actually changed or every few seconds.
pub fn devices() -> Vec<Device> {
    let Some(out) = run_cmd(&["bluetoothctl", "devices"]) else { return Vec::new() };
    let mut list = Vec::new();
    for (mac, name) in parse_devices(&out) {
        let info = run_cmd(&["bluetoothctl", "info", &mac]).unwrap_or_default();
        let paired = info.lines().any(|l| l.trim() == "Paired: yes");
        let connected = info.lines().any(|l| l.trim() == "Connected: yes");
        list.push(Device { mac, name, paired, connected });
    }
    // Connected first, then paired, then the rest; alphabetical inside groups.
    list.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let mut was_on = false;
    let mut last_scan = std::time::Instant::now();
    loop {
        let avail = available();
        let on = if avail { powered() } else { false };
        let connected = if on { connected_count() } else { 0 };

        // Kick off a discovery session when Bluetooth is (re)enabled and then
        // refresh it periodically: without this the device list stayed empty
        // forever because nothing ever asked BlueZ to scan.
        if on && (!was_on || last_scan.elapsed() >= Duration::from_secs(20)) {
            start_scan();
            last_scan = std::time::Instant::now();
        }
        was_on = on;

        let devices: Vec<serde_json::Value> = if on {
            devices()
                .into_iter()
                .map(|d| {
                    serde_json::json!({
                        "mac": d.mac,
                        "name": d.name,
                        "paired": d.paired,
                        "connected": d.connected,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };

        publish(
            &mut client,
            "bluetooth.state",
            serde_json::json!({
                "available": avail,
                "enabled": on,
                "connected": connected,
                "devices": devices,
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
