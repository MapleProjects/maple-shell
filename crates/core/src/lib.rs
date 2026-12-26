//! `maple-core` — the shared Wayland runtime for every maple-shell module.
//!
//! Provides a reusable `wlr-layer-shell` + `wl_shm` + cairo/pango surface
//! driver ([`LayerApp`]) that modules implement via the [`Module`] trait. The
//! runtime handles buffer allocation, damage tracking, output scale, keyboard
//! and pointer events, and re-renders only when the module marks itself dirty.

pub mod anim;
pub mod appicon;
pub mod render;

use anyhow::Result;
use maple_theme::Theme;
use pangocairo::cairo::{Context, Format, ImageSurface};
use smithay_client_toolkit::reexports::calloop::channel::{self, Sender};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::time::Duration;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use smithay_client_toolkit::globals::GlobalData;
use wayland_client::{Connection, QueueHandle};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};

/// Geometry of the surface in logical pixels.
#[derive(Debug, Clone, Copy, Default)]
pub struct SurfaceSize {
    pub width: u32,
    pub height: u32,
    pub scale: i32,
    /// Name of the Wayland output this surface lives on (e.g. `eDP-1`).
    /// Empty for single-output modules, which the compositor places itself.
    pub output: OutputName,
}

impl SurfaceSize {
    /// Name of the output this surface is bound to, or `""` when the module
    /// runs on a single compositor-chosen output.
    pub fn output_name(&self) -> &str {
        self.output.as_str()
    }
}

/// Fixed-size output name so [`SurfaceSize`] stays `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct OutputName {
    buf: [u8; 32],
    len: u8,
}

impl Default for OutputName {
    fn default() -> Self {
        OutputName { buf: [0; 32], len: 0 }
    }
}

impl OutputName {
    pub fn new(s: &str) -> Self {
        let mut buf = [0u8; 32];
        let bytes = s.as_bytes();
        let n = bytes.len().min(32);
        buf[..n].copy_from_slice(&bytes[..n]);
        OutputName { buf, len: n as u8 }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

/// Static description of a module's surface. Passed to [`LayerApp::new`].
#[derive(Debug, Clone)]
pub struct Spec {
    pub name: &'static str,
    pub layer: Layer,
    pub anchors: Anchor,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub keyboard: KeyboardInteractivity,
    pub exclusive_zone: i32,
    pub tick: Option<Duration>,
    /// Topic prefixes to subscribe on the IPC bus. Empty = all topics.
    pub bus_topics: Vec<String>,
    /// Layer-shell margins (top, right, bottom, left) in logical pixels.
    pub margin: (i32, i32, i32, i32),
    /// When true the runtime creates one layer surface per connected output
    /// (bar, dock, corners, background…) instead of a single surface that the
    /// compositor pins to whichever screen it prefers. Popups leave this off
    /// so they open on the focused monitor only.
    pub multi_output: bool,
}

impl Spec {
    pub fn new(name: &'static str, layer: Layer, anchors: Anchor) -> Self {
        Spec {
            name,
            layer,
            anchors,
            width: None,
            height: None,
            keyboard: KeyboardInteractivity::None,
            exclusive_zone: 0,
            tick: None,
            bus_topics: Vec::new(),
            margin: (0, 0, 0, 0),
            multi_output: false,
        }
    }

    /// Set the layer-shell margins (top, right, bottom, left).
    pub fn margin(mut self, top: i32, right: i32, bottom: i32, left: i32) -> Self {
        self.margin = (top, right, bottom, left);
        self
    }
    pub fn topics(mut self, topics: &[&str]) -> Self {
        self.bus_topics = topics.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn size(mut self, w: Option<u32>, h: Option<u32>) -> Self {
        self.width = w;
        self.height = h;
        self
    }
    pub fn keyboard(mut self, k: KeyboardInteractivity) -> Self {
        self.keyboard = k;
        self
    }
    pub fn exclusive_zone(mut self, z: i32) -> Self {
        self.exclusive_zone = z;
        self
    }
    pub fn tick(mut self, d: Duration) -> Self {
        self.tick = Some(d);
        self
    }

    /// Create one surface per connected output.
    pub fn multi_output(mut self, on: bool) -> Self {
        self.multi_output = on;
        self
    }
}

/// Events delivered to a module.
pub enum ModuleEvent {
    /// The surface was configured with a new size; redraw.
    Configure(SurfaceSize),
    /// A key was pressed (only if the module requested keyboard interactivity).
    Key(Keysym, Modifiers),
    /// Pointer moved to logical coordinates.
    PointerMove(f64, f64),
    /// Pointer button pressed (1 = left, 2 = middle, 3 = right).
    PointerPress(u32, f64, f64),
    /// Pointer button released.
    PointerRelease(u32, f64, f64),
    /// Pointer left the surface.
    PointerLeave,
    /// Keyboard focus left the surface: the user interacted with something
    /// else. Popup-like modules close themselves on this.
    FocusLost,
    /// Scroll wheel: positive = up, negative = down.
    Scroll(f64),
    /// A message arrived from the IPC bus.
    Bus(maple_ipc::Message),
    /// The theme changed (config reload); rebuild tokens and redraw.
    ThemeChanged(Theme),
    /// Periodic tick for animations/clock.
    Tick,
    /// Animation progress 0..1 for the surface fade-in.
    AnimTick(f32),
    /// Which output the pointer is currently over. Emitted before the pointer
    /// events of that surface so multi-output modules can scope hover state to
    /// the screen the mouse is actually on.
    PointerOutput(OutputName),
}

/// Which part of the surface accepts pointer input. Anything outside the
/// region is transparent to the mouse, so an empty popup never steals clicks
/// from the windows underneath.
#[derive(Debug, Clone, Default)]
pub enum InputRegion {
    /// The whole surface accepts input (default).
    #[default]
    Full,
    /// Nothing accepts input: the surface is click-through.
    Empty,
    /// Only these rectangles (logical pixels) accept input.
    Rects(Vec<(i32, i32, i32, i32)>),
}

/// What a module wants the runtime to do after handling an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Keep running, no redraw needed.
    Idle,
    /// Keep running and redraw the surface.
    Redraw,
    /// Re-apply the surface geometry (size and exclusive zone) and redraw.
    ///
    /// Modules whose surface grows and shrinks at runtime (the right dock
    /// widening to reveal a popover) return this instead of `Redraw`: the
    /// layer surface has to be resized with the compositor before the new
    /// pixels mean anything, and `apply_geometry` is the only place that
    /// talks to it.
    Resize,
    /// Exit the module process.
    Exit,
}

/// Implemented by every UI module (bar, dock, notifications, osd, ...).
pub trait Module {
    /// Called once after the surface is configured and the theme is loaded.
    fn init(&mut self, theme: &Theme, size: SurfaceSize);

    /// Optional theme-dependent surface geometry: `(width, height, exclusive_zone)`.
    /// Returning `Some` overrides the static [`Spec`] values, which lets a
    /// module resize itself when the user changes the UI scale. The runtime
    /// re-applies it on every `theme.changed` event.
    fn surface_size(&self, _theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        None
    }

    /// Per-output variant of [`Module::surface_size`]. Multi-output modules
    /// override this when the geometry depends on the screen (for example the
    /// bar releases its exclusive zone only on the monitor that owns a
    /// fullscreen window). Defaults to the output-agnostic value.
    fn surface_size_for(
        &self,
        theme: &Theme,
        _output: &str,
    ) -> Option<(Option<u32>, Option<u32>, i32)> {
        self.surface_size(theme)
    }

    /// Paint the module. `cr` is already scaled to logical pixels.
    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize);

    /// Which part of the surface should accept pointer input. Modules that can
    /// be empty (popups, OSD) return [`InputRegion::Empty`] while hidden so the
    /// mouse passes through to the windows underneath.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        InputRegion::Full
    }

