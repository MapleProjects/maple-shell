//! Right-side dock: a floating vertical strip of status icons, vertically
//! centred on the right edge, that opens the sidebar.
//!
//! It sits on the overlay layer with no exclusive zone, so it floats over
//! windows instead of reserving space: a maximised window still gets the whole
//! screen and the dock simply draws on top of it.
//!
//! The icons are informative and user-configurable (`modules.sidedock.items`).
//! By default the dock shows Wi-Fi, Ethernet when a cable is plugged in,
//! Bluetooth and the notification count.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

/// Design width of the dock strip.
const DOCK_WIDTH: f64 = 40.0;
/// Design height of one icon button.
const BUTTON: f64 = 36.0;
/// Gap between buttons.
const GAP: f64 = 4.0;
/// Padding inside the strip.
const PAD: f64 = 4.0;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-sidedock",
        // Overlay: floats above normal windows, like a HUD.
        Layer::Overlay,
        Anchor::RIGHT,
    )
    // Height is computed from the number of items; 0 lets the compositor
    // decide, and `surface_size` overrides it once the theme is known.
    .size(Some(DOCK_WIDTH as u32), None)
    .keyboard(KeyboardInteractivity::None)
    // No exclusive zone: the dock must NOT push windows away.
    .exclusive_zone(-1)
    // One dock per screen: the right edge of every monitor gets its own strip.
    .multi_output(true)
    .tick(std::time::Duration::from_secs(2))
    .topics(&["network.", "bluetooth.", "notifications.", "audio.", "theme.", "sidedock.", "hyprland.fullscreen"])
}

/// One icon in the dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Wifi,
    Ethernet,
    Bluetooth,
    Notifications,
    /// Volume: shows the current level and opens the sidebar's slider.
    Volume,
    Settings,
    Power,
}

impl Item {
    fn from_str(s: &str) -> Option<Item> {
        match s {
            "wifi" => Some(Item::Wifi),
            "ethernet" => Some(Item::Ethernet),
            "bluetooth" => Some(Item::Bluetooth),
            "notifications" => Some(Item::Notifications),
            "volume" => Some(Item::Volume),
            "settings" => Some(Item::Settings),
            "power" => Some(Item::Power),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn as_str(&self) -> &'static str {
        match self {
            Item::Wifi => "wifi",
            Item::Ethernet => "ethernet",
            Item::Bluetooth => "bluetooth",
            Item::Notifications => "notifications",
            Item::Volume => "volume",
            Item::Settings => "settings",
            Item::Power => "power",
        }
    }
}

/// Default dock contents: the things that used to clutter the left bar.
///
/// The notification bell is deliberately absent: the user does not want it in
/// the dock. It is still accepted in the config for backwards compatibility,
/// but `visible_items` filters it out.
fn default_items() -> Vec<Item> {
    vec![
        Item::Wifi,
        Item::Ethernet,
        Item::Bluetooth,
        Item::Volume,
        Item::Settings,
        Item::Power,
    ]
}

#[derive(Debug, Clone, Default)]
struct State {
    wifi_enabled: bool,
    wifi_ssid: Option<String>,
    wifi_icon: String,
    ethernet: bool,
    bluetooth_enabled: bool,
    bluetooth_icon: String,
    unread: u32,
    volume: f64,
    muted: bool,
    /// A fullscreen game owns the screen: the dock hides itself.
    fullscreen: bool,
    /// Outputs that currently show a fullscreen window. The dock hides only on
    /// those screens, so a game on the TV leaves the laptop panel usable.
    fullscreen_monitors: Vec<String>,
}

pub struct SideDock {
    items: Vec<Item>,
    /// Background opacity 0..=1 (1 = opaque). Configurable.
    opacity: f32,
    /// Optional background colour override (`#RRGGBB`); None = theme layer1.
    background: Option<maple_theme::Rgba>,
    state: State,
    theme: Theme,
    hovered: Option<usize>,
    /// Rects of the drawn buttons, for hit-testing.
    hits: Vec<(f64, f64, f64, f64, Item)>,
}

impl SideDock {
    pub fn new() -> Self {
        let items = maple_config::Config::load()
            .ok()
            .and_then(|c| {
                let raw = c.modules.sidedock.items.clone();
                if raw.is_empty() {
                    None
                } else {
                    Some(raw.iter().filter_map(|s| Item::from_str(s)).collect::<Vec<_>>())
                }
            })
            .filter(|v: &Vec<Item>| !v.is_empty())
            .unwrap_or_else(default_items);
        let (opacity, background) = maple_config::Config::load()
            .map(|c| {
                (
                    c.modules.sidedock.opacity.clamp(0.0, 1.0),
                    c.modules.sidedock
                        .background
                        .as_deref()
                        .and_then(maple_theme::Rgba::from_hex),
                )
            })
            .unwrap_or((0.85, None));
        SideDock {
            items,
            opacity,
            background,
            state: State::default(),
            theme: Theme::default(),
            hovered: None,
            hits: Vec::new(),
        }
    }

