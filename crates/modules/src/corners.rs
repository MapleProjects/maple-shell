//! Screen corners module: invisible hot zones in the four corners that trigger
//! actions (overview, sidebar, session menu) when the pointer rests there.

use maple_core::render::{fill_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::time::{Duration, Instant};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-corners",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::None)
    .exclusive_zone(-1)
    // The corner hot zones must exist on every screen, not only on one.
    .multi_output(true)
    .tick(Duration::from_millis(100))
    .topics(&["corners.", "theme."])
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub struct ScreenCorners {
    /// Size of the hot zone in logical pixels.
    zone: f64,
    /// Which corner the pointer is currently in, and since when.
    active: Option<(Corner, Instant)>,
    /// Corner currently hovered (for the visual hint).
    hovered: Option<Corner>,
    /// Delay before the action fires.
    delay: Duration,
    /// Last pointer position seen, so a corner only fires when the pointer is
    /// RESTING there instead of merely passing through.
    last_pos: Option<(f64, f64)>,
    /// When the pointer last moved. A corner fires only after the pointer has
    /// been still for `delay`.
    last_move: Option<Instant>,
    /// Size of the surface the pointer events arrive on. With one surface per
    /// output this is the size of THAT screen, so the corner test no longer
    /// needs to guess the primary monitor with `hyprctl`.
    surface: (f64, f64),
}

impl ScreenCorners {
    pub fn new() -> Self {
        ScreenCorners {
            zone: 8.0,
            active: None,
            hovered: None,
            // 300 ms was too eager: moving the pointer across the bottom-right
            // corner on the way to something else fired `settings.toggle` and
            // closed the settings panel mid-use. The corner now also requires
            // the pointer to be STILL (see `last_move`), so a pass-through
            // never triggers it.
            delay: Duration::from_millis(600),
            last_pos: None,
            last_move: None,
            surface: (1920.0, 1080.0),
        }
    }

    fn corner_at(&self, x: f64, y: f64, w: f64, h: f64) -> Option<Corner> {
        let z = self.zone;
        if x <= z && y <= z {
            Some(Corner::TopLeft)
        } else if x >= w - z && y <= z {
            Some(Corner::TopRight)
        } else if x <= z && y >= h - z {
            Some(Corner::BottomLeft)
        } else if x >= w - z && y >= h - z {
            Some(Corner::BottomRight)
        } else {
            None
        }
    }

    fn fire(&self, corner: Corner) {
        let msg = match corner {
            Corner::TopLeft => "overview.toggle",
            Corner::TopRight => "sidedock.toggle",
            Corner::BottomLeft => "session.toggle",
            Corner::BottomRight => "settings.toggle",
        };
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(msg, serde_json::json!({})));
        }
    }
}

impl Module for ScreenCorners {
    /// The corners are invisible: only the hot zones accept input.
    fn input_region(&self, _theme: &Theme, size: SurfaceSize) -> InputRegion {
        let z = self.zone as i32;
        let w = size.width as i32;
        let h = size.height as i32;
        InputRegion::Rects(vec![
            (0, 0, z, z),
            (w - z, 0, z, z),
            (0, h - z, z, z),
            (w - z, h - z, z, z),
        ])
    }

    fn init(&mut self, _theme: &Theme, size: SurfaceSize) {
        self.surface = (size.width as f64, size.height as f64);
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // Subtle visual hint while hovering a corner.
        let Some(corner) = self.hovered else { return };
        let w = size.width as f64;
        let h = size.height as f64;
        let r = theme.px(48.0);
        let (x, y) = match corner {
            Corner::TopLeft => (0.0, 0.0),
            Corner::TopRight => (w - r, 0.0),
            Corner::BottomLeft => (0.0, h - r),
            Corner::BottomRight => (w - r, h - r),
        };
        fill_rounded(cr, x, y, r, r, r / 2.0, theme.colors.primary.transparentize(0.7));
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::PointerMove(x, y) => {
                // The surface is full-screen, so its own size is the screen size.
                let (w, h) = self.surface;
                let corner = self.corner_at(x, y, w, h);
                // Any movement resets the rest timer: a corner only fires when
                // the pointer has been STILL inside it for `delay`.
                let moved = self
                    .last_pos
                    .map(|(px, py)| (px - x).abs() > 0.5 || (py - y).abs() > 0.5)
                    .unwrap_or(true);
                if moved {
                    self.last_pos = Some((x, y));
                    self.last_move = Some(Instant::now());
                }
                if corner != self.hovered {
                    self.hovered = corner;
                    self.active = corner.map(|c| (c, Instant::now()));
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    self.active = None;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::Tick => {
                if let Some((corner, since)) = self.active {
                    // Fire only when the pointer has been resting in the corner
                    // for `delay`: a pass-through must not trigger the action.
                    let resting = self
                        .last_move
                        .map(|t| t.elapsed() >= self.delay)
                        .unwrap_or(false);
                    if since.elapsed() >= self.delay && resting {
                        self.fire(corner);
                        self.active = None;
                    }
                }
                Flow::Idle
            }
            ModuleEvent::Configure(size) => {
                self.surface = (size.width as f64, size.height as f64);
                Flow::Redraw
            }
            ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}
