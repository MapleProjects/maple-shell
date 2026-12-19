//! Derived color layers. Mirrors end4-pC's `Appearance.colors` so every module
//! paints with the same semantic tokens instead of raw palette entries.

use crate::color::Rgba;
use crate::palette::M3Palette;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorTokens {
    pub subtext: Rgba,

    // Layer 0 (base surface of the shell)
    pub layer0_base: Rgba,
    pub layer0: Rgba,
    pub on_layer0: Rgba,
    pub layer0_hover: Rgba,
    pub layer0_active: Rgba,
    pub layer0_border: Rgba,

    // Layer 1
    pub layer1_base: Rgba,
    pub layer1: Rgba,
    pub on_layer1: Rgba,
    pub on_layer1_inactive: Rgba,
    pub layer1_hover: Rgba,
    pub layer1_active: Rgba,

    // Layer 2
    pub layer2_base: Rgba,
    pub layer2: Rgba,
    pub layer2_hover: Rgba,
    pub layer2_active: Rgba,
    pub layer2_disabled: Rgba,
    pub on_layer2: Rgba,
    pub on_layer2_disabled: Rgba,

    // Layer 3
    pub layer3_base: Rgba,
    pub layer3: Rgba,
    pub layer3_hover: Rgba,
    pub layer3_active: Rgba,
    pub on_layer3: Rgba,

    // Layer 4
    pub layer4_base: Rgba,
    pub layer4: Rgba,
    pub layer4_hover: Rgba,
    pub layer4_active: Rgba,
    pub on_layer4: Rgba,

    // Primary
    pub primary: Rgba,
    pub on_primary: Rgba,
    pub primary_hover: Rgba,
    pub primary_active: Rgba,
    pub primary_container: Rgba,
    pub primary_container_hover: Rgba,
    pub primary_container_active: Rgba,
    pub on_primary_container: Rgba,

    // Secondary
    pub secondary: Rgba,
    pub on_secondary: Rgba,
    pub secondary_hover: Rgba,
    pub secondary_active: Rgba,
    pub secondary_container: Rgba,
    pub secondary_container_hover: Rgba,
    pub secondary_container_active: Rgba,
    pub on_secondary_container: Rgba,

    // Tertiary
    pub tertiary: Rgba,
    pub on_tertiary: Rgba,
    pub tertiary_hover: Rgba,
    pub tertiary_active: Rgba,
    pub tertiary_container: Rgba,
    pub tertiary_container_hover: Rgba,
    pub tertiary_container_active: Rgba,
    pub on_tertiary_container: Rgba,

    // Surfaces
    pub background_surface_container: Rgba,
    pub surface_container_low: Rgba,
    pub surface_container: Rgba,
    pub surface_container_high: Rgba,
    pub surface_container_highest: Rgba,
    pub surface_container_highest_hover: Rgba,
    pub surface_container_highest_active: Rgba,
    pub on_surface: Rgba,
    pub on_surface_variant: Rgba,

    // Misc
    pub tooltip: Rgba,
    pub on_tooltip: Rgba,
    pub scrim: Rgba,
    pub shadow: Rgba,
    pub outline: Rgba,
    pub outline_variant: Rgba,
    pub error: Rgba,
    pub error_hover: Rgba,
    pub error_active: Rgba,
    pub on_error: Rgba,
    pub error_container: Rgba,
    pub error_container_hover: Rgba,
    pub error_container_active: Rgba,
    pub on_error_container: Rgba,

    // Success
    pub success: Rgba,
    pub on_success: Rgba,
    pub success_container: Rgba,
    pub on_success_container: Rgba,
}

