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
    .size(Some(460), None)
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .tick(std::time::Duration::from_secs(1))
    .topics(&["audio.", "network.", "bluetooth.", "battery.", "notifications.", "sidebar."])
}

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
    TogglePomodoro,
    Close,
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
    /// Index of the quick toggle under the pointer.
    hovered: Option<usize>,
    /// Rects of the quick toggles recorded during draw.
    toggle_rects: Vec<(f64, f64, f64, f64)>,
    /// Slide-in progress 0..1.
    anim: f32,
    /// Pomodoro timer state.
    pomodoro_running: bool,
    pomodoro_left: u32,
}

/// A notification as stored by the notifications module.
#[derive(Debug, Clone, serde::Deserialize)]
struct NotifEntry {
    #[serde(default)]
    app: String,
    summary: String,
    body: String,
    #[serde(default)]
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
            anim: 1.0,
            pomodoro_running: false,
            pomodoro_left: 25 * 60,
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
        if self.anim < 1.0 {
            let eased = maple_theme::Animation::ease_out(self.anim);
            let offset = (1.0 - eased as f64) * size.width as f64;
            cr.translate(offset, 0.0);
        }
        self.toggle_rects.clear();
        let w = size.width as f64;
        let h = size.height as f64;
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let radius = (theme.rounding.screen_rounding as f64 - margin + 5.0).max(0.0);

        // Panel background (layer 0, same as end4-pC sidebar).
        fill_rounded(cr, margin, margin, w - margin * 2.0, h - margin * 2.0, radius, theme.colors.layer0);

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
        y += avatar + 14.0;

        // ---- Quick toggles grid (2 columns) ----
        let toggles: [(&str, &str, bool, Action); 4] = [
            ("wifi", "Wi-Fi", self.state.wifi_enabled, Action::ToggleWifi),
            ("bluetooth", "Bluetooth", self.state.bluetooth_enabled, Action::ToggleBluetooth),
            ("do_not_disturb_on", "No molestar", self.state.dnd, Action::ToggleDnd),
            ("nightlight", "Luz nocturna", self.state.night_light, Action::ToggleNightLight),
        ];
        let cols = 2usize;
        let gap = 8.0;
        let tile_w = (inner_w - gap) / cols as f64;
        let tile_h = theme.px(64.0);
        for (i, (icon, label, on, action)) in toggles.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let tx = inner_x + col as f64 * (tile_w + gap);
            let ty = y + row as f64 * (tile_h + gap);
            let hovered = self.hovered == Some(i);
            let bg = if *on {
                theme.colors.primary_container
            } else if hovered {
                theme.colors.layer2_hover
            } else {
                theme.colors.layer1
            };
            fill_rounded(cr, tx, ty, tile_w, tile_h, theme.rounding.normal as f64, bg);
            if hovered {
            }
            let fg = if *on { theme.colors.on_primary_container } else { theme.colors.on_layer1 };
            draw_icon(cr, theme, icon, 22.0, fg, 1.0, tx + 26.0, ty + 24.0);
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                fg,
                1.0,
                tx + 12.0,
                ty + 42.0,
                Some(tile_w - 24.0),
                true,
            );
            self.hits.push(Hit { x: tx, y: ty, w: tile_w, h: tile_h, action: action.clone() });
            self.toggle_rects.push((tx, ty, tile_w, tile_h));
        }
        y += 2.0 * (tile_h + gap) + 6.0;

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

        // ---- Calendar + pomodoro ----
        let cal_h = theme.px(150.0);
        if y + cal_h < h - theme.px(120.0) {
            fill_rounded(cr, inner_x, y, inner_w, cal_h, theme.rounding.normal as f64, theme.colors.layer1);
            self.draw_calendar(cr, theme, inner_x + theme.px(10.0), y + theme.px(8.0), inner_w - theme.px(20.0));
            y += cal_h + theme.px(8.0);
        }

        // Pomodoro row.
        let pomo_h = theme.px(44.0);
        if y + pomo_h < h - theme.px(80.0) {
            fill_rounded(cr, inner_x, y, inner_w, pomo_h, theme.rounding.normal as f64, theme.colors.layer1);
            draw_icon(cr, theme, "timer", theme.px(18.0), theme.colors.on_layer1, 0.8, inner_x + theme.px(22.0), y + pomo_h / 2.0);
            let label = if self.pomodoro_running {
                format!("Pomodoro {:02}:{:02}", self.pomodoro_left / 60, self.pomodoro_left % 60)
            } else {
                "Pomodoro 25:00".to_string()
            };
            draw_text(
                cr,
                &label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                1.0,
                inner_x + theme.px(40.0),
                y + theme.px(12.0),
                Some(inner_w - theme.px(60.0)),
                true,
            );
            self.hits.push(Hit {
                x: inner_x,
                y,
                w: inner_w,
                h: pomo_h,
                action: Action::TogglePomodoro,
            });
            y += pomo_h + theme.px(8.0);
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
        let visible: Vec<&NotifEntry> = self
            .notifications
            .iter()
            .filter(|n| !n.dismissed)
            .take(6)
            .collect();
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
                "bluetooth.state" => {
                    self.state.bluetooth_available = msg.payload["available"].as_bool().unwrap_or(false);
                    self.state.bluetooth_enabled = msg.payload["enabled"].as_bool().unwrap_or(false);
                    self.state.bluetooth_icon = msg.payload["icon"].as_str().unwrap_or("bluetooth_disabled").to_string();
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
                            self.state.wifi_enabled = !self.state.wifi_enabled;
                            maple_providers::network::set_wifi_enabled(self.state.wifi_enabled);
                        }
                        Action::ToggleBluetooth => {
                            maple_providers::bluetooth::toggle_power();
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
                        Action::TogglePomodoro => {
                            self.pomodoro_running = !self.pomodoro_running;
                            if !self.pomodoro_running {
                                self.pomodoro_left = 25 * 60;
                            }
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
            ModuleEvent::AnimTick(t) => {
                self.anim = t;
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                if self.pomodoro_running && self.pomodoro_left > 0 {
                    self.pomodoro_left -= 1;
                    if self.pomodoro_left == 0 {
                        self.pomodoro_running = false;
                        if let Ok(mut c) = maple_ipc::Client::connect_default() {
                            let _ = c.publish(&maple_ipc::Message::new(
                                "notifications.push",
                                serde_json::json!({
                                    "id": 0,
                                    "app": "maple-shell",
                                    "summary": "Pomodoro completado",
                                    "body": "Toma un descanso",
                                    "urgency": 1,
                                }),
                            ));
                        }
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
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            1.0,
            x,
            y,
            Some(w - 60.0),
            true,
        );
        let pct = format!("{:.0}%", v * 100.0);
        let (pw, _) = measure_text(&pct, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Medium);
        draw_text(cr, &pct, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Medium, theme.colors.on_layer1, 0.8, x + w - pw, y, None, false);
        let track_y = y + 24.0;
        let track_h = 8.0;
        fill_rounded(cr, x, track_y, w, track_h, track_h / 2.0, theme.colors.layer2);
        fill_rounded(cr, x, track_y, w * v, track_h, track_h / 2.0, theme.colors.primary);
        let knob = 18.0;
        fill_rounded(cr, x + w * v - knob / 2.0, track_y + track_h / 2.0 - knob / 2.0, knob, knob, knob / 2.0, theme.colors.primary);
        self.hits.push(Hit { x, y: track_y - 8.0, w, h: track_h + 16.0, action });
        y + 52.0
    }
}
