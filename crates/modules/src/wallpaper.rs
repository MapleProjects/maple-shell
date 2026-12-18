//! Wallpaper selector module: grid of wallpapers painted with the shared
//! theme tokens.

use maple_core::render::{draw_text, fill_rounded, stroke_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::path::PathBuf;

pub struct Wallpaper {
    #[allow(dead_code)]
    config: maple_config::WallpaperConfig,
    wallpapers: Vec<PathBuf>,
    selected: usize,
}

impl Wallpaper {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.wallpaper)
            .unwrap_or_default();
        let wallpapers = scan_wallpapers(config.directory.as_deref());
        Wallpaper { config, wallpapers, selected: 0 }
    }
}

fn scan_wallpapers(dir: Option<&str>) -> Vec<PathBuf> {
    let dir = dir
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures/Wallpapers"))
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if matches!(ext.to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp") {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}


/// Static surface description for this module.
pub fn spec() -> maple_core::Spec {
    let (w, h) = (None, None);
    let mut s = maple_core::Spec::new("maple-wallpaper", Layer::Overlay, Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT)
        .size(w, h)
        .keyboard(KeyboardInteractivity::OnDemand)
        .exclusive_zone(-1);
    if let Some(d) = None {
        s = s.tick(d);
    }
    s
}

impl Module for Wallpaper {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let w = size.width as f64;
        let h = size.height as f64;
        fill_rounded(cr, 0.0, 0.0, w, h, 0.0, theme.colors.scrim);

        let cols = 4usize;
        let margin = 48.0;
        let gap = 16.0;
        let card_w = (w - margin * 2.0 - gap * (cols as f64 - 1.0)) / cols as f64;
        let card_h = card_w * 0.5625;
        let radius = theme.rounding.normal as f64;

        for (i, path) in self.wallpapers.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x = margin + col as f64 * (card_w + gap);
            let y = margin + row as f64 * (card_h + gap);
            if y + card_h > h {
                break;
            }
            let selected = i == self.selected;
            let bg = if selected {
                theme.colors.primary_container
            } else {
                theme.colors.layer2
            };
            fill_rounded(cr, x, y, card_w, card_h, radius, bg);
            stroke_rounded(
                cr,
                x,
                y,
                card_w,
                card_h,
                radius,
                if selected { 2.0 } else { 1.0 },
                if selected { theme.colors.primary } else { theme.colors.layer0_border },
            );
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            draw_text(
                cr,
                &name,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                if selected { theme.colors.on_primary_container } else { theme.colors.on_layer2 },
                1.0,
                x + 10.0,
                y + card_h - 24.0,
                Some(card_w - 20.0),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::PointerPress(1, x, y) => {
                let cols = 4usize;
                let margin = 48.0;
                let gap = 16.0;
                let _ = (x, y);
                let _ = (cols, margin, gap);
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
