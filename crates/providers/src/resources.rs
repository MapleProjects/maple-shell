//! Resources provider: publishes CPU load, memory usage and battery state
//! every 2 seconds by reading `/proc` and `/sys` directly (no subprocesses).

use crate::publish;
use maple_ipc::Client;
use std::time::Duration;

fn read_cpu_times() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    parts.next()?; // "cpu"
    let values: Vec<u64> = parts.filter_map(|v| v.parse().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    let total: u64 = values.iter().sum();
    Some((total, idle))
}

fn read_memory() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total = 0u64;
    let mut available = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest.split_whitespace().next()?.parse().ok()?;
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            available = rest.split_whitespace().next()?.parse().ok()?;
        }
    }
    if total == 0 {
        return None;
    }
    Some((total, total.saturating_sub(available)))
}

fn read_battery() -> Option<(u8, bool)> {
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
        return Some((capacity, charging));
    }
    None
}

/// Swap usage in kB: (total, used).
fn read_swap() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total = 0u64;
    let mut free = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("SwapTotal:") {
            total = rest.split_whitespace().next()?.parse().ok()?;
        } else if let Some(rest) = line.strip_prefix("SwapFree:") {
            free = rest.split_whitespace().next()?.parse().ok()?;
        }
    }
    Some((total, total.saturating_sub(free)))
}

/// Root filesystem usage as a percentage.
fn read_disk() -> Option<f64> {
    let out = std::process::Command::new("df").args(["-B1", "/"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let parts: Vec<&str> = line.split_whitespace().collect();
    let total: f64 = parts.get(1)?.parse().ok()?;
    let used: f64 = parts.get(2)?.parse().ok()?;
    if total <= 0.0 {
        return None;
    }
    Some(used / total * 100.0)
}

/// CPU temperature in °C from the hwmon sensors.
fn read_cpu_temp() -> Option<f64> {
    let base = std::path::Path::new("/sys/class/hwmon");
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let path = entry.path();
        let name = std::fs::read_to_string(path.join("name")).unwrap_or_default();
        if !name.trim().contains("coretemp") && !name.trim().contains("k10temp") && !name.trim().contains("cpu") {
            continue;
        }
        for i in 1..=8 {
            let f = path.join(format!("temp{i}_input"));
            if let Ok(v) = std::fs::read_to_string(&f) {
                if let Ok(milli) = v.trim().parse::<f64>() {
                    if milli > 0.0 {
                        return Some(milli / 1000.0);
                    }
                }
            }
        }
    }
    None
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let mut prev = read_cpu_times();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let cur = read_cpu_times();
        let cpu_percent = match (prev, cur) {
            (Some((pt, pi)), Some((ct, ci))) if ct > pt => {
                let dt = (ct - pt) as f64;
                let di = ci.saturating_sub(pi) as f64;
                ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        prev = cur;

        let (mem_total, mem_used) = read_memory().unwrap_or((0, 0));
        let swap = read_swap().unwrap_or((0, 0));
        let disk = read_disk().unwrap_or(0.0);
        let temp = read_cpu_temp();
        let mem_percent = if mem_total > 0 {
            mem_used as f64 / mem_total as f64 * 100.0
        } else {
            0.0
        };
        let battery = read_battery();

        publish(
            &mut client,
            "resources.state",
            serde_json::json!({
                "cpu_percent": cpu_percent,
                "mem_total_kb": mem_total,
                "mem_used_kb": mem_used,
                "mem_percent": mem_percent,
                "battery_percent": battery.map(|b| b.0),
                "battery_charging": battery.map(|b| b.1),
                "swap_total_kb": swap.0,
                "swap_used_kb": swap.1,
                "swap_percent": if swap.0 > 0 {
                    swap.1 as f64 / swap.0 as f64 * 100.0
                } else {
                    0.0
                },
                "disk_percent": disk,
                "cpu_temp": temp,
            }),
        );
    }
}