    /// Handle an event. Default: redraw on configure/theme/bus, ignore rest.
    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) | ModuleEvent::Bus(_) => {
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }
}

struct ActiveSurface {
    layer: LayerSurface,
    pool: SlotPool,
    width: u32,
    height: u32,
    scale: i32,
    configured: bool,
    full_clear: bool,
    /// Output this surface is bound to. `None` = the compositor picks one
    /// (single-output modules).
    output: Option<wl_output::WlOutput>,
    /// Output name (`eDP-1`, `HDMI-A-1`…), empty when unbound.
    output_name: String,
    /// Last applied input region for THIS surface, to avoid re-setting it
    /// every frame (which makes the compositor emit Leave/Enter and cancels
    /// any drag in progress).
    last_input_region: Option<String>,
    /// Last exclusive zone sent to the compositor, so `apply_geometry` can skip
    /// the `set_size` + `commit` round-trip when nothing changed.
    last_zone: Option<i32>,
    /// True while a `wl_surface.frame` callback is outstanding: the compositor
    /// has not yet presented the last buffer, so painting again would only
    /// queue work the display cannot show. This is what paces a drag to the
    /// monitor refresh instead of letting the event loop spin at 1000 Hz.
    awaiting_frame: bool,
}

/// The runtime that drives a [`Module`] on Wayland.
pub struct LayerApp {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    qh: QueueHandle<Self>,
    _loop_handle: LoopHandle<'static, Self>,

    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    pointer_pos: (f64, f64),

    /// cursor-shape-v1 device. Setting a shape on pointer enter makes the
    /// cursor visible over our own surfaces; without it the pointer is
    /// invisible while hovering the bar over a fullscreen/native game.
    cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    spec: Spec,
    module: Box<dyn Module>,
    theme: Theme,
    /// One entry per layer surface. Multi-output modules get one per connected
    /// output; single-output modules get exactly one.
    surfaces: Vec<ActiveSurface>,
    needs_redraw: bool,
    exit: bool,
    /// Output the pointer is currently over (empty = unknown).
    pointer_output: OutputName,
    /// Fade-in progress 0..1 for the surface, driven by the theme's medium
    /// duration. Modules read it via `ModuleEvent::AnimTick`.
    anim_progress: f32,
    /// When the surface appeared, to compute the fade progress.
    shown_at: Option<std::time::Instant>,
}