impl ColorTokens {
    /// Build the derived tokens from a palette plus the two transparency knobs
    /// (`background_transparency` for layer 0, `content_transparency` for the
    /// overlay layers). `extra_background_tint` mirrors the end4-pC option that
    /// tints the base layer with the primary color.
    pub fn derive(
        m3: &M3Palette,
        background_transparency: f32,
        content_transparency: f32,
        extra_background_tint: bool,
    ) -> Self {
        let bt = background_transparency.clamp(0.0, 1.0);
        let ct = content_transparency.clamp(0.0, 1.0);

        let layer0_base = if extra_background_tint {
            m3.background.mix(m3.primary, 0.99)
        } else {
            m3.background
        };
        let layer0 = layer0_base.transparentize(bt);
        let on_layer0 = m3.on_background;
        let layer0_hover = layer0.mix(on_layer0, 0.9).transparentize(ct);
        let layer0_active = layer0.mix(on_layer0, 0.8).transparentize(ct);
        let layer0_border = m3.outline_variant.mix(layer0, 0.4);

        // `solve_overlay` returns an OPAQUE colour (a = 1.0) because it blends
        // two surfaces. That made layer1..layer4 ignore the content
        // transparency entirely: the slider only ever affected layer0, so
        // "transparency" looked like it did nothing on every card and panel.
        // Each layer now carries the content alpha on top of the blend.
        let layer1_base = m3.surface_container_low;
        let layer1 = Rgba::solve_overlay(layer0_base, layer1_base, 1.0 - ct).with_alpha(1.0 - ct);
        let on_layer1 = m3.on_surface_variant;
        let on_layer1_inactive = on_layer1.mix(layer1, 0.45);
        let layer1_hover = layer1.mix(on_layer1, 0.92).transparentize(ct);
        let layer1_active = layer1.mix(on_layer1, 0.85).transparentize(ct);

        let layer2_base = m3.surface_container;
        let layer2 = Rgba::solve_overlay(layer1_base, layer2_base, 1.0 - ct).with_alpha(1.0 - ct);
        let on_layer2 = m3.on_surface;
        let layer2_hover = Rgba::solve_overlay(layer1_base, layer2_base.mix(on_layer2, 0.90), 1.0 - ct).with_alpha(1.0 - ct);
        let layer2_active = Rgba::solve_overlay(layer1_base, layer2_base.mix(on_layer2, 0.80), 1.0 - ct).with_alpha(1.0 - ct);
        let layer2_disabled = Rgba::solve_overlay(layer1_base, layer2_base.mix(m3.background, 0.8), 1.0 - ct).with_alpha(1.0 - ct);
        let on_layer2_disabled = on_layer2.mix(m3.background, 0.4);

        let layer3_base = m3.surface_container_high;
        let layer3 = Rgba::solve_overlay(layer2_base, layer3_base, 1.0 - ct).with_alpha(1.0 - ct);
        let on_layer3 = m3.on_surface;
        let layer3_hover = Rgba::solve_overlay(layer2_base, layer3_base.mix(on_layer3, 0.90), 1.0 - ct).with_alpha(1.0 - ct);
        let layer3_active = Rgba::solve_overlay(layer2_base, layer3_base.mix(on_layer3, 0.80), 1.0 - ct).with_alpha(1.0 - ct);

        let layer4_base = m3.surface_container_highest;
        let layer4 = Rgba::solve_overlay(layer3_base, layer4_base, 1.0 - ct).with_alpha(1.0 - ct);
        let on_layer4 = m3.on_surface;
        let layer4_hover = Rgba::solve_overlay(layer3_base, layer4_base.mix(on_layer4, 0.90), 1.0 - ct).with_alpha(1.0 - ct);
        let layer4_active = Rgba::solve_overlay(layer3_base, layer4_base.mix(on_layer4, 0.80), 1.0 - ct).with_alpha(1.0 - ct);

        let primary = m3.primary;
        let primary_hover = primary.mix(layer1_hover, 0.87);
        let primary_active = primary.mix(layer1_active, 0.7);
        let primary_container = m3.primary_container;
        let primary_container_hover = primary_container.mix(m3.on_primary_container, 0.9);
        let primary_container_active = primary_container.mix(m3.on_primary_container, 0.8);

        let secondary = m3.secondary;
        let secondary_hover = secondary.mix(layer1_hover, 0.85);
        let secondary_active = secondary.mix(layer1_active, 0.4);
        let secondary_container = m3.secondary_container;
        let secondary_container_hover = secondary_container.mix(m3.on_secondary_container, 0.90);
        let secondary_container_active = secondary_container.mix(m3.on_secondary_container, 0.54);

        let tertiary = m3.tertiary;
        let tertiary_hover = tertiary.mix(layer1_hover, 0.85);
        let tertiary_active = tertiary.mix(layer1_active, 0.4);
        let tertiary_container = m3.tertiary_container;
        let tertiary_container_hover = tertiary_container.mix(m3.on_tertiary_container, 0.90);
        let tertiary_container_active = tertiary_container.mix(layer1_active, 0.54);

        let error = m3.error;
        let error_hover = error.mix(layer1_hover, 0.85);
        let error_active = error.mix(layer1_active, 0.7);
        let error_container = m3.error_container;
        let error_container_hover = error_container.mix(m3.on_error_container, 0.90);
        let error_container_active = error_container.mix(m3.on_error_container, 0.70);

        ColorTokens {
            subtext: m3.outline,
            layer0_base,
            layer0,
            on_layer0,
            layer0_hover,
            layer0_active,
            layer0_border,
            layer1_base,
            layer1,
            on_layer1,
            on_layer1_inactive,
            layer1_hover,
            layer1_active,
            layer2_base,
            layer2,
            layer2_hover,
            layer2_active,
            layer2_disabled,
            on_layer2,
            on_layer2_disabled,
            layer3_base,
            layer3,
            layer3_hover,
            layer3_active,
            on_layer3,
            layer4_base,
            layer4,
            layer4_hover,
            layer4_active,
            on_layer4,
            primary,
            on_primary: m3.on_primary,
            primary_hover,
            primary_active,
            primary_container,
            primary_container_hover,
            primary_container_active,
            on_primary_container: m3.on_primary_container,
            secondary,
            on_secondary: m3.on_secondary,
            secondary_hover,
            secondary_active,
            secondary_container,
            secondary_container_hover,
            secondary_container_active,
            on_secondary_container: m3.on_secondary_container,
            tertiary,
            on_tertiary: m3.on_tertiary,
            tertiary_hover,
            tertiary_active,
            tertiary_container,
            tertiary_container_hover,
            tertiary_container_active,
            on_tertiary_container: m3.on_tertiary_container,
            background_surface_container: m3.surface_container.transparentize(bt),
            surface_container_low: Rgba::solve_overlay(m3.background, m3.surface_container_low, 1.0 - ct),
            surface_container: Rgba::solve_overlay(m3.surface_container_low, m3.surface_container, 1.0 - ct),
            surface_container_high: Rgba::solve_overlay(m3.surface_container, m3.surface_container_high, 1.0 - ct),
            surface_container_highest: Rgba::solve_overlay(m3.surface_container_high, m3.surface_container_highest, 1.0 - ct),
            surface_container_highest_hover: m3.surface_container_highest.mix(m3.on_surface, 0.95),
            surface_container_highest_active: m3.surface_container_highest.mix(m3.on_surface, 0.85),
            on_surface: m3.on_surface,
            on_surface_variant: m3.on_surface_variant,
            tooltip: m3.inverse_surface,
            on_tooltip: m3.inverse_on_surface,
            scrim: m3.scrim.transparentize(0.5),
            shadow: m3.shadow.transparentize(0.7),
            outline: m3.outline,
            outline_variant: m3.outline_variant,
            error,
            error_hover,
            error_active,
            on_error: m3.on_error,
            error_container,
            error_container_hover,
            error_container_active,
            on_error_container: m3.on_error_container,
            success: m3.success,
            on_success: m3.on_success,
            success_container: m3.success_container,
            on_success_container: m3.on_success_container,
        }
    }

    /// Look up a token by the name used in end4-pC's `getColorFromName`.
    pub fn by_name(&self, name: &str) -> Rgba {
        match name {
            "primary" => self.primary,
            "secondary" => self.secondary,
            "tertiary" => self.tertiary,
            "primaryContainer" => self.primary_container,
            "secondaryContainer" => self.secondary_container,
            "tertiaryContainer" => self.tertiary_container,
            "layer0" => self.layer0,
            "layer1" => self.layer1,
            "layer0Border" => self.layer0_border,
            "black" => Rgba::BLACK,
            _ => self.primary_container,
        }
    }
}
