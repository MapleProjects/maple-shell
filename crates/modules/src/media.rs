//! Media controls: a TEMPORARY card that appears centred at the top of the
//! screen when a track starts, shows the album art, title and artist, and
//! fades away after a few seconds.
//!
//! Behaviour:
//!   * Normal desktop: a slim card centred horizontally at the top, with the
//!     album art, the track and the transport controls. It hides itself after
//!     `VISIBLE_MS` and comes back whenever the track changes.
//!   * Fullscreen (a game owns the screen): only a thin strip with the track
//!     name, no controls, no art, and it fades out faster. Nothing else is
//!     drawn so the game is never covered for long.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, paint_progress};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

/// Design width of the card.
const CARD_W: f64 = 340.0;
/// Design height of the card (slim: art + two text lines).
const CARD_H: f64 = 72.0;
/// Design height of the fullscreen strip.
const STRIP_H: f64 = 28.0;
/// How long the card stays visible after a track change.
const VISIBLE_MS: u64 = 5000;
/// How long the fullscreen strip stays visible.
const STRIP_MS: u64 = 3000;
/// Fade-out duration.
const FADE_MS: u64 = 400;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-media",
        // Overlay so it can sit above normal windows, but it is small and
        // temporary: it never reserves space.
        Layer::Overlay,
        Anchor::TOP,
    )
    .size(Some(CARD_W as u32), Some(CARD_H as u32))
    .keyboard(KeyboardInteractivity::None)
    .exclusive_zone(-1)
    // A little breathing room from the top edge.
    .margin(12, 0, 0, 0)
    .tick(std::time::Duration::from_millis(100))
    .topics(&["media.", "theme.", "hyprland.fullscreen"])
}

#[derive(Debug, Clone, Default)]
struct MediaState {
    active: bool,
    playing: bool,
    title: String,
    artist: String,
    album: String,
    /// Album art URL from MPRIS (`file://…` or `http…`).
    art: String,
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
    /// When the card became visible (track change or first appearance).
    shown_at: Option<std::time::Instant>,
    /// Last track seen, to detect a change and re-show the card.
    last_track: String,
    /// A fullscreen window owns the screen: draw only the thin strip.
    fullscreen: bool,
    /// Decoded album art, cached by URL.
    art_cache: Option<(String, cairo::ImageSurface)>,
}

impl MediaControls {
    pub fn new() -> Self {
        MediaControls {
            state: MediaState::default(),
            hits: Vec::new(),
            hovered: None,
            shown_at: None,
            last_track: String::new(),
            fullscreen: false,
            art_cache: None,
        }
    }

    /// How long the card should stay visible for the current mode.
    fn visible_ms(&self) -> u64 {
        if self.fullscreen {
            STRIP_MS
        } else {
            VISIBLE_MS
        }
    }

    /// 0..=1 opacity for the card, fading out at the end of its lifetime.
    fn opacity(&self) -> f64 {
        let Some(t0) = self.shown_at else { return 0.0 };
        let elapsed = t0.elapsed().as_millis() as u64;
        let total = self.visible_ms();
        if elapsed >= total {
            return 0.0;
        }
        let remaining = total - elapsed;
        if remaining >= FADE_MS {
            1.0
        } else {
            remaining as f64 / FADE_MS as f64
        }
    }

    /// Load the album art for `url`, caching the decoded surface.
    ///
    /// MPRIS gives a `file://` URL for local art and `http(s)://` for streamed
    /// art. Only local files are loaded: fetching over the network from the
    /// render path would block the compositor.
    fn album_art(&mut self, url: &str) -> Option<&cairo::ImageSurface> {
        if url.is_empty() {
            return None;
        }
        let hit = matches!(&self.art_cache, Some((cached, _)) if cached == url);
        if !hit {
            let path = url.strip_prefix("file://").unwrap_or(url);
            if path.starts_with("http") {
                return None;
            }
            let mut file = std::fs::File::open(path).ok()?;
            let surface = cairo::ImageSurface::create_from_png(&mut file).ok()?;
            self.art_cache = Some((url.to_string(), surface));
        }
        self.art_cache.as_ref().map(|(_, s)| s)
    }
}

impl Module for MediaControls {
    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {}

