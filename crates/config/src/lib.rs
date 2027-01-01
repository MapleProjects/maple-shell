//! `maple-config` — loads `~/.config/maple-shell/config.json`, exposes the
//! `personalization` section as a [`maple_theme::Personalization`], and can
//! import the legacy end4-pC / caelestia configuration so the migration is
//! lossless.

use anyhow::{Context, Result};
use maple_theme::Personalization;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Top-level `config.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Schema version, bumped when the layout changes.
    pub version: u32,
    /// Centralized personalization: colors, transparency, rounding, sizes,
    /// fonts, animation. Every module reads from here.
    pub personalization: Personalization,
    /// Which modules are enabled and their per-module options.
    pub modules: ModulesConfig,
    /// Update channel and repository.
    pub updates: UpdatesConfig,
    /// Paths used by the shell.
    pub paths: PathsConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModulesConfig {
    pub bar: BarConfig,
    pub dock: DockConfig,
    pub notifications: NotificationsConfig,
    pub osd: OsdConfig,
    pub overview: OverviewConfig,
    pub lock: LockConfig,
    pub wallpaper: WallpaperConfig,
    pub settings: SettingsConfig,
    pub launcher: LauncherConfig,
    /// Right-side floating status dock.
    pub sidedock: SideDockConfig,
}

impl Default for ModulesConfig {
    fn default() -> Self {
        ModulesConfig {
            bar: BarConfig::default(),
            dock: DockConfig::default(),
            notifications: NotificationsConfig::default(),
            osd: OsdConfig::default(),
            overview: OverviewConfig::default(),
            lock: LockConfig::default(),
            wallpaper: WallpaperConfig::default(),
            settings: SettingsConfig::default(),
            launcher: LauncherConfig::default(),
            sidedock: SideDockConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub enabled: bool,
    /// Vertical bar on the left edge (end4-pC default) or horizontal.
    pub vertical: bool,
    pub position: BarPosition,
    /// 0 = hug, 1 = float, 2 = plain, 3 = material, 4 = panel (end4-pC default).
    pub corner_style: u8,
    pub show_background: bool,
    pub follow_frame_color: bool,
    pub frame_color: String,
    pub group_color: String,
    /// "transparent" | "segmented" | "separated" | "pills"
    pub borderless: String,
    pub verbose: bool,
    pub left_layout: Vec<String>,
    pub middle_layout: Vec<String>,
    pub right_layout: Vec<String>,
    pub excluded_screens: Vec<String>,
    pub workspaces: WorkspacesConfig,
    pub resources: ResourcesConfig,
    pub clock: ClockConfig,
    pub status_icons: Vec<StatusIconConfig>,
    /// Draw thin separators between the bar zones.
    pub show_dividers: bool,
    /// Per-window icon overrides (title first, then class).
    pub icon_overrides: IconOverrides,
    /// Use each application's real icon instead of a generic Material Symbol.
    pub use_real_app_icons: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacesConfig {
    pub shown: u8,
    pub per_monitor: bool,
    pub show_unoccupied: bool,
    pub show_windows: bool,
    pub max_window_icons: u8,
    /// "dot" | "icon"
    pub indicator_style: String,
    pub always_show_numbers: bool,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        WorkspacesConfig {
            // Slots visible at once. The bar pages through the workspaces in
            // blocks of this size (1-5, then 6-10), so this is the PAGE size,
            // not the total number of workspaces.
            shown: 5,
            per_monitor: true,
            show_unoccupied: true,
            show_windows: true,
            max_window_icons: 3,
            indicator_style: "dot".into(),
            always_show_numbers: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourcesConfig {
    pub always_show_cpu: bool,
    pub always_show_ram: bool,
    pub always_show_cpu_temp: bool,
    pub always_show_disk: bool,
    pub always_show_swap: bool,
    pub show_value: bool,
    /// "filled" | "outline"
    pub style: String,
    pub cpu_warning_threshold: u8,
    pub memory_warning_threshold: u8,
}

impl Default for ResourcesConfig {
    fn default() -> Self {
        ResourcesConfig {
            always_show_cpu: true,
            always_show_ram: false,
            always_show_cpu_temp: false,
            always_show_disk: false,
            always_show_swap: false,
            show_value: true,
            style: "filled".into(),
            cpu_warning_threshold: 90,
            memory_warning_threshold: 95,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockConfig {
    pub show_date: bool,
    pub show_icon: bool,
    pub background: bool,
}

impl Default for ClockConfig {
    fn default() -> Self {
        ClockConfig { show_date: true, show_icon: false, background: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusIconConfig {
    pub id: String,
    pub enabled: bool,
}

impl Default for StatusIconConfig {
    fn default() -> Self {
        StatusIconConfig { id: String::new(), enabled: true }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        BarConfig {
            enabled: true,
            vertical: true,
            position: BarPosition::Top,
            corner_style: 4,
            show_background: false,
            follow_frame_color: true,
            frame_color: "secondaryContainer".into(),
            group_color: "layer1".into(),
            borderless: "transparent".into(),
            verbose: true,
            left_layout: vec!["workspaces".into(), "resources".into()],
            middle_layout: vec!["clockWidget".into(), "leftSidebarButton".into(), "weatherBar".into()],
            right_layout: vec!["sysTray".into(), "systemIcons".into(), "powerButton".into()],
            excluded_screens: Vec::new(),
            workspaces: WorkspacesConfig::default(),
            resources: ResourcesConfig::default(),
            clock: ClockConfig::default(),
            show_dividers: true,
            status_icons: vec![
                StatusIconConfig { id: "kbLayout".into(), enabled: true },
                StatusIconConfig { id: "audio".into(), enabled: true },
                StatusIconConfig { id: "microphone".into(), enabled: true },
                StatusIconConfig { id: "network".into(), enabled: true },
                StatusIconConfig { id: "bluetooth".into(), enabled: true },
                StatusIconConfig { id: "battery".into(), enabled: false },
            ],
            icon_overrides: IconOverrides::default(),
            use_real_app_icons: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarPosition {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub enabled: bool,
    pub auto_hide: bool,
    pub icon_size: f32,
    pub pinned: Vec<String>,
}

impl Default for DockConfig {
    fn default() -> Self {
        DockConfig { enabled: true, auto_hide: false, icon_size: 48.0, pinned: Vec::new() }
    }
}

/// Per-window icon overrides. `titles` is checked before `classes` because
/// every Wine/Proton game reports the same `steam_proton` WM_CLASS, so the
/// window title is the only unique key for those.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IconOverrides {
    /// `{ "genshin impact": "genshin-impact", ... }` (substring, lowercase).
    pub titles: std::collections::HashMap<String, String>,
    /// `{ "vivaldi": "vivaldi", ... }` (substring, lowercase).
    pub classes: std::collections::HashMap<String, String>,
}

/// Right-side floating dock: status icons that open the sidebar.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SideDockConfig {
    pub enabled: bool,
    /// Icon ids in display order. Empty = the built-in default set.
    /// Valid: wifi, ethernet, bluetooth, notifications, settings, power.
    pub items: Vec<String>,
    /// Background opacity 0..=1 (1 = fully opaque).
    pub opacity: f32,
    /// Background colour override (`#RRGGBB`). None = theme layer1.
    pub background: Option<String>,
}

