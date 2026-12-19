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
    draw_icon, draw_text, fill_rounded, measure_text, paint_circular_outline,
    paint_circular_progress, };
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use std::time::Duration;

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
    /// Animated slot position of the active-workspace indicator. Slides from
    /// the old workspace to the new one instead of jumping.
    indicator_slot: f64,
    /// Target slot the indicator is animating towards.
    indicator_target: f64,
    /// When the pointer entered the resource zone. `Some` while hovering; the
    /// popup opens after a short dwell, like end4-pC's hover popups.
    resources_hover_since: Option<std::time::Instant>,
    /// True while the resources popup was opened by hovering (so leaving the
    /// zone closes it again). A click-opened popup stays until clicked again.
    resources_opened_by_hover: bool,
}

/// Base index for status-icon hover tracking.
const STATUS_HIT_BASE: usize = 10_000;

/// Sentinel hover index for the resource ring.
const RESOURCES_HIT: usize = 9998;

/// Base index for tray-icon hover tracking.
const TRAY_HIT_BASE: usize = 20_000;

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
        Bar { state, config, hovered: None, ws_hits: Vec::new(), launcher_hit: None, resources_hit: None, status_hits: Vec::new(), tray_hits: Vec::new(), indicator_slot: 0.0, indicator_target: 0.0, resources_hover_since: None, resources_opened_by_hover: false }
    }

    fn status_enabled(&self, id: &str) -> bool {
        self.config
            .status_icons
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.enabled)
            .unwrap_or(true)
    }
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

    /// While a fullscreen window is focused the bar is click-through, so the
    /// pointer never gets stuck on the left edge during a game.
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        // Hidden during fullscreen: no input either, so the game gets every
        // click on the left edge.
        if self.state.fullscreen {
            InputRegion::Empty
        } else {
            InputRegion::Full
        }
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
        self.indicator_slot = (ws - first).max(0) as f64;
        self.indicator_target = self.indicator_slot;
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        // A fullscreen game owns the screen: paint nothing at all. Releasing
        // the exclusive zone was not enough — the bar kept drawing itself on
        // top of the game.
        if self.state.fullscreen {
            self.ws_hits.clear();
            self.status_hits.clear();
            self.tray_hits.clear();
            self.launcher_hit = None;
            self.resources_hit = None;
            return;
        }
        // Scope the theme to this component: the per-component scale
        // slider multiplies every `theme.px()` call below.
        let theme = &theme.for_component("bar");
        let w = size.width as f64;
        let h = size.height as f64;
        let cx = w / 2.0;

        // Transparent over the wallpaper (end4-pC: showBackground=false).
        if self.config.show_background {
            let bg = if self.config.follow_frame_color {
                theme.colors.by_name(&self.config.frame_color)
            } else {
                theme.colors.layer0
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
        for (idx, ws) in ws_list.iter().take(shown).enumerate() {
            let active = ws.active || ws.id == self.state.active_workspace;
            let cy = y + ws_button / 2.0;

            // Every workspace is clickable, including empty ones, so the user
            // can switch to a fresh workspace from the bar.
            self.ws_hits.push((0.0, y, w, ws_button, ws.id));

            let ws_hovered = self.hovered == Some(idx);
            // Backgrounds are painted AFTER the loop as merged runs, so that
            // two adjacent occupied workspaces read as one continuous shape
            // instead of two stacked pills with a visible seam.
            let _ = ws_hovered;

            // Content: app icon when the workspace has windows (end4-pC
            // `showWindows`), otherwise the workspace number.
            // Foreground must contrast with the run painted behind it:
            // active sits on `primary_container`, occupied on
            // `secondary_container`, empty on nothing. Using `on_primary` here
            // (as before) put near-white text on a near-white container, so the
            // active workspace number was invisible.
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
                let drawn = maple_core::appicon::draw_app_icon(
                    cr,
                    class,
                    title,
                    theme.px(16.0),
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
            y += ws_button;
        }

        // ---- Workspace backgrounds, painted as merged runs ----
        //
        // The old code painted one pill per slot and then a solid `primary`
        // capsule on top of the active one. That made the active workspace a
        // loud block, darkened empty workspaces, and left a visible seam
        // between two adjacent occupied slots.
        //
        // The rule now:
        //   * empty workspace  -> nothing painted at all
        //   * occupied         -> a soft `secondary_container` run
        //   * active           -> a soft `primary_container` run
        //   * adjacent slots of the same kind merge into ONE rounded run, so
        //     two occupied workspaces side by side read as a single shape.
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

            // Walk the slots and emit one run per contiguous group of occupied
            // slots, then overlay the active segment on top of that run.
            let mut i = 0usize;
            while i < kinds.len() {
                if kinds[i] == 0 {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < kinds.len() && kinds[i] == 1 {
                    i += 1;
                }
                let end = i; // exclusive
                let top = base_y + start as f64 * slot_h + margin;
                let len = (end - start) as f64 * slot_h - (slot_h - pill);
                fill_rounded(
                    cr,
                    cx - pill / 2.0,
                    top,
                    pill,
                    len,
                    pill / 2.0,
                    theme.colors.secondary_container,
                );

                // Active segment: a softer tint drawn INSIDE the run, inset so
                // the run's silhouette is untouched.
                let active_idx = ws_list
                    .iter()
                    .take(shown)
                    .position(|ws| ws.active || ws.id == self.state.active_workspace);
                if let Some(a) = active_idx {
                    if a >= start && a < end {
                        let inset = theme.px(2.0);
                        let a_top = base_y + a as f64 * slot_h + margin + inset;
                        let a_len = pill - inset * 2.0;
                        fill_rounded(
                            cr,
                            cx - pill / 2.0 + inset,
                            a_top,
                            pill - inset * 2.0,
                            a_len,
                            (pill - inset * 2.0) / 2.0,
                            theme.colors.primary_container,
                        );
                    }
                }
            }

            // The active workspace may be EMPTY: it still needs its own marker,
            // otherwise there is no feedback about where the user is.
            let active_idx = ws_list
                .iter()
                .take(shown)
                .position(|ws| ws.active || ws.id == self.state.active_workspace);
            if let Some(a) = active_idx {
                if kinds.get(a).copied().unwrap_or(0) == 0 {
                    let top = base_y + a as f64 * slot_h + margin;
                    fill_rounded(
                        cr,
                        cx - pill / 2.0,
                        top,
                        pill,
                        pill,
                        pill / 2.0,
                        theme.colors.primary_container,
                    );
                }
            }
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
        // Painted above the status icons, bottom-up, each with its real icon
        // when the item exposes one and a Material Symbol fallback otherwise.
        self.tray_hits.clear();
        for (i, item) in self.state.tray.iter().rev().enumerate() {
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
                && maple_core::appicon::draw_app_icon(
                    cr,
                    &item.icon,
                    &item.title,
                    theme.px(16.0),
                    cx,
                    by + theme.px(12.0),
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
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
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
                // Slide the indicator towards its target (ease-out, 60 fps).
                let diff = self.indicator_target - self.indicator_slot;
                if diff.abs() > 0.01 {
                    self.indicator_slot += diff * 0.30;
                    dirty = true;
                } else if self.indicator_slot != self.indicator_target {
                    self.indicator_slot = self.indicator_target;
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
                        if ws != self.state.active_workspace {
                            self.state.active_workspace = ws;
                            for w in self.state.workspaces.iter_mut() {
                                w.active = w.id == ws;
                            }
                            // Animate the indicator towards the new slot.
                            let shown = self.config.workspaces.shown.max(1) as i64;
                            let group = ((ws.max(1) - 1) / shown) as i64;
                            let first = group * shown + 1;
                            self.indicator_target = (ws - first).max(0) as f64;
                        }
                    }
                    Flow::Redraw
                }
                "hyprland.activewindow" => {
                    if let Some(ws) = msg.payload["workspace"]["id"].as_i64() {
                        if ws > 0 {
                            self.state.active_workspace = ws;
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
                    if active != self.state.fullscreen {
                        self.state.fullscreen = active;
                        // The exclusive zone changes, so the runtime must
                        // re-apply the surface geometry.
                        return Flow::Redraw;
                    }
                    Flow::Idle
                }
                _ => Flow::Idle,
            },
            ModuleEvent::PointerPress(1, x, y) => {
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
            ModuleEvent::PointerMove(x, y) => {
                if let Some((hx, hy, hw, hh)) = self.launcher_hit {
                    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
                        if self.hovered != Some(LAUNCHER_HIT) {
                            self.hovered = Some(LAUNCHER_HIT);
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

/// Toggle maple-launcher through its Unix socket, falling back to spawning it.
fn toggle_launcher() {
    let sock = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .map(|p| p.join("maple-launcher.sock"));
    if let Some(sock) = sock {
        if sock.exists() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock) {
                use std::io::Write;
                let _ = stream.write_all(b"toggle\n");
                return;
            }
        }
    }
    let _ = std::process::Command::new("maple-launcher").arg("toggle").spawn();
}

fn current_hour() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:02}", (secs / 3600) % 24)
}

fn current_minute() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:02}", (secs / 60) % 60)
}

/// Short date as `DD/MM`.
fn current_date() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86400;
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = y;
    format!("{d:02}/{m:02}")
}
