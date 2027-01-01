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
    /// Output this workspace belongs to, as reported by the compositor.
    /// The bar draws one surface per screen and must list only the workspaces
    /// of its own output: without this every bar showed the same global list,
    /// so workspace 2 of the laptop and workspace 2 of the TV looked identical
    /// and carried the other screen's app icons.
    monitor: String,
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
    /// Active workspace of EVERY output, keyed by output name.
    ///
    /// `hyprland.activeworkspace` only reports the workspace of the FOCUSED
    /// monitor, so a single `active_workspace` left the other screen with no
    /// active slot at all: its blue dot was painted on slot 1 (the fallback)
    /// while the real active workspace was somewhere else. Hyprland exposes one
    /// active workspace per monitor in `monitors -j`, which is what fills this
    /// map.
    active_by_output: std::collections::HashMap<String, i64>,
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
    /// Themed icon name from the item's `IconName` (may be empty).
    icon: String,
    /// Absolute path of the PNG the provider rendered from `IconPixmap`.
    pixmap: String,
    /// The pixmap is a single-colour glyph and must be tinted.
    mono: bool,
    id: String,
    status: String,
    /// Object path of the item's own DBusMenu, when it exposes one.
    menu: String,
    /// PID of the process that owns the item's bus name.
    pid: i32,
}

impl TrayItem {
    /// Stable identity: the pin/unpin lists and the drag state key on it.
    fn key(&self) -> String {
        format!("{}{}", self.service, self.path)
    }

    /// What to paint: the themed name wins, the pixmap is the fallback.
    fn icon_source(&self) -> &str {
        if !self.icon.is_empty() {
            &self.icon
        } else {
            &self.pixmap
        }
    }

    /// Human label for the overflow box and the context menu.
    fn label(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if !self.id.is_empty() {
            self.id.clone()
        } else {
            self.service
                .rsplit('.')
                .next()
                .unwrap_or("app")
                .to_string()
        }
    }
}

/// What a row of the tray context menu does.
#[derive(Debug, Clone, PartialEq)]
enum TrayMenuAction {
    /// Raise the app's window (StatusNotifierItem `Activate`).
    Open,
    /// Close the app's windows, leaving the process alive.
    CloseWindow,
    /// Terminate the app.
    Quit,
    /// Keep the icon on the bar.
    Pin,
    /// Move the icon into the overflow box.
    Unpin,
}

/// The open context menu of one tray icon.
#[derive(Debug, Clone)]
struct TrayMenu {
    key: String,
    service: String,
    path: String,
    title: String,
    pid: i32,
    /// Rect of the icon that opened the menu: the card is placed NEXT to it,
    /// never on top of it.
    anchor: (f64, f64, f64, f64),
    actions: Vec<TrayMenuAction>,
}

/// A tray icon being dragged with the pointer.
#[derive(Debug, Clone)]
struct TrayDrag {
    key: String,
    service: String,
    path: String,
    title: String,
    icon: String,
    mono: bool,
    /// The drag started inside the overflow box (so dropping it on the bar
    /// pins it) instead of on the bar (dropping it in the box unpins it).
    from_box: bool,
    x: f64,
    y: f64,
}

/// Animation state owned by ONE output.
///
/// Every screen animates its own indicator, hover pill and occupancy, so a
/// workspace change on one monitor never moves anything on another.
#[derive(Debug, Clone)]
struct OutputAnim {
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
    /// Animated occupancy per visible slot (0..1). Drives the merged runs so
    /// they grow and shrink like a liquid instead of snapping.
    occ: Vec<maple_core::anim::Anim>,
}

