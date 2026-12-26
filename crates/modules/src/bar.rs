//! Bar module — vertical bar on the left edge, redesigned with clear zones.
//!
//! Based on end4-pC's look (46px wide, transparent over the wallpaper,
//! Material Symbols, theme tokens) but with a cleaner distribution:
//!
//!   ┌──────┐
//!   │  ●   │  ZONA 1 — workspaces (pill activo + dots)
//!   │  ●   │
//!   │ ──── │  divisor
//!   │  ◔   │  ZONA 2 — recursos (CPU / RAM)
//!   │      │
//!   │ 14   │  ZONA 3 — reloj (hora apilada + fecha)
//!   │ 41   │
//!   │ 18/12│
//!   │      │
//!   │ ──── │  divisor
//!   │  🔊  │  ZONA 4 — estado (volumen, wifi, bluetooth, batería)
//!   │  📶  │
//!   │  ᛒ   │
//!   │ ──── │  divisor
//!   │  ⏻   │  ZONA 5 — power
//!   └──────┘
//!
//! Every color, radius, size and font comes from the shared [`Theme`].

use maple_core::render::{
    draw_icon, draw_text, fill_rounded, fill_rounded_corners, measure_text,
    paint_circular_outline, paint_circular_progress, paint_divider, paint_shadow,
    stroke_rounded, };
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use std::time::Duration;

use crate::calendar::{days_in_month, shift_month, today_ymd, weekday_of_first};

/// Static surface description: left edge, full height, 46px wide.
pub fn spec() -> maple_core::Spec {
    // The width is resolved from the theme at runtime (see `surface_size`), so
    // the UI scale slider resizes the bar without restarting the process.
    let theme = maple_config::Config::load().map(|c| c.theme()).unwrap_or_default();
    let width = theme.pxi(theme.sizes.vertical_bar_width as f64);
    maple_core::Spec::new(
        "maple-bar",
        // Overlay (not Top): a fullscreen game is promoted above Top, so the
        // bar would never receive the pointer over Mapleblox or any game.
        smithay_client_toolkit::shell::wlr_layer::Layer::Overlay,
        smithay_client_toolkit::shell::wlr_layer::Anchor::TOP
            | smithay_client_toolkit::shell::wlr_layer::Anchor::BOTTOM
            | smithay_client_toolkit::shell::wlr_layer::Anchor::LEFT,
    )
    .size(Some(width), None)
    .exclusive_zone(width as i32)
    // One surface per connected output: the bar must appear on every screen,
    // not only on whichever one the compositor picks.
    .multi_output(true)
    .tick(Duration::from_millis(16))
    .topics(&[
        "hyprland.",
        "resources.",
        "clock.",
        "audio.",
        "network.",
        "bluetooth.",
        "battery.",
        "weather.",
        "theme.",
        "tray.",
    ])
}

#[derive(Debug, Clone, Default)]
struct Workspace {
    id: i64,
    #[allow(dead_code)]
    name: String,
    active: bool,
    windows: u8,
    /// Window classes on this workspace, in stacking order.
    classes: Vec<String>,
    /// The workspace's dominant window: the app with the largest window area,
    /// exactly like end4-pC's `biggestWindowForWorkspace`. This is the icon the
    /// bar shows for an occupied workspace.
    dominant: Option<String>,
    /// Title of that dominant window. Needed to resolve the real icon for
    /// Wine/Proton games, which all share the `steam_proton` class.
    dominant_title: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct BarState {
    workspaces: Vec<Workspace>,
    active_workspace: i64,
    clock_hour: String,
    clock_minute: String,
    clock_date: String,
    cpu_percent: f64,
    mem_percent: f64,
    volume: f64,
    muted: bool,
    mic_muted: bool,
    wifi_icon: String,
    bluetooth_icon: String,
    bluetooth_available: bool,
    battery_percent: Option<u8>,
    battery_charging: bool,
    weather_temp: Option<String>,
    weather_icon: String,
    kb_layout: String,
    /// True when a fullscreen window is focused: the bar hides itself.
    fullscreen: bool,
    /// Outputs that currently show a fullscreen window. The bar hides only on
    /// those screens, so a game on the TV leaves the laptop panel usable.
    fullscreen_monitors: Vec<String>,
    /// StatusNotifierItems registered by background apps (Discord, Telegram,
    /// ZapZap…). The bar had no tray at all, so those apps were unreachable.
    tray: Vec<TrayItem>,
}

/// One background app in the tray.
#[derive(Debug, Clone, Default)]
struct TrayItem {
    service: String,
    path: String,
    title: String,
    icon: String,
}

pub struct Bar {
    state: BarState,
    config: maple_config::BarConfig,
    hovered: Option<usize>,
    /// Clickable workspace rects recorded during draw: (x, y, w, h, ws_id).
    ws_hits: Vec<(f64, f64, f64, f64, i64)>,
    /// Clickable launcher button rect recorded during draw.
    launcher_hit: Option<(f64, f64, f64, f64)>,
    /// Clickable resource ring rect recorded during draw.
    resources_hit: Option<(f64, f64, f64, f64)>,
    /// Rects of the status icons, bottom-up.
    status_hits: Vec<(f64, f64, f64, f64)>,
    /// Rects of the tray icons: (x, y, w, h, service, path).
    tray_hits: Vec<(f64, f64, f64, f64, String, String)>,
    /// The tray overflow box (Windows-style chevron) is open.
    tray_open: bool,
    /// Rects of the tray icons inside the open box: (x, y, w, h, service, path).
    tray_box_hits: Vec<(f64, f64, f64, f64, String, String)>,
    /// The chevron button that opens/closes the box.
    tray_toggle_hit: Option<(f64, f64, f64, f64)>,
    /// How many tray icons stay visible on the bar when the box is closed.
    tray_visible: usize,
    /// Slot the active-workspace indicator is heading to.
    indicator_target: f64,
    /// Leading edge of the active indicator (fast, end4-pC's `idx1`).
    ind_lead: maple_core::anim::Anim,
    /// Trailing edge of the active indicator (slow, end4-pC's `idx2`).
    /// The gap between lead and trail is what makes the pill stretch like a
    /// liquid while it travels between two slots.
    ind_trail: maple_core::anim::Anim,
    /// Leading edge of the hover indicator.
    hover_lead: maple_core::anim::Anim,
    /// Trailing edge of the hover indicator.
    hover_trail: maple_core::anim::Anim,
    /// Hover overlay opacity 0..1 (end4-pC's StateLayer hover = 0.08).
    hover_alpha: maple_core::anim::Anim,
    /// Output the pointer is currently over (empty = unknown). The hover
    /// overlay is painted only on that screen.
    pointer_output: String,
    /// Frame-rate independent clock for the animations above.
    clock: maple_core::anim::Clock,
    /// Animated occupancy per visible slot (0..1). Drives the merged runs so
    /// they grow and shrink like a liquid instead of snapping.
    occ: Vec<maple_core::anim::Anim>,
    /// When the pointer entered the resource zone. `Some` while hovering; the
    /// popup opens after a short dwell, like end4-pC's hover popups.
    resources_hover_since: Option<std::time::Instant>,
    /// True while the resources popup was opened by hovering (so leaving the
    /// zone closes it again). A click-opened popup stays until clicked again.
    resources_opened_by_hover: bool,
    /// Clickable clock rect recorded during draw. The calendar popover grows
    /// out of it, to the right of the bar.
    clock_hit: Option<(f64, f64, f64, f64)>,
    /// The calendar popover is open.
    calendar_open: bool,
    /// Reveal progress 0..1 of the calendar popover.
    calendar_reveal: maple_core::anim::Anim,
    /// Month shown in the calendar, as (year, month). `None` = today's month.
    calendar_month: Option<(i64, i64)>,
    /// Timezone list, loaded the first time the popover opens.
    timezones: Vec<String>,
    /// Scroll offset inside the timezone list.
    tz_scroll: f64,
    /// Rows of the calendar popover: (x, y, w, h, action).
    calendar_rows: Vec<(f64, f64, f64, f64, CalendarAction)>,
    /// Current timezone name, for the header.
    timezone: String,
    /// True once the one-time setup in `init` has run. `init` is called on
    /// every configure, and re-running the setup made the whole bar re-animate
    /// whenever the calendar popover resized the surface.
    initialized: bool,
}

/// Base index for status-icon hover tracking.
const STATUS_HIT_BASE: usize = 10_000;

/// Sentinel hover index for the clock.
const CLOCK_HIT: usize = 9997;

/// Design width of the calendar popover, added to the bar while it is open.
const CALENDAR_W: f64 = 300.0;

/// Height of the calendar popover, in design pixels.
///
/// It is computed from the content (header + weekday row + up to 6 week rows +
/// the "Hoy" button + the timezone line) instead of being a fixed 430: with the
/// 598-entry timezone list gone, a fixed height left a large empty area under
/// the grid.
const CALENDAR_H: f64 = 300.0;

/// What clicking a row of the calendar popover does.
#[derive(Debug, Clone, PartialEq)]
enum CalendarAction {
    /// Show the previous month.
    PrevMonth,
    /// Show the next month.
    NextMonth,
    /// Back to the current month.
    Today,
    /// Set the system timezone.
    SetTimezone(String),
}

/// Sentinel hover index for the resource ring.
const RESOURCES_HIT: usize = 9998;

/// Base index for tray-icon hover tracking.
const TRAY_HIT_BASE: usize = 20_000;

/// Sentinel hover index for the tray overflow chevron.
const TRAY_TOGGLE_HIT: usize = 19_999;

/// Base index for the tray icons inside the open overflow box.
const TRAY_BOX_HIT_BASE: usize = 30_000;

/// How many tray icons stay on the bar before the rest go into the box.
const TRAY_VISIBLE: usize = 3;

/// Width of the overflow box, in design pixels.
const TRAY_BOX_W: f64 = 168.0;
/// Height of one row inside the overflow box.
const TRAY_BOX_ROW: f64 = 30.0;
/// Padding inside the overflow box.
const TRAY_BOX_PAD: f64 = 6.0;

/// Sentinel hover index for the launcher button (workspaces use 0..n).
const LAUNCHER_HIT: usize = 9999;

/// Map a window class to a Material Symbols icon, mirroring end4-pC's
/// `bar.workspaces.windowIcons` regex table.
fn class_icon(class: &str) -> &'static str {
    let c = class.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| c.contains(n));
    if has(&["vivaldi", "firefox", "chrome", "brave", "chromium", "www"]) {
        "web"
    } else if has(&["discord", "telegram", "whatsapp", "zapzap", "signal", "slack"]) {
        "chat"
    } else if has(&["steam", "roblox", "mocktail", "gamescope", "lutris", "heroic"]) {
        "sports_esports"
    } else if has(&["tilix", "kitty", "alacritty", "wezterm", "konsole", "gnome-terminal", "foot"]) {
        "terminal"
    } else if has(&["thunar", "dolphin", "nautilus", "nemo", "pcmanfm"]) {
        "files"
    } else if has(&["drift", "kdenlive", "obs", "pitivi", "shotcut"]) {
        "video_settings"
    } else if has(&["spotify", "vlc", "mpv", "strawberry", "audacious", "music"]) {
        "music_note"
    } else if has(&["sound", "pavucontrol", "pipewire", "volume"]) {
        "volume_up"
    } else if has(&["code", "visual", "cursor", "sublime", "jetbrains"]) {
        "code"
    } else {
        "window"
    }
}

