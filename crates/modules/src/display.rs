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
#[derive(Debug, Clone, Default, PartialEq)]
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
    /// Output whose image this monitor mirrors, or `None` when independent.
    /// Hyprland calls this field `mirror`; `monitors -j` reports `mirrorOf`.
    pub mirror_of: Option<String>,
}

/// Presentation mode shared by every connected output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationMode {
    /// Every enabled output has an independent area in the desktop.
    Extend,
    /// Every other enabled output mirrors `source`.
    Duplicate,
    /// Only `source` remains enabled; all other outputs are disabled.
    Single,
    /// Outputs were arranged manually and do not match a preset exactly.
    Custom,
}

impl PresentationMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Extend => "Extender",
            Self::Duplicate => "Duplicar",
            Self::Single => "Solo esta pantalla",
            Self::Custom => "Personalizado",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Extend => "open_in_full",
            Self::Duplicate => "content_copy",
            Self::Single => "desktop_windows",
            Self::Custom => "tune",
        }
    }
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

/// Read every output from `hyprctl monitors all -j`, including disabled ones.
///
/// Plain `monitors -j` omits a connected but disabled output. That made an
/// HDMI cable look undetected and left no way to re-enable it from the panel.
/// Used once when the panel opens and after an explicit user edit. Hotplug
/// updates arrive through `hyprland.monitors` and use [`monitors_from_json`],
/// so drawing the page never needs to fork `hyprctl`.
pub fn read_monitors() -> Vec<Monitor> {
    let Ok(out) = std::process::Command::new("hyprctl")
        .args(["monitors", "all", "-j"])
        .output()
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return Vec::new();
    };
    monitors_from_json(&v)
}

/// Convert a `hyprctl monitors -j` payload into the panel's monitor model.
/// The same parser is used for direct reads and IPC snapshots.
pub fn monitors_from_json(v: &Value) -> Vec<Monitor> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    // `mirrorOf` is a name on some Hyprland versions and a numeric output ID
    // on others. Resolve IDs against the same snapshot before building models.
    let id_names: std::collections::HashMap<String, String> = arr
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_i64()?;
            let name = m["name"].as_str()?;
            Some((id.to_string(), name.to_string()))
        })
        .collect();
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
                mirror_of: m["mirrorOf"]
                    .as_str()
                    .filter(|name| !name.is_empty() && *name != "none")
                    .map(|name| {
                        id_names
                            .get(name)
                            .cloned()
                            .unwrap_or_else(|| name.to_string())
                    }),
            }
        })
        .collect()
}

/// Keep the edited output selected across a hotplug refresh.
///
/// Indices are not stable when an output is added or removed, so selection is
/// reconciled by name. If that output disappeared, prefer the focused output
/// and otherwise fall back to the first one.
pub fn reconcile_monitor_selection(
    current: &[Monitor],
    selected: usize,
    fresh: &[Monitor],
) -> usize {
    if fresh.is_empty() {
        return 0;
    }
    if let Some(name) = current.get(selected).map(|m| m.name.as_str()) {
        if let Some(index) = fresh.iter().position(|m| m.name == name) {
            return index;
        }
    }
    fresh
        .iter()
        .position(|m| m.focused)
        .unwrap_or(0)
}

/// Infer the current presentation mode from the compositor snapshot.
pub fn presentation_mode(monitors: &[Monitor], _selected: usize) -> PresentationMode {
    let enabled: Vec<&Monitor> = monitors.iter().filter(|m| m.enabled).collect();
    if enabled.len() <= 1 {
        return PresentationMode::Single;
    }
    if enabled.iter().any(|m| m.mirror_of.is_some()) {
        return PresentationMode::Duplicate;
    }

    // A true extended layout has no overlapping outputs. Comparing only with
    // the selected output misclassified three-monitor and same-position setups.
    for (index, a) in enabled.iter().enumerate() {
        for b in enabled.iter().skip(index + 1) {
            if rectangles_overlap(a, b) {
                return PresentationMode::Custom;
            }
        }
    }
    PresentationMode::Extend
}

