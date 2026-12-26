//! Right-side dock: a floating vertical strip of status icons, vertically
//! centred on the right edge, that reveals a popover growing out of the icon.
//!
//! # Why one surface instead of one module per panel
//!
//! wlr-layer-shell surfaces cannot be placed freely: they are anchored to an
//! edge with margins. A popover that "grows out of the icon" therefore has two
//! possible implementations:
//!
//!   * one surface per panel, anchored right with `margin.top` = the icon's y;
//!   * one surface that widens to the left and paints the panel next to the
//!     icon.
//!
//! The second one is what this module does. It is the only way to get a real
//! anchor (the panel's top edge is the icon's top edge, not a margin computed
//! from a y passed over IPC), it needs no extra process per panel, and the
//! reveal animation is a single number instead of a slide from the screen edge.
//!
//! The cost is that the surface becomes wide while a panel is open, so
//! [`Module::input_region`] returns `Rects` covering only the strip and the
//! panel: the empty gap between them stays click-through and the windows
//! underneath keep receiving the mouse.
//!
//! # Items
//!
//! Every item is a [`Item`] variant with its own popover. The list and its
//! order come from `modules.sidedock.items` in the config, so the user picks
//! what the dock shows from Ajustes; an unknown id is ignored instead of
//! breaking the dock.

use maple_core::render::{
    draw_icon, draw_text, fill_rounded, fill_rounded_corners, measure_text, paint_divider,
    paint_progress,
};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::process::Command;

/// Design width of the dock strip.
const DOCK_WIDTH: f64 = 40.0;
/// Design height of one icon button.
const BUTTON: f64 = 36.0;
/// Gap between buttons.
const GAP: f64 = 4.0;
/// Padding inside the strip.
const PAD: f64 = 4.0;
/// Design width of an open popover.
const PANEL_W: f64 = 340.0;
/// Gap between the strip and the popover. Zero: the panel and the strip are
/// one single body, so there must be no seam between them.
const PANEL_GAP: f64 = 0.0;
/// Height of one row inside a popover.
const ROW_H: f64 = 34.0;
/// Padding inside a popover.
const PANEL_PAD: f64 = 12.0;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-sidedock",
        // Overlay: floats above normal windows, like a HUD.
        Layer::Overlay,
        Anchor::RIGHT,
    )
    // The width is resolved at runtime (see `surface_size`): it grows when a
    // popover opens. 0 lets the compositor decide until then.
    .size(Some(DOCK_WIDTH as u32), None)
    .keyboard(KeyboardInteractivity::None)
    // No exclusive zone: the dock must NOT push windows away.
    .exclusive_zone(-1)
    // One dock per screen: the right edge of every monitor gets its own strip.
    .multi_output(true)
    // 16 ms: the reveal animation is driven by the shared engine, so the module
    // has to be woken at frame rate while it runs. The tick handler returns
    // `Flow::Idle` once the animation settles, so an idle dock costs nothing.
    .tick(std::time::Duration::from_millis(16))
    .topics(&[
        "network.",
        "bluetooth.",
        "notifications.",
        "audio.",
        "brightness.",
        "battery.",
        "media.",
        "resources.",
        "clipboard.",
        "updates.",
        "weather.",
        "keyboard.",
        "idle.",
        "tray.",
        "system.",
        "clock.",
        "theme.",
        "sidedock.",
        "hyprland.fullscreen",
    ])
}

/// One icon in the dock, with its own popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Wifi,
    Ethernet,
    Bluetooth,
    Notifications,
    Volume,
    Microphone,
    Brightness,
    Battery,
    Media,
    Resources,
    Clipboard,
    Updates,
    Weather,
    Keyboard,
    Idle,
    Tray,
    System,
    NightLight,
    DoNotDisturb,
    Screenshot,
    ScreenRecord,
    Settings,
    Power,
    Lock,
    Launcher,
    Overview,
}

impl Item {
    /// Every item, in the order Ajustes lists them.
    pub const ALL: [Item; 26] = [
        Item::Wifi,
        Item::Ethernet,
        Item::Bluetooth,
        Item::Notifications,
        Item::Volume,
        Item::Microphone,
        Item::Brightness,
        Item::Battery,
        Item::Media,
        Item::Resources,
        Item::Clipboard,
        Item::Updates,
        Item::Weather,
        Item::Keyboard,
        Item::Idle,
        Item::Tray,
        Item::System,
        Item::NightLight,
        Item::DoNotDisturb,
        Item::Screenshot,
        Item::ScreenRecord,
        Item::Settings,
        Item::Power,
        Item::Lock,
        Item::Launcher,
        Item::Overview,
    ];

    pub fn from_str(s: &str) -> Option<Item> {
        match s {
            "wifi" => Some(Item::Wifi),
            "ethernet" => Some(Item::Ethernet),
            "bluetooth" => Some(Item::Bluetooth),
            "notifications" => Some(Item::Notifications),
            "volume" => Some(Item::Volume),
            "microphone" => Some(Item::Microphone),
            "brightness" => Some(Item::Brightness),
            "battery" => Some(Item::Battery),
            "media" => Some(Item::Media),
            "resources" => Some(Item::Resources),
            "clipboard" => Some(Item::Clipboard),
            "updates" => Some(Item::Updates),
            "weather" => Some(Item::Weather),
            "keyboard" => Some(Item::Keyboard),
            "idle" => Some(Item::Idle),
            "tray" => Some(Item::Tray),
            "system" => Some(Item::System),
            "night_light" => Some(Item::NightLight),
            "do_not_disturb" => Some(Item::DoNotDisturb),
            "screenshot" => Some(Item::Screenshot),
            "screen_record" => Some(Item::ScreenRecord),
            "settings" => Some(Item::Settings),
            "power" => Some(Item::Power),
            "lock" => Some(Item::Lock),
            "launcher" => Some(Item::Launcher),
            "overview" => Some(Item::Overview),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Item::Wifi => "wifi",
            Item::Ethernet => "ethernet",
            Item::Bluetooth => "bluetooth",
            Item::Notifications => "notifications",
            Item::Volume => "volume",
            Item::Microphone => "microphone",
            Item::Brightness => "brightness",
            Item::Battery => "battery",
            Item::Media => "media",
            Item::Resources => "resources",
            Item::Clipboard => "clipboard",
            Item::Updates => "updates",
            Item::Weather => "weather",
            Item::Keyboard => "keyboard",
            Item::Idle => "idle",
            Item::Tray => "tray",
            Item::System => "system",
            Item::NightLight => "night_light",
            Item::DoNotDisturb => "do_not_disturb",
            Item::Screenshot => "screenshot",
            Item::ScreenRecord => "screen_record",
            Item::Settings => "settings",
            Item::Power => "power",
            Item::Lock => "lock",
            Item::Launcher => "launcher",
            Item::Overview => "overview",
        }
    }

    /// Label shown in Ajustes and as the popover title.
    pub fn label(&self) -> &'static str {
        match self {
            Item::Wifi => "Wi-Fi",
            Item::Ethernet => "Ethernet",
            Item::Bluetooth => "Bluetooth",
            Item::Notifications => "Notificaciones",
            Item::Volume => "Volumen",
            Item::Microphone => "Micrófono",
            Item::Brightness => "Brillo",
            Item::Battery => "Batería",
            Item::Media => "Reproductor",
            Item::Resources => "Recursos",
            Item::Clipboard => "Portapapeles",
            Item::Updates => "Actualizaciones",
            Item::Weather => "Clima",
            Item::Keyboard => "Teclado",
            Item::Idle => "Inhibidores",
            Item::Tray => "Bandeja",
            Item::System => "Sistema",
            Item::NightLight => "Luz nocturna",
            Item::DoNotDisturb => "No molestar",
            Item::Screenshot => "Captura",
            Item::ScreenRecord => "Grabar pantalla",
            Item::Settings => "Ajustes",
            Item::Power => "Apagar",
            Item::Lock => "Bloquear",
            Item::Launcher => "Lanzador",
            Item::Overview => "Vista general",
        }
    }

    /// True when the item opens a popover instead of firing an action.
    fn has_popover(&self) -> bool {
        !matches!(
            self,
            Item::Screenshot
                | Item::ScreenRecord
                | Item::Settings
                | Item::Power
                | Item::Lock
                | Item::Launcher
                | Item::Overview
        )
    }
}

/// Default dock contents.
fn default_items() -> Vec<Item> {
    vec![
        Item::Wifi,
        Item::Bluetooth,
        Item::Notifications,
        Item::Volume,
        Item::Settings,
        Item::Power,
    ]
}

/// A Wi-Fi network as published by the provider.
#[derive(Debug, Clone, Default)]
struct WifiNet {
    ssid: String,
    strength: u8,
    active: bool,
    security: String,
}

/// A Bluetooth device as published by the provider.
#[derive(Debug, Clone, Default)]
struct BtDevice {
    mac: String,
    name: String,
    paired: bool,
    connected: bool,
}

/// An output or input device from `audio.streams`.
#[derive(Debug, Clone, Default)]
struct AudioDevice {
    name: String,
    description: String,
    default: bool,
    volume: f64,
    muted: bool,
}

/// A playing application from `audio.streams`.
#[derive(Debug, Clone, Default)]
struct AudioStream {
    index: u32,
    app: String,
    volume: f64,
    muted: bool,
}

/// One notification from `notifications.state`.
#[derive(Debug, Clone, Default)]
struct NotifEntry {
    app: String,
    summary: String,
    body: String,
    dismissed: bool,
}

/// A tray item from `tray.state`.
#[derive(Debug, Clone, Default)]
struct TrayEntry {
    service: String,
    path: String,
    title: String,
    icon: String,
}

