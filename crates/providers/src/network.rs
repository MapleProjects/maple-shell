//! Network provider: WiFi state and access-point list via `nmcli`.
//! Publishes `network.state` and `network.wifi_list`.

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

#[derive(Debug, Clone)]
pub struct WifiNetwork {
    pub ssid: String,
    pub strength: u8,
    pub active: bool,
    pub security: String,
}

/// `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY dev wifi list`
pub fn scan_wifi() -> Vec<WifiNetwork> {
    let Some(out) = run_cmd(&[
        "nmcli",
        "-t",
        "-f",
        "IN-USE,SSID,SIGNAL,SECURITY",
        "dev",
        "wifi",
        "list",
        "--rescan",
        "no",
    ]) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() < 4 {
            continue;
        }
        let active = parts[0].trim() == "*";
        let ssid = parts[1].trim().to_string();
        if ssid.is_empty() || !seen.insert(ssid.clone()) {
            continue;
        }
        let strength = parts[2].trim().parse::<u8>().unwrap_or(0);
        let security = parts[3].trim().to_string();
        list.push(WifiNetwork { ssid, strength, active, security });
    }
    list.sort_by(|a, b| {
        if a.active != b.active {
            return if a.active { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
        }
        b.strength.cmp(&a.strength)
    });
    list
}

pub fn wifi_enabled() -> bool {
    run_cmd(&["nmcli", "radio", "wifi"])
        .map(|o| o.trim() == "enabled")
        .unwrap_or(false)
}

pub fn ethernet_connected() -> bool {
    run_cmd(&["nmcli", "-t", "-f", "TYPE,STATE", "dev", "status"])
        .map(|o| {
            o.lines().any(|l| {
                let p: Vec<&str> = l.split(':').collect();
                p.len() >= 2 && p[0] == "ethernet" && p[1] == "connected"
            })
        })
        .unwrap_or(false)
}

pub fn active_ssid() -> Option<String> {
    run_cmd(&["nmcli", "-t", "-f", "ACTIVE,SSID", "dev", "wifi"])
        .and_then(|o| {
            o.lines()
                .find(|l| l.starts_with("yes:"))
                .map(|l| l.split(':').nth(1).unwrap_or("").to_string())
        })
        .filter(|s| !s.is_empty())
}

pub fn connect(ssid: &str, password: Option<&str>) -> bool {
    let mut args = vec!["nmcli", "dev", "wifi", "connect", ssid];
    if let Some(pw) = password {
        args.push("password");
        args.push(pw);
    }
    Command::new(args[0])
        .args(&args[1..])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn disconnect(ssid: &str) -> bool {
    Command::new("nmcli")
        .args(["connection", "down", ssid])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Turn the Wi-Fi radio on or off.
///
/// Publishes the new state immediately instead of waiting for the next poll:
/// the sidebar paints the switch optimistically, and a poll that had already
/// read the OLD state would arrive right after and flip it back for up to
/// 1.5 s, which read as "the switch does not work".
pub fn set_wifi_enabled(enabled: bool) {
    let _ = Command::new("nmcli")
        .args(["radio", "wifi", if enabled { "on" } else { "off" }])
        .output();
    if let Ok(client) = Client::connect_default() {
        publish(
            &mut Some(client),
            "network.state",
            serde_json::json!({
                "wifi_enabled": enabled,
                "ethernet": ethernet_connected(),
                "ssid": active_ssid(),
                "strength": 0,
                "icon": if enabled { "wifi_find" } else { "signal_wifi_off" },
            }),
        );
    }
}

pub fn rescan() {
    let _ = Command::new("nmcli")
        .args(["dev", "wifi", "list", "--rescan", "yes"])
        .output();
}

/// Material Symbols icon name for the current connection strength.
pub fn signal_icon(strength: u8) -> &'static str {
    match strength {
        84..=255 => "signal_wifi_4_bar",
        68..=83 => "network_wifi",
        52..=67 => "network_wifi_3_bar",
        36..=51 => "network_wifi_2_bar",
        20..=35 => "network_wifi_1_bar",
        _ => "signal_wifi_0_bar",
    }
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let mut tick: u32 = 0;
    loop {
        let enabled = wifi_enabled();
        let ethernet = ethernet_connected();
        let active = active_ssid();
        let networks = if enabled { scan_wifi() } else { Vec::new() };
        let strength = networks
            .iter()
            .find(|n| n.active)
            .map(|n| n.strength)
            .unwrap_or(0);

        publish(
            &mut client,
            "network.state",
            serde_json::json!({
                "wifi_enabled": enabled,
                "ethernet": ethernet,
                "ssid": active,
                "strength": strength,
                "icon": if ethernet {
                    "lan"
                } else if !enabled {
                    "signal_wifi_off"
                } else if active.is_some() {
                    signal_icon(strength)
                } else {
                    "wifi_find"
                },
            }),
        );

        // Publish the full list every 4th tick (6s) to keep the bus quiet.
        if tick % 4 == 0 {
            publish(
                &mut client,
                "network.wifi_list",
                serde_json::json!(networks
                    .iter()
                    .map(|n| {
                        serde_json::json!({
                            "ssid": n.ssid,
                            "strength": n.strength,
                            "active": n.active,
                            "security": n.security,
                        })
                    })
                    .collect::<Vec<_>>()),
            );
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(1500));
    }
}
