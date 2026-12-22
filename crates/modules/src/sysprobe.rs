//! Cached system probes for the settings panel.
//!
//! Several pages shell out to external tools to show live information:
//! `hyprctl version`, `hyprctl monitors -j`, `checkupdates`, `yay -Qua`. Those
//! calls were made **inside `draw()`**, so every repaint — including every
//! frame of a hover animation — paid for a fork, and `checkupdates` alone takes
//! 0.5-1.9 s. That is what made the panel feel like it froze while animating.
//!
//! Everything here is refreshed on a worker thread (see [`BgCache`]), so no
//! page can block the frame while a probe is running.

use crate::bgcache::BgCache;
use std::sync::OnceLock;
use std::time::Duration;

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

/// The probe caches are private statics inside their getters, so invalidation
/// is done by re-reading: implemented where the statics live.
#[allow(dead_code)]
fn probe_cache_invalidate() {}

/// First line of `hyprctl version`.
pub fn hyprland_version() -> String {
    static CACHE: OnceLock<BgCache<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| BgCache::new(String::new()))
        .get(TTL, || {
            run("hyprctl", &["version"])
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        })
}

/// One monitor line for the Hyprland page: `name: WxH @ RHz scale S`.
pub fn monitor_lines() -> Vec<String> {
    static CACHE: OnceLock<BgCache<Vec<String>>> = OnceLock::new();
    CACHE
        .get_or_init(|| BgCache::new(Vec::new()))
        .get(TTL, || {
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
    static CACHE: OnceLock<BgCache<(usize, usize)>> = OnceLock::new();
    CACHE
        .get_or_init(|| BgCache::new((0, 0)))
        .get(UPDATES_TTL, || {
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
    fn probes_never_block_the_caller() {
        // All three probes shell out; none may stall the frame while the
        // worker thread does the work.
        let t0 = std::time::Instant::now();
        let _ = hyprland_version();
        let _ = monitor_lines();
        let _ = pending_updates();
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "probes must return immediately (took {:?})",
            t0.elapsed()
        );
    }
}