/// Everything the dock paints, fed from the bus.
#[derive(Debug, Clone, Default)]
struct State {
    // Network
    wifi_enabled: bool,
    wifi_ssid: Option<String>,
    wifi_icon: String,
    ethernet: bool,
    wifi_networks: Vec<WifiNet>,
    // Bluetooth
    bluetooth_enabled: bool,
    bluetooth_available: bool,
    bluetooth_icon: String,
    bluetooth_devices: Vec<BtDevice>,
    // Audio
    volume: f64,
    muted: bool,
    mic_muted: bool,
    sinks: Vec<AudioDevice>,
    sources: Vec<AudioDevice>,
    streams: Vec<AudioStream>,
    // Notifications
    unread: u32,
    notifications: Vec<NotifEntry>,
    // Brightness
    brightness: f64,
    brightness_available: bool,
    // Battery
    battery_percent: Option<u8>,
    battery_charging: bool,
    battery_minutes: Option<u32>,
    // Media
    media_active: bool,
    media_playing: bool,
    media_title: String,
    media_artist: String,
    media_player: String,
    media_position: f64,
    media_length: f64,
    // Resources
    cpu_percent: f64,
    mem_percent: f64,
    mem_used_gb: f64,
    mem_total_gb: f64,
    swap_percent: f64,
    disk_percent: f64,
    temp: Option<f64>,
    // Clipboard
    clipboard_count: u32,
    clipboard_items: Vec<String>,
    // Updates
    updates_pacman: u32,
    updates_aur: u32,
    // Weather
    weather_city: String,
    weather_temp: String,
    weather_icon: String,
    // Keyboard
    kb_layout: String,
    kb_available: Vec<String>,
    // Idle
    idle_inhibited: bool,
    idle_inhibitors: u32,
    idle_secs: u64,
    // Tray
    tray: Vec<TrayEntry>,
    // System
    sys_hostname: String,
    sys_distro: String,
    sys_kernel: String,
    sys_uptime: String,
    sys_ip: String,
    sys_user: String,
    // Toggles the shell owns
    night_light: bool,
    dnd: bool,
    // Clock (for the calendar popover)
    clock_hour: String,
    clock_minute: String,
    clock_date: String,
    // Fullscreen: the dock hides itself
    fullscreen: bool,
    fullscreen_monitors: Vec<String>,
}

/// A clickable row inside an open popover.
#[derive(Debug, Clone)]
struct RowHit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    action: RowAction,
}

/// What clicking a popover row does.
#[derive(Debug, Clone, PartialEq)]
enum RowAction {
    /// Connect to this Wi-Fi network.
    ConnectWifi(String),
    /// Connect or pair this Bluetooth device.
    ConnectBt(String),
    /// Make this the default output.
    SetSink(String),
    /// Make this the default input.
    SetSource(String),
    /// Open the output device list.
    OpenSinkCombo,
    /// Open the input device list.
    OpenSourceCombo,
    /// Mute/unmute the default output.
    ToggleMuteSink,
    /// Mute/unmute the default input.
    ToggleMuteSource,
    /// Mute/unmute this application.
    MuteStream(u32),
    /// Toggle the Wi-Fi radio.
    ToggleWifi,
    /// Toggle the Bluetooth radio.
    ToggleBluetooth,
    /// Toggle do-not-disturb.
    ToggleDnd,
    /// Toggle the night light.
    ToggleNightLight,
    /// Rescan Wi-Fi networks.
    RescanWifi,
    /// Rescan Bluetooth devices.
    ScanBt,
    /// Open the settings panel.
    OpenSettings,
    /// Open the session menu.
    OpenSession,
    /// Lock the screen.
    Lock,
    /// Open the launcher.
    OpenLauncher,
    /// Open the overview.
    OpenOverview,
    /// Take a screenshot.
    Screenshot,
    /// Start/stop a screen recording.
    ScreenRecord,
    /// Copy a clipboard entry back.
    CopyClipboard(String),
    /// Clear the notification history.
    ClearNotifications,
    /// Pick a timezone.
    SetTimezone(String),
}

/// Which device combobox is open in the volume popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combo {
    Sink,
    Source,
}

/// A slider being dragged inside a popover.
#[derive(Debug, Clone, PartialEq)]
enum Slider {
    /// Master output volume.
    Volume,
    /// Microphone volume.
    Mic,
    /// Screen brightness.
    Brightness,
    /// One application's volume, by sink-input index.
    Stream(u32),
}

pub struct SideDock {
    items: Vec<Item>,
    /// Background opacity 0..=1 (1 = opaque). Configurable.
    opacity: f32,
    /// Optional background colour override (`#RRGGBB`); None = theme layer2.
    background: Option<maple_theme::Rgba>,
    state: State,
    theme: Theme,
    /// Index into `visible_items()` of the icon under the pointer.
    hovered: Option<usize>,
    /// Rects of the drawn buttons, for hit-testing.
    hits: Vec<(f64, f64, f64, f64, Item)>,
    /// The item whose popover is open, if any.
    open: Option<Item>,
    /// Reveal progress 0..1 of the open popover, driven by the shared engine.
    reveal: maple_core::anim::Anim,
    /// Frame-rate independent clock for the animation above.
    clock: maple_core::anim::Clock,
    /// Rows of the open popover, rebuilt every frame.
    rows: Vec<RowHit>,
    /// Slider rects of the open popover: (x, y, w, h, slider).
    sliders: Vec<(f64, f64, f64, f64, Slider)>,
    /// The slider currently being dragged.
    dragging: Option<Slider>,
    /// Timezone list for the calendar popover, loaded once.
    timezones: Vec<String>,
    /// Scroll offset inside a long popover (Wi-Fi, Bluetooth, notifications).
    scroll: f64,
    /// Output the pointer is on, so hover state is scoped to one screen.
    pointer_output: String,
    /// Surface size of the last frame. Cached so the row-limit helper can
    /// compute how many rows fit without threading `size` through every
    /// `draw_*` signature.
    last_size: SurfaceSize,
    /// Which device combobox is open in the volume popover, if any.
    open_combo: Option<Combo>,
    /// True once the one-time setup in `init` has run. `init` is called on
    /// every configure, so the setup must not repeat on each resize.
    initialized: bool,
}

impl SideDock {
    pub fn new() -> Self {
        let cfg = maple_config::Config::load().ok();
        let items = cfg
            .as_ref()
            .map(|c| {
                c.modules
                    .sidedock
                    .items
                    .iter()
                    .filter_map(|s| Item::from_str(s))
                    .collect::<Vec<_>>()
            })
            .filter(|v: &Vec<Item>| !v.is_empty())
            .unwrap_or_else(default_items);
        let (opacity, background) = cfg
            .as_ref()
            .map(|c| {
                (
                    c.modules.sidedock.opacity.clamp(0.0, 1.0),
                    c.modules
                        .sidedock
                        .background
                        .as_deref()
                        .and_then(maple_theme::Rgba::from_hex),
                )
            })
            .unwrap_or((0.85, None));
        SideDock {
            items,
            opacity,
            background,
            state: State::default(),
            theme: Theme::default(),
            hovered: None,
            hits: Vec::new(),
            open: None,
            reveal: maple_core::anim::Anim::new(0.0),
            clock: maple_core::anim::Clock::new(),
            rows: Vec::new(),
            sliders: Vec::new(),
            dragging: None,
            timezones: Vec::new(),
            scroll: 0.0,
            pointer_output: String::new(),
            last_size: SurfaceSize::default(),
            open_combo: None,
            initialized: false,
        }
    }

    /// Total height of the strip for the current item count.
    fn strip_height(&self, theme: &Theme) -> f64 {
        let n = self.items.len().max(1) as f64;
        theme.px(PAD * 2.0 + n * BUTTON + (n - 1.0) * GAP)
    }

    /// True when the dock must stay invisible on this output.
    fn hidden_on(&self, output: &str) -> bool {
        if output.is_empty() {
            return self.state.fullscreen;
        }
        self.state.fullscreen_monitors.iter().any(|m| m == output)
    }

    /// Items actually drawn. Ethernet only appears when a cable is plugged in;
    /// everything else is shown as configured.
    fn visible_items(&self) -> Vec<Item> {
        self.items
            .iter()
            .filter(|i| **i != Item::Ethernet || self.state.ethernet)
            .copied()
            .collect()
    }

    /// Icon and tint for one item, from the live state.
    fn icon_for(&self, item: &Item, theme: &Theme) -> (&'static str, maple_theme::Rgba, bool) {
        let on = theme.colors.primary;
        let off = theme.colors.on_layer1;
        match item {
            Item::Wifi => {
                let icon = if !self.state.wifi_enabled {
                    "wifi_off"
                } else if self.state.wifi_ssid.is_some() {
                    "wifi"
                } else {
                    "wifi_find"
                };
                (icon, if self.state.wifi_enabled { on } else { off }, self.state.wifi_enabled)
            }
            Item::Ethernet => ("settings_ethernet", on, true),
            Item::Bluetooth => {
                let icon = if !self.state.bluetooth_enabled {
                    "bluetooth_disabled"
                } else if self.state.bluetooth_devices.iter().any(|d| d.connected) {
                    "bluetooth_connected"
                } else {
                    "bluetooth"
                };
                (
                    icon,
                    if self.state.bluetooth_enabled { on } else { off },
                    self.state.bluetooth_enabled,
                )
            }
            Item::Notifications => {
                let icon = if self.state.unread > 0 {
                    "notifications_active"
                } else {
                    "notifications"
                };
                (icon, off, self.state.unread > 0)
            }
            Item::Volume => {
                let icon = if self.state.muted || self.state.volume <= 0.01 {
                    "volume_off"
                } else if self.state.volume < 0.4 {
                    "volume_down"
                } else {
                    "volume_up"
                };
                (icon, off, false)
            }
            Item::Microphone => {
                let icon = if self.state.mic_muted { "mic_off" } else { "mic" };
                (icon, if self.state.mic_muted { theme.colors.error } else { off }, false)
            }
            Item::Brightness => {
                let icon = if self.state.brightness < 0.35 {
                    "brightness_low"
                } else if self.state.brightness < 0.7 {
                    "brightness_medium"
                } else {
                    "brightness_high"
                };
                (icon, off, false)
            }
            Item::Battery => {
                let pct = self.state.battery_percent.unwrap_or(0);
                let icon = if self.state.battery_charging {
                    "battery_charging_full"
                } else if pct <= 15 {
                    "battery_alert"
                } else {
                    "battery_full"
                };
                let color = if self.state.battery_charging {
                    theme.colors.success
                } else if pct <= 15 {
                    theme.colors.error
                } else {
                    off
                };
                (icon, color, false)
            }
            Item::Media => ("music_note", if self.state.media_playing { on } else { off }, false),
            Item::Resources => ("monitor_heart", off, false),
            Item::Clipboard => ("content_paste", off, false),
            Item::Updates => {
                let icon = if self.state.updates_pacman + self.state.updates_aur > 0 {
                    "system_update"
                } else {
                    "system_update_alt"
                };
                (icon, off, false)
            }
            Item::Weather => {
                // The provider sends a Material icon name; fall back to a cloud.
                let name = match self.state.weather_icon.as_str() {
                    "" => "cloud",
                    other => other,
                };
                // `draw_icon` needs a &'static str, so map the known set.
                let icon = match name {
                    "sunny" | "clear_day" => "sunny",
                    "partly_cloudy_day" | "partly_cloudy" => "partly_cloudy_day",
                    "cloud" | "cloudy" => "cloud",
                    "rain" | "rainy" => "rainy",
                    "thunderstorm" => "thunderstorm",
                    "snowing" | "snow" => "weather_snowy",
                    "foggy" | "fog" => "foggy",
                    "cloud_off" => "cloud_off",
                    _ => "cloud",
                };
                (icon, off, false)
            }
            Item::Keyboard => ("keyboard", off, false),
            Item::Idle => {
                let icon = if self.state.idle_inhibited {
                    "coffee"
                } else {
                    "bedtime"
                };
                (icon, if self.state.idle_inhibited { on } else { off }, false)
            }
            Item::Tray => ("expand_less", off, false),
            Item::System => ("computer", off, false),
            Item::NightLight => {
                let icon = if self.state.night_light { "nightlight" } else { "nightlight_off" };
                (icon, if self.state.night_light { on } else { off }, self.state.night_light)
            }
            Item::DoNotDisturb => {
                let icon = if self.state.dnd {
                    "do_not_disturb_on"
                } else {
                    "do_not_disturb_off"
                };
                (icon, if self.state.dnd { on } else { off }, self.state.dnd)
            }
            Item::Screenshot => ("screenshot", off, false),
            Item::ScreenRecord => ("screen_record", off, false),
            Item::Settings => ("settings", off, false),
            Item::Power => ("power_settings_new", off, false),
            Item::Lock => ("lock", off, false),
            Item::Launcher => ("apps", off, false),
            Item::Overview => ("grid_view", off, false),
        }
    }