impl Default for SideDockConfig {
    fn default() -> Self {
        SideDockConfig {
            enabled: true,
            items: vec![
                "wifi".into(),
                "ethernet".into(),
                "bluetooth".into(),
                "notifications".into(),
                "settings".into(),
            ],
            opacity: 0.92,
            background: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub enabled: bool,
    /// Default timeout when the notification does not specify one.
    pub timeout_ms: u32,
    pub max_visible: u8,
    pub do_not_disturb: bool,
    /// Where the popup stack appears: top_left, top_center, top_right,
    /// bottom_left, bottom_center, bottom_right.
    pub position: String,
    /// Minimum time a notification stays on screen, regardless of its own
    /// expire_timeout. Prevents losing messages from chat apps.
    pub min_timeout_ms: u32,
    /// Higher floor for Discord specifically (it fires many short-lived ones).
    pub discord_min_timeout_ms: u32,
    /// Collapse notifications from the same app into one bubble with a counter.
    pub group_by_app: bool,
    /// Show the app icon on the left of the bubble.
    pub show_app_icon: bool,
    /// Show the action buttons (Close, app actions, copy) when expanded.
    pub show_actions: bool,
    /// Allow dragging a bubble sideways to dismiss it.
    pub drag_to_dismiss: bool,
    /// Dismiss with the middle mouse button.
    pub middle_click_dismiss: bool,
    /// Tint the bubble background by urgency (critical = error container).
    pub urgency_background: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        NotificationsConfig {
            enabled: true,
            timeout_ms: 7000,
            max_visible: 4,
            do_not_disturb: false,
            position: "top_right".into(),
            min_timeout_ms: 12000,
            discord_min_timeout_ms: 25000,
            group_by_app: true,
            show_app_icon: true,
            show_actions: true,
            drag_to_dismiss: true,
            middle_click_dismiss: true,
            urgency_background: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdConfig {
    pub enabled: bool,
    pub timeout_ms: u32,
}

impl Default for OsdConfig {
    fn default() -> Self {
        OsdConfig { enabled: true, timeout_ms: 1500 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OverviewConfig {
    pub enabled: bool,
    pub columns: u8,
}

impl Default for OverviewConfig {
    fn default() -> Self {
        OverviewConfig { enabled: true, columns: 4 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LockConfig {
    pub enabled: bool,
    pub blur: bool,
}

impl Default for LockConfig {
    fn default() -> Self {
        LockConfig { enabled: true, blur: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub directory: Option<String>,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        WallpaperConfig { enabled: true, directory: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsConfig {
    pub enabled: bool,
}

impl Default for SettingsConfig {
    fn default() -> Self {
        SettingsConfig { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    /// How many results the list shows at most.
    pub max_shown: usize,
    /// Prefix that switches the launcher into command mode (`>calc 2+2`).
    pub action_prefix: String,
    /// Prefix for field-scoped app search (`:i firefox`).
    pub special_prefix: String,
    /// Accept `ctrl+j` / `ctrl+k` as down / up, like vim.
    pub vim_keybinds: bool,
    /// Offer the destructive actions (reboot, shutdown, logout, suspend).
    pub enable_dangerous_actions: bool,
    /// Terminal used for entries with `Terminal=true`.
    pub terminal: Vec<String>,
    /// Folder scanned by the `>wallpaper` action.
    pub wallpaper_dir: Option<String>,
    /// Apps pinned to the top of the list, by desktop id.
    pub favourite_apps: Vec<String>,
    /// Desktop ids that never show up.
    pub hidden_apps: Vec<String>,
    /// Extra commands offered in `>` mode.
    pub custom_actions: Vec<LauncherActionConfig>,
}

/// One user-defined launcher action.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherActionConfig {
    pub name: String,
    pub description: String,
    pub icon: String,
    /// Command to run. `["autocomplete", "calc"]` makes it a sub-mode instead.
    pub command: Vec<String>,
    pub enabled: bool,
    pub dangerous: bool,
}

impl Default for LauncherActionConfig {
    fn default() -> Self {
        LauncherActionConfig {
            name: String::new(),
            description: String::new(),
            icon: "play_arrow".into(),
            command: Vec::new(),
            enabled: true,
            dangerous: false,
        }
    }
}

impl Default for LauncherConfig {
    fn default() -> Self {
        LauncherConfig {
            max_shown: 10,
            action_prefix: ">".into(),
            special_prefix: ":".into(),
            vim_keybinds: false,
            enable_dangerous_actions: false,
            terminal: vec!["tilix".into()],
            wallpaper_dir: None,
            favourite_apps: Vec::new(),
            hidden_apps: Vec::new(),
            custom_actions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    pub enabled: bool,
    pub repository: String,
    pub channel: String,
    pub check_interval_hours: u32,
    pub manifest_url: Option<String>,
    /// Path to the maple-shell git checkout used for self-updates. `None`
    /// probes the usual locations (see `maple_updater::git::repo_dir`).
    pub repo_path: Option<String>,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        UpdatesConfig {
            enabled: true,
            repository: "MapleProjects/maple-shell".into(),
            channel: "stable".into(),
            check_interval_hours: 24,
            manifest_url: None,
            repo_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    pub config_dir: Option<String>,
    pub state_dir: Option<String>,
    pub components_dir: Option<String>,
}

impl Default for PathsConfig {
    fn default() -> Self {
        PathsConfig { config_dir: None, state_dir: None, components_dir: None }
    }
}

impl Config {
    /// Load from the default location, creating a default file if missing.
    pub fn load() -> Result<Self> {
        let path = default_config_path();
        if !path.exists() {
            let cfg = Config::default();
            cfg.save_to(&path)?;
            return Ok(cfg);
        }
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let cfg: Config = serde_json::from_str(&text)
            .with_context(|| format!("parsing {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    /// Resolve the theme from the personalization section.
    pub fn theme(&self) -> maple_theme::Theme {
        maple_theme::Theme::from_personalization(&self.personalization)
    }

    /// Import the legacy end4-pC / caelestia configuration into the
    /// `personalization` section. Returns the number of fields migrated.
    pub fn import_legacy(&mut self) -> Result<usize> {
        let mut migrated = 0;

        // 1. caelestia/shell.json -> appearance + bar
        if let Some(path) = legacy_caelestia_path() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    migrated += self.import_caelestia_value(&v);
                }
            }
        }

        // 2. illogical-impulse/config.json -> appearance.transparency + fonts
        if let Some(path) = legacy_illogical_path() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    migrated += self.import_illogical_value(&v);
                }
            }
        }

        Ok(migrated)
    }

    fn import_caelestia_value(&mut self, v: &serde_json::Value) -> usize {
        let mut n = 0;
        let appearance = &v["appearance"];

        if let Some(t) = appearance["transparency"].as_object() {
            if let Some(enabled) = t.get("enabled").and_then(|x| x.as_bool()) {
                self.personalization.transparency.enabled = enabled;
                n += 1;
            }
            if let Some(base) = t.get("base").and_then(|x| x.as_f64()) {
                self.personalization.transparency.background_transparency = base as f32;
                n += 1;
            }
            if let Some(layers) = t.get("layers").and_then(|x| x.as_f64()) {
                self.personalization.transparency.content_transparency = (1.0 - layers) as f32;
                n += 1;
            }
        }
        if let Some(scale) = appearance["rounding"]["scale"].as_f64() {
            self.personalization.rounding.scale = scale as f32;
            n += 1;
        }
        if let Some(scale) = appearance["padding"]["scale"].as_f64() {
            self.personalization.sizes.scale = scale as f32;
            n += 1;
        }
        if let Some(scale) = appearance["font"]["scale"].as_f64() {
            self.personalization.fonts.scale = scale as f32;
            n += 1;
        }
        if let Some(fonts) = appearance["fonts"].as_object() {
            let get = |k: &str| fonts.get(k).and_then(|x| x.as_str()).map(String::from);
            if let Some(v) = get("main") {
                self.personalization.fonts.main = Some(v);
                n += 1;
            }
            if let Some(v) = get("numbers") {
                self.personalization.fonts.numbers = Some(v);
                n += 1;
            }
            if let Some(v) = get("title") {
                self.personalization.fonts.title = Some(v);
                n += 1;
            }
            if let Some(v) = get("iconNerd") {
                self.personalization.fonts.icon_nerd = Some(v);
                n += 1;
            }
            if let Some(v) = get("monospace") {
                self.personalization.fonts.monospace = Some(v);
                n += 1;
            }
            if let Some(v) = get("reading") {
                self.personalization.fonts.reading = Some(v);
                n += 1;
            }
            if let Some(v) = get("expressive") {
                self.personalization.fonts.expressive = Some(v);
                n += 1;
            }
        }
        if let Some(tint) = appearance["extraBackgroundTint"].as_bool() {
            self.personalization.extra_background_tint = tint;
            n += 1;
        }
        if let Some(palette) = appearance["palette"]["accentColor"].as_str() {
            self.personalization.colors.insert("primary".into(), palette.to_string());
            n += 1;
        }
        n
    }

    fn import_illogical_value(&mut self, v: &serde_json::Value) -> usize {
        let mut n = 0;
        let appearance = &v["appearance"];
        if let Some(t) = appearance["transparency"].as_object() {
            if let Some(enabled) = t.get("enable").and_then(|x| x.as_bool()) {
                self.personalization.transparency.enabled = enabled;
                n += 1;
            }
            if let Some(auto) = t.get("automatic").and_then(|x| x.as_bool()) {
                self.personalization.transparency.automatic = auto;
                n += 1;
            }
            if let Some(bg) = t.get("backgroundTransparency").and_then(|x| x.as_f64()) {
                self.personalization.transparency.background_transparency = bg as f32;
                n += 1;
            }
            if let Some(c) = t.get("contentTransparency").and_then(|x| x.as_f64()) {
                self.personalization.transparency.content_transparency = c as f32;
                n += 1;
            }
        }
        if let Some(fonts) = appearance["fonts"].as_object() {
            let get = |k: &str| fonts.get(k).and_then(|x| x.as_str()).map(String::from);
            if let Some(v) = get("main") {
                self.personalization.fonts.main = Some(v);
                n += 1;
            }
            if let Some(v) = get("numbers") {
                self.personalization.fonts.numbers = Some(v);
                n += 1;
            }
            if let Some(v) = get("title") {
                self.personalization.fonts.title = Some(v);
                n += 1;
            }
            if let Some(v) = get("iconNerd") {
                self.personalization.fonts.icon_nerd = Some(v);
                n += 1;
            }
            if let Some(v) = get("monospace") {
                self.personalization.fonts.monospace = Some(v);
                n += 1;
            }
            if let Some(v) = get("reading") {
                self.personalization.fonts.reading = Some(v);
                n += 1;
            }
            if let Some(v) = get("expressive") {
                self.personalization.fonts.expressive = Some(v);
                n += 1;
            }
        }
        n
    }
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("maple-shell/config.json")
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn legacy_caelestia_path() -> Option<PathBuf> {
    let p = config_dir().join("caelestia/shell.json");
    p.exists().then_some(p)
}

pub fn legacy_illogical_path() -> Option<PathBuf> {
    let p = config_dir().join("illogical-impulse/config.json");
    p.exists().then_some(p)
}

/// Helper for modules: read a `HashMap<String, String>` of color overrides.
pub fn color_overrides(cfg: &Config) -> &HashMap<String, String> {
    &cfg.personalization.colors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips() {
        let cfg = Config::default();
        let text = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.version, cfg.version);
        assert_eq!(back.modules.bar.enabled, cfg.modules.bar.enabled);
    }

    #[test]
    fn theme_reflects_personalization() {
        let mut cfg = Config::default();
        cfg.personalization.colors.insert("primary".into(), "#00FF00".into());
        let theme = cfg.theme();
        assert!(theme.palette.primary.g > 0.99);
    }
}