impl LayerApp {
    /// Run the module until it exits. Blocks the calling thread.
    pub fn run(spec: Spec, module: Box<dyn Module>, theme: Theme) -> Result<()> {
        let conn = Connection::connect_to_env()?;
        let (globals, event_queue) = registry_queue_init(&conn)?;
        let qh = event_queue.handle();
        let mut event_loop: EventLoop<LayerApp> = EventLoop::try_new()?;
        let loop_handle = event_loop.handle();
        WaylandSource::new(conn.clone(), event_queue).insert(loop_handle.clone())?;

        // Bus receiver: forward IPC messages into the module event loop.
        let (bus_tx, bus_rx) = channel::channel::<maple_ipc::Message>();
        loop_handle
            .insert_source(bus_rx, |ev, _, app: &mut LayerApp| {
                if let channel::Event::Msg(msg) = ev {
                    // Live theme reload: rebuild tokens and notify the module.
                    if msg.topic == "theme.changed" {
                        // A module that publishes a theme change already has the
                        // new theme applied locally (the settings panel does it
                        // on every slider frame). Feeding the message back to it
                        // cost a second full draw plus a layer-surface commit per
                        // drag frame, which is what made the sliders trail the
                        // cursor. `source` carries the publisher's component
                        // name, so the echo is dropped here.
                        let own = app.spec.name.strip_prefix("maple-").unwrap_or(app.spec.name);
                        if msg.payload.get("source").and_then(|s| s.as_str()) == Some(own) {
                            return;
                        }
                        // A preview carries the personalization inline so every
                        // module can repaint with the value under the pointer.
                        // Reloading from disk here was the reason nothing
                        // changed in real time: during a drag the file still
                        // holds the previous value, so each module rebuilt the
                        // OLD theme and the shell looked frozen until release.
                        let preview = msg.payload.get("personalization").cloned();
                        match preview {
                            Some(p) => {
                                if let Ok(personalization) =
                                    serde_json::from_value::<maple_theme::Personalization>(p)
                                {
                                    app.theme =
                                        maple_theme::Theme::from_personalization(&personalization);
                                }
                            }
                            None => {
                                if let Ok(cfg) = maple_config::Config::load() {
                                    app.theme = cfg.theme();
                                }
                            }
                        }
                        // Re-apply the surface geometry: the UI scale may have
                        // changed, so the layer surface has to be resized and
                        // its exclusive zone updated before repainting.
                        app.apply_geometry();
                        let theme = app.theme.clone();
                        let flow = app.module.event(ModuleEvent::ThemeChanged(theme), &app.theme);
                        app.apply_flow(flow);
                        return;
                    }
                    let flow = app.module.event(ModuleEvent::Bus(msg), &app.theme);
                    app.apply_flow(flow);
                }
            })
            .map_err(|e| anyhow::anyhow!("insert bus source: {e:?}"))?;

        // Background thread: connect to the bus and forward messages.
        let topics = spec.bus_topics.clone();
        std::thread::Builder::new()
            .name("maple-bus-listener".into())
            .spawn(move || {
                let Ok(mut client) = maple_ipc::Client::connect_default() else { return };
                let refs: Vec<&str> = if topics.is_empty() {
                    vec![""]
                } else {
                    topics.iter().map(|s| s.as_str()).collect()
                };
                if client.subscribe(&refs).is_err() {
                    return;
                }
                while let Ok(msg) = client.recv() {
                    if bus_tx.send(msg).is_err() {
                        break;
                    }
                }
            })
            .ok();

        // Optional periodic tick.
        if let Some(interval) = spec.tick {
            let timer = Timer::from_duration(interval);
            // Absolute deadline for the next tick.
            //
            // `TimeoutAction::ToDuration(interval)` reschedules from the moment
            // the callback RETURNS, which already includes the draw the module
            // did inside it. With a 16 ms tick and a 5 ms draw the real period
            // became 21 ms, so every animation ran at ~48 fps instead of 60 and
            // the motion read as stuttering. Scheduling against an absolute
            // instant keeps the average period at `interval`.
            let mut next_deadline = std::time::Instant::now() + interval;
            loop_handle
                .insert_source(timer, move |_, _, app: &mut LayerApp| {
                    // Advance the fade-in animation while it is running.
                    if let Some(t0) = app.shown_at {
                        let dur = app.theme.animation.medium_ms.max(1) as f32 / 1000.0;
                        let t = t0.elapsed().as_secs_f32() / dur;
                        if t < 1.0 {
                            app.anim_progress = t;
                            let flow = app.module.event(ModuleEvent::AnimTick(t), &app.theme);
                            app.apply_flow(flow);
                        } else if app.anim_progress < 1.0 {
                            app.anim_progress = 1.0;
                            let flow = app.module.event(ModuleEvent::AnimTick(1.0), &app.theme);
                            app.apply_flow(flow);
                        }
                    }
                    let flow = app.module.event(ModuleEvent::Tick, &app.theme);
                    app.apply_flow(flow);

                    // Absolute deadline: keep the average cadence even when a
                    // frame took longer than the interval. If we fell more than
                    // a full interval behind, resync instead of firing a burst
                    // of catch-up frames.
                    let now = std::time::Instant::now();
                    next_deadline += interval;
                    if next_deadline <= now {
                        next_deadline = now + interval;
                    }
                    TimeoutAction::ToInstant(next_deadline)
                })
                .map_err(|e| anyhow::anyhow!("insert tick source: {e:?}"))?;
        }

        // Bind cursor-shape-v1 so we can set a cursor shape on pointer enter.
        let cursor_shape_device = globals
            .bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=2, GlobalData)
            .ok();

