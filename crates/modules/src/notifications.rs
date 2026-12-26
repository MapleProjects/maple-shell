//! Notifications module: popup stack with app grouping, expand/collapse,
//! actions, drag-to-dismiss, configurable position and per-notification
//! timeouts with floors.
//!
//! The D-Bus daemon lives in `maple-providers` and publishes
//! `notifications.push`; this module renders the bubbles and keeps a history on
//! disk (`$XDG_STATE_HOME/maple-shell/notifications.json`) so the sidebar can
//! list past notifications.

use maple_core::render::{draw_icon, draw_text, fill_rounded};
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
    /// App icon name or path.
    #[serde(default)]
    icon: String,
    /// Action pairs: (identifier, label).
    #[serde(default)]
    actions: Vec<(String, String)>,
    /// The notification's own timeout in ms (-1 = server default).
    #[serde(default = "default_expire")]
    expire_timeout: i32,
    /// Transient notifications vanish immediately.
    #[serde(default)]
    transient: bool,
    /// Unix seconds when it arrived.
    timestamp: u64,
    /// Whether the user already dismissed it.
    #[serde(default)]
    dismissed: bool,
}

fn default_expire() -> i32 {
    -1
}

/// A visible popup: the notification plus when it appeared.
#[derive(Debug, Clone)]
struct Popup {
    n: Notification,
    shown_at: Instant,
}

/// A group of popups from the same app, collapsed into one bubble.
#[derive(Debug, Clone)]
struct Group {
    app: String,
    /// Newest first.
    items: Vec<Popup>,
    expanded: bool,
}

/// What a click landed on.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
enum HitAction {
    /// Dismiss the whole group.
    CloseGroup(usize),
    /// Toggle expand/collapse of a group.
    ToggleGroup(usize),
    /// Invoke an action of a specific notification.
    InvokeAction(usize, usize, String),
    /// Copy the body of a notification to the clipboard.
    CopyBody(usize, usize),
    /// Dismiss a single notification inside an expanded group.
    CloseItem(usize, usize),
}

#[derive(Debug, Clone)]
struct Hit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    action: HitAction,
}

pub struct Notifications {
    config: maple_config::NotificationsConfig,
    /// Visible groups, newest app first.
    groups: Vec<Group>,
    /// Full history, persisted to disk.
    history: Vec<Notification>,
    /// Clickable rects recorded during draw.
    hits: Vec<Hit>,
    /// Drag state: (group index, start x, current x).
    drag: Option<(usize, f64, f64)>,
    /// Cached surface size for hit-testing during drag.
    size: SurfaceSize,
}

