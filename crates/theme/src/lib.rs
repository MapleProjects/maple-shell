//! `maple-theme` — the single source of truth for every visual token in
//! maple-shell.
//!
//! Modules never hardcode colors, radii, sizes or fonts: they receive a
//! [`Theme`] built from the user's `personalization` section and paint with
//! its semantic tokens. Changing one value in `config.json` therefore updates
//! the whole shell consistently.

pub mod color;
pub mod palette;
pub mod tokens;
pub mod tokens_extra;

pub use color::Rgba;
pub use palette::M3Palette;
pub use tokens::ColorTokens;
pub use tokens_extra::{
    Animation, AnimationCurves, FontFamilies, FontSizes, Fonts, Rounding, Sizes, Transparency,
};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The `personalization` section of `config.json`. Every field is optional so
/// a partial config still produces a complete theme.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Personalization {
    /// Manual color overrides keyed by M3 token name (e.g. `"primary": "#B1C5FF"`).
    pub colors: HashMap<String, String>,
    /// Path to a matugen-generated `material_colors.scss`. When absent the
    /// default locations are probed.
    pub palette_file: Option<String>,
    pub transparency: Transparency,
    pub rounding: RoundingConfig,
    pub sizes: SizesConfig,
    pub fonts: FontsConfig,
    pub animation: AnimationConfig,
    /// Extra tint of the base layer with the primary color (end4-pC option).
    pub extra_background_tint: bool,
    /// Wallpaper vibrancy 0..=1 used when `transparency.automatic` is true.
    pub wallpaper_vibrancy: f32,
    /// Master UI scale. Multiplies sizes, fonts and rounding together so a
    /// single slider rescales the whole shell without breaking the layout.
    pub ui_scale: f32,
    /// When true a single transparency slider drives every component. When
    /// false each component uses its own `components[name].transparency`.
    pub transparency_global: bool,
    /// When true a single accent colour drives every component. When false
    /// each component uses its own `components[name].accent`.
    pub accent_global: bool,
    /// Per-component overrides, keyed by component name (see [`COMPONENTS`]).
    pub components: HashMap<String, ComponentOverride>,
}