/// Whether two enabled outputs occupy the same logical desktop area.
fn rectangles_overlap(a: &Monitor, b: &Monitor) -> bool {
    let (aw, ah) = logical_size(a);
    let (bw, bh) = logical_size(b);
    a.x < b.x + bw && a.x + aw > b.x && a.y < b.y + bh && a.y + ah > b.y
}

/// Scaled and transformed output size, matching Hyprland's layout units.
fn logical_size(m: &Monitor) -> (i32, i32) {
    let (width, height) = if m.transform % 2 == 1 {
        (m.height, m.width)
    } else {
        (m.width, m.height)
    };
    let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
    (
        ((width as f64 / scale).round() as i32).max(1),
        ((height as f64 / scale).round() as i32).max(1),
    )
}

/// Compute every output's configuration for a presentation mode.
///
/// `source` is the selected output. Extend places outputs left-to-right using
/// their scaled/transformed logical size. Duplicate leaves the source
/// independent and points every other output at it. Single disables the rest.
pub fn presentation_layout(
    monitors: &[Monitor],
    source: usize,
    mode: PresentationMode,
) -> Result<Vec<Monitor>, String> {
    let source_monitor = monitors
        .get(source)
        .ok_or_else(|| "Selecciona una pantalla válida".to_string())?;
    if mode != PresentationMode::Single && monitors.len() < 2 {
        return Err("Conecta otra pantalla para usar este modo".into());
    }

    if mode == PresentationMode::Custom {
        return Err("Personalizado es un estado de solo lectura; elige Extender, Duplicar o Solo esta pantalla".into());
    }

    let mut layout = monitors.to_vec();
    // A disabled output can report 0x0 and no refresh. Resolve its real mode
    // before deriving positions; otherwise Extender and Duplicar would fail
    // while trying to reactivate it instead of using availableModes.
    for monitor in &mut layout {
        if monitor.width == 0 || monitor.height == 0 || monitor.refresh <= 0.0 {
            if let Some((width, height, refresh)) = mode_for_enable(monitor) {
                monitor.width = width;
                monitor.height = height;
                monitor.refresh = refresh;
            }
        }
    }
    match mode {
        PresentationMode::Extend => {
            let mut next_x = 0;
            for monitor in &mut layout {
                monitor.mirror_of = None;
                monitor.disabled = false;
                monitor.enabled = true;
                monitor.x = next_x;
                monitor.y = 0;
                next_x += logical_width(monitor).max(1);
            }
        }
        PresentationMode::Duplicate => {
            let source_name = source_monitor.name.clone();
            for (index, monitor) in layout.iter_mut().enumerate() {
                monitor.disabled = false;
                monitor.enabled = true;
                if index == source {
                    monitor.mirror_of = None;
                    monitor.x = 0;
                    monitor.y = 0;
                } else {
                    monitor.mirror_of = Some(source_name.clone());
                    monitor.x = 0;
                    monitor.y = 0;
                }
            }
        }
        PresentationMode::Custom => unreachable!("Custom was rejected above"),
        PresentationMode::Single => {
            for (index, monitor) in layout.iter_mut().enumerate() {
                let active = index == source;
                monitor.mirror_of = None;
                monitor.disabled = !active;
                monitor.enabled = active;
                if active {
                    monitor.x = 0;
                    monitor.y = 0;
                }
            }
        }
    }
    Ok(layout)
}

/// Logical width used to place outputs without overlap. Hyprland positions
/// outputs using scaled and transformed resolution, not the raw mode size.
pub fn logical_width(m: &Monitor) -> i32 {
    logical_size(m).0
}

