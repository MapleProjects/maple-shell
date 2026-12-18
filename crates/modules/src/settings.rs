//! Settings module (SUPER+I): the system configuration app.
//!
//! Mirrors end4-pC's settings structure with a left navigation rail and these
//! pages:
//!   Personalización · General · Barra · Escritorio · Interfaz · Servicios ·
//!   Hyprland · Acerca de
//!
//! Design rules:
//! - NO scrim: the panel floats over the desktop without dimming it.
//! - Sliders apply live: every drag writes the value and broadcasts
//!   `theme.changed`, so all modules repaint immediately.
//! - The panel itself is opaque (`*_base` tokens) so it stays readable even
//!   when the user raises the shell transparency.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, stroke_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-settings",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .topics(&["theme.", "settings."])
}

/// Pidfile used by `maple-shell toggle-settings`.
pub fn pidfile_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("maple-shell/settings.pid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Personalization,
    General,
    Bar,
    Desktop,
    Interface,
    Services,
    Hyprland,
    About,
}

impl Page {
    const ALL: [Page; 8] = [
        Page::Personalization,
        Page::General,
        Page::Bar,
        Page::Desktop,
        Page::Interface,
        Page::Services,
        Page::Hyprland,
        Page::About,
    ];
    fn label(self) -> &'static str {
        match self {
            Page::Personalization => "Personalización",
            Page::General => "General",
            Page::Bar => "Barra",
            Page::Desktop => "Escritorio",
            Page::Interface => "Interfaz",
            Page::Services => "Servicios",
            Page::Hyprland => "Hyprland",
            Page::About => "Acerca de",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Page::Personalization => "palette",
            Page::General => "browse",
            Page::Bar => "toast",
            Page::Desktop => "texture",
            Page::Interface => "bottom_app_bar",
            Page::Services => "settings",
            Page::Hyprland => "select_window_2",
            Page::About => "info",
        }
    }
}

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
    SelectPage(Page),
    // Personalización
    ToggleTransparency,
    ToggleAutomatic,
    ToggleTint,
    ToggleAnimation,
    SliderUiScale,
    SliderBackground,
    SliderContent,
    SliderRounding,
    SliderSizes,
    SliderFonts,
    SliderAnimation,
    CycleColor(String),
    // Barra
    ToggleBarBackground,
    ToggleDividers,
    ToggleWorkspaces,
    ToggleResourcesCpu,
    ToggleResourcesRam,
    ToggleClockDate,
    ToggleStatusIcon(String),
    // General
    ToggleClockSeconds,
    ToggleClockDateGeneral,
    // Escritorio
    ToggleWallpaperModule,
    // Interfaz
    ToggleAnimations,
    // Servicios
    ToggleNotifications,
    ToggleDnd,
    ToggleUpdates,
    // Hyprland
    ReloadHyprland,
    // Footer
    Save,
    Close,
}

pub struct Settings {
    config: maple_config::Config,
    theme: Theme,
    page: Page,
    hits: Vec<Hit>,
    dragging: Option<Action>,
    status: String,
    /// Geometry of every slider track drawn this frame, keyed by action, so a
    /// drag maps to the correct slider even though draw() visits them all.
    tracks: std::collections::HashMap<String, (f64, f64)>,
}

impl Settings {
    pub fn new() -> Self {
        let config = maple_config::Config::load().unwrap_or_default();
        let theme = config.theme();
        Settings {
            config,
            theme,
            page: Page::Personalization,
            hits: Vec::new(),
            dragging: None,
            status: String::new(),
            tracks: std::collections::HashMap::new(),
        }
    }

    fn reload(&mut self) {
        if let Ok(cfg) = maple_config::Config::load() {
            self.config = cfg;
            self.theme = self.config.theme();
        }
    }

