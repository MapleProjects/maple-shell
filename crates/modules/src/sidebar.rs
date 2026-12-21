//! Right sidebar module: quick toggles (Wi-Fi, Bluetooth, night light, DND),
//! volume/brightness sliders and a notifications list. Painted with the shared
//! theme tokens, matching end4-pC's sidebar layout.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-sidebar",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::RIGHT,
    )
    // The surface is exactly the panel strip. Making it full-screen to catch
    // "click outside" was a mistake: the surface swallowed every click on the
    // desktop and could not be dismissed. Closing on outside click is handled
    // by the compositor (focus loss), not by a giant input surface.
    .size(Some(460), None)
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    // Leave room for the right-side dock so the dock stays clickable.
    .margin(0, DOCK_RESERVE, 0, 0)
    // 16 ms tick: the slide-in animation is driven by the shared engine, so
    // the module has to be woken at frame rate while it runs. The tick handler
    // returns Flow::Idle once the animation settles, so an idle sidebar costs
    // nothing.
    .tick(std::time::Duration::from_millis(16))
    .topics(&["audio.", "network.", "bluetooth.", "battery.", "notifications.", "sidebar.", "theme.", "hyprland.fullscreen"])
}

/// Horizontal space reserved for the right-side dock, so the sidebar never
/// covers it.
const DOCK_RESERVE: i32 = 44;

/// Design width of the sidebar at scale 1.0.
const SIDEBAR_WIDTH: f64 = 460.0;

#[derive(Debug, Clone)]
struct Hit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    action: Action,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
enum Action {
    ToggleWifi,
    ToggleBluetooth,
    ToggleDnd,
    ToggleNightLight,
    SliderVolume,
    SliderBrightness,
    OpenWifiMenu,
    /// Connect (or pair) the Bluetooth device with this MAC.
    ConnectBluetooth(String),
    /// Turn the Wi-Fi radio on or off from the expanded panel's switch.
    SetWifiEnabled(bool),
    /// Connect to this Wi-Fi network.
    ConnectWifi(String),
    /// Turn the Bluetooth radio on or off from the expanded panel's switch.
    SetBluetoothEnabled(bool),
    /// Open the settings panel.
    OpenSettings,
    Close,
}

/// A Wi-Fi network as published by the provider.
#[derive(Debug, Clone, Default)]
struct WifiNet {
    ssid: String,
    strength: u8,
    active: bool,
}

/// A Bluetooth device as published by the provider.
#[derive(Debug, Clone, Default)]
struct BtDevice {
    mac: String,
    name: String,
    paired: bool,
    connected: bool,
}

/// Base index for Bluetooth row hover tracking (above the quick toggles).
const BT_HIT_BASE: usize = 500;

/// Base index for Wi-Fi row hover tracking.
const WIFI_HIT_BASE: usize = 700;

/// Sentinel hover index for the header's settings button.
const SETTINGS_HIT: usize = 900;

/// The expandable detail panels under the quick toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickPanel {
    Wifi,
    Bluetooth,
}

#[derive(Debug, Clone, Default)]
struct SidebarState {
    volume: f64,
    muted: bool,
    mic_muted: bool,
    wifi_enabled: bool,
    wifi_ssid: Option<String>,
    wifi_icon: String,
    bluetooth_enabled: bool,
    bluetooth_available: bool,
    bluetooth_icon: String,
    /// Devices BlueZ knows about, connected first.
    bluetooth_devices: Vec<BtDevice>,
    /// Wi-Fi networks from the last scan, strongest first.
    wifi_networks: Vec<WifiNet>,
    battery_percent: Option<u8>,
    battery_charging: bool,
    dnd: bool,
    night_light: bool,
    brightness: f64,
}

pub struct Sidebar {
    state: SidebarState,
    hits: Vec<Hit>,
    dragging: Option<Action>,
    theme: Theme,
    /// Notification history read from the notifications module's state file.
    notifications: Vec<NotifEntry>,
    /// MACs of the Bluetooth rows drawn this frame, in draw order.
    bt_hits: Vec<String>,
    /// SSIDs of the Wi-Fi rows drawn this frame, in draw order.
    wifi_hits: Vec<String>,
    /// Which detail list is expanded under the quick toggles. Android's
    /// quick-settings behaviour: tapping a tile opens its panel instead of
    /// dumping every network and device into the sidebar at once.
    expanded: Option<QuickPanel>,
    /// Index of the quick toggle under the pointer.
    hovered: Option<usize>,
    /// Rects of the quick toggles recorded during draw.
    toggle_rects: Vec<(f64, f64, f64, f64)>,
    /// Slide-in progress 0..1, driven by the shared animation engine.
    anim: maple_core::anim::Anim,
    /// Frame-rate independent clock for the animation above.
    clock: maple_core::anim::Clock,
}