    /// Total height of the strip for the current item count.
    fn strip_height(&self, theme: &Theme) -> f64 {
        let n = self.items.len().max(1) as f64;
        theme.px(PAD * 2.0 + n * BUTTON + (n - 1.0) * GAP)
    }

    /// True when the dock must stay invisible on this output.
    fn hidden_on(&self, output: &str) -> bool {
        if output.is_empty() {
            return self.state.fullscreen;
        }
        self.state.fullscreen_monitors.iter().any(|m| m == output)
    }

    /// Icon and tint for one item, from the live state.
    fn icon_for(&self, item: &Item, theme: &Theme) -> (&'static str, maple_theme::Rgba, bool) {
        match item {
            Item::Wifi => {
                let icon = if !self.state.wifi_enabled {
                    "wifi_off"
                } else if self.state.wifi_ssid.is_some() {
                    "wifi"
                } else {
                    "wifi_find"
                };
                let on = self.state.wifi_enabled;
                (icon, if on { theme.colors.primary } else { theme.colors.on_layer1 }, on)
            }
            Item::Ethernet => {
                // Only meaningful when a cable is plugged in; the caller hides
                // it otherwise.
                ("settings_ethernet", theme.colors.primary, true)
            }
            Item::Bluetooth => {
                let icon = if !self.state.bluetooth_enabled {
                    "bluetooth_disabled"
                } else {
                    "bluetooth"
                };
                let on = self.state.bluetooth_enabled;
                (icon, if on { theme.colors.primary } else { theme.colors.on_layer1 }, on)
            }
            Item::Notifications => {
                let icon = if self.state.unread > 0 {
                    "notifications_active"
                } else {
                    "notifications"
                };
                (icon, theme.colors.on_layer1, self.state.unread > 0)
            }
            Item::Volume => {
                let icon = if self.state.muted || self.state.volume <= 0.01 {
                    "volume_off"
                } else if self.state.volume < 0.4 {
                    "volume_down"
                } else {
                    "volume_up"
                };
                (icon, theme.colors.on_layer1, false)
            }
            Item::Settings => ("settings", theme.colors.on_layer1, false),
            Item::Power => ("power_settings_new", theme.colors.on_layer1, false),
        }
    }

    /// Items actually drawn: Ethernet only when a cable is present, and the
    /// notification bell is never drawn (the user does not want it in the
    /// dock; notifications still reach the sidebar through the other icons).
    fn visible_items(&self) -> Vec<Item> {
        self.items
            .iter()
            .filter(|i| **i != Item::Ethernet || self.state.ethernet)
            .filter(|i| **i != Item::Notifications)
            .cloned()
            .collect()
    }