    /// The surface follows the mode: a slim card normally, a thin strip in
    /// fullscreen.
    fn surface_size(&self, theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        let (w, h) = if self.fullscreen {
            (theme.px(CARD_W * 0.8), theme.px(STRIP_H))
        } else {
            (theme.px(CARD_W), theme.px(CARD_H))
        };
        Some((Some(w.round().max(1.0) as u32), Some(h.round().max(1.0) as u32), -1))
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let theme = &theme.for_component("media");
        self.hits.clear();

        // Nothing playing, or the card already faded out: paint nothing.
        let alpha = self.opacity();
        if !self.state.active || alpha <= 0.0 {
            return;
        }

        let w = size.width as f64;
        let h = size.height as f64;
        // Fade by scaling the colours' alpha instead of compositing a cairo
        // group: pango text drawn inside a group did not render in this
        // runtime, which is why the fallback icon and the labels vanished.
        let fade = |c: maple_theme::Rgba| c.with_alpha(c.a * alpha as f32);

        if self.fullscreen {
            // Thin strip: track name only, no controls, no art.
            let strip = theme.colors.layer2;
            fill_rounded(
                cr,
                0.0,
                0.0,
                w,
                h,
                h / 2.0,
                strip.with_alpha((strip.a * alpha as f32).max(0.92 * alpha as f32)),
            );
            let label = if self.state.artist.is_empty() {
                self.state.title.clone()
            } else {
                format!("{} — {}", self.state.title, self.state.artist)
            };
            let (tw, th) = measure_text(
                &label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
            );
            draw_text(
                cr,
                &label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                fade(theme.colors.on_layer2),
                1.0,
                (w - tw) / 2.0,
                (h - th) / 2.0,
                Some(w - theme.px(20.0)),
                true,
            );
        } else {
            // Slim card: art on the left, two text lines, controls on the right.
            let radius = theme.rounding.normal as f64;
            // A temporary overlay must stay readable over any wallpaper, so it
            // keeps a legibility floor instead of inheriting the user's
            // content transparency verbatim.
            let base = theme.colors.layer2;
            let bg = base.with_alpha((base.a * alpha as f32).max(0.92 * alpha as f32));
            // Same shadow and edge as every other floating surface.
            maple_core::render::paint_shadow(cr, theme, 0.0, 0.0, w, h, radius, theme.px(8.0));
            fill_rounded(cr, 0.0, 0.0, w, h, radius, bg);
            maple_core::render::paint_card_border(cr, theme, 0.0, 0.0, w, h, radius);

            let art_size = h - theme.px(16.0);
            let art_x = theme.px(8.0);
            let art_y = theme.px(8.0);
            let art_r = theme.rounding.small as f64;

            // Real album art when available, placeholder otherwise.
            let mut drew_art = false;
            if let Some(surface) = self.album_art(&self.state.art.clone()) {
                let (iw, ih) = (surface.width() as f64, surface.height() as f64);
                if iw > 0.0 && ih > 0.0 {
                    let scale = (art_size / iw).min(art_size / ih);
                    let dw = iw * scale;
                    let dh = ih * scale;
                    cr.save().ok();
                    // Clip to the rounded square so the art never bleeds out.
                    maple_core::render::rounded_rect(
                        cr,
                        art_x,
                        art_y,
                        art_size,
                        art_size,
                        art_r,
                        art_r,
                        art_r,
                        art_r,
                    );
                    cr.clip();
                    cr.translate(
                        art_x + (art_size - dw) / 2.0,
                        art_y + (art_size - dh) / 2.0,
                    );
                    cr.scale(scale, scale);
                    cr.set_source_surface(surface, 0.0, 0.0).ok();
                    let _ = cr.paint();
                    cr.restore().ok();
                    drew_art = true;
                }
            }
            if !drew_art {
                fill_rounded(
                    cr,
                    art_x,
                    art_y,
                    art_size,
                    art_size,
                    art_r,
                    fade(theme.colors.primary_container),
                );
                draw_icon(
                    cr,
                    theme,
                    "album",
                    art_size * 0.45,
                    theme.colors.on_primary_container,
                    0.85 * alpha,
                    art_x + art_size / 2.0,
                    art_y + art_size / 2.0,
                );
            }

            // Text block.
            let text_x = art_x + art_size + theme.px(10.0);
            // Reserve room for the three transport buttons on the right.
            let controls_w = theme.px(3.0 * 26.0 + 2.0 * 4.0 + 8.0);
            let text_w = (w - text_x - controls_w - theme.px(8.0)).max(theme.px(60.0));
            draw_text(
                cr,
                if self.state.title.is_empty() {
                    "Sin reproducción"
                } else {
                    &self.state.title
                },
                &theme.fonts.family.title,
                theme.fonts.size.small as f64,
                pango::Weight::Bold,
                fade(theme.colors.on_layer1),
                1.0,
                text_x,
                theme.px(12.0),
                Some(text_w),
                true,
            );
            draw_text(
                cr,
                &self.state.artist,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                fade(theme.colors.on_layer1),
                0.7,
                text_x,
                theme.px(30.0),
                Some(text_w),
                true,
            );

            // Thin progress line under the text.
            let progress = if self.state.length > 0.0 {
                (self.state.position / self.state.length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            paint_progress(
                cr,
                theme,
                text_x,
                theme.px(48.0),
                text_w,
                theme.px(3.0),
                theme.px(1.5),
                progress,
            );

            // Transport controls on the right, vertically centred.
            let btn = theme.px(26.0);
            let gap = theme.px(4.0);
            let total = btn * 3.0 + gap * 2.0;
            let mut bx = w - total - theme.px(8.0);
            let by = (h - btn) / 2.0;
            let controls: [(Hit, &str); 3] = [
                (Hit::Prev, "skip_previous"),
                (Hit::PlayPause, if self.state.playing { "pause" } else { "play_arrow" }),
                (Hit::Next, "skip_next"),
            ];
            for (hit, icon) in controls {
                let hovered = self.hovered == Some(hit);
                if hovered {
                    fill_rounded(cr, bx, by, btn, btn, btn / 2.0, fade(theme.colors.layer2_hover));
                }
                draw_icon(
                    cr,
                    theme,
                    icon,
                    btn * 0.6,
                    theme.colors.on_layer1,
                    alpha,
                    bx + btn / 2.0,
                    by + btn / 2.0,
                );
                self.hits.push((bx, by, btn, btn, hit));
                bx += btn + gap;
            }
        }

    }

    /// Only the card's own area accepts input, and only while it is visible.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.fullscreen || self.opacity() <= 0.0 {
            InputRegion::Empty
        } else {
            InputRegion::Full
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "media.state" => {
                let was_active = self.state.active;
                self.state.active = msg.payload["active"].as_bool().unwrap_or(false);
                self.state.playing = msg.payload["playing"].as_bool().unwrap_or(false);
                self.state.title = msg.payload["title"].as_str().unwrap_or("").to_string();
                self.state.artist = msg.payload["artist"].as_str().unwrap_or("").to_string();
                self.state.album = msg.payload["album"].as_str().unwrap_or("").to_string();
                self.state.art = msg.payload["art"].as_str().unwrap_or("").to_string();
                self.state.position = msg.payload["position"].as_f64().unwrap_or(0.0);
                self.state.length = msg.payload["length"].as_f64().unwrap_or(0.0);

                // Re-show the card when the track changes or playback starts.
                let track = format!("{}|{}", self.state.title, self.state.artist);
                if self.state.active && (track != self.last_track || !was_active) {
                    self.last_track = track;
                    self.shown_at = Some(std::time::Instant::now());
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "hyprland.fullscreen" => {
                let fs = msg.payload["active"].as_bool().unwrap_or(false);
                if fs != self.fullscreen {
                    self.fullscreen = fs;
                    // Re-show in the new mode so the user sees the change.
                    if self.state.active {
                        self.shown_at = Some(std::time::Instant::now());
                    }
                    // The surface size depends on the mode (card vs strip), so
                    // the layer surface has to be resized before painting.
                    return Flow::Resize;
                }
                Flow::Idle
            }
            ModuleEvent::Tick => {
                // Repaint while the card is fading so the alpha animates, and
                // once more when it disappears.
                if self.state.active && self.shown_at.is_some() {
                    return Flow::Redraw;
                }
                Flow::Idle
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
                // Interacting keeps the card up a little longer.
                self.shown_at = Some(std::time::Instant::now());
                Flow::Redraw
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_slim_and_centred() {
        // The card used to be 440x160 anchored top-right. It must be a slim
        // strip centred at the top.
        assert!(CARD_H <= 80.0, "card is not slim: {CARD_H}");
        assert!(CARD_W <= 360.0, "card is too wide: {CARD_W}");
        let spec = spec();
        assert_eq!(spec.anchors, Anchor::TOP, "card must be centred at the top");
    }

    #[test]
    fn opacity_fades_out_after_the_timeout() {
        let mut m = MediaControls::new();
        // Never shown: invisible.
        assert_eq!(m.opacity(), 0.0);
        // Just shown: fully opaque.
        m.shown_at = Some(std::time::Instant::now());
        assert!(m.opacity() > 0.9);
        // Past the timeout: invisible again.
        m.shown_at = Some(std::time::Instant::now() - std::time::Duration::from_millis(VISIBLE_MS + 100));
        assert_eq!(m.opacity(), 0.0);
    }

    #[test]
    fn fullscreen_uses_a_shorter_timeout_and_no_controls() {
        let mut m = MediaControls::new();
        let normal = m.visible_ms();
        m.fullscreen = true;
        assert!(m.visible_ms() < normal, "fullscreen strip must fade sooner");
        // No input in fullscreen: the game keeps every click.
        assert!(matches!(m.input_region(&Theme::default(), SurfaceSize::default()), InputRegion::Empty));
    }
}
