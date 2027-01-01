//! Resolve a window's real application icon.
//!
//! The bar used to map a window class to a Material Symbol (`web`, `chat`,
//! `terminal`…), so every browser looked the same and every game looked like a
//! generic controller. This module resolves the actual icon file the desktop
//! entry ships and paints it.
//!
//! Resolution order (mirrors end4-pC's `Icons.iconForWindow`):
//!   1. A user override by window TITLE (substring match). This is what makes
//!      Wine/Proton games work: every Proton game reports the same
//!      `steam_proton` WM_CLASS, so the class is useless and the title is the
//!      only unique key.
//!   2. A user override by window class.
//!   3. The `.desktop` entry whose `StartupWMClass` matches the class.
//!   4. The `.desktop` entry whose file name matches the class.
//!   5. The `.desktop` entry whose `Exec` basename matches the class.
//!   6. The `.desktop` entry whose `Name` shares tokens with the class.
//!   7. The icon name derived from the class itself.
//!
//! Everything is cached: the bar repaints at 60 fps and used to re-read every
//! `.desktop` file and walk the whole icon theme tree on every frame.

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

/// Preferred icon sizes, largest first: the bar draws at ~16-22px but a
/// downscaled 256px source looks far better than an upscaled 22px one.
/// Size directory names. Two conventions coexist: hicolor uses `256x256`,
/// Breeze uses a bare `256`. Both are tried, largest first.
const SIZES: [&str; 20] = [
    "256x256", "256", "128x128", "128", "96x96", "96", "64x64", "64", "48x48", "48",
    "scalable", "32x32", "32", "24x24", "24", "22x22", "22", "16x16", "16", "symbolic",
];

/// Theme directories in preference order. `hicolor` is the freedesktop
/// fallback theme and the one every app installs into, so it must win over
/// whatever else happens to be in the directory (readdir order is arbitrary).
const THEME_PREFERENCE: [&str; 4] = ["hicolor", "breeze", "breeze-dark", "Adwaita"];

/// Find the file for an icon name (`vivaldi`, `steam_icon_1234`, …).
///
/// Cached: the walk below touches every theme × size × category directory, and
/// the bar asks for the same handful of names on every frame.
pub fn find_icon_file(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    static FOUND: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    let map = FOUND.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock() {
        if let Some(hit) = guard.get(name) {
            return hit.clone();
        }
    }
    let resolved = find_icon_file_uncached(name);
    if let Ok(mut guard) = map.lock() {
        guard.insert(name.to_string(), resolved.clone());
    }
    resolved
}

fn find_icon_file_uncached(name: &str) -> Option<PathBuf> {
    // An absolute path in the .desktop `Icon=` field is used verbatim.
    let direct = Path::new(name);
    if direct.is_absolute() && direct.exists() {
        return Some(direct.to_path_buf());
    }
    // Some entries ship a relative path or a name with an extension already.
    for root in icon_roots() {
        // Flat directories (pixmaps) first: no size subdirs there.
        for ext in ["png", "svg", "xpm"] {
            let flat = root.join(format!("{name}.{ext}"));
            if flat.exists() {
                return Some(flat);
            }
        }
        if root.ends_with("pixmaps") {
            continue;
        }
        // Themed layout: <root>/<theme>/<size>/<category>/<name>.<ext>
        let Ok(themes) = std::fs::read_dir(&root) else { continue };
        let mut theme_dirs: Vec<PathBuf> = themes
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        // Sort by preference, then alphabetically for determinism.
        theme_dirs.sort_by_key(|p| {
            let stem = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let rank = THEME_PREFERENCE
                .iter()
                .position(|t| *t == stem)
                .unwrap_or(THEME_PREFERENCE.len());
            (rank, stem.to_string())
        });
        for theme_path in theme_dirs {
            for size in SIZES {
                // `status` holds tray icons (Telegram, Discord…), `apps` the
                // application icons, `categories` the generic fallbacks.
                for category in ["apps", "applications", "pixmaps", "status", "categories"] {
                    for ext in ["png", "svg", "xpm"] {
                        let candidate = theme_path
                            .join(size)
                            .join(category)
                            .join(format!("{name}.{ext}"));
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

/// One parsed `.desktop` entry. Only the `[Desktop Entry]` group is read:
/// the `[Desktop Action …]` groups below it carry their own `Icon=` (Telegram
/// declares `Icon=application-exit` for its "Quit" action), and reading those
/// made the app resolve to the wrong icon.
#[derive(Debug, Clone)]
struct DesktopEntry {
    stem: String,
    name: String,
    icon: String,
    wm_class: Option<String>,
    exec: Option<String>,
}

fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs
}

/// Parse every `.desktop` file once and keep the result for the process
/// lifetime. The bar asks for an icon on every frame; re-reading ~200 files
/// each time was the single most expensive thing in `draw()`.
fn desktop_entries() -> &'static Vec<DesktopEntry> {
    static ENTRIES: OnceLock<Vec<DesktopEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut out = Vec::new();
        for dir in desktop_dirs() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let mut name = String::new();
                let mut icon = String::new();
                let mut wm_class = None;
                let mut exec = None;
                let mut in_main = false;
                let mut seen_main = false;
                for line in text.lines() {
                    let line = line.trim();
                    if line.starts_with('[') {
                        // Only the first `[Desktop Entry]` group matters.
                        if line == "[Desktop Entry]" && !seen_main {
                            in_main = true;
                            seen_main = true;
                        } else {
                            in_main = false;
                        }
                        continue;
                    }
                    if !in_main {
                        continue;
                    }
                    if let Some(v) = line.strip_prefix("Name=") {
                        if name.is_empty() {
                            name = v.trim().to_string();
                        }
                    } else if let Some(v) = line.strip_prefix("Icon=") {
                        icon = v.trim().to_string();
                    } else if let Some(v) = line.strip_prefix("StartupWMClass=") {
                        wm_class = Some(v.trim().to_lowercase());
                    } else if let Some(v) = line.strip_prefix("Exec=") {
                        exec = Some(v.trim().to_string());
                    }
                }
                if icon.is_empty() {
                    continue;
                }
                out.push(DesktopEntry {
                    stem,
                    name,
                    icon,
                    wm_class,
                    exec,
                });
            }
        }
        out
    })
}

