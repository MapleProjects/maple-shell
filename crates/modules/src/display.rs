//! Display (monitor) configuration: read the live state from Hyprland, apply
//! changes through the Lua API and persist them in `~/.config/hypr/monitors.lua`.
//!
//! This mirrors end4-pC's `MonitorConfigOption`: the settings panel edits the
//! same `hl.monitor({...})` blocks the compositor reads at startup, so a change
//! made here survives a reboot and is visible to `hyprctl monitors`.
//!
//! Why `hyprctl eval` and not `hyprctl keyword monitor`:
//! this Hyprland runs a Lua config, and `keyword monitor` answers
//! `unknown request`. The Lua form `hl.monitor({...})` is the one that works.

use serde_json::Value;
use std::path::PathBuf;

/// One monitor as the settings panel sees it.
#[derive(Debug, Clone, Default)]
pub struct Monitor {
    pub name: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    /// 0 = normal, 1 = 90°, 2 = 180°, 3 = 270°.
    pub transform: u32,
    pub disabled: bool,
    pub focused: bool,
    /// Modes the compositor reports, e.g. `1920x1080@120.21Hz`.
    pub available_modes: Vec<String>,
    /// `true` when the monitor is currently enabled.
    pub enabled: bool,
}

impl Monitor {
    /// `1920x1080@120.21` — the form `hl.monitor` expects in `mode`.
    pub fn mode_string(&self) -> String {
        format!("{}x{}@{:.2}", self.width, self.height, self.refresh)
    }

    /// Human label for the mode picker.
    pub fn mode_label(&self) -> String {
        format!("{}x{} @ {:.0} Hz", self.width, self.height, self.refresh)
    }
}

/// Path of the Lua file that declares the monitors.
pub fn monitors_lua_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/maple"));
    home.join(".config/hypr/monitors.lua")
}

/// Read the live monitor list from `hyprctl monitors -j`.
pub fn read_monitors() -> Vec<Monitor> {
    let Ok(out) = std::process::Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return Vec::new();
    };
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .map(|m| {
            let disabled = m["disabled"].as_bool().unwrap_or(false);
            Monitor {
                name: m["name"].as_str().unwrap_or("").to_string(),
                description: m["description"].as_str().unwrap_or("").to_string(),
                width: m["width"].as_u64().unwrap_or(0) as u32,
                height: m["height"].as_u64().unwrap_or(0) as u32,
                refresh: m["refreshRate"].as_f64().unwrap_or(0.0),
                x: m["x"].as_i64().unwrap_or(0) as i32,
                y: m["y"].as_i64().unwrap_or(0) as i32,
                scale: m["scale"].as_f64().unwrap_or(1.0),
                transform: m["transform"].as_u64().unwrap_or(0) as u32,
                disabled,
                focused: m["focused"].as_bool().unwrap_or(false),
                available_modes: m["availableModes"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
                enabled: !disabled,
            }
        })
        .collect()
}