    /// Persist and broadcast so every module repaints immediately.
    fn apply_live(&mut self) {
        self.theme = self.config.theme();
        let path = maple_config::default_config_path();
        let _ = self.config.save_to(&path);
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(
                "theme.changed",
                serde_json::json!({ "source": "settings" }),
            ));
        }
    }

    fn save(&mut self) {
        match self.config.save_to(&maple_config::default_config_path()) {
            Ok(()) => {
                self.status = "Guardado".into();
                if let Ok(mut client) = maple_ipc::Client::connect_default() {
                    let _ = client.publish(&maple_ipc::Message::new(
                        "theme.changed",
                        serde_json::json!({ "source": "settings" }),
                    ));
                }
            }
            Err(e) => self.status = format!("Error: {e}"),
        }
    }

    fn hit(&self, x: f64, y: f64) -> Option<Action> {
        self.hits
            .iter()
            .rev()
            .find(|h| x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h)
            .map(|h| h.action.clone())
    }

    fn apply_slider(&mut self, action: &Action, x: f64) {
        let key = format!("{action:?}");
        let Some((track_x, track_w)) = self.tracks.get(&key).copied() else { return };
        let t = ((x - track_x) / track_w).clamp(0.0, 1.0) as f32;
        match action {
            Action::SliderUiScale => self.config.personalization.ui_scale = 0.5 + t * 1.5,
            Action::SliderBackground => {
                self.config.personalization.transparency.background_transparency = t
            }
            Action::SliderContent => {
                self.config.personalization.transparency.content_transparency = t
            }
            Action::SliderRounding => self.config.personalization.rounding.scale = 0.5 + t * 1.5,
            Action::SliderSizes => self.config.personalization.sizes.scale = 0.5 + t * 1.5,
            Action::SliderFonts => self.config.personalization.fonts.scale = 0.5 + t * 1.5,
            Action::SliderAnimation => self.config.personalization.animation.speed = t * 2.0,
            _ => return,
        }
        self.apply_live();
    }

    fn cycle_color(&mut self, key: &str) {
        const PRESETS: [&str; 8] = [
            "#B1C5FF", "#E0BBDD", "#B5CCBA", "#FFB4AB", "#FFD8E4", "#C0C6DC", "#8D6D8C", "#6076AC",
        ];
        let current = self
            .config
            .personalization
            .colors
            .get(key)
            .cloned()
            .unwrap_or_default();
        let idx = PRESETS
            .iter()
            .position(|p| p.eq_ignore_ascii_case(&current))
            .map(|i| (i + 1) % PRESETS.len())
            .unwrap_or(0);
        self.config
            .personalization
            .colors
            .insert(key.to_string(), PRESETS[idx].to_string());
        self.apply_live();
    }
}