        let mut app = LayerApp {
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh)?,
            layer_shell: LayerShell::bind(&globals, &qh)?,
            shm: Shm::bind(&globals, &qh)?,
            qh,
            _loop_handle: loop_handle,
            keyboard: None,
            pointer: None,
            modifiers: Modifiers::default(),
            pointer_pos: (0.0, 0.0),
            cursor_shape_manager: cursor_shape_device,
            cursor_shape_device: None,
            spec,
            module,
            theme,
            surfaces: Vec::new(),
            needs_redraw: false,
            exit: false,
            pointer_output: OutputName::default(),
            anim_progress: 0.0,
            shown_at: None,
        };
        // `OutputState` is created AFTER `registry_queue_init`, so the
        // `wl_output` globals were already consumed by that roundtrip and the
        // state is empty at this point. Pump the event loop until the outputs
        // (and their `name`/`done` events) arrive; without this the output list
        // is empty and the module silently falls back to a single
        // compositor-placed surface — which is exactly why the bar only ever
        // appeared on one screen.
        if app.spec.multi_output {
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while app.known_outputs().is_empty() && std::time::Instant::now() < deadline {
                let _ = event_loop.dispatch(Some(Duration::from_millis(50)), &mut app);
            }
        }
        app.create_initial_surfaces();

        while !app.exit {
            event_loop.dispatch(None, &mut app)?;
            // Paint ONCE per event-loop wakeup, after every event of the batch
            // has been consumed. Painting inside the handlers painted once per
            // event: a 1000 Hz mouse delivers ~20 motions per wakeup, so a
            // single drag frame cost 20 full draws (~5 ms each) and the queue
            // grew faster than it drained — the slider trailed the cursor.
            app.flush();
        }
        Ok(())
    }

    fn apply_flow(&mut self, flow: Flow) {
        if std::env::var_os("MAPLE_PROFILE").is_some() {
            eprintln!("[flow] {:?}", flow);
        }
        match flow {
            Flow::Idle => {}
            // Mark dirty and let `flush` paint once the whole batch of events
            // has been consumed. Painting here painted once PER EVENT: with a
            // 1000 Hz mouse a single Wayland batch carried ~20 motions, so one
            // drag frame cost 20 full draws (~4 ms each, 80 ms of blocking)
            // inside the event loop. That is what made the sliders feel like
            // they were lagging behind the cursor.
            Flow::Redraw => self.needs_redraw = true,
            // Resize first, then paint: the module asked for a new surface
            // size, and drawing into the old buffer would show the popover
            // clipped for one frame.
            Flow::Resize => {
                self.apply_geometry();
                self.needs_redraw = true;
            }
            Flow::Exit => self.exit = true,
        }
    }

    /// Paint once if anything in the batch asked for a redraw.
    fn flush(&mut self) {
        if self.needs_redraw {
            self.draw();
        }
    }

    /// Resolve the surface geometry: the module's theme-dependent override
    /// wins over the static [`Spec`] values.
    fn geometry(&self, output: &str) -> (Option<u32>, Option<u32>, i32) {
        self.module
            .surface_size_for(&self.theme, output)
            .unwrap_or((self.spec.width, self.spec.height, self.spec.exclusive_zone))
    }

    /// Re-apply size and exclusive zone after a theme/scale change.
    ///
    /// Only invalidates the current configure when the requested size actually
    /// changed. The compositor does NOT send a new `configure` when the size is
    /// identical, so clearing `configured` unconditionally left `draw()`
    /// bailing out forever: the surface froze after the first theme.changed
    /// (every toggle and every slider release) and stopped repainting.
    fn apply_geometry(&mut self) {
        for surf in self.surfaces.iter_mut() {
            let (w, h, zone) = self
                .module
                .surface_size_for(&self.theme, &surf.output_name)
                .unwrap_or((self.spec.width, self.spec.height, self.spec.exclusive_zone));
            // Only talk to the compositor when something actually changed.
            // `set_size` + `commit` on every theme.changed (which fires on every
            // slider frame) forced a configure round-trip per drag frame and
            // made the sliders feel like they were catching up with the cursor.
            let size_changed = match (w, h) {
                (Some(nw), Some(nh)) => nw != surf.width || nh != surf.height,
                (Some(nw), None) => nw != surf.width,
                (None, Some(nh)) => nh != surf.height,
                (None, None) => false,
            };
            if !size_changed && surf.last_zone == Some(zone) {
                continue;
            }
            surf.last_zone = Some(zone);
            surf.layer.set_exclusive_zone(zone);
            // wlr-layer-shell: 0 means "let the compositor decide" for that axis.
            surf.layer.set_size(w.unwrap_or(0), h.unwrap_or(0));
            surf.layer.commit();
            // Force a full repaint: the buffer must be cleared to avoid stale
            // pixels from the previous scale.
            surf.full_clear = true;
            // Keep the current configure when the size is unchanged: waiting for
            // a configure that will never arrive froze the surface.
            if size_changed {
                surf.configured = false;
            }
        }
    }

    /// Create the initial set of surfaces: one per connected output for
    /// multi-output modules, a single compositor-placed surface otherwise.
    fn create_initial_surfaces(&mut self) {
        if !self.spec.multi_output {
            self.create_surface(None, String::new());
            return;
        }
        let outputs = self.known_outputs();
        if outputs.is_empty() {
            // No output advertised yet: fall back to a compositor-placed
            // surface so the module still shows up.
            self.create_surface(None, String::new());
            return;
        }
        // `ensure_surface_for_output` skips outputs that already got a surface
        // from the `new_output` events delivered while we pumped the loop.
        // Creating them unconditionally here drew TWO bars per monitor.
        for (output, _name) in outputs {
            self.ensure_surface_for_output(output);
        }
    }

    /// Outputs the compositor has told us about so far, with their names.
    fn known_outputs(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.output_state
            .outputs()
            .filter_map(|o| {
                let info = self.output_state.info(&o)?;
                Some((o, info.name.unwrap_or_default()))
            })
            .collect()
    }

    fn create_surface(&mut self, output: Option<wl_output::WlOutput>, output_name: String) {
        let (req_w, req_h, zone) = self.geometry(&output_name);
        let wl_surf = self.compositor.create_surface(&self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl_surf,
            self.spec.layer,
            Some(self.spec.name),
            output.as_ref(),
        );
        layer.set_anchor(self.spec.anchors);
        layer.set_margin(
            self.spec.margin.0,
            self.spec.margin.1,
            self.spec.margin.2,
            self.spec.margin.3,
        );
        layer.set_exclusive_zone(zone);
        layer.set_keyboard_interactivity(self.spec.keyboard);
        // wlr-layer-shell: 0 means "let the compositor decide" for that axis.
        layer.set_size(req_w.unwrap_or(0), req_h.unwrap_or(0));
        layer.commit();

        // Size the pool to the surface, not to a full 1080p screen: a 410x400
        // popup was reserving 8.3 MB. One slot is enough; SlotPool grows on
        // demand (see `pool.resize` in `configure`).
        let pool_w = req_w.unwrap_or(1920) as usize;
        let pool_h = req_h.unwrap_or(1080) as usize;
        let pool_bytes = (pool_w * pool_h * 4).max(64 * 1024);
        let pool = SlotPool::new(pool_bytes, &self.shm).expect("create wl_shm pool");
        self.surfaces.push(ActiveSurface {
            layer,
            pool,
            width: req_w.unwrap_or(1920),
            height: req_h.unwrap_or(1080),
            scale: 1,
            configured: false,
            full_clear: true,
            output,
            output_name,
            last_input_region: None,
            last_zone: None,
            awaiting_frame: false,
        });
    }

    /// Repaint every surface. The module is asked to draw once per surface so
    /// it can adapt to each output's size and name.
    fn draw(&mut self) {
        if std::env::var_os("MAPLE_PROFILE").is_some() {
            eprintln!("[draw] surfaces={}", self.surfaces.len());
        }
        let mut skipped = false;
        for i in 0..self.surfaces.len() {
            // A surface whose previous buffer has not been presented yet is
            // skipped: the redraw stays pending and `frame()` paints it as soon
            // as the compositor is ready. Without this the module painted once
            // per pointer event, faster than the display could show it, and the
            // slider visibly trailed the cursor.
            if self.surfaces[i].awaiting_frame {
                skipped = true;
                continue;
            }
            self.draw_surface(i);
        }
        // Only clear the request when every surface was actually painted. If
        // one was skipped the request stays pending for `frame()` — but it must
        // NOT be re-armed here, or the callback would trigger another draw
        // forever and the module would spin at hundreds of frames per second.
        if !skipped {
            self.needs_redraw = false;
        }
    }

    fn draw_surface(&mut self, idx: usize) {
        let t0 = std::time::Instant::now();
        let Some(surf) = self.surfaces.get_mut(idx) else { return };
        if !surf.configured || surf.width == 0 || surf.height == 0 {
            if std::env::var_os("MAPLE_PROFILE").is_some() {
                eprintln!(
                    "[skip] configured={} w={} h={}",
                    surf.configured, surf.width, surf.height
                );
            }
            return;
        }
        let scale = surf.scale.max(1);
        let phys_w = (surf.width as i32) * scale;
        let phys_h = (surf.height as i32) * scale;
        let stride = phys_w * 4;

        let Ok((buffer, canvas)) =
            surf.pool
                .create_buffer(phys_w, phys_h, stride, wl_shm::Format::Argb8888)
        else {
            if std::env::var_os("MAPLE_PROFILE").is_some() {
                eprintln!("[nobuf] phys={}x{} stride={}", phys_w, phys_h, stride);
            }
            return;
        };

        // Always clear: wl_shm pool buffers are recycled, so a new buffer may
        // still contain the previous frame's pixels. Clearing only on the
        // first frame caused visible artifacts (ghost glyphs, torn edges).
        let full_clear = true;
        surf.full_clear = false;

        let size = SurfaceSize {
            width: surf.width,
            height: surf.height,
            scale,
            output: OutputName::new(&surf.output_name),
        };

        {
            let Ok(cairo_surf) = (unsafe {
                ImageSurface::create_for_data_unsafe(
                    canvas.as_mut_ptr(),
                    Format::ARgb32,
                    phys_w,
                    phys_h,
                    stride,
                )
            }) else {
                return;
            };
            let Ok(cr) = Context::new(&cairo_surf) else { return };
            if scale > 1 {
                cr.scale(scale as f64, scale as f64);
            }
            if full_clear {
                render::clear(&cr);
            }
            let tm = std::time::Instant::now();
            self.module.draw(&cr, &self.theme, size);
            if std::env::var_os("MAPLE_PROFILE").is_some() {
                eprintln!(
                    "[mod] t={} {}us",
                    now_us(),
                    tm.elapsed().as_micros()
                );
            }
            // Dump each module separately: all shell processes used to write
            // the same path, so the last module to repaint hid the bar's frame.
            if std::env::var_os("MAPLE_DUMP_FRAME").is_some() {
                let path = format!("/tmp/maple-frame-{}.png", self.spec.name);
                if let Ok(mut f) = std::fs::File::create(path) {
                    let _ = cairo_surf.write_to_png(&mut f);
                }
            }
        }

        surf.layer.wl_surface().damage_buffer(0, 0, phys_w, phys_h);
        let _ = buffer.attach_to(surf.layer.wl_surface());

        // Apply the module's input region ONLY when it changes: calling
        // set_input_region every frame makes the compositor emit Leave/Enter,
        // which cancels any drag in progress.
        let region = self.module.input_region(&self.theme, size);
        let region_key = format!("{region:?}");
        if surf.last_input_region.as_deref() == Some(region_key.as_str()) {
            // Same commit path as below: the frame callback has to be part of
            // this commit or the pacing never starts.
            let wl_surf = surf.layer.wl_surface().clone();
            wl_surf.frame(&self.qh, wl_surf.clone());
            surf.awaiting_frame = true;
            surf.layer.commit();
            if std::env::var_os("MAPLE_PROFILE").is_some() {
                eprintln!("[frame-fast] draw={}us", t0.elapsed().as_micros());
            }
            return;
        }
        surf.last_input_region = Some(region_key);
        match region {
            InputRegion::Full => {
                // `None` restores the default (whole surface).
                surf.layer.wl_surface().set_input_region(None);
            }
            InputRegion::Empty => {
                if let Ok(r) = smithay_client_toolkit::compositor::Region::new(&self.compositor) {
                    surf.layer.wl_surface().set_input_region(Some(r.wl_region()));
                }
            }
            InputRegion::Rects(rects) => {
                if let Ok(r) = smithay_client_toolkit::compositor::Region::new(&self.compositor) {
                    // Input regions use surface-local (logical) coordinates, so
                    // the rects must NOT be multiplied by the buffer scale.
                    for (x, y, w, h) in rects {
                        r.add(x, y, w, h);
                    }
                    surf.layer.wl_surface().set_input_region(Some(r.wl_region()));
                }
            }
        }

        // Ask the compositor to tell us when this buffer is on screen. The
        // request must be part of the SAME commit as the buffer attach, so it
        // goes before `commit()`; asking after it never fires. The next paint
        // waits for that callback, which paces the module to the monitor
        // refresh rate instead of the input event rate.
        let wl_surf = surf.layer.wl_surface().clone();
        wl_surf.frame(&self.qh, wl_surf.clone());
        surf.awaiting_frame = true;
        surf.layer.commit();
        if std::env::var_os("MAPLE_PROFILE").is_some() {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let start = T0.get_or_init(std::time::Instant::now);
            let now = start.elapsed().as_micros() as u64;
            let prev = LAST.swap(now, std::sync::atomic::Ordering::Relaxed);
            let gap = if prev == 0 { 0 } else { now - prev };
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            eprintln!("[frame] n={} gap={}us draw={}us", n, gap, t0.elapsed().as_micros());
        }
    }

    /// Index of the surface a Wayland object belongs to.
    fn surface_index(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.surfaces
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
    }

    /// Index of the surface bound to a given output.
    fn surface_index_for_output(&self, output: &wl_output::WlOutput) -> Option<usize> {
        self.surfaces
            .iter()
            .position(|s| s.output.as_ref() == Some(output))
    }

    /// Create the surface for `output` if the module is multi-output and that
    /// output does not have one yet. Called from both `new_output` (hotplug)
    /// and `update_output` (later changes).
    fn ensure_surface_for_output(&mut self, output: wl_output::WlOutput) {
        if !self.spec.multi_output {
            return;
        }
        if self.surface_index_for_output(&output).is_some() {
            return;
        }
        let Some(info) = self.output_state.info(&output) else { return };
        let name = info.name.unwrap_or_default();
        self.create_surface(Some(output), name);
        self.draw();
    }
}