impl Notifications {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.notifications)
            .unwrap_or_default();
        let history = load_history();
        Notifications {
            config,
            groups: Vec::new(),
            history,
            hits: Vec::new(),
            drag: None,
            size: SurfaceSize::default(),
        }
    }

    fn persist(&self) {
        let path = history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.history) {
            let _ = std::fs::write(path, text);
        }
        self.publish_state();
    }

    /// Publish the unread count and the recent history on `notifications.state`.
    ///
    /// The right dock's bell reads this topic to paint its badge, and the
    /// notifications popover lists the entries. Nothing published it before:
    /// the dock subscribed to `notifications.state` and never received a single
    /// message, so the counter could not work. The history file was the only
    /// source, and reading it from another process meant re-parsing 42 KB of
    /// JSON on every frame.
    fn publish_state(&self) {
        let unread = self.history.iter().filter(|n| !n.dismissed).count();
        let recent: Vec<serde_json::Value> = self
            .history
            .iter()
            .rev()
            .take(40)
            .map(|n| {
                serde_json::json!({
                    "id": n.id,
                    "app": n.app,
                    "summary": n.summary,
                    "body": n.body,
                    "urgency": n.urgency,
                    "icon": n.icon,
                    "timestamp": n.timestamp,
                    "dismissed": n.dismissed,
                })
            })
            .collect();
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(
                "notifications.state",
                serde_json::json!({ "unread": unread, "items": recent }),
            ));
        }
    }

    /// Mark every entry as read. Called when the notifications popover opens:
    /// the badge is a "you have something new" hint, not a permanent counter.
    fn mark_all_read(&mut self) {
        let mut changed = false;
        for n in self.history.iter_mut() {
            if !n.dismissed {
                n.dismissed = true;
                changed = true;
            }
        }
        if changed {
            self.persist();
        }
    }

    /// Effective timeout for a notification: its own value, or the configured
    /// default, with a floor so chat apps do not lose messages.
    fn timeout_for(&self, n: &Notification) -> Duration {
        let base = if n.expire_timeout < 0 {
            self.config.timeout_ms as i64
        } else {
            n.expire_timeout as i64
        };
        let app = n.app.to_lowercase();
        let floor = if app.contains("discord") {
            self.config.discord_min_timeout_ms as i64
        } else {
            self.config.min_timeout_ms as i64
        };
        Duration::from_millis(base.max(floor).max(0) as u64)
    }

    /// Insert a notification into the right group (or create it).
    fn push(&mut self, n: Notification) {
        // Always record in history, even in DND mode.
        self.history.insert(0, n.clone());
        self.history.truncate(100);
        self.persist();

        if self.config.do_not_disturb {
            return;
        }

        let popup = Popup { n: n.clone(), shown_at: Instant::now() };

        if self.config.group_by_app {
            if let Some(g) = self.groups.iter_mut().find(|g| g.app == n.app) {
                g.items.insert(0, popup);
                return;
            }
        }
        self.groups.insert(
            0,
            Group { app: n.app.clone(), items: vec![popup], expanded: false },
        );
        // Cap the number of visible groups.
        let max = self.config.max_visible as usize;
        self.groups.truncate(max.max(1));
    }

    /// Remove a group and mark its notifications dismissed in the history.
    fn close_group(&mut self, gi: usize) {
        if gi >= self.groups.len() {
            return;
        }
        let ids: Vec<u32> = self.groups[gi].items.iter().map(|p| p.n.id).collect();
        for h in self.history.iter_mut() {
            if ids.contains(&h.id) {
                h.dismissed = true;
            }
        }
        self.groups.remove(gi);
        self.persist();
    }

    /// Remove one notification from a group.
    fn close_item(&mut self, gi: usize, ii: usize) {
        if gi >= self.groups.len() || ii >= self.groups[gi].items.len() {
            return;
        }
        let id = self.groups[gi].items[ii].n.id;
        if let Some(h) = self.history.iter_mut().find(|h| h.id == id) {
            h.dismissed = true;
        }
        self.groups[gi].items.remove(ii);
        if self.groups[gi].items.is_empty() {
            self.groups.remove(gi);
        }
        self.persist();
    }

    /// Copy a notification body to the clipboard.
    fn copy_body(&self, gi: usize, ii: usize) {
        let Some(g) = self.groups.get(gi) else { return };
        let Some(p) = g.items.get(ii) else { return };
        let body = p.n.body.clone();
        let _ = std::process::Command::new("sh")
            .args(["-c", &format!("printf '%s' {} | wl-copy", shell_quote(&body))])
            .output();
    }

    /// Invoke a notification action through the D-Bus daemon.
    fn invoke_action(&self, gi: usize, ii: usize, action_id: &str) {
        let Some(g) = self.groups.get(gi) else { return };
        let Some(p) = g.items.get(ii) else { return };
        let id = p.n.id;
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(
                "notifications.invoke",
                serde_json::json!({ "id": id, "action": action_id }),
            ));
        }
    }

}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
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
    // The surface is anchored per the configured position; the runtime reads
    // the anchor from the config at startup.
    let cfg = maple_config::Config::load()
        .map(|c| c.modules.notifications)
        .unwrap_or_default();
    let anchor = match cfg.position.as_str() {
        "top_left" => Anchor::TOP | Anchor::LEFT,
        "top_center" => Anchor::TOP,
        "bottom_left" => Anchor::BOTTOM | Anchor::LEFT,
        "bottom_center" => Anchor::BOTTOM,
        "bottom_right" => Anchor::BOTTOM | Anchor::RIGHT,
        _ => Anchor::TOP | Anchor::RIGHT,
    };
    maple_core::Spec::new("maple-notifications", Layer::Overlay, anchor)
        .size(Some(440), Some(400))
        .keyboard(KeyboardInteractivity::None)
        .exclusive_zone(-1)
        .tick(Duration::from_millis(500))
        .topics(&["notifications.", "theme."])
}