/// Position to use when an output is switched back on.
///
/// A disabled output reports `-1,-1` (some drivers report `0x0`). Reusing that
/// value puts the output exactly on top of the primary one, which looks like a
/// broken mirror: the pointer moves on both screens but each one keeps showing
/// its own content, and nothing appears on the side the user drags towards.
/// That is the bug this function exists to prevent.
///
/// A position the user already chose is kept as long as it does not sit on top
/// of another enabled output; otherwise the output is appended to the right of
/// the rightmost one, which is the extended layout.
pub fn position_for_enable(monitors: &[Monitor], index: usize) -> (i32, i32) {
    let Some(target) = monitors.get(index) else {
        return (0, 0);
    };
    let others: Vec<&Monitor> = monitors
        .iter()
        .enumerate()
        .filter(|(i, m)| *i != index && m.enabled && !m.disabled)
        .map(|(_, m)| m)
        .collect();
    if others.is_empty() {
        // Nothing else is on: this output owns the origin.
        return (0, 0);
    }
    if target.x >= 0
        && target.y >= 0
        && !others.iter().any(|other| rectangles_overlap(target, other))
    {
        return (target.x, target.y);
    }
    let right = others
        .iter()
        .map(|other| other.x + logical_width(other))
        .max()
        .unwrap_or(0);
    (right.max(0), 0)
}

/// Build the snapshot for switching an output on, placed so it never overlaps.
///
/// The panel used to flip `enabled`/`disabled` and commit the raw snapshot, so
/// the `-1,-1` of a disabled output was clamped to `0x0` and the output landed
/// on top of the primary one. Every enable now goes through here.
pub fn enable_monitor(monitors: &[Monitor], index: usize) -> Option<Monitor> {
    let mut monitor = monitors.get(index)?.clone();
    let (x, y) = position_for_enable(monitors, index);
    monitor.enabled = true;
    monitor.disabled = false;
    monitor.x = x;
    monitor.y = y;
    Some(monitor)
}

/// Return a usable mode for an output that is currently disabled.
///
/// Disabled outputs can report 0x0 and no current refresh rate. Reusing those
/// values when switching the output on makes Hyprland reject the configuration.
pub fn mode_for_enable(m: &Monitor) -> Option<(u32, u32, f64)> {
    if m.width > 0 && m.height > 0 && m.refresh > 0.0 {
        return Some((m.width, m.height, m.refresh));
    }
    m.available_modes.iter().find_map(|mode| parse_mode(mode))
}

/// Build the Lua statement for one monitor. Keeping this separate from the
/// process call lets tests verify mirror clearing and field preservation.
pub fn monitor_lua(m: &Monitor) -> Result<String, String> {
    let mut fields = vec![format!("output = \"{}\"", m.name)];
    if m.disabled {
        fields.push("disabled = true".to_string());
    } else {
        let (width, height, refresh) = mode_for_enable(m)
            .ok_or_else(|| format!("{} no tiene un modo de vídeo disponible", m.name))?;
        // Hyprland rejects a negative position, so it is clamped here. Callers
        // that switch an output on must supply a real position first
        // (`enable_monitor`); clamping `-1` to `0` would stack the output on
        // top of the primary one and look like a broken mirror.
        let enabled = Monitor {
            width,
            height,
            refresh,
            x: m.x.max(0),
            y: m.y.max(0),
            ..m.clone()
        };
        fields.push(format!("mode = \"{}\"", enabled.mode_string()));
        fields.push(format!("position = \"{}x{}\"", enabled.x, enabled.y));
        fields.push(format!("scale = {}", enabled.scale));
        // Always send mirror, including an empty value: omitting it preserves
        // the previous mirror and Extender would remain duplicated.
        fields.push(format!(
            "mirror = \"{}\"",
            enabled.mirror_of.as_deref().unwrap_or("")
        ));
        if enabled.transform != 0 {
            fields.push(format!("transform = {}", enabled.transform));
        }
    }
    Ok(format!("hl.monitor({{ {} }})", fields.join(", ")))
}