impl Default for Personalization {
    fn default() -> Self {
        Personalization {
            colors: HashMap::new(),
            palette_file: None,
            transparency: Transparency::default(),
            rounding: RoundingConfig::default(),
            sizes: SizesConfig::default(),
            fonts: FontsConfig::default(),
            animation: AnimationConfig::default(),
            extra_background_tint: false,
            wallpaper_vibrancy: 0.0,
            // Must be 1.0: a derived Default would give 0.0, which clamps to
            // 0.5 and renders the whole shell at half scale.
            ui_scale: 1.0,
            transparency_global: true,
            accent_global: true,
            components: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundingConfig {
    pub scale: f32,
    pub screen_rounding: Option<f32>,
    pub window_rounding: Option<f32>,
}

impl Default for RoundingConfig {
    fn default() -> Self {
        RoundingConfig { scale: 1.0, screen_rounding: None, window_rounding: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SizesConfig {
    pub scale: f32,
    pub bar_height: Option<f32>,
    pub hyprland_gaps_out: Option<f32>,
    pub sidebar_width: Option<f32>,
    pub notification_popup_width: Option<f32>,
    pub osd_width: Option<f32>,
}

impl Default for SizesConfig {
    fn default() -> Self {
        SizesConfig {
            scale: 1.0,
            bar_height: None,
            hyprland_gaps_out: None,
            sidebar_width: None,
            notification_popup_width: None,
            osd_width: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FontsConfig {
    pub scale: f32,
    pub main: Option<String>,
    pub numbers: Option<String>,
    pub title: Option<String>,
    pub icon_nerd: Option<String>,
    pub monospace: Option<String>,
    pub reading: Option<String>,
    pub expressive: Option<String>,
}

impl Default for FontsConfig {
    fn default() -> Self {
        FontsConfig {
            scale: 1.0,
            main: None,
            numbers: None,
            title: None,
            icon_nerd: None,
            monospace: None,
            reading: None,
            expressive: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationConfig {
    pub speed: f32,
    pub enabled: bool,
    /// Android-style duration scales: short, medium and long transitions.
    pub short_ms: u32,
    pub medium_ms: u32,
    pub long_ms: u32,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        AnimationConfig {
            speed: 1.0,
            enabled: true,
            short_ms: 150,
            medium_ms: 300,
            long_ms: 500,
        }
    }
}

/// Per-component customization. Every field is optional: `None` means "inherit
/// from the global value", so the user can keep transparency global until they
/// flip the switch and then tune one component at a time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentOverride {
    /// Layout scale for this component only (0.5..=2.0).
    pub scale: Option<f32>,
    /// Background transparency for this component only (0..=1).
    pub transparency: Option<f32>,
    /// Accent colour (`#RRGGBB`) for this component only.
    pub accent: Option<String>,
    /// Whether the component is shown at all.
    pub enabled: Option<bool>,
}

impl ComponentOverride {
    /// True when the component inherits everything from the globals.
    pub fn is_empty(&self) -> bool {
        self.scale.is_none()
            && self.transparency.is_none()
            && self.accent.is_none()
            && self.enabled.is_none()
    }
}

/// The components that can be customized independently.
pub const COMPONENTS: [&str; 10] = [
    "bar",
    "dock",
    "notifications",
    "osd",
    "overview",
    "lock",
    "wallpaper",
    "sidebar",
    "media",
    "settings",
];

/// Fully resolved theme handed to every module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub palette: M3Palette,
    pub colors: ColorTokens,
    pub rounding: Rounding,
    pub sizes: Sizes,
    pub fonts: Fonts,
    pub animation: Animation,
    pub transparency: Transparency,
    pub darkmode: bool,
    /// Master UI scale actually applied (clamped 0.5..=2.0).
    pub ui_scale: f32,
    /// Resolved per-component customization (scale, transparency, accent).
    /// A component with no override inherits the global values.
    pub components: HashMap<String, ResolvedComponent>,
}

/// A component's effective customization after merging global + override.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedComponent {
    /// Effective layout scale (global `ui_scale` × the component's own).
    pub scale: f32,
    /// Effective background transparency 0..=1.
    pub transparency: f32,
    /// Effective accent colour.
    pub accent: Rgba,
    pub enabled: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_personalization(&Personalization::default())
    }
}

impl Theme {
    /// The palette before manual overrides, cached per file path + mtime.
    ///
    /// Reading and parsing `material_colors.scss` on every call was why
    /// dragging a slider felt sluggish: `apply_preview` rebuilds the theme on
    /// every pointer move, and each rebuild hit the disk. The file only changes
    /// when matugen regenerates it, so caching by path + mtime is safe.
    fn base_palette(p: &Personalization) -> M3Palette {
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<Option<(String, std::time::SystemTime, M3Palette)>>> =
            OnceLock::new();

        let path = p
            .palette_file
            .as_deref()
            .map(std::path::PathBuf::from)
            .or_else(|| default_palette_paths().into_iter().find(|path| path.exists()));

        let Some(path) = path else { return M3Palette::default() };
        let key = path.to_string_lossy().to_string();
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);

        let cache = CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cache.lock() {
            if let Some((cached_key, cached_mtime, palette)) = guard.as_ref() {
                if cached_key == &key && *cached_mtime == mtime {
                    return palette.clone();
                }
            }
        }
        let palette = M3Palette::from_scss_file(&path).unwrap_or_default();
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((key, mtime, palette.clone()));
        }
        palette
    }

    /// Resolve a complete theme from the personalization section.
    pub fn from_personalization(p: &Personalization) -> Self {
        let mut palette = Self::base_palette(p);

        palette.apply_overrides(&p.colors);

        let darkmode = palette.darkmode;
        let bg_t = p.transparency.effective_background(p.wallpaper_vibrancy, darkmode);
        let content_t = p.transparency.effective_content();
        let colors = ColorTokens::derive(&palette, bg_t, content_t, p.extra_background_tint);

        // Master UI scale: multiplies sizes, fonts and rounding together so a
        // single knob rescales the whole shell coherently.
        let ui_scale = if p.ui_scale.is_finite() {
            p.ui_scale.clamp(0.5, 2.0)
        } else {
            1.0
        };

        let mut rounding = Rounding::default().scaled(p.rounding.scale * ui_scale);
        if let Some(v) = p.rounding.screen_rounding {
            rounding.screen_rounding = v;
        }
        if let Some(v) = p.rounding.window_rounding {
            rounding.window_rounding = v;
        }

        let mut sizes = Sizes::default().scaled(p.sizes.scale * ui_scale);
        if let Some(v) = p.sizes.bar_height {
            sizes.bar_height = v;
        }
        if let Some(v) = p.sizes.hyprland_gaps_out {
            sizes.hyprland_gaps_out = v;
        }
        if let Some(v) = p.sizes.sidebar_width {
            sizes.sidebar_width = v;
        }
        if let Some(v) = p.sizes.notification_popup_width {
            sizes.notification_popup_width = v;
        }
        if let Some(v) = p.sizes.osd_width {
            sizes.osd_width = v;
        }

        let mut fonts = Fonts::default();
        fonts.scale = p.fonts.scale * ui_scale;
        fonts.size = fonts.size.scaled(p.fonts.scale * ui_scale);
        if let Some(v) = &p.fonts.main {
            fonts.family.main = v.clone();
        }
        if let Some(v) = &p.fonts.numbers {
            fonts.family.numbers = v.clone();
        }
        if let Some(v) = &p.fonts.title {
            fonts.family.title = v.clone();
        }
        if let Some(v) = &p.fonts.icon_nerd {
            fonts.family.icon_nerd = v.clone();
        }
        if let Some(v) = &p.fonts.monospace {
            fonts.family.monospace = v.clone();
        }
        if let Some(v) = &p.fonts.reading {
            fonts.family.reading = v.clone();
        }
        if let Some(v) = &p.fonts.expressive {
            fonts.family.expressive = v.clone();
        }

        let animation = if p.animation.enabled {
            Animation::default().scaled(p.animation.speed)
        } else {
            Animation::default().scaled(0.0)
        };

        // Resolve every component: global switch on -> inherit the global
        // value; off -> use the component's own override when present.
        let mut components = HashMap::new();
        for name in COMPONENTS {
            let ov = p.components.get(name).cloned().unwrap_or_default();
            let scale = ui_scale * ov.scale.unwrap_or(1.0).clamp(0.5, 2.0);
            let transparency = if p.transparency_global {
                content_t
            } else {
                ov.transparency.unwrap_or(content_t)
            };
            let accent = if p.accent_global {
                palette.primary
            } else {
                ov.accent
                    .as_deref()
                    .and_then(Rgba::from_hex)
                    .unwrap_or(palette.primary)
            };
            components.insert(
                name.to_string(),
                ResolvedComponent {
                    scale: scale.clamp(0.5, 2.0),
                    transparency,
                    accent,
                    enabled: ov.enabled.unwrap_or(true),
                },
            );
        }

        Theme {
            palette,
            colors,
            rounding,
            sizes,
            fonts,
            animation,
            transparency: p.transparency.clone(),
            darkmode,
            ui_scale,
            components,
        }
    }

    /// Effective scale for a component (falls back to the master scale).
    pub fn component_scale(&self, name: &str) -> f32 {
        self.components
            .get(name)
            .map(|c| c.scale)
            .unwrap_or(self.ui_scale)
    }

    /// Scale a design pixel for a specific component.
    pub fn px_for(&self, name: &str, v: f64) -> f64 {
        v * self.component_scale(name) as f64
    }

    /// A view of this theme scoped to one component.
    ///
    /// Every module draws through `theme.px()` / `theme.pxi()`, which multiply
    /// by `ui_scale`. Returning a clone whose `ui_scale` is the component's
    /// effective scale (and whose sizes/fonts/rounding are rescaled by the same
    /// ratio) makes the per-component scale slider work without touching a
    /// single drawing call: the module just starts its `draw` with
    /// `let theme = &theme.for_component("sidebar");`.
    ///
    /// `sizes`, `fonts` and `rounding` are already multiplied by the master
    /// `ui_scale` in [`Theme::from_personalization`], so the ratio between the
    /// component scale and the master scale is what has to be applied on top.
    pub fn for_component(&self, name: &str) -> Theme {
        let target = self.component_scale(name);
        let ratio = if self.ui_scale > 0.0 {
            target / self.ui_scale
        } else {
            1.0
        };
        if (ratio - 1.0).abs() < 1e-4 {
            return self.clone();
        }
        let mut t = self.clone();
        t.ui_scale = target;
        // `Sizes::scaled` overwrites `scale` with the ratio, so restore the
        // accumulated value afterwards.
        t.sizes = self.sizes.scaled(ratio);
        t.sizes.scale = self.sizes.scale * ratio;
        t.fonts.size = self.fonts.size.scaled(ratio);
        t.fonts.scale = self.fonts.scale * ratio;
        t.rounding = self.rounding.scaled(ratio);
        t
    }

    /// Effective accent colour for a component.
    pub fn accent_for(&self, name: &str) -> Rgba {
        self.components
            .get(name)
            .map(|c| c.accent)
            .unwrap_or(self.palette.primary)
    }

    /// Effective background transparency for a component.
    pub fn transparency_for(&self, name: &str) -> f32 {
        self.components
            .get(name)
            .map(|c| c.transparency)
            .unwrap_or(self.transparency.effective_content())
    }

    /// Background colour for one layer of a component, with the effective
    /// transparency already applied.
    ///
    /// This is the ONE way a module must paint a surface. The `layer*_base`
    /// tokens are always opaque, so a module that paints them directly ignores
    /// both the global transparency slider and the per-component one — which is
    /// exactly why the setting looked like it did nothing on the polkit dialog,
    /// the overview search bar, the lock field and the resources panel while
    /// the rest of the shell followed it.
    ///
    /// `name` is the component key (`bar`, `sidebar`, `settings`…), or any name
    /// that is not in [`COMPONENTS`] to mean "global": `transparency_for`
    /// falls back to the global content transparency for those.
    pub fn surface_for(&self, name: &str, layer: u8) -> Rgba {
        let t = self.transparency_for(name).clamp(0.0, 1.0);
        let base = match layer {
            0 => self.colors.layer0_base,
            1 => self.colors.layer1_base,
            2 => self.colors.layer2_base,
            3 => self.colors.layer3_base,
            _ => self.colors.layer4_base,
        };
        base.with_alpha(1.0 - t)
    }

    /// Whether a component is enabled.
    pub fn enabled_for(&self, name: &str) -> bool {
        self.components.get(name).map(|c| c.enabled).unwrap_or(true)
    }

    /// Scale a raw pixel constant by the master UI scale. Modules use this for
    /// their internal layout constants so everything grows/shrinks together.
    pub fn px(&self, v: f64) -> f64 {
        v * self.ui_scale as f64
    }

    /// Scale a raw pixel constant to an integer (for surface sizes).
    pub fn pxi(&self, v: f64) -> u32 {
        (v * self.ui_scale as f64).round().max(1.0) as u32
    }

    /// Convenience: the background color a module should paint for a given
    /// layer (0 = bar/dock, 1..4 = popups and overlays).
    pub fn layer(&self, layer: u8) -> Rgba {
        match layer {
            0 => self.colors.layer0,
            1 => self.colors.layer1,
            2 => self.colors.layer2,
            3 => self.colors.layer3,
            _ => self.colors.layer4,
        }
    }
}

/// Default locations probed for `material_colors.scss`, in priority order.
pub fn default_palette_paths() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(state) = dirs_state() {
        paths.push(state.join("quickshell/user/generated/material_colors.scss"));
    }
    if let Some(config) = dirs_config() {
        paths.push(config.join("maple-shell/material_colors.scss"));
    }
    paths
}

fn dirs_state() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))
}

fn dirs_config() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_complete() {
        let t = Theme::default();
        assert!(t.colors.layer0.a <= 1.0);
        assert!(t.sizes.bar_height > 0.0);
        assert!(t.rounding.normal > 0.0);
    }

