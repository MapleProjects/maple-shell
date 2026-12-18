//! Color primitives shared by every maple-shell module.
//!
//! All colors are stored as straight (non-premultiplied) RGBA in `f32` 0..=1 so
//! they can be handed to cairo without conversion. The helpers mirror the
//! `ColorUtils` functions used by end4-pC (`mix`, `transparentize`,
//! `solveOverlayColor`) so migrated configs keep the exact same look.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Rgba { r, g, b, a }
    }

    /// Parse `#RGB`, `#RRGGBB` or `#RRGGBBAA` (leading `#` optional).
    pub fn from_hex(s: &str) -> Option<Rgba> {
        let s = s.trim().trim_start_matches('#');
        let parse = |slice: &str| u8::from_str_radix(slice, 16).ok();
        match s.len() {
            3 => {
                let r = parse(&s[0..1])?;
                let g = parse(&s[1..2])?;
                let b = parse(&s[2..3])?;
                Some(Rgba::new(
                    (r * 17) as f32 / 255.0,
                    (g * 17) as f32 / 255.0,
                    (b * 17) as f32 / 255.0,
                    1.0,
                ))
            }
            6 => {
                let r = parse(&s[0..2])?;
                let g = parse(&s[2..4])?;
                let b = parse(&s[4..6])?;
                Some(Rgba::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0))
            }
            8 => {
                let r = parse(&s[0..2])?;
                let g = parse(&s[2..4])?;
                let b = parse(&s[4..6])?;
                let a = parse(&s[6..8])?;
                Some(Rgba::new(
                    r as f32 / 255.0,
                    g as f32 / 255.0,
                    b as f32 / 255.0,
                    a as f32 / 255.0,
                ))
            }
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        format!(
            "#{:02X}{:02X}{:02X}",
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    /// Linear interpolation between two colors. `t = 0` returns `self`.
    pub fn mix(self, other: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        Rgba {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    /// Reduce alpha by `amount` (0..=1). Mirrors `ColorUtils.transparentize`.
    pub fn transparentize(self, amount: f32) -> Rgba {
        Rgba { a: (self.a * (1.0 - amount.clamp(0.0, 1.0))).clamp(0.0, 1.0), ..self }
    }

    pub fn with_alpha(self, a: f32) -> Rgba {
        Rgba { a: a.clamp(0.0, 1.0), ..self }
    }

    /// Composite `overlay` on top of `base` with `alpha` (0..=1), returning an
    /// opaque color. Mirrors `ColorUtils.solveOverlayColor`.
    pub fn solve_overlay(base: Rgba, overlay: Rgba, alpha: f32) -> Rgba {
        let a = alpha.clamp(0.0, 1.0);
        Rgba {
            r: base.r * (1.0 - a) + overlay.r * a,
            g: base.g * (1.0 - a) + overlay.g * a,
            b: base.b * (1.0 - a) + overlay.b * a,
            a: 1.0,
        }
    }

    /// Relative luminance (sRGB, WCAG) used to pick readable foregrounds.
    pub fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < 0.5
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Rgba::TRANSPARENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_variants() {
        assert_eq!(Rgba::from_hex("#fff"), Some(Rgba::new(1.0, 1.0, 1.0, 1.0)));
        assert_eq!(Rgba::from_hex("#000000"), Some(Rgba::BLACK));
        let c = Rgba::from_hex("#11223380").unwrap();
        assert!((c.a - 128.0 / 255.0).abs() < 1e-4);
        assert_eq!(Rgba::from_hex("nope"), None);
    }

    #[test]
    fn mix_and_transparentize() {
        let a = Rgba::new(0.0, 0.0, 0.0, 1.0);
        let b = Rgba::new(1.0, 1.0, 1.0, 1.0);
        let m = a.mix(b, 0.5);
        assert!((m.r - 0.5).abs() < 1e-6);
        assert!((a.transparentize(0.25).a - 0.75).abs() < 1e-6);
    }
}