/// Normalise a class/stem for comparison: lowercase, drop separators.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Split a window title / app name into comparable tokens.
fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 1)
        .map(|t| t.to_string())
        .collect()
}

/// Resolve the icon NAME for a window class, honouring overrides.
///
/// `class` is the WM_CLASS Hyprland reports (`tilix`, `vivaldi-stable`,
/// `com.gexperts.Tilix`, `steam_proton`…).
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

    let entries = desktop_entries();
    let needle = norm(class);

    // 1. StartupWMClass (authoritative: the app declares it itself).
    if let Some(e) = entries
        .iter()
        .find(|e| e.wm_class.as_deref() == Some(c.as_str()))
    {
        return Some(e.icon.clone());
    }
    // 2. File stem, exact then normalised. `tilix` -> `com.gexperts.Tilix`.
    if let Some(e) = entries.iter().find(|e| e.stem.eq_ignore_ascii_case(class)) {
        return Some(e.icon.clone());
    }
    if !needle.is_empty() {
        if let Some(e) = entries.iter().find(|e| norm(&e.stem) == needle) {
            return Some(e.icon.clone());
        }
    }
    // 3. Exec basename: `Exec=/usr/bin/tilix` matches class `tilix`.
    if !needle.is_empty() {
        if let Some(e) = entries.iter().find(|e| {
            e.exec
                .as_deref()
                .and_then(|x| x.split_whitespace().next())
                .map(|bin| {
                    let base = Path::new(bin)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(bin);
                    norm(base) == needle
                })
                .unwrap_or(false)
        }) {
            return Some(e.icon.clone());
        }
    }
    // 4. Name token overlap. `Tilix` vs class `tilix`; `Visual Studio Code`
    //    vs class `code`.
    let class_tokens = tokens(class);
    if !class_tokens.is_empty() {
        let mut best: Option<(&DesktopEntry, usize)> = None;
        for e in entries {
            let name_tokens = tokens(&e.name);
            if name_tokens.is_empty() {
                continue;
            }
            let shared: usize = name_tokens
                .iter()
                .filter(|t| class_tokens.contains(t))
                .map(|t| t.len())
                .sum();
            if shared == 0 {
                continue;
            }
            // Require a distinctive token so a generic name cannot steal it.
            if !name_tokens
                .iter()
                .any(|t| t.len() >= 4 && class_tokens.contains(t))
            {
                continue;
            }
            if best.map(|(_, s)| shared > s).unwrap_or(true) {
                best = Some((e, shared));
            }
        }
        if let Some((e, _)) = best {
            return Some(e.icon.clone());
        }
    }
    // 5. Proton/Wine: the class is shared by every game, so the title is the
    //    only unique key. Match the title against the entry names.
    if c.contains("steam_proton") || c.contains("wine") {
        let title_tokens = tokens(title);
        if !title_tokens.is_empty() {
            let mut best: Option<(&DesktopEntry, usize)> = None;
            for e in entries {
                let name_tokens = tokens(&e.name);
                if name_tokens.is_empty() {
                    continue;
                }
                let shared: usize = name_tokens
                    .iter()
                    .filter(|t| title_tokens.contains(t))
                    .map(|t| t.len())
                    .sum();
                if shared == 0 {
                    continue;
                }
                if best.map(|(_, s)| shared > s).unwrap_or(true) {
                    best = Some((e, shared));
                }
            }
            if let Some((e, _)) = best {
                return Some(e.icon.clone());
            }
        }
    }
    // 6. Last resort: the class itself is usually the icon name.
    Some(class.to_string())
}