impl CompositorHandler for LayerApp {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(idx) = self.surface_index(surface) {
            self.surfaces[idx].scale = new_factor;
            self.surfaces[idx].full_clear = true;
        }
        self.draw();
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        // The compositor presented the last buffer: paint whatever was left
        // pending while we were waiting.
        if let Some(idx) = self.surface_index(surface) {
            self.surfaces[idx].awaiting_frame = false;
        }
        if self.needs_redraw {
            self.draw();
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for LayerApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    /// A monitor was plugged in. Multi-output modules grow a surface for it so
    /// the bar/dock appear on the new screen without restarting the shell.
    ///
    /// sctk calls `new_output` (not `update_output`) for a freshly created
    /// output, and only `update_output` for later changes — so the surface has
    /// to be created here, otherwise hotplug silently does nothing.
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.ensure_surface_for_output(output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.ensure_surface_for_output(output);
    }

    /// A monitor was unplugged: drop its surface so the module stops painting
    /// into a dead output.
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(idx) = self.surface_index_for_output(&output) {
            self.surfaces.remove(idx);
        }
    }
}

impl LayerShellHandler for LayerApp {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // Only the last surface closing ends the module: with one surface per
        // output, unplugging a monitor must not kill the whole shell.
        let idx = self
            .surfaces
            .iter()
            .position(|s| &s.layer == layer);
        if let Some(idx) = idx {
            self.surfaces.remove(idx);
        }
        if self.surfaces.is_empty() {
            self.exit = true;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(idx) = self.surfaces.iter().position(|s| &s.layer == layer) else {
            return;
        };
        let (req_w, req_h, _zone) = self.geometry(&self.surfaces[idx].output_name);
        {
            let s = &mut self.surfaces[idx];
            let w = if configure.new_size.0 > 0 {
                configure.new_size.0
            } else {
                req_w.unwrap_or(1920)
            };
            let h = if configure.new_size.1 > 0 {
                configure.new_size.1
            } else {
                req_h.unwrap_or(1080)
            };
            if w != s.width || h != s.height || !s.configured {
                s.width = w;
                s.height = h;
                s.configured = true;
                s.full_clear = true;
                let need = (w as usize) * (h as usize) * ((s.scale.max(1) as usize).pow(2)) * 4;
                if need > s.pool.len() {
                    let _ = s.pool.resize(need);
                }
            }
        }
        let size = SurfaceSize {
            width: self.surfaces[idx].width,
            height: self.surfaces[idx].height,
            scale: self.surfaces[idx].scale,
            output: OutputName::new(&self.surfaces[idx].output_name),
        };
        self.module.init(&self.theme, size);
        if self.shown_at.is_none() {
            self.shown_at = Some(std::time::Instant::now());
            self.anim_progress = 0.0;
        }
        let flow = self.module.event(ModuleEvent::Configure(size), &self.theme);
        self.apply_flow(flow);
        self.draw();
    }
}