    #[test]
    fn transparency_disabled_is_opaque() {
        let mut p = Personalization::default();
        p.transparency.enabled = false;
        let t = Theme::from_personalization(&p);
        assert!((t.colors.layer0.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn color_override_applies() {
        let mut p = Personalization::default();
        p.colors.insert("primary".into(), "#FF0000".into());
        let t = Theme::from_personalization(&p);
        assert!((t.palette.primary.r - 1.0).abs() < 1e-6);
        assert!(t.palette.primary.g < 1e-6);
    }

    #[test]
    fn component_inherits_globals_when_switches_are_on() {
        let mut p = Personalization::default();
        p.transparency_global = true;
        p.accent_global = true;
        p.transparency.content_transparency = 0.8;
        let t = Theme::from_personalization(&p);
        let bar = t.components.get("bar").expect("bar resolved");
        assert!((bar.transparency - 0.8).abs() < 1e-5);
        assert_eq!(bar.accent, t.palette.primary);
        assert!((bar.scale - 1.0).abs() < 1e-5);
    }

    #[test]
    fn component_override_applies_when_global_switch_is_off() {
        let mut p = Personalization::default();
        p.transparency_global = false;
        p.accent_global = false;
        p.components.insert(
            "bar".into(),
            ComponentOverride {
                scale: Some(1.5),
                transparency: Some(0.2),
                accent: Some("#FF0000".into()),
                enabled: Some(true),
            },
        );
        let t = Theme::from_personalization(&p);
        let bar = t.components.get("bar").unwrap();
        assert!((bar.scale - 1.5).abs() < 1e-5, "own scale");
        assert!((bar.transparency - 0.2).abs() < 1e-5, "own transparency");
        assert!((bar.accent.r - 1.0).abs() < 1e-5, "own accent");
        // A component without overrides keeps the global accent.
        let osd = t.components.get("osd").unwrap();
        assert_eq!(osd.accent, t.palette.primary);
    }

    #[test]
    fn component_scale_multiplies_the_master_scale() {
        let mut p = Personalization::default();
        p.ui_scale = 2.0;
        p.components.insert(
            "dock".into(),
            ComponentOverride { scale: Some(1.5), ..Default::default() },
        );
        let t = Theme::from_personalization(&p);
        // 2.0 master x 1.5 own = 3.0, clamped to 2.0.
        assert!((t.component_scale("dock") - 2.0).abs() < 1e-5);
    }

    #[test]
    fn surface_for_applies_the_effective_transparency() {
        let mut p = Personalization::default();
        p.transparency_global = true;
        p.transparency.content_transparency = 0.6;
        let t = Theme::from_personalization(&p);
        // Every component must follow the global slider, and the base tokens
        // stay opaque so a module that paints them directly is the bug.
        for name in COMPONENTS {
            let s = t.surface_for(name, 1);
            assert!(
                (s.a - 0.4).abs() < 1e-5,
                "{name}: expected alpha 0.4, got {}",
                s.a
            );
        }
        assert!((t.colors.layer1_base.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn surface_for_honours_a_component_override() {
        let mut p = Personalization::default();
        p.transparency_global = false;
        p.transparency.content_transparency = 0.9;
        p.components.insert(
            "bar".into(),
            ComponentOverride { transparency: Some(0.25), ..Default::default() },
        );
        let t = Theme::from_personalization(&p);
        assert!((t.surface_for("bar", 0).a - 0.75).abs() < 1e-5);
        // A component without an override keeps the global value.
        assert!((t.surface_for("dock", 0).a - 0.1).abs() < 1e-5);
    }

    #[test]
    fn scales_propagate() {
        let mut p = Personalization::default();
        p.rounding.scale = 2.0;
        p.sizes.scale = 2.0;
        p.fonts.scale = 2.0;
        let t = Theme::from_personalization(&p);
        assert!((t.rounding.normal - 34.0).abs() < 1e-3);
        assert!((t.sizes.bar_height - 80.0).abs() < 1e-3);
        assert!((t.fonts.size.normal - 32.0).abs() < 1e-3);
    }
}
