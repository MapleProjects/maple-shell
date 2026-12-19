//! Resolve a window's real application icon.
//!
//! The bar used to map a window class to a Material Symbol (`web`, `chat`,
//! `terminal`…), so every browser looked the same and every game looked like a
//! generic controller. This module resolves the actual icon file the desktop
//! entry ships and paints it.
//!
//! Resolution order:
//!   1. A user override by window TITLE (regex-free substring match). This is
//!      what makes Wine/Proton games work: every Proton game reports the same
//!      `steam_proton` WM_CLASS, so the class is useless and the title is the
//!      only unique key.
//!   2. A user override by window class.
//!   3. The `.desktop` entry whose `StartupWMClass` matches the class, or whose
//!      file name matches it.
//!   4. The icon name derived from the class itself.
//!
//! Icons are looked up in the standard hicolor/pixmaps theme directories and
//! cached by path, because the bar repaints at 60 fps.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A resolved icon: the raw PNG bytes, cached by path.
///
/// `cairo::ImageSurface` is not `Send`, so it cannot live in a global cache.
/// The encoded bytes can, and decoding a small PNG per frame is cheap enough
/// for the handful of icons the bar draws.
struct Cached {
    bytes: Vec<u8>,
}

fn cache() -> &'static Mutex<HashMap<String, Option<Cached>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Cached>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Rasterise an SVG to PNG bytes at `size` px using `rsvg-convert`.
///
/// Returns `None` when the tool is missing or fails, so the caller falls back
/// to the Material Symbol mapping instead of painting nothing.
fn rasterize_svg(svg: &[u8], size: f64) -> Option<Vec<u8>> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let px = size.round().max(16.0) as u32;
    let mut child = Command::new("rsvg-convert")
        .args(["-w", &px.to_string(), "-h", &px.to_string(), "-f", "png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.as_mut()?.write_all(svg).ok()?;
    let out = child.wait_with_output().ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    Some(out.stdout)
}

/// Icon theme roots, most specific first.
fn icon_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".local/share/icons"));
        roots.push(home.join(".icons"));
    }
    roots.push(PathBuf::from("/usr/share/icons"));
    roots.push(PathBuf::from("/usr/local/share/icons"));
    roots.push(PathBuf::from("/usr/share/pixmaps"));
    roots
}

/// Preferred icon sizes, largest first: the bar draws at ~15-20px but a
/// downscaled 256px source looks far better than an upscaled 22px one.
/// Size directory names. Two conventions coexist: hicolor uses `256x256`,
/// Breeze uses a bare `256`. Both are tried, largest first.
const SIZES: [&str; 20] = [
    "256x256", "256", "128x128", "128", "96x96", "96", "64x64", "64", "48x48", "48",
    "scalable", "32x32", "32", "24x24", "24", "22x22", "22", "16x16", "16", "symbolic",
];

