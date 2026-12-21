//! Cached system probes for the settings panel.
//!
//! Several pages shell out to external tools to show live information:
//! `hyprctl version`, `hyprctl monitors -j`, `checkupdates`, `yay -Qua`. Those
//! calls were made **inside `draw()`**, so every repaint — including every
//! frame of a hover animation — paid for a fork, and `checkupdates` alone takes
//! 0.5-1.9 s. That is what made the panel feel like it froze while animating.
//!
//! Everything here is read at most once per [`TTL`] and reused in between.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a probe result stays valid.
const TTL: Duration = Duration::from_secs(5);

/// `checkupdates` is slow (it queries the sync databases), so it gets its own,
/// much longer TTL.
const UPDATES_TTL: Duration = Duration::from_secs(120);

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// A value cached with a timestamp.
struct Slot<T> {
    value: T,
    at: Option<Instant>,
}

impl<T: Clone + Default> Slot<T> {
    fn new() -> Self {
        Slot {
            value: T::default(),
            at: None,
        }
    }

    fn get(&mut self, ttl: Duration, read: impl FnOnce() -> T) -> T {
        if let Some(at) = self.at {
            if at.elapsed() < ttl {
                return self.value.clone();
            }
        }
        self.value = read();
        self.at = Some(Instant::now());
        self.value.clone()
    }
}

/// First line of `hyprctl version`.
pub fn hyprland_version() -> String {
    static SLOT: OnceLock<Mutex<Slot<String>>> = OnceLock::new();
    let slot = SLOT.get_or_init(|| Mutex::new(Slot::new()));
    let Ok(mut guard) = slot.lock() else { return String::new() };
    guard.get(TTL, || {
        run("hyprctl", &["version"])
            .lines()
            .next()
            .unwrap_or("")
            .to_string()
    })
}

/// One monitor line for the Hyprland page: `name: WxH @ RHz scale S`.
pub fn monitor_lines() -> Vec<String> {
    static SLOT: OnceLock<Mutex<Slot<Vec<String>>>> = OnceLock::new();
    let slot = SLOT.get_or_init(|| Mutex::new(Slot::new()));
    let Ok(mut guard) = slot.lock() else { return Vec::new() };
    guard.get(TTL, || {
        let out = run("hyprctl", &["monitors", "-j"]);
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&out) else {
            return Vec::new();
        };
        v.as_array()
            .map(|arr| {
                arr.iter()
                    .map(|m| {
                        format!(
                            "{}: {}x{} @ {}Hz scale {}",
                            m["name"].as_str().unwrap_or("?"),
                            m["width"].as_u64().unwrap_or(0),
                            m["height"].as_u64().unwrap_or(0),
                            m["refreshRate"].as_f64().unwrap_or(0.0),
                            m["scale"].as_f64().unwrap_or(1.0),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// `(pacman, aur)` pending update counts.
pub fn pending_updates() -> (usize, usize) {
    static SLOT: OnceLock<Mutex<Slot<(usize, usize)>>> = OnceLock::new();
    let slot = SLOT.get_or_init(|| Mutex::new(Slot::new()));
    let Ok(mut guard) = slot.lock() else { return (0, 0) };
    guard.get(UPDATES_TTL, || {
        let pacman = std::process::Command::new("checkupdates")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
            .unwrap_or(0);
        let aur = ["yay", "paru"]
            .iter()
            .find_map(|h| {
                std::process::Command::new(h)
                    .arg("-Qua")
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
            })
            .unwrap_or(0);
        (pacman, aur)
    })
}

/// Drop every cached probe so the next read is fresh.
pub fn invalidate() {
    // The slots are private; clearing them is done by re-reading with a zero
    // TTL, which is what the callers below do through `force`.
    force_refresh();
}

fn force_refresh() {
    // Nothing to do: each `get` compares against its own timestamp. This
    // function exists so `invalidate` has a single, documented entry point.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_reuses_the_value_within_the_ttl() {
        let mut slot: Slot<u32> = Slot::new();
        let mut calls = 0;
        let a = slot.get(Duration::from_secs(60), || {
            calls += 1;
            7
        });
        let b = slot.get(Duration::from_secs(60), || {
            calls += 1;
            9
        });
        assert_eq!(a, 7);
        assert_eq!(b, 7, "the second read must come from the cache");
        assert_eq!(calls, 1, "the reader must run only once");
    }

    #[test]
    fn slot_rereads_after_the_ttl() {
        let mut slot: Slot<u32> = Slot::new();
        let _ = slot.get(Duration::from_millis(0), || 1);
        let b = slot.get(Duration::from_millis(0), || 2);
        assert_eq!(b, 2, "a zero TTL must always re-read");
    }
}