    /// Re-read the dock's own settings from disk.
    fn reload_config(&mut self) {
        let Ok(cfg) = maple_config::Config::load() else { return };
        let sd = &cfg.modules.sidedock;
        let items: Vec<Item> = sd.items.iter().filter_map(|s| Item::from_str(s)).collect();
        if !items.is_empty() {
            self.items = items;
        }
        self.opacity = sd.opacity.clamp(0.0, 1.0);
        self.background = sd.background.as_deref().and_then(maple_theme::Rgba::from_hex);
        // A popover for an item that is no longer in the dock must close.
        if let Some(open) = self.open {
            if !self.items.contains(&open) {
                self.close_popover();
            }
        }
    }

    fn close_popover(&mut self) {
        self.open = None;
        self.reveal.to(0.0, self.theme.animation.element_move_exit_duration);
        self.rows.clear();
        self.sliders.clear();
        self.dragging = None;
        self.scroll = 0.0;
        self.open_combo = None;
    }

    /// Open a popover, or close it when it is already open.
    fn toggle_popover(&mut self, item: Item) {
        if self.open == Some(item) {
            self.close_popover();
            return;
        }
        self.open = Some(item);
        self.open_combo = None;
        self.reveal.snap(0.0);
        self.reveal.to(1.0, self.theme.animation.medium_ms);
        self.scroll = 0.0;
        // Opening the bell means the badge has been seen.
        if item == Item::Notifications {
            publish("notifications.mark_read", serde_json::json!({}));
        }
        // The timezone list is only needed by the calendar popover and reading
        // it forks `timedatectl`, so it is loaded on first use.
        if item == Item::System && self.timezones.is_empty() {
            self.timezones = load_timezones();
        }
    }

