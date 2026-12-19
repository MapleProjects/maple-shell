//! `maple-core` — the shared Wayland runtime for every maple-shell module.
//!
//! Provides a reusable `wlr-layer-shell` + `wl_shm` + cairo/pango surface
//! driver ([`LayerApp`]) that modules implement via the [`Module`] trait. The
//! runtime handles buffer allocation, damage tracking, output scale, keyboard
//! and pointer events, and re-renders only when the module marks itself dirty.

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
    surface: Option<ActiveSurface>,
    needs_redraw: bool,
    exit: bool,
    /// Last applied input region, to avoid re-setting it every frame.
    last_input_region: Option<String>,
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
                    TimeoutAction::ToDuration(interval)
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
            surface: None,
            needs_redraw: false,
            exit: false,
            last_input_region: None,
            anim_progress: 0.0,
            shown_at: None,
        };
        app.create_surface();

        while !app.exit {
            event_loop.dispatch(None, &mut app)?;
        }
        Ok(())
    }

    fn apply_flow(&mut self, flow: Flow) {
        match flow {
            Flow::Idle => {}
            Flow::Redraw => {
                self.needs_redraw = true;
                self.draw();
            }
            Flow::Exit => self.exit = true,
        }
    }

    /// Resolve the surface geometry: the module's theme-dependent override
    /// wins over the static [`Spec`] values.
    fn geometry(&self) -> (Option<u32>, Option<u32>, i32) {
        self.module
            .surface_size(&self.theme)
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
        let (w, h, zone) = self.geometry();
        let Some(ref mut surf) = self.surface else { return };
        surf.layer.set_exclusive_zone(zone);
        // wlr-layer-shell: 0 means "let the compositor decide" for that axis.
        surf.layer.set_size(w.unwrap_or(0), h.unwrap_or(0));
        surf.layer.commit();
        // Force a full repaint: the buffer must be cleared to avoid stale
        // pixels from the previous scale.
        surf.full_clear = true;
        // Keep the current configure when the size is unchanged: waiting for a
        // configure that will never arrive froze the surface.
        let size_changed = match (w, h) {
            (Some(nw), Some(nh)) => nw != surf.width || nh != surf.height,
            (Some(nw), None) => nw != surf.width,
            (None, Some(nh)) => nh != surf.height,
            (None, None) => false,
        };
        if size_changed {
            surf.configured = false;
        }
    }

    fn create_surface(&mut self) {
        let (req_w, req_h, zone) = self.geometry();
        let wl_surf = self.compositor.create_surface(&self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl_surf,
            self.spec.layer,
            Some(self.spec.name),
            None,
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
        self.surface = Some(ActiveSurface {
            layer,
            pool,
            width: req_w.unwrap_or(1920),
            height: req_h.unwrap_or(1080),
            scale: 1,
            configured: false,
            full_clear: true,
        });
    }

    fn draw(&mut self) {
        let Some(ref mut surf) = self.surface else { return };
        if !surf.configured || surf.width == 0 || surf.height == 0 {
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
            return;
        };

        // Always clear: wl_shm pool buffers are recycled, so a new buffer may
        // still contain the previous frame's pixels. Clearing only on the
        // first frame caused visible artifacts (ghost glyphs, torn edges).
        let full_clear = true;
        surf.full_clear = false;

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
            let size = SurfaceSize { width: surf.width, height: surf.height, scale };
            self.module.draw(&cr, &self.theme, size);
        }

        surf.layer.wl_surface().damage_buffer(0, 0, phys_w, phys_h);
        let _ = buffer.attach_to(surf.layer.wl_surface());

        // Apply the module's input region ONLY when it changes: calling
        // set_input_region every frame makes the compositor emit Leave/Enter,
        // which cancels any drag in progress.
        let size = SurfaceSize { width: surf.width, height: surf.height, scale };
        let region = self.module.input_region(&self.theme, size);
        let region_key = format!("{region:?}");
        if self.last_input_region.as_deref() == Some(region_key.as_str()) {
            surf.layer.commit();
            self.needs_redraw = false;
            return;
        }
        self.last_input_region = Some(region_key);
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

        surf.layer.commit();
        self.needs_redraw = false;
    }
}

impl CompositorHandler for LayerApp {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(ref mut s) = self.surface {
            s.scale = new_factor;
            s.full_clear = true;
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

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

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
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for LayerApp {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (req_w, req_h, _zone) = self.geometry();
        if let Some(ref mut s) = self.surface {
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
        let size = self
            .surface
            .as_ref()
            .map(|s| SurfaceSize { width: s.width, height: s.height, scale: s.scale })
            .unwrap_or_default();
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
        for event in events {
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
                    // Drop the spurious (1,1) motions the compositor emits
                    // between real ones: they cancel in-progress drags.
                    if event.position.0 <= 1.0 && event.position.1 <= 1.0 {
                        continue;
                    }
                    self.pointer_pos = event.position;
                    let flow = self.module.event(
                        ModuleEvent::PointerMove(event.position.0, event.position.1),
                        &self.theme,
                    );
                    self.apply_flow(flow);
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
