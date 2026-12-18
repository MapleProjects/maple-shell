//! Notifications module: popup stack with persistent history, click-to-dismiss,
//! auto-timeout and Do-Not-Disturb.
//!
//! The D-Bus daemon lives in `maple-providers` and publishes
//! `notifications.push`; this module renders the popups and keeps a history on
//! disk (`$XDG_STATE_HOME/maple-shell/notifications.json`) so the sidebar can
//! list past notifications.

use maple_core::render::{draw_icon, draw_text, fill_rounded, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use serde::{Deserialize, Serialize};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Notification {
    id: u32,
    app: String,
    summary: String,
    body: String,
    urgency: u8,
    /// Unix seconds when it arrived.
    timestamp: u64,
    /// Whether the user already dismissed it.
    #[serde(default)]
    dismissed: bool,
}

/// A visible popup: the notification plus when it appeared.
#[derive(Debug, Clone)]
struct Popup {
    n: Notification,
    shown_at: Instant,
}

pub struct Notifications {
    config: maple_config::NotificationsConfig,
    /// Currently visible popups (newest first).
    popups: Vec<Popup>,
    /// Full history, persisted to disk.
    history: Vec<Notification>,
    /// Clickable rects recorded during draw: (x, y, w, h, index into popups).
    hits: Vec<(f64, f64, f64, f64, usize)>,
}

impl Notifications {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.notifications)
            .unwrap_or_default();
        let history = load_history();
        Notifications { config, popups: Vec::new(), history, hits: Vec::new() }
    }

    fn persist(&self) {
        let path = history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.history) {
            let _ = std::fs::write(path, text);
        }
    }

    fn dismiss(&mut self, popup_index: usize) {
        if let Some(p) = self.popups.get(popup_index).cloned() {
            if let Some(h) = self.history.iter_mut().find(|h| h.id == p.n.id) {
                h.dismissed = true;
            }
            self.popups.remove(popup_index);
            self.persist();
        }
    }
}

fn history_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("maple-shell/notifications.json")
}

fn load_history() -> Vec<Notification> {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Static surface description for this module.
pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new("maple-notifications", Layer::Overlay, Anchor::TOP | Anchor::RIGHT)
        .size(Some(410), Some(400))
        .keyboard(KeyboardInteractivity::None)
        .exclusive_zone(-1)
        .tick(Duration::from_millis(500))
        .topics(&["notifications.", "theme."])
}

impl Module for Notifications {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    /// Empty notification stack must not steal clicks from the windows below.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.popups.is_empty() {
            InputRegion::Empty
        } else {
            InputRegion::Full
        }
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        self.hits.clear();
        let w = size.width as f64;
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let card_w = w - margin * 2.0;
        let card_h = theme.px(84.0);
        let gap = theme.px(8.0);
        let radius = theme.rounding.normal as f64;

        let max = self.config.max_visible as usize;
        for (i, popup) in self.popups.iter().take(max).enumerate() {
            let n = &popup.n;
            let y = margin + i as f64 * (card_h + gap);

            // Card background (layer 2) with border.
            fill_rounded(cr, margin, y, card_w, card_h, radius, theme.colors.layer2);
            stroke_rounded(cr, margin, y, card_w, card_h, radius, 1.0, theme.colors.layer0_border);

            // Accent bar colored by urgency.
            let accent = match n.urgency {
                2 => theme.colors.error,
                0 => theme.colors.outline,
                _ => theme.colors.primary,
            };
            fill_rounded(cr, margin + theme.px(8.0), y + theme.px(12.0), theme.px(4.0), card_h - theme.px(24.0), theme.px(2.0), accent);

            // App name (small, top).
            if !n.app.is_empty() {
                draw_text(
                    cr,
                    &n.app,
                    &theme.fonts.family.main,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Medium,
                    theme.colors.on_layer2,
                    0.6,
                    margin + theme.px(22.0),
                    y + theme.px(8.0),
                    Some(card_w - theme.px(60.0)),
                    true,
                );
            }

            // Summary.
            draw_text(
                cr,
                &n.summary,
                &theme.fonts.family.title,
                theme.fonts.size.normal as f64,
                pango::Weight::Bold,
                theme.colors.on_layer2,
                1.0,
                margin + theme.px(22.0),
                y + theme.px(24.0),
                Some(card_w - theme.px(60.0)),
                true,
            );

            // Body.
            draw_text(
                cr,
                &n.body,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer2,
                0.8,
                margin + theme.px(22.0),
                y + theme.px(48.0),
                Some(card_w - theme.px(60.0)),
                true,
            );

            // Close button.
            let close = theme.px(22.0);
            let cx = margin + card_w - close - theme.px(8.0);
            let cy = y + theme.px(8.0);
            fill_rounded(cr, cx, cy, close, close, close / 2.0, theme.colors.layer1);
            draw_icon(cr, theme, "close", theme.px(14.0), theme.colors.on_layer1, 0.8, cx + close / 2.0, cy + close / 2.0);

            self.hits.push((margin, y, card_w, card_h, i));
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "notifications.push" => {
                let n = Notification {
                    id: msg.payload["id"].as_u64().unwrap_or(0) as u32,
                    app: msg.payload["app"].as_str().unwrap_or("").to_string(),
                    summary: msg.payload["summary"].as_str().unwrap_or("").to_string(),
                    body: msg.payload["body"].as_str().unwrap_or("").to_string(),
                    urgency: msg.payload["urgency"].as_u64().unwrap_or(1) as u8,
                    timestamp: now_secs(),
                    dismissed: false,
                };
                // Always record in history, even in DND mode.
                self.history.insert(0, n.clone());
                self.history.truncate(100);
                self.persist();

                if !self.config.do_not_disturb {
                    self.popups.insert(0, Popup { n, shown_at: Instant::now() });
                    let max = self.config.max_visible as usize;
                    self.popups.truncate(max);
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "notifications.clear" => {
                self.popups.clear();
                for h in self.history.iter_mut() {
                    h.dismissed = true;
                }
                self.persist();
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "notifications.closed" => {
                let id = msg.payload["id"].as_u64().unwrap_or(0) as u32;
                self.popups.retain(|p| p.n.id != id);
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                // Auto-dismiss after the configured timeout.
                let timeout = Duration::from_millis(self.config.timeout_ms as u64);
                let before = self.popups.len();
                let mut dismissed_any = false;
                self.popups.retain(|p| {
                    let keep = p.shown_at.elapsed() < timeout;
                    if !keep {
                        dismissed_any = true;
                    }
                    keep
                });
                if dismissed_any {
                    for h in self.history.iter_mut() {
                        if !h.dismissed && self.popups.iter().all(|p| p.n.id != h.id) {
                            h.dismissed = true;
                        }
                    }
                    self.persist();
                }
                if self.popups.len() != before {
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerPress(1, x, y) => {
                if let Some((_, _, _, _, idx)) = self
                    .hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .copied()
                {
                    self.dismiss(idx);
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