    /// Run an action that does not need a popover.
    fn fire(&self, action: RowAction) {
        match action {
            RowAction::ToggleWifi => {
                let next = !self.state.wifi_enabled;
                maple_providers::network::set_wifi_enabled(next);
            }
            RowAction::ToggleBluetooth => maple_providers::bluetooth::toggle_power(),
            RowAction::ToggleDnd => {
                let mut cfg = maple_config::Config::load().unwrap_or_default();
                cfg.modules.notifications.do_not_disturb =
                    !cfg.modules.notifications.do_not_disturb;
                let _ = cfg.save_to(&maple_config::default_config_path());
                publish("theme.changed", serde_json::json!({ "source": "sidedock" }));
            }
            RowAction::ToggleNightLight => {
                // hyprsunset is a toggle daemon: running it turns the filter on,
                // killing it turns it off.
                let running = Command::new("pgrep")
                    .args(["-x", "hyprsunset"])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
                if running {
                    let _ = Command::new("pkill").args(["-x", "hyprsunset"]).output();
                } else {
                    let _ = Command::new("hyprsunset")
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn();
                }
            }
            RowAction::RescanWifi => maple_providers::network::rescan(),
            RowAction::ScanBt => maple_providers::bluetooth::start_scan(),
            RowAction::ConnectWifi(ssid) => {
                maple_providers::network::connect(&ssid, None);
            }
            RowAction::ConnectBt(mac) => {
                let _ = Command::new("bluetoothctl").args(["connect", &mac]).output();
            }
            RowAction::SetSink(name) => maple_providers::audio::set_default_sink(&name),
            RowAction::SetSource(name) => maple_providers::audio::set_default_source(&name),
            // The combobox buttons are handled in `event()`: they toggle
            // `open_combo` instead of running an action.
            RowAction::OpenSinkCombo | RowAction::OpenSourceCombo => {}
            RowAction::ToggleMuteSink => maple_providers::audio::toggle_mute(),
            RowAction::ToggleMuteSource => maple_providers::audio::toggle_mic_mute(),
            RowAction::MuteStream(index) => maple_providers::audio::toggle_stream_mute(index),
            RowAction::CopyClipboard(id) => maple_providers::clipboard::restore(&id),
            RowAction::ClearNotifications => publish("notifications.clear", serde_json::json!({})),
            RowAction::SetTimezone(tz) => {
                // Needs root; pkexec raises the polkit dialog the shell already
                // provides an agent for.
                let _ = Command::new("pkexec")
                    .args(["timedatectl", "set-timezone", &tz])
                    .spawn();
            }
            RowAction::OpenSettings => toggle_module("settings"),
            RowAction::OpenSession => toggle_module("session"),
            RowAction::Lock => toggle_module("lock"),
            RowAction::OpenLauncher => toggle_module("launcher"),
            RowAction::OpenOverview => toggle_module("overview"),
            RowAction::Screenshot => {
                // grim + slurp: select a region, copy it to the clipboard.
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        "grim -g \"$(slurp)\" - | wl-copy",
                    ])
                    .spawn();
            }
            RowAction::ScreenRecord => {
                let running = Command::new("pgrep")
                    .args(["-x", "wf-recorder"])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
                if running {
                    let _ = Command::new("pkill").args(["-x", "wf-recorder"]).output();
                } else {
                    let dir = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                    let path = format!("{dir}/Videos/maple-recording.mp4");
                    let _ = Command::new("wf-recorder")
                        .args(["-f", &path])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn();
                }
            }
        }
    }

    /// Width of the surface: the strip, plus the popover while it is open.
    fn surface_width(&self, theme: &Theme) -> f64 {
        // ALWAYS wide enough for a popover, even when none is open.
        //
        // Resizing the layer surface on open/close was the reason the whole dock
        // re-animated: `apply_geometry` sets `configured = false` on a size
        // change, so the surface stops painting until the compositor sends a new
        // configure, and the frame that follows repaints everything from
        // scratch. With a fixed size there is no configure, no full clear and no
        // re-animation: only the popover's own reveal animates.
        //
        // The empty area is click-through (see `input_region`), so a wide
        // surface costs nothing.
        theme.px(DOCK_WIDTH) + theme.px(PANEL_W + PANEL_GAP)
    }

    /// Y of the icon for `item` inside the strip, in surface coordinates.
    /// Top of the strip inside the surface. The strip is vertically centred, so
    /// when a tall popover makes the surface grow the icons stay in the middle
    /// of the screen instead of jumping to the top.
    fn strip_top(&self, theme: &Theme, size: SurfaceSize) -> f64 {
        let strip = self.strip_height(theme);
        ((size.height as f64 - strip) / 2.0).max(0.0)
    }

    fn icon_y(&self, item: Item, theme: &Theme) -> Option<f64> {
        let items = self.visible_items();
        let idx = items.iter().position(|i| *i == item)?;
        Some(theme.px(PAD) + idx as f64 * (theme.px(BUTTON) + theme.px(GAP)))
    }

    /// The popover's rect: (x, y, w, h). Grows to the LEFT of the strip and is
    /// vertically centred on its icon, clamped to the surface.
    fn panel_rect(&self, theme: &Theme, size: SurfaceSize) -> Option<(f64, f64, f64, f64)> {
        let item = self.open?;
        let strip_w = theme.px(DOCK_WIDTH);
        let icon_y = self.strip_top(theme, size) + self.icon_y(item, theme)?;
        let icon_h = theme.px(BUTTON);
        let w = theme.px(PANEL_W);
        let h = self.panel_height(item, theme);
        // The strip sits at the RIGHT edge of the surface, so the panel grows
        // to its left: `surface_w - strip_w` is where the strip begins, and the
        // panel's right edge is glued to it (no gap: one single body).
        let surface_w = size.width as f64;
        let x = surface_w - strip_w - theme.px(PANEL_GAP) - w;
        // Centre on the icon, then clamp so the panel never leaves the surface.
        let mut y = icon_y + icon_h / 2.0 - h / 2.0;
        let max_y = (size.height as f64 - h).max(theme.px(PAD));
        y = y.clamp(theme.px(PAD), max_y);
        Some((x, y, w, h))
    }

    /// Height of the popover for `item`, from its content.
    fn panel_height(&self, item: Item, theme: &Theme) -> f64 {
        let row = theme.px(ROW_H);
        let pad = theme.px(PANEL_PAD);
        let header = theme.px(30.0);
        let body = match item {
            Item::Wifi => {
                let n = self.state.wifi_networks.len().max(1) as f64;
                n * row + theme.px(40.0)
            }
            Item::Bluetooth => {
                let n = self.state.bluetooth_devices.len().max(1) as f64;
                n * row + theme.px(40.0)
            }
            Item::Notifications => {
                let n = self.state.notifications.len().min(8).max(1) as f64;
                n * theme.px(52.0) + theme.px(40.0)
            }
            Item::Volume => {
                // Two device buttons on top, the unfolded list when a combobox
                // is open, then the per-app streams. Every block is counted:
                // the card is clipped to its own height, so a block left out
                // here is a block painted outside the body.
                let streams = self.state.streams.len() as f64;
                let list = match self.open_combo {
                    Some(Combo::Sink) => self.state.sinks.len() as f64,
                    Some(Combo::Source) => self.state.sources.len() as f64,
                    None => 0.0,
                };
                theme.px(46.0) // the two device buttons
                    + theme.px(8.0) // gap under them
                    + if list > 0.0 {
                        list * theme.px(ROW_H) + theme.px(14.0)
                    } else {
                        0.0
                    }
                    + theme.px(18.0) // "Aplicaciones" heading
                    + if streams > 0.0 {
                        streams * theme.px(46.0)
                    } else {
                        theme.px(16.0) // "Nada reproduciéndose"
                    }
                    + theme.px(8.0) // breathing room at the bottom
            }
            Item::Microphone => self.state.sources.len().max(1) as f64 * row + theme.px(56.0),
            Item::Brightness => theme.px(56.0),
            Item::Battery => theme.px(120.0),
            Item::Media => theme.px(150.0),
            Item::Resources => theme.px(210.0),
            Item::Clipboard => {
                let n = self.state.clipboard_items.len().min(8).max(1) as f64;
                n * row + theme.px(30.0)
            }
            Item::Updates => theme.px(110.0),
            Item::Weather => theme.px(110.0),
            Item::Keyboard => {
                let n = self.state.kb_available.len().max(1) as f64;
                n * row + theme.px(30.0)
            }
            Item::Idle => theme.px(110.0),
            Item::Tray => {
                let n = self.state.tray.len().max(1) as f64;
                n * row + theme.px(30.0)
            }
            Item::System => theme.px(230.0),
            Item::NightLight | Item::DoNotDisturb => theme.px(90.0),
            _ => theme.px(90.0),
        };
        (header + body + pad * 2.0).min(theme.px(560.0))
    }

    /// Draw the strip background: flush with the right edge, rounded only on
    /// the left so it reads as growing out of the bezel.
    fn draw_strip_bg(&self, cr: &Context, theme: &Theme, w: f64, top: f64, h: f64) {
        let radius = theme.rounding.large as f64;
        // `layer2_base` is the OPAQUE layer colour: `layer2` already carries
        // the global transparency, and a popover that lets the window behind
        // bleed through is unreadable.
        let base = self.background.unwrap_or(theme.colors.layer2_base);
        let bg = base.transparentize(1.0 - self.opacity);
        // The strip is only `DOCK_WIDTH` wide and lives at the RIGHT edge of
        // the surface: while a popover is open the surface is much wider, and
        // painting the background across all of it would cover the panel.
        let strip_w = theme.px(DOCK_WIDTH);
        let x0 = w - strip_w;
        let bottom = top + h;
        cr.new_sub_path();
        cr.move_to(w, top);
        cr.line_to(x0 + radius, top);
        cr.arc_negative(
            x0 + radius,
            top + radius,
            radius,
            -std::f64::consts::FRAC_PI_2,
            -std::f64::consts::PI,
        );
        cr.line_to(x0, bottom - radius);
        cr.arc_negative(
            x0 + radius,
            bottom - radius,
            radius,
            std::f64::consts::PI,
            std::f64::consts::FRAC_PI_2,
        );
        cr.line_to(w, bottom);
        cr.close_path();
        cr.set_source_rgba(bg.r as f64, bg.g as f64, bg.b as f64, bg.a as f64);
        cr.fill().ok();
    }

    /// Draw the open popover: a card anchored to the icon, with its content.
    fn draw_panel(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let Some((px, py, pw, ph)) = self.panel_rect(theme, size) else { return };
        let reveal = self.reveal.value_f64();
        if reveal <= 0.001 {
            return;
        }
        // The panel is not a card floating next to the strip: it is the SAME
        // body growing out of the icon. So it uses the strip's own background
        // colour, has no border and no shadow, and its right edge is glued to
        // the strip's left edge.
        //
        // The reveal animates the panel's WIDTH, anchored at the strip: it
        // unfolds leftwards from the icon instead of sliding in from nowhere.
        let radius = theme.rounding.large as f64;
        // The panel body is OPAQUE, unlike the strip.
        //
        // `opacity` is the strip's own setting (0.85 by default) and it exists
        // so the thin strip blends with the wallpaper. Applying it to the panel
        // too made the text unreadable: the window behind showed through the
        // card. `layer2_base` is the opaque layer colour, and the alpha is
        // forced to 1 so neither the global transparency nor the strip's
        // opacity can leak into the body.
        let base = self.background.unwrap_or(theme.colors.layer2_base);
        let bg = base.with_alpha(1.0);
        let right = px + pw;
        let w = pw * reveal;
        let x = right - w;
        // Rounded only on the LEFT corners: the right side merges into the
        // strip, so rounding it would carve a visible notch at the junction.
        fill_rounded_corners(cr, x, py, w, ph, radius, 0.0, 0.0, radius, bg);

        let pad = theme.px(PANEL_PAD);
        let mut y = py + pad;
        let item = self.open.unwrap_or(Item::Wifi);

        // Header: title on the left, an optional action on the right.
        let title = item.label();
        draw_text(
            cr,
            title,
            &theme.fonts.family.title,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            reveal as f64,
            x + pad,
            y,
            Some(pw - pad * 2.0),
            true,
        );
        y += theme.px(26.0);
        paint_divider(cr, theme, x + pad, y, pw - pad * 2.0, theme.px(1.0));
        y += theme.px(8.0);

        // Content, clipped to the card so a long list cannot paint outside it.
        cr.save().ok();
        cr.rectangle(x, py, w, ph);
        cr.clip();
        match item {
            Item::Wifi => self.draw_wifi(cr, theme, x, y, pw, reveal),
            Item::Bluetooth => self.draw_bluetooth(cr, theme, x, y, pw, reveal),
            Item::Notifications => self.draw_notifications(cr, theme, x, y, pw, reveal),
            Item::Volume => self.draw_volume(cr, theme, x, y, pw, reveal),
            Item::Microphone => self.draw_microphone(cr, theme, x, y, pw, reveal),
            Item::Brightness => self.draw_brightness(cr, theme, x, y, pw, reveal),
            Item::Battery => self.draw_battery(cr, theme, x, y, pw, reveal),
            Item::Media => self.draw_media(cr, theme, x, y, pw, reveal),
            Item::Resources => self.draw_resources(cr, theme, x, y, pw, reveal),
            Item::Clipboard => self.draw_clipboard(cr, theme, x, y, pw, reveal),
            Item::Updates => self.draw_updates(cr, theme, x, y, pw, reveal),
            Item::Weather => self.draw_weather(cr, theme, x, y, pw, reveal),
            Item::Keyboard => self.draw_keyboard(cr, theme, x, y, pw, reveal),
            Item::Idle => self.draw_idle(cr, theme, x, y, pw, reveal),
            Item::Tray => self.draw_tray(cr, theme, x, y, pw, reveal),
            Item::System => self.draw_system(cr, theme, x, y, pw, reveal),
            Item::NightLight | Item::DoNotDisturb => {
                self.draw_toggle(cr, theme, x, y, pw, reveal, item)
            }
            _ => {}
        }
        cr.restore().ok();
    }

    /// How many rows of `row_h` fit between `y` and the bottom of the panel.
    ///
    /// The panel height is capped (see `panel_height`), so a long list (Wi-Fi
    /// with 20 networks, notifications, clipboard) would otherwise paint past
    /// the card's bottom edge and get clipped mid-row.
    fn rows_that_fit(&self, theme: &Theme, y: f64, row_h: f64) -> usize {
        let Some((_, py, _, ph)) = self.panel_rect(theme, self.last_size) else {
            return 0;
        };
        let bottom = py + ph - theme.px(PANEL_PAD);
        ((bottom - y) / row_h).floor().max(0.0) as usize
    }

    /// A labelled slider. Returns the y after it.
    #[allow(clippy::too_many_arguments)]
    fn draw_slider(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
        label: &str,
        value: f64,
        slider: Slider,
    ) -> f64 {
        let pad = theme.px(PANEL_PAD);
        let inner = w - pad * 2.0;
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            alpha * 0.8,
            x + pad,
            y,
            Some(inner - theme.px(40.0)),
            true,
        );
        let pct = format!("{}%", (value * 100.0).round() as i64);
        let (tw, _) = measure_text(
            &pct,
            &theme.fonts.family.numbers,
            theme.fonts.size.smallest as f64,
            pango::Weight::Medium,
        );
        draw_text(
            cr,
            &pct,
            &theme.fonts.family.numbers,
            theme.fonts.size.smallest as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            alpha * 0.6,
            x + w - pad - tw,
            y,
            None,
            false,
        );
        let bar_y = y + theme.px(16.0);
        let bar_h = theme.px(6.0);
        paint_progress(
            cr,
            theme,
            x + pad,
            bar_y,
            inner,
            bar_h,
            bar_h / 2.0,
            value.clamp(0.0, 1.0),
        );
        // The hit area is taller than the bar so it is easy to grab.
        self.sliders.push((
            x + pad,
            bar_y - theme.px(6.0),
            inner,
            bar_h + theme.px(12.0),
            slider,
        ));
        bar_y + bar_h + theme.px(10.0)
    }

    /// A clickable row. Returns the y after it.
    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
        icon: &str,
        title: &str,
        subtitle: &str,
        selected: bool,
        action: RowAction,
    ) -> f64 {
        let pad = theme.px(PANEL_PAD);
        let row_h = theme.px(ROW_H);
        let inner = w - pad * 2.0;
        if selected {
            fill_rounded(
                cr,
                x + pad,
                y,
                inner,
                row_h,
                theme.rounding.normal as f64,
                theme.colors.primary_container.with_alpha(0.55 * alpha as f32),
            );
        }
        let fg = if selected {
            theme.colors.on_primary_container
        } else {
            theme.colors.on_layer1
        };
        draw_icon(
            cr,
            theme,
            icon,
            theme.px(16.0),
            fg,
            alpha,
            x + pad + theme.px(14.0),
            y + row_h / 2.0,
        );
        let text_x = x + pad + theme.px(30.0);
        let text_w = inner - theme.px(36.0);
        draw_text(
            cr,
            title,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            fg,
            alpha,
            text_x,
            y + if subtitle.is_empty() {
                row_h / 2.0 - theme.px(8.0)
            } else {
                theme.px(4.0)
            },
            Some(text_w),
            true,
        );
        if !subtitle.is_empty() {
            draw_text(
                cr,
                subtitle,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.6,
                text_x,
                y + theme.px(18.0),
                Some(text_w),
                true,
            );
        }
        self.rows.push(RowHit {
            x: x + pad,
            y,
            w: inner,
            h: row_h,
            action,
        });
        y + row_h
    }

    fn draw_wifi(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        // Radio switch + rescan.
        let state_label = if self.state.wifi_enabled {
            self.state.wifi_ssid.clone().unwrap_or_else(|| "Sin conexión".into())
        } else {
            "Desactivado".into()
        };
        cy = self.draw_row(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            if self.state.wifi_enabled { "wifi" } else { "wifi_off" },
            "Wi-Fi",
            &state_label,
            self.state.wifi_enabled,
            RowAction::ToggleWifi,
        );
        cy = self.draw_row(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            "refresh",
            "Buscar redes",
            "",
            false,
            RowAction::RescanWifi,
        );
        cy += theme.px(4.0);
        paint_divider(cr, theme, x + pad, cy, w - pad * 2.0, theme.px(1.0));
        cy += theme.px(6.0);
        if self.state.wifi_networks.is_empty() {
            draw_text(
                cr,
                "Sin redes",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        let max_rows = self.rows_that_fit(theme, cy, theme.px(ROW_H));
        for net in self.state.wifi_networks.clone().into_iter().take(max_rows) {
            let icon = maple_providers::network::signal_icon(net.strength);
            let subtitle = if net.security.is_empty() || net.security == "--" {
                format!("{}%", net.strength)
            } else {
                format!("{}% · {}", net.strength, net.security)
            };
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                icon,
                &net.ssid,
                &subtitle,
                net.active,
                RowAction::ConnectWifi(net.ssid.clone()),
            );
        }
    }

    fn draw_bluetooth(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        let connected = self.state.bluetooth_devices.iter().filter(|d| d.connected).count();
        let subtitle = if !self.state.bluetooth_available {
            "No disponible".to_string()
        } else if !self.state.bluetooth_enabled {
            "Desactivado".to_string()
        } else if connected > 0 {
            format!("{connected} conectado(s)")
        } else {
            "Activado".to_string()
        };
        cy = self.draw_row(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            if self.state.bluetooth_enabled {
                "bluetooth"
            } else {
                "bluetooth_disabled"
            },
            "Bluetooth",
            &subtitle,
            self.state.bluetooth_enabled,
            RowAction::ToggleBluetooth,
        );
        cy = self.draw_row(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            "search",
            "Buscar dispositivos",
            "",
            false,
            RowAction::ScanBt,
        );
        cy += theme.px(4.0);
        paint_divider(cr, theme, x + pad, cy, w - pad * 2.0, theme.px(1.0));
        cy += theme.px(6.0);
        if self.state.bluetooth_devices.is_empty() {
            draw_text(
                cr,
                "Sin dispositivos",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        let max_rows = self.rows_that_fit(theme, cy, theme.px(ROW_H));
        for dev in self.state.bluetooth_devices.clone().into_iter().take(max_rows) {
            let icon = if dev.connected {
                "bluetooth_connected"
            } else if dev.paired {
                "bluetooth"
            } else {
                "bluetooth_searching"
            };
            let subtitle = if dev.connected {
                "Conectado".to_string()
            } else if dev.paired {
                "Emparejado".to_string()
            } else {
                dev.mac.clone()
            };
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                icon,
                &dev.name,
                &subtitle,
                dev.connected,
                RowAction::ConnectBt(dev.mac.clone()),
            );
        }
    }

    fn draw_notifications(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
    ) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        if self.state.notifications.is_empty() {
            draw_text(
                cr,
                "Sin notificaciones",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        for n in self.state.notifications.iter().take(8).cloned() {
            let row_h = theme.px(52.0);
            let inner = w - pad * 2.0;
            if !n.dismissed {
                fill_rounded(
                    cr,
                    x + pad,
                    cy,
                    inner,
                    row_h - theme.px(4.0),
                    theme.rounding.normal as f64,
                    theme.colors.layer2.with_alpha(0.6 * alpha as f32),
                );
            }
            draw_text(
                cr,
                &n.app,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Semibold,
                theme.colors.primary,
                alpha * 0.9,
                x + pad + theme.px(8.0),
                cy + theme.px(4.0),
                Some(inner - theme.px(16.0)),
                true,
            );
            draw_text(
                cr,
                &n.summary,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha,
                x + pad + theme.px(8.0),
                cy + theme.px(18.0),
                Some(inner - theme.px(16.0)),
                true,
            );
            draw_text(
                cr,
                &n.body,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.6,
                x + pad + theme.px(8.0),
                cy + theme.px(32.0),
                Some(inner - theme.px(16.0)),
                true,
            );
            cy += row_h;
        }
        cy += theme.px(4.0);
        self.draw_row(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            "delete_sweep",
            "Limpiar todo",
            "",
            false,
            RowAction::ClearNotifications,
        );
    }

    fn draw_volume(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let inner = w - pad * 2.0;
        let gap = theme.px(8.0);
        let card_w = (inner - gap) / 2.0;
        // Same scale as the rest of the popover: a compact button, not a slab.
        let card_h = theme.px(46.0);
        let mut cy = y;

        // Two compact buttons on top: input on the LEFT, output on the RIGHT.
        // Each one shows the CURRENT device and, when tapped, unfolds the list
        // of devices to pick another. The list is a combobox, not a permanent
        // list: that is what keeps the popover minimal.
        let sink = self
            .state
            .sinks
            .iter()
            .find(|d| d.default)
            .cloned()
            .unwrap_or_default();
        let source = self
            .state
            .sources
            .iter()
            .find(|d| d.default)
            .cloned()
            .unwrap_or_default();

        self.draw_device_button(
            cr,
            theme,
            x + pad,
            cy,
            card_w,
            card_h,
            alpha,
            "Entrada",
            "mic",
            &short_device_name(&source),
            self.state.mic_muted,
            self.open_combo == Some(Combo::Source),
            RowAction::OpenSourceCombo,
            RowAction::ToggleMuteSource,
        );
        self.draw_device_button(
            cr,
            theme,
            x + pad + card_w + gap,
            cy,
            card_w,
            card_h,
            alpha,
            "Salida",
            "speaker",
            &short_device_name(&sink),
            self.state.muted,
            self.open_combo == Some(Combo::Sink),
            RowAction::OpenSinkCombo,
            RowAction::ToggleMuteSink,
        );
        cy += card_h + theme.px(8.0);

        // The unfolded device list, right under the buttons. It spans the full
        // width so the names are readable, and it is only as tall as the
        // devices it lists.
        if let Some(combo) = self.open_combo {
            let (devices, is_sink) = match combo {
                Combo::Sink => (self.state.sinks.clone(), true),
                Combo::Source => (self.state.sources.clone(), false),
            };
            let row_h = theme.px(ROW_H);
            let list_h = row_h * devices.len() as f64 + theme.px(6.0);
            fill_rounded(
                cr,
                x + pad,
                cy,
                inner,
                list_h,
                theme.rounding.normal as f64,
                theme.colors.layer2.with_alpha(0.7 * alpha as f32),
            );
            let mut ly = cy + theme.px(3.0);
            for dev in devices {
                let selected = dev.default;
                if selected {
                    fill_rounded(
                        cr,
                        x + pad + theme.px(3.0),
                        ly,
                        inner - theme.px(6.0),
                        row_h,
                        theme.rounding.small as f64,
                        theme.colors.primary_container.with_alpha(0.55 * alpha as f32),
                    );
                }
                draw_text(
                    cr,
                    &short_device_name(&dev),
                    &theme.fonts.family.main,
                    theme.fonts.size.smallest as f64,
                    if selected {
                        pango::Weight::Semibold
                    } else {
                        pango::Weight::Normal
                    },
                    if selected {
                        theme.colors.on_primary_container
                    } else {
                        theme.colors.on_layer1
                    },
                    alpha,
                    x + pad + theme.px(10.0),
                    ly + theme.px(7.0),
                    Some(inner - theme.px(20.0)),
                    true,
                );
                self.rows.push(RowHit {
                    x: x + pad + theme.px(3.0),
                    y: ly,
                    w: inner - theme.px(6.0),
                    h: row_h,
                    action: if is_sink {
                        RowAction::SetSink(dev.name.clone())
                    } else {
                        RowAction::SetSource(dev.name.clone())
                    },
                });
                ly += row_h;
            }
            cy += list_h + theme.px(8.0);
        }

        // Per-application volume: only apps with an open stream, which is the
        // only place the value is readable.
        draw_text(
            cr,
            "Aplicaciones",
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            alpha * 0.55,
            x + pad,
            cy,
            None,
            false,
        );
        cy += theme.px(18.0);

        if self.state.streams.is_empty() {
            draw_text(
                cr,
                "Nada reproduciéndose",
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.4,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }

        let max_rows = self.rows_that_fit(theme, cy, theme.px(46.0));
        for s in self.state.streams.clone().into_iter().take(max_rows) {
            let row_h = theme.px(46.0);
            draw_text(
                cr,
                &s.app,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha,
                x + pad,
                cy,
                Some(inner - theme.px(60.0)),
                true,
            );
            let pct = format!("{}%", (s.volume * 100.0).round() as i64);
            let (tw, _) = measure_text(
                &pct,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
            );
            draw_text(
                cr,
                &pct,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha * 0.6,
                x + w - pad - tw - theme.px(24.0),
                cy + theme.px(2.0),
                None,
                false,
            );
            draw_icon(
                cr,
                theme,
                if s.muted { "volume_off" } else { "volume_up" },
                theme.px(14.0),
                if s.muted { theme.colors.error } else { theme.colors.on_layer1 },
                alpha * 0.8,
                x + w - pad - theme.px(8.0),
                cy + theme.px(8.0),
            );
            self.rows.push(RowHit {
                x: x + w - pad - theme.px(20.0),
                y: cy - theme.px(2.0),
                w: theme.px(20.0),
                h: theme.px(20.0),
                action: RowAction::MuteStream(s.index),
            });
            let bar_y = cy + theme.px(20.0);
            let bar_h = theme.px(5.0);
            paint_progress(
                cr,
                theme,
                x + pad,
                bar_y,
                inner,
                bar_h,
                bar_h / 2.0,
                s.volume.clamp(0.0, 1.0),
            );
            self.sliders.push((
                x + pad,
                bar_y - theme.px(6.0),
                inner,
                bar_h + theme.px(12.0),
                Slider::Stream(s.index),
            ));
            cy += row_h;
        }
    }

    /// One compact device button: label, the CURRENT device and a mute toggle.
    /// Tapping the body unfolds the device list (a combobox); the chevron shows
    /// whether it is open.
    #[allow(clippy::too_many_arguments)]
    fn draw_device_button(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        alpha: f64,
        label: &str,
        icon: &str,
        device: &str,
        muted: bool,
        expanded: bool,
        open: RowAction,
        mute: RowAction,
    ) {
        let radius = theme.rounding.normal as f64;
        fill_rounded(
            cr,
            x,
            y,
            w,
            h,
            radius,
            if expanded {
                theme.colors.primary_container.with_alpha(0.45 * alpha as f32)
            } else {
                theme.colors.layer2.with_alpha(0.55 * alpha as f32)
            },
        );
        let pad = theme.px(8.0);
        // Label + icon on the first line.
        draw_icon(
            cr,
            theme,
            icon,
            theme.px(13.0),
            theme.colors.on_layer1,
            alpha * 0.7,
            x + pad + theme.px(6.0),
            y + pad + theme.px(6.0),
        );
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            alpha * 0.55,
            x + pad + theme.px(16.0),
            y + pad,
            Some(w - pad * 2.0 - theme.px(34.0)),
            true,
        );
        // Mute toggle in the corner.
        draw_icon(
            cr,
            theme,
            if muted { "volume_off" } else { "volume_up" },
            theme.px(13.0),
            if muted { theme.colors.error } else { theme.colors.on_layer1 },
            alpha * 0.75,
            x + w - pad - theme.px(6.0),
            y + pad + theme.px(6.0),
        );
        self.rows.push(RowHit {
            x: x + w - pad - theme.px(14.0),
            y: y + pad - theme.px(2.0),
            w: theme.px(18.0),
            h: theme.px(18.0),
            action: mute,
        });
        // Current device, ellipsized, with the chevron that shows the list.
        draw_text(
            cr,
            device,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            alpha,
            x + pad,
            y + theme.px(24.0),
            Some(w - pad * 2.0 - theme.px(16.0)),
            true,
        );
        draw_icon(
            cr,
            theme,
            if expanded { "expand_less" } else { "expand_more" },
            theme.px(13.0),
            theme.colors.on_layer1,
            alpha * 0.6,
            x + w - pad - theme.px(6.0),
            y + theme.px(30.0),
        );
        // The body of the button unfolds the list. Pushed last so the mute
        // corner (pushed before) wins the hit test.
        self.rows.push(RowHit {
            x,
            y,
            w,
            h,
            action: open,
        });
    }

    fn draw_microphone(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
    ) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        let default = self
            .state
            .sources
            .iter()
            .find(|d| d.default)
            .cloned()
            .unwrap_or_default();
        cy = self.draw_slider(
            cr,
            theme,
            x,
            cy,
            w,
            alpha,
            "Micrófono",
            default.volume,
            Slider::Mic,
        );
        cy += theme.px(6.0);
        for dev in self.state.sources.clone() {
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                if dev.default { "mic" } else { "mic_none" },
                &dev.description,
                &format!("{}%", (dev.volume * 100.0).round() as i64),
                dev.default,
                RowAction::SetSource(dev.name.clone()),
            );
        }
        let _ = pad;
    }

    fn draw_brightness(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
    ) {
        if !self.state.brightness_available {
            draw_text(
                cr,
                "Sin control de brillo",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + theme.px(PANEL_PAD),
                y,
                None,
                false,
            );
            return;
        }
        self.draw_slider(
            cr,
            theme,
            x,
            y,
            w,
            alpha,
            "Brillo",
            self.state.brightness,
            Slider::Brightness,
        );
    }

    fn draw_battery(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let pct = self.state.battery_percent.unwrap_or(0);
        let big = theme.fonts.size.large as f64;
        draw_text(
            cr,
            &format!("{pct}%"),
            &theme.fonts.family.numbers,
            big,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            alpha,
            x + pad,
            y,
            None,
            false,
        );
        let status = if self.state.battery_charging {
            "Cargando"
        } else {
            "Descargando"
        };
        draw_text(
            cr,
            status,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.7,
            x + pad,
            y + theme.px(34.0),
            None,
            false,
        );
        if let Some(min) = self.state.battery_minutes {
            let label = format!("{}h {}min restantes", min / 60, min % 60);
            draw_text(
                cr,
                &label,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.55,
                x + pad,
                y + theme.px(54.0),
                None,
                false,
            );
        }
        paint_progress(
            cr,
            theme,
            x + pad,
            y + theme.px(76.0),
            w - pad * 2.0,
            theme.px(8.0),
            theme.px(4.0),
            pct as f64 / 100.0,
        );
    }

    fn draw_media(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        if !self.state.media_active {
            draw_text(
                cr,
                "Nada reproduciéndose",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                y,
                None,
                false,
            );
            return;
        }
        draw_text(
            cr,
            &self.state.media_title,
            &theme.fonts.family.title,
            theme.fonts.size.small as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            alpha,
            x + pad,
            y,
            Some(w - pad * 2.0),
            true,
        );
        draw_text(
            cr,
            &self.state.media_artist,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.7,
            x + pad,
            y + theme.px(20.0),
            Some(w - pad * 2.0),
            true,
        );
        draw_text(
            cr,
            &self.state.media_player,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Normal,
            theme.colors.primary,
            alpha * 0.8,
            x + pad,
            y + theme.px(38.0),
            Some(w - pad * 2.0),
            true,
        );
        let progress = if self.state.media_length > 0.0 {
            self.state.media_position / self.state.media_length
        } else {
            0.0
        };
        paint_progress(
            cr,
            theme,
            x + pad,
            y + theme.px(62.0),
            w - pad * 2.0,
            theme.px(5.0),
            theme.px(2.5),
            progress,
        );
        let state = if self.state.media_playing {
            "Reproduciendo"
        } else {
            "En pausa"
        };
        draw_text(
            cr,
            state,
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.5,
            x + pad,
            y + theme.px(76.0),
            None,
            false,
        );
    }

    fn draw_resources(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let inner = w - pad * 2.0;
        let mut cy = y;
        let rows: [(&str, f64, String); 4] = [
            ("CPU", self.state.cpu_percent / 100.0, format!("{:.0}%", self.state.cpu_percent)),
            (
                "RAM",
                self.state.mem_percent / 100.0,
                format!("{:.1}/{:.1} GB", self.state.mem_used_gb, self.state.mem_total_gb),
            ),
            ("Swap", self.state.swap_percent / 100.0, format!("{:.0}%", self.state.swap_percent)),
            ("Disco", self.state.disk_percent / 100.0, format!("{:.0}%", self.state.disk_percent)),
        ];
        for (label, value, detail) in rows {
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha * 0.8,
                x + pad,
                cy,
                None,
                false,
            );
            let (tw, _) = measure_text(
                &detail,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
            );
            draw_text(
                cr,
                &detail,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.6,
                x + w - pad - tw,
                cy,
                None,
                false,
            );
            paint_progress(
                cr,
                theme,
                x + pad,
                cy + theme.px(16.0),
                inner,
                theme.px(5.0),
                theme.px(2.5),
                value,
            );
            cy += theme.px(34.0);
        }
        if let Some(t) = self.state.temp {
            draw_text(
                cr,
                &format!("{t:.0} °C"),
                &theme.fonts.family.numbers,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                if t > 80.0 {
                    theme.colors.error
                } else {
                    theme.colors.on_layer1
                },
                alpha,
                x + pad,
                cy,
                None,
                false,
            );
        }
    }

    fn draw_clipboard(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
    ) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        if self.state.clipboard_items.is_empty() {
            draw_text(
                cr,
                "Portapapeles vacío",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        let items: Vec<String> = self.state.clipboard_items.iter().take(8).cloned().collect();
        for (i, text) in items.into_iter().enumerate() {
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                "content_paste",
                &text,
                "",
                false,
                RowAction::CopyClipboard(i.to_string()),
            );
        }
    }

    fn draw_updates(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let total = self.state.updates_pacman + self.state.updates_aur;
        draw_text(
            cr,
            &format!("{total}"),
            &theme.fonts.family.numbers,
            theme.fonts.size.large as f64,
            pango::Weight::Bold,
            if total > 0 {
                theme.colors.primary
            } else {
                theme.colors.on_layer1
            },
            alpha,
            x + pad,
            y,
            None,
            false,
        );
        draw_text(
            cr,
            if total == 0 {
                "Todo actualizado"
            } else {
                "actualizaciones pendientes"
            },
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.7,
            x + pad,
            y + theme.px(34.0),
            None,
            false,
        );
        draw_text(
            cr,
            &format!(
                "pacman {} · AUR {}",
                self.state.updates_pacman, self.state.updates_aur
            ),
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.5,
            x + pad,
            y + theme.px(54.0),
            None,
            false,
        );
    }

    fn draw_weather(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        draw_text(
            cr,
            &self.state.weather_temp,
            &theme.fonts.family.numbers,
            theme.fonts.size.large as f64,
            pango::Weight::Bold,
            theme.colors.on_layer1,
            alpha,
            x + pad,
            y,
            None,
            false,
        );
        draw_text(
            cr,
            &self.state.weather_city,
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.7,
            x + pad,
            y + theme.px(34.0),
            Some(w - pad * 2.0),
            true,
        );
    }

    fn draw_keyboard(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
    ) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        if self.state.kb_available.is_empty() {
            draw_text(
                cr,
                &format!("Distribución: {}", self.state.kb_layout),
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.7,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        for layout in self.state.kb_available.clone() {
            let selected = layout == self.state.kb_layout;
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                "keyboard",
                &layout,
                "",
                selected,
                RowAction::OpenSettings,
            );
        }
    }

    fn draw_idle(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        draw_text(
            cr,
            if self.state.idle_inhibited {
                "Inhibido"
            } else {
                "Sin inhibidores"
            },
            &theme.fonts.family.main,
            theme.fonts.size.small as f64,
            pango::Weight::Medium,
            theme.colors.on_layer1,
            alpha,
            x + pad,
            y,
            None,
            false,
        );
        draw_text(
            cr,
            &format!(
                "{} inhibidor(es) · inactivo {}s",
                self.state.idle_inhibitors, self.state.idle_secs
            ),
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha * 0.6,
            x + pad,
            y + theme.px(20.0),
            None,
            false,
        );
    }

    fn draw_tray(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        if self.state.tray.is_empty() {
            draw_text(
                cr,
                "Bandeja vacía",
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.5,
                x + pad,
                cy,
                None,
                false,
            );
            return;
        }
        for item in self.state.tray.clone() {
            let title = if item.title.is_empty() {
                item.service.clone()
            } else {
                item.title.clone()
            };
            cy = self.draw_row(
                cr,
                theme,
                x,
                cy,
                w,
                alpha,
                "notifications",
                &title,
                "",
                false,
                RowAction::OpenSettings,
            );
        }
    }

    fn draw_system(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, alpha: f64) {
        let pad = theme.px(PANEL_PAD);
        let mut cy = y;
        let rows = [
            ("Equipo", self.state.sys_hostname.clone()),
            ("Distribución", self.state.sys_distro.clone()),
            ("Kernel", self.state.sys_kernel.clone()),
            ("Uptime", self.state.sys_uptime.clone()),
            ("IP local", self.state.sys_ip.clone()),
            ("Usuario", self.state.sys_user.clone()),
        ];
        for (label, value) in rows {
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                alpha * 0.55,
                x + pad,
                cy,
                None,
                false,
            );
            draw_text(
                cr,
                &value,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha,
                x + pad + theme.px(90.0),
                cy,
                Some(w - pad * 2.0 - theme.px(90.0)),
                true,
            );
            cy += theme.px(22.0);
        }
    }

    fn draw_toggle(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        alpha: f64,
        item: Item,
    ) {
        let (on, label, action) = match item {
            Item::NightLight => (
                self.state.night_light,
                "Luz nocturna",
                RowAction::ToggleNightLight,
            ),
            _ => (self.state.dnd, "No molestar", RowAction::ToggleDnd),
        };
        self.draw_row(
            cr,
            theme,
            x,
            y,
            w,
            alpha,
            if on { "toggle_on" } else { "toggle_off" },
            label,
            if on { "Activado" } else { "Desactivado" },
            on,
            action,
        );
    }
}

