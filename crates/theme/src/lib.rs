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
use std::path::Path;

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
}

impl Default for AnimationConfig {
    fn default() -> Self {
        AnimationConfig { speed: 1.0, enabled: true }
    }
}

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
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_personalization(&Personalization::default())
    }
}

impl Theme {
    /// Resolve a complete theme from the personalization section.
    pub fn from_personalization(p: &Personalization) -> Self {
        let mut palette = p
            .palette_file
            .as_deref()
            .and_then(|f| M3Palette::from_scss_file(Path::new(f)).ok())
            .or_else(|| {
                default_palette_paths()
                    .iter()
                    .find_map(|path| M3Palette::from_scss_file(path).ok())
            })
            .unwrap_or_default();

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
        }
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
