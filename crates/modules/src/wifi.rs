//! Wi-Fi menu module: lists access points from the `network.wifi_list` topic
//! and connects/disconnects through `nmcli`. Painted with the shared theme.

use maple_core::render::{draw_icon, draw_text, fill_rounded, stroke_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-wifi",
        Layer::Overlay,
        Anchor::TOP | Anchor::RIGHT,
    )
    .size(Some(380), Some(520))
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .topics(&["network.", "wifi."])
}

#[derive(Debug, Clone)]
struct Network {
    ssid: String,
    strength: u8,
    active: bool,
    security: String,
}

#[derive(Debug, Clone)]
struct Hit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    ssid: String,
    active: bool,
}

pub struct WifiMenu {
    networks: Vec<Network>,
    wifi_enabled: bool,
    hits: Vec<Hit>,
    password_prompt: Option<String>,
    password: String,
    status: String,
}

impl WifiMenu {
    pub fn new() -> Self {
        WifiMenu {
            networks: Vec::new(),
            wifi_enabled: true,
            hits: Vec::new(),
            password_prompt: None,
            password: String::new(),
            status: String::new(),
        }
    }

    fn connect(&mut self, ssid: &str, password: Option<&str>) {
        let ok = maple_providers::network::connect(ssid, password);
        self.status = if ok {
            format!("Conectado a {ssid}")
        } else {
            format!("No se pudo conectar a {ssid}")
        };
    }
}

impl Module for WifiMenu {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        self.hits.clear();
        let w = size.width as f64;
        let h = size.height as f64;
        let radius = theme.rounding.large as f64;

        // Panel.
        fill_rounded(cr, 0.0, 0.0, w, h, radius, theme.colors.layer1);
        stroke_rounded(cr, 0.0, 0.0, w, h, radius, 1.0, theme.colors.layer0_border);

        // Header.
        draw_icon(cr, theme, "wifi", 22.0, theme.colors.on_layer1, 1.0, 28.0, 30.0);
        draw_text(
            cr,
            "Wi-Fi",
            &theme.fonts.family.title,
            theme.fonts.size.large as f64,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            1.0,
            46.0,
            18.0,
            Some(w - 120.0),
            true,
        );

        // Toggle switch for the radio.
        let sw_w = 44.0;
        let sw_h = 24.0;
        let sx = w - sw_w - 16.0;
        let sy = 18.0;
        let bg = if self.wifi_enabled { theme.colors.primary } else { theme.colors.layer2 };
        fill_rounded(cr, sx, sy, sw_w, sw_h, sw_h / 2.0, bg);
        let knob = 18.0;
        let kx = if self.wifi_enabled { sx + sw_w - knob - 3.0 } else { sx + 3.0 };
        fill_rounded(cr, kx, sy + 3.0, knob, knob, knob / 2.0, theme.colors.on_primary);

        // Network list.
        let mut y = 60.0;
        let row_h = 52.0;
        for net in &self.networks {
            if y + row_h > h - 40.0 {
                break;
            }
            let row_bg = if net.active { theme.colors.primary_container } else { theme.colors.layer2 };
            fill_rounded(cr, 12.0, y, w - 24.0, row_h - 6.0, theme.rounding.small as f64, row_bg);
            let fg = if net.active { theme.colors.on_primary_container } else { theme.colors.on_layer2 };

            let icon = match net.strength {
                84..=255 => "signal_wifi_4_bar",
                68..=83 => "network_wifi",
                52..=67 => "network_wifi_3_bar",
                36..=51 => "network_wifi_2_bar",
                20..=35 => "network_wifi_1_bar",
                _ => "signal_wifi_0_bar",
            };
            draw_icon(cr, theme, icon, 20.0, fg, 1.0, 34.0, y + 23.0);
            draw_text(
                cr,
                &net.ssid,
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Medium,
                fg,
                1.0,
                54.0,
                y + 8.0,
                Some(w - 130.0),
                true,
            );
            if !net.security.is_empty() && net.security != "--" {
                draw_icon(cr, theme, "lock", 14.0, fg, 0.7, w - 34.0, y + 23.0);
            }
            if net.active {
                draw_icon(cr, theme, "check", 18.0, fg, 1.0, w - 60.0, y + 23.0);
            }
            self.hits.push(Hit {
                x: 12.0,
                y,
                w: w - 24.0,
                h: row_h - 6.0,
                ssid: net.ssid.clone(),
                active: net.active,
            });
            y += row_h;
        }

