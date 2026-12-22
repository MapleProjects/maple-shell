//! Cached network / Bluetooth state for the settings panel.
//!
//! `draw_network` used to fork `nmcli` four times and `bluetoothctl` three
//! times **on every frame**. With the panel animating at 60 fps that is ~420
//! process spawns per second, and it is exactly why hovering down the Wi-Fi
//! list stuttered: each hover frame paid for seven forks before painting a
//! single pixel.
//!
//! Everything is read on a worker thread (see [`BgCache`]) so no page can block
//! the frame. The two halves are cached SEPARATELY, which matters:
//!
//! * **Wi-Fi** is fast (~40 ms: three `nmcli` calls). The switch in the panel
//!   reads this half, so flipping it shows the new state immediately.
//! * **Bluetooth** is slow: `bluetoothctl --timeout 4 scan on` blocks for four
//!   seconds by design. When both lived in one snapshot, toggling Wi-Fi waited
//!   for the Bluetooth scan to finish before the switch could repaint — the
//!   radio turned on but the switch stayed off for seconds.

use crate::bgcache::BgCache;
use std::sync::OnceLock;
use std::time::Duration;

/// How long a snapshot stays valid. Long enough that a hover animation never
/// pays for a fork, short enough that a network appearing shows up quickly.
const TTL: Duration = Duration::from_millis(1500);

/// The Bluetooth scan blocks for this long, so its snapshot lives longer.
const BT_TTL: Duration = Duration::from_secs(20);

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

/// The fast half: everything the Wi-Fi page needs.
#[derive(Debug, Clone, Default)]
pub struct WifiState {
    pub wifi_on: bool,
    pub hotspot_on: bool,
    pub networks: Vec<WifiNetwork>,
    /// SSIDs NetworkManager already has a saved profile for.
    ///
    /// A saved network connects without asking for its key again; the panel
    /// used to prompt for the password of every WPA2 network, including the
    /// ones already known, so tapping "Localhost 5G" opened a password box
    /// instead of connecting.
    pub known: Vec<String>,
    /// `tipo · estado · conexión` lines for the active-connections summary.
    pub active_connections: Vec<String>,
}

/// The slow half: the Bluetooth radio and the devices a scan found.
#[derive(Debug, Clone, Default)]
pub struct BtState {
    pub bt_on: bool,
    pub bt_devices: Vec<BtDevice>,
}

/// Everything the network page needs, read in one go.
///
/// Kept as the union of both halves so existing callers keep working; the
/// panel reads [`wifi`] and [`bt`] separately when it needs to react fast.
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

fn wifi_cache() -> &'static BgCache<WifiState> {
    static CACHE: OnceLock<BgCache<WifiState>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(WifiState::default()))
}

fn bt_cache() -> &'static BgCache<BtState> {
    static CACHE: OnceLock<BgCache<BtState>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(BtState::default()))
}

/// Drop both snapshots so the next read re-reads from the system.
pub fn invalidate() {
    wifi_cache().invalidate();
    bt_cache().invalidate();
}

/// Drop only the Wi-Fi snapshot. Used by the radio switch: the Bluetooth scan
/// has nothing to do with it and must not delay the repaint.
pub fn invalidate_wifi() {
    wifi_cache().invalidate();
}

/// The fast half. **Never blocks**: returns the last known value and refreshes
/// on a worker thread.
pub fn wifi() -> WifiState {
    wifi_cache().get(TTL, read_wifi)
}

/// The slow half (a 4 s Bluetooth scan). **Never blocks**.
pub fn bt() -> BtState {
    bt_cache().get(BT_TTL, read_bt)
}

/// Current network state, **never blocking the caller**.
///
/// The snapshot is refreshed on a worker thread; this returns whatever was
/// last known. That is what keeps the panel responsive: `bluetoothctl
/// --timeout 4 scan on` used to run inside `draw()` and froze the whole UI for
/// 4.1 s on the very frame the Conexiones category opened.
pub fn state() -> NetState {
    let w = wifi();
    let b = bt();
    NetState {
        wifi_on: w.wifi_on,
        hotspot_on: w.hotspot_on,
        networks: w.networks,
        bt_on: b.bt_on,
        bt_scanning: false,
        bt_devices: b.bt_devices,
        active_connections: w.active_connections,
    }
}

/// Number of completed background refreshes, so a repainting module can tell
/// when new data landed (and only repaint then).
pub fn generation() -> u64 {
    wifi_cache().generation() + bt_cache().generation()
}

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn read_wifi() -> WifiState {
    let mut st = WifiState::default();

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

    // --- Saved profiles ---
    //
    // `nmcli -t -f NAME,TYPE connection show` lists every profile; the
    // wireless ones are the networks this machine can join without a key.
    let out = run("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"]);
    for line in out.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 2 && parts[1].trim() == "802-11-wireless" {
            st.known.push(parts[0].trim().to_string());
        }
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

fn read_bt() -> BtState {
    let mut st = BtState::default();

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

        let connected = run("bluetoothctl", &["devices", "Connected"]);
        let paired = run("bluetoothctl", &["devices", "Paired"]);
        let all = run("bluetoothctl", &["devices"]);

        // Devices seen in the scan, then the paired ones, then the rest.
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut push = |line: &str, st: &mut BtState| {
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
    fn state_never_blocks_the_caller() {
        // Whatever the system answers, the call has to return at once: the
        // expensive probes live on the worker thread now.
        let t0 = std::time::Instant::now();
        let _ = state();
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(200),
            "state() must not block the UI thread (took {:?})",
            t0.elapsed()
        );
    }

    /// The WiFi switch must not wait for the Bluetooth scan.
    ///
    /// Both halves used to share one snapshot, and `read_state` ran
    /// `bluetoothctl --timeout 4 scan on` before returning. Toggling the radio
    /// therefore took up to four seconds to show up in the switch.
    #[test]
    fn wifi_does_not_wait_for_the_bluetooth_scan() {
        let t0 = std::time::Instant::now();
        let _ = wifi();
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(100),
            "wifi() must return immediately (took {:?})",
            t0.elapsed()
        );
        // And invalidating the WiFi half must bump the generation so the panel
        // repaints, without touching the Bluetooth half.
        let before = generation();
        invalidate_wifi();
        assert!(generation() > before, "invalidate_wifi must bump the generation");
    }

    #[test]
    fn invalidate_forces_a_reread() {
        // Wait for any refresh left over from another test to settle: a worker
        // still running blocks a new one (that is the whole point of the
        // `running` guard), and this assertion is about invalidation, not
        // about racing the previous test's scan.
        let mut last = generation();
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            let now = generation();
            if now == last {
                break;
            }
            last = now;
        }

        let before = generation();
        invalidate();
        let _ = state();
        for _ in 0..400 {
            if generation() > before {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            generation() > before,
            "invalidate must trigger a background refresh"
        );
    }
}
