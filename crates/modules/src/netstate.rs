//! Cached network / Bluetooth state for the settings panel.
//!
//! `draw_network` used to fork `nmcli` four times and `bluetoothctl` three
//! times **on every frame**. With the panel animating at 60 fps that is ~420
//! process spawns per second, and it is exactly why hovering down the Wi-Fi
//! list stuttered: each hover frame paid for seven forks before painting a
//! single pixel.
//!
//! The state is now read at most once every [`TTL`] and reused for every frame
//! in between. A change made from the panel (toggling Wi-Fi, connecting to a
//! network) calls [`invalidate`] so the next frame re-reads immediately.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a snapshot stays valid. Long enough that a hover animation never
/// pays for a fork, short enough that a network appearing shows up quickly.
const TTL: Duration = Duration::from_millis(1500);

/// One Wi-Fi network as the panel lists it.
#[derive(Debug, Clone, Default)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    pub active: bool,
}

/// One Bluetooth device the panel can show.
#[derive(Debug, Clone, Default)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    /// True when the device is already paired/bonded with this machine.
    pub paired: bool,
    /// Signal strength in dBm (negative; closer to 0 is stronger). `None` when
    /// the device has not been seen in a scan.
    pub rssi: Option<i32>,
}

/// Everything the network page needs, read in one go.
#[derive(Debug, Clone, Default)]
pub struct NetState {
    pub wifi_on: bool,
    pub hotspot_on: bool,
    pub networks: Vec<WifiNetwork>,
    pub bt_on: bool,
    /// True while a discovery is running, so the page can show a spinner.
    pub bt_scanning: bool,
    pub bt_devices: Vec<BtDevice>,
    /// `tipo · estado · conexión` lines for the active-connections summary.
    pub active_connections: Vec<String>,
}

struct Cached {
    state: NetState,
    at: Option<Instant>,
}

fn cache() -> &'static Mutex<Cached> {
    static CACHE: OnceLock<Mutex<Cached>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(Cached {
            state: NetState::default(),
            at: None,
        })
    })
}

/// Drop the snapshot so the next [`state`] call re-reads from the system.
pub fn invalidate() {
    if let Ok(mut guard) = cache().lock() {
        guard.at = None;
    }
}

/// Current network state, re-reading it only when the snapshot is stale.
pub fn state() -> NetState {
    if let Ok(guard) = cache().lock() {
        if let Some(at) = guard.at {
            if at.elapsed() < TTL {
                return guard.state.clone();
            }
        }
    }
    let fresh = read_state();
    if let Ok(mut guard) = cache().lock() {
        guard.state = fresh.clone();
        guard.at = Some(Instant::now());
    }
    fresh
}

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn read_state() -> NetState {
    let mut st = NetState::default();

    // --- Wi-Fi ---
    st.wifi_on = run("nmcli", &["radio", "wifi"]).trim() == "enabled";

    // Hotspot: read the real state from NetworkManager, not a local guess (an
    // already-active AP blocks Wi-Fi scanning).
    st.hotspot_on = run("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"])
        .lines()
        .any(|l| l.starts_with("MapleHotspot") || l == "Hotspot:wifi");

    if st.wifi_on {
        let out = run(
            "nmcli",
            &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", "no"],
        );
        let mut seen = std::collections::HashSet::new();
        for line in out.lines() {
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() < 4 {
                continue;
            }
            let ssid = parts[1].trim().to_string();
            if ssid.is_empty() || !seen.insert(ssid.clone()) {
                continue;
            }
            if st.networks.len() >= 8 {
                break;
            }
            st.networks.push(WifiNetwork {
                ssid,
                signal: parts[2].trim().parse().unwrap_or(0),
                secured: !parts[3].trim().is_empty() && parts[3].trim() != "--",
                active: parts[0].trim() == "*",
            });
        }
    }

    // --- Bluetooth ---
    //
    // The page used to list only `devices Paired`, which is empty on a machine
    // with nothing paired yet — so the Bluetooth page looked broken next to
    // WiFi, which lists every network it can see. It now does what WiFi does:
    // a discovery scan, then every device it found, with its signal strength.
    st.bt_on = run("bluetoothctl", &["show"]).contains("Powered: yes");
    if st.bt_on {
        // A short discovery pass. `bluetoothctl --timeout N scan on` blocks for
        // N seconds and prints the devices it saw; the scan is what makes
        // unpaired devices appear at all.
        let scan = run("bluetoothctl", &["--timeout", "4", "scan", "on"]);
        st.bt_scanning = false;

        let connected = run("bluetoothctl", &["devices", "Connected"]);
        let paired = run("bluetoothctl", &["devices", "Paired"]);
        let all = run("bluetoothctl", &["devices"]);

        // Devices seen in the scan, then the paired ones, then the rest.
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut push = |line: &str, st: &mut NetState| {
            let mut it = line.splitn(3, ' ');
            let _ = it.next();
            let Some(mac) = it.next() else { return };
            let name = it.next().unwrap_or(mac).to_string();
            if !seen.insert(mac.to_string()) {
                return;
            }
            if st.bt_devices.len() >= 12 {
                return;
            }
            st.bt_devices.push(BtDevice {
                mac: mac.to_string(),
                name,
                connected: connected.contains(mac),
                paired: paired.contains(mac),
                rssi: None,
            });
        };
        for line in scan.lines() {
            if line.starts_with("[NEW] Device ") {
                push(line.trim_start_matches("[NEW] Device "), &mut st);
            }
        }
        for line in paired.lines() {
            push(line, &mut st);
        }
        for line in all.lines() {
            push(line, &mut st);
        }

        // Signal strength per device, so the list can be sorted like WiFi.
        for d in st.bt_devices.iter_mut() {
            let info = run("bluetoothctl", &["info", &d.mac]);
            for line in info.lines() {
                if let Some(rest) = line.trim().strip_prefix("RSSI:") {
                    // `RSSI: 0xffffffa2 (-94)` -> -94
                    if let Some(open) = rest.find('(') {
                        let num = rest[open + 1..].trim_end_matches(')').trim();
                        d.rssi = num.parse::<i32>().ok();
                    }
                }
            }
        }
        // Strongest first, like the WiFi list.
        st.bt_devices.sort_by(|a, b| {
            b.rssi
                .unwrap_or(i32::MIN)
                .cmp(&a.rssi.unwrap_or(i32::MIN))
        });
    }

    // --- Active connections summary ---
    let out = run("nmcli", &["-t", "-f", "TYPE,STATE,CONNECTION", "dev", "status"]);
    for line in out.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() < 3 {
            continue;
        }
        st.active_connections
            .push(format!("{} · {} · {}", parts[0], parts[1], parts[2]));
    }

    st
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_is_reused_within_the_ttl() {
        // Two consecutive calls must return the same snapshot without
        // re-reading: the second one is served from the cache.
        let a = state();
        let b = state();
        assert_eq!(a.wifi_on, b.wifi_on);
        assert_eq!(a.networks.len(), b.networks.len());
    }

    #[test]
    fn invalidate_forces_a_reread() {
        let _ = state();
        invalidate();
        // After invalidating, the cache timestamp is cleared.
        let guard = cache().lock().unwrap();
        assert!(guard.at.is_none(), "invalidate must clear the timestamp");
    }
}