/// A short, readable name for a device card.
///
/// `pactl` descriptions are long ("500 Series Chipset Family HD Audio
/// Headphones") and the card is narrow, so the name is reduced to the part
/// that identifies the device: the `HiFi__<Name>__sink` segment of the node
/// name when present, otherwise the last words of the description.
fn short_device_name(device: &AudioDevice) -> String {
    if let Some(rest) = device.name.split("HiFi__").nth(1) {
        if let Some(seg) = rest.split("__").next() {
            if !seg.is_empty() {
                return seg.replace('_', " ");
            }
        }
    }
    // Fall back to the last two words of the description.
    let words: Vec<&str> = device.description.split_whitespace().collect();
    if words.len() > 2 {
        words[words.len() - 2..].join(" ")
    } else if words.is_empty() {
        device.name.clone()
    } else {
        device.description.clone()
    }
}

/// Publish a message on the bus, ignoring failures (the shell may be down).
fn publish(topic: &str, payload: serde_json::Value) {
    if let Ok(mut client) = maple_ipc::Client::connect_default() {
        let _ = client.publish(&maple_ipc::Message::new(topic, payload));
    }
}

/// Toggle an on-demand module through the same binary.
fn toggle_module(name: &str) {
    let exe = std::env::current_exe().unwrap_or_else(|_| "maple-shell".into());
    let _ = Command::new(exe)
        .arg(format!("toggle-{name}"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Every timezone the system knows, for the calendar popover.
fn load_timezones() -> Vec<String> {
    Command::new("timedatectl")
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

impl Module for SideDock {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = theme.clone();
        // Do NOT snap `reveal` here: `init` runs on EVERY configure, and the
        // surface is reconfigured on every resize — which is exactly what the
        // reveal animation causes. Snapping it to 0 restarted the animation on
        // each frame, so the popover never became visible.
        //
        // `clock.reset()` is also one-time only: resetting the frame clock on
        // every configure made the first `advance(dt)` after a resize see a
        // huge `dt`, which jumped the reveal to its end and read as the whole
        // dock re-appearing.
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.clock.reset();
    }

    fn surface_size(&self, theme: &Theme) -> Option<(Option<u32>, Option<u32>, i32)> {
        let w = self.surface_width(theme).round().max(1.0) as u32;
        // The height is FIXED too, tall enough for the tallest popover. Growing
        // it on open would resize the surface and trigger the same full repaint
        // the width used to cause. The strip stays vertically centred inside it
        // (see `strip_top`), so the icons do not move.
        let strip = self.strip_height(theme);
        let tallest = Item::ALL
            .iter()
            .map(|i| self.panel_height(*i, theme) + theme.px(PAD * 2.0))
            .fold(strip, f64::max);
        let h = tallest.round().max(1.0) as u32;
        // -1 keeps the exclusive zone off: the dock floats over windows.
        Some((Some(w), Some(h), -1))
    }

    /// Only the strip and the open popover accept input. The gap between them
    /// stays click-through, so a wide surface does not swallow clicks meant for
    /// the window underneath.
    fn input_region(&self, theme: &Theme, size: SurfaceSize) -> InputRegion {
        if self.hidden_on(size.output_name()) {
            return InputRegion::Empty;
        }
        let strip_w = theme.px(DOCK_WIDTH) as i32;
        let w = size.width as i32;
        let h = size.height as i32;
        let mut rects = vec![(w - strip_w, 0, strip_w, h)];
        if self.open.is_some() {
            if let Some((px, py, pw, ph)) = self.panel_rect(theme, size) {
                rects.push((px as i32, py as i32, pw as i32, ph as i32));
            }
        }
        InputRegion::Rects(rects)
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let theme = &theme.for_component("sidedock");
        // Do NOT clear the hit rects before the hidden check: `draw()` runs once
        // per output and the rects are shared, so clearing them from the hidden
        // screen wiped the ones the visible screen had just recorded.
        if self.hidden_on(size.output_name()) {
            return;
        }
        self.hits.clear();
        self.rows.clear();
        self.sliders.clear();
        self.last_size = size;

        let w = size.width as f64;
        let h = size.height as f64;
        let strip_w = theme.px(DOCK_WIDTH);

        // The strip is flush with the right screen edge and only rounds its
        // LEFT corners, so it reads as growing out of the bezel.
        //
        // While a popover is open the strip and the panel must read as ONE
        // body: if the strip kept only its own height there would be a step
        // where the panel continues past it. So the strip's background is
        // stretched to cover the union of both vertical bands.
        let strip_top = self.strip_top(theme, size);
        let strip_h = self.strip_height(theme);
        let (bg_top, bg_h) = match self.panel_rect(theme, size) {
            Some((_, py, _, ph)) => {
                let top = strip_top.min(py);
                let bottom = (strip_top + strip_h).max(py + ph);
                (top, bottom - top)
            }
            None => (strip_top, strip_h),
        };
        self.draw_strip_bg(cr, theme, w, bg_top, bg_h);

        let items = self.visible_items();
        let mut y = self.strip_top(theme, size) + theme.px(PAD);
        for (idx, item) in items.iter().enumerate() {
            let bx = w - strip_w + theme.px(PAD);
            let bw = strip_w - theme.px(PAD * 2.0);
            let bh = theme.px(BUTTON);
            let hovered = self.hovered == Some(idx);
            let is_open = self.open == Some(*item);
            if hovered || is_open {
                fill_rounded(
                    cr,
                    bx,
                    y,
                    bw,
                    bh,
                    theme.rounding.normal as f64,
                    if is_open {
                        theme.colors.primary_container
                    } else {
                        theme.colors.layer2_hover
                    },
                );
            }
            let (icon, color, _active) = self.icon_for(item, theme);
            let cx = bx + bw / 2.0;
            let cy = y + bh / 2.0;
            let icon_color = if is_open {
                theme.colors.on_primary_container
            } else {
                color
            };
            draw_icon(cr, theme, icon, theme.px(20.0), icon_color, 1.0, cx, cy);

            // Unread badge on the notification icon.
            if *item == Item::Notifications && self.state.unread > 0 {
                let label = if self.state.unread > 9 {
                    "9+".to_string()
                } else {
                    self.state.unread.to_string()
                };
                let (tw, _) = measure_text(
                    &label,
                    &theme.fonts.family.numbers,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Bold,
                );
                let badge_w = (tw + theme.px(8.0)).max(theme.px(16.0));
                let badge_h = theme.px(16.0);
                let bxx = cx + theme.px(2.0);
                let byy = cy - theme.px(12.0);
                fill_rounded(
                    cr,
                    bxx,
                    byy,
                    badge_w,
                    badge_h,
                    badge_h / 2.0,
                    theme.colors.error,
                );
                draw_text(
                    cr,
                    &label,
                    &theme.fonts.family.numbers,
                    theme.fonts.size.smallest as f64,
                    pango::Weight::Bold,
                    theme.colors.on_error,
                    1.0,
                    bxx + theme.px(4.0),
                    byy + theme.px(1.0),
                    None,
                    false,
                );
            }

            self.hits.push((bx, y, bw, bh, *item));
            y += bh + theme.px(GAP);
        }

        // The popover is painted last so it floats over the strip.
        self.draw_panel(cr, theme, size);
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Tick => {
                // Advance the reveal animation with the shared engine. `dt` is
                // the real elapsed time, so the motion looks the same at 60 and
                // 120 Hz. The surface width is fixed while a popover is open, so
                // this only needs a redraw, never a resize.
                let dt = self.clock.tick();
                if self.reveal.advance(dt) {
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
                // A drag in progress owns the pointer.
                if self.dragging.is_some() {
                    self.apply_drag(x);
                    return Flow::Redraw;
                }
                let hit = self
                    .hits
                    .iter()
                    .position(|(hx, hy, hw, hh, _)| {
                        x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh
                    });
                if hit != self.hovered {
                    self.hovered = hit;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(1, x, y) => {
                // 1) A slider inside the open popover: start dragging.
                if let Some((_, _, _, _, slider)) = self
                    .sliders
                    .iter()
                    .find(|(sx, sy, sw, sh, _)| {
                        x >= *sx && x <= sx + sw && y >= *sy && y <= sy + sh
                    })
                    .cloned()
                {
                    self.dragging = Some(slider);
                    self.apply_drag(x);
                    return Flow::Redraw;
                }
                // 2) A row inside the open popover.
                if let Some(row) = self
                    .rows
                    .iter()
                    .find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
                    .cloned()
                {
                    // The device buttons unfold a list instead of running an
                    // action, and picking a device closes it again.
                    match row.action {
                        RowAction::OpenSinkCombo => {
                            self.open_combo = if self.open_combo == Some(Combo::Sink) {
                                None
                            } else {
                                Some(Combo::Sink)
                            };
                            return Flow::Redraw;
                        }
                        RowAction::OpenSourceCombo => {
                            self.open_combo = if self.open_combo == Some(Combo::Source) {
                                None
                            } else {
                                Some(Combo::Source)
                            };
                            return Flow::Redraw;
                        }
                        RowAction::SetSink(_) | RowAction::SetSource(_) => {
                            self.fire(row.action);
                            self.open_combo = None;
                            return Flow::Redraw;
                        }
                        _ => {}
                    }
                    self.fire(row.action);
                    return Flow::Redraw;
                }
                // 3) An icon in the strip.
                let item = self
                    .hits
                    .iter()
                    .find(|(hx, hy, hw, hh, _)| {
                        x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh
                    })
                    .map(|(_, _, _, _, item)| *item);
                match item {
                    Some(item) if item.has_popover() => {
                        self.toggle_popover(item);
                        Flow::Redraw
                    }
                    Some(item) => {
                        // Action items fire directly.
                        let action = match item {
                            Item::Screenshot => RowAction::Screenshot,
                            Item::ScreenRecord => RowAction::ScreenRecord,
                            Item::Settings => RowAction::OpenSettings,
                            Item::Power => RowAction::OpenSession,
                            Item::Lock => RowAction::Lock,
                            Item::Launcher => RowAction::OpenLauncher,
                            Item::Overview => RowAction::OpenOverview,
                            _ => return Flow::Idle,
                        };
                        self.fire(action);
                        Flow::Redraw
                    }
                    None => {
                        // A click outside the strip and outside the popover
                        // closes it, like any popup.
                        if self.open.is_some() {
                            self.close_popover();
                            return Flow::Redraw;
                        }
                        Flow::Idle
                    }
                }
            }
            ModuleEvent::PointerRelease(1, _, _) => {
                if self.dragging.take().is_some() {
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Scroll(dy) => {
                if self.open.is_some() {
                    self.scroll = (self.scroll - dy * 24.0).max(0.0);
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::FocusLost => {
                // The user interacted with something else: close the popover.
                if self.open.is_some() {
                    self.close_popover();
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Bus(msg) => self.on_bus(msg),
            // The dock's item list, opacity and colour live in the config, so
            // a change made in Ajustes has to be re-read here.
            ModuleEvent::ThemeChanged(_) => {
                self.reload_config();
                Flow::Redraw
            }
            ModuleEvent::Configure(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

impl SideDock {
    /// Apply a slider drag at pointer x.
    fn apply_drag(&mut self, x: f64) {
        let Some(slider) = self.dragging.clone() else { return };
        let Some((sx, _, sw, _, _)) = self
            .sliders
            .iter()
            .find(|(_, _, _, _, s)| *s == slider)
            .cloned()
        else {
            return;
        };
        let value = ((x - sx) / sw).clamp(0.0, 1.0);
        match slider {
            Slider::Volume => {
                maple_providers::audio::set_device_volume("@DEFAULT_SINK@", value);
                self.state.volume = value;
            }
            Slider::Mic => {
                maple_providers::audio::set_source_volume("@DEFAULT_SOURCE@", value);
            }
            Slider::Brightness => {
                maple_providers::brightness::set_percent((value * 100.0).round() as u8);
                self.state.brightness = value;
            }
            Slider::Stream(index) => {
                maple_providers::audio::set_stream_volume(index, value);
                if let Some(s) = self.state.streams.iter_mut().find(|s| s.index == index) {
                    s.volume = value;
                }
            }
        }
    }

    /// Handle one bus message.
    fn on_bus(&mut self, msg: maple_ipc::Message) -> Flow {
        match msg.topic.as_str() {
            "network.state" => {
                self.state.wifi_enabled = msg.payload["wifi_enabled"].as_bool().unwrap_or(false);
                self.state.wifi_ssid = msg.payload["ssid"].as_str().map(|s| s.to_string());
                self.state.wifi_icon = msg.payload["icon"].as_str().unwrap_or("wifi").to_string();
                self.state.ethernet = msg.payload["ethernet"].as_bool().unwrap_or(false);
                Flow::Redraw
            }
            "network.wifi_list" => {
                self.state.wifi_networks = msg
                    .payload
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|n| WifiNet {
                                ssid: n["ssid"].as_str().unwrap_or("").to_string(),
                                strength: n["strength"].as_u64().unwrap_or(0) as u8,
                                active: n["active"].as_bool().unwrap_or(false),
                                security: n["security"].as_str().unwrap_or("").to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            "bluetooth.state" => {
                self.state.bluetooth_available =
                    msg.payload["available"].as_bool().unwrap_or(false);
                self.state.bluetooth_enabled =
                    msg.payload["enabled"].as_bool().unwrap_or(false);
                self.state.bluetooth_icon = msg
                    .payload["icon"]
                    .as_str()
                    .unwrap_or("bluetooth_disabled")
                    .to_string();
                self.state.bluetooth_devices = msg.payload["devices"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|d| BtDevice {
                                mac: d["mac"].as_str().unwrap_or("").to_string(),
                                name: d["name"].as_str().unwrap_or("").to_string(),
                                paired: d["paired"].as_bool().unwrap_or(false),
                                connected: d["connected"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            "audio.state" => {
                self.state.volume = msg.payload["volume"].as_f64().unwrap_or(0.0);
                self.state.muted = msg.payload["muted"].as_bool().unwrap_or(false);
                self.state.mic_muted = msg.payload["mic_muted"].as_bool().unwrap_or(false);
                Flow::Redraw
            }
            "audio.streams" => {
                self.state.sinks = msg.payload["sinks"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|d| AudioDevice {
                                name: d["name"].as_str().unwrap_or("").to_string(),
                                description: d["description"].as_str().unwrap_or("").to_string(),
                                default: d["default"].as_bool().unwrap_or(false),
                                volume: d["volume"].as_f64().unwrap_or(0.0),
                                muted: d["muted"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.state.sources = msg.payload["sources"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|d| AudioDevice {
                                name: d["name"].as_str().unwrap_or("").to_string(),
                                description: d["description"].as_str().unwrap_or("").to_string(),
                                default: d["default"].as_bool().unwrap_or(false),
                                volume: d["volume"].as_f64().unwrap_or(0.0),
                                muted: d["muted"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.state.streams = msg.payload["streams"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|s| AudioStream {
                                index: s["index"].as_u64().unwrap_or(0) as u32,
                                app: s["app"].as_str().unwrap_or("").to_string(),
                                volume: s["volume"].as_f64().unwrap_or(0.0),
                                muted: s["muted"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // A device can disappear while its combobox is open (headphones
                // unplugged, USB DAC removed, HDMI monitor powered off). The
                // list is rebuilt from the bus every 1.5 s, so the open combo
                // must follow it: if the list it was showing is now empty, or
                // the device it was pointing at is gone, close it instead of
                // leaving a stale panel with rows that no longer exist.
                if let Some(combo) = self.open_combo {
                    let devices = match combo {
                        Combo::Sink => &self.state.sinks,
                        Combo::Source => &self.state.sources,
                    };
                    if devices.is_empty() {
                        self.open_combo = None;
                        return Flow::Redraw;
                    }
                }
                // A stream that stopped playing takes its slider with it: drop
                // a drag that points at an index no longer in the list, or the
                // next pointer move would write to a dead sink-input.
                if let Some(Slider::Stream(idx)) = self.dragging {
                    if !self.state.streams.iter().any(|s| s.index == idx) {
                        self.dragging = None;
                    }
                }
                Flow::Redraw
            }
            "notifications.state" => {
                self.state.unread = msg.payload["unread"].as_u64().unwrap_or(0) as u32;
                self.state.notifications = msg.payload["items"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|n| NotifEntry {
                                app: n["app"].as_str().unwrap_or("").to_string(),
                                summary: n["summary"].as_str().unwrap_or("").to_string(),
                                body: n["body"].as_str().unwrap_or("").to_string(),
                                dismissed: n["dismissed"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            "brightness.state" => {
                self.state.brightness_available =
                    msg.payload["available"].as_bool().unwrap_or(false);
                self.state.brightness = msg.payload["percent"]
                    .as_u64()
                    .map(|p| p as f64 / 100.0)
                    .unwrap_or(0.0);
                Flow::Redraw
            }
            "battery.state" => {
                self.state.battery_percent =
                    msg.payload["percent"].as_u64().map(|v| v as u8);
                self.state.battery_charging =
                    msg.payload["charging"].as_bool().unwrap_or(false);
                self.state.battery_minutes =
                    msg.payload["minutes"].as_u64().map(|v| v as u32);
                Flow::Redraw
            }
            "media.state" => {
                self.state.media_active = msg.payload["active"].as_bool().unwrap_or(false);
                self.state.media_playing = msg.payload["playing"].as_bool().unwrap_or(false);
                self.state.media_title =
                    msg.payload["title"].as_str().unwrap_or("").to_string();
                self.state.media_artist =
                    msg.payload["artist"].as_str().unwrap_or("").to_string();
                self.state.media_player =
                    msg.payload["player"].as_str().unwrap_or("").to_string();
                self.state.media_position = msg.payload["position"].as_f64().unwrap_or(0.0);
                self.state.media_length = msg.payload["length"].as_f64().unwrap_or(0.0);
                Flow::Redraw
            }
            "resources.state" => {
                self.state.cpu_percent = msg.payload["cpu_percent"].as_f64().unwrap_or(0.0);
                self.state.mem_percent = msg.payload["mem_percent"].as_f64().unwrap_or(0.0);
                let total_kb = msg.payload["mem_total_kb"].as_f64().unwrap_or(0.0);
                let used_kb = msg.payload["mem_used_kb"].as_f64().unwrap_or(0.0);
                self.state.mem_total_gb = total_kb / 1_048_576.0;
                self.state.mem_used_gb = used_kb / 1_048_576.0;
                self.state.swap_percent = msg.payload["swap_percent"].as_f64().unwrap_or(0.0);
                self.state.disk_percent = msg.payload["disk_percent"].as_f64().unwrap_or(0.0);
                self.state.temp = msg.payload["temp"].as_f64();
                Flow::Redraw
            }
            "clipboard.state" => {
                self.state.clipboard_count =
                    msg.payload["count"].as_u64().unwrap_or(0) as u32;
                self.state.clipboard_items = msg.payload["items"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|i| i["text"].as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            "updates.state" => {
                self.state.updates_pacman =
                    msg.payload["pacman"].as_u64().unwrap_or(0) as u32;
                self.state.updates_aur = msg.payload["aur"].as_u64().unwrap_or(0) as u32;
                Flow::Redraw
            }
            "weather.state" => {
                self.state.weather_city =
                    msg.payload["city"].as_str().unwrap_or("").to_string();
                self.state.weather_temp =
                    msg.payload["temp"].as_str().unwrap_or("--°").to_string();
                self.state.weather_icon =
                    msg.payload["icon"].as_str().unwrap_or("cloud").to_string();
                Flow::Redraw
            }
            "keyboard.state" => {
                self.state.kb_layout =
                    msg.payload["layout"].as_str().unwrap_or("us").to_string();
                self.state.kb_available = msg.payload["available"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            "idle.state" => {
                self.state.idle_inhibited =
                    msg.payload["inhibited"].as_bool().unwrap_or(false);
                self.state.idle_inhibitors =
                    msg.payload["inhibitors"].as_u64().unwrap_or(0) as u32;
                self.state.idle_secs = msg.payload["idle_secs"].as_u64().unwrap_or(0);
                Flow::Redraw
            }
            "tray.state" => {
                self.state.tray = msg.payload["items"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|i| TrayEntry {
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
            "system.state" => {
                self.state.sys_hostname =
                    msg.payload["hostname"].as_str().unwrap_or("").to_string();
                self.state.sys_distro =
                    msg.payload["distro"].as_str().unwrap_or("").to_string();
                self.state.sys_kernel =
                    msg.payload["kernel"].as_str().unwrap_or("").to_string();
                self.state.sys_uptime =
                    msg.payload["uptime"].as_str().unwrap_or("").to_string();
                self.state.sys_ip = msg.payload["ip"].as_str().unwrap_or("").to_string();
                self.state.sys_user = msg.payload["user"].as_str().unwrap_or("").to_string();
                Flow::Redraw
            }
            "clock.time" => {
                let h = msg.payload["hour"].as_u64().unwrap_or(0);
                let m = msg.payload["minute"].as_u64().unwrap_or(0);
                self.state.clock_hour = format!("{h:02}");
                self.state.clock_minute = format!("{m:02}");
                Flow::Redraw
            }
            "hyprland.fullscreen" => {
                self.state.fullscreen = msg.payload["active"].as_bool().unwrap_or(false);
                self.state.fullscreen_monitors = msg.payload["monitors"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }
}
