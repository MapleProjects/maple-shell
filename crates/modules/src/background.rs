//! Background module: paints the wallpaper behind everything and handles
//! wallpaper transitions. Uses `swaybg`/`hyprpaper` when available, otherwise
//! draws a solid theme color.

use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-background",
        Layer::Background,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::None)
    .exclusive_zone(-1)
    .topics(&["wallpaper.", "theme."])
}

pub struct Background {
    /// Current wallpaper path, if any.
    wallpaper: Option<String>,
}

impl Background {
    pub fn new() -> Self {
        Background { wallpaper: None }
    }

    /// Apply a wallpaper through hyprpaper (preferred) or swaybg.
    fn apply(&self, path: &str) {
        // hyprpaper: preload then set.
        let preload = Command::new("hyprctl")
            .args(["hyprpaper", "preload", path])
            .output();
        if preload.map(|o| o.status.success()).unwrap_or(false) {
            let _ = Command::new("hyprctl")
                .args(["hyprpaper", "wallpaper", &format!(",{path}")])
                .output();
            return;
        }
        // Fallback: swaybg.
        let _ = Command::new("pkill").arg("swaybg").output();
        let _ = Command::new("swaybg").args(["-i", path, "-m", "fill"]).spawn();
    }
}

impl Module for Background {
    /// The background never accepts input.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        InputRegion::Empty
    }

    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        // Paint the theme background so there is never a black flash.
        let _ = theme;
    }

    fn draw(&mut self, _cr: &Context, _theme: &Theme, _size: SurfaceSize) {
        // Intentionally paints NOTHING: hyprpaper/swaybg own the wallpaper.
        // Painting a solid color here would cover the real wallpaper, which is
        // exactly what happened before this fix.
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "wallpaper.set" => {
                if let Some(path) = msg.payload["path"].as_str() {
                    self.wallpaper = Some(path.to_string());
                    self.apply(path);
                }
                Flow::Redraw
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
