//! Non-color personalization tokens: rounding, sizes, fonts, animation and
//! transparency. Every module reads these from the shared `Theme` so a single
//! edit in `config.json` propagates to the whole shell.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rounding {
    pub unsharpen: f32,
    pub unsharpenmore: f32,
    pub verysmall: f32,
    pub small: f32,
    pub normal: f32,
    pub large: f32,
    pub verylarge: f32,
    pub full: f32,
    pub screen_rounding: f32,
    pub window_rounding: f32,
}

impl Default for Rounding {
    fn default() -> Self {
        Rounding {
            unsharpen: 2.0,
            unsharpenmore: 6.0,
            verysmall: 8.0,
            small: 12.0,
            normal: 17.0,
            large: 23.0,
            verylarge: 30.0,
            full: 9999.0,
            screen_rounding: 23.0,
            window_rounding: 18.0,
        }
    }
}

impl Rounding {
    /// Scale every radius by `scale` (the `personalization.rounding.scale` knob).
    pub fn scaled(&self, scale: f32) -> Self {
        let s = |v: f32| if v >= 9000.0 { v } else { v * scale };
        Rounding {
            unsharpen: s(self.unsharpen),
            unsharpenmore: s(self.unsharpenmore),
            verysmall: s(self.verysmall),
            small: s(self.small),
            normal: s(self.normal),
            large: s(self.large),
            verylarge: s(self.verylarge),
            full: self.full,
            screen_rounding: s(self.screen_rounding),
            window_rounding: s(self.window_rounding),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sizes {
    pub base_bar_height: f32,
    pub bar_height: f32,
    pub bar_center_side_module_width: f32,
    pub bar_center_side_module_width_shortened: f32,
    pub bar_center_side_module_width_hella_shortened: f32,
    pub bar_shorten_screen_width_threshold: f32,
    pub bar_hella_shorten_screen_width_threshold: f32,
    pub elevation_margin: f32,
    pub fab_shadow_radius: f32,
    pub fab_hovered_shadow_radius: f32,
    pub hyprland_gaps_out: f32,
    pub media_controls_width: f32,
    pub media_controls_height: f32,
    pub notification_popup_width: f32,
    pub osd_width: f32,
    pub search_width_collapsed: f32,
    pub search_width: f32,
    pub sidebar_width: f32,
    pub sidebar_width_extended: f32,
    pub base_vertical_bar_width: f32,
    pub vertical_bar_width: f32,
    pub wallpaper_selector_width: f32,
    pub wallpaper_selector_height: f32,
    pub wallpaper_selector_item_margins: f32,
    pub wallpaper_selector_item_padding: f32,
    /// Global UI scale applied on top of every size.
    pub scale: f32,
}

impl Default for Sizes {
    fn default() -> Self {
        Sizes {
            base_bar_height: 40.0,
            bar_height: 40.0,
            bar_center_side_module_width: 140.0,
            bar_center_side_module_width_shortened: 280.0,
            bar_center_side_module_width_hella_shortened: 190.0,
            bar_shorten_screen_width_threshold: 1200.0,
            bar_hella_shorten_screen_width_threshold: 1000.0,
            elevation_margin: 10.0,
            fab_shadow_radius: 5.0,
            fab_hovered_shadow_radius: 7.0,
            hyprland_gaps_out: 5.0,
            media_controls_width: 440.0,
            media_controls_height: 160.0,
            notification_popup_width: 410.0,
            osd_width: 180.0,
            search_width_collapsed: 210.0,
            search_width: 360.0,
            sidebar_width: 460.0,
            sidebar_width_extended: 750.0,
            base_vertical_bar_width: 46.0,
            vertical_bar_width: 46.0,
            wallpaper_selector_width: 1200.0,
            wallpaper_selector_height: 690.0,
            wallpaper_selector_item_margins: 8.0,
            wallpaper_selector_item_padding: 6.0,
            scale: 1.0,
        }
    }
}

impl Sizes {
    pub fn scaled(&self, scale: f32) -> Self {
        let mut s = self.clone();
        s.scale = scale;
        s.base_bar_height *= scale;
        s.bar_height *= scale;
        s.bar_center_side_module_width *= scale;
        s.bar_center_side_module_width_shortened *= scale;
        s.bar_center_side_module_width_hella_shortened *= scale;
        s.elevation_margin *= scale;
        s.fab_shadow_radius *= scale;
        s.fab_hovered_shadow_radius *= scale;
        s.hyprland_gaps_out *= scale;
        s.media_controls_width *= scale;
        s.media_controls_height *= scale;
        s.notification_popup_width *= scale;
        s.osd_width *= scale;
        s.search_width_collapsed *= scale;
        s.search_width *= scale;
        s.sidebar_width *= scale;
        s.sidebar_width_extended *= scale;
        s.base_vertical_bar_width *= scale;
        s.vertical_bar_width *= scale;
        s.wallpaper_selector_width *= scale;
        s.wallpaper_selector_height *= scale;
        s.wallpaper_selector_item_margins *= scale;
        s.wallpaper_selector_item_padding *= scale;
        s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontFamilies {
    pub main: String,
    pub numbers: String,
    pub title: String,
    pub icon_material: String,
    pub icon_nerd: String,
    pub monospace: String,
    pub reading: String,
    pub expressive: String,
}

impl Default for FontFamilies {
    fn default() -> Self {
        FontFamilies {
            main: "Google Sans Flex".into(),
            numbers: "Google Sans Flex".into(),
            title: "Google Sans Flex".into(),
            icon_material: "Material Symbols Rounded".into(),
            icon_nerd: "JetBrains Mono NF".into(),
            monospace: "JetBrains Mono NF".into(),
            reading: "Readex Pro".into(),
            expressive: "Space Grotesk".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontSizes {
    pub smallest: f32,
    pub smaller: f32,
    pub smallie: f32,
    pub small: f32,
    pub normal: f32,
    pub large: f32,
    pub larger: f32,
    pub huge: f32,
    pub hugeass: f32,
    pub title: f32,
}

impl Default for FontSizes {
    fn default() -> Self {
        FontSizes {
            smallest: 10.0,
            smaller: 12.0,
            smallie: 13.0,
            small: 15.0,
            normal: 16.0,
            large: 17.0,
            larger: 19.0,
            huge: 22.0,
            hugeass: 23.0,
            title: 22.0,
        }
    }
}

impl FontSizes {
    pub fn scaled(&self, scale: f32) -> Self {
        let s = |v: f32| v * scale;
        FontSizes {
            smallest: s(self.smallest),
            smaller: s(self.smaller),
            smallie: s(self.smallie),
            small: s(self.small),
            normal: s(self.normal),
            large: s(self.large),
            larger: s(self.larger),
            huge: s(self.huge),
            hugeass: s(self.hugeass),
            title: s(self.title),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fonts {
    pub family: FontFamilies,
    pub size: FontSizes,
    /// Global font scale (the `personalization.font.scale` knob).
    pub scale: f32,
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts { family: FontFamilies::default(), size: FontSizes::default(), scale: 1.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimationCurves {
    pub expressive_fast_spatial: Vec<f32>,
    pub expressive_default_spatial: Vec<f32>,
    pub expressive_slow_spatial: Vec<f32>,
    pub expressive_effects: Vec<f32>,
    pub emphasized: Vec<f32>,
    pub emphasized_accel: Vec<f32>,
    pub emphasized_decel: Vec<f32>,
    pub standard: Vec<f32>,
    pub standard_accel: Vec<f32>,
    pub standard_decel: Vec<f32>,
    pub expressive_fast_spatial_duration: u32,
    pub expressive_default_spatial_duration: u32,
    pub expressive_slow_spatial_duration: u32,
    pub expressive_effects_duration: u32,
}

impl Default for AnimationCurves {
    fn default() -> Self {
        AnimationCurves {
            expressive_fast_spatial: vec![0.42, 1.67, 0.21, 0.90, 1.0, 1.0],
            expressive_default_spatial: vec![0.38, 1.21, 0.22, 1.00, 1.0, 1.0],
            expressive_slow_spatial: vec![0.39, 1.29, 0.35, 0.98, 1.0, 1.0],
            expressive_effects: vec![0.34, 0.80, 0.34, 1.00, 1.0, 1.0],
            emphasized: vec![0.05, 0.0, 0.1333, 0.06, 0.1667, 0.4, 0.2083, 0.82, 0.25, 1.0, 1.0, 1.0],
            emphasized_accel: vec![0.3, 0.0, 0.8, 0.15, 1.0, 1.0],
            emphasized_decel: vec![0.05, 0.7, 0.1, 1.0, 1.0, 1.0],
            standard: vec![0.2, 0.0, 0.0, 1.0, 1.0, 1.0],
            standard_accel: vec![0.3, 0.0, 1.0, 1.0, 1.0, 1.0],
            standard_decel: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            expressive_fast_spatial_duration: 350,
            expressive_default_spatial_duration: 500,
            expressive_slow_spatial_duration: 650,
            expressive_effects_duration: 200,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Animation {
    pub element_move_duration: u32,
    pub element_move_small_duration: u32,
    pub element_move_enter_duration: u32,
    pub element_move_exit_duration: u32,
    pub element_move_fast_duration: u32,
    pub element_resize_duration: u32,
    pub click_bounce_duration: u32,
    pub scroll_duration: u32,
    pub menu_decel_duration: u32,
    pub sidebar_slide_enter_duration: u32,
    pub sidebar_slide_exit_duration: u32,
    /// Global multiplier applied to every duration (0.0 disables animations).
    pub speed: f32,
    /// Android-style duration scales (already multiplied by `speed`).
    pub short_ms: u32,
    pub medium_ms: u32,
    pub long_ms: u32,
    pub curves: AnimationCurves,
}

impl Default for Animation {
    fn default() -> Self {
        Animation {
            element_move_duration: 500,
            element_move_small_duration: 350,
            element_move_enter_duration: 400,
            element_move_exit_duration: 200,
            element_move_fast_duration: 200,
            element_resize_duration: 300,
            click_bounce_duration: 400,
            scroll_duration: 200,
            menu_decel_duration: 350,
            sidebar_slide_enter_duration: 300,
            sidebar_slide_exit_duration: 250,
            speed: 1.0,
            short_ms: 150,
            medium_ms: 300,
            long_ms: 500,
            curves: AnimationCurves::default(),
        }
    }
}

impl Animation {
    pub fn scaled(&self, speed: f32) -> Self {
        let mut a = self.clone();
        a.speed = speed;
        let s = |v: u32| ((v as f32) * speed).round() as u32;
        a.element_move_duration = s(self.element_move_duration);
        a.element_move_small_duration = s(self.element_move_small_duration);
        a.element_move_enter_duration = s(self.element_move_enter_duration);
        a.element_move_exit_duration = s(self.element_move_exit_duration);
        a.element_move_fast_duration = s(self.element_move_fast_duration);
        a.element_resize_duration = s(self.element_resize_duration);
        a.click_bounce_duration = s(self.click_bounce_duration);
        a.scroll_duration = s(self.scroll_duration);
        a.menu_decel_duration = s(self.menu_decel_duration);
        a.sidebar_slide_enter_duration = s(self.sidebar_slide_enter_duration);
        a.sidebar_slide_exit_duration = s(self.sidebar_slide_exit_duration);
        a.short_ms = s(self.short_ms);
        a.medium_ms = s(self.medium_ms);
        a.long_ms = s(self.long_ms);
        a
    }

    /// Ease-out cubic for a 0..1 progress value.
    pub fn ease_out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// Ease-in-out cubic.
    pub fn ease_in_out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t < 0.5 {
            4.0 * t * t * t
        } else {
            1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
        }
    }
}

/// Transparency knobs. `background_transparency` affects layer 0 (bar/dock
/// background), `content_transparency` affects the overlay layers (popups,
/// sidebars, notifications).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transparency {
    pub enabled: bool,
    pub automatic: bool,
    pub background_transparency: f32,
    pub content_transparency: f32,
    /// When `automatic` is true, the background transparency is derived from
    /// the wallpaper vibrancy using the same quadratic as end4-pC.
    pub auto_content_transparency: f32,
}

impl Default for Transparency {
    fn default() -> Self {
        Transparency {
            enabled: true,
            automatic: false,
            background_transparency: 0.35,
            content_transparency: 1.0,
            auto_content_transparency: 0.9,
        }
    }
}

impl Transparency {
    /// Effective background transparency given a wallpaper vibrancy in 0..=1.
    pub fn effective_background(&self, vibrancy: f32, darkmode: bool) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        if self.automatic {
            let x = vibrancy.clamp(0.0, 1.0);
            let y = 0.5768 * x * x - 0.759 * x + 0.2896;
            let base = y.clamp(0.0, 0.22);
            (base - if darkmode { 0.0 } else { 0.12 }).clamp(0.0, 1.0)
        } else {
            self.background_transparency.clamp(0.0, 1.0)
        }
    }

    pub fn effective_content(&self) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        if self.automatic {
            self.auto_content_transparency.clamp(0.0, 1.0)
        } else {
            self.content_transparency.clamp(0.0, 1.0)
        }
    }
}
