//! OSD module: on-screen display for volume/brightness, painted with the
//! shared theme tokens.

use maple_core::render::{draw_text, fill_rounded, paint_progress};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub struct Osd {
    #[allow(dead_code)]
    config: maple_config::OsdConfig,
    label: String,
    value: f64,
    visible: bool,
    /// When the OSD was last shown, so it can hide itself.
    shown_at: Option<std::time::Instant>,
}

impl Osd {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.osd)
            .unwrap_or_default();
        Osd {
            config,
            label: String::new(),
            value: 0.0,
            visible: false,
            shown_at: None,
        }
    }
}

/// How long the OSD stays on screen after the last change.
const OSD_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1200);


/// Static surface description for this module.
pub fn spec() -> maple_core::Spec {
    let (w, h) = (Some(180), Some(48));
    let mut s = maple_core::Spec::new("maple-osd", Layer::Overlay, Anchor::BOTTOM)
        .size(w, h)
        .keyboard(KeyboardInteractivity::None)
        .exclusive_zone(-1)
        // 100 ms tick: the OSD hides itself after OSD_TIMEOUT. Without a tick
        // nothing ever published `osd.hide`, so the bar stayed on screen
        // forever after the first volume key press.
        .tick(std::time::Duration::from_millis(100))
        // Without this the OSD never repaints when the theme changes.
        .topics(&["theme.", "osd."]);
    if let Some(d) = None {
        s = s.tick(d);
    }
    s
}

impl Module for Osd {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    /// The OSD is click-through while hidden.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.visible {
            InputRegion::Full
        } else {
            InputRegion::Empty
        }
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("osd");
        if !self.visible {
            return;
        }
        let w = size.width as f64;
        let h = size.height as f64;
        let radius = theme.rounding.normal as f64;
        fill_rounded(cr, 0.0, 0.0, w, h, radius, theme.colors.layer2);
        draw_text(
            cr,
            &self.label,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer2,
            1.0,
            12.0,
            6.0,
            Some(w - 24.0),
            true,
        );
        paint_progress(
            cr,
            theme,
            12.0,
            h - 16.0,
            w - 24.0,
            6.0,
            3.0,
            self.value,
        );
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "osd.show" => {
                self.label = msg.payload["label"].as_str().unwrap_or("").to_string();
                self.value = msg.payload["value"].as_f64().unwrap_or(0.0);
                self.visible = true;
                // Restart the hide timer: a repeating volume key keeps the OSD
                // up while it is being pressed.
                self.shown_at = Some(std::time::Instant::now());
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "osd.hide" => {
                self.visible = false;
                self.shown_at = None;
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                if self.visible {
                    if let Some(t) = self.shown_at {
                        if t.elapsed() >= OSD_TIMEOUT {
                            self.visible = false;
                            self.shown_at = None;
                            return Flow::Redraw;
                        }
                    }
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