impl Module for Settings {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = theme.clone();
        self.reload();
        let path = pidfile_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, std::process::id().to_string());
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        self.hits.clear();
        self.tracks.clear();
        let w = size.width as f64;
        let h = size.height as f64;

        // NO scrim: the desktop stays visible around the panel.

        // Panel.
        let panel_w = theme.px(980.0).min(w - theme.px(80.0));
        let panel_h = theme.px(660.0).min(h - theme.px(80.0));
        let px = (w - panel_w) / 2.0;
        let py = (h - panel_h) / 2.0;
        let radius = theme.rounding.large as f64;
        fill_rounded(cr, px, py, panel_w, panel_h, radius, theme.colors.layer1_base);
        stroke_rounded(cr, px, py, panel_w, panel_h, radius, 1.0, theme.colors.layer0_border);

        // Header.
        draw_text(
            cr,
            "Configuración del sistema",
            &theme.fonts.family.title,
            theme.fonts.size.huge as f64,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            1.0,
            px + theme.px(24.0),
            py + theme.px(18.0),
            Some(panel_w - theme.px(120.0)),
            true,
        );
        let close_x = px + panel_w - theme.px(44.0);
        let close_y = py + theme.px(16.0);
        fill_rounded(cr, close_x, close_y, theme.px(28.0), theme.px(28.0), theme.px(14.0), theme.colors.layer2_base);
        draw_icon(cr, theme, "close", theme.px(18.0), theme.colors.on_layer2, 1.0, close_x + theme.px(14.0), close_y + theme.px(14.0));
        self.hits.push(Hit { x: close_x, y: close_y, w: theme.px(28.0), h: theme.px(28.0), action: Action::Close });

        // Left navigation rail.
        let nav_w = theme.px(210.0);
        let nav_x = px + theme.px(16.0);
        let mut nav_y = py + theme.px(72.0);
        for page in Page::ALL {
            let selected = page == self.page;
            let bg = if selected { theme.colors.primary_container } else { theme.colors.layer1_base };
            fill_rounded(cr, nav_x, nav_y, nav_w, theme.px(40.0), theme.rounding.small as f64, bg);
            let fg = if selected { theme.colors.on_primary_container } else { theme.colors.on_layer1 };
            draw_icon(cr, theme, page.icon(), theme.px(18.0), fg, 1.0, nav_x + theme.px(22.0), nav_y + theme.px(20.0));
            draw_text(
                cr,
                page.label(),
                &theme.fonts.family.main,
                theme.fonts.size.normal as f64,
                pango::Weight::Medium,
                fg,
                1.0,
                nav_x + theme.px(42.0),
                nav_y + theme.px(10.0),
                Some(nav_w - theme.px(50.0)),
                true,
            );
            self.hits.push(Hit {
                x: nav_x,
                y: nav_y,
                w: nav_w,
                h: theme.px(40.0),
                action: Action::SelectPage(page),
            });
            nav_y += theme.px(46.0);
        }

        // Content area.
        let cx = px + nav_w + theme.px(40.0);
        let cw = panel_w - nav_w - theme.px(64.0);
        let mut cy = py + theme.px(76.0);

        match self.page {
            Page::Personalization => cy = self.draw_personalization(cr, theme, cx, cy, cw),
            Page::General => cy = self.draw_general(cr, theme, cx, cy, cw),
            Page::Bar => cy = self.draw_bar(cr, theme, cx, cy, cw),
            Page::Desktop => cy = self.draw_desktop(cr, theme, cx, cy, cw),
            Page::Interface => cy = self.draw_interface(cr, theme, cx, cy, cw),
            Page::Services => cy = self.draw_services(cr, theme, cx, cy, cw),
            Page::Hyprland => cy = self.draw_hyprland(cr, theme, cx, cy, cw),
            Page::About => cy = self.draw_about(cr, theme, cx, cy, cw),
        }
        let _ = cy;

        // Footer: save button + status.
        let save_w = theme.px(120.0);
        let save_x = px + panel_w - save_w - theme.px(24.0);
        let save_y = py + panel_h - theme.px(52.0);
        fill_rounded(cr, save_x, save_y, save_w, theme.px(36.0), theme.rounding.small as f64, theme.colors.primary);
        let (tw, th) = measure_text("Guardar", &theme.fonts.family.main, theme.fonts.size.normal as f64, pango::Weight::Medium);
        draw_text(
            cr,
            "Guardar",
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Medium,
            theme.colors.on_primary,
            1.0,
            save_x + (save_w - tw) / 2.0,
            save_y + (theme.px(36.0) - th) / 2.0,
            None,
            false,
        );
        self.hits.push(Hit { x: save_x, y: save_y, w: save_w, h: theme.px(36.0), action: Action::Save });

        if !self.status.is_empty() {
            draw_text(
                cr,
                &self.status,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.success,
                1.0,
                px + theme.px(24.0),
                save_y + theme.px(10.0),
                Some(panel_w - theme.px(200.0)),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::PointerPress(b, x, y) => {
                if b != 1 {
                    return Flow::Idle;
                }
                if let Some(action) = self.hit(x, y) {
                    match action {
                        Action::SelectPage(p) => self.page = p,
                        Action::Close => return Flow::Exit,
                        Action::Save => self.save(),
                        Action::ToggleTransparency => {
                            self.config.personalization.transparency.enabled =
                                !self.config.personalization.transparency.enabled;
                            self.apply_live();
                        }
                        Action::ToggleAutomatic => {
                            self.config.personalization.transparency.automatic =
                                !self.config.personalization.transparency.automatic;
                            self.apply_live();
                        }
                        Action::ToggleTint => {
                            self.config.personalization.extra_background_tint =
                                !self.config.personalization.extra_background_tint;
                            self.apply_live();
                        }
                        Action::ToggleAnimation => {
                            self.config.personalization.animation.enabled =
                                !self.config.personalization.animation.enabled;
                            self.apply_live();
                        }
                        Action::CycleColor(key) => self.cycle_color(&key),
                        Action::ToggleBarBackground => {
                            self.config.modules.bar.show_background = !self.config.modules.bar.show_background;
                            self.apply_live();
                        }
                        Action::ToggleDividers => {
                            self.config.modules.bar.show_dividers = !self.config.modules.bar.show_dividers;
                            self.apply_live();
                        }
                        Action::ToggleWorkspaces => {
                            let ws = &mut self.config.modules.bar.workspaces;
                            ws.shown = if ws.shown > 0 { 0 } else { 5 };
                            self.apply_live();
                        }
                        Action::ToggleResourcesCpu => {
                            let r = &mut self.config.modules.bar.resources;
                            r.always_show_cpu = !r.always_show_cpu;
                            self.apply_live();
                        }
                        Action::ToggleResourcesRam => {
                            let r = &mut self.config.modules.bar.resources;
                            r.always_show_ram = !r.always_show_ram;
                            self.apply_live();
                        }
                        Action::ToggleClockDate => {
                            let c = &mut self.config.modules.bar.clock;
                            c.show_date = !c.show_date;
                            self.apply_live();
                        }
                        Action::ToggleStatusIcon(id) => {
                            let icons = &mut self.config.modules.bar.status_icons;
                            if let Some(e) = icons.iter_mut().find(|s| s.id == id) {
                                e.enabled = !e.enabled;
                            } else {
                                icons.push(maple_config::StatusIconConfig { id, enabled: false });
                            }
                            self.apply_live();
                        }
                        Action::ToggleClockSeconds | Action::ToggleClockDateGeneral => {
                            let c = &mut self.config.modules.bar.clock;
                            c.show_date = !c.show_date;
                            self.apply_live();
                        }
                        Action::ToggleWallpaperModule => {
                            self.config.modules.wallpaper.enabled = !self.config.modules.wallpaper.enabled;
                            self.apply_live();
                        }
                        Action::ToggleAnimations => {
                            self.config.personalization.animation.enabled =
                                !self.config.personalization.animation.enabled;
                            self.apply_live();
                        }
                        Action::ToggleNotifications => {
                            self.config.modules.notifications.enabled =
                                !self.config.modules.notifications.enabled;
                            self.apply_live();
                        }
                        Action::ToggleDnd => {
                            self.config.modules.notifications.do_not_disturb =
                                !self.config.modules.notifications.do_not_disturb;
                            self.apply_live();
                        }
                        Action::ToggleUpdates => {
                            self.config.updates.enabled = !self.config.updates.enabled;
                            self.apply_live();
                        }
                        Action::ReloadHyprland => {
                            let _ = std::process::Command::new("hyprctl").arg("reload").output();
                            self.status = "Hyprland recargado".into();
                        }
                        slider => {
                            // Apply immediately so a plain click (no drag)
                            // still moves the slider, then keep dragging.
                            self.apply_slider(&slider, x);
                            self.dragging = Some(slider);
                        }
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, _y) => {
                if let Some(action) = self.dragging.clone() {
                    self.apply_slider(&action, x);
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
            ModuleEvent::Bus(msg) if msg.topic == "settings.toggle" => Flow::Exit,
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------
impl Settings {
    fn draw_personalization(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de interfaz", (self.config.personalization.ui_scale - 0.5) / 1.5, Action::SliderUiScale);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Transparencia activada", self.config.personalization.transparency.enabled, Action::ToggleTransparency);
        cy = self.draw_slider(cr, theme, x, cy, w, "Transparencia del fondo", self.config.personalization.transparency.background_transparency, Action::SliderBackground);
        cy = self.draw_slider(cr, theme, x, cy, w, "Transparencia del contenido", self.config.personalization.transparency.content_transparency, Action::SliderContent);
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de redondeo", (self.config.personalization.rounding.scale - 0.5) / 1.5, Action::SliderRounding);
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de tamaños", (self.config.personalization.sizes.scale - 0.5) / 1.5, Action::SliderSizes);
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de fuentes", (self.config.personalization.fonts.scale - 0.5) / 1.5, Action::SliderFonts);
        cy = self.draw_slider(cr, theme, x, cy, w, "Velocidad de animación", self.config.personalization.animation.speed / 2.0, Action::SliderAnimation);

        // Color swatches.
        let swatches: [(&str, &str); 6] = [
            ("primary", "Primary"),
            ("primaryContainer", "Primary container"),
            ("secondary", "Secondary"),
            ("tertiary", "Tertiary"),
            ("layer0", "Layer 0"),
            ("error", "Error"),
        ];
        let sw = theme.px(56.0);
        let gap = theme.px(12.0);
        let mut sx = x;
        for (key, label) in swatches {
            let color = theme.colors.by_name(key);
            fill_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, color);
            stroke_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, 1.0, theme.colors.outline_variant);
            draw_text(cr, label, &theme.fonts.family.main, theme.fonts.size.smallest as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.85, sx, cy + sw + theme.px(4.0), Some(sw + theme.px(10.0)), true);
            self.hits.push(Hit { x: sx, y: cy, w: sw, h: sw, action: Action::CycleColor(key.to_string()) });
            sx += sw + gap;
        }
        cy + sw + theme.px(30.0)
    }

    fn draw_general(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_toggle(cr, theme, x, cy, w, "Mostrar fecha en el reloj", self.config.modules.bar.clock.show_date, Action::ToggleClockDateGeneral);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Animaciones activadas", self.config.personalization.animation.enabled, Action::ToggleAnimations);
        draw_text(cr, "Idioma: Español (heredado del sistema)", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
        cy + theme.px(30.0)
    }

    fn draw_bar(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_toggle(cr, theme, x, cy, w, "Fondo de la barra", self.config.modules.bar.show_background, Action::ToggleBarBackground);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Divisores entre zonas", self.config.modules.bar.show_dividers, Action::ToggleDividers);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Workspaces", self.config.modules.bar.workspaces.shown > 0, Action::ToggleWorkspaces);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Recursos: CPU", self.config.modules.bar.resources.always_show_cpu, Action::ToggleResourcesCpu);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Recursos: RAM", self.config.modules.bar.resources.always_show_ram, Action::ToggleResourcesRam);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Fecha en el reloj", self.config.modules.bar.clock.show_date, Action::ToggleClockDate);
        for id in ["audio", "microphone", "network", "bluetooth", "battery", "kbLayout"] {
            let enabled = self
                .config
                .modules
                .bar
                .status_icons
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.enabled)
                .unwrap_or(true);
            cy = self.draw_toggle(cr, theme, x, cy, w, &format!("Icono: {id}"), enabled, Action::ToggleStatusIcon(id.to_string()));
        }
        cy
    }

    fn draw_desktop(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_toggle(cr, theme, x, cy, w, "Módulo de fondos activado", self.config.modules.wallpaper.enabled, Action::ToggleWallpaperModule);
        let dir = self
            .config
            .modules
            .wallpaper
            .directory
            .clone()
            .unwrap_or_else(|| "~/Pictures/Wallpapers".into());
        draw_text(cr, &format!("Carpeta de fondos: {dir}"), &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
        cy + theme.px(30.0)
    }

    fn draw_interface(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de interfaz", (self.config.personalization.ui_scale - 0.5) / 1.5, Action::SliderUiScale);
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de fuentes", (self.config.personalization.fonts.scale - 0.5) / 1.5, Action::SliderFonts);
        cy = self.draw_slider(cr, theme, x, cy, w, "Escala de redondeo", (self.config.personalization.rounding.scale - 0.5) / 1.5, Action::SliderRounding);
        let info = format!(
            "fuente: {}  ·  iconos: {}",
            theme.fonts.family.main, theme.fonts.family.icon_material
        );
        draw_text(cr, &info, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
        cy + theme.px(30.0)
    }

    fn draw_services(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_toggle(cr, theme, x, cy, w, "Notificaciones", self.config.modules.notifications.enabled, Action::ToggleNotifications);
        cy = self.draw_toggle(cr, theme, x, cy, w, "No molestar", self.config.modules.notifications.do_not_disturb, Action::ToggleDnd);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Comprobar actualizaciones", self.config.updates.enabled, Action::ToggleUpdates);
        let info = format!(
            "repositorio: {}  ·  canal: {}",
            self.config.updates.repository, self.config.updates.channel
        );
        draw_text(cr, &info, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
        cy + theme.px(30.0)
    }

    fn draw_hyprland(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        // Reload button.
        let bw = theme.px(160.0);
        let bh = theme.px(36.0);
        fill_rounded(cr, x, cy, bw, bh, theme.rounding.small as f64, theme.colors.primary);
        let (tw, th) = measure_text("Recargar Hyprland", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium);
        draw_text(cr, "Recargar Hyprland", &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Medium, theme.colors.on_primary, 1.0, x + (bw - tw) / 2.0, cy + (bh - th) / 2.0, None, false);
        self.hits.push(Hit { x, y: cy, w: bw, h: bh, action: Action::ReloadHyprland });
        cy += bh + theme.px(16.0);

        // Live info from hyprctl.
        if let Ok(out) = std::process::Command::new("hyprctl").args(["version"]).output() {
            let text = String::from_utf8_lossy(&out.stdout);
            let first = text.lines().next().unwrap_or("");
            draw_text(cr, first, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.8, x, cy, Some(w), true);
            cy += theme.px(22.0);
        }
        if let Ok(out) = std::process::Command::new("hyprctl").args(["monitors", "-j"]).output() {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                if let Some(arr) = v.as_array() {
                    for m in arr {
                        let line = format!(
                            "{}: {}x{} @ {}Hz scale {}",
                            m["name"].as_str().unwrap_or("?"),
                            m["width"].as_u64().unwrap_or(0),
                            m["height"].as_u64().unwrap_or(0),
                            m["refreshRate"].as_f64().unwrap_or(0.0),
                            m["scale"].as_f64().unwrap_or(1.0),
                        );
                        draw_text(cr, &line, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
                        cy += theme.px(20.0);
                    }
                }
            }
        }
        cy
    }

    fn draw_about(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        draw_text(cr, "maple-shell", &theme.fonts.family.title, theme.fonts.size.huge as f64, pango::Weight::Bold, theme.colors.primary, 1.0, x, cy, Some(w), true);
        cy += theme.px(34.0);
        let lines = [
            format!("Versión {}", env!("CARGO_PKG_VERSION")),
            "Shell nativo en Rust para Hyprland".to_string(),
            "Render por CPU (wl_shm + cairo/pango), sin Qt ni QML".to_string(),
            "Módulos aislados en procesos independientes".to_string(),
            "Personalización centralizada en config.json".to_string(),
        ];
        for line in lines {
            draw_text(cr, &line, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.8, x, cy, Some(w), true);
            cy += theme.px(22.0);
        }
        cy += theme.px(10.0);
        let stats = format!(
            "{} módulos · {} providers · bus con estado retenido",
            crate::MODULE_COUNT,
            maple_providers::PROVIDER_COUNT
        );
        draw_text(cr, &stats, &theme.fonts.family.main, theme.fonts.size.small as f64, pango::Weight::Normal, theme.colors.on_layer1, 0.6, x, cy, Some(w), true);
        cy + theme.px(24.0)
    }

    // -- widgets ------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        value: bool,
        action: Action,
    ) -> f64 {
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            1.0,
            x,
            y + theme.px(6.0),
            Some(w - theme.px(70.0)),
            true,
        );
        let sw_w = theme.px(48.0);
        let sw_h = theme.px(26.0);
        let sx = x + w - sw_w;
        let sy = y + theme.px(2.0);
        let bg = if value { theme.colors.primary } else { theme.colors.layer2_base };
        fill_rounded(cr, sx, sy, sw_w, sw_h, sw_h / 2.0, bg);
        let knob = theme.px(20.0);
        let kx = if value { sx + sw_w - knob - theme.px(3.0) } else { sx + theme.px(3.0) };
        fill_rounded(cr, kx, sy + theme.px(3.0), knob, knob, knob / 2.0, theme.colors.on_primary);
        self.hits.push(Hit { x: sx, y: sy, w: sw_w, h: sw_h, action });
        y + theme.px(44.0)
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
        value: f32,
        action: Action,
    ) -> f64 {
        let v = value.clamp(0.0, 1.0);
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.normal as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            1.0,
            x,
            y,
            Some(w - theme.px(80.0)),
            true,
        );
        // Show the real value, not the normalized slider position: a scale of
        // 1.0 sits at 33% of the track but must read "1.00x".
        let display = match action {
            Action::SliderUiScale
            | Action::SliderRounding
            | Action::SliderSizes
            | Action::SliderFonts => format!("{:.2}x", 0.5 + v * 1.5),
            Action::SliderAnimation => format!("{:.2}x", v * 2.0),
            _ => format!("{:.0}%", v * 100.0),
        };
        let (pw, _) = measure_text(&display, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Medium);
        draw_text(
            cr,
            &display,
            &theme.fonts.family.numbers,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            0.8,
            x + w - pw,
            y + theme.px(2.0),
            None,
            false,
        );
        let track_y = y + theme.px(30.0);
        let track_h = theme.px(8.0);
        fill_rounded(cr, x, track_y, w, track_h, track_h / 2.0, theme.colors.layer2_base);
        fill_rounded(cr, x, track_y, w * v as f64, track_h, track_h / 2.0, theme.colors.primary);
        let knob = theme.px(18.0);
        let kx = x + w * v as f64 - knob / 2.0;
        fill_rounded(cr, kx, track_y + track_h / 2.0 - knob / 2.0, knob, knob, knob / 2.0, theme.colors.primary);
        // Record the track geometry keyed by action so the drag maps correctly.
        self.hits.push(Hit { x, y: track_y - theme.px(8.0), w, h: track_h + theme.px(16.0), action: action.clone() });
        self.tracks.insert(format!("{action:?}"), (x, w));
        y + theme.px(62.0)
    }
}
