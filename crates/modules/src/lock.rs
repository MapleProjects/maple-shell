//! Lock module: full-screen lock surface painted with the shared theme tokens.

use maple_core::render::{draw_text, fill_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub struct Lock {
    #[allow(dead_code)]
    config: maple_config::LockConfig,
    password: String,
    clock: String,
    /// Shown under the password field after a failed attempt.
    error: String,
}

impl Lock {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.lock)
            .unwrap_or_default();
        Lock { config, password: String::new(), clock: String::new(), error: String::new() }
    }
}


/// Static surface description for this module.
pub fn spec() -> maple_core::Spec {
    let (w, h) = (None, None);
    let mut s = maple_core::Spec::new("maple-lock", Layer::Overlay, Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT)
        .size(w, h)
        .keyboard(KeyboardInteractivity::Exclusive)
        .exclusive_zone(-1);
    if let Some(d) = None {
        s = s.tick(d);
    }
    s
}

impl Module for Lock {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {
        self.clock = current_clock();
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let w = size.width as f64;
        let h = size.height as f64;

        // Opaque backdrop: a lock screen must hide the desktop completely.
        // `scrim` is only ~50% opaque by design (it is meant for popups), so
        // using it here left the wallpaper fully readable behind the lock.
        fill_rounded(cr, 0.0, 0.0, w, h, 0.0, theme.palette.background);

        // Clock centered.
        let (cw, ch) = maple_core::render::measure_text(
            &self.clock,
            &theme.fonts.family.title,
            theme.fonts.size.hugeass as f64,
            pango::Weight::Bold,
        );
        draw_text(
            cr,
            &self.clock,
            &theme.fonts.family.title,
            theme.fonts.size.hugeass as f64,
            pango::Weight::Bold,
            theme.colors.on_surface,
            1.0,
            (w - cw) / 2.0,
            h * 0.3 - ch / 2.0,
            None,
            false,
        );

        // Password field.
        let field_w = 320.0;
        let field_h = 48.0;
        let fx = (w - field_w) / 2.0;
        let fy = h * 0.55;
        fill_rounded(cr, fx, fy, field_w, field_h, theme.rounding.normal as f64, theme.surface_for("lock", 2));
        let masked: String = "•".repeat(self.password.chars().count());
        draw_text(
            cr,
            &masked,
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Normal,
            theme.colors.on_layer2,
            1.0,
            fx + 16.0,
            fy + 12.0,
            Some(field_w - 32.0),
            true,
        );
        if !self.error.is_empty() {
            draw_text(
                cr,
                &self.error,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.error,
                1.0,
                fx,
                fy + field_h + 10.0,
                Some(field_w),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Tick => {
                self.clock = current_clock();
                Flow::Redraw
            }
            ModuleEvent::Key(keysym, _) => {
                use smithay_client_toolkit::seat::keyboard::Keysym;
                match keysym {
                    Keysym::BackSpace => {
                        self.password.pop();
                        Flow::Redraw
                    }
                    Keysym::Return => {
                        // Authenticate against PAM (`login` service).
                        let user = crate::pam::current_user();
                        if crate::pam::authenticate(&user, &self.password) {
                            self.error.clear();
                            self.password.clear();
                            // Unlock: exit the lock module.
                            return Flow::Exit;
                        }
                        self.error = "Contraseña incorrecta".into();
                        self.password.clear();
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

fn current_clock() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    format!("{h:02}:{m:02}")
}