/// A notification as stored by the notifications module.
#[derive(Debug, Clone, serde::Deserialize)]
struct NotifEntry {
    #[serde(default)]
    app: String,
    summary: String,
    body: String,
    #[serde(default)]
    /// Kept for deserialisation of the history file; the sidebar shows every
    /// entry, so it is not read here.
    #[allow(dead_code)]
    dismissed: bool,
}

fn notifications_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("maple-shell/notifications.json")
}

fn load_notifications() -> Vec<NotifEntry> {
    std::fs::read_to_string(notifications_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

impl Sidebar {
    pub fn new() -> Self {
        Sidebar {
            state: SidebarState {
                volume: 0.0,
                wifi_icon: "wifi_find".into(),
                bluetooth_icon: "bluetooth_disabled".into(),
                brightness: 0.8,
                ..Default::default()
            },
            hits: Vec::new(),
            dragging: None,
            theme: Theme::default(),
            notifications: load_notifications(),
            hovered: None,
            toggle_rects: Vec::new(),
            anim: maple_core::anim::Anim::new(1.0),
            clock: maple_core::anim::Clock::new(),
            bt_hits: Vec::new(),
            wifi_hits: Vec::new(),
            expanded: None,
        }
    }

    fn set_brightness(&self, value: f64) {
        let pct = (value.clamp(0.0, 1.0) * 100.0).round() as u32;
        let _ = Command::new("brightnessctl")
            .args(["set", &format!("{pct}%")])
            .output();
    }

    fn set_volume(&self, value: f64) {
        let _ = Command::new("wpctl")
            .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{:.2}", value.clamp(0.0, 1.5))])
            .output();
    }
}

impl Module for Sidebar {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = theme.clone();
    }

    /// The sidebar's width follows its own scale, so the surface grows and
    /// shrinks with the slider instead of keeping a fixed 460px box and only
    /// scaling the content inside it.
    fn surface_size(&self, theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        let w = theme.px_for("sidebar", SIDEBAR_WIDTH).round().max(1.0) as u32;
        Some((Some(w), None, -1))
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("sidebar");
        self.hits.clear();
        // Slide-in from the right edge while the animation runs.
        let anim = self.anim.value_f64();
        if anim < 0.999 {
            let offset = (1.0 - anim) * size.width as f64;
            cr.translate(offset, 0.0);
        }
        self.toggle_rects.clear();
        let w = size.width as f64;
        let h = size.height as f64;
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let radius = (theme.rounding.screen_rounding as f64 - margin + 5.0).max(0.0);

        // Panel background. `layer0` carries the GLOBAL background
        // transparency; the per-component slider writes
        // `components.sidebar.transparency`, which nothing read — that is why
        // moving it changed nothing. `transparency_for` resolves the effective
        // value (component override when the global switch is off, global
        // otherwise) and we apply it on top of the base colour.
        let effective_t = theme.transparency_for("sidebar").clamp(0.0, 1.0);
        let bg = theme.colors.layer0_base.with_alpha(1.0 - effective_t);
        // Same shadow and edge as the settings panel: one visual language for
        // every floating surface of the shell.
        maple_core::render::paint_shadow(
            cr,
            theme,
            margin,
            margin,
            w - margin * 2.0,
            h - margin * 2.0,
            radius,
            theme.px(14.0),
        );
        fill_rounded(
            cr,
            margin,
            margin,
            w - margin * 2.0,
            h - margin * 2.0,
            radius,
            bg,
        );
        maple_core::render::paint_card_border(
            cr,
            theme,
            margin,
            margin,
            w - margin * 2.0,
            h - margin * 2.0,
            radius,
        );

        let pad = 10.0;
        let inner_x = margin + pad;
        let inner_w = w - margin * 2.0 - pad * 2.0;
        let mut y = margin + pad;

        // ---- Header: user + uptime ----
        let avatar = theme.px(48.0);
        fill_rounded(cr, inner_x, y, avatar, avatar, avatar / 2.0, theme.colors.primary_container);
        draw_icon(cr, theme, "account_circle", 32.0, theme.colors.on_primary_container, 1.0, inner_x + avatar / 2.0, y + avatar / 2.0);
        let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "host".into());
        draw_text(
            cr,
            &format!("{user}@{host}"),
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            1.0,
            inner_x + avatar + 12.0,
            y + 8.0,
            Some(inner_w - avatar - 12.0),
            true,
        );
        draw_text(
            cr,
            "Sesión activa",
            &theme.fonts.family.main,
            theme.fonts.size.smaller as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.6,
            inner_x + avatar + 12.0,
            y + 28.0,
            Some(inner_w - avatar - 12.0),
            true,
        );
        // Settings shortcut in the header, right-aligned: the sidebar is where
        // the user lands from the dock, so it needs a way into Ajustes.
        let gear = theme.px(36.0);
        let gx = inner_x + inner_w - gear;
        let gy = y + (avatar - gear) / 2.0;
        let gear_hovered = self.hovered == Some(SETTINGS_HIT);
        if gear_hovered {
            fill_rounded(cr, gx, gy, gear, gear, gear / 2.0, theme.colors.layer2_hover);
        }
        draw_icon(
            cr,
            theme,
            "settings",
            theme.px(20.0),
            theme.colors.on_layer1,
            1.0,
            gx + gear / 2.0,
            gy + gear / 2.0,
        );
        self.hits.push(Hit {
            x: gx,
            y: gy,
            w: gear,
            h: gear,
            action: Action::OpenSettings,
        });
        y += avatar + 14.0;

        // ---- Quick toggles grid (Android / Material 3) ----
        // end4-pC's `AndroidQuickToggleButton`: OFF is a pill (radius = h/2) on
        // layer2 with the icon in a layer3 circle; ON is a rounded rectangle
        // (radius = large) filled with primary and the icon in an on-primary
        // circle. The label sits under the icon, left aligned.
        let toggles: [(&str, &str, bool, Action, Option<QuickPanel>); 4] = [
            ("wifi", "Wi-Fi", self.state.wifi_enabled, Action::ToggleWifi, Some(QuickPanel::Wifi)),
            (
                "bluetooth",
                "Bluetooth",
                self.state.bluetooth_enabled,
                Action::ToggleBluetooth,
                Some(QuickPanel::Bluetooth),
            ),
            ("do_not_disturb_on", "No molestar", self.state.dnd, Action::ToggleDnd, None),
            ("nightlight", "Luz nocturna", self.state.night_light, Action::ToggleNightLight, None),
        ];
        let cols = 2usize;
        let gap = theme.px(6.0);
        let tile_w = (inner_w - gap) / cols as f64;
        let tile_h = theme.px(64.0);
        for (i, (icon, label, on, action, panel)) in toggles.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let tx = inner_x + col as f64 * (tile_w + gap);
            let ty = y + row as f64 * (tile_h + gap);
            let hovered = self.hovered == Some(i);
            let expanded = panel.is_some() && self.expanded == *panel;

            // OFF: pill. ON: rounded rect. Expanded keeps the ON shape so the
            // tile reads as "open" while its list is showing.
            let radius = if *on || expanded {
                theme.rounding.large as f64
            } else {
                tile_h / 2.0
            };
            let bg = if *on {
                if hovered {
                    theme.colors.primary_hover
                } else {
                    theme.colors.primary
                }
            } else if hovered {
                theme.colors.layer2_hover
            } else {
                theme.colors.layer2
            };
            fill_rounded(cr, tx, ty, tile_w, tile_h, radius, bg);

            // Icon inside its own circle, like the Android tile. The circle is
            // a solid layer3 (off) / on-primary tint (on) so it reads as a
            // distinct chip instead of vanishing into the tile.
            let circle = theme.px(30.0);
            let cx_icon = tx + theme.px(9.0) + circle / 2.0;
            let cy_icon = ty + theme.px(7.0) + circle / 2.0;
            let circle_bg = if *on {
                theme.colors.on_primary
            } else {
                theme.colors.layer3
            };
            fill_rounded(cr, cx_icon - circle / 2.0, cy_icon - circle / 2.0, circle, circle, circle / 2.0, circle_bg);
            // The glyph contrasts against the chip, not against the tile.
            let icon_fg = if *on { theme.colors.primary } else { theme.colors.on_layer3 };
            draw_icon(cr, theme, icon, theme.px(17.0), icon_fg, 1.0, cx_icon, cy_icon);

            // Label under the icon, left aligned with it and clipped to the
            // tile: it used to overflow the rounded corner.
            let fg = if *on { theme.colors.on_primary } else { theme.colors.on_layer2 };
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                fg,
                1.0,
                tx + theme.px(9.0),
                ty + tile_h - theme.px(24.0),
                Some(tile_w - theme.px(18.0)),
                true,
            );

            self.hits.push(Hit { x: tx, y: ty, w: tile_w, h: tile_h, action: action.clone() });
            self.toggle_rects.push((tx, ty, tile_w, tile_h));
        }
        y += 2.0 * (tile_h + gap) + theme.px(6.0);

        // ---- Expandable detail panel (Android quick-settings behaviour) ----
        // Tapping the Wi-Fi or Bluetooth tile opens its list here instead of
        // dumping every network and device into the sidebar permanently. The
        // panel starts with a switch row so the radio can be turned on/off
        // without leaving the list.
        if let Some(panel) = self.expanded {
            let (title, enabled, toggle_action) = match panel {
                QuickPanel::Wifi => (
                    "Wi-Fi",
                    self.state.wifi_enabled,
                    Action::SetWifiEnabled(!self.state.wifi_enabled),
                ),
                QuickPanel::Bluetooth => (
                    "Bluetooth",
                    self.state.bluetooth_enabled,
                    Action::SetBluetoothEnabled(!self.state.bluetooth_enabled),
                ),
            };
            let head_h = theme.px(44.0);
            fill_rounded(cr, inner_x, y, inner_w, head_h, theme.rounding.normal as f64, theme.colors.layer1);
            draw_text(
                cr,
                title,
                &theme.fonts.family.title,
                theme.fonts.size.small as f64,
                pango::Weight::Semibold,
                theme.colors.on_layer1,
                1.0,
                inner_x + theme.px(14.0),
                y + theme.px(12.0),
                Some(inner_w - theme.px(80.0)),
                true,
            );
            // Switch on the right of the header row.
            let sw_w = theme.px(44.0);
            let sw_h = theme.px(24.0);
            let sx = inner_x + inner_w - sw_w - theme.px(12.0);
            let sy = y + (head_h - sw_h) / 2.0;
            let sw_bg = if enabled { theme.colors.primary } else { theme.colors.layer3 };
            fill_rounded(cr, sx, sy, sw_w, sw_h, sw_h / 2.0, sw_bg);
            let knob = theme.px(18.0);
            let kx = if enabled { sx + sw_w - knob - theme.px(3.0) } else { sx + theme.px(3.0) };
            fill_rounded(cr, kx, sy + theme.px(3.0), knob, knob, knob / 2.0, theme.colors.on_primary);
            self.hits.push(Hit {
                x: sx - theme.px(6.0),
                y,
                w: sw_w + theme.px(12.0),
                h: head_h,
                action: toggle_action,
            });
            y += head_h + theme.px(6.0);
        }

        // ---- Wi-Fi networks ----
        // Listed right under the tile, each row with its own connect button.
        if self.expanded == Some(QuickPanel::Wifi)
            && self.state.wifi_enabled
            && !self.state.wifi_networks.is_empty()
        {
            let row_h = theme.px(40.0);
            for net in self.state.wifi_networks.clone() {
                if y + row_h > h - theme.px(60.0) {
                    break;
                }
                let hovered = self.hovered == Some(WIFI_HIT_BASE + self.wifi_hits.len());
                let bg = if net.active {
                    theme.colors.primary_container
                } else if hovered {
                    theme.colors.layer2_hover
                } else {
                    theme.colors.layer1
                };
                fill_rounded(cr, inner_x, y, inner_w, row_h, theme.rounding.small as f64, bg);
                let fg = if net.active {
                    theme.colors.on_primary_container
                } else {
                    theme.colors.on_layer1
                };
                // Signal strength icon.
                let icon = if net.strength >= 75 {
                    "wifi"
                } else if net.strength >= 40 {
                    "wifi_2_bar"
                } else {
                    "wifi_1_bar"
                };
                draw_icon(cr, theme, icon, theme.px(16.0), fg, 1.0, inner_x + theme.px(18.0), y + row_h / 2.0);
                draw_text(
                    cr,
                    &net.ssid,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Medium,
                    fg,
                    1.0,
                    inner_x + theme.px(34.0),
                    y + theme.px(10.0),
                    Some(inner_w - theme.px(110.0)),
                    true,
                );
                // Connect button on the right (or a "connected" label).
                if net.active {
                    draw_text(
                        cr,
                        "conectado",
                        &theme.fonts.family.main,
                        theme.fonts.size.smallest as f64,
                        pango::Weight::Medium,
                        fg,
                        0.8,
                        inner_x + inner_w - theme.px(78.0),
                        y + theme.px(13.0),
                        Some(theme.px(70.0)),
                        true,
                    );
                } else {
                    let bw = theme.px(64.0);
                    let bh = theme.px(26.0);
                    let bx = inner_x + inner_w - bw - theme.px(8.0);
                    let by = y + (row_h - bh) / 2.0;
                    fill_rounded(cr, bx, by, bw, bh, bh / 2.0, theme.colors.primary);
                    draw_text(
                        cr,
                        "Conectar",
                        &theme.fonts.family.main,
                        theme.fonts.size.smallest as f64,
                        pango::Weight::Medium,
                        theme.colors.on_primary,
                        1.0,
                        bx + theme.px(8.0),
                        by + theme.px(5.0),
                        Some(bw - theme.px(16.0)),
                        true,
                    );
                    self.hits.push(Hit {
                        x: bx,
                        y: by,
                        w: bw,
                        h: bh,
                        action: Action::ConnectWifi(net.ssid.clone()),
                    });
                }
                self.wifi_hits.push(net.ssid.clone());
                y += row_h + theme.px(4.0);
            }
            y += theme.px(4.0);
        }

        // ---- Bluetooth devices ----
        // Only when the radio is on: an empty list under a disabled toggle is
        // noise. Each row shows the device name, its MAC and whether it is
        // paired/connected; clicking a row pairs or connects it.
        if self.expanded == Some(QuickPanel::Bluetooth)
            && self.state.bluetooth_enabled
            && !self.state.bluetooth_devices.is_empty()
        {
            let row_h = theme.px(38.0);
            for dev in self.state.bluetooth_devices.clone() {
                if y + row_h > h - theme.px(60.0) {
                    break;
                }
                let hovered = self.hovered == Some(BT_HIT_BASE + self.bt_hits.len());
                let bg = if dev.connected {
                    theme.colors.primary_container
                } else if hovered {
                    theme.colors.layer2_hover
                } else {
                    theme.colors.layer1
                };
                fill_rounded(cr, inner_x, y, inner_w, row_h, theme.rounding.small as f64, bg);
                let fg = if dev.connected {
                    theme.colors.on_primary_container
                } else {
                    theme.colors.on_layer1
                };
                let icon = if dev.connected {
                    "bluetooth_connected"
                } else if dev.paired {
                    "bluetooth"
                } else {
                    "bluetooth_searching"
                };
                draw_icon(cr, theme, icon, theme.px(16.0), fg, 1.0, inner_x + theme.px(18.0), y + row_h / 2.0);
                draw_text(
                    cr,
                    &dev.name,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Medium,
                    fg,
                    1.0,
                    inner_x + theme.px(34.0),
                    y + theme.px(5.0),
                    Some(inner_w - theme.px(50.0)),
                    true,
                );
                let state_label = if dev.connected {
                    "conectado"
                } else if dev.paired {
                    "emparejado"
                } else {
                    &dev.mac
                };
                draw_text(
                    cr,
                    state_label,
                    &theme.fonts.family.numbers,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Normal,
                    fg,
                    0.6,
                    inner_x + theme.px(34.0),
                    y + theme.px(20.0),
                    Some(inner_w - theme.px(50.0)),
                    true,
                );
                self.bt_hits.push(dev.mac.clone());
                self.hits.push(Hit {
                    x: inner_x,
                    y,
                    w: inner_w,
                    h: row_h,
                    action: Action::ConnectBluetooth(dev.mac.clone()),
                });
                y += row_h + theme.px(4.0);
            }
            y += theme.px(4.0);
        }

        // ---- Sliders: volume + brightness ----
        y = self.draw_slider(cr, theme, inner_x, y, inner_w, "Volumen", self.state.volume, Action::SliderVolume);
        y = self.draw_slider(cr, theme, inner_x, y, inner_w, "Brillo", self.state.brightness, Action::SliderBrightness);

        // ---- Status row: battery + wifi ssid ----
        let mut sx = inner_x;
        if let Some(bat) = self.state.battery_percent {
            let label = format!("{bat}%");
            let (bw, _) = measure_text(&label, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Medium);
            let color = if self.state.battery_charging {
                theme.colors.success
            } else if bat <= 15 {
                theme.colors.error
            } else {
                theme.colors.on_layer1
            };
            draw_icon(cr, theme, "battery_full", 18.0, color, 1.0, sx + 9.0, y + 10.0);
            draw_text(cr, &label, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Medium, color, 1.0, sx + 22.0, y + 2.0, None, false);
            sx += 22.0 + bw + 16.0;
        }
        if let Some(ssid) = &self.state.wifi_ssid {
            draw_icon(cr, theme, &self.state.wifi_icon, 18.0, theme.colors.on_layer1, 1.0, sx + 9.0, y + 10.0);
            draw_text(
                cr,
                ssid,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.85,
                sx + 22.0,
                y + 2.0,
                Some(inner_w - (sx - inner_x) - 30.0),
                true,
            );
        }
        y += 30.0;

        // ---- Calendar ----
        let cal_h = theme.px(150.0);
        if y + cal_h < h - theme.px(120.0) {
            fill_rounded(cr, inner_x, y, inner_w, cal_h, theme.rounding.normal as f64, theme.colors.layer1);
            self.draw_calendar(cr, theme, inner_x + theme.px(10.0), y + theme.px(8.0), inner_w - theme.px(20.0));
            y += cal_h + theme.px(8.0);
        }

        // ---- Notifications area ----
        let notif_h = (h - y - margin - pad).max(60.0);
        fill_rounded(cr, inner_x, y, inner_w, notif_h, theme.rounding.normal as f64, theme.colors.layer1);
        draw_text(
            cr,
            "Notificaciones",
            &theme.fonts.family.title,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            0.9,
            inner_x + 12.0,
            y + 10.0,
            Some(inner_w - 24.0),
            true,
        );
        // List the most recent notifications from the history file.
        //
        // `dismissed` only means "the popup was closed", not "the user does not
        // want to see it again": the sidebar is the HISTORY, so it shows the
        // latest entries regardless. Filtering on `!dismissed` left the panel
        // permanently empty because every popup gets dismissed when it times
        // out.
        let visible: Vec<&NotifEntry> = self.notifications.iter().rev().take(6).collect();
        if visible.is_empty() {
            draw_text(
                cr,
                "Sin notificaciones",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.5,
                inner_x + 12.0,
                y + 34.0,
                Some(inner_w - 24.0),
                true,
            );
        } else {
            let mut ny = y + 34.0;
            for n in visible {
                if ny + 44.0 > y + notif_h {
                    break;
                }
                fill_rounded(cr, inner_x + 8.0, ny, inner_w - 16.0, 40.0, theme.rounding.small as f64, theme.colors.layer2);
                let title = if n.app.is_empty() {
                    n.summary.clone()
                } else {
                    format!("{} · {}", n.app, n.summary)
                };
                draw_text(
                    cr,
                    &title,
                    &theme.fonts.family.main,
                    theme.fonts.size.small as f64,
                    pango::Weight::Medium,
                    theme.colors.on_layer2,
                    1.0,
                    inner_x + 18.0,
                    ny + 4.0,
                    Some(inner_w - 36.0),
                    true,
                );
                draw_text(
                    cr,
                    &n.body,
                    &theme.fonts.family.main,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Normal,
                    theme.colors.on_layer2,
                    0.7,
                    inner_x + 18.0,
                    ny + 20.0,
                    Some(inner_w - 36.0),
                    true,
                );
                ny += 46.0;
            }
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) => match msg.topic.as_str() {
                // A fullscreen game must own the screen: the sidebar closes
                // itself instead of floating over the game.
                "hyprland.fullscreen" => {
                    if msg.payload["active"].as_bool().unwrap_or(false) {
                        return Flow::Exit;
                    }
                    Flow::Idle
                }
                "audio.state" => {
                    self.state.volume = msg.payload["volume"].as_f64().unwrap_or(0.0);
                    self.state.muted = msg.payload["muted"].as_bool().unwrap_or(false);
                    self.state.mic_muted = msg.payload["mic_muted"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "network.state" => {
                    self.state.wifi_enabled = msg.payload["wifi_enabled"].as_bool().unwrap_or(false);
                    self.state.wifi_ssid = msg.payload["ssid"].as_str().map(String::from);
                    self.state.wifi_icon = msg.payload["icon"].as_str().unwrap_or("wifi_find").to_string();
                    Flow::Redraw
                }
                "network.wifi_list" => {
                    self.state.wifi_networks = msg
                        .payload
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|n| {
                                    let ssid = n["ssid"].as_str()?.to_string();
                                    if ssid.is_empty() {
                                        return None;
                                    }
                                    Some(WifiNet {
                                        ssid,
                                        strength: n["strength"].as_u64().unwrap_or(0) as u8,
                                        active: n["active"].as_bool().unwrap_or(false),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Flow::Redraw
                }
                "bluetooth.state" => {
                    self.state.bluetooth_available = msg.payload["available"].as_bool().unwrap_or(false);
                    self.state.bluetooth_enabled = msg.payload["enabled"].as_bool().unwrap_or(false);
                    self.state.bluetooth_icon = msg.payload["icon"].as_str().unwrap_or("bluetooth_disabled").to_string();
                    self.state.bluetooth_devices = msg.payload["devices"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|d| {
                                    let mac = d["mac"].as_str()?.to_string();
                                    Some(BtDevice {
                                        name: d["name"].as_str().unwrap_or(&mac).to_string(),
                                        paired: d["paired"].as_bool().unwrap_or(false),
                                        connected: d["connected"].as_bool().unwrap_or(false),
                                        mac,
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Flow::Redraw
                }
                "battery.state" => {
                    self.state.battery_percent = msg.payload["percent"].as_u64().map(|v| v as u8);
                    self.state.battery_charging = msg.payload["charging"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "notifications.push" | "notifications.clear" | "notifications.closed" => {
                    self.notifications = load_notifications();
                    Flow::Redraw
                }
                _ => Flow::Idle,
            },
            ModuleEvent::PointerPress(1, x, y) => {
                if let Some(hit) = self.hits.iter().find(|h| x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h).cloned() {
                    match hit.action {
                        Action::ToggleWifi => {
                            // Android behaviour: the tile expands its panel.
                            // The switch inside the panel is what turns the
                            // radio on and off.
                            self.expanded = if self.expanded == Some(QuickPanel::Wifi) {
                                None
                            } else {
                                Some(QuickPanel::Wifi)
                            };
                        }
                        Action::ToggleBluetooth => {
                            self.expanded = if self.expanded == Some(QuickPanel::Bluetooth) {
                                None
                            } else {
                                Some(QuickPanel::Bluetooth)
                            };
                        }
                        Action::ConnectWifi(ssid) => {
                            // Never disconnect the network we are already on:
                            // `nmcli dev wifi connect` on the active SSID drops
                            // the link.
                            if !self.state.wifi_networks.iter().any(|n| n.ssid == ssid && n.active) {
                                let _ = Command::new("nmcli")
                                    .args(["dev", "wifi", "connect", &ssid])
                                    .output();
                            }
                        }
                        Action::SetWifiEnabled(on) => {
                            self.state.wifi_enabled = on;
                            maple_providers::network::set_wifi_enabled(on);
                            // Turning the radio off collapses the list: an
                            // empty panel under a disabled switch is noise.
                            if !on {
                                self.expanded = None;
                            }
                        }
                        Action::SetBluetoothEnabled(on) => {
                            if on != self.state.bluetooth_enabled {
                                maple_providers::bluetooth::toggle_power();
                            }
                            if !on {
                                self.expanded = None;
                            }
                        }
                        Action::ConnectBluetooth(mac) => {
                            // Pair first (harmless when already paired), then
                            // connect. Both are async in BlueZ, so the provider
                            // refresh picks up the new state a moment later.
                            let _ = Command::new("bluetoothctl").args(["pair", &mac]).output();
                            let _ = Command::new("bluetoothctl").args(["connect", &mac]).output();
                        }
                        Action::ToggleDnd => {
                            self.state.dnd = !self.state.dnd;
                        }
                        Action::ToggleNightLight => {
                            self.state.night_light = !self.state.night_light;
                            let _ = Command::new("hyprctl")
                                .args(["dispatch", "exec", "hyprsunset"])
                                .output();
                        }
                        Action::OpenWifiMenu => {
                            if let Ok(mut c) = maple_ipc::Client::connect_default() {
                                let _ = c.publish(&maple_ipc::Message::new(
                                    "wifi.toggle",
                                    serde_json::json!({}),
                                ));
                            }
                        }
                        Action::OpenSettings => {
                            let exe = std::env::current_exe()
                                .unwrap_or_else(|_| std::path::PathBuf::from("maple-shell"));
                            let _ = Command::new(exe)
                                .arg("toggle-settings")
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .spawn();
                        }
                        Action::Close => return Flow::Exit,
                        slider => {
                            self.dragging = Some(slider);
                        }
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, y) => {
                // Hover highlight on the quick toggles.
                let hit = self
                    .toggle_rects
                    .iter()
                    .position(|(tx, ty, tw, th)| x >= *tx && x <= tx + tw && y >= *ty && y <= ty + th);
                if hit != self.hovered {
                    self.hovered = hit;
                    return Flow::Redraw;
                }
                if let Some(action) = self.dragging.clone() {
                    let margin = 5.0;
                    let pad = 10.0;
                    let inner_x = margin + pad;
                    let inner_w = self.theme.px_for("sidebar", SIDEBAR_WIDTH) - margin * 2.0 - pad * 2.0;
                    let t = ((x - inner_x) / inner_w).clamp(0.0, 1.0);
                    match action {
                        Action::SliderVolume => {
                            self.state.volume = t;
                            self.set_volume(t);
                        }
                        Action::SliderBrightness => {
                            self.state.brightness = t;
                            self.set_brightness(t);
                        }
                        _ => {}
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerRelease(..) => {
                if self.dragging.take().is_some() {
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                if keysym == smithay_client_toolkit::seat::keyboard::Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::AnimTick(_) => {
                // The runtime emits AnimTick for the surface fade-in. The
                // sidebar's own slide-in is driven by the shared engine on the
                // tick below, so this only has to make sure it is running.
                if !self.anim.is_running() {
                    let ms = self.theme.animation.medium_ms.max(120);
                    self.anim.snap(0.0);
                    self.anim.to(1.0, ms);
                }
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                let dt = self.clock.tick();
                if self.anim.advance(dt) {
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            // Clicking anywhere else takes keyboard focus away: close, like a
            // popup. This is the safe way to implement "click outside" — a
            // full-screen input surface swallowed every click on the desktop.
            ModuleEvent::FocusLost => Flow::Exit,
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

/// Today as (year, month, day).
fn today_ymd() -> (i64, i64, i64) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86400) as i64;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as i64;
    (y, m, d)
}

/// Weekday of the 1st of the month (0 = Monday).
fn weekday_of_first(year: i64, month: i64) -> i64 {
    // Zeller-like: days since epoch for the 1st, then mod 7 (epoch was Thursday).
    let (y, m) = if month <= 2 { (year - 1, month + 12) } else { (year, month) };
    let k = y % 100;
    let j = y / 100;
    let h = (1 + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j) % 7;
    // h: 0=Saturday, 1=Sunday, 2=Monday ... -> convert to 0=Monday
    ((h + 5) % 7) as i64
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

impl Sidebar {
    /// Draw a compact month calendar with today highlighted.
    fn draw_calendar(&self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) {
        let (year, month, day) = today_ymd();
        let month_names = [
            "Enero", "Febrero", "Marzo", "Abril", "Mayo", "Junio",
            "Julio", "Agosto", "Septiembre", "Octubre", "Noviembre", "Diciembre",
        ];
        let title = format!("{} {}", month_names[(month - 1) as usize], year);
        draw_text(
            cr,
            &title,
            &theme.fonts.family.title,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            1.0,
            x,
            y,
            Some(w),
            true,
        );

        // Weekday header.
        let days = ["L", "M", "X", "J", "V", "S", "D"];
        let cell = w / 7.0;
        let mut cy = y + theme.px(22.0);
        for (i, d) in days.iter().enumerate() {
            draw_text(
                cr,
                d,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                0.5,
                x + i as f64 * cell + cell / 2.0 - theme.px(3.0),
                cy,
                None,
                false,
            );
        }
        cy += theme.px(16.0);

        // Days grid.
        let first_weekday = weekday_of_first(year, month);
        let days_in_month = days_in_month(year, month);
        let mut col = first_weekday as usize;
        let mut row = 0usize;
        for d in 1..=days_in_month {
            let dx = x + col as f64 * cell;
            let dy = cy + row as f64 * theme.px(18.0);
            if d == day {
                fill_rounded(cr, dx + cell / 2.0 - theme.px(9.0), dy - theme.px(2.0), theme.px(18.0), theme.px(16.0), theme.px(8.0), theme.colors.primary);
            }
            let color = if d == day { theme.colors.on_primary } else { theme.colors.on_layer1 };
            draw_text(
                cr,
                &d.to_string(),
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                if d == day { pango::Weight::Bold } else { pango::Weight::Normal },
                color,
                1.0,
                dx + cell / 2.0 - theme.px(4.0),
                dy,
                None,
                false,
            );
            col += 1;
            if col == 7 {
                col = 0;
                row += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_slider(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        value: f64,
        action: Action,
    ) -> f64 {
        let v = value.clamp(0.0, 1.0);
        // Android quick-settings slider: icon on the left, label and value on
        // the same line, then a thick rounded track with a large knob. Every
        // dimension goes through `theme.px` so the sidebar scale applies.
        let icon = match action {
            Action::SliderVolume => "volume_up",
            Action::SliderBrightness => "brightness_medium",
            _ => "tune",
        };
        let icon_size = theme.px(18.0);
        draw_icon(cr, theme, icon, icon_size, theme.colors.on_layer1, 1.0, x + icon_size / 2.0, y + theme.px(9.0));
        let text_x = x + icon_size + theme.px(10.0);
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            1.0,
            text_x,
            y,
            Some(w - (text_x - x) - theme.px(50.0)),
            true,
        );
        let pct = format!("{:.0}%", v * 100.0);
        let (pw, _) = measure_text(
            &pct,
            &theme.fonts.family.numbers,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
        );
        draw_text(
            cr,
            &pct,
            &theme.fonts.family.numbers,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            0.7,
            x + w - pw,
            y,
            None,
            false,
        );

        // Track: 12px tall, fully rounded, primary fill up to the value.
        let track_y = y + theme.px(26.0);
        let track_h = theme.px(12.0);
        fill_rounded(cr, x, track_y, w, track_h, track_h / 2.0, theme.colors.layer3);
        if v > 0.0 {
            fill_rounded(cr, x, track_y, (w * v).max(track_h), track_h, track_h / 2.0, theme.colors.primary);
        }
        // Knob: a tall pill at the value position, like Android's.
        let knob_w = theme.px(4.0);
        let knob_h = theme.px(20.0);
        let kx = (x + w * v - knob_w / 2.0).clamp(x, x + w - knob_w);
        fill_rounded(
            cr,
            kx,
            track_y + track_h / 2.0 - knob_h / 2.0,
            knob_w,
            knob_h,
            knob_w / 2.0,
            theme.colors.on_primary,
        );

        // The whole row is the target so a click anywhere moves the slider.
        self.hits.push(Hit {
            x,
            y: y - theme.px(4.0),
            w,
            h: theme.px(52.0),
            action,
        });
        y + theme.px(56.0)
    }
}
