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
    let desc = font_description(font_family, px_size, weight);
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

/// Cached `FontDescription` for a (family, size, weight) triple.
///
/// `FontDescription::from_string` parses the family string on every call, and
/// `draw_text` runs ~60 times per frame on the settings panel. The set of
/// distinct triples is tiny, so a process-wide map removes the parse from the
/// hot path entirely.
fn font_description(font_family: &str, px_size: f64, weight: pango::Weight) -> FontDescription {
    type Key = (String, u32, u32);
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<Key, FontDescription>>,
    > = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let key: Key = (
        font_family.to_string(),
        (px_size * 100.0).round() as u32,
        weight_key(weight),
    );
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return hit.clone();
        }
    }
    let mut desc = FontDescription::from_string(font_family);
    desc.set_absolute_size(px_size * pango::SCALE as f64);
    desc.set_weight(weight);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, desc.clone());
    }
    desc
}

/// Measure text without drawing.
///
/// Cached: this is called on every icon of every frame (twice per icon — once
/// here and once inside `draw_icon`), and each call used to build a fresh cairo
/// surface, pango layout and font description. On the settings panel that was
/// ~80 layout creations per frame and the single biggest cost of `draw()`,
/// enough to push the 16 ms frame budget over and make every animation stutter.
/// Text metrics only change with the string, the family, the size and the
/// weight, so a small process-wide map is exact.
pub fn measure_text(text: &str, font_family: &str, px_size: f64, weight: pango::Weight) -> (f64, f64) {
    type Key = (String, String, u32, u32);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<Key, (f64, f64)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    // `px_size` is compared at 1/100 px resolution: two frames with the same
    // layout produce the same key, and a scale drag still gets a new entry.
    let key: Key = (
        text.to_string(),
        font_family.to_string(),
        (px_size * 100.0).round() as u32,
        weight_key(weight),
    );
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return *hit;
        }
    }
    let size = measure_text_uncached(text, font_family, px_size, weight);
    if let Ok(mut guard) = cache.lock() {
        // Keep the map bounded: a scale drag produces one entry per step.
        if guard.len() > 4096 {
            guard.clear();
        }
        guard.insert(key, size);
    }
    size
}

/// Stable numeric key for a pango weight, for the metrics cache.
fn weight_key(w: pango::Weight) -> u32 {
    match w {
        pango::Weight::Thin => 100,
        pango::Weight::Ultralight => 200,
        pango::Weight::Light => 300,
        pango::Weight::Semilight => 350,
        pango::Weight::Book => 380,
        pango::Weight::Normal => 400,
        pango::Weight::Medium => 500,
        pango::Weight::Semibold => 600,
        pango::Weight::Bold => 700,
        pango::Weight::Ultrabold => 800,
        pango::Weight::Heavy => 900,
        pango::Weight::Ultraheavy => 1000,
        _ => 400,
    }
}

fn measure_text_uncached(text: &str, font_family: &str, px_size: f64, weight: pango::Weight) -> (f64, f64) {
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

/// Paint a soft drop shadow around a rounded card.
///
/// Painted as ROUNDED-RECT STROKES, not as filled rects. Three filled shadow
/// rects around a 1040x950 panel cover ~3.2 million pixels of software alpha
/// blending per frame, which cost 2-5 ms of the 16 ms frame budget and was the
/// single biggest reason the panel's animations stuttered. A stroke of
/// thickness `spread` only paints the band around the card — ~150k pixels —
/// and reads exactly the same: a halo outside the card, which the card itself
/// covers anyway.
///
/// This lives here, not in a module, so every surface of the shell casts the
/// same shadow. Before, the shadow was inline in the settings panel and no
/// other module had one, which is why the shell looked like a collection of
/// unrelated pieces.
///
/// `spread` is the total halo width in pixels; the shadow is drawn as three
/// concentric bands at 1/3, 2/3 and 3/3 of it, each fainter than the last.
pub fn paint_shadow(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, radius: f64, spread: f64) {
    if spread <= 0.0 {
        return;
    }
    let shadow = theme.colors.shadow;
    // Three bands, outermost faintest. The offsets are fractions of `spread`
    // so the halo scales with the UI scale like everything else.
    for (i, frac) in [1.0_f64, 0.66, 0.33].iter().enumerate() {
        let band = spread * frac;
        let alpha = 0.05 + 0.03 * i as f32;
        // The stroke is centred on the path, so the path is inset by half the
        // line width: the band then starts exactly at the card edge.
        stroke_rounded(
            cr,
            x - band / 2.0,
            y - band / 2.0 + spread * 0.16,
            w + band,
            h + band,
            radius + band / 2.0,
            band,
            shadow.with_alpha(alpha),
        );
    }
}

/// Paint the hairline border of an elevated card.
///
/// Two strokes: the outer one uses the theme's border token, the inner one a
/// faint `outline_variant` inset by half a pixel. Together they read as a light
/// source above the card, the same trick Material 3 uses for elevated
/// surfaces. Shared so every card in the shell has the same edge.
pub fn paint_card_border(cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    stroke_rounded(cr, x, y, w, h, radius, 1.0, theme.colors.layer0_border);
    stroke_rounded(
        cr,
        x + 0.5,
        y + 0.5,
        w - 1.0,
        h - 1.0,
        (radius - 0.5).max(0.0),
        1.0,
        theme.colors.outline_variant.with_alpha(0.35),
    );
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
    // Draw through one layout instead of measuring and then drawing: the two
    // calls built two pango layouts for every icon of every frame.
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = FontDescription::from_string(&theme.fonts.family.icon_material);
    desc.set_absolute_size(size * pango::SCALE as f64);
    desc.set_weight(pango::Weight::Normal);
    layout.set_font_description(Some(&desc));
    layout.set_text(name);
    let (w, h) = layout.pixel_size();
    cr.move_to(cx - w as f64 / 2.0, cy - h as f64 / 2.0);
    set_color(cr, color, alpha);
    pangocairo::functions::show_layout(cr, &layout);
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