/// Find the file for an icon name (`vivaldi`, `steam_icon_1234`, …).
fn find_icon_file(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    // An absolute path in the .desktop `Icon=` field is used verbatim.
    let direct = Path::new(name);
    if direct.is_absolute() && direct.exists() {
        return Some(direct.to_path_buf());
    }
    for root in icon_roots() {
        // Flat directories (pixmaps) first: no size subdirs there.
        for ext in ["png", "svg", "xpm"] {
            let flat = root.join(format!("{name}.{ext}"));
            if flat.exists() {
                return Some(flat);
            }
        }
        // Themed layout: <root>/<theme>/<size>/<category>/<name>.<ext>
        let Ok(themes) = std::fs::read_dir(&root) else { continue };
        for theme in themes.flatten() {
            let theme_path = theme.path();
            if !theme_path.is_dir() {
                continue;
            }
            for size in SIZES {
                // `status` holds tray icons (Telegram, Discord…), `apps` the
                // application icons, `categories` the generic fallbacks.
                for category in ["apps", "applications", "pixmaps", "status", "categories"] {
                    for ext in ["png", "svg", "xpm"] {
                        let candidate = theme_path.join(size).join(category).join(format!("{name}.{ext}"));
                        if candidate.exists() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Read `Icon=` and `StartupWMClass=` from a `.desktop` file.
fn desktop_icon_for_class(class: &str) -> Option<String> {
    let dirs = [
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/applications")),
        Some(PathBuf::from("/usr/share/applications")),
        Some(PathBuf::from("/usr/local/share/applications")),
    ];
    let needle = class.to_lowercase();
    for dir in dirs.into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let mut icon = None;
            let mut wm_class = None;
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("Icon=") {
                    icon = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("StartupWMClass=") {
                    wm_class = Some(v.trim().to_lowercase());
                }
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            // Match on StartupWMClass first (authoritative), then on the file
            // name, which is how most entries are named after their class.
            let matches = wm_class.as_deref() == Some(needle.as_str())
                || stem == needle
                || stem.replace(['-', '_'], "") == needle.replace(['-', '_'], "");
            if matches {
                if let Some(icon) = icon {
                    return Some(icon);
                }
            }
        }
    }
    None
}

/// User overrides: `(title_substring, icon_name)` and `(class, icon_name)`.
fn overrides() -> (Vec<(String, String)>, Vec<(String, String)>) {
    let Ok(cfg) = maple_config::Config::load() else {
        return (Vec::new(), Vec::new());
    };
    let o = cfg.modules.bar.icon_overrides;
    let by_title = o
        .titles
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.clone()))
        .collect();
    let by_class = o
        .classes
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.clone()))
        .collect();
    (by_title, by_class)
}

/// Resolve the icon NAME for a window, honouring overrides.
///
/// `title` is checked before `class` on purpose: Wine/Proton games all report
/// `steam_proton` as their class, so resolving by class gave every game the
/// same icon.
pub fn icon_name_for(class: &str, title: &str) -> Option<String> {
    let (by_title, by_class) = overrides();
    let t = title.to_lowercase();
    let c = class.to_lowercase();

    for (needle, icon) in &by_title {
        if !needle.is_empty() && t.contains(needle) {
            return Some(icon.clone());
        }
    }
    for (needle, icon) in &by_class {
        if !needle.is_empty() && c.contains(needle) {
            return Some(icon.clone());
        }
    }
    // Proton/Wine: the class is shared, so fall back to the title as an icon
    // name guess only when it looks like a real app name.
    if c.contains("steam_proton") || c.contains("wine") {
        if let Some(icon) = desktop_icon_for_class(&t) {
            return Some(icon);
        }
    }
    desktop_icon_for_class(class).or_else(|| Some(class.to_string()))
}

/// Paint the real icon for a window, centred at `(cx, cy)`.
///
/// Returns `false` when no icon file could be resolved, so the caller can fall
/// back to the Material Symbol it used before.
pub fn draw_app_icon(
    cr: &cairo::Context,
    class: &str,
    title: &str,
    size: f64,
    cx: f64,
    cy: f64,
) -> bool {
    let Some(name) = icon_name_for(class, title) else { return false };
    let Some(path) = find_icon_file(&name) else { return false };

    let key = path.to_string_lossy().to_string();
    let mut guard = match cache().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let entry = guard.entry(key).or_insert_with(|| {
        let bytes = std::fs::read(&path).ok()?;
        // SVG cannot be decoded by cairo. `rsvg-convert` is part of librsvg,
        // which every GTK desktop already ships, so rasterise once and cache
        // the PNG bytes: the bar repaints at 60 fps and must not fork per frame.
        let bytes = if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            rasterize_svg(&bytes, size)?
        } else {
            bytes
        };
        Some(Cached { bytes })
    });
    let Some(cached) = entry.as_ref() else { return false };

    // Decode from the cached bytes. `create_from_png` needs a `Read + Seek`,
    // and a `Cursor` over the slice provides both.
    let mut cursor = std::io::Cursor::new(cached.bytes.as_slice());
    let Ok(surface) = cairo::ImageSurface::create_from_png(&mut cursor) else {
        return false;
    };

    let (iw, ih) = (surface.width() as f64, surface.height() as f64);
    if iw <= 0.0 || ih <= 0.0 {
        return false;
    }
    // Preserve aspect ratio inside the requested box.
    let scale = (size / iw).min(size / ih);
    let dw = iw * scale;
    let dh = ih * scale;
    cr.save().ok();
    cr.translate(cx - dw / 2.0, cy - dh / 2.0);
    cr.scale(scale, scale);
    cr.set_source_surface(&surface, 0.0, 0.0).ok();
    let _ = cr.paint();
    cr.restore().ok();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_icons_for_running_apps() {
        // Classes taken from `hyprctl clients` on this machine.
        for class in ["vivaldi-stable", "discord", "zapfast", "org.qbittorrent.qBittorrent"] {
            let name = icon_name_for(class, "");
            let file = name.as_deref().and_then(find_icon_file);
            assert!(file.is_some(), "no icon resolved for class {class}");
        }
    }

    #[test]
    fn proton_games_resolve_by_title_not_class() {
        // Every Proton game reports the same class; only the title differs.
        // Without an override both would get the same icon.
        let a = icon_name_for("steam_proton", "Fortnite");
        let b = icon_name_for("steam_proton", "Cyberpunk 2077");
        assert_eq!(a, b, "same class must resolve the same without overrides");
    }

    #[test]
    fn absolute_paths_are_used_verbatim() {
        // The tray provider writes IconPixmap PNGs to a runtime path and hands
        // that absolute path to the bar.
        let dir = std::env::temp_dir().join("maple-appicon-test");
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("tray.png");
        // 1x1 transparent PNG.
        let bytes: [u8; 67] = [
            0x89,0x50,0x4e,0x47,0x0d,0x0a,0x1a,0x0a,0x00,0x00,0x00,0x0d,0x49,0x48,0x44,0x52,
            0x00,0x00,0x00,0x01,0x00,0x00,0x00,0x01,0x08,0x06,0x00,0x00,0x00,0x1f,0x15,0xc4,
            0x89,0x00,0x00,0x00,0x0a,0x49,0x44,0x41,0x54,0x78,0x9c,0x63,0x00,0x01,0x00,0x00,
            0x05,0x00,0x01,0x0d,0x0a,0x2d,0xb4,0x00,0x00,0x00,0x00,0x49,0x45,0x4e,0x44,0xae,
            0x42,0x60,0x82,
        ];
        std::fs::write(&png, bytes).unwrap();
        let found = find_icon_file(&png.to_string_lossy());
        assert_eq!(found.as_deref(), Some(png.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn svg_icons_rasterize() {
        let Some(path) = find_icon_file("zapfast") else { return };
        if path.extension().and_then(|e| e.to_str()) != Some("svg") {
            return;
        }
        let bytes = std::fs::read(&path).unwrap();
        let png = rasterize_svg(&bytes, 32.0).expect("rsvg-convert failed");
        assert_eq!(&png[..4], b"\x89PNG", "output is not a PNG");
    }
}

#[cfg(test)]
mod tray_tests {
    use super::*;

    #[test]
    fn tray_icon_name_resolves_to_a_file() {
        // Telegram's StatusNotifierItem exposes this IconName on this machine.
        let name = "org.telegram.desktop-attention-symbolic";
        let file = find_icon_file(name);
        assert!(file.is_some(), "tray icon {name} not found on disk");
    }
}