/// Apply one monitor's settings live through the Lua API.
///
/// `hyprctl eval` runs the snippet in the compositor; `hl.monitor({...})`
/// reconfigures the output immediately, exactly like a config reload would.
pub fn apply_monitor(m: &Monitor) -> Result<(), String> {
    let code = monitor_lua(m)?;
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
const MANAGED_FIELDS: [&str; 6] = ["output", "mode", "position", "scale", "transform", "mirror"];

/// Render the block for one monitor, preserving the fields this panel does not
/// manage by reading them back from the existing block.
fn render_block(m: &Monitor, existing: &str) -> String {
    let mut lines = vec!["hl.monitor({".to_string()];
    lines.push(format!("    output = \"{}\",", m.name));

    if m.disabled {
        // A disabled snapshot can be 0x0/-1,-1. Keep every persisted setting
        // verbatim instead of replacing it with fabricated snapshot values.
        // Only the enable flag and a stale mirror are owned by this operation.
        for line in existing.lines() {
            let trimmed = line.trim();
            let Some((key, _)) = trimmed.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if matches!(key, "output" | "disabled" | "mirror") {
                continue;
            }
            lines.push(format!("    {trimmed}"));
        }
        lines.push("    disabled = true,".to_string());
        lines.push("})".to_string());
        return lines.join("\n");
    }

    let (width, height, refresh) =
        mode_for_enable(m).unwrap_or((m.width, m.height, m.refresh));
    // Same clamp as `monitor_lua`: a negative position is invalid for
    // Hyprland, but the caller is responsible for placing a re-enabled output
    // beside the others instead of letting it fall back to the origin.
    let enabled = Monitor {
        width,
        height,
        refresh,
        x: m.x.max(0),
        y: m.y.max(0),
        ..m.clone()
    };
    lines.push(format!("    mode = \"{}\",", enabled.mode_string()));
    lines.push(format!("    position = \"{}x{}\",", enabled.x, enabled.y));
    lines.push(format!("    scale = {},", enabled.scale));
    if let Some(source) = enabled.mirror_of.as_deref().filter(|name| !name.is_empty()) {
        lines.push(format!("    mirror = \"{}\",", source));
    }
    if enabled.transform != 0 {
        lines.push(format!("    transform = {},", enabled.transform));
    }

    // Carry over every field the panel does not manage.
    for line in existing.lines() {
        let trimmed = line.trim();
        let Some((key, _)) = trimmed.split_once('=') else {
            continue;
        };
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

    fn monitor(name: &str, focused: bool) -> Monitor {
        Monitor {
            name: name.into(),
            description: format!("Test {name}"),
            width: 1920,
            height: 1080,
            refresh: 60.0,
            scale: 1.0,
            enabled: true,
            focused,
            ..Default::default()
        }
    }

    #[test]
    fn parses_monitor_snapshots_from_ipc() {
        let payload = serde_json::json!([{
            "name": "HDMI-A-1",
            "description": "External display",
            "width": 2560,
            "height": 1440,
            "refreshRate": 144.0,
            "x": 1920,
            "y": 0,
            "scale": 1.25,
            "transform": 1,
            "disabled": false,
            "focused": true,
            "availableModes": ["2560x1440@144.00Hz"]
        }]);
        let monitors = monitors_from_json(&payload);
        assert_eq!(monitors.len(), 1);
        assert_eq!(monitors[0].name, "HDMI-A-1");
        assert_eq!(monitors[0].width, 2560);
        assert_eq!(monitors[0].refresh, 144.0);
        assert_eq!(monitors[0].scale, 1.25);
        assert_eq!(monitors[0].transform, 1);
        assert!(monitors[0].enabled);
        assert!(monitors[0].focused);
        assert_eq!(monitors[0].available_modes, ["2560x1440@144.00Hz"]);
    }

    #[test]
    fn disabled_but_connected_outputs_remain_in_the_snapshot() {
        let payload = serde_json::json!([{
            "name": "HDMI-A-1",
            "description": "Beyond TV",
            "width": 0,
            "height": 0,
            "refreshRate": 60.0,
            "x": -1,
            "y": -1,
            "scale": 1.0,
            "transform": 0,
            "disabled": true,
            "focused": false,
            "availableModes": ["1920x1080@60.00Hz"]
        }]);
        let monitors = monitors_from_json(&payload);
        assert_eq!(monitors.len(), 1, "a disabled output must not be filtered out");
        assert_eq!(monitors[0].name, "HDMI-A-1");
        assert!(monitors[0].disabled);
        assert!(!monitors[0].enabled);
        assert_eq!(monitors[0].available_modes, ["1920x1080@60.00Hz"]);
    }

    #[test]
    fn enabling_a_disabled_output_uses_an_available_mode_and_valid_position() {
        let disabled = Monitor {
            name: "HDMI-A-1".into(),
            width: 0,
            height: 0,
            refresh: 0.0,
            x: -1,
            y: -1,
            available_modes: vec!["1920x1080@60.00Hz".into()],
            ..Default::default()
        };
        assert_eq!(mode_for_enable(&disabled), Some((1920, 1080, 60.0)));
    }

    #[test]
    fn enabling_a_disabled_output_removes_the_persistent_disable_flag() {
        let original = "hl.monitor({\n    output = \"HDMI-A-1\",\n    disabled = true,\n    bitdepth = 10,\n    cm = \"hdr\",\n})\n";
        let enabled = Monitor {
            name: "HDMI-A-1".into(),
            width: 0,
            height: 0,
            refresh: 0.0,
            x: -1,
            y: -1,
            scale: 1.0,
            available_modes: vec!["1920x1080@60.00Hz".into()],
            ..Default::default()
        };
        let out = upsert_block(original, &enabled);
        assert!(!out.contains("disabled = true"), "stale disable flag: {out}");
        assert!(out.contains("mode = \"1920x1080@60.00\""), "valid mode missing: {out}");
        assert!(out.contains("position = \"0x0\""), "valid position missing: {out}");
        assert!(out.contains("bitdepth = 10"), "HDR bitdepth lost: {out}");
        assert!(out.contains("cm = \"hdr\""), "HDR colorspace lost: {out}");
    }

    #[test]
    fn re_enabling_an_output_places_it_beside_the_primary_instead_of_on_top() {
        // The regression: a disabled output reports -1,-1. Clamping that to 0x0
        // stacked it on the primary screen, so the pointer moved on both
        // displays while each one kept its own content (a broken mirror).
        let mut monitors = presentation_monitors();
        monitors[1].x = -1;
        monitors[1].y = -1;
        monitors[1].enabled = false;
        monitors[1].disabled = true;

        let enabled = enable_monitor(&monitors, 1).expect("output must be re-enabled");
        assert_eq!((enabled.x, enabled.y), (1920, 0), "output stacked on the primary");
        assert!(enabled.enabled && !enabled.disabled);
        assert_eq!(presentation_mode(&[monitors[0].clone(), enabled.clone()], 0), PresentationMode::Extend);
        assert!(monitor_lua(&enabled).unwrap().contains("position = \"1920x0\""));
    }

    #[test]
    fn re_enabling_keeps_a_position_the_user_already_chose() {
        let mut monitors = presentation_monitors();
        monitors[1].x = 1920;
        monitors[1].y = 0;
        monitors[1].enabled = false;
        monitors[1].disabled = true;
        let enabled = enable_monitor(&monitors, 1).unwrap();
        assert_eq!((enabled.x, enabled.y), (1920, 0));
    }

    #[test]
    fn re_enabling_appends_to_the_right_of_every_enabled_output() {
        let mut monitors = presentation_monitors();
        monitors[1].x = 1920;
        monitors.push(Monitor {
            name: "DP-1".into(),
            width: 1280,
            height: 720,
            refresh: 60.0,
            x: 3840,
            y: 0,
            scale: 1.0,
            enabled: true,
            ..Default::default()
        });
        // A third output switched on must land after the rightmost one.
        let mut extra = Monitor {
            name: "DP-2".into(),
            width: 1920,
            height: 1080,
            refresh: 60.0,
            x: -1,
            y: -1,
            scale: 1.0,
            enabled: false,
            disabled: true,
            ..Default::default()
        };
        monitors.push(extra.clone());
        extra = enable_monitor(&monitors, 3).unwrap();
        assert_eq!(extra.x, 5120, "must sit after the rightmost output");
        assert_eq!(extra.y, 0);
    }

    #[test]
    fn enabling_the_only_output_keeps_the_origin() {
        // A single connected output owns the origin even if its stale snapshot
        // still carries the -1,-1 of a disabled output.
        let mut monitors = presentation_monitors();
        monitors.truncate(1);
        monitors[0].x = -1;
        monitors[0].y = -1;
        monitors[0].enabled = false;
        monitors[0].disabled = true;
        let enabled = enable_monitor(&monitors, 0).unwrap();
        assert_eq!((enabled.x, enabled.y), (0, 0));
    }

    #[test]
    fn adding_a_monitor_preserves_the_selected_output_by_name() {
        let current = vec![monitor("eDP-1", true), monitor("HDMI-A-1", false)];
        let fresh = vec![
            monitor("DP-1", false),
            monitor("eDP-1", true),
            monitor("HDMI-A-1", false),
        ];
        assert_eq!(reconcile_monitor_selection(&current, 1, &fresh), 2);
    }

    #[test]
    fn removing_the_selected_monitor_falls_back_to_the_focused_output() {
        let current = vec![monitor("eDP-1", true), monitor("HDMI-A-1", false)];
        let fresh = vec![monitor("eDP-1", true)];
        assert_eq!(reconcile_monitor_selection(&current, 1, &fresh), 0);
    }

    #[test]
    fn removing_an_unselected_monitor_keeps_the_selection() {
        let current = vec![
            monitor("eDP-1", true),
            monitor("HDMI-A-1", false),
            monitor("DP-1", false),
        ];
        let fresh = vec![monitor("eDP-1", true), monitor("DP-1", false)];
        assert_eq!(reconcile_monitor_selection(&current, 2, &fresh), 1);
    }

    #[test]
    fn an_empty_monitor_list_has_a_safe_selection() {
        let current = vec![monitor("eDP-1", true)];
        assert_eq!(reconcile_monitor_selection(&current, 0, &[]), 0);
    }

    fn presentation_monitors() -> Vec<Monitor> {
        vec![
            Monitor {
                name: "eDP-1".into(),
                width: 1920,
                height: 1080,
                refresh: 120.0,
                x: 0,
                y: 0,
                scale: 1.0,
                enabled: true,
                focused: true,
                available_modes: vec!["1920x1080@120.00Hz".into()],
                ..Default::default()
            },
            Monitor {
                name: "HDMI-A-1".into(),
                width: 1920,
                height: 1080,
                refresh: 60.0,
                x: 0,
                y: 0,
                scale: 1.0,
                enabled: true,
                available_modes: vec!["1920x1080@60.00Hz".into()],
                ..Default::default()
            },
        ]
    }

    #[test]
    fn extend_layout_places_outputs_side_by_side_without_mirror() {
        let layout = presentation_layout(
            &presentation_monitors(),
            0,
            PresentationMode::Extend,
        )
        .unwrap();
        assert_eq!(layout[0].x, 0);
        assert_eq!(layout[1].x, 1920);
        assert!(layout.iter().all(|m| m.enabled && !m.disabled));
        assert!(layout.iter().all(|m| m.mirror_of.is_none()));
        assert_eq!(presentation_mode(&layout, 0), PresentationMode::Extend);
    }

    #[test]
    fn extend_layout_accounts_for_scale_and_rotation() {
        let mut monitors = presentation_monitors();
        monitors[1].scale = 2.0;
        monitors[1].transform = 1;
        let layout = presentation_layout(&monitors, 0, PresentationMode::Extend).unwrap();
        assert_eq!(logical_width(&layout[1]), 540);
        assert_eq!(layout[1].x, 1920);
    }

    #[test]
    fn duplicate_layout_mirrors_every_other_output_to_the_selection() {
        let layout = presentation_layout(
            &presentation_monitors(),
            1,
            PresentationMode::Duplicate,
        )
        .unwrap();
        assert_eq!(layout[1].mirror_of, None);
        assert_eq!(layout[0].mirror_of.as_deref(), Some("HDMI-A-1"));
        assert!(layout.iter().all(|m| m.enabled && !m.disabled));
        assert_eq!(presentation_mode(&layout, 1), PresentationMode::Duplicate);
    }

    #[test]
    fn single_layout_disables_every_output_except_the_selection() {
        let layout = presentation_layout(
            &presentation_monitors(),
            1,
            PresentationMode::Single,
        )
        .unwrap();
        assert!(layout[0].disabled && !layout[0].enabled);
        assert!(!layout[1].disabled && layout[1].enabled);
        assert!(layout.iter().all(|m| m.mirror_of.is_none()));
        assert_eq!(presentation_mode(&layout, 1), PresentationMode::Single);
    }

    #[test]
    fn presentation_modes_require_a_second_output_except_single() {
        let one = &presentation_monitors()[..1];
        assert!(presentation_layout(one, 0, PresentationMode::Extend).is_err());
        assert!(presentation_layout(one, 0, PresentationMode::Duplicate).is_err());
        assert!(presentation_layout(one, 0, PresentationMode::Single).is_ok());
    }

    #[test]
    fn mirror_is_applied_and_persisted_without_losing_unmanaged_fields() {
        let original = "hl.monitor({\n    output = \"HDMI-A-1\",\n    mode = \"1920x1080@60.00\",\n    position = \"0x0\",\n    bitdepth = 10,\n    cm = \"hdr\",\n})\n";
        let mut monitor = presentation_monitors().remove(1);
        monitor.mirror_of = Some("eDP-1".into());
        let out = upsert_block(original, &monitor);
        assert!(out.contains("mirror = \"eDP-1\""), "mirror missing: {out}");
        assert!(out.contains("bitdepth = 10"), "bitdepth lost: {out}");
        assert!(out.contains("cm = \"hdr\""), "colorspace lost: {out}");

        let without_mirror = Monitor {
            mirror_of: None,
            ..monitor
        };
        let extended = upsert_block(&out, &without_mirror);
        assert!(!extended.contains("mirror ="), "stale mirror survived: {extended}");
        assert!(extended.contains("bitdepth = 10"), "HDR lost on extend: {extended}");
    }

    #[test]
    fn overlapping_outputs_without_mirror_are_custom_not_duplicate() {
        let monitors = presentation_monitors();
        assert_eq!(presentation_mode(&monitors, 0), PresentationMode::Custom);
    }

    #[test]
    fn three_extended_outputs_are_not_misclassified() {
        let mut monitors = presentation_monitors();
        monitors.push(Monitor {
            name: "DP-1".into(),
            width: 1280,
            height: 720,
            refresh: 60.0,
            x: 3840,
            y: 0,
            scale: 1.0,
            enabled: true,
            ..Default::default()
        });
        monitors[1].x = 1920;
        assert_eq!(presentation_mode(&monitors, 0), PresentationMode::Extend);
    }

    #[test]
    fn lua_clears_mirror_when_returning_to_extend() {
        let mut monitor = presentation_monitors().remove(1);
        monitor.mirror_of = Some("eDP-1".into());
        let duplicated = monitor_lua(&monitor).unwrap();
        assert!(duplicated.contains("mirror = \"eDP-1\""), "{duplicated}");

        monitor.mirror_of = None;
        let extended = monitor_lua(&monitor).unwrap();
        assert!(extended.contains("mirror = \"\""), "mirror not cleared: {extended}");
    }

    #[test]
    fn numeric_mirror_ids_are_resolved_to_output_names() {
        let payload = serde_json::json!([
            {"id": 0, "name": "eDP-1", "mirrorOf": "none", "disabled": false},
            {"id": 2, "name": "HDMI-A-1", "mirrorOf": "0", "disabled": false}
        ]);
        let monitors = monitors_from_json(&payload);
        assert_eq!(monitors[1].mirror_of.as_deref(), Some("eDP-1"));
    }

    #[test]
    fn reactivating_a_zero_sized_output_uses_its_available_mode() {
        let mut monitors = presentation_monitors();
        monitors[1].width = 0;
        monitors[1].height = 0;
        monitors[1].refresh = 0.0;
        monitors[1].x = -1;
        monitors[1].y = -1;
        monitors[1].enabled = false;
        monitors[1].disabled = true;

        let layout = presentation_layout(&monitors, 0, PresentationMode::Extend).unwrap();
        assert_eq!((layout[1].width, layout[1].height), (1920, 1080));
        assert_eq!(layout[1].refresh, 60.0);
        assert_eq!((layout[1].x, layout[1].y), (1920, 0));
        assert!(layout[1].enabled && !layout[1].disabled);
        assert!(monitor_lua(&layout[1]).unwrap().contains("mode = \"1920x1080@60.00\""));
    }

    #[test]
    fn disabling_preserves_mode_scale_transform_and_unmanaged_fields() {
        let original = "hl.monitor({\n    output = \"HDMI-A-1\",\n    mode = \"1920x1080@60.00\",\n    position = \"1920x0\",\n    scale = 1.25,\n    transform = 1,\n    bitdepth = 10,\n    cm = \"hdr\",\n})\n";
        let mut monitor = presentation_monitors().remove(1);
        monitor.width = 0;
        monitor.height = 0;
        monitor.refresh = 0.0;
        monitor.x = -1;
        monitor.y = -1;
        monitor.scale = 1.0;
        monitor.transform = 0;
        monitor.mirror_of = Some("eDP-1".into());
        monitor.disabled = true;
        monitor.enabled = false;

        let out = upsert_block(original, &monitor);
        assert!(out.contains("disabled = true"), "disable flag missing: {out}");
        assert!(out.contains("mode = \"1920x1080@60.00\""), "mode lost: {out}");
        assert!(out.contains("position = \"1920x0\""), "position lost: {out}");
        assert!(out.contains("scale = 1.25"), "scale lost: {out}");
        assert!(out.contains("transform = 1"), "transform lost: {out}");
        assert!(out.contains("bitdepth = 10"), "bitdepth lost: {out}");
        assert!(out.contains("cm = \"hdr\""), "colorspace lost: {out}");
        assert!(!out.contains("mirror ="), "stale mirror survived: {out}");
    }

    #[test]
    fn disabling_without_a_snapshot_mode_does_not_fabricate_one() {
        let original = "hl.monitor({\n    output = \"HDMI-A-1\",\n    mode = \"2560x1440@144.00\",\n    position = \"1920x0\",\n    scale = 1.25,\n    transform = 1,\n    bitdepth = 10,\n})\n";
        let monitor = Monitor {
            name: "HDMI-A-1".into(),
            disabled: true,
            enabled: false,
            ..Default::default()
        };
        let out = upsert_block(original, &monitor);
        assert!(out.contains("mode = \"2560x1440@144.00\""), "{out}");
        assert!(out.contains("scale = 1.25"), "{out}");
        assert!(!out.contains("0x0@0.00"), "{out}");
        assert!(out.contains("disabled = true"), "{out}");
    }

    #[test]
    fn transform_cycles_through_four_values() {
        assert_eq!(next_transform(0), 1);
        assert_eq!(next_transform(1), 2);
        assert_eq!(next_transform(2), 3);
        assert_eq!(next_transform(3), 0);
    }
}