impl SeatHandler for LayerApp {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            if let Ok(kb) = self.seat_state.get_keyboard(qh, &seat, None) {
                self.keyboard = Some(kb);
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(ptr) = self.seat_state.get_pointer(qh, &seat) {
                self.pointer = Some(ptr);
            }
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            if let Some(kb) = self.keyboard.take() {
                kb.release();
            }
        }
        if capability == Capability::Pointer {
            if let Some(ptr) = self.pointer.take() {
                ptr.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for LayerApp {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        // Keyboard focus left our surface: the user clicked somewhere else.
        // Modules that behave like a popup (the sidebar) close themselves on
        // this event. Doing it here instead of with a full-screen input
        // surface is what keeps the desktop clickable.
        let flow = self.module.event(ModuleEvent::FocusLost, &self.theme);
        self.apply_flow(flow);
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let flow = self.module.event(ModuleEvent::Key(event.keysym, self.modifiers), &self.theme);
        self.apply_flow(flow);
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let flow = self.module.event(ModuleEvent::Key(event.keysym, self.modifiers), &self.theme);
        self.apply_flow(flow);
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for LayerApp {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        // One motion event is delivered to the module for the whole batch, with
        // the LAST position the compositor reported. Sending all of them made
        // the settings panel repaint once per motion, which is what made a
        // slider drag trail behind the cursor.
        let mut motion_coalesced = false;
        let mut last_motion = (0.0, 0.0);
        for event in events {
            // Tell the module which output this pointer event belongs to, so a
            // multi-output module can scope hover state to the screen the mouse
            // is actually on.
            if let Some(idx) = self.surface_index(&event.surface) {
                let name = OutputName::new(&self.surfaces[idx].output_name);
                if name.as_str() != self.pointer_output.as_str() {
                    self.pointer_output = name;
                    let flow = self.module.event(ModuleEvent::PointerOutput(name), &self.theme);
                    self.apply_flow(flow);
                }
            }
            match event.kind {
                PointerEventKind::Enter { serial, .. } => {
                    self.pointer_pos = event.position;
                    // Make the cursor visible over our surface: without this the
                    // pointer is functionally there (events arrive) but never
                    // painted when it lands on the bar/dock.
                    if self.cursor_shape_device.is_none() {
                        if let (Some(mgr), Some(ptr)) =
                            (self.cursor_shape_manager.as_ref(), self.pointer.as_ref())
                        {
                            let device =
                                mgr.get_pointer(ptr, &self.qh, smithay_client_toolkit::globals::GlobalData);
                            self.cursor_shape_device = Some(device);
                        }
                    }
                    if let Some(device) = self.cursor_shape_device.as_ref() {
                        device.set_shape(serial, Shape::Default);
                    }
                    // Do NOT emit a move here: the enter position is often a
                    // bogus (1,1) and would cancel an in-progress drag.
                }
                PointerEventKind::Motion { .. } => {
                    if std::env::var_os("MAPLE_PROFILE").is_some() {
                        eprintln!(
                            "[motion] t={} x={} y={}",
                            now_us(),
                            event.position.0,
                            event.position.1
                        );
                    }
                    // Drop the spurious (1,1) motions the compositor emits
                    // between real ones: they cancel in-progress drags.
                    if event.position.0 <= 1.0 && event.position.1 <= 1.0 {
                        continue;
                    }
                    self.pointer_pos = event.position;
                    // Coalesce: the compositor delivers a whole batch of
                    // motions in one `pointer_frame` call (a 1000 Hz mouse
                    // produces ~20 per frame). The module only needs to see the
                    // LAST position of the batch; feeding it every one made it
                    // apply 20 slider steps and paint 20 frames per batch.
                    motion_coalesced = true;
                    last_motion = event.position;
                    continue;
                }
                PointerEventKind::Leave { .. } => {
                    let flow = self.module.event(ModuleEvent::PointerLeave, &self.theme);
                    self.apply_flow(flow);
                }
                PointerEventKind::Press { button, .. } => {
                    let flow = self.module.event(
                        ModuleEvent::PointerPress(
                            normalize_button(button),
                            event.position.0,
                            event.position.1,
                        ),
                        &self.theme,
                    );
                    self.apply_flow(flow);
                }
                PointerEventKind::Release { button, .. } => {
                    let flow = self.module.event(
                        ModuleEvent::PointerRelease(
                            normalize_button(button),
                            event.position.0,
                            event.position.1,
                        ),
                        &self.theme,
                    );
                    self.apply_flow(flow);
                }
                PointerEventKind::Axis { vertical, .. } => {
                    // Wayland axis is in surface units; positive = down.
                    let delta = -vertical.absolute;
                    if delta != 0.0 {
                        let flow = self.module.event(ModuleEvent::Scroll(delta), &self.theme);
                        self.apply_flow(flow);
                    }
                }
            }
        }
        if motion_coalesced {
            let flow = self.module.event(
                ModuleEvent::PointerMove(last_motion.0, last_motion.1),
                &self.theme,
            );
            self.apply_flow(flow);
        }
    }
}

impl ShmHandler for LayerApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for LayerApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(LayerApp);
delegate_output!(LayerApp);
delegate_shm!(LayerApp);
delegate_seat!(LayerApp);
delegate_keyboard!(LayerApp);
delegate_pointer!(LayerApp);
delegate_layer!(LayerApp);
delegate_registry!(LayerApp);

/// Microseconds since the process started, for the MAPLE_PROFILE traces.
/// Lets a `[motion]` be matched with the `[mod]` frame it produced, which is
/// the only way to measure the real input-to-pixel latency.
pub fn now_us() -> u128 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_micros()
}

/// Wayland delivers raw evdev button codes (`BTN_LEFT = 0x110 = 272`,
/// `BTN_MIDDLE = 274`, `BTN_RIGHT = 273`). Modules compare against 1/2/3, so
/// normalize here instead of in every module.
pub fn normalize_button(code: u32) -> u32 {
    match code {
        0x110 => 1, // BTN_LEFT
        0x112 => 2, // BTN_MIDDLE
        0x111 => 3, // BTN_RIGHT
        other => other,
    }
}

/// Helper: spawn a background thread that connects to the IPC bus, subscribes
/// to the given topics and forwards messages to the module event loop.
pub fn spawn_bus_listener(
    topics: Vec<String>,
    tx: Sender<maple_ipc::Message>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("maple-bus-listener".into())
        .spawn(move || {
            let Ok(mut client) = maple_ipc::Client::connect_default() else { return };
            let refs: Vec<&str> = topics.iter().map(|s| s.as_str()).collect();
            if client.subscribe(&refs).is_err() {
                return;
            }
            while let Ok(msg) = client.recv() {
                if tx.send(msg).is_err() {
                    break;
                }
            }
        })
        .expect("spawn bus listener")
}
