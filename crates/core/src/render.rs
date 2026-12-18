//! Cairo/pango drawing helpers that consume [`maple_theme::Theme`] tokens.
//!
//! Every module paints through these helpers so colors, radii, fonts and
//! transparency stay consistent across the whole shell.

use maple_theme::{Rgba, Theme};
use pangocairo::cairo::{Context, Operator};
use pangocairo::pango::{self, EllipsizeMode, FontDescription};

/// Set the cairo source to a theme color, optionally multiplying alpha.
pub fn set_color(cr: &Context, c: Rgba, alpha_mul: f64) {
    cr.set_source_rgba(
        c.r as f64,
        c.g as f64,
        c.b as f64,
        (c.a as f64 * alpha_mul).clamp(0.0, 1.0),
    );
}

/// Rounded rectangle path with per-corner radii.
pub fn rounded_rect(
    cr: &Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r_tl: f64,
    r_tr: f64,
    r_br: f64,
    r_bl: f64,
) {
    use std::f64::consts::FRAC_PI_2;
    let r_tl = r_tl.min(w * 0.5).min(h * 0.5);
    let r_tr = r_tr.min(w * 0.5).min(h * 0.5);
    let r_br = r_br.min(w * 0.5).min(h * 0.5);
    let r_bl = r_bl.min(w * 0.5).min(h * 0.5);

    cr.new_sub_path();
    cr.arc(x + w - r_tr, y + r_tr, r_tr, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r_br, y + h - r_br, r_br, 0.0, FRAC_PI_2);
    cr.arc(x + r_bl, y + h - r_bl, r_bl, FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r_tl, y + r_tl, r_tl, std::f64::consts::PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// Fill a rounded rectangle with a theme color.
pub fn fill_rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, color: Rgba) {
    rounded_rect(cr, x, y, w, h, r, r, r, r);
    set_color(cr, color, 1.0);
    cr.fill().ok();
}

/// Fill a rounded rectangle with per-corner radii.
pub fn fill_rounded_corners(
    cr: &Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r_tl: f64,
    r_tr: f64,
    r_br: f64,
    r_bl: f64,
    color: Rgba,
) {
    rounded_rect(cr, x, y, w, h, r_tl, r_tr, r_br, r_bl);
    set_color(cr, color, 1.0);
    cr.fill().ok();
}

/// Stroke a rounded rectangle border.
pub fn stroke_rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, width: f64, color: Rgba) {
    rounded_rect(cr, x, y, w, h, r, r, r, r);
    set_color(cr, color, 1.0);
    cr.set_line_width(width);
    cr.stroke().ok();
}

/// Draw text with pango. Returns the logical width in pixels.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    cr: &Context,
    text: &str,
    font_family: &str,
    px_size: f64,
    weight: pango::Weight,
    color: Rgba,
    alpha: f64,
    x: f64,
    y: f64,
    max_width: Option<f64>,
    ellipsize: bool,
) -> f64 {
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = FontDescription::from_string(font_family);
    desc.set_absolute_size(px_size * pango::SCALE as f64);
    desc.set_weight(weight);
    layout.set_font_description(Some(&desc));
    if let Some(w) = max_width {
        layout.set_width((w * pango::SCALE as f64) as i32);
        if ellipsize {
            layout.set_ellipsize(EllipsizeMode::End);
        }
    }
    layout.set_text(text);
    let (w, _h) = layout.pixel_size();
    cr.move_to(x, y);
    set_color(cr, color, alpha);
    pangocairo::functions::show_layout(cr, &layout);
    w as f64
}

/// Measure text without drawing.
pub fn measure_text(text: &str, font_family: &str, px_size: f64, weight: pango::Weight) -> (f64, f64) {
    let layout = pangocairo::functions::create_layout(&Context::new(&pangocairo::cairo::ImageSurface::create(
        pangocairo::cairo::Format::ARgb32,
        1,
        1,
    )
    .unwrap())
    .unwrap());
    let mut desc = FontDescription::from_string(font_family);
    desc.set_absolute_size(px_size * pango::SCALE as f64);
    desc.set_weight(weight);
    layout.set_font_description(Some(&desc));
    layout.set_text(text);
    let (w, h) = layout.pixel_size();
    (w as f64, h as f64)
}