/// Apply one monitor's settings live through the Lua API.
///
/// `hyprctl eval` runs the snippet in the compositor; `hl.monitor({...})`
/// reconfigures the output immediately, exactly like a config reload would.
pub fn apply_monitor(m: &Monitor) -> Result<(), String> {
    let mut fields = vec![format!("output = \"{}\"", m.name)];
    if m.disabled {
        fields.push("disabled = true".to_string());
    } else {
        fields.push(format!("mode = \"{}\"", m.mode_string()));
        fields.push(format!("position = \"{}x{}\"", m.x, m.y));
        fields.push(format!("scale = {}", m.scale));
        if m.transform != 0 {
            fields.push(format!("transform = {}", m.transform));
        }
    }
    let code = format!("hl.monitor({{ {} }})", fields.join(", "));
    let out = std::process::Command::new("hyprctl")
        .args(["eval", &code])
        .output()
        .map_err(|e| format!("hyprctl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

/// Persist one monitor's settings into `~/.config/hypr/monitors.lua`.
///
/// The file is a list of `hl.monitor({ ... })` blocks. Each block is rewritten
/// in place (or appended when the output has no block yet), keeping every
/// field this panel does not manage (bitdepth, cm, luminance…) untouched.
pub fn save_monitor(m: &Monitor) -> Result<(), String> {
    let path = monitors_lua_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = upsert_block(&text, m);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, updated).map_err(|e| format!("no se pudo escribir {}: {e}", path.display()))
}

/// Rewrite the block for `m.name`, or append a new one.
fn upsert_block(text: &str, m: &Monitor) -> String {
    let mut blocks: Vec<(Option<String>, Vec<String>)> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut in_block = false;
    let mut balance: i32 = 0;

    for line in text.lines() {
        if !in_block {
            if line.contains("hl.monitor") {
                in_block = true;
                balance = 0;
                current.clear();
            } else {
                blocks.push((None, vec![line.to_string()]));
                continue;
            }
        }
        current.push(line.to_string());
        balance += line.matches('(').count() as i32 + line.matches('{').count() as i32;
        balance -= line.matches(')').count() as i32 + line.matches('}').count() as i32;
        if balance <= 0 {
            let joined = current.join("\n");
            let output = extract_output(&joined);
            blocks.push((output, std::mem::take(&mut current)));
            in_block = false;
        }
    }
    if in_block && !current.is_empty() {
        blocks.push((None, current));
    }

    let mut replaced = false;
    let mut out: Vec<String> = Vec::new();
    for (output, lines) in blocks {
        if output.as_deref() == Some(m.name.as_str()) {
            // Keep the fields this panel does not manage (bitdepth, cm,
            // luminance, vrr…) so editing the scale does not silently drop
            // the HDR configuration of the output.
            let existing = lines.join("\n");
            out.push(render_block(m, &existing));
            replaced = true;
        } else {
            out.extend(lines);
        }
    }
    if !replaced {
        if !out.is_empty() && !out.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
            out.push(String::new());
        }
        out.push(render_block(m, ""));
    }
    let mut result = out.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn extract_output(block: &str) -> Option<String> {
    let idx = block.find("output")?;
    let rest = &block[idx..];
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')? + start;
    Some(rest[start..end].to_string())
}

/// Fields this panel owns. Everything else in an existing block is carried
/// over verbatim so editing the scale does not wipe the HDR setup.
const MANAGED_FIELDS: [&str; 5] = ["output", "mode", "position", "scale", "transform"];

/// Render the block for one monitor, preserving the fields this panel does not
/// manage by reading them back from the existing block.
fn render_block(m: &Monitor, existing: &str) -> String {
    let mut lines = vec!["hl.monitor({".to_string()];
    lines.push(format!("    output = \"{}\",", m.name));
    if m.disabled {
        lines.push("    disabled = true,".to_string());
    } else {
        lines.push(format!("    mode = \"{}\",", m.mode_string()));
        lines.push(format!("    position = \"{}x{}\",", m.x, m.y));
        lines.push(format!("    scale = {},", m.scale));
        if m.transform != 0 {
            lines.push(format!("    transform = {},", m.transform));
        }
    }
    // Carry over every field the panel does not manage.
    for line in existing.lines() {
        let trimmed = line.trim();
        let Some((key, _)) = trimmed.split_once('=') else { continue };
        let key = key.trim();
        if key.is_empty() || MANAGED_FIELDS.contains(&key) || key == "disabled" {
            continue;
        }
        // Re-indent to the block's own style.
        lines.push(format!("    {trimmed}"));
    }
    lines.push("})".to_string());
    lines.join("\n")
}

/// Cycle the transform: 0 → 1 → 2 → 3 → 0.
pub fn next_transform(current: u32) -> u32 {
    (current + 1) % 4
}

/// Human label for a transform value.
pub fn transform_label(t: u32) -> &'static str {
    match t {
        1 => "90°",
        2 => "180°",
        3 => "270°",
        _ => "Normal",
    }
}

/// Material Symbol for a transform value.
pub fn transform_icon(t: u32) -> &'static str {
    match t {
        1 => "rotate_90_degrees_cw",
        2 => "screen_rotation",
        3 => "rotate_90_degrees_ccw",
        _ => "screen_rotation_alt",
    }
}

