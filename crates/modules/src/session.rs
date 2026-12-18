//! Session menu module (power button): lock, logout, suspend, reboot, shutdown.

use maple_core::render::{draw_icon, draw_text, fill_rounded, stroke_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-session",
        Layer::Overlay,
        Anchor::BOTTOM | Anchor::LEFT,
    )
    .size(Some(260), Some(340))
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .topics(&["session."])
}

#[derive(Debug, Clone, Copy)]
enum Action {
    Lock,
    Logout,
    Suspend,
    Reboot,
    Shutdown,
}

impl Action {
    const ALL: [Action; 5] = [
        Action::Lock,
        Action::Logout,
        Action::Suspend,
        Action::Reboot,
        Action::Shutdown,
    ];
    fn label(self) -> &'static str {
        match self {
            Action::Lock => "Bloquear",
            Action::Logout => "Cerrar sesión",
            Action::Suspend => "Suspender",
            Action::Reboot => "Reiniciar",
            Action::Shutdown => "Apagar",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Action::Lock => "lock",
            Action::Logout => "logout",
            Action::Suspend => "bedtime",
            Action::Reboot => "restart_alt",
            Action::Shutdown => "power_settings_new",
        }
    }
    fn run(self) {
        match self {
            Action::Lock => {
                let _ = Command::new("hyprlock").spawn();
            }
            Action::Logout => {
                let _ = Command::new("hyprctl").args(["dispatch", "exit"]).output();
            }
            Action::Suspend => {
                let _ = Command::new("systemctl").args(["suspend"]).output();
            }
            Action::Reboot => {
                let _ = Command::new("systemctl").args(["reboot"]).output();
            }
            Action::Shutdown => {
                let _ = Command::new("systemctl").args(["poweroff"]).output();
            }
        }
    }
}

pub struct SessionMenu {
    hovered: Option<usize>,
    theme: Theme,
}

impl SessionMenu {
    pub fn new() -> Self {
        SessionMenu { hovered: None, theme: Theme::default() }
    }
}

impl Module for SessionMenu {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = theme.clone();
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let w = size.width as f64;
        let h = size.height as f64;
        let radius = theme.rounding.large as f64;
        fill_rounded(cr, 0.0, 0.0, w, h, radius, theme.colors.layer1);
        stroke_rounded(cr, 0.0, 0.0, w, h, radius, 1.0, theme.colors.layer0_border);

        let row_h = theme.px(56.0);
        let mut y = 12.0;
        for (i, action) in Action::ALL.iter().enumerate() {
            let hovered = self.hovered == Some(i);
            let bg = if hovered { theme.colors.layer2_hover } else { theme.colors.layer1 };
            fill_rounded(cr, 8.0, y, w - 16.0, row_h - 6.0, theme.rounding.small as f64, bg);
            let fg = if matches!(action, Action::Shutdown) {
                theme.colors.error
            } else {
                theme.colors.on_layer1
            };
            draw_icon(cr, theme, action.icon(), 22.0, fg, 1.0, 34.0, y + 25.0);
            draw_text(
                cr,
                action.label(),
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Medium,
                fg,
                1.0,
                58.0,
                y + 14.0,
                Some(w - 80.0),
                true,
            );
            y += row_h;
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::PointerMove(_x, y) => {
                let row_h = self.theme.px(56.0);
                let top = self.theme.px(12.0);
                let idx = if y >= top { Some(((y - top) / row_h) as usize) } else { None };
                if idx != self.hovered {
                    self.hovered = idx;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerPress(1, _x, y) => {
                let row_h = self.theme.px(56.0);
                let top = self.theme.px(12.0);
                if y >= top {
                    let idx = ((y - top) / row_h) as usize;
                    if let Some(action) = Action::ALL.get(idx) {
                        action.run();
                        return Flow::Exit;
                    }
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                if keysym == smithay_client_toolkit::seat::keyboard::Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