impl Bar {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.bar)
            .unwrap_or_default();
        let mut state = BarState::default();
        state.clock_hour = "00".into();
        state.clock_minute = "00".into();
        state.clock_date = "--/--".into();
        state.wifi_icon = "wifi_find".into();
        state.bluetooth_icon = "bluetooth_disabled".into();
        state.weather_icon = "cloud".into();
        state.kb_layout = "us".into();
        Bar { state, config, hovered: None, ws_hits: Vec::new(), launcher_hit: None, resources_hit: None, status_hits: Vec::new(), tray_hits: Vec::new(), tray_open: false, tray_box_hits: Vec::new(), tray_toggle_hit: None, tray_visible: 3, indicator_target: 0.0, ind_lead: maple_core::anim::Anim::new(0.0), ind_trail: maple_core::anim::Anim::new(0.0), hover_lead: maple_core::anim::Anim::new(0.0), hover_trail: maple_core::anim::Anim::new(0.0), hover_alpha: maple_core::anim::Anim::new(0.0), pointer_output: String::new(), clock: maple_core::anim::Clock::new(), occ: Vec::new(), resources_hover_since: None, resources_opened_by_hover: false, clock_hit: None, calendar_open: false, calendar_reveal: maple_core::anim::Anim::new(0.0), calendar_month: None, timezones: Vec::new(), tz_scroll: 0.0, calendar_rows: Vec::new(), timezone: String::new(), initialized: false }
    }

    fn status_enabled(&self, id: &str) -> bool {
        self.config
            .status_icons
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.enabled)
            .unwrap_or(true)
    }

    /// True when the bar must stay invisible on this output.
    fn hidden_on(&self, output: &str) -> bool {
        if output.is_empty() {
            // Single-surface fallback: fall back to the global flag.
            return self.state.fullscreen;
        }
        self.state.fullscreen_monitors.iter().any(|m| m == output)
    }

    /// Set the active workspace and move the indicator to its slot.
    ///
    /// Both `hyprland.activeworkspace` and `hyprland.activewindow` carry the
    /// active workspace, and they arrive in either order. Only the first one
    /// used to animate the indicator, so when `activewindow` came first it set
    /// `active_workspace` and the later `activeworkspace` saw the id already
    /// applied and skipped the animation: the pill stayed on the previous
    /// (empty) workspace while the occupied one was never highlighted.
    ///
    /// The animation is therefore driven by the SLOT, not by the id: if the
    /// slot the indicator should be on differs from where it is heading, it
    /// moves, no matter which event reported it.
    fn set_active_workspace(&mut self, ws: i64) {
        if ws <= 0 {
            return;
        }
        self.state.active_workspace = ws;
        for w in self.state.workspaces.iter_mut() {
            w.active = w.id == ws;
        }
        let shown = self.config.workspaces.shown.max(1) as i64;
        let group = (ws - 1) / shown;
        let first = group * shown + 1;
        let slot = (ws - first).max(0) as f32;
        if (self.indicator_target - slot as f64).abs() > 0.001 {
            self.indicator_target = slot as f64;
            // Leading edge 100 ms, trailing edge 300 ms: the pill stretches
            // while it travels.
            self.ind_lead.to(slot, 100);
            self.ind_trail.to(slot, 300);
        }
    }

    /// Advance every animation by `dt` seconds. Returns true when something
    /// moved, so the caller knows it must repaint.
    ///
    /// The motion lives in `maple_core::anim`: one engine for the whole shell.
    /// The bar used to run its own exponential follower with a 0.0008 epsilon,
    /// whose invisible tail kept it repainting at 60 fps for ~0.85 s after
    /// every workspace change.
    ///
    /// end4-pC's `AnimatedTabIndexPair`: the leading edge travels in 100 ms and
    /// the trailing edge in 300 ms. The gap between them is the stretch that
    /// reads as a liquid while the pill travels between two slots.
    fn animate(&mut self, dt: f32) -> bool {
        let mut dirty = false;
        dirty |= self.ind_lead.advance(dt);
        dirty |= self.ind_trail.advance(dt);
        dirty |= self.hover_lead.advance(dt);
        dirty |= self.hover_trail.advance(dt);
        dirty |= self.hover_alpha.advance(dt);

        // Occupancy per slot: 0 = empty, 1 = occupied. Drives the merged runs.
        let shown = self.config.workspaces.shown.max(1) as usize;
        if self.occ.len() != shown {
            self.occ.resize_with(shown, || maple_core::anim::Anim::new(0.0));
        }
        let group = ((self.state.active_workspace.max(1) - 1) / shown as i64) as i64;
        let first = group * shown as i64 + 1;
        for i in 0..shown {
            let id = first + i as i64;
            let occupied = self
                .state
                .workspaces
                .iter()
                .find(|w| w.id == id)
                .map(|w| !w.classes.is_empty())
                .unwrap_or(false);
            let target = if occupied { 1.0 } else { 0.0 };
            if (self.occ[i].target() - target).abs() > f32::EPSILON {
                self.occ[i].to(target, 160);
            }
            dirty |= self.occ[i].advance(dt);
        }
        dirty
    }

    /// Open or close the calendar popover.
    fn toggle_calendar(&mut self) {
        if self.calendar_open {
            self.calendar_open = false;
            self.calendar_reveal
                .to(0.0, self.config_animation_exit_ms());
            self.calendar_rows.clear();
            self.tz_scroll = 0.0;
            return;
        }
        self.calendar_open = true;
        self.calendar_month = None;
        self.calendar_reveal.snap(0.0);
        self.calendar_reveal.to(1.0, self.config_animation_enter_ms());
        self.tz_scroll = 0.0;
        // The timezone list forks `timedatectl` and is 598 lines long, so it is
        // read once, the first time the popover opens.
        if self.timezones.is_empty() {
            self.timezones = load_timezones();
        }
        if self.timezone.is_empty() {
            self.timezone = current_timezone();
        }
    }

    /// Enter duration for the popover, from the theme.
    fn config_animation_enter_ms(&self) -> u32 {
        maple_config::Config::load()
            .map(|c| c.theme().animation.element_move_enter_duration)
            .unwrap_or(400)
    }

    /// Exit duration for the popover, from the theme.
    fn config_animation_exit_ms(&self) -> u32 {
        maple_config::Config::load()
            .map(|c| c.theme().animation.element_move_exit_duration)
            .unwrap_or(200)
    }

    /// Run one row action of the calendar popover.
    fn fire_calendar(&mut self, action: CalendarAction) {
        match action {
            CalendarAction::PrevMonth => {
                let (y, m) = self.calendar_month.unwrap_or_else(|| {
                    let (ty, tm, _) = today_ymd();
                    (ty, tm)
                });
                self.calendar_month = Some(shift_month(y, m, -1));
            }
            CalendarAction::NextMonth => {
                let (y, m) = self.calendar_month.unwrap_or_else(|| {
                    let (ty, tm, _) = today_ymd();
                    (ty, tm)
                });
                self.calendar_month = Some(shift_month(y, m, 1));
            }
            CalendarAction::Today => {
                self.calendar_month = None;
            }
            CalendarAction::SetTimezone(tz) => {
                // Needs root: pkexec raises the polkit dialog the shell already
                // provides an agent for.
                let _ = std::process::Command::new("pkexec")
                    .args(["timedatectl", "set-timezone", &tz])
                    .spawn();
                self.timezone = tz;
            }
        }
    }
}