        if self.networks.is_empty() {
            draw_text(
                cr,
                "Sin redes disponibles",
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.7,
                24.0,
                80.0,
                Some(w - 48.0),
                true,
            );
        }

        // Password prompt overlay.
        if let Some(ssid) = &self.password_prompt {
            fill_rounded(cr, 0.0, 0.0, w, h, radius, theme.colors.scrim);
            let pw = w - 48.0;
            let ph = 160.0;
            let px = 24.0;
            let py = (h - ph) / 2.0;
            fill_rounded(cr, px, py, pw, ph, theme.rounding.normal as f64, theme.colors.layer2);
            draw_text(
                cr,
                &format!("Contraseña de {ssid}"),
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Medium,
                theme.colors.on_layer2,
                1.0,
                px + 16.0,
                py + 16.0,
                Some(pw - 32.0),
                true,
            );
            fill_rounded(cr, px + 16.0, py + 52.0, pw - 32.0, 40.0, theme.rounding.small as f64, theme.colors.layer1);
            let masked: String = "•".repeat(self.password.chars().count());
            draw_text(
                cr,
                &masked,
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                1.0,
                px + 28.0,
                py + 62.0,
                Some(pw - 56.0),
                true,
            );
            draw_text(
                cr,
                "Enter para conectar · Esc para cancelar",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer2,
                0.7,
                px + 16.0,
                py + 108.0,
                Some(pw - 32.0),
                true,
            );
        }

        // Status line.
        if !self.status.is_empty() {
            draw_text(
                cr,
                &self.status,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.success,
                1.0,
                16.0,
                h - 28.0,
                Some(w - 32.0),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) => match msg.topic.as_str() {
                "network.state" => {
                    self.wifi_enabled = msg.payload["wifi_enabled"].as_bool().unwrap_or(true);
                    Flow::Redraw
                }
                "network.wifi_list" => {
                    if let Some(arr) = msg.payload.as_array() {
                        self.networks = arr
                            .iter()
                            .map(|v| Network {
                                ssid: v["ssid"].as_str().unwrap_or("").to_string(),
                                strength: v["strength"].as_u64().unwrap_or(0) as u8,
                                active: v["active"].as_bool().unwrap_or(false),
                                security: v["security"].as_str().unwrap_or("").to_string(),
                            })
                            .collect();
                    }
                    Flow::Redraw
                }
                _ => Flow::Idle,
            },
            ModuleEvent::PointerPress(1, x, y) => {
                if self.password_prompt.is_some() {
                    return Flow::Idle;
                }
                // Radio toggle.
                let sw_w = 44.0;
                let sw_h = 24.0;
                let sx = 380.0 - sw_w - 16.0;
                if x >= sx && x <= sx + sw_w && y >= 18.0 && y <= 18.0 + sw_h {
                    self.wifi_enabled = !self.wifi_enabled;
                    maple_providers::network::set_wifi_enabled(self.wifi_enabled);
                    return Flow::Redraw;
                }
                if let Some(hit) = self.hits.iter().find(|h| x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h).cloned() {
                    if hit.active {
                        maple_providers::network::disconnect(&hit.ssid);
                        self.status = format!("Desconectado de {}", hit.ssid);
                    } else {
                        let needs_password = self
                            .networks
                            .iter()
                            .find(|n| n.ssid == hit.ssid)
                            .map(|n| !n.security.is_empty() && n.security != "--")
                            .unwrap_or(false);
                        if needs_password {
                            self.password_prompt = Some(hit.ssid);
                            self.password.clear();
                        } else {
                            self.connect(&hit.ssid, None);
                        }
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                use smithay_client_toolkit::seat::keyboard::Keysym;
                if self.password_prompt.is_some() {
                    match keysym {
                        Keysym::Escape => {
                            self.password_prompt = None;
                            self.password.clear();
                            return Flow::Redraw;
                        }
                        Keysym::Return => {
                            if let Some(ssid) = self.password_prompt.take() {
                                let pw = self.password.clone();
                                self.password.clear();
                                self.connect(&ssid, Some(&pw));
                            }
                            return Flow::Redraw;
                        }
                        Keysym::BackSpace => {
                            self.password.pop();
                            return Flow::Redraw;
                        }
                        _ => {
                            if let Some(ch) = keysym.key_char() {
                                if !ch.is_control() {
                                    self.password.push(ch);
                                    return Flow::Redraw;
                                }
                            }
                        }
                    }
                    return Flow::Idle;
                }
                if keysym == Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