    /// Re-read the dock's own settings from disk.
    fn reload_config(&mut self) {
        let Ok(cfg) = maple_config::Config::load() else { return };
        let sd = &cfg.modules.sidedock;
        let items: Vec<Item> = sd
            .items
            .iter()
            .filter_map(|s| Item::from_str(s))
            .collect();
        if !items.is_empty() {
            self.items = items;
        }
        self.opacity = sd.opacity.clamp(0.0, 1.0);
        self.background = sd.background.as_deref().and_then(maple_theme::Rgba::from_hex);
    }

    fn toggle_sidebar() {
        let exe = std::env::current_exe().unwrap_or_else(|_| "maple-shell".into());
        let _ = Command::new(exe)
            .arg("toggle-sidebar")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    fn toggle_settings() {
        let exe = std::env::current_exe().unwrap_or_else(|_| "maple-shell".into());
        let _ = Command::new(exe)
            .arg("toggle-settings")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    fn open_session() {
        let exe = std::env::current_exe().unwrap_or_else(|_| "maple-shell".into());
        let _ = Command::new(exe)
            .arg("toggle-session")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

impl Module for SideDock {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = theme.clone();
    }

    fn surface_size(&self, theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        let w = theme.px(DOCK_WIDTH).round().max(1.0) as u32;
        let h = self.strip_height(theme).round().max(1.0) as u32;
        // -1 keeps the exclusive zone off: the dock floats over windows.
        Some((Some(w), Some(h), -1))
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let theme = &theme.for_component("sidedock");
        // Do NOT clear the hit rects before the hidden check: `draw()` runs once
        // per output and the rects are shared, so clearing them from the hidden
        // screen wiped the ones the visible screen had just recorded.
        if self.hidden_on(size.output_name()) {
            return;
        }
        self.hits.clear();
        let w = size.width as f64;
        let h = size.height as f64;

        // The strip is flush with the right screen edge and only rounds its
        // LEFT corners, so it reads as growing out of the bezel instead of
        // being a floating card stuck to it.
        let radius = theme.rounding.large as f64;
        let base = self.background.unwrap_or(theme.colors.layer2);
        let bg = base.transparentize(1.0 - self.opacity);
        // Path: flush right edge, rounded only on the left. `arc_negative`
        // sweeps 90 degrees counter-clockwise; plain `arc` from -PI/2 to PI
        // swept 270 degrees and carved a huge circle out of the strip.
        cr.new_sub_path();
        cr.move_to(w, 0.0);
        cr.line_to(radius, 0.0);
        cr.arc_negative(radius, radius, radius, -std::f64::consts::FRAC_PI_2, -std::f64::consts::PI);
        cr.line_to(0.0, h - radius);
        cr.arc_negative(radius, h - radius, radius, std::f64::consts::PI, std::f64::consts::FRAC_PI_2);
        cr.line_to(w, h);
        cr.close_path();
        cr.set_source_rgba(bg.r as f64, bg.g as f64, bg.b as f64, bg.a as f64);
        cr.fill().ok();

        let items = self.visible_items();
        let mut y = theme.px(PAD);
        for (idx, item) in items.iter().enumerate() {
            let bx = theme.px(PAD);
            let bw = w - theme.px(PAD * 2.0);
            let bh = theme.px(BUTTON);
            let hovered = self.hovered == Some(idx);
            if hovered {
                fill_rounded(
                    cr,
                    bx,
                    y,
                    bw,
                    bh,
                    theme.rounding.normal as f64,
                    theme.colors.layer2_hover,
                );
            }
            let (icon, color, active) = self.icon_for(item, theme);
            let cx = bx + bw / 2.0;
            let cy = y + bh / 2.0;
            draw_icon(cr, theme, icon, theme.px(20.0), color, 1.0, cx, cy);

            // Unread badge on the notification icon.
            if *item == Item::Notifications && self.state.unread > 0 {
                let label = if self.state.unread > 9 {
                    "9+".to_string()
                } else {
                    self.state.unread.to_string()
                };
                let (tw, _) = measure_text(
                    &label,
                    &theme.fonts.family.numbers,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Bold,
                );
                let badge_w = (tw + theme.px(8.0)).max(theme.px(16.0));
                let badge_h = theme.px(16.0);
                let bxx = cx + theme.px(4.0);
                let byy = cy - theme.px(12.0);
                fill_rounded(
                    cr,
                    bxx,
                    byy,
                    badge_w,
                    badge_h,
                    badge_h / 2.0,
                    theme.colors.error,
                );
                draw_text(
                    cr,
                    &label,
                    &theme.fonts.family.numbers,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Bold,
                    theme.colors.on_error,
                    1.0,
                    bxx + theme.px(4.0),
                    byy + theme.px(1.0),
                    None,
                    false,
                );
            }
            let _ = active;

            self.hits.push((bx, y, bw, bh, item.clone()));
            y += bh + theme.px(GAP);
        }
    }

    fn input_region(&self, _theme: &Theme, size: SurfaceSize) -> InputRegion {
        if self.hidden_on(size.output_name()) {
            InputRegion::Empty
        } else {
            InputRegion::Full
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::PointerMove(x, y) => {
                let hit = self
                    .hits
                    .iter()
                    .position(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh);
                if hit != self.hovered {
                    self.hovered = hit;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(1, x, y) => {
                let item = self
                    .hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .map(|(_, _, _, _, item)| item.clone());
                match item {
                    // Every status icon opens the sidebar: that is where the
                    // Wi-Fi, Bluetooth and notification detail lives.
                    Some(Item::Wifi) | Some(Item::Ethernet) | Some(Item::Bluetooth)
                    | Some(Item::Notifications) | Some(Item::Volume) => {
                        Self::toggle_sidebar();
                        Flow::Redraw
                    }
                    Some(Item::Settings) => {
                        Self::toggle_settings();
                        Flow::Redraw
                    }
                    Some(Item::Power) => {
                        Self::open_session();
                        Flow::Redraw
                    }
                    None => Flow::Idle,
                }
            }
            ModuleEvent::Bus(msg) => match msg.topic.as_str() {
                "network.state" => {
                    self.state.wifi_enabled = msg.payload["wifi_enabled"].as_bool().unwrap_or(false);
                    self.state.wifi_ssid = msg.payload["ssid"].as_str().map(|s| s.to_string());
                    self.state.wifi_icon = msg.payload["icon"].as_str().unwrap_or("wifi").to_string();
                    self.state.ethernet = msg.payload["ethernet"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "bluetooth.state" => {
                    self.state.bluetooth_enabled =
                        msg.payload["enabled"].as_bool().unwrap_or(false);
                    self.state.bluetooth_icon = msg
                        .payload["icon"]
                        .as_str()
                        .unwrap_or("bluetooth_disabled")
                        .to_string();
                    Flow::Redraw
                }
                "hyprland.fullscreen" => {
                    let active = msg.payload["active"].as_bool().unwrap_or(false);
                    let monitors: Vec<String> = msg.payload["monitors"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.state.fullscreen = active;
                    self.state.fullscreen_monitors = monitors;
                    Flow::Redraw
                }
                "audio.state" => {
                    self.state.volume = msg.payload["volume"].as_f64().unwrap_or(0.0);
                    self.state.muted = msg.payload["muted"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "notifications.state" => {
                    self.state.unread = msg.payload["unread"].as_u64().unwrap_or(0) as u32;
                    Flow::Redraw
                }
                _ => Flow::Idle,
            },
            // The dock's item list, opacity and colour live in the config, so
            // a change made in Ajustes has to be re-read here: the module only
            // loaded them once at startup.
            ModuleEvent::ThemeChanged(_) => {
                self.reload_config();
                Flow::Redraw
            }
            ModuleEvent::Configure(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
