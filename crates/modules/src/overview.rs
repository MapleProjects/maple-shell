//! Overview module: full-screen workspace/window overview with a search bar.
//!
//! Shows the real windows from `hyprland.clients` grouped by workspace, and a
//! search field that filters them by title/class. Typing also searches the
//! clipboard history and emoji names.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-overview",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .topics(&["overview.", "hyprland.", "clipboard.", "theme."])
}

#[derive(Debug, Clone, Default)]
struct Window {
    title: String,
    class: String,
    workspace: i64,
    address: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
struct Workspace {
    id: i64,
    name: String,
}

pub struct Overview {
    config: maple_config::OverviewConfig,
    visible: bool,
    workspaces: Vec<Workspace>,
    windows: Vec<Window>,
    query: String,
    /// Clipboard entries for the search results.
    clipboard: Vec<(String, String)>,
    /// Selected result index.
    selected: usize,
}

impl Overview {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.overview)
            .unwrap_or_default();
        Overview {
            config,
            visible: false,
            workspaces: Vec::new(),
            windows: Vec::new(),
            query: String::new(),
            clipboard: Vec::new(),
            selected: 0,
        }
    }

    /// Windows matching the current query (all when empty).
    fn filtered(&self) -> Vec<&Window> {
        if self.query.is_empty() {
            return self.windows.iter().collect();
        }
        let q = self.query.to_lowercase();
        self.windows
            .iter()
            .filter(|w| {
                w.title.to_lowercase().contains(&q) || w.class.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Clipboard entries matching the query.
    fn clipboard_matches(&self) -> Vec<&(String, String)> {
        if self.query.is_empty() {
            return Vec::new();
        }
        let q = self.query.to_lowercase();
        self.clipboard
            .iter()
            .filter(|(_, text)| text.to_lowercase().contains(&q))
            .take(4)
            .collect()
    }

    fn focus_window(&self, w: &Window) {
        let _ = std::process::Command::new("hyprctl")
            .args(["dispatch", &format!("hl.dsp.focus({{window=\"address:{}\"}})", w.address)])
            .output();
    }
}

impl Module for Overview {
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

        // Search bar.
        let sb_w = theme.px(560.0);
        let sb_h = theme.px(52.0);
        let sb_x = (w - sb_w) / 2.0;
        let sb_y = theme.px(48.0);
        fill_rounded(cr, sb_x, sb_y, sb_w, sb_h, theme.rounding.large as f64, theme.colors.layer1_base);
        stroke_rounded(cr, sb_x, sb_y, sb_w, sb_h, theme.rounding.large as f64, 1.0, theme.colors.layer0_border);
        draw_icon(cr, theme, "search", theme.px(20.0), theme.colors.on_layer1, 0.7, sb_x + theme.px(26.0), sb_y + sb_h / 2.0);
        let placeholder = if self.query.is_empty() { "Buscar ventanas, portapapeles…" } else { &self.query };
        draw_text(
            cr,
            placeholder,
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            if self.query.is_empty() { 0.5 } else { 1.0 },
            sb_x + theme.px(46.0),
            sb_y + theme.px(14.0),
            Some(sb_w - theme.px(70.0)),
            true,
        );

        // Window grid.
        let cols = self.config.columns.max(1) as usize;
        let margin = theme.px(48.0);
        let gap = theme.px(16.0);
        let grid_top = sb_y + sb_h + theme.px(28.0);
        let card_w = (w - margin * 2.0 - gap * (cols as f64 - 1.0)) / cols as f64;
        let card_h = card_w * 0.5625;
        let radius = theme.rounding.large as f64;

        let filtered = self.filtered();
        for (i, win) in filtered.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x = margin + col as f64 * (card_w + gap);
            let y = grid_top + row as f64 * (card_h + gap);
            if y + card_h > h - theme.px(40.0) {
                break;
            }
            let selected = i == self.selected;
            fill_rounded(cr, x, y, card_w, card_h, radius, theme.colors.layer2);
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
            // App icon.
            draw_icon(cr, theme, "window", theme.px(22.0), theme.colors.on_layer2, 0.6, x + theme.px(24.0), y + theme.px(24.0));
            // Title.
            draw_text(
                cr,
                &win.title,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer2,
                1.0,
                x + theme.px(12.0),
                y + card_h - theme.px(38.0),
                Some(card_w - theme.px(24.0)),
                true,
            );
            // Class + workspace.
            let meta = format!("{} · ws {}", win.class, win.workspace);
            draw_text(
                cr,
                &meta,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer2,
                0.6,
                x + theme.px(12.0),
                y + card_h - theme.px(20.0),
                Some(card_w - theme.px(24.0)),
                true,
            );
        }

        // Clipboard results under the search bar.
        let matches = self.clipboard_matches();
        if !matches.is_empty() {
            let mut cy = grid_top;
            for (_, text) in matches {
                fill_rounded(cr, margin, cy, w - margin * 2.0, theme.px(34.0), theme.rounding.small as f64, theme.colors.layer2);
                draw_icon(cr, theme, "content_paste", theme.px(16.0), theme.colors.on_layer2, 0.7, margin + theme.px(20.0), cy + theme.px(17.0));
                draw_text(
                    cr,
                    text,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Normal,
                    theme.colors.on_layer2,
                    0.9,
                    margin + theme.px(38.0),
                    cy + theme.px(8.0),
                    Some(w - margin * 2.0 - theme.px(60.0)),
                    true,
                );
                cy += theme.px(40.0);
            }
        }

        // Hint.
        draw_text(
            cr,
            "Esc para cerrar · Enter para enfocar",
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer0,
            0.6,
            margin,
            h - theme.px(28.0),
            Some(w - margin * 2.0),
            true,
        );
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "overview.toggle" => {
                self.visible = !self.visible;
                if self.visible {
                    self.query.clear();
                    self.selected = 0;
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "hyprland.workspaces" => {
                if let Some(arr) = msg.payload.as_array() {
                    self.workspaces = arr
                        .iter()
                        .map(|v| Workspace {
                            id: v["id"].as_i64().unwrap_or(0),
                            name: v["name"].as_str().unwrap_or("").to_string(),
                        })
                        .collect();
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "hyprland.clients" => {
                if let Some(arr) = msg.payload.as_array() {
                    self.windows = arr
                        .iter()
                        .map(|c| Window {
                            title: c["title"].as_str().unwrap_or("").to_string(),
                            class: c["class"].as_str().unwrap_or("").to_string(),
                            workspace: c["workspace"].as_i64().unwrap_or(0),
                            address: c["address"].as_str().unwrap_or("").to_string(),
                        })
                        .collect();
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "clipboard.state" => {
                if let Some(arr) = msg.payload["items"].as_array() {
                    self.clipboard = arr
                        .iter()
                        .map(|i| {
                            (
                                i["id"].as_str().unwrap_or("").to_string(),
                                i["text"].as_str().unwrap_or("").to_string(),
                            )
                        })
                        .collect();
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                use smithay_client_toolkit::seat::keyboard::Keysym;
                if !self.visible {
                    return Flow::Idle;
                }
                match keysym {
                    Keysym::Escape => {
                        self.visible = false;
                        Flow::Redraw
                    }
                    Keysym::Return => {
                        let filtered = self.filtered();
                        if let Some(win) = filtered.get(self.selected).cloned() {
                            let win = win.clone();
                            self.focus_window(&win);
                            self.visible = false;
                        }
                        Flow::Redraw
                    }
                    Keysym::BackSpace => {
                        self.query.pop();
                        self.selected = 0;
                        Flow::Redraw
                    }
                    _ => {
                        if let Some(ch) = keysym.key_char() {
                            if !ch.is_control() {
                                self.query.push(ch);
                                self.selected = 0;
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

/// Keep measure_text imported for future layout work.
#[allow(dead_code)]
fn _keep(theme: &Theme) {
    let _ = measure_text("x", &theme.fonts.family.main, 10.0, pango::Weight::Normal);
}
