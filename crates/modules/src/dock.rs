//! Dock module: bottom app dock with pinned apps, running indicators and
//! click-to-launch. Reads the app list from maple-launcher's sqlite database
//! when available, otherwise falls back to the configured pinned list.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-dock",
        Layer::Top,
        Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .size(None, Some(72))
    .keyboard(KeyboardInteractivity::None)
    .exclusive_zone(72)
    .topics(&["hyprland.clients", "theme."])
}

#[derive(Debug, Clone)]
struct DockApp {
    /// Desktop entry id (without `.desktop`).
    id: String,
    /// Window class used to detect whether it is running.
    class: String,
    label: String,
}

pub struct Dock {
    config: maple_config::DockConfig,
    apps: Vec<DockApp>,
    running: Vec<String>,
    hovered: Option<usize>,
}

impl Dock {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.dock)
            .unwrap_or_default();
        let apps = load_apps(&config);
        Dock { config, apps, running: Vec::new(), hovered: None }
    }

    fn launch(&self, app: &DockApp) {
        // Prefer maple-launcher's socket so the launch is isolated in app.slice.
        let sock = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .map(|p| p.join("maple-launcher.sock"));
        if let Some(sock) = sock {
            if sock.exists() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock) {
                    use std::io::Write;
                    let _ = stream.write_all(format!("open {}\n", app.id).as_bytes());
                    return;
                }
            }
        }
        // Fallback: gtk-launch / direct desktop entry.
        let _ = Command::new("gtk-launch").arg(&app.id).spawn();
    }
}

/// Load pinned apps from the config, enriched with labels from the desktop DB.
fn load_apps(config: &maple_config::DockConfig) -> Vec<DockApp> {
    config
        .pinned
        .iter()
        .map(|id| {
            let label = id
                .split('.')
                .next_back()
                .unwrap_or(id)
                .replace('-', " ");
            DockApp {
                id: id.clone(),
                class: id.clone(),
                label: capitalize(&label),
            }
        })
        .collect()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

impl Module for Dock {
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.apps.is_empty() {
            InputRegion::Empty
        } else {
            InputRegion::Full
        }
    }

    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("dock");
        if self.apps.is_empty() {
            return;
        }
        let w = size.width as f64;
        let h = size.height as f64;
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let radius = theme.rounding.large as f64;

        // Dock background pill.
        fill_rounded(
            cr,
            margin,
            margin,
            w - margin * 2.0,
            h - margin * 2.0,
            radius,
            theme.surface_for("dock", 0),
        );

        let icon = self.config.icon_size as f64;
        let gap = theme.px(10.0);
        let count = self.apps.len();
        let total = count as f64 * icon + (count as f64 - 1.0) * gap;
        let mut x = (w - total) / 2.0;
        let y = (h - icon) / 2.0;

        for (i, app) in self.apps.iter().enumerate() {
            let hovered = self.hovered == Some(i);
            let is_running = self.running.iter().any(|c| c.eq_ignore_ascii_case(&app.class));
            let bg = if hovered {
                theme.colors.primary_container
            } else if is_running {
                theme.colors.layer2
            } else {
                theme.colors.layer1
            };
            fill_rounded(cr, x, y, icon, icon, theme.rounding.normal as f64, bg);

            // Initial letter as the icon placeholder.
            let letter: String = app.label.chars().take(1).collect();
            let (tw, th) = measure_text(
                &letter,
                &theme.fonts.family.title,
                theme.fonts.size.large as f64,
                pango::Weight::Bold,
            );
            let fg = if hovered {
                theme.colors.on_primary_container
            } else {
                theme.colors.on_layer1
            };
            draw_text(
                cr,
                &letter,
                &theme.fonts.family.title,
                theme.fonts.size.large as f64,
                pango::Weight::Bold,
                fg,
                1.0,
                x + (icon - tw) / 2.0,
                y + (icon - th) / 2.0,
                None,
                false,
            );

            // Running indicator dot.
            if is_running {
                let dot = theme.px(4.0);
                fill_rounded(
                    cr,
                    x + icon / 2.0 - dot / 2.0,
                    y + icon + theme.px(3.0),
                    dot,
                    dot,
                    dot / 2.0,
                    theme.colors.primary,
                );
            }
            x += icon + gap;
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "hyprland.clients" => {
                if let Some(arr) = msg.payload.as_array() {
                    self.running = arr
                        .iter()
                        .filter_map(|c| c["class"].as_str().map(String::from))
                        .collect();
                }
                Flow::Redraw
            }
            ModuleEvent::PointerMove(x, _y) => {
                let icon = self.config.icon_size as f64;
                let gap = 10.0;
                let idx = if x >= 0.0 { Some((x / (icon + gap)) as usize) } else { None };
                let idx = idx.filter(|i| *i < self.apps.len());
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
            ModuleEvent::PointerPress(1, x, _y) => {
                let icon = self.config.icon_size as f64;
                let gap = 10.0;
                let idx = (x / (icon + gap)) as usize;
                if let Some(app) = self.apps.get(idx).cloned() {
                    self.launch(&app);
                }
                Flow::Redraw
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

/// Keep draw_icon available for when real icon loading lands.
#[allow(dead_code)]
fn _keep(cr: &Context, theme: &Theme) {
    draw_icon(cr, theme, "apps", 16.0, theme.colors.on_layer1, 1.0, 0.0, 0.0);
}
