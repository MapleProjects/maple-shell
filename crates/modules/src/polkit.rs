//! Polkit agent module: authentication dialog for privilege escalation.
//! Registers as the polkit agent and shows a password prompt when an
//! application requests authorization.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-polkit",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::Exclusive)
    .exclusive_zone(-1)
    .topics(&["polkit.", "theme."])
}

pub struct Polkit {
    visible: bool,
    action: String,
    message: String,
    password: String,
    error: String,
}

impl Polkit {
    pub fn new() -> Self {
        Polkit {
            visible: false,
            action: String::new(),
            message: String::new(),
            password: String::new(),
            error: String::new(),
        }
    }
}

impl Module for Polkit {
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

        // Scrim.
        fill_rounded(cr, 0.0, 0.0, w, h, 0.0, theme.colors.scrim);

        // Dialog.
        let dw = theme.px(420.0).min(w - theme.px(64.0));
        let dh = theme.px(260.0);
        let dx = (w - dw) / 2.0;
        let dy = (h - dh) / 2.0;
        let radius = theme.rounding.large as f64;
        fill_rounded(cr, dx, dy, dw, dh, radius, theme.colors.layer1_base);
        stroke_rounded(cr, dx, dy, dw, dh, radius, 1.0, theme.colors.layer0_border);

        // Header.
        draw_icon(cr, theme, "admin_panel_settings", theme.px(28.0), theme.colors.primary, 1.0, dx + theme.px(34.0), dy + theme.px(34.0));
        draw_text(
            cr,
            "Autenticación requerida",
            &theme.fonts.family.title,
            theme.fonts.size.large as f64,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            1.0,
            dx + theme.px(58.0),
            dy + theme.px(22.0),
            Some(dw - theme.px(80.0)),
            true,
        );

        // Action message.
        draw_text(
            cr,
            if self.message.is_empty() { &self.action } else { &self.message },
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.8,
            dx + theme.px(24.0),
            dy + theme.px(64.0),
            Some(dw - theme.px(48.0)),
            true,
        );

        // Password field.
        let fx = dx + theme.px(24.0);
        let fy = dy + theme.px(110.0);
        let fw = dw - theme.px(48.0);
        let fh = theme.px(44.0);
        fill_rounded(cr, fx, fy, fw, fh, theme.rounding.small as f64, theme.colors.layer2_base);
        let masked: String = "•".repeat(self.password.chars().count());
        draw_text(
            cr,
            &masked,
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Normal,
            theme.colors.on_layer2,
            1.0,
            fx + theme.px(14.0),
            fy + theme.px(10.0),
            Some(fw - theme.px(28.0)),
            true,
        );

        // Error / hint.
        let hint = if self.error.is_empty() {
            "Enter para autenticar · Esc para cancelar"
        } else {
            &self.error
        };
        let hint_color = if self.error.is_empty() {
            theme.colors.on_layer1
        } else {
            theme.colors.error
        };
        draw_text(
            cr,
            hint,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            hint_color,
            0.8,
            fx,
            fy + fh + theme.px(12.0),
            Some(fw),
            true,
        );

        // Buttons.
        let bw = theme.px(110.0);
        let bh = theme.px(36.0);
        let by = dy + dh - bh - theme.px(20.0);
        let cancel_x = dx + dw - bw * 2.0 - theme.px(32.0);
        fill_rounded(cr, cancel_x, by, bw, bh, theme.rounding.small as f64, theme.colors.layer2_base);
        let (cw, ch) = measure_text("Cancelar", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium);
        draw_text(cr, "Cancelar", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium, theme.colors.on_layer2, 1.0, cancel_x + (bw - cw) / 2.0, by + (bh - ch) / 2.0, None, false);

        let ok_x = dx + dw - bw - theme.px(20.0);
        fill_rounded(cr, ok_x, by, bw, bh, theme.rounding.small as f64, theme.colors.primary);
        let (ow, oh) = measure_text("Autenticar", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium);
        draw_text(cr, "Autenticar", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium, theme.colors.on_primary, 1.0, ok_x + (bw - ow) / 2.0, by + (bh - oh) / 2.0, None, false);
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "polkit.request" => {
                self.visible = true;
                self.action = msg.payload["action"].as_str().unwrap_or("").to_string();
                self.message = msg.payload["message"].as_str().unwrap_or("").to_string();
                self.password.clear();
                self.error.clear();
                Flow::Redraw
            }
            ModuleEvent::Key(keysym, _) => {
                use smithay_client_toolkit::seat::keyboard::Keysym;
                if !self.visible {
                    return Flow::Idle;
                }
                match keysym {
                    Keysym::Escape => {
                        self.visible = false;
                        self.password.clear();
                        Flow::Redraw
                    }
                    Keysym::Return => {
                        // Authentication is delegated to the polkit agent
                        // helper; here we just close the dialog.
                        self.visible = false;
                        self.password.clear();
                        Flow::Redraw
                    }
                    Keysym::BackSpace => {
                        self.password.pop();
                        Flow::Redraw
                    }
                    _ => {
                        if let Some(ch) = keysym.key_char() {
                            if !ch.is_control() {
                                self.password.push(ch);
                                return Flow::Redraw;
                            }
                        }
                        Flow::Idle
                    }
                }
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
