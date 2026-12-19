//! Media controls module: floating player card with album art, title, artist,
//! transport controls and a progress bar. Painted with the shared theme.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, paint_progress};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-media",
        Layer::Overlay,
        Anchor::TOP | Anchor::RIGHT,
    )
    .size(Some(440), Some(160))
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    .topics(&["media.", "theme."])
}

#[derive(Debug, Clone, Default)]
struct MediaState {
    active: bool,
    playing: bool,
    title: String,
    artist: String,
    album: String,
    position: f64,
    length: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    Prev,
    PlayPause,
    Next,
}

pub struct MediaControls {
    state: MediaState,
    hits: Vec<(f64, f64, f64, f64, Hit)>,
    hovered: Option<Hit>,
}

impl MediaControls {
    pub fn new() -> Self {
        MediaControls { state: MediaState::default(), hits: Vec::new(), hovered: None }
    }
}

impl Module for MediaControls {
    /// Hidden (click-through) when no player is active.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.state.active {
            InputRegion::Full
        } else {
            InputRegion::Empty
        }
    }

    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("media");
        self.hits.clear();
        if !self.state.active {
            return;
        }

        let w = size.width as f64;
        let h = size.height as f64;
        let radius = theme.rounding.normal as f64;

        // Card.
        fill_rounded(cr, 0.0, 0.0, w, h, radius, theme.colors.layer1);

        // Album art placeholder (rounded square on the left).
        let art = h - theme.px(24.0);
        let art_x = theme.px(12.0);
        let art_y = theme.px(12.0);
        fill_rounded(
            cr,
            art_x,
            art_y,
            art,
            art,
            theme.rounding.small as f64,
            theme.colors.primary_container,
        );
        draw_icon(
            cr,
            theme,
            "album",
            art * 0.4,
            theme.colors.on_primary_container,
            0.8,
            art_x + art / 2.0,
            art_y + art / 2.0,
        );

        // Text block.
        let text_x = art_x + art + theme.px(14.0);
        let text_w = w - text_x - theme.px(14.0);
        draw_text(
            cr,
            if self.state.title.is_empty() { "Sin reproducción" } else { &self.state.title },
            &theme.fonts.family.title,
            theme.fonts.size.normal as f64,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            1.0,
            text_x,
            theme.px(14.0),
            Some(text_w),
            true,
        );
        draw_text(
            cr,
            &self.state.artist,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.75,
            text_x,
            theme.px(38.0),
            Some(text_w),
            true,
        );

        // Progress bar.
        let bar_y = theme.px(64.0);
        let bar_w = text_w;
        let progress = if self.state.length > 0.0 {
            (self.state.position / self.state.length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        paint_progress(cr, theme, text_x, bar_y, bar_w, theme.px(4.0), theme.px(2.0), progress);

        // Transport controls, centered under the text.
        let btn = theme.px(34.0);
        let gap = theme.px(10.0);
        let total = btn * 3.0 + gap * 2.0;
        let mut bx = text_x + (bar_w - total) / 2.0;
        let by = h - btn - theme.px(14.0);

        let controls: [(Hit, &str); 3] = [
            (Hit::Prev, "skip_previous"),
            (Hit::PlayPause, if self.state.playing { "pause" } else { "play_arrow" }),
            (Hit::Next, "skip_next"),
        ];
        for (hit, icon) in controls {
            let hovered = self.hovered == Some(hit);
            let bg = if hovered { theme.colors.layer2_hover } else { theme.colors.layer2 };
            fill_rounded(cr, bx, by, btn, btn, btn / 2.0, bg);
            draw_icon(
                cr,
                theme,
                icon,
                btn * 0.55,
                theme.colors.on_layer2,
                1.0,
                bx + btn / 2.0,
                by + btn / 2.0,
            );
            self.hits.push((bx, by, btn, btn, hit));
            bx += btn + gap;
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "media.state" => {
                self.state.active = msg.payload["active"].as_bool().unwrap_or(false);
                self.state.playing = msg.payload["playing"].as_bool().unwrap_or(false);
                self.state.title = msg.payload["title"].as_str().unwrap_or("").to_string();
                self.state.artist = msg.payload["artist"].as_str().unwrap_or("").to_string();
                self.state.album = msg.payload["album"].as_str().unwrap_or("").to_string();
                self.state.position = msg.payload["position"].as_f64().unwrap_or(0.0);
                self.state.length = msg.payload["length"].as_f64().unwrap_or(0.0);
                Flow::Redraw
            }
            ModuleEvent::PointerMove(x, y) => {
                let hit = self
                    .hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .map(|(_, _, _, _, h)| *h);
                if hit != self.hovered {
                    self.hovered = hit;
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
            ModuleEvent::PointerPress(1, x, y) => {
                let hit = self
                    .hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .map(|(_, _, _, _, h)| *h);
                match hit {
                    Some(Hit::PlayPause) => maple_providers::media::play_pause(),
                    Some(Hit::Next) => maple_providers::media::next(),
                    Some(Hit::Prev) => maple_providers::media::previous(),
                    None => {}
                }
                Flow::Redraw
            }
            ModuleEvent::Key(keysym, _) => {
                if keysym == smithay_client_toolkit::seat::keyboard::Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

/// Keep `measure_text` imported for future layout work.
#[allow(dead_code)]
fn _keep(cr: &Context, theme: &Theme) {
    let _ = measure_text("x", &theme.fonts.family.main, 10.0, pango::Weight::Normal);
    let _ = cr;
}