/// Pick the next available mode after the current one, wrapping around.
///
/// `available_modes` comes from Hyprland as `1920x1080@120.21Hz`; the current
/// mode is matched by its `WxH@R` prefix so a small refresh rounding
/// difference does not break the cycle.
pub fn next_mode(m: &Monitor) -> Option<(u32, u32, f64)> {
    if m.available_modes.is_empty() {
        return None;
    }
    let current = format!("{}x{}@", m.width, m.height);
    let idx = m
        .available_modes
        .iter()
        .position(|s| s.starts_with(&current) && (s.contains(&format!("@{:.2}", m.refresh)) || s.contains(&format!("@{:.0}", m.refresh))))
        .unwrap_or(0);
    let next = &m.available_modes[(idx + 1) % m.available_modes.len()];
    parse_mode(next)
}

/// Parse `1920x1080@120.21Hz` into `(width, height, refresh)`.
pub fn parse_mode(s: &str) -> Option<(u32, u32, f64)> {
    let s = s.trim_end_matches("Hz");
    let (res, refresh) = s.split_once('@')?;
    let (w, h) = res.split_once('x')?;
    Some((
        w.parse().ok()?,
        h.parse().ok()?,
        refresh.parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprland_mode_strings() {
        assert_eq!(parse_mode("1920x1080@120.21Hz"), Some((1920, 1080, 120.21)));
        assert_eq!(parse_mode("2560x1440@59.95Hz"), Some((2560, 1440, 59.95)));
        assert_eq!(parse_mode("garbage"), None);
    }

    #[test]
    fn upsert_rewrites_only_the_matching_block() {
        let original = "hl.monitor({\n    output = \"eDP-1\",\n    scale = 1,\n})\n\nhl.monitor({\n    output = \"HDMI-A-1\",\n    mode = \"1920x1080@60\",\n})\n";
        let m = Monitor {
            name: "eDP-1".into(),
            width: 1920,
            height: 1080,
            refresh: 120.21,
            x: 0,
            y: 0,
            scale: 1.25,
            transform: 0,
            disabled: false,
            ..Default::default()
        };
        let out = upsert_block(original, &m);
        assert!(out.contains("scale = 1.25"), "scale not updated: {out}");
        assert!(out.contains("mode = \"1920x1080@120.21\""), "mode missing: {out}");
        assert!(out.contains("output = \"HDMI-A-1\""), "other block lost: {out}");
        assert_eq!(out.matches("hl.monitor").count(), 2, "block count changed: {out}");
    }

    #[test]
    fn unmanaged_fields_survive_an_edit() {
        // The HDMI block carries HDR settings this panel does not expose.
        // Editing the scale must not wipe them.
        let original = "hl.monitor({\n    output = \"HDMI-A-1\",\n    mode = \"1920x1080@60\",\n    bitdepth = 10,\n    cm = \"hdr\",\n    max_luminance = 250,\n    scale = 1,\n})\n";
        let m = Monitor {
            name: "HDMI-A-1".into(),
            width: 1920,
            height: 1080,
            refresh: 60.0,
            x: 1920,
            y: 0,
            scale: 1.25,
            transform: 0,
            disabled: false,
            ..Default::default()
        };
        let out = upsert_block(original, &m);
        assert!(out.contains("scale = 1.25"), "scale not updated: {out}");
        assert!(out.contains("bitdepth = 10"), "bitdepth lost: {out}");
        assert!(out.contains("cm = \"hdr\""), "cm lost: {out}");
        assert!(out.contains("max_luminance = 250"), "luminance lost: {out}");
        assert_eq!(out.matches("scale =").count(), 1, "duplicate scale: {out}");
    }

    #[test]
    fn upsert_appends_a_missing_block() {
        let original = "hl.monitor({\n    output = \"eDP-1\",\n    scale = 1,\n})\n";
        let m = Monitor {
            name: "DP-3".into(),
            width: 2560,
            height: 1440,
            refresh: 144.0,
            x: 1920,
            y: 0,
            scale: 1.0,
            transform: 0,
            disabled: false,
            ..Default::default()
        };
        let out = upsert_block(original, &m);
        assert_eq!(out.matches("hl.monitor").count(), 2);
        assert!(out.contains("output = \"DP-3\""));
        assert!(out.contains("position = \"1920x0\""));
    }

    #[test]
    fn transform_cycles_through_four_values() {
        assert_eq!(next_transform(0), 1);
        assert_eq!(next_transform(1), 2);
        assert_eq!(next_transform(2), 3);
        assert_eq!(next_transform(3), 0);
    }
}