impl Default for OutputAnim {
    fn default() -> Self {
        Self {
            indicator_target: 0.0,
            ind_lead: maple_core::anim::Anim::new(0.0),
            ind_trail: maple_core::anim::Anim::new(0.0),
            hover_lead: maple_core::anim::Anim::new(0.0),
            hover_trail: maple_core::anim::Anim::new(0.0),
            hover_alpha: maple_core::anim::Anim::new(0.0),
            occ: Vec::new(),
        }
    }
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
    /// Tray items the user dragged out of the box onto the bar (persisted).
    tray_pinned: Vec<String>,
    /// Tray items the user dragged from the bar into the box (persisted).
    tray_unpinned: Vec<String>,
    /// Free order of the tray icons, as dragged by the user (persisted).
    tray_order: Vec<String>,
    /// Pointer press on a tray icon: (key, x, y, from_box). A release without
    /// movement is a click (activate); movement turns it into a drag.
    tray_press: Option<(String, f64, f64, bool)>,
    /// The tray icon currently being dragged.
    tray_drag: Option<TrayDrag>,
    /// Open context menu of a tray icon (right click).
    tray_menu: Option<TrayMenu>,
    /// Rows of the open context menu: (x, y, w, h, action).
    tray_menu_rows: Vec<(f64, f64, f64, f64, TrayMenuAction)>,
    /// True once the pin/unpin lists were read from disk.
    tray_prefs_loaded: bool,
    /// Rect of the open overflow box, recorded during draw (x, y, w, h).
    tray_box_rect: Option<(f64, f64, f64, f64)>,
    /// Rect of the open context menu, recorded during draw (x, y, w, h).
    tray_menu_rect: Option<(f64, f64, f64, f64)>,
    /// Reveal progress 0..1 of the tray panel (open/close animation).
    tray_reveal: maple_core::anim::Anim,
    /// Reveal progress 0..1 of the tray context menu (open animation).
    tray_menu_reveal: maple_core::anim::Anim,
    /// Per-output animation state, keyed by output name.
    ///
    /// The bar draws one surface per screen but the module is a single object,
    /// so a shared indicator made the pill of one screen chase the active slot
    /// of another: moving to workspace 3 on the TV dragged the laptop's pill
    /// from slot 1 to slot 3. Every screen now owns its own followers.
    anims: std::collections::HashMap<String, OutputAnim>,
    /// Output the pointer is currently over (empty = unknown). The hover
    /// overlay is painted only on that screen.
    pointer_output: String,
    /// Output of the surface being drawn. `draw()` runs once per output, so
    /// this is refreshed at the top of every frame and lets the workspace
    /// helpers resolve local slot numbers for the right screen.
    surface_output: String,
    /// Frame-rate independent clock for the animations above.
    clock: maple_core::anim::Clock,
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

/// Base index for the rows of the tray context menu.
const TRAY_MENU_HIT_BASE: usize = 40_000;

/// How many tray icons stay on the bar before the rest go into the box.
const TRAY_VISIBLE: usize = 3;

/// Columns of the overflow box grid (Windows-style icon grid, no labels).
const TRAY_BOX_COLS: usize = 4;
/// Side of one icon cell inside the overflow box, in design pixels.
const TRAY_BOX_CELL: f64 = 40.0;
/// Padding inside the overflow box.
const TRAY_BOX_PAD: f64 = 8.0;
/// Width of the overflow box, in design pixels: the grid plus its padding.
const TRAY_BOX_W: f64 = 176.0;
/// Width reserved for the tooltip that shows the app name on hover.
const TRAY_TIP_W: f64 = 170.0;
/// Width of the tray context menu, in design pixels.
const TRAY_MENU_W: f64 = 190.0;
/// Height of one row of the context menu.
const TRAY_MENU_ROW: f64 = 32.0;
/// Padding inside the context menu.
const TRAY_MENU_PAD: f64 = 6.0;
/// Pointer travel (px) that turns a press on a tray icon into a drag.
const TRAY_DRAG_THRESHOLD: f64 = 6.0;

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
        Bar { state, config, hovered: None, ws_hits: Vec::new(), launcher_hit: None, resources_hit: None, status_hits: Vec::new(), tray_hits: Vec::new(), tray_open: false, tray_box_hits: Vec::new(), tray_toggle_hit: None, tray_visible: 3, tray_pinned: Vec::new(), tray_unpinned: Vec::new(), tray_order: Vec::new(), tray_press: None, tray_drag: None, tray_menu: None, tray_menu_rows: Vec::new(), tray_prefs_loaded: false, tray_box_rect: None, tray_menu_rect: None, tray_reveal: maple_core::anim::Anim::new(0.0), tray_menu_reveal: maple_core::anim::Anim::new(0.0), anims: std::collections::HashMap::new(), pointer_output: String::new(), surface_output: String::new(), clock: maple_core::anim::Clock::new(), resources_hover_since: None, resources_opened_by_hover: false, clock_hit: None, calendar_open: false, calendar_reveal: maple_core::anim::Anim::new(0.0), calendar_month: None, timezones: Vec::new(), tz_scroll: 0.0, calendar_rows: Vec::new(), timezone: String::new(), initialized: false }
    }

    /// Animation state of one output, created on first use.
    ///
    /// Keyed by output name so every screen keeps its own indicator, hover
    /// pill and occupancy. A single shared set made the pill of one monitor
    /// chase the active slot of another.
    fn anim_for(&mut self, output: &str) -> &mut OutputAnim {
        let shown = self.config.workspaces.shown.max(1) as usize;
        let entry = self.anims.entry(output.to_string()).or_default();
        if entry.occ.len() != shown {
            entry.occ.resize_with(shown, || maple_core::anim::Anim::new(0.0));
        }
        entry
    }

    /// Read-only animation state of one output.
    fn anim_of(&self, output: &str) -> Option<&OutputAnim> {
        self.anims.get(output)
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
        // The indicator lives on the surface of the output that owns this
        // workspace. A workspace on another screen must not move this bar's
        // pill: each screen tracks its own active slot, so the animation is
        // applied ONLY to the output that owns `ws`.
        let Some(owner) = self
            .state
            .workspaces
            .iter()
            .find(|w| w.id == ws)
            .map(|w| w.monitor.clone())
            .filter(|m| !m.is_empty())
        else {
            return;
        };
        self.state.active_by_output.insert(owner.clone(), ws);
        self.place_indicator(&owner, ws);
    }

    /// Move one output's indicator to the local slot of `ws`.
    ///
    /// Split out of [`Self::set_active_workspace`] because the per-output
    /// active workspace also arrives from `hyprland.monitors`, which must
    /// reposition every screen, not only the focused one.
    fn place_indicator(&mut self, output: &str, ws: i64) {
        let shown = self.config.workspaces.shown.max(1) as i64;
        // Local slot of `ws` on its own output.
        let mut ids: Vec<i64> = self
            .state
            .workspaces
            .iter()
            .filter(|w| w.id > 0 && w.monitor == output)
            .map(|w| w.id)
            .collect();
        ids.sort_unstable();
        let local = ids
            .iter()
            .position(|id| *id == ws)
            .map(|p| p as i64 + 1)
            .unwrap_or(1);
        let group = (local - 1) / shown;
        let first = group * shown + 1;
        let slot = (local - first).max(0) as f32;
        let anim = self.anim_for(output);
        if (anim.indicator_target - slot as f64).abs() > 0.001 {
            anim.indicator_target = slot as f64;
            // Leading edge 100 ms, trailing edge 300 ms: the pill stretches
            // while it travels.
            anim.ind_lead.to(slot, 100);
            anim.ind_trail.to(slot, 300);
        }
    }

    /// Active workspace of one output.
    ///
    /// Falls back to the global `active_workspace` only when the map has no
    /// entry yet (the first frames, before `hyprland.monitors` arrives), so a
    /// screen never shows a stale dot from another monitor.
    fn active_on(&self, output: &str) -> i64 {
        self.state
            .active_by_output
            .get(output)
            .copied()
            .unwrap_or(self.state.active_workspace)
    }

    /// Local slot number (1..=N) of a workspace on the output this bar draws.
    ///
    /// Hyprland numbers workspaces globally (1-10 on the first output, 11-20 on
    /// the second…), but every screen must read 1..10. `None` means the
    /// workspace belongs to another output.
    fn local_slot_of(&self, ws: i64) -> Option<i64> {
        let output = self.surface_output.as_str();
        let mut ids: Vec<i64> = self
            .state
            .workspaces
            .iter()
            .filter(|w| w.id > 0 && (output.is_empty() || w.monitor == output))
            .map(|w| w.id)
            .collect();
        ids.sort_unstable();
        ids.iter().position(|id| *id == ws).map(|p| p as i64 + 1)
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
        let shown = self.config.workspaces.shown.max(1) as usize;

        // Every output animates on its own. The followers are advanced for all
        // of them, not only the surface being drawn: a screen that is not
        // repainting this frame must still finish its own transition.
        let outputs: Vec<String> = self.anims.keys().cloned().collect();
        for output in outputs {
            // Occupancy is resolved on the LOCAL slot numbering of that
            // output, so the merged runs describe the workspaces actually
            // shown on that screen instead of the global ids.
            let mut local_ids: Vec<i64> = self
                .state
                .workspaces
                .iter()
                .filter(|w| w.id > 0 && (output.is_empty() || w.monitor == output))
                .map(|w| w.id)
                .collect();
            local_ids.sort_unstable();
            let active_local = local_ids
                .iter()
                .position(|id| *id == self.active_on(&output))
                .map(|p| p as i64 + 1)
                .unwrap_or(1);
            let group = ((active_local.max(1) - 1) / shown as i64) as i64;
            let first = group * shown as i64 + 1;

            // Occupancy targets are computed before borrowing the animation
            // state mutably, so the borrow checker sees no overlap.
            let mut targets = Vec::with_capacity(shown);
            for i in 0..shown {
                let slot = first + i as i64;
                let occupied = local_ids
                    .get((slot - 1).max(0) as usize)
                    .and_then(|id| self.state.workspaces.iter().find(|w| w.id == *id))
                    .map(|w| !w.classes.is_empty())
                    .unwrap_or(false);
                targets.push(if occupied { 1.0 } else { 0.0 });
            }

            let anim = self.anim_for(&output);
            dirty |= anim.ind_lead.advance(dt);
            dirty |= anim.ind_trail.advance(dt);
            dirty |= anim.hover_lead.advance(dt);
            dirty |= anim.hover_trail.advance(dt);
            dirty |= anim.hover_alpha.advance(dt);

            for (i, target) in targets.into_iter().enumerate() {
                if (anim.occ[i].target() - target).abs() > f32::EPSILON {
                    anim.occ[i].to(target, 160);
                }
                dirty |= anim.occ[i].advance(dt);
            }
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

    /// Which tray items stay on the bar and which live in the overflow box.
    ///
    /// Windows-style: the bar shows `TRAY_VISIBLE` icons and the rest go into
    /// the box the chevron opens. Dragging an icon out of the box pins it to
    /// the bar and dragging one from the bar into the box unpins it; both
    /// choices persist in `tray.json`.
    fn tray_layout(&self) -> (Vec<usize>, Vec<usize>) {
        // The user's free order wins: icons are listed in the order they were
        // dragged into, and any icon that never was dragged keeps its
        // registration order at the end.
        let mut order: Vec<usize> = Vec::with_capacity(self.state.tray.len());
        for key in &self.tray_order {
            if let Some(i) = self.state.tray.iter().position(|it| &it.key() == key) {
                if !order.contains(&i) {
                    order.push(i);
                }
            }
        }
        for i in 0..self.state.tray.len() {
            if !order.contains(&i) {
                order.push(i);
            }
        }

        let mut visible: Vec<usize> = Vec::new();
        let mut hidden: Vec<usize> = Vec::new();
        for &i in &order {
            let key = self.state.tray[i].key();
            if self.tray_pinned.contains(&key) {
                visible.push(i);
            } else if self.tray_unpinned.contains(&key) {
                hidden.push(i);
            }
        }
        // Fill the remaining slots on the bar in order. Pinned icons always
        // keep their slot: dragging one out of the panel must put it on the
        // bar, even when the bar is already full.
        let cap = self.tray_visible.max(visible.len());
        for &i in &order {
            if visible.len() >= cap {
                break;
            }
            let key = self.state.tray[i].key();
            if visible.contains(&i) || hidden.contains(&i) {
                continue;
            }
            if self.tray_unpinned.contains(&key) {
                continue;
            }
            visible.push(i);
        }
        // Everything else goes into the panel, in the same free order.
        for &i in &order {
            if !visible.contains(&i) && !hidden.contains(&i) {
                hidden.push(i);
            }
        }
        (visible, hidden)
    }

    /// Move a tray icon to the position of another one inside the panel.
    ///
    /// This is the free reorganisation: the dragged icon takes the target's
    /// slot and the rest shift, exactly like dragging icons around in a
    /// Windows tray panel. The resulting order is persisted.
    fn reorder_tray(&mut self, dragged: &str, target: &str) {
        if dragged == target {
            return;
        }
        // Materialise the current visual order first, so the move is relative
        // to what the user actually sees.
        let (_, hidden) = self.tray_layout();
        let mut order: Vec<String> = hidden
            .iter()
            .map(|i| self.state.tray[*i].key())
            .collect();
        // Include the icons that live on the bar too, so the order is global.
        for item in &self.state.tray {
            let k = item.key();
            if !order.contains(&k) {
                order.push(k);
            }
        }
        let Some(from) = order.iter().position(|k| k == dragged) else {
            return;
        };
        let Some(to) = order.iter().position(|k| k == target) else {
            return;
        };
        let key = order.remove(from);
        order.insert(to, key);
        self.tray_order = order;
        save_tray_prefs(&self.tray_pinned, &self.tray_unpinned, &self.tray_order);
    }

    /// Pin a tray item to the bar (dragged out of the box).
    fn pin_tray(&mut self, key: &str) {
        self.tray_unpinned.retain(|k| k != key);
        if !self.tray_pinned.iter().any(|k| k == key) {
            self.tray_pinned.push(key.to_string());
        }
        save_tray_prefs(&self.tray_pinned, &self.tray_unpinned, &self.tray_order);
    }

    /// Move a tray item into the overflow box (dragged off the bar).
    fn unpin_tray(&mut self, key: &str) {
        self.tray_pinned.retain(|k| k != key);
        if !self.tray_unpinned.iter().any(|k| k == key) {
            self.tray_unpinned.push(key.to_string());
        }
        save_tray_prefs(&self.tray_pinned, &self.tray_unpinned, &self.tray_order);
    }

    /// Open or close the tray panel with the shared animation engine.
    ///
    /// The duration comes from `theme.animation`, which is already multiplied
    /// by the global animation speed and is 0 when animations are disabled, so
    /// the panel respects the global animation scale like every other module.
    fn set_tray_open(&mut self, open: bool, theme: &Theme) {
        if self.tray_open == open {
            return;
        }
        self.tray_open = open;
        let ms = theme.animation.short_ms;
        self.tray_reveal.to(if open { 1.0 } else { 0.0 }, ms);
    }

    /// Open the context menu of a tray icon at the pointer position.
    fn open_tray_menu(&mut self, service: &str, path: &str, anchor: (f64, f64, f64, f64), theme: &Theme) {
        let Some(item) = self
            .state
            .tray
            .iter()
            .find(|i| i.service == service && i.path == path)
            .cloned()
        else {
            return;
        };
        let key = item.key();
        let pinned = self.tray_pinned.contains(&key);
        let mut actions = vec![TrayMenuAction::Open, TrayMenuAction::CloseWindow, TrayMenuAction::Quit];
        if pinned {
            actions.push(TrayMenuAction::Unpin);
        } else {
            actions.push(TrayMenuAction::Pin);
        }
        self.tray_menu = Some(TrayMenu {
            key,
            service: item.service.clone(),
            path: item.path.clone(),
            title: item.label(),
            pid: item.pid,
            anchor,
            actions,
        });
        // Flow-style entrance: the card slides out of the icon and fades in.
        self.tray_menu_reveal.snap(0.0);
        self.tray_menu_reveal.to(1.0, theme.animation.short_ms);
    }

    /// Run one row of the open context menu.
    fn fire_tray_menu(&mut self, action: TrayMenuAction) {
        let Some(menu) = self.tray_menu.clone() else { return };
        match action {
            TrayMenuAction::Open => activate_tray_item(&menu.service, &menu.path),
            TrayMenuAction::CloseWindow => {
                let item = TrayItem {
                    service: menu.service.clone(),
                    path: menu.path.clone(),
                    title: menu.title.clone(),
                    pid: menu.pid,
                    ..Default::default()
                };
                close_tray_windows(&item);
            }
            TrayMenuAction::Quit => {
                let item = TrayItem {
                    service: menu.service.clone(),
                    path: menu.path.clone(),
                    title: menu.title.clone(),
                    pid: menu.pid,
                    ..Default::default()
                };
                quit_tray_item(&item);
            }
            TrayMenuAction::Pin => self.pin_tray(&menu.key),
            TrayMenuAction::Unpin => self.unpin_tray(&menu.key),
        }
        self.tray_menu = None;
    }

    /// The tray context menu: a card to the right of the bar with the app's
    /// actions (open, close the window, quit, pin/unpin).
    fn draw_tray_menu(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        self.tray_menu_rows.clear();
        self.tray_menu_rect = None;
        let Some(menu) = self.tray_menu.clone() else { return };
        let w = theme.px(theme.sizes.vertical_bar_width as f64);
        let row_h = theme.px(TRAY_MENU_ROW);
        let pad = theme.px(TRAY_MENU_PAD);
        let menu_w = theme.px(TRAY_MENU_W);
        let header_h = theme.px(26.0);
        let menu_h = pad * 2.0 + header_h + row_h * menu.actions.len() as f64;
        // The card opens NEXT to the icon, never on top of it: to the right of
        // whatever holds the icon (the bar column or the tray panel), and
        // vertically aligned with the icon itself.
        let (ax, ay, aw, ah) = menu.anchor;
        let gap = theme.px(8.0);
        // Right edge of the container the icon lives in: the panel when the
        // icon is inside it, the bar column otherwise.
        let container_right = match self.tray_box_rect {
            Some((bx, by, bw, bh))
                if ax >= bx && ax <= bx + bw && ay >= by && ay <= by + bh =>
            {
                bx + bw
            }
            _ => w,
        };
        let x = (container_right + gap)
            .min(size.width as f64 - menu_w - theme.px(4.0))
            .max(0.0);
        // Align the card's header with the icon's centre, then clamp on screen.
        let y = (ay + ah / 2.0 - header_h / 2.0 - pad)
            .min(size.height as f64 - menu_h - theme.px(4.0))
            .max(theme.px(4.0));
        self.tray_menu_rect = Some((x, y, menu_w, menu_h));
        // Flow-style entrance: the card slides out of the icon and fades in.
        // `tray_menu_reveal` is driven by the shared animation engine, so the
        // global animation speed scales it and disabling animations snaps it.
        let reveal = self.tray_menu_reveal.value_f64();
        if reveal <= 0.001 {
            return;
        }
        cr.save().ok();
        cr.translate(-(1.0 - reveal) * theme.px(10.0), 0.0);
        cr.push_group();
        let radius = theme.rounding.normal as f64;
        paint_shadow(cr, theme, x, y, menu_w, menu_h, radius, theme.px(10.0));
        fill_rounded(cr, x, y, menu_w, menu_h, radius, theme.surface_for("bar", 2));
        stroke_rounded(
            cr,
            x,
            y,
            menu_w,
            menu_h,
            radius,
            1.0,
            theme.colors.outline_variant.with_alpha(0.35),
        );
        let smallest = theme.fonts.size.small as f64;
        // Header: the app name, ellipsized.
        let (_, hh) = measure_text(&menu.title, &theme.fonts.family.main, smallest, pango::Weight::Bold);
        draw_text(
            cr,
            &menu.title,
            &theme.fonts.family.main,
            smallest,
            pango::Weight::Bold,
            theme.colors.on_surface.with_alpha(0.65),
            1.0,
            x + pad + theme.px(8.0),
            y + pad + (header_h - hh) / 2.0,
            Some(menu_w - pad * 2.0 - theme.px(8.0)),
            true,
        );
        let mut ry = y + pad + header_h;
        for action in &menu.actions {
            let (icon, label, color) = match action {
                TrayMenuAction::Open => ("open_in_new", "Abrir", theme.colors.on_surface),
                TrayMenuAction::CloseWindow => ("close", "Cerrar ventana", theme.colors.on_surface),
                TrayMenuAction::Quit => ("power_settings_new", "Salir", theme.colors.error),
                TrayMenuAction::Pin => ("keep", "Fijar en la barra", theme.colors.on_surface),
                TrayMenuAction::Unpin => ("keep_off", "Quitar de la barra", theme.colors.on_surface),
            };
            let hit = (x, ry, menu_w, row_h);
            self.tray_menu_rows.push((hit.0, hit.1, hit.2, hit.3, action.clone()));
            let hovered = self.hovered == Some(TRAY_MENU_HIT_BASE + self.tray_menu_rows.len() - 1);
            if hovered {
                fill_rounded(
                    cr,
                    x + theme.px(2.0),
                    ry + theme.px(1.0),
                    menu_w - theme.px(4.0),
                    row_h - theme.px(2.0),
                    theme.rounding.small as f64,
                    theme.colors.layer2_hover,
                );
            }
            let icon_cx = x + pad + theme.px(10.0);
            let icon_cy = ry + row_h / 2.0;
            draw_icon(cr, theme, icon, theme.px(16.0), color, 1.0, icon_cx, icon_cy);
            let (_, th) = measure_text(label, &theme.fonts.family.main, smallest, pango::Weight::Normal);
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                smallest,
                pango::Weight::Normal,
                color,
                1.0,
                x + pad + theme.px(26.0),
                icon_cy - th / 2.0,
                Some(menu_w - pad * 2.0 - theme.px(26.0)),
                true,
            );
            ry += row_h;
        }
        cr.pop_group_to_source().ok();
        cr.paint_with_alpha(reveal).ok();
        cr.restore().ok();
    }

    /// The icon being dragged, painted under the pointer.
    fn draw_tray_drag(&mut self, cr: &Context, theme: &Theme) {
        let Some(drag) = self.tray_drag.clone() else { return };
        let r = theme.px(15.0);
        fill_rounded(
            cr,
            drag.x - r,
            drag.y - r,
            r * 2.0,
            r * 2.0,
            r,
            theme.colors.primary_container.with_alpha(0.85),
        );
        let item = TrayItem {
            icon: drag.icon.clone(),
            mono: drag.mono,
            ..Default::default()
        };
        draw_tray_icon_at(
            cr,
            &item,
            theme,
            theme.px(18.0),
            drag.x,
            drag.y,
            theme.colors.on_primary_container,
        );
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
        // Wide enough for the calendar popover AND for the tray panel plus the
        // context menu that opens beside it.
        let tray_span = TRAY_BOX_W + TRAY_MENU_W + 24.0;
        let width = bar_w + theme.pxi(CALENDAR_W.max(tray_span));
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
        // The overflow box and the context menu live in the reserved area to
        // the right of the bar: without their rects the pointer would fall
        // through to the desktop and neither could be clicked or dragged.
        if self.tray_open {
            if let Some((bx, by, bw, bh)) = self.tray_box_rect {
                rects.push((bx as i32, by as i32, bw as i32, bh as i32));
            }
        }
        if self.tray_menu.is_some() {
            if let Some((mx, my, mw, mh)) = self.tray_menu_rect {
                rects.push((mx as i32, my as i32, mw as i32, mh as i32));
            }
        }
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

    fn init(&mut self, theme: &Theme, size: SurfaceSize) {
        self.state.clock_hour = current_hour();
        self.state.clock_minute = current_minute();
        self.state.clock_date = current_date();
        let _ = theme;
        // Place the indicator on the active workspace without animating in.
        // Each output snaps its OWN followers: a freshly spawned bar must not
        // animate in from slot 0, and it must not inherit another screen's
        // position.
        let output = size.output_name().to_string();
        let shown = self.config.workspaces.shown.max(1) as i64;
        let mut ids: Vec<i64> = self
            .state
            .workspaces
            .iter()
            .filter(|w| w.id > 0 && (output.is_empty() || w.monitor == output))
            .map(|w| w.id)
            .collect();
        ids.sort_unstable();
        let local = ids
            .iter()
            .position(|id| *id == self.active_on(&output))
            .map(|p| p as i64 + 1)
            .unwrap_or(1);
        let group = (local - 1) / shown;
        let first = group * shown + 1;
        let slot = (local - first).max(0) as f32;
        let anim = self.anim_for(&output);
        anim.indicator_target = slot as f64;
        anim.ind_lead.snap(slot);
        anim.ind_trail.snap(slot);
        anim.hover_lead.snap(slot);
        anim.hover_trail.snap(slot);
        anim.hover_alpha.snap(0.0);
        anim.occ = vec![maple_core::anim::Anim::new(0.0); shown as usize];
        self.tray_visible = TRAY_VISIBLE;
        self.tray_open = false;
        self.tray_reveal.snap(0.0);
        self.tray_menu_reveal.snap(0.0);
        if !self.tray_prefs_loaded {
            let (pinned, unpinned, order) = load_tray_prefs();
            self.tray_pinned = pinned;
            self.tray_unpinned = unpinned;
            self.tray_order = order;
            self.tray_prefs_loaded = true;
        }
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
        //
        // Everything below is scoped to THIS surface's output. Hyprland gives
        // every screen its own workspace ids (1-10 on the first output, 11-20
        // on the second, and so on), but the user thinks in "space 1..10 on
        // each screen". Listing the global ids made both bars show the same
        // slots and the same app icons, so workspace 2 of the laptop and
        // workspace 2 of the TV were indistinguishable. The output name comes
        // from the surface, never from a hardcoded list, so any number of
        // screens works.
        let output = size.output_name();
        if self.surface_output != output {
            self.surface_output = output.to_string();
        }
        // Animation state of THIS screen. Every output owns its own followers,
        // so a workspace change on one monitor never moves another's pill.
        // A copy is taken because `draw` only reads these values and the
        // borrow checker forbids holding a mutable reference into `self.anims`
        // while the rest of the frame reads `self.state`.
        self.anim_for(output);
        let anim = self.anim_of(output).cloned().unwrap_or_default();
        let on_this_output: Vec<Workspace> = self
            .state
            .workspaces
            .iter()
            .filter(|w| w.id > 0 && (output.is_empty() || w.monitor == output))
            .cloned()
            .collect();

        // Local slot number (1..=N) of every workspace on this output, in
        // ascending id order. This is what the bar prints, so each screen
        // always reads 1..10 regardless of the global ids behind them.
        let mut local_ids: Vec<i64> = on_this_output.iter().map(|w| w.id).collect();
        local_ids.sort_unstable();
        let slot_of = |id: i64| -> Option<i64> {
            local_ids.iter().position(|x| *x == id).map(|p| p as i64 + 1)
        };

        // Active workspace of this output, as a local slot number.
        let active_local = slot_of(self.active_on(output)).unwrap_or(1);

        // Block that contains the active workspace.
        let group = ((active_local.max(1) - 1) / shown as i64) as i64;
        let first = group * shown as i64 + 1;
        let last = first + shown as i64 - 1;

        // Always render exactly `shown` slots so the bar height is stable,
        // filling the gaps of the block whether or not they exist yet.
        let ws_list: Vec<Workspace> = (first..=last)
            .map(|slot| {
                local_ids
                    .get((slot - 1).max(0) as usize)
                    .and_then(|id| on_this_output.iter().find(|w| w.id == *id))
                    .cloned()
                    .unwrap_or(Workspace {
                        id: 0,
                        name: slot.to_string(),
                        active: false,
                        windows: 0,
                        classes: Vec::new(),
                        dominant: None,
                        dominant_title: None,
                        monitor: output.to_string(),
                    })
            })
            .collect();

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
                let o = anim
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
            let lead = anim.ind_lead.value_f64();
            let trail = anim.ind_trail.value_f64();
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
            let hover_alpha = anim.hover_alpha.value_f64();
            if on_pointer_screen && hover_alpha > 0.002 {
                let hlead = anim.hover_lead.value_f64();
                let htrail = anim.hover_trail.value_f64();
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
            // The slot number the user sees is the LOCAL one (1..=N on this
            // screen), not the global Hyprland id: the second output's
            // workspaces are 11-20 internally but must read 1-10.
            let slot_number = first + idx as i64;
            let active = ws.id != 0 && ws.id == self.active_on(output);
            let cy = y + ws_button / 2.0;

            // Every workspace is clickable, including empty ones, so the user
            // can switch to a fresh workspace from the bar. An empty slot has
            // no id yet: clicking it asks the compositor for that workspace on
            // this output, which is what `ws.id == 0` signals below.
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
                let label = slot_number.to_string();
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
        // Windows-style overflow: the bar keeps `TRAY_VISIBLE` icons and the
        // rest live in a box the chevron opens. Dragging an icon out of the box
        // pins it to the bar; dragging one from the bar into the box unpins it.
        self.tray_hits.clear();
        self.tray_box_hits.clear();
        self.tray_toggle_hit = None;
        self.tray_box_rect = None;
        let (visible_idx, hidden_idx) = self.tray_layout();
        // The tray panel (the "pestaña") exists whenever there is at least one
        // tray item, even when every icon currently fits on the bar: it is the
        // drop target you drag icons INTO, so it must be openable at all times.
        let tray_panel = !self.state.tray.is_empty();
        let mut tray_anchor_y = by;
        for (slot, i) in visible_idx.iter().enumerate() {
            let item = &self.state.tray[*i];
            by -= theme.px(24.0);
            let hit = (0.0, by, w, theme.px(24.0));
            self.tray_hits.push((hit.0, hit.1, hit.2, hit.3, item.service.clone(), item.path.clone()));
            let hovered = self.hovered == Some(TRAY_HIT_BASE + slot);
            let dragging = self
                .tray_drag
                .as_ref()
                .map(|d| d.key == item.key())
                .unwrap_or(false);
            if hovered || dragging {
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
            // The dragged icon follows the pointer instead of staying in place.
            if !dragging {
                draw_tray_icon_at(cr, item, theme, theme.px(16.0), cx, by + theme.px(12.0), icon_color);
            }
        }
        if tray_panel {
            // Chevron: opens the tray panel with the icons that live in it.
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

        // ---- Tray panel (Windows-style overflow) ----
        //
        // Painted last so it floats over the strip. The bar surface is always
        // wide enough for it (see `surface_size_for`), so the panel grows to the
        // RIGHT of the bar instead of being squeezed into the 46px column: the
        // old code clamped it to the bar width, which left a 42px sliver where
        // the app titles were clipped to nothing.
        //
        // It is drawn even when it holds no icons: it is the drop target you
        // drag icons into, so it must exist to be able to drop on it.
        let panel_reveal = self.tray_reveal.value_f64();
        if tray_panel && (self.tray_open || panel_reveal > 0.001) && panel_reveal > 0.001 {
            let hidden: Vec<&TrayItem> = hidden_idx.iter().map(|i| &self.state.tray[*i]).collect();
            let cell = theme.px(TRAY_BOX_CELL);
            let pad = theme.px(TRAY_BOX_PAD);
            // The matrix resizes itself to the number of programs: a square-ish
            // grid (ceil(sqrt(n)) columns, capped at TRAY_BOX_COLS) so 1 icon
            // gives a 1x1 cell, 4 give 2x2, 9 give 3x3, 16 give 4x4, and more
            // than 16 keep 4 columns and grow downwards.
            let cols = tray_grid_cols(hidden.len());
            let rows = hidden.len().div_ceil(cols).max(1);
            let box_w = pad * 2.0 + cell * cols as f64;
            let box_h = pad * 2.0 + cell * rows as f64;
            let box_x = w + theme.px(6.0);
            // Anchored to the chevron and growing upward, clamped to the screen.
            let box_y = (tray_anchor_y + theme.px(24.0) - box_h)
                .min(h - box_h - theme.px(4.0))
                .max(theme.px(4.0));
            if self.tray_open {
                self.tray_box_rect = Some((box_x, box_y, box_w, box_h));
            }
            let radius = theme.rounding.normal as f64;
            let bg = theme.surface_for("bar", 2);
            // Flow-style entrance: the panel unfolds out of the chevron. The
            // scale is anchored at its bottom-left corner (right next to the
            // chevron) so it grows away from the bar, and the whole card fades
            // in with it. `panel_reveal` is driven by the shared animation
            // engine, so the global animation speed scales it and disabling
            // animations makes it snap open.
            cr.save().ok();
            let anchor_x = box_x;
            let anchor_y = box_y + box_h;
            cr.translate(anchor_x, anchor_y);
            cr.scale(panel_reveal, panel_reveal);
            cr.translate(-anchor_x, -anchor_y);
            paint_shadow(cr, theme, box_x, box_y, box_w, box_h, radius, theme.px(10.0));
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
            // Windows-style: a grid of icons, no labels. The app name appears as
            // a tooltip when the pointer rests on a cell.
            let mut hovered_cell: Option<(usize, f64, f64)> = None;
            if hidden.is_empty() {
                // Empty panel: it is still a drop target, so say so.
                let hint = "Arrastra iconos aquí";
                let (hw2, hh2) = measure_text(
                    hint,
                    &theme.fonts.family.main,
                    smallest,
                    pango::Weight::Normal,
                );
                draw_text(
                    cr,
                    hint,
                    &theme.fonts.family.main,
                    smallest,
                    pango::Weight::Normal,
                    icon_color,
                    0.6,
                    box_x + (box_w - hw2) / 2.0,
                    box_y + (box_h - hh2) / 2.0,
                    Some(box_w - pad * 2.0),
                    true,
                );
            }
            // While dragging an icon from the bar, the panel is the drop target:
            // outline it so the user sees where the icon will land.
            if self
                .tray_drag
                .as_ref()
                .map(|d| !d.from_box)
                .unwrap_or(false)
            {
                stroke_rounded(
                    cr,
                    box_x,
                    box_y,
                    box_w,
                    box_h,
                    radius,
                    2.0,
                    theme.colors.primary,
                );
            }
            for (i, item) in hidden.iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let cx0 = box_x + pad + cell * col as f64;
                let cy0 = box_y + pad + cell * row as f64;
                self.tray_box_hits.push((
                    cx0,
                    cy0,
                    cell,
                    cell,
                    item.service.clone(),
                    item.path.clone(),
                ));
                let dragging = self
                    .tray_drag
                    .as_ref()
                    .map(|d| d.key == item.key())
                    .unwrap_or(false);
                let hovered = self.hovered == Some(TRAY_BOX_HIT_BASE + i);
                if hovered || dragging {
                    fill_rounded(
                        cr,
                        cx0 + theme.px(2.0),
                        cy0 + theme.px(2.0),
                        cell - theme.px(4.0),
                        cell - theme.px(4.0),
                        theme.rounding.small as f64,
                        theme.colors.layer2_hover,
                    );
                }
                if hovered {
                    hovered_cell = Some((i, cx0, cy0));
                }
                if !dragging {
                    draw_tray_icon_at(
                        cr,
                        item,
                        theme,
                        theme.px(20.0),
                        cx0 + cell / 2.0,
                        cy0 + cell / 2.0,
                        icon_color,
                    );
                }
            }
            // Tooltip with the app name, next to the hovered cell.
            if let Some((i, _, cy0)) = hovered_cell {
                if let Some(item) = hidden.get(i) {
                    let label = item.label();
                    let (tw, th) = measure_text(
                        &label,
                        &theme.fonts.family.main,
                        smallest,
                        pango::Weight::Normal,
                    );
                    let tip_pad = theme.px(8.0);
                    let tip_max = theme.px(TRAY_TIP_W);
                    let tip_w = tw.min(tip_max) + tip_pad * 2.0;
                    let tip_h = th + theme.px(8.0);
                    let tip_x = (box_x + box_w + theme.px(6.0))
                        .min(size.width as f64 - tip_w - theme.px(4.0))
                        .max(0.0);
                    let tip_y = (cy0 + cell / 2.0 - tip_h / 2.0)
                        .min(size.height as f64 - tip_h - theme.px(4.0))
                        .max(theme.px(4.0));
                    paint_shadow(
                        cr,
                        theme,
                        tip_x,
                        tip_y,
                        tip_w,
                        tip_h,
                        theme.rounding.small as f64,
                        theme.px(6.0),
                    );
                    fill_rounded(
                        cr,
                        tip_x,
                        tip_y,
                        tip_w,
                        tip_h,
                        theme.rounding.small as f64,
                        theme.surface_for("bar", 3),
                    );
                    stroke_rounded(
                        cr,
                        tip_x,
                        tip_y,
                        tip_w,
                        tip_h,
                        theme.rounding.small as f64,
                        1.0,
                        theme.colors.outline_variant.with_alpha(0.35),
                    );
                    draw_text(
                        cr,
                        &label,
                        &theme.fonts.family.main,
                        smallest,
                        pango::Weight::Normal,
                        icon_color,
                        1.0,
                        tip_x + tip_pad,
                        tip_y + theme.px(4.0),
                        Some(tip_max),
                        true,
                    );
                }
            }
            cr.restore().ok();
        }

        // ---- Tray context menu (right click) ----
        self.draw_tray_menu(cr, theme, size);

        // ---- Dragged tray icon ----
        self.draw_tray_drag(cr, theme);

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
    fn handle_event(&mut self, ev: ModuleEvent, theme: &Theme) -> Flow {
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
                // The tray panel and its context menu animate with the same
                // engine, so they follow the global animation speed too.
                if self.tray_reveal.advance(dt) {
                    dirty = true;
                }
                if self.tray_menu_reveal.advance(dt) {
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
                "hyprland.monitors" => {
                    // One active workspace PER OUTPUT. `activeworkspace` only
                    // reports the focused monitor, so this is the only source
                    // that tells every screen which of its own workspaces is
                    // the active one.
                    if let Some(arr) = msg.payload.as_array() {
                        for m in arr {
                            let name = m["name"].as_str().unwrap_or("");
                            let ws = m["activeWorkspace"]["id"].as_i64().unwrap_or(0);
                            if !name.is_empty() && ws > 0 {
                                self.state.active_by_output.insert(name.to_string(), ws);
                            }
                        }
                        // Re-place every indicator now that the per-output
                        // active workspace is known.
                        let outputs: Vec<String> =
                            self.state.active_by_output.keys().cloned().collect();
                        for output in outputs {
                            let ws = self.state.active_by_output[&output];
                            self.place_indicator(&output, ws);
                        }
                    }
                    Flow::Redraw
                }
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
                                let monitor = v["monitor"].as_str().unwrap_or("").to_string();
                                Workspace {
                                    id,
                                    name: v["name"].as_str().unwrap_or("").to_string(),
                                    // `active` is per output: the global
                                    // `active_workspace` only describes the
                                    // focused monitor, so it must not decide
                                    // which dot is painted on the other screen.
                                    active: self
                                        .state
                                        .active_by_output
                                        .get(&monitor)
                                        .map(|a| *a == id)
                                        .unwrap_or(id == self.state.active_workspace),
                                    windows: classes.len() as u8,
                                    classes,
                                    dominant,
                                    dominant_title,
                                    monitor,
                                }
                            })
                            .collect();
                        // The snapshot can arrive AFTER `activeworkspace`, and
                        // the indicator needs the workspace list to resolve its
                        // local slot. Re-place every output's indicator so the
                        // pill lands on the right slot instead of staying on 1.
                        let known: Vec<(String, i64)> = self
                            .state
                            .active_by_output
                            .iter()
                            .map(|(k, v)| (k.clone(), *v))
                            .collect();
                        for (output, ws) in known {
                            self.place_indicator(&output, ws);
                        }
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
                                    pixmap: i["pixmap"].as_str().unwrap_or("").to_string(),
                                    mono: i["mono"].as_bool().unwrap_or(false),
                                    id: i["id"].as_str().unwrap_or("").to_string(),
                                    status: i["status"].as_str().unwrap_or("").to_string(),
                                    menu: i["menu"].as_str().unwrap_or("").to_string(),
                                    pid: i["pid"].as_i64().unwrap_or(0) as i32,
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    // A menu or a drag that points at an item which is gone
                    // must not keep the bar stuck in that state.
                    if let Some(menu) = &self.tray_menu {
                        if !self.state.tray.iter().any(|i| i.key() == menu.key) {
                            self.tray_menu = None;
                        }
                    }
                    if let Some(drag) = &self.tray_drag {
                        if !self.state.tray.iter().any(|i| i.key() == drag.key) {
                            self.tray_drag = None;
                        }
                    }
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
                        // re-apply the surface geometry. `Redraw` alone never
                        // called `apply_geometry`, so the bar kept reserving
                        // its 36px column (and the compositor kept shrinking
                        // the game's work area) even while hidden.
                        return Flow::Resize;
                    }
                    Flow::Idle
                }
                _ => Flow::Idle,
            },
            ModuleEvent::PointerPress(1, x, y) => {
                // The tray context menu sits on top of everything: a click on a
                // row runs it, a click anywhere else just dismisses it.
                if self.tray_menu.is_some() {
                    if let Some((_, _, _, _, action)) = self
                        .tray_menu_rows
                        .iter()
                        .find(|(rx, ry, rw, rh, _)| {
                            x >= *rx && x <= rx + rw && y >= *ry && y <= ry + rh
                        })
                        .cloned()
                    {
                        self.fire_tray_menu(action);
                    } else {
                        self.tray_menu = None;
                    }
                    return Flow::Redraw;
                }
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
                // Tray icon inside the open overflow box: a press starts a
                // potential drag. The release decides: no movement means a
                // click (activate the app), movement means a drag (drop it on
                // the bar to pin it).
                if let Some((_, _, _, _, service, path)) = self
                    .tray_box_hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .cloned()
                {
                    let key = format!("{service}{path}");
                    self.tray_press = Some((key, x, y, true));
                    return Flow::Idle;
                }
                // Chevron: open/close the overflow box.
                if let Some((hx, hy, hw, hh)) = self.tray_toggle_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        let open = !self.tray_open;
                        self.set_tray_open(open, theme);
                        return Flow::Redraw;
                    }
                }
                // Tray icon on the bar: same press/drag/click logic as the box.
                if let Some((_, _, _, _, service, path)) = self
                    .tray_hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .cloned()
                {
                    let key = format!("{service}{path}");
                    self.tray_press = Some((key, x, y, false));
                    return Flow::Idle;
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
                    //
                    // An empty slot has no id yet (`ws_id == 0`): the bar
                    // records the LOCAL slot number instead, and the workspace
                    // is created on this surface's output. Focusing a bare
                    // number would land on whichever screen owns that global
                    // id, which is the wrong one on a multi-monitor setup.
                    let target = if ws_id > 0 {
                        ws_id.to_string()
                    } else {
                        String::new()
                    };
                    let code = if target.is_empty() {
                        // `ws_hits` stores 0 for a slot that does not exist
                        // yet; the slot number is recovered from the hit rect
                        // order, which matches the visible block.
                        let slot = self
                            .ws_hits
                            .iter()
                            .position(|(hx, hy, hw, hh, id)| {
                                *id == 0 && x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh
                            })
                            .map(|p| p as i64 + 1)
                            .unwrap_or(1);
                        let shown = self.config.workspaces.shown.max(1) as i64;
                        let group = ((self.active_on(&self.surface_output).max(1) - 1) / shown) as i64;
                        let first = group * shown + 1;
                        let local = first + slot - 1;
                        // `relative` keeps the workspace on the focused
                        // monitor, so the new one is created on this screen.
                        format!("hl.dsp.focus({{workspace={local}, relative=false}})")
                    } else {
                        format!("hl.dsp.focus({{workspace={target}}})")
                    };
                    let _ = std::process::Command::new("hyprctl")
                        .args(["dispatch", &code])
                        .output();
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(3, x, y) => {
                // Right click on a tray icon: open its context menu (open,
                // close the window, quit, pin/unpin), like Windows does.
                if let Some((hx, hy, hw, hh, service, path)) = self
                    .tray_box_hits
                    .iter()
                    .chain(self.tray_hits.iter())
                    .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh)
                    .cloned()
                {
                    self.open_tray_menu(&service, &path, (hx, hy, hw, hh), theme);
                    return Flow::Redraw;
                }
                if self.tray_menu.is_some() {
                    self.tray_menu = None;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerRelease(1, x, y) => {
                // Finish a tray drag: dropping the icon on the bar pins it,
                // dropping it inside the box unpins it, anywhere else cancels.
                if let Some(drag) = self.tray_drag.take() {
                    let bar_w = theme.px(theme.sizes.vertical_bar_width as f64);
                    let over_bar = x < bar_w;
                    let over_box = self
                        .tray_box_rect
                        .map(|(bx, by, bw, bh)| {
                            x >= bx && x <= bx + bw && y >= by && y <= by + bh
                        })
                        .unwrap_or(false);
                    if over_bar && drag.from_box {
                        self.pin_tray(&drag.key);
                    } else if over_box && !drag.from_box {
                        self.unpin_tray(&drag.key);
                    } else if over_box && drag.from_box {
                        // Free reorganisation inside the matrix: dropping the
                        // icon on another cell swaps their places.
                        if let Some((_, _, _, _, service, path)) = self
                            .tray_box_hits
                            .iter()
                            .find(|(hx, hy, hw, hh, _, _)| {
                                x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh
                            })
                            .cloned()
                        {
                            let target = format!("{service}{path}");
                            self.reorder_tray(&drag.key, &target);
                        }
                    }
                    self.tray_press = None;
                    return Flow::Redraw;
                }
                // No drag: the press was a plain click, so activate the app
                // (StatusNotifierItem `Activate`), which is how Discord,
                // Telegram and ZapZap raise their window from the tray.
                if let Some((key, px, py, from_box)) = self.tray_press.take() {
                    if (x - px).abs() <= TRAY_DRAG_THRESHOLD && (y - py).abs() <= TRAY_DRAG_THRESHOLD {
                        if let Some(item) = self.state.tray.iter().find(|i| i.key() == key) {
                            activate_tray_item(&item.service, &item.path);
                        }
                        if from_box {
                            self.set_tray_open(false, theme);
                        }
                        return Flow::Redraw;
                    }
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
                // Dragging a tray icon: the ghost follows the pointer and the
                // drop target (bar or box) is highlighted by the draw pass.
                if let Some((key, px, py, from_box)) = self.tray_press.clone() {
                    if self.tray_drag.is_none()
                        && ((x - px).abs() > TRAY_DRAG_THRESHOLD
                            || (y - py).abs() > TRAY_DRAG_THRESHOLD)
                    {
                        if let Some(item) = self.state.tray.iter().find(|i| i.key() == key).cloned() {
                            self.tray_drag = Some(TrayDrag {
                                key: item.key(),
                                service: item.service.clone(),
                                path: item.path.clone(),
                                title: item.label(),
                                icon: item.icon_source().to_string(),
                                mono: item.mono,
                                from_box,
                                x,
                                y,
                            });
                            self.tray_menu = None;
                            // Dragging an icon off the bar: open the tray panel
                            // so there is a drop target to move it into.
                            if !from_box {
                                self.set_tray_open(true, theme);
                            }
                        }
                    }
                }
                if let Some(drag) = self.tray_drag.as_mut() {
                    drag.x = x;
                    drag.y = y;
                    return Flow::Redraw;
                }
                // Context menu rows.
                for (i, (hx, hy, hw, hh, _)) in self.tray_menu_rows.iter().enumerate() {
                    if x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh {
                        let idx = TRAY_MENU_HIT_BASE + i;
                        if self.hovered != Some(idx) {
                            self.hovered = Some(idx);
                            return Flow::Redraw;
                        }
                        return Flow::Idle;
                    }
                }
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
                    // the pointer leaves it, like end4-pC's StateLayer. It is
                    // applied to the output the pointer is on, so hovering one
                    // screen never lights up the other.
                    let output = if self.pointer_output.is_empty() {
                        self.surface_output.clone()
                    } else {
                        self.pointer_output.clone()
                    };
                    let anim = self.anim_for(&output);
                    anim.hover_alpha.to(if idx.is_some() { 1.0 } else { 0.0 }, 120);
                    // The hover pill follows the pointer with the same
                    // lead/trail pair as the active indicator.
                    if let Some(i) = idx {
                        let slot = i as f32;
                        anim.hover_lead.to(slot, 100);
                        anim.hover_trail.to(slot, 300);
                    }
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    let output = if self.pointer_output.is_empty() {
                        self.surface_output.clone()
                    } else {
                        self.pointer_output.clone()
                    };
                    self.anim_for(&output).hover_alpha.to(0.0, 120);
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

/// Number of columns of the tray matrix for `n` icons.
///
/// Square-ish and self-sizing: 1 icon -> 1 column, 4 -> 2, 9 -> 3, 16+ -> 4.
fn tray_grid_cols(n: usize) -> usize {
    if n <= 1 {
        return 1;
    }
    let mut cols = 1usize;
    while cols * cols < n && cols < TRAY_BOX_COLS {
        cols += 1;
    }
    cols
}

/// Paint one tray icon: the themed `IconName` when the app ships one, the
/// `IconPixmap` PNG otherwise. Monochrome pixmaps are tinted so they stay
/// visible on a light bar.
fn draw_tray_icon_at(
    cr: &Context,
    item: &TrayItem,
    theme: &Theme,
    size: f64,
    cx: f64,
    cy: f64,
    tint: maple_theme::Rgba,
) -> bool {
    let source = item.icon_source();
    let drawn = !source.is_empty()
        && maple_core::appicon::draw_tray_icon(cr, source, item.mono, size, cx, cy, tint);
    if !drawn {
        draw_icon(cr, theme, "notifications", size, tint, 0.9, cx, cy);
    }
    drawn
}

/// Where the pin/unpin choices of the tray are stored.
///
/// `MAPLE_TRAY_PREFS` overrides it so tests never touch the real config.
fn tray_prefs_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("MAPLE_TRAY_PREFS") {
        return std::path::PathBuf::from(p);
    }
    maple_config::config_dir().join("maple-shell/tray.json")
}

/// Read the pinned/unpinned tray keys from disk.
fn load_tray_prefs() -> (Vec<String>, Vec<String>, Vec<String>) {
    let empty = (Vec::new(), Vec::new(), Vec::new());
    let Ok(text) = std::fs::read_to_string(tray_prefs_path()) else {
        return empty;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return empty;
    };
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    (list("pinned"), list("unpinned"), list("order"))
}

/// Persist the pinned/unpinned tray keys and the icon order.
fn save_tray_prefs(pinned: &[String], unpinned: &[String], order: &[String]) {
    let path = tray_prefs_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let v = serde_json::json!({ "pinned": pinned, "unpinned": unpinned, "order": order });
    if let Ok(text) = serde_json::to_string_pretty(&v) {
        let _ = std::fs::write(path, text);
    }
}

/// Close every window that belongs to a tray item.
///
/// Matched by PID first (the bus name owner is the app itself), then by class
/// and title, because some apps (Chrome, Electron) run their tray icon in a
/// helper process whose PID differs from the window's.
fn close_tray_windows(item: &TrayItem) {
    let Ok(out) = std::process::Command::new("hyprctl")
        .args(["clients", "-j"])
        .output()
    else {
        return;
    };
    let Ok(clients) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return;
    };
    let Some(list) = clients.as_array() else { return };
    let needles: Vec<String> = [item.id.clone(), item.title.clone(), item.service.clone()]
        .into_iter()
        .map(|s| s.to_lowercase())
        .filter(|s| s.len() >= 3)
        .collect();
    for c in list {
        let pid = c["pid"].as_i64().unwrap_or(0) as i32;
        let class = c["class"].as_str().unwrap_or("").to_lowercase();
        let title = c["title"].as_str().unwrap_or("").to_lowercase();
        let by_pid = item.pid > 0 && pid == item.pid;
        let by_name = needles.iter().any(|n| {
            class.contains(n.as_str()) || title.contains(n.as_str()) || n.contains(&class) && class.len() >= 3
        });
        if !by_pid && !by_name {
            continue;
        }
        if let Some(addr) = c["address"].as_str() {
            let _ = std::process::Command::new("hyprctl")
                .args(["dispatch", "closewindow", &format!("address:{addr}")])
                .output();
        }
    }
}

/// Quit a tray app: SIGTERM to the process that owns its bus name, then close
/// its windows as a fallback for items whose PID is unknown.
fn quit_tray_item(item: &TrayItem) {
    if item.pid > 0 {
        // SIGTERM lets the app run its own shutdown path, so it saves state and
        // removes its tray icon cleanly instead of leaving a ghost behind.
        unsafe {
            libc::kill(item.pid, libc::SIGTERM);
        }
    }
    close_tray_windows(item);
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
        bar.surface_output = "eDP-1".into();
        // The indicator is driven by the LOCAL slot number of this output, so
        // the workspaces it can point at must exist in the snapshot.
        bar.state.workspaces = (1..=5)
            .map(|id| Workspace {
                id,
                name: id.to_string(),
                monitor: "eDP-1".into(),
                ..Default::default()
            })
            .collect();
        bar.state.active_workspace = 1;
        bar.anim_for("eDP-1").ind_lead.snap(0.0);
        bar.anim_for("eDP-1").ind_trail.snap(0.0);
        bar.anim_for("eDP-1").indicator_target = 0.0;

        // `activewindow` arrives first and reports workspace 3.
        bar.set_active_workspace(3);
        assert_eq!(bar.state.active_workspace, 3);
        let target = bar.anim_of("eDP-1").unwrap().indicator_target;
        assert!(
            (target - 2.0).abs() < 0.001,
            "the indicator must head for slot 2, got {target}"
        );

        // The later `activeworkspace` for the same id must not undo it.
        bar.set_active_workspace(3);
        assert!((bar.anim_of("eDP-1").unwrap().indicator_target - 2.0).abs() < 0.001);

        // And it must actually settle there.
        for _ in 0..400 {
            bar.animate(0.016);
        }
        let anim = bar.anim_of("eDP-1").unwrap();
        assert!(
            (anim.ind_lead.value() - 2.0).abs() < 0.01,
            "lead did not settle on the new slot: {}",
            anim.ind_lead.value()
        );
        assert!(
            (anim.ind_trail.value() - 2.0).abs() < 0.01,
            "trail did not settle on the new slot: {}",
            anim.ind_trail.value()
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
        let anim = bar.anim_for("eDP-1");
        anim.ind_lead.snap(0.0);
        anim.ind_trail.snap(0.0);
        anim.ind_lead.to(3.0, 100);
        anim.ind_trail.to(3.0, 300);

        // Halfway through the motion the two edges must be apart.
        let mut max_gap: f32 = 0.0;
        for _ in 0..20 {
            bar.animate(0.016);
            let a = bar.anim_of("eDP-1").unwrap();
            max_gap = max_gap.max((a.ind_lead.value() - a.ind_trail.value()).abs());
        }
        assert!(
            max_gap > 0.5,
            "the pill must stretch while travelling, max gap was {max_gap}"
        );

        // And it must converge exactly on the target, not oscillate forever.
        for _ in 0..400 {
            bar.animate(0.016);
        }
        let anim = bar.anim_of("eDP-1").unwrap();
        assert!(
            (anim.ind_lead.value() - 3.0).abs() < 0.01,
            "lead did not settle: {}",
            anim.ind_lead.value()
        );
        assert!(
            (anim.ind_trail.value() - 3.0).abs() < 0.01,
            "trail did not settle: {}",
            anim.ind_trail.value()
        );
    }

    /// The motion must be frame-rate independent: 60 steps of 16 ms and 120
    /// steps of 8 ms have to land in the same place.
    #[test]
    fn animation_is_frame_rate_independent() {
        let mut a = Bar::new();
        a.config.workspaces.shown = 5;
        a.anim_for("eDP-1").ind_lead.snap(0.0);
        a.anim_for("eDP-1").ind_trail.snap(0.0);
        a.anim_for("eDP-1").ind_lead.to(2.0, 100);
        a.anim_for("eDP-1").ind_trail.to(2.0, 300);
        for _ in 0..60 {
            a.animate(0.016);
        }

        let mut b = Bar::new();
        b.config.workspaces.shown = 5;
        b.anim_for("eDP-1").ind_lead.snap(0.0);
        b.anim_for("eDP-1").ind_trail.snap(0.0);
        b.anim_for("eDP-1").ind_lead.to(2.0, 100);
        b.anim_for("eDP-1").ind_trail.to(2.0, 300);
        for _ in 0..120 {
            b.animate(0.008);
        }

        let av = a.anim_of("eDP-1").unwrap();
        let bv = b.anim_of("eDP-1").unwrap();
        assert!(
            (av.ind_lead.value() - bv.ind_lead.value()).abs() < 0.02,
            "60 Hz and 120 Hz diverged: {} vs {}",
            av.ind_lead.value(),
            bv.ind_lead.value()
        );
        assert!(
            (av.ind_trail.value() - bv.ind_trail.value()).abs() < 0.02,
            "60 Hz and 120 Hz diverged: {} vs {}",
            av.ind_trail.value(),
            bv.ind_trail.value()
        );
    }

    /// The hover overlay fades in and out instead of popping.
    #[test]
    fn hover_overlay_fades() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.anim_for("eDP-1").hover_alpha.snap(0.0);
        bar.anim_for("eDP-1").hover_alpha.to(1.0, 120);
        bar.animate(0.016);
        let mid = bar.anim_of("eDP-1").unwrap().hover_alpha.value();
        assert!(mid > 0.0 && mid < 1.0, "hover must fade in, got {mid}");
        for _ in 0..200 {
            bar.animate(0.016);
        }
        let v = bar.anim_of("eDP-1").unwrap().hover_alpha.value();
        assert!((v - 1.0).abs() < 0.01, "hover did not reach 1: {v}");
    }

    /// Occupancy drives the merged runs, so it must interpolate too.
    #[test]
    fn occupancy_interpolates() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.workspaces = vec![Workspace {
            id: 1,
            name: "1".into(),
            active: true,
            windows: 1,
            classes: vec!["kitty".into()],
            dominant: Some("kitty".into()),
            dominant_title: None,
            monitor: "eDP-1".into(),
        }];
        bar.anim_for("eDP-1");
        bar.animate(0.016);
        let mid = bar.anim_of("eDP-1").unwrap().occ[0].value();
        assert!(mid > 0.0 && mid < 1.0, "occupancy must interpolate, got {mid}");
        for _ in 0..200 {
            bar.animate(0.016);
        }
        let v = bar.anim_of("eDP-1").unwrap().occ[0].value();
        assert!((v - 1.0).abs() < 0.01, "occupancy did not settle: {v}");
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

    /// Two outputs, each with its own workspaces. Hyprland numbers them
    /// globally (1-10 on the first, 11-20 on the second), but every bar must
    /// read 1..10 and list only its own screen's workspaces and app icons.
    fn two_output_bar() -> Bar {
        let mut bar = Bar::new();
        bar.state.workspaces = vec![
            Workspace {
                id: 2,
                name: "2".into(),
                monitor: "eDP-1".into(),
                classes: vec!["vivaldi-stable".into()],
                dominant: Some("vivaldi-stable".into()),
                ..Default::default()
            },
            Workspace {
                id: 11,
                name: "1".into(),
                monitor: "HDMI-A-1".into(),
                classes: vec!["mpv".into()],
                dominant: Some("mpv".into()),
                ..Default::default()
            },
            Workspace {
                id: 12,
                name: "2".into(),
                monitor: "HDMI-A-1".into(),
                classes: vec!["firefox".into()],
                dominant: Some("firefox".into()),
                ..Default::default()
            },
        ];
        bar
    }

    /// The regression the user reported: "las animaciones quieren saltar del
    /// espacio 1 de la pantalla 1 al espacio 3 de la pantalla 2".
    /// The regression the user reported: "el punto azul del espacio activo no
    /// es independiente: el espacio 1 de la pantalla 1 está pintado pero no hay
    /// nada activo, y en la pantalla 2 el espacio 1 no está pintado".
    ///
    /// `hyprland.activeworkspace` only reports the FOCUSED monitor, so a single
    /// global value left the other screen with no active workspace at all and
    /// its dot fell back to slot 1.
    #[test]
    fn active_workspace_is_independent_per_output() {
        let mut bar = two_output_bar();
        bar.config.workspaces.shown = 10;
        // Hyprland reports one active workspace per monitor.
        bar.state.active_by_output.insert("eDP-1".into(), 2);
        bar.state.active_by_output.insert("HDMI-A-1".into(), 12);
        // The global value describes only the focused monitor (the TV).
        bar.state.active_workspace = 12;

        assert_eq!(bar.active_on("eDP-1"), 2, "laptop active workspace");
        assert_eq!(bar.active_on("HDMI-A-1"), 12, "TV active workspace");

        // The laptop's dot must sit on ITS active workspace (2), not on the
        // TV's, and not on the slot-1 fallback.
        let laptop_active: Vec<i64> = bar
            .state
            .workspaces
            .iter()
            .filter(|w| w.monitor == "eDP-1" && w.id == bar.active_on("eDP-1"))
            .map(|w| w.id)
            .collect();
        assert_eq!(laptop_active, vec![2], "the laptop dot must be on workspace 2");

        // The TV's dot must sit on its own active workspace (12 = its slot 2).
        let tv_active: Vec<i64> = bar
            .state
            .workspaces
            .iter()
            .filter(|w| w.monitor == "HDMI-A-1" && w.id == bar.active_on("HDMI-A-1"))
            .map(|w| w.id)
            .collect();
        assert_eq!(tv_active, vec![12], "the TV dot must be on workspace 12");
    }

    /// Without a per-output entry the bar must fall back to the global value
    /// instead of painting nothing.
    #[test]
    fn active_workspace_falls_back_to_the_global_value() {
        let mut bar = two_output_bar();
        bar.state.active_workspace = 11;
        assert_eq!(bar.active_on("HDMI-A-1"), 11);
        assert_eq!(bar.active_on("eDP-1"), 11);
    }

    #[test]
    fn animations_are_independent_per_output() {
        let mut bar = two_output_bar();
        bar.config.workspaces.shown = 10;
        // Both screens start on their first slot.
        bar.anim_for("eDP-1").ind_lead.snap(0.0);
        bar.anim_for("eDP-1").ind_trail.snap(0.0);
        bar.anim_for("HDMI-A-1").ind_lead.snap(0.0);
        bar.anim_for("HDMI-A-1").ind_trail.snap(0.0);

        // The user moves to workspace 12, which is slot 2 of the TV.
        bar.set_active_workspace(12);

        // The TV's pill heads for slot 2…
        let tv_target = bar.anim_of("HDMI-A-1").unwrap().indicator_target;
        assert!(
            (tv_target - 1.0).abs() < 0.001,
            "the TV pill must head for its own slot 2, got {tv_target}"
        );
        // …and the laptop's pill does not move at all.
        let laptop_target = bar.anim_of("eDP-1").unwrap().indicator_target;
        assert!(
            laptop_target.abs() < 0.001,
            "the laptop pill must stay on slot 1, got {laptop_target}"
        );

        for _ in 0..400 {
            bar.animate(0.016);
        }
        assert!((bar.anim_of("HDMI-A-1").unwrap().ind_lead.value() - 1.0).abs() < 0.01);
        assert!(bar.anim_of("eDP-1").unwrap().ind_lead.value().abs() < 0.01);
    }

    /// A workspace change on one output must not touch the other's occupancy.
    #[test]
    fn occupancy_is_independent_per_output() {
        let mut bar = two_output_bar();
        bar.config.workspaces.shown = 10;
        bar.anim_for("eDP-1");
        bar.anim_for("HDMI-A-1");
        for _ in 0..200 {
            bar.animate(0.016);
        }
        // eDP-1 has only workspace 2 (vivaldi), so it is the laptop's slot 1.
        // The TV has 11 and 12, which are its slots 1 and 2.
        let laptop = bar.anim_of("eDP-1").unwrap();
        let tv = bar.anim_of("HDMI-A-1").unwrap();
        assert!(
            (laptop.occ[0].value() - 1.0).abs() < 0.01,
            "laptop slot 1 must be occupied, got {}",
            laptop.occ[0].value()
        );
        assert!(
            laptop.occ[1].value().abs() < 0.01,
            "laptop slot 2 must stay empty, got {}",
            laptop.occ[1].value()
        );
        assert!(
            (tv.occ[0].value() - 1.0).abs() < 0.01 && (tv.occ[1].value() - 1.0).abs() < 0.01,
            "TV slots 1 and 2 must be occupied, got {} and {}",
            tv.occ[0].value(),
            tv.occ[1].value()
        );
    }

    #[test]
    fn each_output_numbers_its_own_workspaces_from_one() {
        let mut bar = two_output_bar();
        bar.surface_output = "HDMI-A-1".into();
        // Workspace 11 is the FIRST workspace of the TV, so it reads 1.
        assert_eq!(bar.local_slot_of(11), Some(1));
        assert_eq!(bar.local_slot_of(12), Some(2));
        // A workspace of the other output has no slot here.
        assert_eq!(bar.local_slot_of(2), None);

        bar.surface_output = "eDP-1".into();
        assert_eq!(bar.local_slot_of(2), Some(1));
        assert_eq!(bar.local_slot_of(11), None);
    }

    /// The bar shows `shown` slots at a time (5 by default) and pages to the
    /// next block when the active workspace crosses the boundary: 1-5, then
    /// 6-10. Paging must follow the LOCAL slot of each screen, not the global
    /// Hyprland id, or the TV would page on the laptop's numbering.
    #[test]
    fn workspaces_page_in_blocks_of_five_per_output() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        // Ten workspaces on the laptop (1-10) and ten on the TV (11-20).
        bar.state.workspaces = (1..=10)
            .map(|id| Workspace {
                id,
                name: id.to_string(),
                monitor: "eDP-1".into(),
                ..Default::default()
            })
            .chain((11..=20).map(|id| Workspace {
                id,
                name: (id - 10).to_string(),
                monitor: "HDMI-A-1".into(),
                ..Default::default()
            }))
            .collect();

        let (_surf, cr) = test_context(80, 900);
        let theme = Theme::default();

        // Laptop on workspace 3: the first page (1-5) is shown.
        bar.state.active_by_output.insert("eDP-1".into(), 3);
        bar.state.active_by_output.insert("HDMI-A-1".into(), 11);
        bar.draw(&cr, &theme, test_size(80, 900));
        let page1: Vec<i64> = bar.ws_hits.iter().map(|h| h.4).collect();
        assert_eq!(page1.len(), 5, "exactly 5 slots per page, got {page1:?}");
        assert_eq!(page1, vec![1, 2, 3, 4, 5], "first page must be 1-5");

        // Laptop moves to workspace 6: the bar pages to 6-10.
        bar.state.active_by_output.insert("eDP-1".into(), 6);
        bar.draw(&cr, &theme, test_size(80, 900));
        let page2: Vec<i64> = bar.ws_hits.iter().map(|h| h.4).collect();
        assert_eq!(page2.len(), 5, "exactly 5 slots per page, got {page2:?}");
        assert_eq!(page2, vec![6, 7, 8, 9, 10], "second page must be 6-10");

        // The TV is on its own workspace 11 (its local slot 1), so it stays on
        // ITS first page (11-15) even though the laptop paged to 6-10.
        bar.draw(
            &cr,
            &theme,
            SurfaceSize {
                width: 80,
                height: 900,
                scale: 1,
                output: maple_core::OutputName::new("HDMI-A-1"),
            },
        );
        let tv_page: Vec<i64> = bar.ws_hits.iter().map(|h| h.4).collect();
        assert_eq!(tv_page.len(), 5, "exactly 5 slots per page, got {tv_page:?}");
        assert_eq!(
            tv_page,
            vec![11, 12, 13, 14, 15],
            "the TV must page on its own numbering"
        );
    }

    #[test]
    fn each_bar_lists_only_its_own_outputs_workspaces() {
        let mut bar = two_output_bar();
        bar.config.workspaces.shown = 10;
        bar.state.active_workspace = 12;

        let (_surf, cr) = test_context(80, 900);
        let theme = Theme::default();

        // TV surface: slots 1 and 2 are mpv and firefox, never vivaldi.
        bar.surface_output = "HDMI-A-1".into();
        bar.draw(
            &cr,
            &theme,
            SurfaceSize {
                width: 80,
                height: 900,
                scale: 1,
                output: maple_core::OutputName::new("HDMI-A-1"),
            },
        );
        let tv_hits: Vec<i64> = bar.ws_hits.iter().map(|h| h.4).collect();
        assert!(
            tv_hits.contains(&11) && tv_hits.contains(&12),
            "TV slots: {tv_hits:?}"
        );
        assert!(
            !tv_hits.contains(&2),
            "the TV bar listed the laptop's workspace: {tv_hits:?}"
        );

        // Laptop surface: only workspace 2, never the TV's 11/12.
        bar.surface_output = "eDP-1".into();
        bar.draw(&cr, &theme, test_size(80, 900));
        let laptop_hits: Vec<i64> = bar.ws_hits.iter().map(|h| h.4).collect();
        assert!(laptop_hits.contains(&2), "laptop slots: {laptop_hits:?}");
        assert!(
            !laptop_hits.contains(&11) && !laptop_hits.contains(&12),
            "the laptop bar listed the TV's workspaces: {laptop_hits:?}"
        );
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

    /// Let the tray panel/menu animations finish, as the tick loop would.
    fn settle_tray_anims(bar: &mut Bar) {
        bar.tray_reveal.snap(1.0);
        bar.tray_menu_reveal.snap(1.0);
    }

    fn tray_item(n: usize) -> TrayItem {
        TrayItem {
            service: format!("org.example.App{n}"),
            path: "/StatusNotifierItem".into(),
            title: format!("App {n}"),
            icon: String::new(),
            ..Default::default()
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
        assert!(bar.tray_reveal.is_running(), "the panel animates open instead of snapping");

        settle_tray_anims(&mut bar);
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
    fn tray_panel_is_always_openable() {
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..2).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_hits.len(), 2);
        // The panel is the drop target icons are dragged INTO, so the chevron
        // exists even when every icon currently fits on the bar.
        let (hx, hy, hw, hh) = bar
            .tray_toggle_hit
            .expect("the tray panel must be openable even with no overflow");
        bar.event(ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0), &theme);
        assert!(bar.tray_open, "the chevron opens the panel");
        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        assert!(bar.tray_box_rect.is_some(), "the empty panel is still drawn as a drop target");
        assert!(bar.tray_box_hits.is_empty(), "no icons inside yet");
    }

    /// Dragging an icon from the bar into the open panel moves it there.
    #[test]
    fn dragging_an_icon_from_the_bar_into_the_panel_moves_it() {
        let tmp = std::env::temp_dir().join(format!("maple-tray-in-{}.json", std::process::id()));
        std::env::set_var("MAPLE_TRAY_PREFS", &tmp);
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..2).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);

        let (hx, hy, hw, hh, service, path) = bar.tray_hits[0].clone();
        let (cx, cy) = (hx + hw / 2.0, hy + hh / 2.0);
        bar.event(ModuleEvent::PointerPress(1, cx, cy), &theme);
        bar.event(ModuleEvent::PointerMove(cx + 20.0, cy), &theme);
        assert!(bar.tray_drag.is_some(), "moving with the button down starts a drag");
        assert!(bar.tray_open, "the panel opens by itself to become the drop target");
        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        let (bx, by, bw, bh) = bar.tray_box_rect.expect("panel rect");
        bar.event(ModuleEvent::PointerMove(bx + bw / 2.0, by + bh / 2.0), &theme);
        bar.event(ModuleEvent::PointerRelease(1, bx + bw / 2.0, by + bh / 2.0), &theme);
        assert!(
            bar.tray_unpinned.contains(&format!("{service}{path}")),
            "dropping inside the panel moves the icon there: {:?}",
            bar.tray_unpinned
        );
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_hits.len(), 1, "the icon left the bar");
        assert_eq!(bar.tray_box_hits.len(), 1, "and now lives in the panel");
        let _ = std::fs::remove_file(&tmp);
    }


    /// Windows-style drag: an icon dragged out of the overflow box onto the
    /// bar is pinned there, and the choice is remembered.
    #[test]
    fn dragging_an_icon_out_of_the_box_pins_it_to_the_bar() {
        let tmp = std::env::temp_dir().join(format!("maple-tray-{}.json", std::process::id()));
        std::env::set_var("MAPLE_TRAY_PREFS", &tmp);
        let mut bar = Bar::new();
        bar.config.workspaces.shown = 5;
        bar.state.tray = (0..5).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);

        bar.draw(&cr, &theme, size);
        let (hx, hy, hw, hh) = bar.tray_toggle_hit.expect("chevron rect");
        bar.event(ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0), &theme);
        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_box_hits.len(), 2, "two icons live in the box");

        let (bx, by, bw, bh, service, path) = bar.tray_box_hits[0].clone();
        let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
        bar.event(ModuleEvent::PointerPress(1, cx, cy), &theme);
        bar.event(ModuleEvent::PointerMove(cx - 30.0, cy), &theme);
        assert!(bar.tray_drag.is_some(), "moving with the button down starts a drag");
        bar.event(ModuleEvent::PointerRelease(1, 20.0, cy), &theme);
        assert!(bar.tray_drag.is_none(), "the drag ends on release");
        assert!(
            bar.tray_pinned.contains(&format!("{service}{path}")),
            "dropping on the bar pins the icon: {:?}",
            bar.tray_pinned
        );
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_hits.len(), TRAY_VISIBLE, "the bar keeps its visible slots");
        assert!(
            bar.tray_hits.iter().any(|h| h.4 == service && h.5 == path),
            "the pinned icon now sits on the bar: {:?}",
            bar.tray_hits.iter().map(|h| h.4.clone()).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_file(&tmp);
    }

    /// Right click opens the context menu with the app actions, including the
    /// ones that close the program.
    #[test]
    fn right_click_opens_the_tray_menu_with_close_options() {
        let tmp = std::env::temp_dir().join(format!("maple-tray-menu-{}.json", std::process::id()));
        std::env::set_var("MAPLE_TRAY_PREFS", &tmp);
        let mut bar = Bar::new();
        bar.state.tray = (0..2).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);

        let (hx, hy, hw, hh, service, path) = bar.tray_hits[0].clone();
        let flow = bar.event(ModuleEvent::PointerPress(3, hx + hw / 2.0, hy + hh / 2.0), &theme);
        assert!(matches!(flow, Flow::Redraw), "the menu must repaint");
        let menu = bar.tray_menu.clone().expect("right click opens the menu");
        assert!(menu.actions.contains(&TrayMenuAction::Open));
        assert!(menu.actions.contains(&TrayMenuAction::CloseWindow));
        assert!(menu.actions.contains(&TrayMenuAction::Quit));
        assert!(menu.actions.contains(&TrayMenuAction::Pin));
        assert!(bar.tray_menu_reveal.is_running(), "the menu animates open");

        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_menu_rows.len(), menu.actions.len());
        let (rx, ry, rw, rh, _) = bar
            .tray_menu_rows
            .iter()
            .find(|r| r.4 == TrayMenuAction::Pin)
            .cloned()
            .expect("pin row");
        bar.event(ModuleEvent::PointerPress(1, rx + rw / 2.0, ry + rh / 2.0), &theme);
        assert!(bar.tray_menu.is_none(), "the menu closes after a row is clicked");
        assert!(
            bar.tray_pinned.contains(&format!("{service}{path}")),
            "the pin row pins the item"
        );
        let _ = std::fs::remove_file(&tmp);
    }

    /// The overflow box must grow to the RIGHT of the bar: clamped to the bar
    /// column it was a 42px sliver where the app names were clipped away.
    #[test]
    fn overflow_box_is_drawn_outside_the_bar_column() {
        let mut bar = Bar::new();
        bar.state.tray = (0..5).map(tray_item).collect();
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);
        let (hx, hy, hw, hh) = bar.tray_toggle_hit.expect("chevron rect");
        bar.event(ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0), &theme);
        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        let (bx, by, bw, bh) = bar.tray_box_rect.expect("box rect");
        let bar_w = theme.px(theme.sizes.vertical_bar_width as f64);
        assert!(bx >= bar_w, "the box starts right of the bar: bx={bx} bar_w={bar_w}");
        // 2 hidden icons -> 2 columns, 1 row: the matrix is sized to its icons.
        let cell = theme.px(TRAY_BOX_CELL);
        let pad = theme.px(TRAY_BOX_PAD);
        assert!(
            (bw - (pad * 2.0 + cell * 2.0)).abs() < 0.5,
            "the matrix is sized to its icons: bw={bw}"
        );
        assert!(
            (bh - (pad * 2.0 + cell)).abs() < 0.5,
            "the matrix is sized to its icons: bh={bh}"
        );
        assert!(by >= 0.0 && by + bh <= 1080.0, "the box stays on screen");
    }


    /// The matrix resizes itself to the number of programs: 1 icon is a 1x1
    /// cell, 4 are 2x2, 9 are 3x3 and 16+ keep 4 columns growing downwards.
    #[test]
    fn tray_matrix_autoresizes_to_the_number_of_programs() {
        assert_eq!(tray_grid_cols(0), 1);
        assert_eq!(tray_grid_cols(1), 1);
        assert_eq!(tray_grid_cols(2), 2);
        assert_eq!(tray_grid_cols(4), 2);
        assert_eq!(tray_grid_cols(5), 3);
        assert_eq!(tray_grid_cols(9), 3);
        assert_eq!(tray_grid_cols(10), 4);
        assert_eq!(tray_grid_cols(16), 4);
        assert_eq!(tray_grid_cols(40), 4);

        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        let mut sizes = Vec::new();
        for n in [1usize, 4, 9] {
            let mut bar = Bar::new();
            bar.state.tray = (0..n).map(tray_item).collect();
            // Everything lives in the panel: nothing pinned to the bar.
            bar.tray_unpinned = bar.state.tray.iter().map(|i| i.key()).collect();
            bar.tray_open = true;
        bar.tray_reveal.snap(1.0);
            bar.tray_reveal.snap(1.0);
            bar.draw(&cr, &theme, size);
            let (_, _, bw, bh) = bar.tray_box_rect.expect("panel rect");
            sizes.push((n, bw, bh));
            assert_eq!(bar.tray_box_hits.len(), n, "every icon is in the matrix");
        }
        // 1 icon: one cell. 4: 2x2. 9: 3x3. The panel grows with the count.
        assert!(sizes[0].1 < sizes[1].1, "2x2 is wider than 1x1: {sizes:?}");
        assert!(sizes[1].1 < sizes[2].1, "3x3 is wider than 2x2: {sizes:?}");
        assert!(sizes[0].2 < sizes[1].2, "2x2 is taller than 1x1: {sizes:?}");
        assert!(sizes[1].2 < sizes[2].2, "3x3 is taller than 2x2: {sizes:?}");
    }

    /// Icons can be reorganised freely inside the matrix by dragging one onto
    /// another cell, and the new order is remembered.
    #[test]
    fn dragging_inside_the_matrix_reorders_the_icons() {
        let tmp = std::env::temp_dir().join(format!("maple-tray-order-{}.json", std::process::id()));
        std::env::set_var("MAPLE_TRAY_PREFS", &tmp);
        let mut bar = Bar::new();
        bar.state.tray = (0..4).map(tray_item).collect();
        bar.tray_unpinned = bar.state.tray.iter().map(|i| i.key()).collect();
        bar.tray_open = true;
        bar.tray_reveal.snap(1.0);
        let theme = Theme::default();
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);
        assert_eq!(bar.tray_box_hits.len(), 4);

        let first = bar.tray_box_hits[0].clone();
        let last = bar.tray_box_hits[3].clone();
        let (fx, fy) = (first.0 + first.2 / 2.0, first.1 + first.3 / 2.0);
        let (lx, ly) = (last.0 + last.2 / 2.0, last.1 + last.3 / 2.0);
        bar.event(ModuleEvent::PointerPress(1, fx, fy), &theme);
        bar.event(ModuleEvent::PointerMove(lx, ly), &theme);
        assert!(bar.tray_drag.is_some(), "the drag started");
        bar.event(ModuleEvent::PointerRelease(1, lx, ly), &theme);
        assert!(bar.tray_drag.is_none(), "the drag ended");

        bar.draw(&cr, &theme, size);
        let order: Vec<String> = bar.tray_box_hits.iter().map(|h| h.4.clone()).collect();
        assert_eq!(
            order,
            vec![
                "org.example.App1",
                "org.example.App2",
                "org.example.App3",
                "org.example.App0"
            ],
            "the dragged icon took the target slot: {order:?}"
        );
        let _ = std::fs::remove_file(&tmp);
    }


    /// The context menu must open BESIDE the icon, never on top of it: the
    /// card starts to the right of the panel that holds the icon.
    #[test]
    fn tray_menu_opens_beside_the_icon_without_covering_it() {
        let tmp = std::env::temp_dir().join(format!("maple-tray-beside-{}.json", std::process::id()));
        std::env::set_var("MAPLE_TRAY_PREFS", &tmp);
        let mut bar = Bar::new();
        bar.state.tray = (0..4).map(tray_item).collect();
        bar.tray_unpinned = bar.state.tray.iter().map(|i| i.key()).collect();
        bar.tray_open = true;
        bar.tray_reveal.snap(1.0);
        let theme = Theme::default();
        let (_surf, cr) = test_context(432, 1080);
        let size = test_size(432, 1080);
        bar.draw(&cr, &theme, size);

        let (ix, iy, iw, ih, _, _) = bar.tray_box_hits[0].clone();
        bar.event(
            ModuleEvent::PointerPress(3, ix + iw / 2.0, iy + ih / 2.0),
            &theme,
        );
        settle_tray_anims(&mut bar);
        bar.draw(&cr, &theme, size);
        let (mx, my, mw, mh) = bar.tray_menu_rect.expect("menu rect");
        let (bx, _, bw, _) = bar.tray_box_rect.expect("panel rect");
        assert!(
            mx >= bx + bw,
            "the menu starts right of the panel: mx={mx} panel_right={}",
            bx + bw
        );
        assert!(
            mx >= ix + iw,
            "the menu never covers the icon: mx={mx} icon_right={}",
            ix + iw
        );
        assert!(
            my <= iy + ih && my + mh >= iy,
            "the menu is vertically aligned with the icon: my={my} icon_y={iy}"
        );
        assert!(mx + mw <= 432.0, "the menu fits inside the surface: {mx}+{mw}");
        let _ = std::fs::remove_file(&tmp);
    }

    /// The panel and menu animations follow the global animation scale: with
    /// animations disabled (speed 0) they snap open instead of animating.
    #[test]
    fn tray_animations_respect_the_global_animation_scale() {
        let mut bar = Bar::new();
        bar.state.tray = (0..5).map(tray_item).collect();
        let mut theme = Theme::default();
        theme.animation = maple_theme::Animation::default().scaled(0.0);
        let (_surf, cr) = test_context(346, 1080);
        let size = test_size(346, 1080);
        bar.draw(&cr, &theme, size);
        let (hx, hy, hw, hh) = bar.tray_toggle_hit.expect("chevron rect");
        bar.event(
            ModuleEvent::PointerPress(1, hx + hw / 2.0, hy + hh / 2.0),
            &theme,
        );
        assert!(bar.tray_open, "the chevron opens the panel");
        // One tick is enough: the duration is 0, so it lands on the target.
        bar.event(ModuleEvent::Tick, &theme);
        assert_eq!(
            bar.tray_reveal.value(),
            1.0,
            "disabled animations must snap the panel open"
        );
        assert!(!bar.tray_reveal.is_running());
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



