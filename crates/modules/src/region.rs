//! Region selector module: full-screen overlay to pick a screen region for
//! screenshots. Saves the selection with `grim` and copies it to the clipboard.

use maple_core::render::{draw_text, fill_rounded, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-region",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::Exclusive)
    .exclusive_zone(-1)
    .topics(&["region.", "theme."])
}

pub struct RegionSelector {
    visible: bool,
    start: Option<(f64, f64)>,
    current: Option<(f64, f64)>,
}

impl RegionSelector {
    pub fn new() -> Self {
        RegionSelector { visible: false, start: None, current: None }
    }

    fn selection(&self) -> Option<(f64, f64, f64, f64)> {
        let (sx, sy) = self.start?;
        let (cx, cy) = self.current?;
        let x = sx.min(cx);
        let y = sy.min(cy);
        let w = (cx - sx).abs();
        let h = (cy - sy).abs();
        if w < 4.0 || h < 4.0 {
            return None;
        }
        Some((x, y, w, h))
    }

    fn capture(&self) {
        let Some((x, y, w, h)) = self.selection() else { return };
        let dir = std::env::var("HOME")
            .map(|h| format!("{h}/Pictures/Screenshots"))
            .unwrap_or_else(|_| "/tmp".into());
        let _ = std::fs::create_dir_all(&dir);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = format!("{dir}/{ts}.png");
        let geom = format!("{},{} {}x{}", x as i32, y as i32, w as i32, h as i32);
        let _ = Command::new("grim").args(["-g", &geom, &path]).output();
        // Copy to clipboard.
        let _ = Command::new("sh")
            .args(["-c", &format!("wl-copy -t image/png < {path}")])
            .output();
    }
}

impl Module for RegionSelector {
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.visible {
            InputRegion::Full
        } else {
            InputRegion::Empty
        }
    }

    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        if !self.visible {
            return;
        }
        let w = size.width as f64;
        let h = size.height as f64;

        // Dim the whole screen.
        fill_rounded(cr, 0.0, 0.0, w, h, 0.0, theme.colors.scrim);

        // Highlight the selection.
        if let Some((x, y, sw, sh)) = self.selection() {
            // Punch a hole: draw the selection border and clear the interior.
            cr.save().ok();
            cr.set_operator(pangocairo::cairo::Operator::Clear);
            cr.rectangle(x, y, sw, sh);
            cr.fill().ok();
            cr.restore().ok();

            stroke_rounded(cr, x, y, sw, sh, 0.0, 2.0, theme.colors.primary);

            // Size label.
            let label = format!("{} × {}", sw as i32, sh as i32);
            let lw = theme.px(90.0);
            let lh = theme.px(24.0);
            fill_rounded(cr, x, y - lh - theme.px(4.0), lw, lh, theme.rounding.small as f64, theme.colors.primary);
            draw_text(
                cr,
                &label,
                &theme.fonts.family.numbers,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_primary,
                1.0,
                x + theme.px(8.0),
                y - lh - theme.px(4.0) + theme.px(4.0),
                Some(lw - theme.px(16.0)),
                true,
            );
        } else {
            // Hint.
            draw_text(
                cr,
                "Arrastra para seleccionar · Esc para cancelar",
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Medium,
                theme.colors.on_layer0,
                0.9,
                w / 2.0 - theme.px(180.0),
                h / 2.0,
                Some(theme.px(360.0)),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "region.start" => {
                self.visible = true;
                self.start = None;
                self.current = None;
                Flow::Redraw
            }
            ModuleEvent::PointerPress(1, x, y) => {
                if self.visible {
                    self.start = Some((x, y));
                    self.current = Some((x, y));
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, y) => {
                if self.visible && self.start.is_some() {
                    self.current = Some((x, y));
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerRelease(1, _x, _y) => {
                if self.visible && self.start.is_some() {
                    self.capture();
                    self.visible = false;
                    self.start = None;
                    self.current = None;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                if keysym == smithay_client_toolkit::seat::keyboard::Keysym::Escape {
                    self.visible = false;
                    self.start = None;
                    self.current = None;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