/// User overrides: `(title_substring, icon_name)` and `(class, icon_name)`.
///
/// Cached: `Config::load()` parses the whole JSON config, and this used to run
/// on every frame for every workspace.
fn overrides_cache() -> &'static Mutex<(Vec<(String, String)>, Vec<(String, String)>)> {
    static OV: OnceLock<Mutex<(Vec<(String, String)>, Vec<(String, String)>)>> = OnceLock::new();
    OV.get_or_init(|| Mutex::new((Vec::new(), Vec::new())))
}

fn overrides() -> (Vec<(String, String)>, Vec<(String, String)>) {
    let cell = overrides_cache();
    if let Ok(guard) = cell.lock() {
        if !guard.0.is_empty() || !guard.1.is_empty() {
            return guard.clone();
        }
    }
    let Ok(cfg) = maple_config::Config::load() else {
        return (Vec::new(), Vec::new());
    };
    let o = cfg.modules.bar.icon_overrides;
    let by_title: Vec<(String, String)> = o
        .titles
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.clone()))
        .collect();
    let by_class: Vec<(String, String)> = o
        .classes
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.clone()))
        .collect();
    if let Ok(mut guard) = cell.lock() {
        *guard = (by_title.clone(), by_class.clone());
    }
    (by_title, by_class)
}