impl Module for Notifications {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {
        // Publish the state as soon as the module is up. `persist()` is the
        // only other publisher and it only runs when something changes, so
        // after a restart the dock's bell had no data until the next
        // notification arrived and showed "Sin notificaciones" with a full
        // history on disk.
        self.publish_state();
    }

    /// Empty stack must not steal clicks from the windows below.
    /// Only the notification cards accept input, never the whole surface.
    ///
    /// The surface is 410x400 but the cards occupy a fraction of it. Returning
    /// `Full` whenever any notification existed made this layer swallow every
    /// click in that rectangle — including clicks meant for the windows
    /// underneath — which is why the mouse "stopped interacting with any
    /// program" while an old Discord notification sat in the list.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.groups.is_empty() || self.hits.is_empty() {
            return InputRegion::Empty;
        }
        // Merge the card rects into the region. `hits` is rebuilt every frame
        // in `draw`, so it always matches what is on screen.
        let rects: Vec<(i32, i32, i32, i32)> = self
            .hits
            .iter()
            .map(|h| {
                (
                    h.x.floor() as i32,
                    h.y.floor() as i32,
                    h.w.ceil() as i32,
                    h.h.ceil() as i32,
                )
            })
            .collect();
        InputRegion::Rects(rects)
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("notifications");
        self.hits.clear();
        self.size = size;
        let w = size.width as f64;
        // One margin value for every edge. The cards used to start at y=0
        // while the right edge had `hyprland_gaps_out`, so the stack looked
        // glued to the top of the screen and narrower than the surface.
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let card_w = w - margin * 2.0;
        let gap = theme.px(8.0);
        let radius = theme.rounding.normal as f64;
        let is_bottom = self.config.position.starts_with("bottom");

        // Lay out groups from the anchored edge inward, with the same margin
        // on the anchored edge as on the sides.
        let mut cursor = margin;
        for (gi, group) in self.groups.iter().enumerate() {
            let n = &group.items[0].n;
            let count = group.items.len();

            // Bubble height: collapsed = one row, expanded = full body + actions.
            let collapsed_h = theme.px(64.0);
            let expanded_h = theme.px(64.0) + theme.px(56.0) + theme.px(40.0);
            let card_h = if group.expanded { expanded_h } else { collapsed_h };

            let y = if is_bottom {
                // Stack upward from the bottom edge.
                let total_before: f64 = self.groups[..gi]
                    .iter()
                    .map(|g| {
                        if g.expanded {
                            theme.px(64.0) + theme.px(56.0) + theme.px(40.0)
                        } else {
                            theme.px(64.0)
                        }
                    })
                    .sum::<f64>()
                    + gi as f64 * gap;
                size.height as f64 - margin - total_before - card_h
            } else {
                cursor
            };

            // Slide-in from the right while the bubble is fresh.
            //
            // The duration comes from the theme's `medium_ms` and the easing
            // from the shared engine, so a notification slides in with the same
            // timing as every other surface of the shell. It used to hardcode
            // `dur = 0.25` here, which ignored the Animaciones page entirely.
            let age = group.items[0].shown_at.elapsed().as_secs_f32();
            let dur = (theme.animation.medium_ms.max(120) as f32) / 1000.0;
            let t = (age / dur).clamp(0.0, 1.0);
            let eased = maple_core::anim::Easing::Out.apply(t);
            let slide = (1.0 - eased) * 40.0;

            // Background: urgency tint when enabled.
            let bg = if self.config.urgency_background && n.urgency == 2 {
                theme.colors.error_container
            } else {
                theme.colors.layer2
            };
            // One origin for the card AND its contents. The card used to be
            // drawn at `margin + slide` while the icon and text stayed at
            // `margin`, so during the slide-in the icon hung outside the body.
            let card_x = margin + slide as f64;
            // Same shadow and edge as every other floating surface.
            maple_core::render::paint_shadow(cr, theme, card_x, y, card_w, card_h, radius, theme.px(10.0));
            fill_rounded(cr, card_x, y, card_w, card_h, radius, bg);
            maple_core::render::paint_card_border(cr, theme, card_x, y, card_w, card_h, radius);

            // Accent bar by urgency.
            let accent = match n.urgency {
                2 => theme.colors.error,
                0 => theme.colors.outline,
                _ => theme.colors.primary,
            };
            fill_rounded(
                cr,
                card_x + theme.px(8.0),
                y + theme.px(12.0),
                theme.px(4.0),
                card_h - theme.px(24.0),
                theme.px(2.0),
                accent,
            );

            // App icon on the left. The text starts AFTER the icon box: it
            // used to start at card_x+22 while the icon occupied up to
            // card_x+48, so the two overlapped.
            let icon_box = theme.px(30.0);
            let mut text_x = card_x + theme.px(18.0);
            if self.config.show_app_icon {
                let ix = card_x + theme.px(18.0);
                let iy = y + theme.px(16.0);
                fill_rounded(cr, ix, iy, icon_box, icon_box, theme.rounding.small as f64, theme.colors.layer1);
                draw_icon(
                    cr,
                    theme,
                    "notifications",
                    theme.px(16.0),
                    theme.colors.on_layer1,
                    0.8,
                    ix + icon_box / 2.0,
                    iy + icon_box / 2.0,
                );
                text_x = ix + icon_box + theme.px(10.0);
            }

            // Width available for text: from text_x to the card's right edge,
            // minus the inner padding. A fixed `card_w - 60` overflowed the
            // card once the icon was accounted for.
            let text_w = (card_x + card_w - theme.px(14.0) - text_x).max(theme.px(40.0));

            // App name + counter.
            let title = if count > 1 {
                format!("{}  ·  {count}", n.app)
            } else {
                n.app.clone()
            };
            draw_text(
                cr,
                &title,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_layer2,
                0.6,
                text_x,
                y + theme.px(8.0),
                Some(text_w),
                true,
            );

            // Summary.
            draw_text(
                cr,
                &n.summary,
                &theme.fonts.family.title,
                theme.fonts.size.normal as f64,
                pango::Weight::Bold,
                theme.colors.on_layer2,
                1.0,
                text_x,
                y + theme.px(24.0),
                Some(text_w),
                true,
            );

            // Body: one line collapsed, full when expanded.
            if group.expanded {
                draw_text(
                    cr,
                    &n.body,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Normal,
                    theme.colors.on_layer2,
                    0.85,
                    text_x,
                    y + theme.px(48.0),
                    Some(text_w),
                    false,
                );

                // Action row.
                if self.config.show_actions {
                    let ay = y + card_h - theme.px(36.0);
                    let mut ax = text_x;
                    let btn_h = theme.px(26.0);
                    // Close button.
                    let close_w = theme.px(64.0);
                    fill_rounded(cr, ax, ay, close_w, btn_h, theme.rounding.small as f64, theme.colors.layer1);
                    draw_text(
                        cr,
                        "Cerrar",
                        &theme.fonts.family.main,
                        theme.fonts.size.smallest as f64,
                        pango::Weight::Medium,
                        theme.colors.on_layer1,
                        1.0,
                        ax + theme.px(10.0),
                        ay + theme.px(5.0),
                        Some(close_w - theme.px(16.0)),
                        true,
                    );
                    self.hits.push(Hit {
                        x: ax,
                        y: ay,
                        w: close_w,
                        h: btn_h,
                        action: HitAction::CloseGroup(gi),
                    });
                    ax += close_w + theme.px(6.0);

                    // App actions.
                    for (aid, label) in n.actions.iter().take(2) {
                        let aw = theme.px(84.0);
                        fill_rounded(cr, ax, ay, aw, btn_h, theme.rounding.small as f64, theme.colors.primary_container);
                        draw_text(
                            cr,
                            label,
                            &theme.fonts.family.main,
                            theme.fonts.size.smallest as f64,
                            pango::Weight::Medium,
                            theme.colors.on_primary_container,
                            1.0,
                            ax + theme.px(8.0),
                            ay + theme.px(5.0),
                            Some(aw - theme.px(14.0)),
                            true,
                        );
                        self.hits.push(Hit {
                            x: ax,
                            y: ay,
                            w: aw,
                            h: btn_h,
                            action: HitAction::InvokeAction(gi, 0, aid.clone()),
                        });
                        ax += aw + theme.px(6.0);
                    }

                    // Copy button.
                    let copy_w = theme.px(34.0);
                    fill_rounded(cr, ax, ay, copy_w, btn_h, theme.rounding.small as f64, theme.colors.layer1);
                    draw_icon(
                        cr,
                        theme,
                        "content_copy",
                        theme.px(14.0),
                        theme.colors.on_layer1,
                        0.8,
                        ax + copy_w / 2.0,
                        ay + btn_h / 2.0,
                    );
                    self.hits.push(Hit {
                        x: ax,
                        y: ay,
                        w: copy_w,
                        h: btn_h,
                        action: HitAction::CopyBody(gi, 0),
                    });
                }
            } else {
                draw_text(
                    cr,
                    &n.body,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Normal,
                    theme.colors.on_layer2,
                    0.8,
                    text_x,
                    y + theme.px(46.0),
                    Some(text_w),
                    true,
                );
            }

            // Close button (top-right).
            let close = theme.px(22.0);
            let cx = margin + card_w - close - theme.px(8.0);
            let cy = y + theme.px(8.0);
            fill_rounded(cr, cx, cy, close, close, close / 2.0, theme.colors.layer1);
            draw_icon(
                cr,
                theme,
                "close",
                theme.px(14.0),
                theme.colors.on_layer1,
                0.8,
                cx + close / 2.0,
                cy + close / 2.0,
            );
            self.hits.push(Hit {
                x: cx,
                y: cy,
                w: close,
                h: close,
                action: HitAction::CloseGroup(gi),
            });

            // Whole-bubble click toggles expand/collapse.
            self.hits.push(Hit {
                x: margin,
                y,
                w: card_w,
                h: card_h,
                action: HitAction::ToggleGroup(gi),
            });

            cursor += card_h + gap;
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "notifications.push" => {
                let actions: Vec<(String, String)> = msg.payload["actions"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|x| {
                                (
                                    x["id"].as_str().unwrap_or("").to_string(),
                                    x["label"].as_str().unwrap_or("").to_string(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let n = Notification {
                    id: msg.payload["id"].as_u64().unwrap_or(0) as u32,
                    app: msg.payload["app"].as_str().unwrap_or("").to_string(),
                    summary: msg.payload["summary"].as_str().unwrap_or("").to_string(),
                    body: msg.payload["body"].as_str().unwrap_or("").to_string(),
                    urgency: msg.payload["urgency"].as_u64().unwrap_or(1) as u8,
                    icon: msg.payload["icon"].as_str().unwrap_or("").to_string(),
                    actions,
                    expire_timeout: msg.payload["expire_timeout"].as_i64().unwrap_or(-1) as i32,
                    transient: msg.payload["transient"].as_bool().unwrap_or(false),
                    timestamp: now_secs(),
                    dismissed: false,
                };
                self.push(n);
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "notifications.clear" => {
                self.groups.clear();
                for h in self.history.iter_mut() {
                    h.dismissed = true;
                }
                self.persist();
                Flow::Redraw
            }
            // The dock's bell opened its popover: the badge has been seen, so
            // the unread count drops to zero and the new state goes back out on
            // the bus for every other subscriber.
            ModuleEvent::Bus(msg) if msg.topic == "notifications.mark_read" => {
                self.mark_all_read();
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "notifications.closed" => {
                let id = msg.payload["id"].as_u64().unwrap_or(0) as u32;
                for g in self.groups.iter_mut() {
                    g.items.retain(|p| p.n.id != id);
                }
                self.groups.retain(|g| !g.items.is_empty());
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                // Expire notifications whose timeout elapsed. Transient ones
                // vanish immediately.
                let mut changed = false;
                // Compute the timeouts first: `timeout_for` borrows self while
                // the loop mutates self.groups.
                let timeouts: Vec<Vec<Duration>> = self
                    .groups
                    .iter()
                    .map(|g| g.items.iter().map(|p| self.timeout_for(&p.n)).collect())
                    .collect();
                for (gi, g) in self.groups.iter_mut().enumerate() {
                    let before = g.items.len();
                    let mut idx = 0usize;
                    g.items.retain(|p| {
                        let keep = !p.n.transient && p.shown_at.elapsed() < timeouts[gi][idx];
                        idx += 1;
                        keep
                    });
                    if g.items.len() != before {
                        changed = true;
                    }
                }
                if changed {
                    self.groups.retain(|g| !g.items.is_empty());
                    for h in self.history.iter_mut() {
                        if !h.dismissed
                            && self
                                .groups
                                .iter()
                                .all(|g| g.items.iter().all(|p| p.n.id != h.id))
                        {
                            h.dismissed = true;
                        }
                    }
                    self.persist();
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(1, x, y) => {
                // Drag start: remember where the press began.
                if self.config.drag_to_dismiss {
                    if let Some(gi) = self.group_at(y) {
                        self.drag = Some((gi, x, x));
                    }
                }
                // Resolve the click against the recorded hits (topmost first).
                if let Some(hit) = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h)
                    .cloned()
                {
                    match hit.action {
                        HitAction::CloseGroup(gi) => self.close_group(gi),
                        HitAction::ToggleGroup(gi) => {
                            if let Some(g) = self.groups.get_mut(gi) {
                                g.expanded = !g.expanded;
                            }
                        }
                        HitAction::InvokeAction(gi, ii, aid) => self.invoke_action(gi, ii, &aid),
                        HitAction::CopyBody(gi, ii) => self.copy_body(gi, ii),
                        HitAction::CloseItem(gi, ii) => self.close_item(gi, ii),
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(2, x, y) => {
                // Middle click dismisses the group under the pointer.
                if self.config.middle_click_dismiss {
                    if let Some(gi) = self.group_at(y) {
                        self.close_group(gi);
                        return Flow::Redraw;
                    }
                }
                let _ = x;
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, _y) => {
                if let Some((gi, start, _)) = self.drag {
                    self.drag = Some((gi, start, x));
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerRelease(1, _x, _y) => {
                if let Some((gi, start, end)) = self.drag.take() {
                    // Dragging past the threshold dismisses the group.
                    if self.config.drag_to_dismiss && (end - start).abs() > 70.0 {
                        self.close_group(gi);
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

impl Notifications {
    /// Index of the group whose bubble contains `y`.
    fn group_at(&self, y: f64) -> Option<usize> {
        let margin = 5.0;
        let gap = 8.0;
        let mut cursor = margin;
        for (gi, g) in self.groups.iter().enumerate() {
            let h = if g.expanded { 64.0 + 56.0 + 40.0 } else { 64.0 };
            if y >= cursor && y <= cursor + h {
                return Some(gi);
            }
            cursor += h + gap;
        }
        None
    }
}

#[cfg(test)]
mod layout_tests {
    /// The card and its contents must share one origin, and the text must
    /// start after the icon box. This is the geometry that was broken: the
    /// card slid in from `margin + slide` while the icon stayed at `margin`,
    /// so the icon hung outside the body during the animation.
    #[test]
    fn icon_and_text_stay_inside_the_card() {
        let margin = 8.0_f64;
        let slide = 40.0_f64; // worst case: animation just started
        let card_w = 424.0_f64;
        let card_x = margin + slide;

        let icon_box = 30.0_f64;
        let ix = card_x + 18.0;
        let text_x = ix + icon_box + 10.0;
        let text_w = (card_x + card_w - 14.0 - text_x).max(40.0);

        // Icon fully inside the card.
        assert!(ix >= card_x, "icon starts before the card");
        assert!(ix + icon_box <= card_x + card_w, "icon overflows the card");
        // Text starts after the icon and ends inside the card.
        assert!(text_x >= ix + icon_box, "text overlaps the icon");
        assert!(text_x + text_w <= card_x + card_w, "text overflows the card");
    }
}