/// Clear the surface to fully transparent.
pub fn clear(cr: &Context) {
    cr.set_operator(Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    cr.paint().ok();
    cr.set_operator(Operator::Over);
}

/// Paint a module's background layer using the theme's layer tokens.
/// `layer` 0 = bar/dock, 1..4 = popups/overlays.
pub fn paint_layer_background(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, layer: u8, radius: f64) {
    let color = theme.layer(layer);
    fill_rounded(cr, x, y, w, h, radius, color);
}

/// Paint a hover/active highlight using the theme's layer hover tokens.
pub fn paint_hover(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, radius: f64, layer: u8, active: bool) {
    let color = match (layer, active) {
        (0, false) => theme.colors.layer0_hover,
        (0, true) => theme.colors.layer0_active,
        (1, false) => theme.colors.layer1_hover,
        (1, true) => theme.colors.layer1_active,
        (2, false) => theme.colors.layer2_hover,
        (2, true) => theme.colors.layer2_active,
        (3, false) => theme.colors.layer3_hover,
        (3, true) => theme.colors.layer3_active,
        (_, false) => theme.colors.layer4_hover,
        (_, true) => theme.colors.layer4_active,
    };
    fill_rounded(cr, x, y, w, h, radius, color);
}

/// Paint a pill/chip with the primary container color.
pub fn paint_pill(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, radius: f64, active: bool) {
    let color = if active {
        theme.colors.primary_container
    } else {
        theme.colors.layer1
    };
    fill_rounded(cr, x, y, w, h, radius, color);
}

/// Paint a progress bar (used by OSD, media, resources).
pub fn paint_progress(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, radius: f64, progress: f64) {
    fill_rounded(cr, x, y, w, h, radius, theme.colors.layer2);
    let p = progress.clamp(0.0, 1.0);
    if p > 0.0 {
        fill_rounded(cr, x, y, w * p, h, radius, theme.colors.primary);
    }
}

/// Paint a divider line.
pub fn paint_divider(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64) {
    fill_rounded(cr, x, y, w, h, h * 0.5, theme.colors.outline_variant);
}

/// Draw a Material Symbols icon by ligature name, centered in the given box.
/// Returns the drawn size.
pub fn draw_icon(
    cr: &Context,
    theme: &Theme,
    name: &str,
    size: f64,
    color: Rgba,
    alpha: f64,
    cx: f64,
    cy: f64,
) -> f64 {
    let (w, h) = measure_text(name, &theme.fonts.family.icon_material, size, pango::Weight::Normal);
    draw_text(
        cr,
        name,
        &theme.fonts.family.icon_material,
        size,
        pango::Weight::Normal,
        color,
        alpha,
        cx - w / 2.0,
        cy - h / 2.0,
        None,
        false,
    );
    size
}

/// Draw a circular progress ring (used by the resources widget).
/// `progress` is 0..=1; the ring is drawn clockwise from the top.
pub fn paint_circular_progress(
    cr: &Context,
    cx: f64,
    cy: f64,
    radius: f64,
    line_width: f64,
    progress: f64,
    track: Rgba,
    fill: Rgba,
) {
    use std::f64::consts::PI;
    // Track.
    cr.new_sub_path();
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    set_color(cr, track, 1.0);
    cr.set_line_width(line_width);
    cr.stroke().ok();

    let p = progress.clamp(0.0, 1.0);
    if p <= 0.0 {
        return;
    }
    // Filled pie slice for the "filled" style.
    cr.new_sub_path();
    cr.move_to(cx, cy);
    cr.arc(cx, cy, radius, -PI / 2.0, -PI / 2.0 + 2.0 * PI * p);
    cr.close_path();
    set_color(cr, fill, 1.0);
    cr.fill().ok();
}

/// Draw a circular progress outline (ring only).
pub fn paint_circular_outline(
    cr: &Context,
    cx: f64,
    cy: f64,
    radius: f64,
    line_width: f64,
    progress: f64,
    track: Rgba,
    fill: Rgba,
) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    set_color(cr, track, 1.0);
    cr.set_line_width(line_width);
    cr.stroke().ok();

    let p = progress.clamp(0.0, 1.0);
    if p <= 0.0 {
        return;
    }
    cr.new_sub_path();
    cr.arc(cx, cy, radius, -PI / 2.0, -PI / 2.0 + 2.0 * PI * p);
    set_color(cr, fill, 1.0);
    cr.set_line_width(line_width);
    cr.stroke().ok();
}