/// Every timezone the system knows, for the calendar popover.
fn load_timezones() -> Vec<String> {
    std::process::Command::new("timedatectl")
        .arg("list-timezones")
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The current system timezone name.
fn current_timezone() -> String {
    std::process::Command::new("timedatectl")
        .arg("show")
        .arg("--property=Timezone")
        .arg("--value")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

impl Module for Bar {
    /// The bar width and its exclusive zone follow the theme's vertical bar
    /// size, so changing the UI scale resizes the surface live.
    fn surface_size(&self, theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        let width = theme.pxi(theme.sizes.vertical_bar_width as f64);
        // While a fullscreen window is focused the bar releases its exclusive
        // zone so the game gets the whole screen and the mouse is not trapped.
        let zone = if self.state.fullscreen { 0 } else { width as i32 };
        Some((Some(width), None, zone))
    }

    /// Per-output geometry: the exclusive zone is released only on the screens
    /// that actually show a fullscreen window. A game on HDMI-A-1 must not
    /// blank the bar on the laptop panel.
    fn surface_size_for(
        &self,
        theme: &Theme,
        output: &str,
    ) -> Option<(Option<u32>, Option<u32>, i32)> {
        let bar_w = theme.pxi(theme.sizes.vertical_bar_width as f64);
        let hidden = self.hidden_on(output);
        let zone = if hidden { 0 } else { bar_w as i32 };
        // The surface is ALWAYS wide enough for the calendar popover, even when
        // it is closed.
        //
        // Resizing the layer surface on open/close was the reason the whole bar
        // re-animated: `apply_geometry` sets `configured = false` on a size
        // change, so the surface stops painting until the compositor sends a new
        // configure, and the frame that follows repaints everything from
        // scratch. With a fixed size there is no configure, no full clear and no
        // re-animation: only the popover's own reveal animates.
        //
        // The exclusive zone stays at the bar width, and `input_region` keeps
        // the empty area click-through, so a wide surface costs nothing.
        let width = bar_w + theme.pxi(CALENDAR_W);
        Some((Some(width), None, zone))
    }

    /// While a fullscreen window is focused the bar is click-through, so the
    /// pointer never gets stuck on the left edge during a game.
    fn input_region(&self, theme: &Theme, size: SurfaceSize) -> InputRegion {
        // Hidden during fullscreen: no input either, so the game gets every
        // click on the left edge.
        if self.hidden_on(size.output_name()) {
            return InputRegion::Empty;
        }
        // The surface is always wider than the bar (it reserves room for the
        // calendar popover), so the input region is ALWAYS restricted: the bar's
        // column, plus the popover's card while it is open. Without this the
        // reserved area would swallow every click on the desktop next to the bar.
        let bar_w = theme.px(theme.sizes.vertical_bar_width as f64) as i32;
        let h = size.height as i32;
        let mut rects = vec![(0, 0, bar_w, h)];
        if self.calendar_open {
            if let Some((_, clock_y, _, clock_h)) = self.clock_hit {
                let panel_h = theme.px(CALENDAR_H).min(size.height as f64 - theme.px(16.0));
                let mut py = clock_y + clock_h / 2.0 - panel_h / 2.0;
                py = py.clamp(
                    theme.px(8.0),
                    (size.height as f64 - panel_h - theme.px(8.0)).max(theme.px(8.0)),
                );
                let panel_w = (size.width as f64 - bar_w as f64).max(theme.px(120.0));
                rects.push((bar_w, py as i32, panel_w as i32, panel_h as i32));
            }
        }
        InputRegion::Rects(rects)
    }

    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.state.clock_hour = current_hour();
        self.state.clock_minute = current_minute();
        self.state.clock_date = current_date();
        let _ = theme;
        // Place the indicator on the active workspace without animating in.
        let ws = self.state.active_workspace.max(1);
        let shown = self.config.workspaces.shown.max(1) as i64;
        let group = (ws - 1) / shown;
        let first = group * shown + 1;
        let slot = (ws - first).max(0) as f32;
        self.indicator_target = slot as f64;
        // Snap every animated value to its target: a freshly spawned bar must
        // not animate in from slot 0.
        self.ind_lead.snap(slot);
        self.ind_trail.snap(slot);
        self.hover_lead.snap(slot);
        self.hover_trail.snap(slot);
        self.hover_alpha.snap(0.0);
        self.occ = vec![maple_core::anim::Anim::new(0.0); shown as usize];
        self.tray_visible = TRAY_VISIBLE;
        self.tray_open = false;
        self.clock.reset();
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // A fullscreen game owns the screen: paint nothing at all. Releasing
        // the exclusive zone was not enough — the bar kept drawing itself on
        // top of the game.
        //
        // Do NOT clear the hit rects here: `draw()` runs once per output and
        // the rects are shared, so clearing them from the hidden screen wiped
        // the ones the visible screen had just recorded and the hover/click
        // targets disappeared. The hidden screen accepts no input anyway
        // (`input_region` returns `Empty`), so stale rects are harmless.
        if self.hidden_on(size.output_name()) {
            return;
        }
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("bar");
        let h = size.height as f64;
        // The bar's own width, NOT the surface width: while the calendar
        // popover is open the surface is wider, and every bar element (the
        // background, the centred clock, the icons) must stay inside the bar's
        // column. Using the surface width shifted the whole bar to the middle
        // of the widened surface.
        let w = theme.px(theme.sizes.vertical_bar_width as f64);
        let cx = w / 2.0;

        // Transparent over the wallpaper (end4-pC: showBackground=false).
        if self.config.show_background {
            let bg = if self.config.follow_frame_color {
                theme.colors.by_name(&self.config.frame_color)
            } else {
                // `layer0` carries the global background transparency; the
                // per-component override (transparency_global off) has to be
                // honoured here too, so the bar follows its own slider.
                theme.surface_for("bar", 0)
            };
            fill_rounded(cr, 0.0, 0.0, w, h, 0.0, bg);
        }

        let icon_color = theme.colors.on_layer1;
        let icon_size = theme.fonts.size.larger as f64;
        let small = theme.fonts.size.small as f64;
        let smallest = theme.fonts.size.smallest as f64;
        let divider_color = theme.colors.outline_variant.transparentize(0.5);

        // ============================================================
        // ZONA 1 — WORKSPACES (arriba)
        // ============================================================
        let mut y = theme.px(16.0);
        let ws_button = theme.px(28.0);
        let shown = self.config.workspaces.shown.max(1) as usize;

        // Workspaces are grouped in blocks of `shown` (1-5, 6-10, ...) and the
        // group in view follows the active workspace. Taking the first `shown`
        // entries left the bar stuck on 1-5 when the user moved to 6 or 7.
        let all_ids: Vec<i64> = if self.state.workspaces.is_empty() {
            (1..=shown as i64).collect()
        } else {
            let mut ids: Vec<i64> = self.state
                .workspaces
                .iter()
                .filter(|w| w.id > 0)
                .map(|w| w.id)
                .collect();
            ids.sort_unstable();
            ids
        };

        // Block that contains the active workspace.
        let group = ((self.state.active_workspace.max(1) - 1) / shown as i64) as i64;
        let first = group * shown as i64 + 1;
        let last = first + shown as i64 - 1;

        // Always render exactly `shown` slots so the bar height is stable,
        // filling the gaps of the block whether or not they exist yet.
        let ws_list: Vec<Workspace> = (first..=last)
            .map(|id| {
                self.state
                    .workspaces
                    .iter()
                    .find(|w| w.id == id)
                    .cloned()
                    .unwrap_or(Workspace {
                        id,
                        name: id.to_string(),
                        active: false,
                        windows: 0,
                        classes: Vec::new(),
                        dominant: None,
                        dominant_title: None,
                    })
            })
            .collect();
        let _ = all_ids;

        self.ws_hits.clear();

        // ---- Workspace backgrounds, painted as merged runs ----
        //
        // These MUST be painted before the icons and numbers: they used to be
        // drawn after the content loop, so the active pill and the occupied
        // runs covered the app icons completely and every workspace looked
        // empty (only the number of the active one peeked through).
        //
        // The rule:
        //   * empty workspace  -> nothing painted at all
        //   * occupied         -> a soft `secondary_container` run
        //   * active           -> a soft `primary_container` run
        //   * adjacent slots of the same kind merge into ONE rounded run, so
        //     two occupied workspaces side by side read as a single shape.
        //
        // Every extent below is driven by the ANIMATED occupancy (`self.occ`),
        // not by the raw 0/1 state: that is what makes the run grow, shrink and
        // slide like a liquid instead of teleporting between slots.
        if !ws_list.is_empty() {
            let slot_h = ws_button;
            let pill = theme.px(22.0);
            let margin = (slot_h - pill) / 2.0;
            let base_y = theme.px(16.0);

            // Classify each visible slot: 0 = empty, 1 = occupied.
            //
            // The active workspace is NOT a separate kind. Treating it as one
            // split a merged run in two the moment the user moved into it
            // ("al moverme al espacio fusionado se desfusiona"). The active
            // slot is instead highlighted by tinting its own segment inside the
            // run, so the group keeps its single continuous shape.
            let kinds: Vec<u8> = ws_list
                .iter()
                .take(shown)
                .map(|ws| if ws.classes.is_empty() { 0 } else { 1 })
                .collect();

            // Union of the animated slot intervals, in slot units. A slot with
            // occupancy `o` covers `[i, i + o]`, so a run's edges slide in and
            // out smoothly and adjacent runs merge without any seam.
            let mut runs: Vec<(f64, f64)> = Vec::new();
            for (i, _) in kinds.iter().enumerate() {
                let o = self
                    .occ
                    .get(i)
                    .map(|a| a.value_f64())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                if o <= 0.001 {
                    continue;
                }
                let a = i as f64;
                let b = a + o;
                match runs.last_mut() {
                    // Touching or overlapping the previous run: extend it.
                    Some(last) if a <= last.1 + 0.001 => {
                        if b > last.1 {
                            last.1 = b;
                        }
                    }
                    _ => runs.push((a, b)),
                }
            }
            for (a, b) in runs {
                let top = base_y + a * slot_h + margin;
                let len = (b - a) * slot_h - (slot_h - pill);
                if len <= 0.5 {
                    continue;
                }
                fill_rounded(
                    cr,
                    cx - pill / 2.0,
                    top,
                    pill,
                    len,
                    pill / 2.0,
                    theme.colors.secondary_container,
                );
            }

            // ---- Active indicator: a trailing pill ----
            //
            // end4-pC's `TrailingIndicator`: two followers of the same target,
            // the leading edge fast (100 ms) and the trailing edge slow
            // (300 ms). The gap between them is the stretch that reads as a
            // liquid while the pill travels between two slots.
            let inset = theme.px(2.0);
            let thickness = (pill - inset * 2.0).max(1.0);
            let lead = self.ind_lead.value_f64();
            let trail = self.ind_trail.value_f64();
            let lo = lead.min(trail);
            let hi = lead.max(trail);
            let a_top = base_y + lo * slot_h + margin + inset;
            let a_len = (hi - lo) * slot_h + thickness;
            fill_rounded(
                cr,
                cx - thickness / 2.0,
                a_top,
                thickness,
                a_len,
                thickness / 2.0,
                theme.colors.primary_container,
            );

            // ---- Hover indicator: the same trailing pill, tinted ----
            //
            // end4-pC paints a `StateLayer` hover (8 % of `primary`) inside a
            // trailing indicator that follows the pointer. Only the screen the
            // pointer is actually on gets it.
            let on_pointer_screen = self.pointer_output.is_empty()
                || self.pointer_output == size.output_name();
            let hover_alpha = self.hover_alpha.value_f64();
            if on_pointer_screen && hover_alpha > 0.002 {
                let hlead = self.hover_lead.value_f64();
                let htrail = self.hover_trail.value_f64();
                let hlo = hlead.min(htrail);
                let hhi = hlead.max(htrail);
                let h_top = base_y + hlo * slot_h + margin + inset;
                let h_len = (hhi - hlo) * slot_h + thickness;
                let tint = theme.colors.primary.with_alpha((0.08 * hover_alpha) as f32);
                fill_rounded(
                    cr,
                    cx - thickness / 2.0,
                    h_top,
                    thickness,
                    h_len,
                    thickness / 2.0,
                    tint,
                );
            }
        }

        // ---- Workspace content: app icon or number, ON TOP of the runs ----
        for (idx, ws) in ws_list.iter().take(shown).enumerate() {
            let active = ws.active || ws.id == self.state.active_workspace;
            let cy = y + ws_button / 2.0;

            // Every workspace is clickable, including empty ones, so the user
            // can switch to a fresh workspace from the bar.
            self.ws_hits.push((0.0, y, w, ws_button, ws.id));

            // Foreground must contrast with the run painted behind it:
            // active sits on `primary_container`, occupied on
            // `secondary_container`, empty on nothing.
            let fg = if active {
                theme.colors.on_primary_container
            } else if !ws.classes.is_empty() {
                theme.colors.on_secondary_container
            } else {
                theme.colors.on_layer1_inactive
            };

            if !ws.classes.is_empty() {
                // end4-pC shows ONE icon per occupied workspace: the app with
                // the largest window (`biggestWindowForWorkspace`), not the last
                // one stacked. `dominant` carries that class.
                let class = ws
                    .dominant
                    .as_deref()
                    .or_else(|| ws.classes.last().map(|s| s.as_str()))
                    .unwrap_or("");
                // Prefer the app's REAL icon. The Material Symbol mapping is
                // only a fallback for windows whose .desktop entry cannot be
                // resolved (every browser used to look identical).
                let title = ws.dominant_title.as_deref().unwrap_or("");
                // end4-pC grows the icon slightly on the active workspace
                // (`workspaceIconSize` vs `workspaceIconSizeShrinked`).
                let icon_px = if active {
                    theme.px(18.0)
                } else {
                    theme.px(16.0)
                };
                // `use_real_app_icons` was a dead config flag: nothing read it,
                // so turning it off in Ajustes changed nothing. Honour it now.
                let drawn = self.config.use_real_app_icons
                    && maple_core::appicon::draw_app_icon(
                        cr,
                        class,
                        title,
                        icon_px,
                        cx,
                        cy,
                    );
                if !drawn {
                    let icon = class_icon(class);
                    draw_icon(cr, theme, icon, theme.px(15.0), fg, 1.0, cx, cy);
                }
            } else {
                let label = ws.id.to_string();
                let (tw, th) = measure_text(&label, &theme.fonts.family.numbers, small, pango::Weight::Bold);
                draw_text(
                    cr,
                    &label,
                    &theme.fonts.family.numbers,
                    small,
                    pango::Weight::Bold,
                    fg,
                    1.0,
                    cx - tw / 2.0,
                    cy - th / 2.0,
                    None,
                    false,
                );
            }
            let _ = idx;
            y += ws_button;
        }

        // Block indicator (1-5 / 6-10 / …) so the user knows the bar is
        // showing a later workspace group.
        if last > shown as i64 {
            let label = format!("{first}-{last}");
            let (lw, _lh) = measure_text(
                &label,
                &theme.fonts.family.numbers,
                smallest,
                pango::Weight::Medium,
            );
            draw_text(
                cr,
                &label,
                &theme.fonts.family.numbers,
                smallest,
                pango::Weight::Medium,
                icon_color,
                0.5,
                cx - lw / 2.0,
                y + theme.px(2.0),
                None,
                false,
            );
            y += theme.px(16.0);
        }

        // ============================================================
        // DIVISOR 1
        // ============================================================
        y += theme.px(6.0);
        if self.config.show_dividers {
            let dw = theme.px(20.0);
            fill_rounded(cr, cx - dw / 2.0, y, dw, theme.px(1.5), theme.px(0.75), divider_color);
            y += theme.px(10.0);
        }

        // ============================================================
        // ZONA 2 — RECURSOS (CPU / RAM)
        // ============================================================
        // The whole zone is one hover target: hovering it opens the detailed
        // resources popup, exactly like end4-pC's `ResourcesPopup`. The rect
        // used to be declared and read but NEVER assigned, so the popup could
        // not be opened by hover (or by click) at all.
        let ring = theme.px(22.0);
        let resources_top = y;
        if self.config.resources.always_show_cpu {
            let ring_cy = y + ring / 2.0;
            let cpu_warn = self.state.cpu_percent * 100.0 >= self.config.resources.cpu_warning_threshold as f64;
            let cpu_color = if cpu_warn { theme.colors.error } else { theme.colors.on_secondary_container };
            if self.config.resources.style == "outline" {
                paint_circular_outline(
                    cr,
                    cx,
                    ring_cy,
                    ring / 2.0,
                    theme.rounding.unsharpen as f64,
                    self.state.cpu_percent,
                    theme.colors.layer2,
                    cpu_color,
                );
            } else {
                paint_circular_progress(
                    cr,
                    cx,
                    ring_cy,
                    ring / 2.0,
                    theme.rounding.unsharpen as f64,
                    self.state.cpu_percent,
                    theme.colors.layer2,
                    cpu_color,
                );
            }
            draw_icon(cr, theme, "planner_review", theme.px(14.0), theme.colors.on_secondary_container, 1.0, cx, ring_cy);
            y += ring + theme.px(8.0);
        }

        if self.config.resources.always_show_ram {
            let mem_cy = y + ring / 2.0;
            let mem_warn = self.state.mem_percent * 100.0 >= self.config.resources.memory_warning_threshold as f64;
            let mem_color = if mem_warn { theme.colors.error } else { theme.colors.on_secondary_container };
            paint_circular_progress(
                cr,
                cx,
                mem_cy,
                ring / 2.0,
                theme.rounding.unsharpen as f64,
                self.state.mem_percent,
                theme.colors.layer2,
                mem_color,
            );
            draw_icon(cr, theme, "memory", theme.px(14.0), theme.colors.on_secondary_container, 1.0, cx, mem_cy);
            y += ring + theme.px(8.0);
        }

        // Record the resource zone as a hover/click target. When neither ring
        // is shown there is nothing to hover, so the rect stays empty.
        if self.config.resources.always_show_cpu || self.config.resources.always_show_ram {
            let zone_h = (y - resources_top).max(ring);
            self.resources_hit = Some((
                cx - ring / 2.0 - theme.px(4.0),
                resources_top - theme.px(2.0),
                ring + theme.px(8.0),
                zone_h + theme.px(4.0),
            ));
        } else {
            self.resources_hit = None;
        }

        // ============================================================
        // ZONA 3 — RELOJ (centrado verticalmente)
        // ============================================================
        let time_size = theme.fonts.size.large as f64;
        let clock_block_h = time_size * 2.0 + theme.px(18.0);
        let mut cy = (h - clock_block_h) / 2.0;
        let clock_top = cy;

        // Highlight the clock block BEFORE painting the digits: painting it
        // afterwards covered the time with a solid pill.
        let clock_hl_h = clock_block_h + theme.px(8.0);
        if self.calendar_open {
            fill_rounded(
                cr,
                theme.px(2.0),
                clock_top - theme.px(4.0),
                w - theme.px(4.0),
                clock_hl_h,
                theme.rounding.normal as f64,
                theme.colors.primary_container.with_alpha(0.5),
            );
        } else if self.hovered == Some(CLOCK_HIT) {
            fill_rounded(
                cr,
                theme.px(2.0),
                clock_top - theme.px(4.0),
                w - theme.px(4.0),
                clock_hl_h,
                theme.rounding.normal as f64,
                theme.colors.layer2_hover,
            );
        }

        let (hw, hh) = measure_text(&self.state.clock_hour, &theme.fonts.family.numbers, time_size, pango::Weight::Normal);
        draw_text(
            cr,
            &self.state.clock_hour,
            &theme.fonts.family.numbers,
            time_size,
            pango::Weight::Normal,
            icon_color,
            1.0,
            cx - hw / 2.0,
            cy,
            None,
            false,
        );
        cy += hh - 4.0;
        let (mw, mh) = measure_text(&self.state.clock_minute, &theme.fonts.family.numbers, time_size, pango::Weight::Normal);
        draw_text(
            cr,
            &self.state.clock_minute,
            &theme.fonts.family.numbers,
            time_size,
            pango::Weight::Normal,
            icon_color,
            1.0,
            cx - mw / 2.0,
            cy,
            None,
            false,
        );
        cy += mh + 2.0;
        if self.config.clock.show_date {
            let (dw, dh) = measure_text(&self.state.clock_date, &theme.fonts.family.numbers, smallest, pango::Weight::Normal);
            draw_text(
                cr,
                &self.state.clock_date,
                &theme.fonts.family.numbers,
                smallest,
                pango::Weight::Normal,
                icon_color,
                0.75,
                cx - dw / 2.0,
                cy,
                None,
                false,
            );
            let _ = dh;
        }

        // The clock is a click target: the calendar popover grows out of it, to
        // the right of the bar. The rect covers the whole time block plus the
        // date, so the hit area matches what the user sees as "the clock".
        let clock_bottom = cy + smallest + theme.px(4.0);
        self.clock_hit = Some((
            0.0,
            clock_top - theme.px(4.0),
            w,
            (clock_bottom - clock_top) + theme.px(8.0),
        ));

        // Launcher button: opens maple-launcher through its Unix socket.
        // Anchored to the BOTTOM of the bar (the user asked for the bottom-left
        // corner), not floating under the clock in the middle.
        let launcher_cy = h - theme.px(24.0);
        let launcher_hovered = self.hovered == Some(LAUNCHER_HIT);
        if launcher_hovered {
            let r = theme.px(15.0);
            fill_rounded(
                cr,
                cx - r,
                launcher_cy - r,
                r * 2.0,
                r * 2.0,
                r,
                theme.colors.primary_container,
            );
        }
        draw_icon(
            cr,
            theme,
            "apps",
            icon_size,
            if launcher_hovered { theme.colors.on_primary_container } else { icon_color },
            1.0,
            cx,
            launcher_cy,
        );
        self.launcher_hit = Some((0.0, launcher_cy - theme.px(16.0), w, theme.px(32.0)));

        // ============================================================
        // ZONA 4 — ESTADO (abajo, agrupado)
        // ============================================================
        // Build the list of status icons that are enabled, then lay them out
        // bottom-up so the power button always sits at the very bottom.
        let mut status_icons: Vec<(&str, String, maple_theme::Rgba)> = Vec::new();
        // Volume moved to the right-side dock.
        if self.status_enabled("microphone") && self.state.mic_muted {
            status_icons.push(("mic_off", String::new(), icon_color));
        }
        // Wi-Fi and Bluetooth moved to the right-side dock (`sidedock`), which
        // is where the user opens the sidebar from. Keeping them here too
        // duplicated every status icon on both edges of the screen.
        if self.status_enabled("battery") {
            if let Some(bat) = self.state.battery_percent {
                let color = if self.state.battery_charging {
                    theme.colors.success
                } else if bat <= 15 {
                    theme.colors.error
                } else {
                    icon_color
                };
                status_icons.push(("battery_full", String::new(), color));
            }
        }

        // The power button moved to the right-side dock: the left bar keeps
        // only the launcher at the bottom.
        let mut by = h - theme.px(16.0);
        by -= theme.px(22.0);
        by -= theme.px(34.0);

        // Divider above the status icons.
        if self.config.show_dividers {
            let dw = theme.px(20.0);
            fill_rounded(cr, cx - dw / 2.0, by, dw, theme.px(1.5), theme.px(0.75), divider_color);
            by -= theme.px(10.0);
        }

        // ---- Tray: background apps (Discord, Telegram, ZapZap…) ----
        //
        // Windows-style overflow: only the first `TRAY_VISIBLE` icons stay on
        // the bar; the rest live in a box that the chevron opens. The box is
        // painted AFTER the strip so it floats over the bar instead of being
        // clipped by it.
        self.tray_hits.clear();
        self.tray_box_hits.clear();
        self.tray_toggle_hit = None;
        let tray_total = self.state.tray.len();
        let tray_visible = self.tray_visible.min(tray_total);
        let tray_overflow = tray_total > tray_visible;
        let mut tray_anchor_y = by;
        for (i, item) in self.state.tray.iter().take(tray_visible).enumerate() {
            by -= theme.px(24.0);
            let hit = (0.0, by, w, theme.px(24.0));
            self.tray_hits.push((hit.0, hit.1, hit.2, hit.3, item.service.clone(), item.path.clone()));
            let hovered = self.hovered == Some(TRAY_HIT_BASE + i);
            if hovered {
                let r = theme.px(11.0);
                fill_rounded(
                    cr,
                    cx - r,
                    by + theme.px(12.0) - r,
                    r * 2.0,
                    r * 2.0,
                    r,
                    theme.colors.layer2_hover,
                );
            }
            // The SNI icon field is either a themed icon name or a file path.
            let drawn = !item.icon.is_empty()
                && maple_core::appicon::draw_icon_name(
                    cr,
                    &item.icon,
                    theme.px(16.0),
                    cx,
                    by + theme.px(12.0),
                    icon_color,
                );
            if !drawn {
                draw_icon(
                    cr,
                    theme,
                    "notifications",
                    theme.px(16.0),
                    icon_color,
                    0.9,
                    cx,
                    by + theme.px(12.0),
                );
            }
        }
        if tray_overflow {
            // Chevron: opens the box with the hidden icons.
            by -= theme.px(24.0);
            tray_anchor_y = by;
            let hit = (0.0, by, w, theme.px(24.0));
            self.tray_toggle_hit = Some(hit);
            let hovered = self.hovered == Some(TRAY_TOGGLE_HIT);
            if hovered || self.tray_open {
                let r = theme.px(11.0);
                fill_rounded(
                    cr,
                    cx - r,
                    by + theme.px(12.0) - r,
                    r * 2.0,
                    r * 2.0,
                    r,
                    theme.colors.layer2_hover,
                );
            }
            draw_icon(
                cr,
                theme,
                if self.tray_open { "expand_less" } else { "expand_more" },
                theme.px(18.0),
                icon_color,
                0.9,
                cx,
                by + theme.px(12.0),
            );
        }

        // Status icons stacked bottom-up, each with a hover highlight.
        self.status_hits.clear();
        for (i, (icon, _label, color)) in status_icons.iter().rev().enumerate() {
            by -= theme.px(24.0);
            let hit = (0.0, by, w, theme.px(24.0));
            self.status_hits.push(hit);
            let hovered = self.hovered == Some(STATUS_HIT_BASE + i);
            if hovered {
                let r = theme.px(11.0);
                fill_rounded(
                    cr,
                    cx - r,
                    by + theme.px(12.0) - r,
                    r * 2.0,
                    r * 2.0,
                    r,
                    theme.colors.layer2_hover,
                );
            }
            draw_icon(cr, theme, icon, icon_size, *color, 1.0, cx, by + theme.px(12.0));
        }

        // Divider above the status group.
        if self.config.show_dividers && !status_icons.is_empty() {
            by -= theme.px(8.0);
            let dw = theme.px(20.0);
            fill_rounded(cr, cx - dw / 2.0, by, dw, theme.px(1.5), theme.px(0.75), divider_color);
        }

        // Keyboard layout indicator (small text, above the status group).
        if self.status_enabled("kbLayout") {
            by -= theme.px(20.0);
            let (kw, kh) = measure_text(&self.state.kb_layout, &theme.fonts.family.main, smallest, pango::Weight::Medium);
            draw_text(
                cr,
                &self.state.kb_layout,
                &theme.fonts.family.main,
                smallest,
                pango::Weight::Medium,
                icon_color,
                0.7,
                cx - kw / 2.0,
                by + theme.px(10.0) - kh / 2.0,
                None,
                false,
            );
        }

        // ---- Tray overflow box (Windows-style) ----
        //
        // Painted last so it floats over the strip: the surface is only as
        // wide as the bar, so the box is drawn inside it, anchored to the
        // chevron and growing upward. It lists the icons that did not fit on
        // the bar, each with its app title.
        if self.tray_open && tray_overflow {
            let hidden: Vec<&TrayItem> = self.state.tray.iter().skip(tray_visible).collect();
            let box_w = theme.px(TRAY_BOX_W).min(w - theme.px(4.0)).max(theme.px(60.0));
            let box_x = (w - box_w).max(0.0);
            let row_h = theme.px(TRAY_BOX_ROW);
            let pad = theme.px(TRAY_BOX_PAD);
            let box_h = pad * 2.0 + row_h * hidden.len() as f64;
            let box_y = (tray_anchor_y - box_h - theme.px(4.0)).max(theme.px(4.0));
            let radius = theme.rounding.normal as f64;
            let bg = theme.surface_for("bar", 2);
            fill_rounded(cr, box_x, box_y, box_w, box_h, radius, bg);
            stroke_rounded(
                cr,
                box_x,
                box_y,
                box_w,
                box_h,
                radius,
                1.0,
                theme.colors.outline_variant.with_alpha(0.35),
            );
            let mut ry = box_y + pad;
            for (i, item) in hidden.iter().enumerate() {
                let hit = (box_x, ry, box_w, row_h);
                self.tray_box_hits.push((
                    hit.0,
                    hit.1,
                    hit.2,
                    hit.3,
                    item.service.clone(),
                    item.path.clone(),
                ));
                if self.hovered == Some(TRAY_BOX_HIT_BASE + i) {
                    fill_rounded(
                        cr,
                        box_x + theme.px(2.0),
                        ry + theme.px(1.0),
                        box_w - theme.px(4.0),
                        row_h - theme.px(2.0),
                        theme.rounding.small as f64,
                        theme.colors.layer2_hover,
                    );
                }
                let icon_cx = box_x + pad + theme.px(10.0);
                let icon_cy = ry + row_h / 2.0;
                let drawn = !item.icon.is_empty()
                    && maple_core::appicon::draw_icon_name(
                        cr,
                        &item.icon,
                        theme.px(16.0),
                        icon_cx,
                        icon_cy,
                        icon_color,
                    );
                if !drawn {
                    draw_icon(
                        cr,
                        theme,
                        "notifications",
                        theme.px(16.0),
                        icon_color,
                        0.9,
                        icon_cx,
                        icon_cy,
                    );
                }
                let label = if item.title.is_empty() {
                    item.service.rsplit('.').next().unwrap_or("app").to_string()
                } else {
                    item.title.clone()
                };
                let text_x = box_x + pad + theme.px(26.0);
                let text_w = (box_x + box_w - pad - text_x).max(theme.px(20.0));
                let (_, th) = measure_text(&label, &theme.fonts.family.main, smallest, pango::Weight::Normal);
                draw_text(
                    cr,
                    &label,
                    &theme.fonts.family.main,
                    smallest,
                    pango::Weight::Normal,
                    icon_color,
                    1.0,
                    text_x,
                    icon_cy - th / 2.0,
                    Some(text_w),
                    true,
                );
                ry += row_h;
            }
        }

        // ---- Calendar popover ----
        //
        // Painted last so it floats over the strip. The bar is a narrow vertical
        // surface anchored to the left edge, so the popover grows to the RIGHT
        // of the clock, out of the bar.
        self.draw_calendar_popover(cr, theme, size);
    }

    fn event(&mut self, ev: ModuleEvent, theme: &Theme) -> Flow {
        self.handle_event(ev, theme)
    }
}

impl Bar {
    /// The calendar popover: month grid plus the timezone list.
    ///
    /// It grows out of the clock to the right of the bar. The bar's surface is
    /// only as wide as the bar itself, so the popover is painted INSIDE it and
    /// clipped: that is why the bar's surface width grows while it is open (see
    /// `surface_size`).
    fn draw_calendar_popover(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        self.calendar_rows.clear();
        if !self.calendar_open {
            return;
        }
        let reveal = self.calendar_reveal.value_f64();
        if reveal <= 0.001 {
            return;
        }
        let Some((_, clock_y, _, clock_h)) = self.clock_hit else { return };
        let w = size.width as f64;
        let h = size.height as f64;

        let pad = theme.px(12.0);
        // The popover is the SAME body as the bar, growing out of the clock to
        // the right: no gap, no border, no shadow, and the bar's own background
        // colour. Its width is animated, anchored at the bar's right edge, so it
        // unfolds from the clock instead of sliding in from nowhere.
        let bar_w = theme.px(theme.sizes.vertical_bar_width as f64);
        let full_w = (w - bar_w).max(theme.px(120.0));
        let panel_w = full_w * reveal;
        let panel_h = theme.px(CALENDAR_H).min(h - theme.px(16.0));
        // Anchor the top edge to the clock, then clamp inside the surface.
        let mut py = clock_y + clock_h / 2.0 - panel_h / 2.0;
        py = py.clamp(theme.px(8.0), (h - panel_h - theme.px(8.0)).max(theme.px(8.0)));
        let x = bar_w;
        let radius = theme.rounding.large as f64;
        // The popover body is OPAQUE, unlike the bar itself.
        //
        // `surface_for` and `by_name` both carry the global transparency, which
        // is fine for the thin bar (it blends with the wallpaper) but makes the
        // calendar unreadable: the window behind showed through the grid. The
        // `*_base` tokens are the opaque layer colours, and the alpha is forced
        // to 1 so no transparency setting can leak into the body.
        // `by_name` returns the TRANSLUCENT token (`layer0` carries the global
        // transparency), so forcing alpha 1 on it still left the window behind
        // visible: the colour itself was already premultiplied against the
        // wallpaper. The opaque `*_base` tokens are the only ones that give a
        // solid body, so the popover always uses one of those.
        let bg = if self.config.follow_frame_color {
            match self.config.frame_color.as_str() {
                "layer0" | "layer0Border" => theme.colors.layer0_base,
                "layer1" => theme.colors.layer1_base,
                "primary" => theme.colors.primary,
                "secondary" => theme.colors.secondary,
                "tertiary" => theme.colors.tertiary,
                "primaryContainer" => theme.colors.primary_container,
                "secondaryContainer" => theme.colors.secondary_container,
                "tertiaryContainer" => theme.colors.tertiary_container,
                _ => theme.colors.layer2_base,
            }
            .with_alpha(1.0)
        } else {
            theme.colors.layer2_base.with_alpha(1.0)
        };
        // Rounded only on the RIGHT corners: the left side merges into the bar.
        fill_rounded_corners(cr, x, py, panel_w, panel_h, 0.0, radius, radius, 0.0, bg);

        cr.save().ok();
        cr.rectangle(x, py, panel_w, panel_h);
        cr.clip();

        let (year, month) = self
            .calendar_month
            .unwrap_or_else(|| {
                let (y, m, _) = today_ymd();
                (y, m)
            });
        let month_names = [
            "Enero", "Febrero", "Marzo", "Abril", "Mayo", "Junio",
            "Julio", "Agosto", "Septiembre", "Octubre", "Noviembre", "Diciembre",
        ];
        let title = format!("{} {}", month_names[(month - 1) as usize], year);
        let mut cy = py + pad;

        // Header: month title, with prev/next arrows.
        draw_text(
            cr,
            &title,
            &theme.fonts.family.title,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            reveal,
            x + pad,
            cy,
            Some(panel_w - pad * 2.0 - theme.px(56.0)),
            true,
        );
        let arrow_y = cy + theme.px(8.0);
        let arrow_r = theme.px(12.0);
        let next_x = x + panel_w - pad - arrow_r;
        let prev_x = next_x - arrow_r * 2.0 - theme.px(4.0);
        for (ax, icon, action) in [
            (prev_x, "chevron_left", CalendarAction::PrevMonth),
            (next_x, "chevron_right", CalendarAction::NextMonth),
        ] {
            draw_icon(
                cr,
                theme,
                icon,
                theme.px(16.0),
                theme.colors.on_layer1,
                reveal * 0.8,
                ax,
                arrow_y,
            );
            self.calendar_rows.push((
                ax - arrow_r,
                arrow_y - arrow_r,
                arrow_r * 2.0,
                arrow_r * 2.0,
                action,
            ));
        }
        cy += theme.px(26.0);

        // Weekday header, Monday first.
        let days = ["L", "M", "X", "J", "V", "S", "D"];
        let grid_w = panel_w - pad * 2.0;
        let cell_w = grid_w / 7.0;
        for (i, d) in days.iter().enumerate() {
            let (dw, _) = measure_text(
                d,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Semibold,
            );
            draw_text(
                cr,
                d,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Semibold,
                theme.colors.on_layer1,
                reveal * 0.5,
                x + pad + i as f64 * cell_w + (cell_w - dw) / 2.0,
                cy,
                None,
                false,
            );
        }
        cy += theme.px(16.0);

        // Day grid. `weekday_of_first` returns 0 for Monday.
        let first = weekday_of_first(year, month);
        let total = days_in_month(year, month);
        let (ty, tm, td) = today_ymd();
        let cell_h = theme.px(26.0);
        let mut col = first;
        let mut row = 0usize;
        for day in 1..=total {
            let dx = x + pad + col as f64 * cell_w;
            let dy = cy + row as f64 * cell_h;
            let is_today = year == ty && month == tm && day == td;
            if is_today {
                fill_rounded(
                    cr,
                    dx + cell_w / 2.0 - theme.px(11.0),
                    dy + cell_h / 2.0 - theme.px(11.0),
                    theme.px(22.0),
                    theme.px(22.0),
                    theme.px(11.0),
                    theme.colors.primary,
                );
            }
            let label = day.to_string();
            let (lw, lh) = measure_text(
                &label,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                if is_today {
                    pango::Weight::Bold
                } else {
                    pango::Weight::Normal
                },
            );
            draw_text(
                cr,
                &label,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                if is_today {
                    pango::Weight::Bold
                } else {
                    pango::Weight::Normal
                },
                if is_today {
                    theme.colors.on_primary
                } else {
                    theme.colors.on_layer1
                },
                reveal,
                dx + (cell_w - lw) / 2.0,
                dy + (cell_h - lh) / 2.0,
                None,
                false,
            );
            col += 1;
            if col >= 7 {
                col = 0;
                row += 1;
            }
        }
        cy += (row as f64 + 1.0) * cell_h + theme.px(8.0);

        // "Today" button, to come back after browsing other months.
        if self.calendar_month.is_some() {
            let btn_w = theme.px(70.0);
            let btn_h = theme.px(24.0);
            fill_rounded(
                cr,
                x + pad,
                cy,
                btn_w,
                btn_h,
                btn_h / 2.0,
                theme.colors.primary_container,
            );
            draw_text(
                cr,
                "Hoy",
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_primary_container,
                reveal,
                x + pad + theme.px(20.0),
                cy + theme.px(4.0),
                None,
                false,
            );
            self.calendar_rows.push((
                x + pad,
                cy,
                btn_w,
                btn_h,
                CalendarAction::Today,
            ));
            cy += btn_h + theme.px(8.0);
        }

        // Timezone: only the CURRENT one, as a single line.
        //
        // The full list is 598 entries and turned the calendar into a scrolling
        // wall of text. The popover shows the active zone; changing it is a
        // system setting, not something to browse from a clock popover.
        paint_divider(cr, theme, x + pad, cy, grid_w, theme.px(1.0));
        cy += theme.px(8.0);
        draw_icon(
            cr,
            theme,
            "public",
            theme.px(13.0),
            theme.colors.on_layer1,
            reveal * 0.6,
            x + pad + theme.px(6.0),
            cy + theme.px(7.0),
        );
        let tz_label = if self.timezone.is_empty() {
            "Zona horaria desconocida".to_string()
        } else {
            self.timezone.clone()
        };
        draw_text(
            cr,
            &tz_label,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            reveal * 0.85,
            x + pad + theme.px(18.0),
            cy,
            Some(grid_w - theme.px(20.0)),
            true,
        );

        cr.restore().ok();
    }
}

impl Bar {
    fn handle_event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Tick => {
                // Clock only changes once a minute; only touch it then.
                let h = current_hour();
                let m = current_minute();
                let mut dirty = false;
                if h != self.state.clock_hour || m != self.state.clock_minute {
                    self.state.clock_hour = h;
                    self.state.clock_minute = m;
                    self.state.clock_date = current_date();
                    dirty = true;
                }
                // Advance every animation with the shared engine. `dt` is the
                // real elapsed time, so the motion looks the same at 60 and
                // 120 Hz.
                let dt = self.clock.tick();
                if self.animate(dt) {
                    dirty = true;
                }
                // The calendar popover's reveal is driven by the same engine.
                if self.calendar_reveal.advance(dt) {
                    dirty = true;
                }
                // Hover dwell on the resource zone: open the popup after a
                // short delay so merely passing over the bar does not flash it.
                if let Some(since) = self.resources_hover_since {
                    if !self.resources_opened_by_hover
                        && since.elapsed() >= std::time::Duration::from_millis(250)
                    {
                        self.resources_opened_by_hover = true;
                        toggle_module("resources");
                    }
                }
                if dirty {
                    // While the calendar is animating the surface width follows
                    // the reveal, so the compositor has to resize.
                    if self.calendar_open && self.calendar_reveal.is_running() {
                        return Flow::Redraw;
                    }
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::Bus(msg) => match msg.topic.as_str() {
                "hyprland.workspaces" => {
                    if let Some(arr) = msg.payload.as_array() {
                        self.state.workspaces = arr
                            .iter()
                            .map(|v| {
                                let id = v["id"].as_i64().unwrap_or(0);
                                // Preserve the window classes already known
                                // for this workspace (they arrive on a
                                // separate `hyprland.clients` topic).
                                let prev = self.state.workspaces.iter().find(|w| w.id == id);
                                let classes = prev.map(|w| w.classes.clone()).unwrap_or_default();
                                let dominant = prev.and_then(|w| w.dominant.clone());
                                let dominant_title = prev.and_then(|w| w.dominant_title.clone());
                                Workspace {
                                    id,
                                    name: v["name"].as_str().unwrap_or("").to_string(),
                                    active: id == self.state.active_workspace,
                                    windows: classes.len() as u8,
                                    classes,
                                    dominant,
                                    dominant_title,
                                }
                            })
                            .collect();
                    }
                    Flow::Redraw
                }
                "hyprland.activeworkspace" => {
                    // Authoritative active workspace: works even when the
                    // workspace has no windows (activewindow reports 0 then).
                    if let Some(ws) = msg.payload["id"].as_i64() {
                        self.set_active_workspace(ws);
                    }
                    Flow::Redraw
                }
                "hyprland.activewindow" => {
                    if let Some(ws) = msg.payload["workspace"]["id"].as_i64() {
                        if ws > 0 {
                            self.set_active_workspace(ws);
                        }
                    }
                    Flow::Redraw
                }
                "resources.state" => {
                    self.state.cpu_percent = msg.payload["cpu_percent"].as_f64().unwrap_or(0.0) / 100.0;
                    self.state.mem_percent = msg.payload["mem_percent"].as_f64().unwrap_or(0.0) / 100.0;
                    Flow::Redraw
                }
                "audio.state" => {
                    self.state.volume = msg.payload["volume"].as_f64().unwrap_or(0.0);
                    self.state.muted = msg.payload["muted"].as_bool().unwrap_or(false);
                    self.state.mic_muted = msg.payload["mic_muted"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "network.state" => {
                    self.state.wifi_icon = msg.payload["icon"].as_str().unwrap_or("wifi_find").to_string();
                    Flow::Redraw
                }
                "bluetooth.state" => {
                    self.state.bluetooth_available = msg.payload["available"].as_bool().unwrap_or(false);
                    self.state.bluetooth_icon = msg
                        .payload["icon"]
                        .as_str()
                        .unwrap_or("bluetooth_disabled")
                        .to_string();
                    Flow::Redraw
                }
                "battery.state" => {
                    self.state.battery_percent = msg.payload["percent"].as_u64().map(|v| v as u8);
                    self.state.battery_charging = msg.payload["charging"].as_bool().unwrap_or(false);
                    Flow::Redraw
                }
                "weather.state" => {
                    self.state.weather_temp = msg.payload["temp"].as_str().map(String::from);
                    self.state.weather_icon = msg.payload["icon"].as_str().unwrap_or("cloud").to_string();
                    Flow::Redraw
                }
                "hyprland.kblayout" => {
                    self.state.kb_layout = msg.payload["layout"].as_str().unwrap_or("us").to_string();
                    Flow::Redraw
                }
                "hyprland.clients" => {
                    // Rebuild the per-workspace window class lists so each
                    // workspace can render its app icon.
                    if let Some(arr) = msg.payload.as_array() {
                        // Per workspace: every class, plus the class of the
                        // window with the largest area (end4-pC's
                        // `biggestWindowForWorkspace`). Ties break on the most
                        // recently focused window, then on stacking order.
                        struct WsInfo {
                            classes: Vec<String>,
                            dominant: Option<String>,
                            dominant_title: Option<String>,
                            best_area: i64,
                            best_focus: i64,
                        }
                        let mut by_ws: std::collections::HashMap<i64, WsInfo> =
                            std::collections::HashMap::new();
                        for c in arr {
                            let ws = c["workspace"].as_i64().unwrap_or(0);
                            let class = c["class"].as_str().unwrap_or("").to_string();
                            if class.is_empty() {
                                continue;
                            }
                            // Skip windows the compositor is not showing.
                            if !c["mapped"].as_bool().unwrap_or(true)
                                || c["hidden"].as_bool().unwrap_or(false)
                            {
                                continue;
                            }
                            let area = c["width"].as_i64().unwrap_or(0)
                                * c["height"].as_i64().unwrap_or(0);
                            let focus = c["focus"].as_i64().unwrap_or(i64::MAX);
                            let title = c["title"].as_str().unwrap_or("").to_string();
                            let entry = by_ws.entry(ws).or_insert_with(|| WsInfo {
                                classes: Vec::new(),
                                dominant: None,
                                dominant_title: None,
                                best_area: -1,
                                best_focus: i64::MAX,
                            });
                            entry.classes.push(class.clone());
                            let bigger = area > entry.best_area;
                            let same_but_focused = area == entry.best_area && focus < entry.best_focus;
                            if bigger || same_but_focused {
                                entry.best_area = area;
                                entry.best_focus = focus;
                                entry.dominant = Some(class);
                                entry.dominant_title = Some(title);
                            }
                        }
                        for ws in self.state.workspaces.iter_mut() {
                            match by_ws.get(&ws.id) {
                                Some(info) => {
                                    ws.classes = info.classes.clone();
                                    ws.dominant = info.dominant.clone();
                                    ws.dominant_title = info.dominant_title.clone();
                                }
                                None => {
                                    ws.classes.clear();
                                    ws.dominant = None;
                                    ws.dominant_title = None;
                                }
                            }
                            ws.windows = ws.classes.len() as u8;
                        }
                    }
                    Flow::Redraw
                }
                "tray.state" => {
                    self.state.tray = msg.payload["items"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .map(|i| TrayItem {
                                    service: i["service"].as_str().unwrap_or("").to_string(),
                                    path: i["path"].as_str().unwrap_or("").to_string(),
                                    title: i["title"].as_str().unwrap_or("").to_string(),
                                    icon: i["icon"].as_str().unwrap_or("").to_string(),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Flow::Redraw
                }
                "hyprland.fullscreen" => {
                    let active = msg.payload["active"].as_bool().unwrap_or(false);
                    let monitors: Vec<String> = msg.payload["monitors"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    if active != self.state.fullscreen || monitors != self.state.fullscreen_monitors {
                        self.state.fullscreen = active;
                        self.state.fullscreen_monitors = monitors;
                        // The exclusive zone changes, so the runtime must
                        // re-apply the surface geometry.
                        return Flow::Redraw;
                    }
                    Flow::Idle
                }
                _ => Flow::Idle,
            },
            ModuleEvent::PointerPress(1, x, y) => {
                // Calendar popover rows come first: while it is open it sits on
                // top of everything else in the surface.
                if self.calendar_open {
                    if let Some((_, _, _, _, action)) = self
                        .calendar_rows
                        .iter()
                        .find(|(rx, ry, rw, rh, _)| {
                            x >= *rx && x <= rx + rw && y >= *ry && y <= ry + rh
                        })
                        .cloned()
                    {
                        self.fire_calendar(action);
                        return Flow::Redraw;
                    }
                }
                // Clock: toggle the calendar popover.
                if let Some((hx, hy, hw, hh)) = self.clock_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        self.toggle_calendar();
                        return Flow::Redraw;
                    }
                }
                // Tray icon inside the open overflow box: activate the app.
                if let Some((_, _, _, _, service, path)) = self
                    .tray_box_hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .cloned()
                {
                    activate_tray_item(&service, &path);
                    self.tray_open = false;
                    return Flow::Redraw;
                }
                // Chevron: open/close the overflow box.
                if let Some((hx, hy, hw, hh)) = self.tray_toggle_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        self.tray_open = !self.tray_open;
                        return Flow::Redraw;
                    }
                }
                // Tray icon: activate the background app (StatusNotifierItem
                // `Activate`), which is how Discord/Telegram/ZapZap raise their
                // window from the tray.
                if let Some((_, _, _, _, service, path)) = self
                    .tray_hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .cloned()
                {
                    activate_tray_item(&service, &path);
                    return Flow::Redraw;
                }
                // Resource ring: open the detailed panel next to the bar.
                if let Some((hx, hy, hw, hh)) = self.resources_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        // A click pins the popup: it must not close when the
                        // pointer leaves the zone.
                        self.resources_opened_by_hover = false;
                        toggle_module("resources");
                        return Flow::Redraw;
                    }
                }
                // Launcher button: talk to maple-launcher over its socket.
                if let Some((hx, hy, hw, hh)) = self.launcher_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        toggle_launcher();
                        return Flow::Redraw;
                    }
                }
                // Clicking a workspace row switches to it, even when empty.
                if let Some((_, _, _, _, ws_id)) = self
                    .ws_hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .copied()
                {
                    // This Hyprland runs a Lua config, so the legacy
                    // `dispatch workspace N` syntax fails to parse. The Lua
                    // form `hl.dsp.focus({workspace=N})` is the one that works.
                    let _ = std::process::Command::new("hyprctl")
                        .args([
                            "dispatch",
                            &format!("hl.dsp.focus({{workspace={ws_id}}})"),
                        ])
                        .output();
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerOutput(name) => {
                let s = name.as_str().to_string();
                if s != self.pointer_output {
                    self.pointer_output = s;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, y) => {
                // Clock hover: the whole time block highlights.
                if let Some((hx, hy, hw, hh)) = self.clock_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        if self.hovered != Some(CLOCK_HIT) {
                            self.hovered = Some(CLOCK_HIT);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                if let Some((hx, hy, hw, hh)) = self.launcher_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        if self.hovered != Some(LAUNCHER_HIT) {
                            self.hovered = Some(LAUNCHER_HIT);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                // Icons inside the open overflow box.
                for (i, (hx, hy, hw, hh, _, _)) in self.tray_box_hits.iter().enumerate() {
                    if x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh {
                        let idx = TRAY_BOX_HIT_BASE + i;
                        if self.hovered != Some(idx) {
                            self.hovered = Some(idx);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                // Chevron that opens the overflow box.
                if let Some((hx, hy, hw, hh)) = self.tray_toggle_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        if self.hovered != Some(TRAY_TOGGLE_HIT) {
                            self.hovered = Some(TRAY_TOGGLE_HIT);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                for (i, (hx, hy, hw, hh, _, _)) in self.tray_hits.iter().enumerate() {
                    if x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh {
                        let idx = TRAY_HIT_BASE + i;
                        if self.hovered != Some(idx) {
                            self.hovered = Some(idx);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                if let Some((hx, hy, hw, hh)) = self.resources_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        // Start the dwell timer on entry; the tick opens the
                        // popup once it elapses.
                        if self.resources_hover_since.is_none() {
                            self.resources_hover_since = Some(std::time::Instant::now());
                        }
                        if self.hovered != Some(RESOURCES_HIT) {
                            self.hovered = Some(RESOURCES_HIT);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                    // Left the zone: cancel the dwell and close a popup that
                    // hovering opened (a clicked one stays).
                    if self.resources_hover_since.take().is_some() {
                        if self.resources_opened_by_hover {
                            self.resources_opened_by_hover = false;
                            toggle_module("resources");
                        }
                        return Flow::Redraw;
                    }
                }
                for (i, (hx, hy, hw, hh)) in self.status_hits.iter().enumerate() {
                    if x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh {
                        let idx = STATUS_HIT_BASE + i;
                        if self.hovered != Some(idx) {
                            self.hovered = Some(idx);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
                // Hit-test against the real workspace rects recorded in draw().
                let idx = self
                    .ws_hits
                    .iter()
                    .position(|(hx, hy, hw, hh, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh);
                if idx != self.hovered {
                    self.hovered = idx;
                    // The hover overlay fades in over a workspace and out when
                    // the pointer leaves it, like end4-pC's StateLayer.
                    self.hover_alpha.to(if idx.is_some() { 1.0 } else { 0.0 }, 120);
                    // The hover pill follows the pointer with the same
                    // lead/trail pair as the active indicator.
                    if let Some(i) = idx {
                        let slot = i as f32;
                        self.hover_lead.to(slot, 100);
                        self.hover_trail.to(slot, 300);
                    }
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    self.hover_alpha.to(0.0, 120);
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

/// Toggle another maple-shell module by invoking its `toggle-*` subcommand.
fn toggle_module(name: &str) {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("maple-shell"));
    let _ = std::process::Command::new(exe)
        .arg(format!("toggle-{name}"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Ask a StatusNotifierItem to activate itself over D-Bus.
///
/// `service` is the bus name and `path` the object path the item registered
/// with. `Activate` is the standard way to raise the app's window from the
/// tray; failures are silent because a dead item is not worth a crash.
fn activate_tray_item(service: &str, path: &str) {
    // `Activate` raises the app's window. Some items only implement
    // `SecondaryActivate` or expose a menu, so fall back through them instead
    // of doing nothing when the first call is unimplemented.
    for method in [
        "org.kde.StatusNotifierItem.Activate",
        "org.kde.StatusNotifierItem.SecondaryActivate",
    ] {
        let ok = std::process::Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                service,
                "--object-path",
                path,
                "--method",
                method,
                "0",
                "0",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return;
        }
    }
}

/// Toggle the launcher module.
///
/// The launcher is part of maple-shell now: it is an on-demand module, so the
/// toggle goes through the same `maple-shell toggle-launcher` path the keybind
/// uses. The old standalone binary and its socket are gone.
fn toggle_launcher() {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("maple-shell"));
    let _ = std::process::Command::new(exe)
        .arg("toggle-launcher")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Local hour, `HH`.
///
/// This used to be `(epoch / 3600) % 24`, which is UTC: on a machine set to
/// `America/Guayaquil` (-05) the bar showed 20:17 while the desktop clock said
/// 15:17. `SystemTime` carries no timezone, so the offset comes from libc's
/// `localtime_r` (see `maple_providers::localtime`).
fn current_hour() -> String {
    match maple_providers::localtime::now() {
        Some(t) => format!("{:02}", t.hour),
        None => "--".to_string(),
    }
}

fn current_minute() -> String {
    match maple_providers::localtime::now() {
        Some(t) => format!("{:02}", t.minute),
        None => "--".to_string(),
    }
}

/// Short date as `DD/MM`, in LOCAL time.
///
/// The civil-from-days conversion was applied to the UTC day count, so between
/// 19:00 and 23:59 local time the bar showed tomorrow's date.
fn current_date() -> String {
    match maple_providers::localtime::now() {
        Some(t) => format!("{:02}/{:02}", t.day, t.month),
        None => "--/--".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The indicator must follow the active workspace no matter which event
    /// reports it. `activewindow` used to set `active_workspace` without
    /// moving the pill, so when it arrived before `activeworkspace` the later
    /// event saw the id already applied and skipped the animation: the circle
    /// stayed on the previous (empty) workspace and the occupied one was never
    /// highlighted.
    #[test]
    fn indicator_follows_the_active_workspace_from_either_event() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.active_workspace = 1;
        bar.ind_lead.snap(0.0);
        bar.ind_trail.snap(0.0);
        bar.indicator_target = 0.0;

        // `activewindow` arrives first and reports workspace 3.
        bar.set_active_workspace(3);
        assert_eq!(bar.state.active_workspace, 3);
        assert!(
            (bar.indicator_target - 2.0).abs() < 0.001,
            "the indicator must head for slot 2, got {}",
            bar.indicator_target
        );

        // The later `activeworkspace` for the same id must not undo it.
        bar.set_active_workspace(3);
        assert!((bar.indicator_target - 2.0).abs() < 0.001);

        // And it must actually settle there.
        for _ in 0..400 {
            bar.animate(0.016);
        }
        assert!(
            (bar.ind_lead.value() - 2.0).abs() < 0.01,
            "lead did not settle on the new slot: {}",
            bar.ind_lead.value()
        );
        assert!(
            (bar.ind_trail.value() - 2.0).abs() < 0.01,
            "trail did not settle on the new slot: {}",
            bar.ind_trail.value()
        );
    }

    /// The trailing indicator must STRETCH while it travels: the leading edge
    /// moves faster than the trailing one, so the pill is longer mid-flight
    /// than at rest. That stretch is what reads as a liquid instead of a
    /// teleport.
    #[test]
    fn indicator_stretches_while_travelling() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.ind_lead.snap(0.0);
        bar.ind_trail.snap(0.0);
        bar.ind_lead.to(3.0, 100);
        bar.ind_trail.to(3.0, 300);

        // Halfway through the motion the two edges must be apart.
        let mut max_gap: f32 = 0.0;
        for _ in 0..20 {
            bar.animate(0.016);
            max_gap = max_gap.max((bar.ind_lead.value() - bar.ind_trail.value()).abs());
        }
        assert!(
            max_gap > 0.5,
            "the pill must stretch while travelling, max gap was {max_gap}"
        );

        // And it must converge exactly on the target, not oscillate forever.
        for _ in 0..400 {
            bar.animate(0.016);
        }
        assert!(
            (bar.ind_lead.value() - 3.0).abs() < 0.01,
            "lead did not settle: {}",
            bar.ind_lead.value()
        );
        assert!(
            (bar.ind_trail.value() - 3.0).abs() < 0.01,
            "trail did not settle: {}",
            bar.ind_trail.value()
        );
    }

    /// The motion must be frame-rate independent: 60 steps of 16 ms and 120
    /// steps of 8 ms have to land in the same place.
    #[test]
    fn animation_is_frame_rate_independent() {
        let mut a = Bar::new();
        a.config.workspaces.shown = 5;
        a.ind_lead.snap(0.0);
        a.ind_trail.snap(0.0);
        a.ind_lead.to(2.0, 100);
        a.ind_trail.to(2.0, 300);
        for _ in 0..60 {
            a.animate(0.016);
        }

        let mut b = Bar::new();
        b.config.workspaces.shown = 5;
        b.ind_lead.snap(0.0);
        b.ind_trail.snap(0.0);
        b.ind_lead.to(2.0, 100);
        b.ind_trail.to(2.0, 300);
        for _ in 0..120 {
            b.animate(0.008);
        }

        assert!(
            (a.ind_lead.value() - b.ind_lead.value()).abs() < 0.02,
            "60 Hz and 120 Hz diverged: {} vs {}",
            a.ind_lead.value(),
            b.ind_lead.value()
        );
        assert!(
            (a.ind_trail.value() - b.ind_trail.value()).abs() < 0.02,
            "60 Hz and 120 Hz diverged: {} vs {}",
            a.ind_trail.value(),
            b.ind_trail.value()
        );
    }

    /// The hover overlay fades in and out instead of popping.
    #[test]
    fn hover_overlay_fades() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.hover_alpha.snap(0.0);
        bar.hover_alpha.to(1.0, 120);
        bar.animate(0.016);
        let mid = bar.hover_alpha.value();
        assert!(mid > 0.0 && mid < 1.0, "hover must fade in, got {mid}");
        for _ in 0..200 {
            bar.animate(0.016);
        }
        assert!(
            (bar.hover_alpha.value() - 1.0).abs() < 0.01,
            "hover did not reach 1: {}",
            bar.hover_alpha.value()
        );
    }

    /// Occupancy drives the merged runs, so it must interpolate too.
    #[test]
    fn occupancy_interpolates() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.occ = vec![maple_core::anim::Anim::new(0.0); 5];
        bar.state.workspaces = vec![Workspace {
            id: 1,
            name: "1".into(),
            active: true,
            windows: 1,
            classes: vec!["kitty".into()],
            dominant: Some("kitty".into()),
            dominant_title: None,
        }];
        bar.animate(0.016);
        let mid = bar.occ[0].value();
        assert!(mid > 0.0 && mid < 1.0, "occupancy must interpolate, got {mid}");
        for _ in 0..200 {
            bar.animate(0.016);
        }
        assert!(
            (bar.occ[0].value() - 1.0).abs() < 0.01,
            "occupancy did not settle: {}",
            bar.occ[0].value()
        );
    }

    /// A fullscreen window hides the bar ONLY on its own monitor.
    #[test]
    fn fullscreen_is_per_monitor() {
        let mut bar = Bar::new();
        bar.state.fullscreen = true;
        bar.state.fullscreen_monitors = vec!["HDMI-A-1".into()];
        assert!(bar.hidden_on("HDMI-A-1"), "the game's monitor must hide the bar");
        assert!(!bar.hidden_on("eDP-1"), "the other monitor must keep its bar");
        // No output name (single-surface fallback) keeps the old global rule.
        assert!(bar.hidden_on(""));
    }

    /// Build a cairo context backed by an in-memory image, so `draw()` can be
    /// exercised without a Wayland surface.
    fn test_context(w: i32, h: i32) -> (pangocairo::cairo::ImageSurface, Context) {
        let surf = pangocairo::cairo::ImageSurface::create(
            pangocairo::cairo::Format::ARgb32,
            w,
            h,
        )
        .expect("image surface");
        let cr = Context::new(&surf).expect("cairo context");
        (surf, cr)
    }

    fn test_size(w: u32, h: u32) -> SurfaceSize {
        SurfaceSize {
            width: w,
            height: h,
            scale: 1,
            output: maple_core::OutputName::new("eDP-1"),
        }
    }

    fn tray_item(n: usize) -> TrayItem {
        TrayItem {
            service: format!("org.example.App{n}"),
            path: "/StatusNotifierItem".into(),
            title: format!("App {n}"),
            icon: String::new(),
        }
    }

    /// Windows-style overflow: with more icons than fit, the bar keeps
    /// `TRAY_VISIBLE` of them, shows a chevron, and the rest live in a box that
    /// the chevron opens.
    #[test]
    fn tray_overflow_box_opens_and_lists_the_hidden_icons() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..5).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(46, 1080);
        let size = test_size(46, 1080);

        // Closed: 3 icons on the bar, a chevron, no box.
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_hits.len(), TRAY_VISIBLE, "only the first icons stay on the bar");
        assert!(bar.tray_toggle_hit.is_some(), "the chevron must be drawn when icons overflow");
        assert!(bar.tray_box_hits.is_empty(), "the box must stay closed until the chevron is clicked");

        // Click the chevron: the box opens with the 2 hidden icons.
        let (hx, hy, hw, hh) = bar.tray_toggle_hit.expect("chevron rect");
        let flow = bar.event(
            ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0),
            &theme,
        );
        assert!(matches!(flow, Flow::Redraw), "opening the box must repaint");
        assert!(bar.tray_open, "the chevron click must open the box");

        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_box_hits.len(), 2, "the box lists exactly the hidden icons");
        assert_eq!(bar.tray_box_hits[0].4, "org.example.App3");
        assert_eq!(bar.tray_box_hits[1].4, "org.example.App4");

        // Clicking the chevron again closes it.
        let (hx, hy, hw, hh) = bar.tray_toggle_hit.expect("chevron rect");
        bar.event(ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0), &theme);
        assert!(!bar.tray_open, "the second click must close the box");
    }

    /// With few icons there is nothing to overflow: no chevron, no box.
    #[test]
    fn tray_without_overflow_has_no_chevron() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..2).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(46, 1080);
        bar.draw(&cr, &theme, test_size(46, 1080));
        assert_eq!(bar.tray_hits.len(), 2);
        assert!(bar.tray_toggle_hit.is_none(), "no chevron when every icon fits");
    }

    /// The bar must paint its top zones (workspaces, resources, clock) even
    /// when the tray has items: the tray lives at the bottom and must not
    /// push the rest of the bar out of the surface.
    #[test]
    fn bar_draws_workspaces_and_clock() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..3).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(36, 1080);
        bar.draw(&cr, &theme, test_size(36, 1080));
        assert!(
            !bar.ws_hits.is_empty(),
            "workspaces must be drawn: ws_hits is empty"
        );
        // Every workspace slot must fall inside the surface height.
        for (_, y, _, h, _) in &bar.ws_hits {
            assert!(
                *y >= 0.0 && y + h <= 1080.0,
                "workspace slot out of bounds: y={y} h={h}"
            );
        }
        // The launcher sits at the bottom and must be inside the surface too.
        let (_, ly, _, lh) = bar.launcher_hit.expect("launcher rect");
        assert!(ly >= 0.0 && ly + lh <= 1080.0, "launcher out of bounds: y={ly} h={lh}");
    }
}