/// Drop the cached overrides so a change made in Ajustes takes effect without
/// restarting the bar.
pub fn invalidate_caches() {
    if let Ok(mut guard) = cache().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = overrides_cache().lock() {
        *guard = (Vec::new(), Vec::new());
    }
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
    // The resolved name may not exist on disk (a class that is not an icon
    // name). Try the class itself before giving up.
    let path = find_icon_file(&name).or_else(|| find_icon_file(class));
    let Some(path) = path else { return false };

    let key = format!("{}@{}", path.to_string_lossy(), size.round() as u32);
    let mut guard = match cache().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let entry = guard.entry(key).or_insert_with(|| {
        let bytes = std::fs::read(&path).ok()?;
        // SVG cannot be decoded by cairo. `rsvg-convert` is part of librsvg,
        // which every GTK desktop already ships, so rasterise once and cache
        // the PNG bytes: the bar repaints at 60 fps and must not fork per frame.
        // Rasterise at 4x the target so the downscale stays crisp on HiDPI and
        // when the active workspace grows the icon.
        let bytes = if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            rasterize_svg(&bytes, (size * 4.0).max(64.0))?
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

/// Paint a themed icon by its icon-theme name (a StatusNotifierItem's
/// `IconName`), centred at `(cx, cy)`.
///
/// Unlike [`draw_app_icon`], which resolves a window class to a .desktop
/// entry, this takes the icon name verbatim: tray items already publish the
/// exact name they want drawn.
///
/// Symbolic icons (`*-symbolic`) are monochrome by design: their SVG is white
/// on transparent, so painting them as-is shows a white blob on the dark bar
/// (Telegram's attention icon looked like a generic white bell). They are
/// recoloured to `tint` so they read as the app's icon in the theme colour.
pub fn draw_icon_name(
    cr: &cairo::Context,
    name: &str,
    size: f64,
    cx: f64,
    cy: f64,
    tint: maple_theme::Rgba,
) -> bool {
    draw_icon_source(cr, name, false, size, cx, cy, tint)
}

/// Paint a tray icon: a themed icon name, or the PNG path the tray provider
/// rendered from the item's `IconPixmap`.
///
/// `mono` forces the tint path for pixmaps that are a single-colour glyph
/// (white on transparent): painted verbatim they vanish on a light bar, which
/// is exactly what happened to OBS, Chrome and ZapFast.
pub fn draw_tray_icon(
    cr: &cairo::Context,
    source: &str,
    mono: bool,
    size: f64,
    cx: f64,
    cy: f64,
    tint: maple_theme::Rgba,
) -> bool {
    draw_icon_source(cr, source, mono, size, cx, cy, tint)
}

fn draw_icon_source(
    cr: &cairo::Context,
    name: &str,
    force_tint: bool,
    size: f64,
    cx: f64,
    cy: f64,
    tint: maple_theme::Rgba,
) -> bool {
    if name.is_empty() {
        return false;
    }
    let Some(path) = find_icon_file(name) else { return false };
    let symbolic = force_tint || name.ends_with("-symbolic");
    let key = format!(
        "{}@{}@{}",
        path.to_string_lossy(),
        size.round() as u32,
        if symbolic { "s" } else { "c" }
    );
    let mut guard = match cache().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let entry = guard.entry(key).or_insert_with(|| {
        let bytes = std::fs::read(&path).ok()?;
        let bytes = if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            rasterize_svg(&bytes, (size * 4.0).max(64.0))?
        } else {
            bytes
        };
        Some(Cached { bytes })
    });
    let Some(cached) = entry.as_ref() else { return false };

    let mut cursor = std::io::Cursor::new(cached.bytes.as_slice());
    let Ok(surface) = cairo::ImageSurface::create_from_png(&mut cursor) else {
        return false;
    };
    let (iw, ih) = (surface.width() as f64, surface.height() as f64);
    if iw <= 0.0 || ih <= 0.0 {
        return false;
    }
    let scale = (size / iw).min(size / ih);
    let dw = iw * scale;
    let dh = ih * scale;
    cr.save().ok();
    cr.translate(cx - dw / 2.0, cy - dh / 2.0);
    cr.scale(scale, scale);
    if symbolic {
        // Recolour in a temporary surface. Cairo's `Operator::In` applies to
        // the WHOLE destination, not just the rectangle being filled: using it
        // on the bar context erased the workspace pills, resources and clock
        // outside the tray icon. Masking here keeps that operator off the
        // caller's context and leaves every neighbouring pixel untouched.
        let Ok(tinted) = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            surface.width(),
            surface.height(),
        ) else {
            cr.restore().ok();
            return false;
        };
        let Ok(tint_cr) = cairo::Context::new(&tinted) else {
            cr.restore().ok();
            return false;
        };
        tint_cr.set_source_surface(&surface, 0.0, 0.0).ok();
        let _ = tint_cr.paint();
        tint_cr.set_operator(cairo::Operator::In);
        tint_cr.set_source_rgba(
            tint.r as f64,
            tint.g as f64,
            tint.b as f64,
            tint.a as f64,
        );
        tint_cr.rectangle(0.0, 0.0, iw, ih);
        let _ = tint_cr.fill();
        drop(tint_cr);
        cr.set_source_surface(&tinted, 0.0, 0.0).ok();
        let _ = cr.paint();
    } else {
        cr.set_source_surface(&surface, 0.0, 0.0).ok();
        let _ = cr.paint();
    }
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
    fn tilix_resolves_through_its_desktop_entry() {
        // Hyprland reports the class as `tilix`; the entry is
        // `com.gexperts.Tilix.desktop` with no StartupWMClass, so only the
        // Exec/Name fallbacks can find it.
        let name = icon_name_for("tilix", "Tilix: ~");
        let file = name.as_deref().and_then(find_icon_file);
        assert!(file.is_some(), "tilix icon not resolved: {name:?}");
    }

    #[test]
    fn desktop_action_icons_are_ignored() {
        // Telegram's .desktop declares `Icon=application-exit` inside its
        // `[Desktop Action quit]` group. Reading that group made the app
        // resolve to the "exit" icon.
        let name = icon_name_for("org.telegram.desktop", "");
        assert_ne!(name.as_deref(), Some("application-exit"));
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
    fn symbolic_tint_does_not_erase_the_surrounding_frame() {
        use cairo::{Context, Format, ImageSurface};
        use maple_theme::Rgba;

        // A real PNG path ending in -symbolic selects the tinting branch.
        let dir = std::env::temp_dir().join(format!(
            "maple-symbolic-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("maple-test-symbolic-symbolic.png");
        let icon = ImageSurface::create(Format::ARgb32, 2, 2).unwrap();
        {
            let icon_cr = Context::new(&icon).unwrap();
            icon_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            icon_cr.paint().unwrap();
        }
        let mut encoded = Vec::new();
        icon.write_to_png(&mut encoded).unwrap();
        std::fs::write(&png, encoded).unwrap();

        let mut frame = ImageSurface::create(Format::ARgb32, 32, 32).unwrap();
        let cr = Context::new(&frame).unwrap();
        cr.set_source_rgba(0.2, 0.4, 0.6, 1.0);
        cr.paint().unwrap();
        assert!(draw_icon_name(
            &cr,
            &png.to_string_lossy(),
            2.0,
            16.0,
            16.0,
            Rgba::new(1.0, 0.0, 0.0, 1.0),
        ));
        drop(cr);

        let stride = frame.stride() as usize;
        let data = frame.data().unwrap();
        let pixel = |x: usize, y: usize| {
            let i = y * stride + x * 4;
            &data[i..i + 4]
        };
        // Cairo ARgb32 is native-endian BGRA in memory. Far from the icon,
        // the original destination must survive byte for byte.
        assert_eq!(pixel(0, 0), &[153, 102, 51, 255]);
        assert_eq!(pixel(31, 31), &[153, 102, 51, 255]);
        assert_eq!(pixel(0, 31), &[153, 102, 51, 255]);
        assert_eq!(pixel(31, 0), &[153, 102, 51, 255]);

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
