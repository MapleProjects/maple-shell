//! System provider: hostname, distro, kernel, uptime and IP addresses.
//! Publishes `system.state`.

use crate::publish;
use maple_ipc::Client;
use std::time::Duration;

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

fn distro() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with("PRETTY_NAME="))
                .map(|l| l.trim_start_matches("PRETTY_NAME=").trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "Linux".into())
}

fn kernel() -> String {
    std::fs::read_to_string("/proc/version")
        .ok()
        .and_then(|s| s.split_whitespace().nth(2).map(String::from))
        .unwrap_or_default()
}

fn uptime_secs() -> u64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|f| f as u64)
        .unwrap_or(0)
}

/// First non-loopback IPv4 address.
fn local_ip() -> String {
    let Ok(out) = std::process::Command::new("ip").args(["-4", "-o", "addr", "show"]).output() else {
        return String::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| !l.contains(" lo "))
        .and_then(|l| l.split_whitespace().nth(3))
        .map(|s| s.split('/').next().unwrap_or("").to_string())
        .unwrap_or_default()
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let host = hostname();
    let dist = distro();
    let kern = kernel();
    loop {
        let up = uptime_secs();
        publish(
            &mut client,
            "system.state",
            serde_json::json!({
                "hostname": host,
                "distro": dist,
                "kernel": kern,
                "uptime_secs": up,
                "uptime": format!("{}d {}h", up / 86400, (up % 86400) / 3600),
                "ip": local_ip(),
                "user": std::env::var("USER").unwrap_or_default(),
            }),
        );
        std::thread::sleep(Duration::from_secs(30));
    }
}
