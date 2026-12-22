//! Cached system probes for the settings panel.
//!
//! Several pages shell out to external tools to show live information:
//! `hyprctl version`, `hyprctl monitors -j`, `checkupdates`, `yay -Qua`. Those
//! calls were made **inside `draw()`**, so every repaint — including every
//! frame of a hover animation — paid for a fork, and `checkupdates` alone takes
//! 0.5-1.9 s. That is what made the panel feel like it froze while animating.
//!
//! Everything here is refreshed on a worker thread (see [`BgCache`]), so no
//! page can block the frame while a probe is running. The first call returns
//! the empty default and the real value lands a moment later; [`generation`]
//! tells the panel when that happened so it can repaint.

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

fn version_cache() -> &'static BgCache<String> {
    static CACHE: OnceLock<BgCache<String>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(String::new()))
}

fn monitors_cache() -> &'static BgCache<Vec<String>> {
    static CACHE: OnceLock<BgCache<Vec<String>>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(Vec::new()))
}

fn updates_cache() -> &'static BgCache<(usize, usize)> {
    static CACHE: OnceLock<BgCache<(usize, usize)>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new((0, 0)))
}

fn counts_cache() -> &'static BgCache<maple_updater::system::SystemCounts> {
    static CACHE: OnceLock<BgCache<maple_updater::system::SystemCounts>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(maple_updater::system::SystemCounts::default()))
}

fn qt_cache() -> &'static BgCache<Vec<String>> {
    static CACHE: OnceLock<BgCache<Vec<String>>> = OnceLock::new();
    CACHE.get_or_init(|| BgCache::new(Vec::new()))
}

/// First line of `hyprctl version`.
pub fn hyprland_version() -> String {
    version_cache().get(TTL, || {
        run("hyprctl", &["version"])
            .lines()
            .next()
            .unwrap_or("")
            .to_string()
    })
}

/// One monitor line for the Hyprland page: `name: WxH @ RHz scale S`.
pub fn monitor_lines() -> Vec<String> {
    monitors_cache().get(TTL, || {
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
    updates_cache().get(UPDATES_TTL, || {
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

/// Pending updates per source (pacman, AUR, Flatpak).
///
/// Same background cache as the rest of the probes: the panel reads the last
/// snapshot and never waits for `checkupdates` or the AUR RPC.
pub fn system_counts() -> maple_updater::system::SystemCounts {
    counts_cache().get(UPDATES_TTL, maple_updater::system::counts)
}

/// AUR packages that link Qt6 and were installed before the current
/// `qt6-base`, i.e. compiled against an older Qt and liable to die with
/// `symbol lookup error` / `Cannot mix incompatible Qt library`.
pub fn stale_qt_packages() -> Vec<String> {
    qt_cache().get(TTL, || {
        maple_updater::qtfix::stale_packages()
            .into_iter()
            .map(|p| p.name)
            .collect()
    })
}

/// True once the update counts have been read at least once. Before that the
/// page would show "0 actualizaciones", which reads as "up to date" when it
/// really means "not measured yet".
pub fn counts_ready() -> bool {
    counts_cache().is_ready()
}

/// True once the stale-Qt list has been read at least once.
pub fn qt_ready() -> bool {
    qt_cache().is_ready()
}

/// Sum of every probe's generation. The panel compares it with the value it
/// painted last frame and repaints when it moves, so a value that lands from
/// the worker thread shows up without the user moving the pointer.
pub fn generation() -> u64 {
    version_cache().generation()
        + monitors_cache().generation()
        + updates_cache().generation()
        + counts_cache().generation()
        + qt_cache().generation()
}

/// Drop every cached probe so the next read is fresh.
///
/// Called after an update or a repair: the counts and the stale-package list
/// are stale by definition once packages changed.
pub fn invalidate() {
    version_cache().invalidate();
    monitors_cache().invalidate();
    updates_cache().invalidate();
    counts_cache().invalidate();
    qt_cache().invalidate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_never_block_the_caller() {
        // All of these shell out; none may stall the frame while the worker
        // thread does the work.
        let t0 = std::time::Instant::now();
        let _ = hyprland_version();
        let _ = monitor_lines();
        let _ = pending_updates();
        let _ = system_counts();
        let _ = stale_qt_packages();
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "probes must return immediately (took {:?})",
            t0.elapsed()
        );
    }

    #[test]
    fn generation_moves_when_a_probe_lands() {
        let before = generation();
        invalidate();
        let _ = hyprland_version();
        for _ in 0..200 {
            if generation() > before {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            generation() > before,
            "a finished probe must bump the generation so the panel repaints"
        );
    }
}
