//! Settings module (SUPER+I): the system configuration app.
//!
//! Mirrors end4-pC's settings structure with a left navigation rail and these
//! pages:
//!   Personalización · General · Barra · Escritorio · Interfaz · Servicios ·
//!   Hyprland · Acerca de
//!
//! Design rules:
//! - NO scrim: the panel floats over the desktop without dimming it.
//! - Sliders apply live: every drag writes the value and broadcasts
//!   `theme.changed`, so all modules repaint immediately.
//! - The panel itself is opaque (`*_base` tokens) so it stays readable even
//!   when the user raises the shell transparency.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, stroke_rounded};
use maple_core::{Flow, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use std::rc::Rc;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-settings",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    // 16 ms tick: the panel animates its hover/press feedback and the page
    // transition, exactly like the bar's liquid indicator. Without a tick the
    // panel could only repaint on pointer events, so every hover was an
    // instant jump instead of a fade.
    .tick(std::time::Duration::from_millis(16))
    .topics(&["theme.", "settings.", "hyprland.monitors", "hyprland.monitor_event"])
}

/// Pidfile used by `maple-shell toggle-settings`.
pub fn pidfile_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("maple-shell/settings.pid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    // --- Apariencia ---
    Personalization,
    Accents,
    Animations,
    Wallpaper,
    // --- Interfaz ---
    Bar,
    Panels,
    /// Iconos y textos de la shell, todos en un sitio.
    IconsAndText,
    /// Lanzador de aplicaciones (SUPER+D).
    Launcher,
    /// Monitores: resolución, escala, refresco, rotación y posición.
    Display,
    // --- Sistema ---
    Notifications,
    Power,
    /// Zona horaria, distribuciones de teclado y datos del equipo.
    System,
    // --- Avanzado ---
    Hyprland,
    About,
    // --- Conexiones (subcategorías, como Android) ---
    Wifi,
    Bluetooth,
    Network,
    ShellUpdates,
    SystemUpdates,
}

impl Page {
    /// Every page, in the order they appear in the navigation rail.
    const ALL: [Page; 19] = [
        Page::Personalization,
        Page::Accents,
        Page::Animations,
        Page::Wallpaper,
        Page::Bar,
        Page::Panels,
        Page::IconsAndText,
        Page::Launcher,
        Page::Display,
        Page::Notifications,
        Page::Power,
        Page::System,
        Page::Hyprland,
        Page::About,
        Page::Wifi,
        Page::Bluetooth,
        Page::Network,
        Page::ShellUpdates,
        Page::SystemUpdates,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Personalization => "Personalización",
            Page::Accents => "Colores de acento",
            Page::Animations => "Animaciones",
            Page::Wallpaper => "Fondo de pantalla",
            Page::Bar => "Barra",
            Page::Panels => "Paneles",
            Page::IconsAndText => "Iconos y textos",
            Page::Launcher => "Lanzador",
            Page::Display => "Pantalla",
            Page::Notifications => "Notificaciones",
            Page::Power => "Energía",
            Page::System => "Sistema",
            Page::Hyprland => "Hyprland",
            Page::Wifi => "WiFi",
            Page::Bluetooth => "Bluetooth",
            Page::Network => "Red",
            Page::ShellUpdates => "Actualizaciones de la shell",
            Page::SystemUpdates => "Actualizaciones del sistema",
            Page::About => "Acerca de",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Personalization => "tune",
            Page::Accents => "palette",
            Page::Animations => "animation",
            Page::Wallpaper => "image",
            Page::Bar => "toast",
            Page::Panels => "dashboard",
            Page::IconsAndText => "label",
            Page::Launcher => "search",
            Page::Display => "monitor",
            Page::Notifications => "notifications",
            Page::Power => "battery_saver",
            Page::System => "settings_suggest",
            Page::Hyprland => "select_window_2",
            Page::Wifi => "wifi",
            Page::Bluetooth => "bluetooth",
            Page::Network => "lan",
            Page::ShellUpdates => "system_update",
            Page::SystemUpdates => "package",
            Page::About => "info",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Page::Personalization => "Escala, transparencia y tipografía de la interfaz",
            Page::Accents => "Color de acento global o por componente",
            Page::Animations => "Duración y suavizado de las transiciones",
            Page::Wallpaper => "Fondo de pantalla y comportamiento del escritorio",
            Page::Bar => "Contenido y disposición de la barra",
            Page::Panels => "Sidebar, dock, OSD y controles de medios",
            Page::IconsAndText => "Iconos de aplicaciones, dock y etiquetas",
            Page::Launcher => "Resultados, atajos y acciones del lanzador",
            Page::Display => "Resolución, escala, refresco, rotación y posición",
            Page::Notifications => "Avisos, historial y modo No molestar",
            Page::Power => "Batería, brillo y comportamiento al cerrar la tapa",
            Page::System => "Zona horaria, distribuciones de teclado y equipo",
            Page::Hyprland => "Compositor: monitores, recarga y versión",
            Page::Wifi => "Redes inalámbricas y punto de acceso",
            Page::Bluetooth => "Dispositivos emparejados y conexión",
            Page::Network => "Interfaces, conexiones activas y estado",
            Page::ShellUpdates => "Barra, paneles y módulos de maple-shell",
            Page::SystemUpdates => "Paquetes de pacman y AUR",
            Page::About => "Versión, arquitectura y estado",
        }
    }

    /// The category this page belongs to (Android-style grouping).
    fn category(self) -> Category {
        match self {
            Page::Personalization | Page::Accents | Page::Animations | Page::Wallpaper => {
                Category::Appearance
            }
            Page::Bar | Page::Panels | Page::IconsAndText | Page::Launcher => Category::Interface,
            Page::Display => Category::Display,
            Page::Notifications | Page::Power | Page::System => Category::System,
            Page::Hyprland | Page::About => Category::Advanced,
            Page::Wifi | Page::Bluetooth | Page::Network => Category::Connections,
            Page::ShellUpdates | Page::SystemUpdates => Category::Updates,
        }
    }
}

/// Top-level groups shown in the navigation rail, like Android Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Connections,
    Appearance,
    Interface,
    /// Monitores: su propia categoría de nivel superior, entre Interfaz y
    /// Sistema, como en end4-pC.
    Display,
    System,
    Advanced,
    Updates,
}

impl Category {
    const ALL: [Category; 7] = [
        Category::Connections,
        Category::Appearance,
        Category::Interface,
        Category::Display,
        Category::System,
        Category::Advanced,
        Category::Updates,
    ];

    fn label(self) -> &'static str {
        match self {
            Category::Connections => "Conexiones",
            Category::Appearance => "Apariencia",
            Category::Interface => "Interfaz",
            Category::Display => "Pantalla",
            Category::System => "Sistema",
            Category::Advanced => "Avanzado",
            Category::Updates => "Actualizaciones",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Category::Connections => "wifi",
            Category::Appearance => "palette",
            Category::Interface => "dashboard",
            Category::Display => "monitor",
            Category::System => "settings",
            Category::Advanced => "build",
            Category::Updates => "system_update",
        }
    }

    /// Pages that belong to this category, in order.
    fn pages(self) -> Vec<Page> {
        Page::ALL.iter().copied().filter(|p| p.category() == self).collect()
    }

    /// The category's pages grouped into SUBCATEGORIES (sections), like
    /// Android Settings: inside "Conexiones" you find "WiFi", "Bluetooth" and
    /// "Red" as separate entries instead of one page with everything stacked.
    ///
    /// A section with a single page is still a section: the heading gives the
    /// rail a rhythm and keeps every category looking the same.
    fn sections(self) -> Vec<(&'static str, Vec<Page>)> {
        match self {
            Category::Connections => vec![
                ("WiFi", vec![Page::Wifi]),
                ("Bluetooth", vec![Page::Bluetooth]),
                ("Red", vec![Page::Network]),
            ],
            Category::Appearance => vec![
                ("Tema", vec![Page::Personalization, Page::Accents]),
                ("Movimiento", vec![Page::Animations]),
                ("Escritorio", vec![Page::Wallpaper]),
            ],
            Category::Interface => vec![
                ("Barra", vec![Page::Bar]),
                ("Paneles", vec![Page::Panels]),
                ("Iconos y textos", vec![Page::IconsAndText]),
                ("Lanzador", vec![Page::Launcher]),
            ],
            Category::Display => vec![("Monitores", vec![Page::Display])],
            Category::System => vec![
                ("Notificaciones", vec![Page::Notifications]),
                ("Energía", vec![Page::Power]),
                ("Sistema", vec![Page::System]),
            ],
            Category::Advanced => vec![
                ("Compositor", vec![Page::Hyprland]),
                ("Sistema", vec![Page::About]),
            ],
            Category::Updates => vec![
                ("Shell", vec![Page::ShellUpdates]),
                ("Paquetes", vec![Page::SystemUpdates]),
            ],
        }
    }

    fn description(self) -> &'static str {
        match self {
            Category::Connections => "WiFi · Bluetooth · Punto de acceso",
            Category::Appearance => "Colores, transparencia, escala y fondo",
            Category::Interface => "Barra, paneles y sus componentes",
            Category::Display => "Monitores, resolución, escala y orientación",
            Category::System => "Notificaciones, energía y conexiones",
            Category::Advanced => "Compositor e información del sistema",
            Category::Updates => "Componentes de maple-shell y paquetes del sistema",
        }
    }

}

/// A clickable region registered during draw, resolved on pointer press.
#[derive(Debug, Clone)]
struct Hit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    action: Action,
}

/// Editable text fields in the settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextField {
    /// Window-title substring for an icon override.
    OverrideTitle,
    /// Icon name (or absolute path) for an icon override.
    OverrideIcon,
    /// Password for the network the user just picked.
    WifiPassword,
    /// Fixed address of the profile being edited.
    WifiAddress,
    /// Gateway of the profile being edited.
    WifiGateway,
    /// DNS resolvers of the profile being edited.
    WifiDns,
    /// Filter for the timezone list.
    TimezoneFilter,
    /// Code of the keyboard layout to add (e.g. `es`, `latam`).
    LayoutInput,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
enum Action {
    SelectPage(Page),
    /// Open a category (shows its pages on the right).
    SelectCategory(Category),
    /// Go back to the category list.
    BackToCategories,
    // Iconos y textos
    /// Add or remove an icon from the right-side dock.
    ToggleDockItem(String),
    /// Use real application icons instead of Material Symbols.
    ToggleRealAppIcons,
    /// Delete a per-title icon override.
    RemoveIconOverride(String),
    /// Show or hide the workspace numbers.
    ToggleWorkspaceNumbers,
    // Lanzador
    /// Accept ctrl+j / ctrl+k as down / up.
    ToggleLauncherVim,
    /// Offer reboot / shutdown / logout / suspend in `>` mode.
    ToggleLauncherDangerous,
    /// Step the maximum number of visible results.
    CycleLauncherMaxShown,
    /// Open the launcher to try it.
    OpenLauncher,
    /// Focus a text field so it captures keystrokes.
    FocusField(TextField),
    /// Commit the icon override currently typed in the fields.
    AddIconOverride,
    // Personalización
    ToggleTransparency,
    ToggleAutomatic,
    ToggleTint,
    ToggleAnimation,
    ToggleTransparencyGlobal,
    ToggleAccentGlobal,
    SliderBackground,
    SliderContent,
    SliderRounding,
    SliderSizes,
    SliderFonts,
    SliderAnimation,
    SliderAnimShort,
    SliderAnimMedium,
    SliderAnimLong,
    SliderComponentScale(String),
    SliderComponentTransparency(String),
    ToggleComponent(String),
    CycleColor(String),
    OpenPicker(String),
    OpenComponentPicker(String),
    PickerSv,
    PickerHue,
    PickerPreset(String),
    PickerClose,
    // Barra
    ToggleBarBackground,
    ToggleDividers,
    ToggleWorkspaces,
    ToggleResourcesCpu,
    ToggleResourcesRam,
    ToggleClockDate,
    ToggleStatusIcon(String),
    // General
    ToggleClockSeconds,
    ToggleClockDateGeneral,
    // Escritorio
    ToggleWallpaperModule,
    // Interfaz
    ToggleAnimations,
    // Servicios
    ToggleWifi,
    ToggleHotspot,
    ConnectWifi(String),
    /// Submit the password typed for the pending network.
    SubmitWifiPassword,
    /// Close the password prompt without connecting.
    CancelWifiPassword,
    /// Open the settings wheel of a saved network.
    OpenWifiProfile(String),
    /// Close the profile editor.
    CloseWifiProfile,
    /// Switch the edited profile between DHCP and a fixed address.
    ToggleWifiManual,
    /// Toggle "connect automatically" on the edited profile.
    ToggleWifiAutoconnect,
    /// Save the edited profile and bring it up.
    SaveWifiProfile,
    /// Forget (delete) the edited profile.
    ForgetWifiProfile,
    ConnectBt(String),
    ToggleBluetooth,
    ToggleNotifications,
    ToggleDnd,
    ToggleNotifGroup,
    ToggleNotifIcon,
    ToggleNotifActions,
    ToggleNotifDrag,
    ToggleNotifMiddle,
    ToggleNotifUrgencyBg,
    SliderNotifTimeout,
    SliderNotifMinTimeout,
    SliderNotifDiscordTimeout,
    SliderNotifMaxVisible,
    CycleNotifPosition,
    ToggleUpdates,
    /// Check GitHub for new commits in the maple-shell checkout.
    CheckShellUpdates,
    /// Pull, rebuild and install the shell.
    ApplyShellUpdates,
    /// Update pacman + AUR + Flatpak in one go.
    ApplySystemUpdates,
    /// Rebuild AUR packages compiled against an older Qt.
    RepairQtPackages,
    // Hyprland
    ReloadHyprland,
    // Pantalla
    /// Select which monitor the page is editing.
    SelectMonitor(usize),
    /// Enable or disable the selected monitor.
    ToggleMonitorEnabled,
    /// Cycle the selected monitor's resolution/refresh mode.
    CycleMonitorMode,
    /// Cycle the selected monitor's rotation.
    CycleMonitorTransform,
    /// Nudge the selected monitor's scale by `delta` (in 0.05 steps).
    NudgeMonitorScale(i32),
    /// Nudge the selected monitor's X position by `delta` pixels.
    NudgeMonitorX(i32),
    /// Nudge the selected monitor's Y position by `delta` pixels.
    NudgeMonitorY(i32),
    /// Re-read the monitor list from the compositor.
    RefreshMonitors,
    /// Apply a presentation mode to every connected output.
    SetPresentationMode(super::display::PresentationMode),
    // Sistema
    /// Pick a timezone from the filtered list.
    SetTimezone(String),
    /// Type into the timezone filter.
    FocusTimezoneFilter,
    /// Clear the timezone filter.
    ClearTimezoneFilter,
    /// Add a keyboard layout to the Hyprland list.
    AddKeyboardLayout(String),
    /// Remove a keyboard layout from the Hyprland list.
    RemoveKeyboardLayout(String),
    /// Make a layout the first (default) one.
    SetPrimaryLayout(String),
    /// Type into the "add layout" field.
    FocusLayoutInput,
    /// Commit the layout typed in the field.
    SubmitLayoutInput,
    /// Re-read the timezone and layout state from the system.
    RefreshSystemInfo,
}

/// Keyboard layouts configured in Hyprland, in order (first = default).
///
/// Read from `hyprctl devices -j`, which reports the live `layout` list of the
/// first keyboard. Nothing is hardcoded: whatever the user put in
/// `input:kb_layout` is what this returns.
fn read_kb_layouts() -> Vec<String> {
    let Ok(out) = std::process::Command::new("hyprctl")
        .args(["devices", "-j"])
        .output()
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    v["keyboards"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|kb| kb["layout"].as_str())
        .map(|s| {
            s.split(',')
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Persist the layout list into the user's Hyprland config.
///
/// This Hyprland runs a Lua config, so `hyprctl keyword` only changes the
/// running session. The value is written into `~/.config/hypr/custom/` as a
/// small Lua file that the main config already sources, which keeps the change
/// across restarts without rewriting the user's own files.
fn persist_kb_layouts(joined: &str) -> bool {
    let Some(home) = std::env::var_os("HOME") else {
        return false;
    };
    let dir = std::path::PathBuf::from(home).join(".config/hypr/custom");
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let path = dir.join("maple-keyboard.lua");
    let body = format!(
        "-- Generado por maple-shell (Ajustes > Sistema).\n\
         -- Distribuciones de teclado. Se aplica al iniciar Hyprland.\n\
         hl.config({{ input = {{ kb_layout = \"{joined}\" }} }})\n"
    );
    std::fs::write(&path, body).is_ok()
}

/// Result of the last Wi-Fi connection attempt, shared with the worker thread.
///
/// Kept apart from `maple_updater::progress`: that one drives the updates
/// page, and a Wi-Fi message showing up there would be noise.
fn wifi_result() -> &'static std::sync::Mutex<Option<String>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

/// Profile read from NetworkManager by the worker thread.
fn wifi_profile_result() -> &'static std::sync::Mutex<Option<super::wifi_profile::Profile>> {
    static SLOT: std::sync::OnceLock<
        std::sync::Mutex<Option<super::wifi_profile::Profile>>,
    > = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

fn wifi_busy() -> &'static std::sync::atomic::AtomicBool {
    static SLOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    &SLOT
}

fn wifi_gen() -> &'static std::sync::atomic::AtomicU64 {
    static SLOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    &SLOT
}

pub struct Settings {
    config: maple_config::Config,
    /// Shared, so `draw` can hand a cheap clone to the `&mut self` helpers
    /// without cloning the whole theme (it owns a HashMap: ~4ms per frame).
    theme: Rc<Theme>,
    /// Token key currently open in the colour picker (`None` = closed).
    picker_key: Option<String>,
    /// Hue 0..360 and saturation/value 0..1 of the picker.
    picker_h: f32,
    picker_s: f32,
    picker_v: f32,
    /// Action of the element under the pointer, for hover feedback. Storing
    /// the action (not an index) survives the per-frame rebuild of `hits`.
    hovered: Option<Action>,
    /// Whether our hotspot is currently active.
    hotspot_active: bool,
    /// Preview progress 0..1 for the animation page.
    anim_preview: f32,
    /// Scroll offset of the content area (pixels).
    scroll: f64,
    /// Max scroll offset allowed, computed while drawing.
    max_scroll: f64,
    /// Height the content actually needed last frame.
    content_used: f64,
    /// Rectangles of the SV square and the hue strip, recorded while drawing.
    picker_sv: Option<(f64, f64, f64, f64)>,
    picker_hue: Option<(f64, f64, f64, f64)>,
    page: Page,
    /// Category currently open. `None` shows the category list (level 1).
    open_category: Option<Category>,
    hits: Vec<Hit>,
    dragging: Option<Action>,
    status: String,
    /// Geometry of every slider track drawn this frame, keyed by action, so a
    /// drag maps to the correct slider even though draw() visits them all.
    tracks: std::collections::HashMap<String, (f64, f64)>,
    /// Track geometry captured when the drag started. `tracks` is rebuilt on
    /// every frame, so relying on it mid-drag made the slider freeze.
    drag_track: Option<(f64, f64)>,
    /// Last time a preview `theme.changed` was published, to throttle it.
    last_preview_at: Option<std::time::Instant>,
    /// Which text field has focus, if any. `None` = no field is capturing
    /// keystrokes, so Escape still closes the panel.
    focused_field: Option<TextField>,
    /// Buffer of the icon-override title field.
    override_title: String,
    /// Buffer of the icon-override icon-name field.
    override_icon: String,
    /// Monitors read from the compositor, and which one the page edits.
    monitors: Vec<super::display::Monitor>,
    selected_monitor: usize,
    /// Name of the edited output, retained across hotplug list reordering.
    selected_monitor_name: Option<String>,
    /// Hover wash 0..1 for the element under the pointer. Driven by the shared
    /// animation engine in `maple_core::anim`, so the panel and the bar move
    /// with the same timing and the same easing.
    hover: maple_core::anim::Anim,
    /// Page transition 0..1: 0 = the new page just started sliding in,
    /// 1 = settled. Reset on every page/category change.
    page_anim: maple_core::anim::Anim,
    /// Press pulse 1..0: a quick flash on the element that was clicked.
    press: maple_core::anim::Anim,
    /// Frame-rate independent clock for the animations above.
    clock: maple_core::anim::Clock,
    /// Action that was pressed, so the pulse is painted on the right control.
    pressed: Option<Action>,
    /// Rect of the panel card as drawn last frame: a press outside it closes
    /// the panel.
    panel_rect: Option<(f64, f64, f64, f64)>,
    /// When the pointer first went outside the card. A press outside only
    /// closes the panel once the pointer has been resting there for a moment,
    /// so a stray press during a fast move does not kill the panel.
    outside_since: Option<std::time::Instant>,
    /// Last pointer position seen, so an external `settings.toggle` can be
    /// ignored while the user is working inside the card.
    last_pointer: (f64, f64),
    /// Last probe generation painted, so a background refresh that landed
    /// triggers one repaint (the cached pages would otherwise stay blank until
    /// the next pointer move).
    probe_gen: u64,
    /// Last update-job generation painted, so the progress bar animates while
    /// a job runs (the job lives on a worker thread and publishes here).
    job_gen: u64,
    /// Last sysprobe generation painted (update counts, stale Qt packages).
    sysprobe_gen: u64,
    /// True once the shell-updates page has launched its automatic check.
    shell_checked: bool,
    /// Network the user picked that needs a password before connecting.
    wifi_pending: Option<String>,
    /// Password typed for `wifi_pending`.
    wifi_password: String,
    /// True while `nmcli` is activating a connection.
    wifi_connecting: bool,
    /// Result of the last connection attempt, shown under the list.
    wifi_message: Option<String>,
    /// Last Wi-Fi worker generation painted.
    wifi_gen_seen: u64,
    /// Saved network whose settings wheel is open, and its edited copy.
    wifi_profile: Option<super::wifi_profile::Profile>,
    /// Packages the automatic Qt repair already rebuilt in this session.
    ///
    /// A plain "already ran" flag was wrong: updating the system bumps
    /// `qt6-base`, which makes a NEW package stale (quickshell-git after the
    /// 6.12.1 bump). With a flag the repair never ran again until the panel
    /// was restarted. Tracking the names lets a new offender trigger a new
    /// repair while the ones already fixed are not rebuilt in a loop.
    qt_repaired: Vec<String>,
    /// Result of the last "check for shell updates" run.
    shell_update_status: Option<String>,
    /// Plan from the last check, so the panel can show what changed.
    shell_plan: Option<maple_updater::git::GitPlan>,
    /// Current system timezone (`America/Guayaquil`).
    timezone: String,
    /// Every timezone the system knows, read once from `timedatectl`.
    timezones: Vec<String>,
    /// Filter typed into the timezone search box.
    tz_filter: String,
    /// Keyboard layouts configured in Hyprland, in order (first = default).
    kb_layouts: Vec<String>,
    /// Layout code typed in the "add layout" field.
    kb_input: String,
    /// Result of the last system action, shown under the controls.
    system_status: Option<String>,
}

impl Settings {
    pub fn new() -> Self {
        let config = maple_config::Config::load().unwrap_or_default();
        let theme = Rc::new(config.theme());
        Settings {
            config,
            theme,
            hovered: None,
            hotspot_active: false,
            anim_preview: 0.0,
            scroll: 0.0,
            max_scroll: 0.0,
            content_used: 0.0,
            picker_key: None,
            picker_h: 0.0,
            picker_s: 0.0,
            picker_v: 1.0,
            picker_sv: None,
            picker_hue: None,
            page: Page::Personalization,
            open_category: None,
            hits: Vec::new(),
            dragging: None,
            status: String::new(),
            tracks: std::collections::HashMap::new(),
            drag_track: None,
            last_preview_at: None,
            focused_field: None,
            override_title: String::new(),
            override_icon: String::new(),
            monitors: Vec::new(),
            selected_monitor: 0,
            selected_monitor_name: None,
            hover: maple_core::anim::Anim::new(0.0),
            page_anim: maple_core::anim::Anim::new(1.0),
            press: maple_core::anim::Anim::new(0.0),
            clock: maple_core::anim::Clock::new(),
            pressed: None,
            panel_rect: None,
            outside_since: None,
            last_pointer: (0.0, 0.0),
            probe_gen: 0,
            job_gen: 0,
            sysprobe_gen: 0,
            shell_checked: false,
            wifi_pending: None,
            wifi_password: String::new(),
            wifi_connecting: false,
            wifi_message: None,
            wifi_gen_seen: 0,
            wifi_profile: None,
            qt_repaired: Vec::new(),
            shell_update_status: None,
            shell_plan: None,
            timezone: String::new(),
            timezones: Vec::new(),
            tz_filter: String::new(),
            kb_layouts: Vec::new(),
            kb_input: String::new(),
            system_status: None,
        }
    }

    fn reload(&mut self) {
        if let Ok(cfg) = maple_config::Config::load() {
            self.config = cfg;
            self.theme = Rc::new(self.config.theme());
        }
    }

    /// Persist and broadcast so every module repaints immediately.
    /// Rebuild the local theme only. Cheap enough for every drag frame.
    ///
    /// This used to be the ONLY thing a drag did, which is why nothing changed
    /// in real time: the bar, sidebar and dock keep their own copy of the theme
    /// and only refresh on `theme.changed`. A drag now also broadcasts a
    /// throttled preview so the rest of the shell follows the pointer.
    fn apply_preview(&mut self) {
        self.theme = Rc::new(self.config.theme());
        self.broadcast_preview();
    }

    /// Publish `theme.changed` while dragging, at most every ~60 ms.
    ///
    /// Every module rebuilds its whole theme on that message, so firing it on
    /// every pointer move (up to 1000 Hz) would saturate the bus and make the
    /// drag feel worse, not better. 60 ms is under the ~100 ms threshold where
    /// a change stops reading as "live" and still leaves the bus idle most of
    /// the time.
    fn broadcast_preview(&mut self) {
        const PREVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_millis(60);
        let now = std::time::Instant::now();
        if let Some(last) = self.last_preview_at {
            if now.duration_since(last) < PREVIEW_INTERVAL {
                return;
            }
        }
        self.last_preview_at = Some(now);
        // Ship the whole personalization section: modules rebuild their theme
        // from it instead of reading the (still stale) config file.
        let personalization = serde_json::to_value(&self.config.personalization).ok();
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(
                "theme.changed",
                serde_json::json!({
                    "source": "settings",
                    "preview": true,
                    "personalization": personalization,
                }),
            ));
        }
    }

    fn apply_live(&mut self) {
        self.theme = Rc::new(self.config.theme());
        let path = maple_config::default_config_path();
        let _ = self.config.save_to(&path);
        if let Ok(mut client) = maple_ipc::Client::connect_default() {
            let _ = client.publish(&maple_ipc::Message::new(
                "theme.changed",
                serde_json::json!({ "source": "settings" }),
            ));
        }
    }


    /// Resolve a design pixel against the frozen geometry. Using the live
    /// `self.s()` here made the panel shift while a scale slider was being
    /// dragged, which desynced the track from the cursor.
    /// Font size for the panel, with a legibility floor. `fonts.scale` can be
    /// as low as 0.6 (caelestia default), which makes `smallest` ~6px and
    /// unreadable; clamp so every label in settings stays legible.
    fn fs(&self, v: f32) -> f64 {
        // Live: the panel must reflect a font-size change immediately.
        let scale = (self.theme.fonts.scale as f64).clamp(0.85, 1.6);
        (v as f64 * scale).max(11.0)
    }

    /// Resolve a design pixel against the frozen UI scale.
    ///
    /// Only `ui_scale` participates: `fonts.scale` (0.6 in configs imported
    /// from caelestia) must affect *text sizes* only. Multiplying layout
    /// geometry by it shrank the whole panel to 60%, cramping the controls and
    /// desyncing the slider tracks from the cursor.
    fn s(&self, v: f64) -> f64 {
        // Live: reflect scale changes as the user drags.
        v * self.theme.ui_scale as f64
    }

    fn hit(&self, x: f64, y: f64) -> Option<Action> {
        self.hits
            .iter()
            .rev()
            .find(|h| x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h)
            .map(|h| h.action.clone())
    }

    fn apply_slider(&mut self, action: &Action, x: f64) {
        let key = format!("{action:?}");
        let geometry = self
            .drag_track
            .or_else(|| self.tracks.get(&key).copied());
        let Some((track_x, track_w)) = geometry else { return };
        let t = ((x - track_x) / track_w).clamp(0.0, 1.0) as f32;
        match action {
            Action::SliderBackground => {
                self.config.personalization.transparency.background_transparency = t
            }
            Action::SliderContent => {
                self.config.personalization.transparency.content_transparency = t
            }
            Action::SliderRounding => self.config.personalization.rounding.scale = 0.5 + t * 1.5,
            Action::SliderSizes => self.config.personalization.sizes.scale = 0.5 + t * 1.5,
            Action::SliderFonts => self.config.personalization.fonts.scale = 0.5 + t * 1.5,
            Action::SliderAnimation => self.config.personalization.animation.speed = t * 2.0,
            Action::SliderAnimShort => {
                self.config.personalization.animation.short_ms = (t * 400.0) as u32;
            }
            Action::SliderAnimMedium => {
                self.config.personalization.animation.medium_ms = (t * 800.0) as u32;
            }
            Action::SliderAnimLong => {
                self.config.personalization.animation.long_ms = (t * 1500.0) as u32;
            }
            Action::SliderComponentScale(name) => {
                let entry = self
                    .config
                    .personalization
                    .components
                    .entry(name.clone())
                    .or_default();
                entry.scale = Some(0.5 + t * 1.5);
            }
            Action::SliderNotifTimeout => {
                self.config.modules.notifications.timeout_ms = (t * 30000.0) as u32;
            }
            Action::SliderNotifMinTimeout => {
                self.config.modules.notifications.min_timeout_ms = (t * 60000.0) as u32;
            }
            Action::SliderNotifDiscordTimeout => {
                self.config.modules.notifications.discord_min_timeout_ms = (t * 60000.0) as u32;
            }
            Action::SliderNotifMaxVisible => {
                self.config.modules.notifications.max_visible = ((t * 10.0).round() as u8).max(1);
            }
            Action::SliderComponentTransparency(name) => {
                let entry = self
                    .config
                    .personalization
                    .components
                    .entry(name.clone())
                    .or_default();
                entry.transparency = Some(t);
            }
            _ => return,
        }
        // Preview only: persisted when the drag ends.
        self.apply_preview();
    }

    /// Write the picker's current HSV as the token's hex colour, live.
    fn commit_picker_color(&mut self) {
        let Some(key) = self.picker_key.clone() else { return };
        let hex = hsv_to_hex(self.picker_h, self.picker_s, self.picker_v);
        if let Some(name) = key.strip_prefix("component:") {
            let entry = self
                .config
                .personalization
                .components
                .entry(name.to_string())
                .or_default();
            entry.accent = Some(hex);
        } else {
            self.config.personalization.colors.insert(key, hex);
        }
        self.apply_live();
    }

    /// Advance every animation by `dt` seconds. Returns true when something
    /// moved, so the caller knows it must repaint.
    ///
    /// Same exponential follower the bar uses: frame-rate independent, fast at
    /// the start and asymptotic at the end, so the motion reads the same at 60
    /// Advance every animation by `dt` seconds. Returns true when something
    /// moved, so the caller knows it must repaint.
    ///
    /// The motion itself lives in `maple_core::anim`: one engine for the whole
    /// shell, so the panel, the bar and the sidebar cannot drift apart.
    fn animate(&mut self, dt: f32) -> bool {
        let mut dirty = false;
        dirty |= self.hover.advance(dt);
        dirty |= self.page_anim.advance(dt);
        dirty |= self.press.advance(dt);
        dirty
    }

    /// Material 3 state layer: the tinted wash painted under a hovered or
    /// pressed control. The bar uses the same recipe (8 % of `primary`), so the
    /// whole shell reacts with one visual language instead of the near-white
    /// `layer1_hover` that read as a grey blob on the translucent panel.
    fn state_layer(&self, theme: &Theme, amount: f64) -> maple_theme::Rgba {
        theme.colors.primary.with_alpha((0.14 * amount.clamp(0.0, 1.0)) as f32)
    }

    /// Surface colour for a nested card, following the panel's transparency.
    ///
    /// The panel itself is translucent now, so painting opaque `layer1_base`
    /// cards on top of it made them read as solid blocks pasted on glass. Every
    /// nested surface derives its alpha from the same effective transparency so
    /// the whole panel is consistently translucent.
    fn card_bg(&self, theme: &Theme, layer: u8) -> maple_theme::Rgba {
        let t = theme.transparency_for("settings").clamp(0.0, 1.0);
        // Nested surfaces are a bit more opaque than the panel so they still
        // read as raised cards over it.
        let alpha = (1.0 - t * 0.85).clamp(0.0, 1.0);
        let base = match layer {
            0 => theme.colors.layer0_base,
            1 => theme.colors.layer1_base,
            2 => theme.colors.layer2_base,
            _ => theme.colors.layer3_base,
        };
        base.with_alpha(alpha)
    }

    /// Surface colour for the panel itself, following the effective
    /// transparency of the `settings` component.
    fn panel_bg(&self, theme: &Theme) -> maple_theme::Rgba {
        theme.surface_for("settings", 1)
    }

    /// Animated hover amount 0..1 for one control.
    ///
    /// Returns the eased hover value when the control is the one under the
    /// pointer, and 0 otherwise. Painting the highlight with this instead of a
    /// boolean is what makes the hover fade in and out like the bar's state
    /// layer instead of snapping on and off.
    fn hover_for(&self, action: &Action) -> f64 {
        if self.hovered.as_ref() == Some(action) {
            self.hover.value_f64()
        } else {
            0.0
        }
    }

    /// Press pulse 0..1 for one control: 1 right after the click, decaying to 0.
    fn press_for(&self, action: &Action) -> f64 {
        if self.pressed.as_ref() == Some(action) {
            self.press.value_f64()
        } else {
            0.0
        }
    }

    /// Ask GitHub what changed since the installed commit.
    ///
    /// Runs on a worker thread: `git fetch` is network-bound and the panel
    /// must never block. The result lands in the shared progress state, which
    /// the panel polls every frame.
    fn start_shell_check(&mut self) {
        let repo = maple_updater::git::repo_dir(self.config.updates.repo_path.as_deref());
        let Some(repo) = repo else {
            self.shell_update_status = Some("No se encontró un checkout de git.".into());
            return;
        };
        if !maple_updater::progress::try_start_check(maple_updater::progress::Job::Shell) {
            return;
        }
        std::thread::Builder::new()
            .name("maple-check-updates".into())
            .spawn(move || match maple_updater::git::plan(&repo) {
                Ok(plan) => {
                    let msg = plan.summary();
                    maple_updater::progress::set_plan(plan);
                    maple_updater::progress::finish_check(&msg, false);
                }
                Err(e) => {
                    maple_updater::progress::finish_check(
                        &format!("No se pudo comprobar: {e}"),
                        true,
                    );
                }
            })
            .ok();
    }

    /// Pull, rebuild and install the shell.
    fn start_shell_update(&mut self) {
        let repo = maple_updater::git::repo_dir(self.config.updates.repo_path.as_deref());
        let Some(repo) = repo else { return };
        if !maple_updater::progress::try_start(maple_updater::progress::Job::Shell) {
            return;
        }
        std::thread::Builder::new()
            .name("maple-update-shell".into())
            .spawn(move || {
                let mut progress = |phase: maple_updater::git::Phase, fraction: f32, detail: &str| {
                    maple_updater::progress::set_stage(
                        phase.stage(),
                        phase.label(),
                        fraction,
                        detail,
                    );
                };
                match maple_updater::git::apply(&repo, &mut progress) {
                    Ok(report) => {
                        let msg = if !report.pulled {
                            "Ya estaba al día".to_string()
                        } else if report.crates.is_empty() {
                            "Actualizado".to_string()
                        } else {
                            format!("Actualizado: {}", report.crates.join(", "))
                        };
                        maple_updater::progress::finish(&msg, false);
                    }
                    Err(e) => {
                        maple_updater::progress::finish(
                            &format!("Falló la actualización: {e}"),
                            true,
                        );
                    }
                }
            })
            .ok();
    }

    /// Update pacman + AUR + Flatpak in one go, sequentially.
    fn start_system_update(&mut self) {
        if !maple_updater::progress::try_start(maple_updater::progress::Job::System) {
            return;
        }
        std::thread::Builder::new()
            .name("maple-update-system".into())
            .spawn(move || {
                let mut progress =
                    |stage: maple_updater::progress::Stage, label: &str, fraction: f32, detail: &str| {
                        maple_updater::progress::set_stage(stage, label, fraction, detail);
                    };
                let report = maple_updater::system::apply(&mut progress);
                match report.error {
                    None => maple_updater::progress::finish("Sistema actualizado", false),
                    Some(e) => {
                        maple_updater::progress::finish(&format!("Terminó con errores: {e}"), true)
                    }
                }
                // The pending counts are stale now.
                super::sysprobe::invalidate();
            })
            .ok();
    }

    /// Connect to a Wi-Fi network, optionally with a password.
    ///
    /// `nmcli dev wifi connect` blocks for several seconds while it associates
    /// and runs DHCP, so it goes on a worker thread: the panel must stay
    /// responsive and the click has to give feedback immediately. The result
    /// is published through the shared progress state, which the panel polls.
    ///
    /// The password is passed with `password` on the command line. It is not
    /// echoed anywhere and the process is short-lived; the alternative
    /// (`--ask`) needs a tty the panel does not have.
    fn start_wifi_connect(&mut self, ssid: String, password: Option<String>) {
        if wifi_busy().swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.wifi_connecting = true;
        self.wifi_message = Some(format!("Conectando a {ssid}…"));
        let label = ssid.clone();
        std::thread::Builder::new()
            .name("maple-wifi-connect".into())
            .spawn(move || {
                let mut cmd = std::process::Command::new("nmcli");
                cmd.args(["dev", "wifi", "connect", &ssid]);
                if let Some(pw) = password {
                    cmd.args(["password", &pw]);
                }
                let out = cmd.output();
                let ok = out.as_ref().map(|o| o.status.success()).unwrap_or(false);
                let detail = out
                    .as_ref()
                    .map(|o| {
                        let text = format!(
                            "{}{}",
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        );
                        text.lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("")
                            .trim()
                            .to_string()
                    })
                    .unwrap_or_default();
                let msg = if ok {
                    format!("Conectado a {label}")
                } else if detail.is_empty() {
                    format!("No se pudo conectar a {label}")
                } else {
                    format!("No se pudo conectar a {label}: {detail}")
                };
                // The snapshot is stale now: the next frame re-reads it.
                super::netstate::invalidate_wifi();
                wifi_result().lock().map(|mut g| *g = Some(msg)).ok();
                wifi_busy().store(false, std::sync::atomic::Ordering::Relaxed);
                wifi_gen().fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            })
            .ok();
    }

    /// Rebuild AUR packages compiled against an older Qt.
    ///
    /// Automatic: the panel calls this on its own when the detection finds
    /// something. There is no button for it, because it is not a choice the
    /// user should have to make — a package linked against a Qt that is no
    /// longer installed is simply broken.
    fn start_qt_repair(&mut self) {
        if !maple_updater::progress::try_start(maple_updater::progress::Job::QtRepair) {
            return;
        }
        std::thread::Builder::new()
            .name("maple-repair-qt".into())
            .spawn(move || {
                let mut progress = |stage: maple_updater::progress::Stage,
                                    label: &str,
                                    fraction: f32,
                                    detail: &str| {
                    maple_updater::progress::set_stage(stage, label, fraction, detail);
                };
                let rebuilt = maple_updater::qtfix::repair_with_stage(&mut progress);
                if rebuilt.is_empty() {
                    maple_updater::progress::finish("No había nada que reparar", false);
                } else {
                    maple_updater::progress::finish(
                        &format!("Recompilados: {}", rebuilt.join(", ")),
                        false,
                    );
                }
                super::sysprobe::invalidate();
            })
            .ok();
    }

    /// Start the page transition: the new content slides in from the right.
    fn start_page_anim(&mut self) {
        // Short slide-in. `medium_ms` is 300 ms by default, which made a tab
        // switch feel sluggish: the content was still sliding in while the
        // user was already looking at it. 120 ms is enough to read as a
        // transition without delaying the page.
        let ms = self.theme.animation.short_ms.max(80);
        self.page_anim.snap(0.0);
        self.page_anim.to(1.0, ms);
    }

    /// Replace the monitor list and preserve the edited output by name.
    /// Returns true when the visible state changed, so callers can repaint
    /// without waking up for duplicate periodic snapshots.
    fn refresh_monitors_from(&mut self, fresh: Vec<super::display::Monitor>) -> bool {
        if fresh == self.monitors {
            return false;
        }
        let selected_name = self
            .monitors
            .get(self.selected_monitor)
            .map(|m| m.name.clone())
            .or_else(|| self.selected_monitor_name.clone());
        let previous = std::mem::replace(&mut self.monitors, fresh);
        self.selected_monitor = super::display::reconcile_monitor_selection(
            &previous,
            self.selected_monitor,
            &self.monitors,
        );
        // If the previous index was already stale, reconcile by the retained
        // name as well; this covers a panel opened before the first snapshot.
        if let Some(name) = selected_name {
            if let Some(index) = self.monitors.iter().position(|m| m.name == name) {
                self.selected_monitor = index;
            }
        }
        self.selected_monitor_name = self
            .monitors
            .get(self.selected_monitor)
            .map(|m| m.name.clone());
        true
    }

    /// Read the current outputs once, for startup and explicit user actions.
    fn refresh_monitors(&mut self) {
        self.refresh_monitors_from(super::display::read_monitors());
    }

    /// Apply one monitor's settings live and persist them.
    ///
    /// Both steps are best-effort: a failure to write the Lua file must not
    /// stop the live change from taking effect, and vice versa. The status line
    /// reports whichever failed so the user is not left guessing.
    fn commit_monitor(&mut self, m: super::display::Monitor) {
        let applied = super::display::apply_monitor(&m);
        let saved = super::display::save_monitor(&m);
        self.status = match (applied, saved) {
            (Ok(()), Ok(())) => format!("{} actualizado", m.name),
            (Err(e), _) => format!("No se pudo aplicar: {e}"),
            (_, Err(e)) => format!("Aplicado, pero no se guardó: {e}"),
        };
        // Re-read so the panel shows what the compositor actually accepted
        // (a mode the output rejects leaves the old one in place).
        self.refresh_monitors();
    }

    /// Apply a presentation mode to all outputs and persist every block.
    /// Duplicate and Single must configure the selected source before the
    /// other outputs: applying a mirror first leaves mirrorOf empty, and
    /// disabling its source first can break the output being selected.
    fn commit_presentation_mode(&mut self, mode: super::display::PresentationMode) {
        let layout = match super::display::presentation_layout(
            &self.monitors,
            self.selected_monitor,
            mode,
        ) {
            Ok(layout) => layout,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let ordered: Vec<super::display::Monitor> = if matches!(
            mode,
            super::display::PresentationMode::Duplicate
                | super::display::PresentationMode::Single
        ) {
            let mut ordered = Vec::with_capacity(layout.len());
            if let Some(source) = layout.get(self.selected_monitor).cloned() {
                ordered.push(source);
            }
            ordered.extend(
                layout
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != self.selected_monitor)
                    .map(|(_, monitor)| monitor.clone()),
            );
            ordered
        } else {
            layout.clone()
        };

        let mut failures = Vec::new();
        for monitor in &ordered {
            if let Err(error) = super::display::apply_monitor(monitor) {
                failures.push(format!("{}: {error}", monitor.name));
            }
            if let Err(error) = super::display::save_monitor(monitor) {
                failures.push(format!("{}: {error}", monitor.name));
            }
        }
        self.status = if failures.is_empty() {
            format!("Modo {} aplicado", mode.label().to_lowercase())
        } else {
            format!("No se pudo aplicar por completo: {}", failures.join(" · "))
        };
        self.refresh_monitors();
    }

    fn cycle_color(&mut self, key: &str) {
        const PRESETS: [&str; 8] = [
            "#B1C5FF", "#E0BBDD", "#B5CCBA", "#FFB4AB", "#FFD8E4", "#C0C6DC", "#8D6D8C", "#6076AC",
        ];
        let current = self
            .config
            .personalization
            .colors
            .get(key)
            .cloned()
            .unwrap_or_default();
        let idx = PRESETS
            .iter()
            .position(|p| p.eq_ignore_ascii_case(&current))
            .map(|i| (i + 1) % PRESETS.len())
            .unwrap_or(0);
        self.config
            .personalization
            .colors
            .insert(key.to_string(), PRESETS[idx].to_string());
        self.apply_live();
    }
}


/// Convert HSV (h 0..360, s/v 0..1) to an `#RRGGBB` string.
fn hsv_to_hex(h: f32, s: f32, v: f32) -> String {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    format!(
        "#{:02X}{:02X}{:02X}",
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8
    )
}

/// Parse `#RRGGBB` into HSV.
fn hex_to_hsv(hex: &str) -> Option<(f32, f32, f32)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).ok()? as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let hue = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let sat = if max == 0.0 { 0.0 } else { d / max };
    Some((hue.rem_euclid(360.0), sat, max))
}

impl Module for Settings {
    fn init(&mut self, theme: &Theme, _size: SurfaceSize) {
        self.theme = Rc::new(theme.clone());
        self.reload();
        // Publish our pid. The single-instance guarantee lives in the lock
        // taken by `maple-shell settings` (main.rs), which closes any previous
        // instance before this one starts; writing the pid here is only for
        // `toggle-settings` to find us.
        let path = pidfile_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, std::process::id().to_string());
        // Initial state only. Hotplug updates arrive on hyprland.monitors;
        // draw_display must not fork hyprctl on every animation frame.
        self.refresh_monitors();
    }

    fn draw(&mut self, cr: &Context, _theme: &Theme, size: SurfaceSize) {
        // Paint with our own theme: `apply_preview` updates it on every drag
        // frame, while the runtime's copy only changes on theme.changed.
        // Cheap: `Rc` clone, not a deep copy of the theme's HashMap.
        let theme = &self.theme.clone();
        self.hits.clear();
        self.tracks.clear();
        let w = size.width as f64;
        let h = size.height as f64;

        // NO scrim: the desktop stays visible around the panel.

        // Panel.
        // Width is fixed; height adapts to the content of the current level so
        // the card never leaves a large empty area at the bottom.
        let rows = match self.open_category {
            None => Category::ALL.len(),
            Some(c) => c.pages().len() + 1,
        };
        let row_h = match self.open_category {
            None => self.s(66.0),
            Some(_) => self.s(48.0),
        };
        let header_h = self.s(64.0);
        let footer_h = self.s(64.0);
        let gaps = rows as f64 * self.s(8.0);
        let wanted_h = header_h + footer_h + rows as f64 * row_h + gaps + self.s(24.0);
        // Vertical proportion: the card takes most of the screen height so the
        // list is not squashed into a wide strip.
        let panel_w = self.s(1040.0).min(w - self.s(160.0));
        let panel_h = (h * 0.88).max(wanted_h).min(h - self.s(40.0));
        let px = (w - panel_w) / 2.0;
        let py = (h - panel_h) / 2.0;
        // Remember the card's rect: a press outside it closes the panel, which
        // is now the only way to dismiss it besides Escape.
        self.panel_rect = Some((px, py, panel_w, panel_h));
        let radius = theme.rounding.large as f64;

        // ---- Panel surface ----
        //
        // The panel used to be painted with `layer1_base`, a token that is
        // ALWAYS opaque: the transparency slider had no effect on it at all,
        // which is why the menu looked like a solid slab while every other
        // surface of the shell followed the setting. It now resolves the
        // effective transparency for the `settings` component (global value, or
        // the per-component override when the global switch is off) and applies
        // it to the base colour, exactly like the sidebar does.
        let panel_bg = self.panel_bg(theme);

        // Shadow and border come from the shared helpers in `maple_core::render`
        // so every surface of the shell casts the same shadow and has the same
        // edge. They used to be inline here, which is why the panel was the
        // only thing in the shell with a shadow at all.
        maple_core::render::paint_shadow(cr, theme, px, py, panel_w, panel_h, radius, self.s(18.0));
        fill_rounded(cr, px, py, panel_w, panel_h, radius, panel_bg);
        maple_core::render::paint_card_border(cr, theme, px, py, panel_w, panel_h, radius);

        // Header.
        draw_text(
            cr,
            "Configuración del sistema",
            &theme.fonts.family.title,
            self.fs(theme.fonts.size.huge),
            pango::Weight::Bold,
            theme.colors.on_layer1,
            1.0,
            px + self.s(24.0),
            py + self.s(18.0),
            Some(panel_w - self.s(48.0)),
            true,
        );
        // No close button: the panel closes when the user clicks outside it
        // (see the `PointerPress` handler) or presses Escape. A dedicated X in
        // the corner was redundant chrome on a floating card.

        // Header divider: separates the title bar from the content without a
        // hard line.
        fill_rounded(
            cr,
            px + self.s(16.0),
            py + self.s(56.0),
            panel_w - self.s(32.0),
            1.0,
            0.5,
            theme.colors.outline_variant.with_alpha(0.25),
        );

        // Two-level navigation, like Android Settings:
        //   level 1 -> the category list (big rows, one per group)
        //   level 2 -> the pages of the open category, on the right
        let nav_w = self.s(300.0);
        let nav_x = px + self.s(12.0);
        let mut nav_y = py + self.s(64.0);

        match self.open_category {
            None => {
                // Level 1: category cards, stretched to fill the rail so the
                // panel has no dead space at the bottom.
                let avail = panel_h - self.s(64.0) - self.s(20.0);
                let row_h = ((avail - self.s(8.0) * (Category::ALL.len() as f64 - 1.0))
                    / Category::ALL.len() as f64)
                    .clamp(self.s(56.0), self.s(96.0));
                for category in Category::ALL {
                    // end4-pC's NavigationRailButton: the tinted pill sits ONLY
                    // behind the icon. The icon keeps its colour (on_layer1)
                    // unless selected, when it becomes on_secondary_container
                    // and filled. The label never gets a background.
                    let action = Action::SelectCategory(category);
                    let hover = self.hover_for(&action);
                    let press = self.press_for(&action);
                    let active = self.open_category == Some(category);

                    // Hover feedback covers the WHOLE row, not just the icon
                    // pill: the pointer is over the label, so the label has to
                    // react. The pill alone read as "only the icon lights up".
                    if hover > 0.002 {
                        fill_rounded(
                            cr,
                            nav_x,
                            nav_y,
                            nav_w,
                            row_h,
                            theme.rounding.normal as f64,
                            self.state_layer(theme, hover),
                        );
                    }
                    if press > 0.002 {
                        fill_rounded(
                            cr,
                            nav_x,
                            nav_y,
                            nav_w,
                            row_h,
                            theme.rounding.normal as f64,
                            theme.colors.primary.with_alpha((0.18 * press) as f32),
                        );
                    }

                    // The open category keeps its filled pill behind the icon.
                    let pill = self.s(34.0);
                    let px_icon = nav_x + self.s(8.0);
                    let py_icon = nav_y + (row_h - pill) / 2.0;
                    if active {
                        fill_rounded(
                            cr,
                            px_icon,
                            py_icon,
                            pill,
                            pill,
                            pill / 2.0,
                            theme.colors.secondary_container,
                        );
                    }

                    // Icon: colour by state, never darkened.
                    let icon_color = if active {
                        theme.colors.on_secondary_container
                    } else {
                        theme.colors.on_layer1
                    };
                    draw_icon(
                        cr,
                        theme,
                        category.icon(),
                        self.s(19.0),
                        icon_color,
                        if active { 1.0 } else { 0.92 + 0.08 * hover },
                        px_icon + pill / 2.0,
                        py_icon + pill / 2.0,
                    );

                    // Label + subtitle, no background.
                    let text_x = px_icon + pill + self.s(12.0);
                    draw_text(
                        cr,
                        category.label(),
                        &theme.fonts.family.main,
                        self.fs(theme.fonts.size.normal),
                        if active { pango::Weight::Semibold } else { pango::Weight::Normal },
                        // The open category also tints its label: the pill
                        // alone was easy to miss when the rail is long.
                        if active { theme.colors.primary } else { theme.colors.on_layer1 },
                        1.0,
                        text_x,
                        nav_y + self.s(10.0),
                        Some(nav_w - (text_x - nav_x) - self.s(8.0)),
                        true,
                    );
                    draw_text(
                        cr,
                        category.description(),
                        &theme.fonts.family.main,
                        self.fs(theme.fonts.size.smallest),
                        pango::Weight::Normal,
                        theme.colors.on_layer1,
                        0.55,
                        text_x,
                        nav_y + self.s(28.0),
                        Some(nav_w - (text_x - nav_x) - self.s(8.0)),
                        true,
                    );

                    self.hits.push(Hit {
                        x: nav_x,
                        y: nav_y,
                        w: nav_w,
                        h: row_h,
                        action: Action::SelectCategory(category),
                    });
                    nav_y += row_h + self.s(4.0);
                }
            }
            Some(category) => {
                // Level 2: back button + the category's pages as big rows.
                let back_h = self.s(36.0);
                fill_rounded(
                    cr,
                    nav_x,
                    nav_y,
                    nav_w,
                    back_h,
                    theme.rounding.small as f64,
                    self.card_bg(theme, 1),
                );
                draw_icon(cr, theme, "arrow_back", self.s(17.0), theme.colors.primary, 1.0, nav_x + self.s(18.0), nav_y + back_h / 2.0);
                draw_text(
                    cr,
                    "Todas las categorías",
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.small),
                    pango::Weight::Medium,
                    theme.colors.primary,
                    1.0,
                    nav_x + self.s(34.0),
                    nav_y + self.s(9.0),
                    Some(nav_w - self.s(46.0)),
                    true,
                );
                self.hits.push(Hit {
                    x: nav_x,
                    y: nav_y,
                    w: nav_w,
                    h: back_h,
                    action: Action::BackToCategories,
                });
                nav_y += back_h + self.s(12.0);

                // Category title.
                draw_text(
                    cr,
                    &category.label().to_uppercase(),
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.smallest),
                    pango::Weight::Bold,
                    theme.colors.on_layer1,
                    0.5,
                    nav_x + self.s(6.0),
                    nav_y,
                    Some(nav_w - self.s(12.0)),
                    true,
                );
                nav_y += self.s(18.0);

                // Subcategories: the category's pages grouped into sections,
                // like Android Settings. Inside "Conexiones" you find "WiFi",
                // "Bluetooth" and "Red" as separate entries instead of one page
                // with everything stacked.
                let sections = category.sections();
                let total_rows: usize = sections.iter().map(|(_, pages)| pages.len()).sum();
                let section_count = sections.len();
                let avail = panel_h - self.s(64.0) - back_h - self.s(30.0);
                // Each section heading takes a fixed slice; the rest is shared
                // between the page rows.
                let heading_h = self.s(22.0);
                let rows_avail = (avail - heading_h * section_count as f64).max(self.s(40.0));
                let row_h = ((rows_avail - self.s(4.0) * (total_rows as f64 - 1.0))
                    / total_rows.max(1) as f64)
                    .clamp(self.s(40.0), self.s(64.0));

                for (section_title, pages) in sections {
                    // Section heading: small, uppercase, muted — the same
                    // treatment Android gives a settings group.
                    draw_text(
                        cr,
                        &section_title.to_uppercase(),
                        &theme.fonts.family.main,
                        self.fs(theme.fonts.size.smallest),
                        pango::Weight::Bold,
                        theme.colors.on_layer1,
                        0.45,
                        nav_x + self.s(6.0),
                        nav_y,
                        Some(nav_w - self.s(12.0)),
                        true,
                    );
                    nav_y += heading_h;

                    for page in pages {
                        let selected = page == self.page;
                        let action = Action::SelectPage(page);
                        let hover = self.hover_for(&action);
                        let press = self.press_for(&action);

                        // Hover feedback covers the WHOLE row, not just the
                        // icon pill. The pill alone read as "only the icon
                        // lights up" and made the row feel unresponsive: the
                        // pointer is over the label, so the label has to react.
                        if hover > 0.002 {
                            fill_rounded(
                                cr,
                                nav_x,
                                nav_y,
                                nav_w,
                                row_h,
                                theme.rounding.normal as f64,
                                self.state_layer(theme, hover),
                            );
                        }
                        if press > 0.002 {
                            fill_rounded(
                                cr,
                                nav_x,
                                nav_y,
                                nav_w,
                                row_h,
                                theme.rounding.normal as f64,
                                theme.colors.primary.with_alpha((0.18 * press) as f32),
                            );
                        }

                        let pill = self.s(32.0);
                        let px_icon = nav_x + self.s(8.0);
                        let py_icon = nav_y + (row_h - pill) / 2.0;
                        // The selected page keeps its filled pill; a hovered
                        // row already has the full-row wash above, so the pill
                        // only needs to appear when selected.
                        if selected {
                            fill_rounded(
                                cr,
                                px_icon,
                                py_icon,
                                pill,
                                pill,
                                pill / 2.0,
                                theme.colors.secondary_container,
                            );
                        }

                        let icon_color = if selected {
                            theme.colors.on_secondary_container
                        } else {
                            theme.colors.on_layer1
                        };
                        draw_icon(
                            cr,
                            theme,
                            page.icon(),
                            self.s(18.0),
                            icon_color,
                            if selected { 1.0 } else { 0.92 + 0.08 * hover },
                            px_icon + pill / 2.0,
                            py_icon + pill / 2.0,
                        );

                        let text_x = px_icon + pill + self.s(12.0);
                        draw_text(
                            cr,
                            page.label(),
                            &theme.fonts.family.main,
                            self.fs(theme.fonts.size.small),
                            if selected { pango::Weight::Semibold } else { pango::Weight::Normal },
                            theme.colors.on_layer1,
                            1.0,
                            text_x,
                            nav_y + self.s(7.0),
                            Some(nav_w - (text_x - nav_x) - self.s(8.0)),
                            true,
                        );
                        draw_text(
                            cr,
                            page.description(),
                            &theme.fonts.family.main,
                            self.fs(theme.fonts.size.smallest),
                            pango::Weight::Normal,
                            theme.colors.on_layer1,
                            0.5,
                            text_x,
                            nav_y + self.s(25.0),
                            Some(nav_w - (text_x - nav_x) - self.s(8.0)),
                            true,
                        );

                        self.hits.push(Hit {
                            x: nav_x,
                            y: nav_y,
                            w: nav_w,
                            h: row_h,
                            action: Action::SelectPage(page),
                        });
                        nav_y += row_h + self.s(4.0);
                    }
                    nav_y += self.s(6.0);
                }
            }
        }

        // Content area: clipped and scrolled so scaled content never bleeds
        // under the footer or outside the panel.
        let cx = px + nav_w + self.s(40.0);
        let cw = panel_w - nav_w - self.s(64.0);
        let content_top = py + self.s(72.0);
        let content_bottom = py + panel_h - self.s(64.0);
        let content_h = (content_bottom - content_top).max(0.0);

        cr.save().ok();
        cr.rectangle(cx - self.s(8.0), content_top, cw + self.s(16.0), content_h);
        cr.clip();

        // Page transition: the new content slides in from the right and fades
        // in, like Android's fragment transition. `page_anim` runs 0 -> 1 over
        // ~220 ms; the offset is applied to the whole content block so the
        // title, the controls and the scrollbar all move together.
        let page_eased = self.page_anim.value_f64();
        if page_eased < 0.999 {
            cr.translate((1.0 - page_eased) * self.s(28.0), 0.0);
        }

        // Page title + description (only when a category is open).
        if self.open_category.is_some() {
            cr.save().ok();
            cr.rectangle(cx - self.s(8.0), content_top, cw + self.s(16.0), content_h);
            cr.clip();
            draw_text(
                cr,
                self.page.label(),
                &theme.fonts.family.title,
                self.fs(theme.fonts.size.larger),
                pango::Weight::Semibold,
                theme.colors.on_layer1,
                0.35 + 0.65 * page_eased,
                cx,
                content_top - self.scroll,
                Some(cw),
                true,
            );
            draw_text(
                cr,
                self.page.description(),
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.6 * (0.35 + 0.65 * page_eased),
                cx,
                content_top - self.scroll + self.s(24.0),
                Some(cw),
                true,
            );
            cr.restore().ok();
        }

        // Clamp the scroll offset so the content cannot be scrolled past its end.
        self.scroll = self.scroll.min(self.max_scroll).max(0.0);
        let mut cy = content_top - self.scroll + self.s(56.0);

        if self.open_category.is_none() {
            // Level 1: a short welcome on the right instead of a settings page.
            cr.restore().ok();
            let wy = content_top + self.s(8.0);
            draw_text(
                cr,
                "Configuración del sistema",
                &theme.fonts.family.title,
                self.fs(theme.fonts.size.huge),
                pango::Weight::Bold,
                theme.colors.on_layer1,
                1.0,
                cx,
                wy,
                Some(cw),
                true,
            );
            draw_text(
                cr,
                "Elige una categoría de la izquierda para ver sus opciones.",
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.normal),
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.6,
                cx,
                wy + self.s(38.0),
                Some(cw),
                true,
            );
            // Quick shortcuts to the most used pages, stretched to fill.
            let mut qy = wy + self.s(64.0);
            let shortcuts = [Page::Personalization, Page::Accents, Page::Bar, Page::Panels];
            let avail = (py + panel_h - self.s(48.0)) - qy;
            let n = shortcuts.len() as f64;
            let row_h = ((avail - self.s(6.0) * (n - 1.0)) / n).clamp(self.s(52.0), self.s(88.0));
            for page in shortcuts {
                fill_rounded(cr, cx, qy, cw, row_h, theme.rounding.normal as f64, self.card_bg(theme, 1));
                draw_icon(cr, theme, page.icon(), self.s(20.0), theme.colors.primary, 1.0, cx + self.s(26.0), qy + row_h / 2.0);
                draw_text(
                    cr,
                    page.label(),
                    &theme.fonts.family.title,
                    self.fs(theme.fonts.size.normal),
                    pango::Weight::Medium,
                    theme.colors.on_layer1,
                    1.0,
                    cx + self.s(48.0),
                    qy + self.s(10.0),
                    Some(cw - self.s(60.0)),
                    true,
                );
                draw_text(
                    cr,
                    page.description(),
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.smallest),
                    pango::Weight::Normal,
                    theme.colors.on_layer1,
                    0.55,
                    cx + self.s(48.0),
                    qy + self.s(30.0),
                    Some(cw - self.s(60.0)),
                    true,
                );
                self.hits.push(Hit {
                    x: cx,
                    y: qy,
                    w: cw,
                    h: row_h,
                    action: Action::SelectPage(page),
                });
                qy += row_h + self.s(6.0);
            }
        } else {
            match self.page {
            Page::Personalization => cy = self.draw_personalization(cr, theme, cx, cy, cw),
            Page::Accents => cy = self.draw_accents(cr, theme, cx, cy, cw),
            Page::Animations => cy = self.draw_animations(cr, theme, cx, cy, cw),
            Page::Wallpaper => cy = self.draw_wallpaper(cr, theme, cx, cy, cw),
            Page::Bar => cy = self.draw_bar(cr, theme, cx, cy, cw),
            Page::Panels => cy = self.draw_panels(cr, theme, cx, cy, cw),
            Page::IconsAndText => cy = self.draw_icons_and_text(cr, theme, cx, cy, cw),
            Page::Launcher => cy = self.draw_launcher(cr, theme, cx, cy, cw),
            Page::Display => cy = self.draw_display(cr, theme, cx, cy, cw),
            Page::Notifications => cy = self.draw_notifications(cr, theme, cx, cy, cw),
            Page::Power => cy = self.draw_power(cr, theme, cx, cy, cw),
            Page::System => cy = self.draw_system(cr, theme, cx, cy, cw),
            Page::Wifi => cy = self.draw_wifi(cr, theme, cx, cy, cw),
            Page::Bluetooth => cy = self.draw_bluetooth(cr, theme, cx, cy, cw),
            Page::Network => cy = self.draw_network(cr, theme, cx, cy, cw),
            Page::Hyprland => cy = self.draw_hyprland(cr, theme, cx, cy, cw),
            Page::ShellUpdates => cy = self.draw_shell_updates(cr, theme, cx, cy, cw),
            Page::SystemUpdates => cy = self.draw_system_updates(cr, theme, cx, cy, cw),
            Page::About => cy = self.draw_about(cr, theme, cx, cy, cw),
            }
        }
        // Content height actually used, for scroll clamping.
        self.content_used = cy + self.scroll - content_top;
        self.max_scroll = (self.content_used - content_h).max(0.0);
        cr.restore().ok();

        // Scrollbar hint on the right edge of the content area.
        if self.content_used > content_h {
            let track_x = cx + cw + self.s(6.0);
            let track_w = self.s(4.0);
            fill_rounded(cr, track_x, content_top, track_w, content_h, track_w / 2.0, self.card_bg(theme, 2));
            let frac = (content_h / self.content_used) as f64;
            let thumb_h = (content_h * frac).max(self.s(24.0));
            let max_scroll = (self.content_used - content_h).max(1.0);
            let t = (self.scroll / max_scroll).clamp(0.0, 1.0);
            let thumb_y = content_top + t * (content_h - thumb_h);
            fill_rounded(cr, track_x, thumb_y, track_w, thumb_h, track_w / 2.0, theme.colors.primary);
        }

        // Footer: status only. Every control saves itself automatically.
        let save_y = py + panel_h - self.s(52.0);

        if !self.status.is_empty() {
            draw_text(
                cr,
                &self.status,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.success,
                1.0,
                px + self.s(24.0),
                save_y + self.s(10.0),
                Some(panel_w - self.s(200.0)),
                true,
            );
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Tick => {
                let dt = self.clock.tick();
                let mut dirty = self.animate(dt);
                // A background probe finished: repaint once so the page shows
                // the data it was waiting for. Without this the network page
                // stayed empty until the pointer moved, because `Tick`
                // returning `Idle` never paints.
                let gen = super::netstate::generation();
                if gen != self.probe_gen {
                    self.probe_gen = gen;
                    dirty = true;
                }
                // Same for the system probes (update counts, stale Qt
                // packages): they land from a worker thread, so without this
                // the page kept showing the empty default until the pointer
                // moved.
                let probes = super::sysprobe::generation();
                if probes != self.sysprobe_gen {
                    self.sysprobe_gen = probes;
                    dirty = true;
                }
                // The Wi-Fi worker finished: pick up its message and repaint.
                let wgen = wifi_gen().load(std::sync::atomic::Ordering::Relaxed);
                if wgen != self.wifi_gen_seen {
                    self.wifi_gen_seen = wgen;
                    self.wifi_connecting = false;
                    self.wifi_message = wifi_result().lock().ok().and_then(|g| g.clone());
                    // A profile read landed: adopt it if the editor is still
                    // open for that same network.
                    if let Some(fresh) = wifi_profile_result().lock().ok().and_then(|g| g.clone()) {
                        if self
                            .wifi_profile
                            .as_ref()
                            .map(|p| p.name == fresh.name)
                            .unwrap_or(false)
                        {
                            self.wifi_profile = Some(fresh);
                        }
                    }
                    dirty = true;
                }
                // Same for the update job: the worker publishes progress here,
                // so the bar advances without the user moving the pointer.
                let job = maple_updater::progress::generation();
                if job != self.job_gen {
                    self.job_gen = job;
                    dirty = true;
                    // A finished "check" leaves its plan in the shared state;
                    // keep it so the page can show what changed.
                    let snap = maple_updater::progress::snapshot();
                    if !snap.running {
                        if let Some(result) = snap.result {
                            self.shell_update_status = Some(result);
                        }
                        self.shell_plan = maple_updater::progress::plan();
                    }
                }
                if dirty {
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::PointerPress(b, x, y) => {
                if b != 1 {
                    return Flow::Idle;
                }
                // A click outside the card closes the panel — but only when it
                // is a DELIBERATE click, not a stray one.
                //
                // The surface covers the whole output (it is a full-screen
                // overlay), so the area around the card is ours to receive the
                // press. Closing on the very first press outside made the panel
                // feel like it "stopped responding": a fast click sequence
                // (hover a row, click, move, click) can land one press a few
                // pixels outside the card and the whole panel vanished mid-use.
                //
                // Two guards:
                //   1. the press must be OUTSIDE the card by a margin, so a
                //      click that grazes the edge still counts as inside;
                //   2. the pointer must have been outside for a moment
                //      (`outside_since`), so a press that arrives while the
                //      pointer is still travelling across the card is ignored.
                if let Some((rx, ry, rw, rh)) = self.panel_rect {
                    // The card is centred with a wide margin around it, and the
                    // rail sits at its left edge. A click that lands a few
                    // dozen pixels outside the card is almost always a miss
                    // while aiming at a row, not a deliberate dismissal — the
                    // panel used to vanish mid-use because of exactly that
                    // (measured: a press at x=406 with the card starting at
                    // x=440 closed the panel).
                    //
                    // So the "outside" band is generous (a full row height) and
                    // the press must also be a DELIBERATE one: the pointer has
                    // to have been resting outside for a moment.
                    let margin = self.s(64.0);
                    let inside = x >= rx - margin
                        && x <= rx + rw + margin
                        && y >= ry - margin
                        && y <= ry + rh + margin;
                    if !inside {
                        let settled = self
                            .outside_since
                            .map(|t| t.elapsed() >= std::time::Duration::from_millis(400))
                            .unwrap_or(false);
                        if settled {
                            return Flow::Exit;
                        }
                        return Flow::Idle;
                    }
                }
                if let Some(action) = self.hit(x, y) {
                    // Press pulse: the clicked control flashes briefly.
                    self.pressed = Some(action.clone());
                    self.press.snap(1.0);
                    self.press.to(0.0, self.theme.animation.short_ms.max(60));
                    match action {
                        Action::SelectPage(p) => {
                            self.page = p;
                            self.open_category = Some(p.category());
                            self.scroll = 0.0;
                            self.start_page_anim();
                        }
                        Action::SelectCategory(c) => {
                            self.open_category = Some(c);
                            // Land on the first page of the category.
                            if let Some(first) = c.pages().first() {
                                self.page = *first;
                            }
                            self.scroll = 0.0;
                            self.start_page_anim();
                        }
                        Action::BackToCategories => {
                            self.open_category = None;
                            self.scroll = 0.0;
                            self.start_page_anim();
                        }
                        Action::ToggleTransparency => {
                            self.config.personalization.transparency.enabled =
                                !self.config.personalization.transparency.enabled;
                            self.apply_live();
                        }
                        Action::ToggleAutomatic => {
                            self.config.personalization.transparency.automatic =
                                !self.config.personalization.transparency.automatic;
                            self.apply_live();
                        }
                        Action::ToggleTint => {
                            self.config.personalization.extra_background_tint =
                                !self.config.personalization.extra_background_tint;
                            self.apply_live();
                        }
                        Action::ToggleAnimation => {
                            self.config.personalization.animation.enabled =
                                !self.config.personalization.animation.enabled;
                            self.apply_live();
                        }
                        Action::CycleColor(key) => self.cycle_color(&key),
                        Action::OpenPicker(key) => {
                            // Seed the picker from the token's current colour.
                            let current = self
                                .config
                                .personalization
                                .colors
                                .get(&key)
                                .cloned()
                                .unwrap_or_else(|| {
                                    self.theme.colors.by_name(&key).to_hex()
                                });
                            if let Some((h, sv, v)) = hex_to_hsv(&current) {
                                self.picker_h = h;
                                self.picker_s = sv;
                                self.picker_v = v;
                            }
                            self.picker_key = Some(key);
                        }
                        Action::PickerPreset(hex) => {
                            if let Some((h, sv, v)) = hex_to_hsv(&hex) {
                                self.picker_h = h;
                                self.picker_s = sv;
                                self.picker_v = v;
                                // With no picker open, apply to the global primary.
                                if self.picker_key.is_none() {
                                    self.picker_key = Some("primary".into());
                                }
                                self.commit_picker_color();
                            }
                        }
                        Action::PickerClose => {
                            self.picker_key = None;
                        }
                        Action::ToggleTransparencyGlobal => {
                            self.config.personalization.transparency_global =
                                !self.config.personalization.transparency_global;
                            self.apply_live();
                        }
                        Action::ToggleAccentGlobal => {
                            self.config.personalization.accent_global =
                                !self.config.personalization.accent_global;
                            self.apply_live();
                        }
                        Action::OpenComponentPicker(name) => {
                            // Reuse the picker but remember the component token.
                            let current = self
                                .config
                                .personalization
                                .components
                                .get(&name)
                                .and_then(|o| o.accent.clone())
                                .unwrap_or_else(|| self.theme.palette.primary.to_hex());
                            if let Some((h, sv, v)) = hex_to_hsv(&current) {
                                self.picker_h = h;
                                self.picker_s = sv;
                                self.picker_v = v;
                            }
                            self.picker_key = Some(format!("component:{name}"));
                        }
                        Action::ToggleComponent(name) => {
                            let entry = self
                                .config
                                .personalization
                                .components
                                .entry(name.clone())
                                .or_default();
                            let now = entry.enabled.unwrap_or(true);
                            entry.enabled = Some(!now);
                            self.apply_live();
                        }
                        Action::PickerSv | Action::PickerHue => {
                            // Apply at the press point immediately, then keep
                            // tracking the drag: a plain click must move the
                            // marker too, not just a drag.
                            self.dragging = Some(action.clone());
                            match action {
                                Action::PickerSv => {
                                    if let Some((sx, sy, sw, sh)) = self.picker_sv {
                                        self.picker_s = ((x - sx) / sw).clamp(0.0, 1.0) as f32;
                                        self.picker_v = (1.0 - (y - sy) / sh).clamp(0.0, 1.0) as f32;
                                        self.commit_picker_color();
                                    }
                                }
                                Action::PickerHue => {
                                    if let Some((_hx, hy, _hw, hh)) = self.picker_hue {
                                        self.picker_h = (((y - hy) / hh).clamp(0.0, 1.0) * 360.0) as f32;
                                        self.commit_picker_color();
                                    }
                                }
                                _ => {}
                            }
                        }
                        Action::ToggleBarBackground => {
                            self.config.modules.bar.show_background = !self.config.modules.bar.show_background;
                            self.apply_live();
                        }
                        Action::ToggleDividers => {
                            self.config.modules.bar.show_dividers = !self.config.modules.bar.show_dividers;
                            self.apply_live();
                        }
                        Action::ToggleWorkspaces => {
                            let ws = &mut self.config.modules.bar.workspaces;
                            ws.shown = if ws.shown > 0 { 0 } else { 5 };
                            self.apply_live();
                        }
                        Action::ToggleResourcesCpu => {
                            let r = &mut self.config.modules.bar.resources;
                            r.always_show_cpu = !r.always_show_cpu;
                            self.apply_live();
                        }
                        Action::ToggleResourcesRam => {
                            let r = &mut self.config.modules.bar.resources;
                            r.always_show_ram = !r.always_show_ram;
                            self.apply_live();
                        }
                        Action::ToggleClockDate => {
                            let c = &mut self.config.modules.bar.clock;
                            c.show_date = !c.show_date;
                            self.apply_live();
                        }
                        Action::ToggleStatusIcon(id) => {
                            let icons = &mut self.config.modules.bar.status_icons;
                            if let Some(e) = icons.iter_mut().find(|s| s.id == id) {
                                e.enabled = !e.enabled;
                            } else {
                                icons.push(maple_config::StatusIconConfig { id, enabled: false });
                            }
                            self.apply_live();
                        }
                        Action::ToggleClockSeconds | Action::ToggleClockDateGeneral => {
                            let c = &mut self.config.modules.bar.clock;
                            c.show_date = !c.show_date;
                            self.apply_live();
                        }
                        Action::ToggleWallpaperModule => {
                            self.config.modules.wallpaper.enabled = !self.config.modules.wallpaper.enabled;
                            self.apply_live();
                        }
                        Action::ToggleAnimations => {
                            self.config.personalization.animation.enabled =
                                !self.config.personalization.animation.enabled;
                            self.apply_live();
                        }
                        Action::ToggleWifi => {
                            // The radio toggle forks `nmcli` twice (~40 ms). It
                            // runs on a worker so the click is instant, and the
                            // cache is invalidated AFTER the command finished:
                            // invalidating before it let a refresh that was
                            // already in flight store the old state and the
                            // switch stayed off.
                            let on = super::netstate::wifi().wifi_on;
                            std::thread::Builder::new()
                                .name("maple-wifi-toggle".into())
                                .spawn(move || {
                                    let _ = std::process::Command::new("nmcli")
                                        .args(["radio", "wifi", if on { "off" } else { "on" }])
                                        .output();
                                    // Only the fast half: the Bluetooth scan
                                    // has nothing to do with the radio and
                                    // must not delay the switch repainting.
                                    super::netstate::invalidate_wifi();
                                })
                                .ok();
                        }
                        Action::ToggleHotspot => {
                            // Intentionally NOT implemented: creating an AP
                            // profile from here left wlan0 stuck in AP mode and
                            // killed the WiFi. Use nmcli in a terminal with
                            // `nmcli device wifi hotspot` if you really need it.
                            self.status =
                                "Hotspot: usar «nmcli device wifi hotspot» en la terminal".into();
                        }
                        Action::ConnectWifi(ssid) => {
                            // Never disconnect by clicking the active network:
                            // that silently killed the internet. Only connect.
                            let active = super::netstate::wifi()
                                .networks
                                .iter()
                                .any(|n| n.active && n.ssid == ssid);
                            if active {
                                self.wifi_message = Some(format!("{ssid} ya está conectada"));
                            } else {
                                // A secured network needs its password: `nmcli
                                // dev wifi connect` fails with "Se necesitan
                                // secretos" and the panel used to swallow that
                                // error, so the click looked like it did
                                // nothing. Ask for it instead — but ONLY when
                                // NetworkManager has no saved profile for it.
                                // A network already known (Localhost 5G here)
                                // connects straight away; asking for its key
                                // again was the bug.
                                let secured = super::netstate::wifi()
                                    .networks
                                    .iter()
                                    .find(|n| n.ssid == ssid)
                                    .map(|n| n.secured)
                                    .unwrap_or(false);
                                let known = super::netstate::wifi().known.contains(&ssid);
                                if secured && !known {
                                    self.wifi_pending = Some(ssid);
                                    self.wifi_password.clear();
                                    self.focused_field = Some(TextField::WifiPassword);
                                    self.wifi_message = None;
                                } else {
                                    self.start_wifi_connect(ssid, None);
                                }
                            }
                        }
                        Action::SubmitWifiPassword => {
                            if let Some(ssid) = self.wifi_pending.clone() {
                                let pw = self.wifi_password.clone();
                                self.wifi_pending = None;
                                self.wifi_password.clear();
                                self.focused_field = None;
                                self.start_wifi_connect(ssid, Some(pw));
                            }
                        }
                        Action::CancelWifiPassword => {
                            self.wifi_pending = None;
                            self.wifi_password.clear();
                            self.focused_field = None;
                        }
                        Action::OpenWifiProfile(name) => {
                            // Read the profile on a worker: `nmcli connection
                            // show` is a fork and the click must be instant.
                            self.wifi_profile = Some(super::wifi_profile::Profile {
                                name: name.clone(),
                                method: "auto".into(),
                                autoconnect: true,
                                ..Default::default()
                            });
                            self.focused_field = None;
                            std::thread::Builder::new()
                                .name("maple-wifi-profile".into())
                                .spawn(move || {
                                    if let Some(p) = super::wifi_profile::read(&name) {
                                        wifi_profile_result()
                                            .lock()
                                            .map(|mut g| *g = Some(p))
                                            .ok();
                                        wifi_gen()
                                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    }
                                })
                                .ok();
                        }
                        Action::CloseWifiProfile => {
                            self.wifi_profile = None;
                            self.focused_field = None;
                        }
                        Action::ToggleWifiManual => {
                            if let Some(p) = self.wifi_profile.as_mut() {
                                p.method = if p.is_manual() {
                                    "auto".into()
                                } else {
                                    "manual".into()
                                };
                            }
                        }
                        Action::ToggleWifiAutoconnect => {
                            if let Some(p) = self.wifi_profile.as_mut() {
                                p.autoconnect = !p.autoconnect;
                            }
                        }
                        Action::SaveWifiProfile => {
                            if let Some(p) = self.wifi_profile.clone() {
                                self.focused_field = None;
                                self.wifi_message = Some(format!("Aplicando {}…", p.name));
                                std::thread::Builder::new()
                                    .name("maple-wifi-save".into())
                                    .spawn(move || {
                                        let msg = match super::wifi_profile::write(&p) {
                                            Ok(()) => match super::wifi_profile::connect(&p.name) {
                                                Ok(()) => format!("{} conectada", p.name),
                                                Err(e) => {
                                                    format!("Guardado, pero no conectó: {e}")
                                                }
                                            },
                                            Err(e) => format!("No se pudo guardar: {e}"),
                                        };
                                        super::netstate::invalidate_wifi();
                                        wifi_result().lock().map(|mut g| *g = Some(msg)).ok();
                                        wifi_gen().fetch_add(
                                            1,
                                            std::sync::atomic::Ordering::Relaxed,
                                        );
                                    })
                                    .ok();
                            }
                        }
                        Action::ForgetWifiProfile => {
                            if let Some(p) = self.wifi_profile.clone() {
                                self.wifi_profile = None;
                                self.focused_field = None;
                                self.wifi_message = Some(format!("Olvidando {}…", p.name));
                                std::thread::Builder::new()
                                    .name("maple-wifi-forget".into())
                                    .spawn(move || {
                                        let msg = match super::wifi_profile::forget(&p.name) {
                                            Ok(()) => format!("{} olvidada", p.name),
                                            Err(e) => format!("No se pudo olvidar: {e}"),
                                        };
                                        super::netstate::invalidate_wifi();
                                        wifi_result().lock().map(|mut g| *g = Some(msg)).ok();
                                        wifi_gen().fetch_add(
                                            1,
                                            std::sync::atomic::Ordering::Relaxed,
                                        );
                                    })
                                    .ok();
                            }
                        }
                        Action::ConnectBt(mac) => {
                            let _ = std::process::Command::new("bluetoothctl")
                                .args(["connect", &mac])
                                .output();
                            self.status = format!("Conectando a {mac}…");
                            super::netstate::invalidate();
                        }
                        Action::ToggleBluetooth => {
                            // Same as the WiFi switch: off the UI thread, and
                            // invalidate only after the command finished.
                            let on = super::netstate::bt().bt_on;
                            std::thread::Builder::new()
                                .name("maple-bt-toggle".into())
                                .spawn(move || {
                                    let _ = std::process::Command::new("bluetoothctl")
                                        .args(["power", if on { "off" } else { "on" }])
                                        .output();
                                    super::netstate::invalidate();
                                })
                                .ok();
                        }
                        Action::ToggleNotifications => {
                            self.config.modules.notifications.enabled =
                                !self.config.modules.notifications.enabled;
                            self.apply_live();
                        }
                        Action::ToggleDnd => {
                            self.config.modules.notifications.do_not_disturb =
                                !self.config.modules.notifications.do_not_disturb;
                            self.apply_live();
                        }
                        Action::ToggleNotifGroup => {
                            let n = &mut self.config.modules.notifications;
                            n.group_by_app = !n.group_by_app;
                            self.apply_live();
                        }
                        Action::ToggleNotifIcon => {
                            let n = &mut self.config.modules.notifications;
                            n.show_app_icon = !n.show_app_icon;
                            self.apply_live();
                        }
                        Action::ToggleNotifActions => {
                            let n = &mut self.config.modules.notifications;
                            n.show_actions = !n.show_actions;
                            self.apply_live();
                        }
                        Action::ToggleNotifDrag => {
                            let n = &mut self.config.modules.notifications;
                            n.drag_to_dismiss = !n.drag_to_dismiss;
                            self.apply_live();
                        }
                        Action::ToggleNotifMiddle => {
                            let n = &mut self.config.modules.notifications;
                            n.middle_click_dismiss = !n.middle_click_dismiss;
                            self.apply_live();
                        }
                        Action::ToggleNotifUrgencyBg => {
                            let n = &mut self.config.modules.notifications;
                            n.urgency_background = !n.urgency_background;
                            self.apply_live();
                        }
                        Action::CycleNotifPosition => {
                            const POS: [&str; 6] = [
                                "top_right", "top_center", "top_left",
                                "bottom_right", "bottom_center", "bottom_left",
                            ];
                            let n = &mut self.config.modules.notifications;
                            let idx = POS.iter().position(|p| *p == n.position).unwrap_or(0);
                            n.position = POS[(idx + 1) % POS.len()].to_string();
                            self.apply_live();
                        }
                        Action::ToggleDockItem(id) => {
                            let items = &mut self.config.modules.sidedock.items;
                            if let Some(pos) = items.iter().position(|i| *i == id) {
                                items.remove(pos);
                            } else {
                                items.push(id);
                            }
                            self.apply_live();
                        }
                        Action::ToggleRealAppIcons => {
                            self.config.modules.bar.use_real_app_icons =
                                !self.config.modules.bar.use_real_app_icons;
                            self.apply_live();
                        }
                        Action::RemoveIconOverride(title) => {
                            self.config.modules.bar.icon_overrides.titles.remove(&title);
                            self.apply_live();
                        }
                        Action::FocusField(field) => {
                            self.focused_field = Some(field);
                        }
                        Action::AddIconOverride => {
                            let title = self.override_title.trim().to_lowercase();
                            let icon = self.override_icon.trim().to_string();
                            if !title.is_empty() && !icon.is_empty() {
                                self.config
                                    .modules
                                    .bar
                                    .icon_overrides
                                    .titles
                                    .insert(title, icon);
                                self.override_title.clear();
                                self.override_icon.clear();
                                self.focused_field = None;
                                self.apply_live();
                            }
                        }
                        Action::ToggleLauncherVim => {
                            self.config.modules.launcher.vim_keybinds =
                                !self.config.modules.launcher.vim_keybinds;
                            self.apply_live();
                        }
                        Action::ToggleLauncherDangerous => {
                            self.config.modules.launcher.enable_dangerous_actions =
                                !self.config.modules.launcher.enable_dangerous_actions;
                            self.apply_live();
                        }
                        Action::CycleLauncherMaxShown => {
                            let m = &mut self.config.modules.launcher.max_shown;
                            *m = match *m {
                                0..=5 => 8,
                                6..=8 => 10,
                                9..=10 => 14,
                                _ => 5,
                            };
                            self.apply_live();
                        }
                        Action::OpenLauncher => {
                            // The launcher is its own process: spawn the toggle
                            // so it opens on top of the panel.
                            let exe = std::env::current_exe()
                                .unwrap_or_else(|_| std::path::PathBuf::from("maple-shell"));
                            let _ = std::process::Command::new(exe)
                                .arg("toggle-launcher")
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .spawn();
                        }
                        Action::ToggleWorkspaceNumbers => {
                            let ws = &mut self.config.modules.bar.workspaces;
                            ws.always_show_numbers = !ws.always_show_numbers;
                            self.apply_live();
                        }
                        Action::ToggleUpdates => {
                            self.config.updates.enabled = !self.config.updates.enabled;
                            self.apply_live();
                        }
                        Action::CheckShellUpdates => self.start_shell_check(),
                        Action::ApplyShellUpdates => self.start_shell_update(),
                        Action::ApplySystemUpdates => self.start_system_update(),
                        Action::RepairQtPackages => self.start_qt_repair(),
                        Action::ReloadHyprland => {
                            let _ = std::process::Command::new("hyprctl").arg("reload").output();
                            self.status = "Hyprland recargado".into();
                        }
                        // ---- Pantalla ----
                        Action::SelectMonitor(i) => {
                            self.selected_monitor = i;
                            self.selected_monitor_name = self
                                .monitors
                                .get(i)
                                .map(|m| m.name.clone());
                        }
                        Action::RefreshMonitors => {
                            self.refresh_monitors();
                            self.status = "Monitores actualizados".into();
                        }
                        Action::SetPresentationMode(mode) => {
                            self.commit_presentation_mode(mode);
                        }
                        // ---- Sistema ----
                        Action::SetTimezone(tz) => {
                            self.apply_timezone(&tz);
                        }
                        Action::RefreshSystemInfo => {
                            self.refresh_system_info();
                            self.system_status = Some("Datos del sistema actualizados".into());
                        }
                        Action::ClearTimezoneFilter => {
                            self.tz_filter.clear();
                        }
                        Action::AddKeyboardLayout(code) => {
                            let code = code.trim().to_string();
                            if !code.is_empty() && !self.kb_layouts.contains(&code) {
                                self.kb_layouts.push(code);
                                self.apply_kb_layouts();
                            }
                        }
                        Action::RemoveKeyboardLayout(code) => {
                            // Hyprland needs at least one layout: the first one
                            // is the default and cannot be removed.
                            if self.kb_layouts.len() > 1 {
                                self.kb_layouts.retain(|l| *l != code);
                                self.apply_kb_layouts();
                            } else {
                                self.system_status =
                                    Some("Debe quedar al menos una distribución".into());
                            }
                        }
                        Action::SetPrimaryLayout(code) => {
                            if let Some(pos) = self.kb_layouts.iter().position(|l| *l == code) {
                                let chosen = self.kb_layouts.remove(pos);
                                self.kb_layouts.insert(0, chosen);
                                self.apply_kb_layouts();
                            }
                        }
                        Action::SubmitLayoutInput => {
                            let code = self.kb_input.trim().to_string();
                            if !code.is_empty() && !self.kb_layouts.contains(&code) {
                                self.kb_layouts.push(code);
                                self.kb_input.clear();
                                self.apply_kb_layouts();
                            }
                        }
                        Action::ToggleMonitorEnabled => {
                            if let Some(m) = self.monitors.get(self.selected_monitor).cloned() {
                                if m.enabled {
                                    // Switching off keeps the snapshot as-is: the
                                    // persisted block keeps its mode and position.
                                    let mut off = m;
                                    off.enabled = false;
                                    off.disabled = true;
                                    self.commit_monitor(off);
                                } else if let Some(on) =
                                    super::display::enable_monitor(&self.monitors, self.selected_monitor)
                                {
                                    // Switching on must place the output beside the
                                    // others. Committing the raw snapshot would reuse
                                    // the -1,-1 of a disabled output, clamp it to 0x0
                                    // and stack it on the primary screen.
                                    self.commit_monitor(on);
                                }
                            }
                        }
                        Action::CycleMonitorMode => {
                            if let Some(mut m) = self.monitors.get(self.selected_monitor).cloned() {
                                if let Some((w, h, r)) = super::display::next_mode(&m) {
                                    m.width = w;
                                    m.height = h;
                                    m.refresh = r;
                                    self.commit_monitor(m);
                                }
                            }
                        }
                        Action::CycleMonitorTransform => {
                            if let Some(mut m) = self.monitors.get(self.selected_monitor).cloned() {
                                m.transform = super::display::next_transform(m.transform);
                                self.commit_monitor(m);
                            }
                        }
                        Action::NudgeMonitorScale(delta) => {
                            if let Some(mut m) = self.monitors.get(self.selected_monitor).cloned() {
                                let next = (m.scale + delta as f64 * 0.05).clamp(0.5, 3.0);
                                m.scale = (next * 100.0).round() / 100.0;
                                self.commit_monitor(m);
                            }
                        }
                        Action::NudgeMonitorX(delta) => {
                            if let Some(mut m) = self.monitors.get(self.selected_monitor).cloned() {
                                m.x = (m.x + delta).max(0);
                                self.commit_monitor(m);
                            }
                        }
                        Action::NudgeMonitorY(delta) => {
                            if let Some(mut m) = self.monitors.get(self.selected_monitor).cloned() {
                                m.y = (m.y + delta).max(0);
                                self.commit_monitor(m);
                            }
                        }
                        slider => {
                            // Capture the track now: `tracks` is rebuilt every
                            // frame and would otherwise be empty mid-drag.
                            self.drag_track =
                                self.tracks.get(&format!("{slider:?}")).copied();
                            // Apply immediately so a plain click also moves it.
                            self.apply_slider(&slider, x);
                            self.dragging = Some(slider);
                        }
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerMove(x, y) => {
                if std::env::var_os("MAPLE_PROFILE").is_some() {
                    eprintln!(
                        "[move] x={x} y={y} hovered={:?} hits={} hit={:?}",
                        self.hovered,
                        self.hits.len(),
                        self.hit(x, y)
                    );
                }
                // Remember where the pointer is: an external `settings.toggle`
                // is ignored while the pointer is inside the card.
                self.last_pointer = (x, y);
                // Track how long the pointer has been outside the card, so a
                // press outside only closes the panel when it is deliberate.
                if let Some((rx, ry, rw, rh)) = self.panel_rect {
                    let margin = self.s(64.0);
                    let inside = x >= rx - margin
                        && x <= rx + rw + margin
                        && y >= ry - margin
                        && y <= ry + rh + margin;
                    if inside {
                        self.outside_since = None;
                    } else if self.outside_since.is_none() {
                        self.outside_since = Some(std::time::Instant::now());
                    }
                }
                if let Some(action) = self.dragging.clone() {
                    match action {
                        Action::PickerSv => {
                            if let Some((sx, sy, sw, sh)) = self.picker_sv {
                                self.picker_s = ((x - sx) / sw).clamp(0.0, 1.0) as f32;
                                self.picker_v = (1.0 - (y - sy) / sh).clamp(0.0, 1.0) as f32;
                                self.commit_picker_color();
                            }
                        }
                        Action::PickerHue => {
                            if let Some((_hx, hy, _hw, hh)) = self.picker_hue {
                                self.picker_h = (((y - hy) / hh).clamp(0.0, 1.0) * 360.0) as f32;
                                self.commit_picker_color();
                            }
                        }
                        other => self.apply_slider(&other, x),
                    }
                    return Flow::Redraw;
                }
                // Hover feedback: highlight whatever is under the pointer.
                let action = self.hit(x, y);
                if action != self.hovered {
                    self.hovered = action;
                    // Snap, not animate. The hover wash is a state layer: it
                    // has to appear the instant the pointer lands on a row.
                    // Animating it over 150 ms made the menu feel like it was
                    // "not responding" — the pointer was already on the next
                    // row while the previous one was still fading in.
                    self.hover.snap(if self.hovered.is_some() { 1.0 } else { 0.0 });
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Scroll(delta) => {
                // Scroll the content area; clamp to what was actually drawn.
                if self.content_used > 0.0 {
                    self.scroll = (self.scroll - delta * 40.0)
                        .clamp(0.0, self.max_scroll.max(0.0));
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerLeave => {
                if self.hovered.is_some() {
                    self.hovered = None;
                    self.hover.snap(0.0);
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerRelease(..) => {
                if self.dragging.take().is_some() {
                    self.drag_track = None;
                    // Drag finished: persist once and notify the modules.
                    self.apply_live();
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Key(keysym, _) => {
                use smithay_client_toolkit::seat::keyboard::Keysym;
                // A focused text field swallows keys: Escape only blurs it, so
                // typing never closes the whole panel by accident.
                if let Some(field) = self.focused_field {
                    // Enter submits the Wi-Fi password instead of just
                    // blurring the field: typing the key and pressing Enter is
                    // the whole point of the prompt.
                    if matches!(keysym, Keysym::Return | Keysym::KP_Enter)
                        && field == TextField::WifiPassword
                    {
                        if let Some(ssid) = self.wifi_pending.clone() {
                            let pw = self.wifi_password.clone();
                            self.wifi_pending = None;
                            self.wifi_password.clear();
                            self.focused_field = None;
                            if !pw.is_empty() {
                                self.start_wifi_connect(ssid, Some(pw));
                            }
                        }
                        return Flow::Redraw;
                    }
                    // The profile fields edit the copy held in `wifi_profile`,
                    // so the change is only applied when the user saves.
                    if let Some(profile) = self.wifi_profile.as_mut() {
                        let target = match field {
                            TextField::WifiAddress => Some(&mut profile.addresses),
                            TextField::WifiGateway => Some(&mut profile.gateway),
                            TextField::WifiDns => Some(&mut profile.dns),
                            _ => None,
                        };
                        if let Some(buf) = target {
                            match keysym {
                                Keysym::Escape => self.focused_field = None,
                                Keysym::BackSpace => {
                                    buf.pop();
                                }
                                Keysym::Return | Keysym::KP_Enter => {
                                    self.focused_field = None;
                                }
                                _ => {
                                    if let Some(ch) = keysym.key_char() {
                                        if !ch.is_control() {
                                            buf.push(ch);
                                        }
                                    }
                                }
                            }
                            return Flow::Redraw;
                        }
                    }
                    let buf = match field {
                        TextField::OverrideTitle => &mut self.override_title,
                        TextField::OverrideIcon => &mut self.override_icon,
                        TextField::WifiPassword => &mut self.wifi_password,
                        // Handled above; unreachable when the editor is open.
                        TextField::TimezoneFilter => &mut self.tz_filter,
                        TextField::LayoutInput => &mut self.kb_input,
                        TextField::WifiAddress
                        | TextField::WifiGateway
                        | TextField::WifiDns => &mut self.wifi_password,
                    };
                    match keysym {
                        Keysym::Escape => {
                            self.focused_field = None;
                            if field == TextField::WifiPassword {
                                self.wifi_pending = None;
                                self.wifi_password.clear();
                            }
                        }
                        Keysym::BackSpace => {
                            buf.pop();
                        }
                        Keysym::Return | Keysym::KP_Enter => {
                            self.focused_field = None;
                        }
                        _ => {
                            if let Some(ch) = keysym.key_char() {
                                if !ch.is_control() {
                                    buf.push(ch);
                                }
                            }
                        }
                    }
                    return Flow::Redraw;
                }
                if keysym == Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::Bus(msg) if msg.topic == "settings.toggle" => {
                // A `settings.toggle` from outside (the bottom-right corner, a
                // keybind) must not kill the panel while the user is working
                // inside it. The corner fires on a hover, so a pointer that
                // merely crosses the corner closed the panel mid-use — which is
                // what read as "the menu stopped responding".
                //
                // Only close when the pointer is NOT inside the card: if the
                // user is interacting with the panel, an external toggle is
                // ignored.
                let inside = self
                    .panel_rect
                    .map(|(rx, ry, rw, rh)| {
                        let (px, py) = self.last_pointer;
                        px >= rx && px <= rx + rw && py >= ry && py <= ry + rh
                    })
                    .unwrap_or(false);
                if inside {
                    Flow::Idle
                } else {
                    Flow::Exit
                }
            }
            ModuleEvent::Bus(msg) if msg.topic == "hyprland.monitors" => {
                let fresh = super::display::monitors_from_json(&msg.payload);
                if self.refresh_monitors_from(fresh) {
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

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------
impl Settings {
    fn draw_personalization(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        // When the colour picker is open it replaces the page content: drawn at
        // the top so it is never pushed outside the clipped scroll area.
        if self.picker_key.is_some() {
            return self.draw_picker(cr, theme, x, y, w);
        }
        let mut cy = y;

        // Subcategoría: transparencia.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Transparencia");
        // GLOBAL: un solo interruptor decide si la transparencia es común a
        // toda la shell o se ajusta componente a componente.
        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Transparencia global",
            self.config.personalization.transparency_global,
            Action::ToggleTransparencyGlobal,
        );
        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Transparencia activada",
            self.config.personalization.transparency.enabled,
            Action::ToggleTransparency,
        );
        if self.config.personalization.transparency_global {
            cy = self.draw_slider(
                cr, theme, x, cy, w,
                "Transparencia",
                self.config.personalization.transparency.content_transparency,
                Action::SliderContent,
            );
        } else {
            // DETALLADA: un slider por componente.
            for name in maple_theme::COMPONENTS {
                let ov = self
                    .config
                    .personalization
                    .components
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                let t = ov
                    .transparency
                    .unwrap_or(self.config.personalization.transparency.content_transparency);
                cy = self.draw_slider(
                    cr,
                    theme,
                    x,
                    cy,
                    w,
                    &format!("Transparencia de {name}"),
                    t,
                    Action::SliderComponentTransparency(name.to_string()),
                );
            }
        }
        cy += self.s(10.0);

        // Subcategoría: colores.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Colores");
        // Color swatches.
        let swatches: [(&str, &str); 6] = [
            ("primary", "Primary"),
            ("primaryContainer", "Primary container"),
            ("secondary", "Secondary"),
            ("tertiary", "Tertiary"),
            ("layer0", "Layer 0"),
            ("error", "Error"),
        ];
        let sw = self.s(56.0);
        let gap = self.s(12.0);
        let mut sx = x;
        for (key, label) in swatches {
            let color = theme.colors.by_name(key);
            fill_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, color);
            stroke_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, 1.0, theme.colors.outline_variant);
            draw_text(cr, label, &theme.fonts.family.main, self.fs(theme.fonts.size.smallest), pango::Weight::Normal, theme.colors.on_layer1, 0.85, sx, cy + sw + self.s(4.0), Some(sw + self.s(10.0)), true);
            self.hits.push(Hit { x: sx, y: cy, w: sw, h: sw, action: Action::OpenPicker(key.to_string()) });
            sx += sw + gap;
        }
        cy + sw + self.s(24.0)
    }

    /// Acentos: modern colour cards with a big preview, hex field and presets.
    fn draw_accents(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        // When the colour picker is open it REPLACES the page content. It has to
        // be checked before anything else is painted: drawing it at the end
        // (as it used to be) put the picker on top of the toggles and the
        // preview card, which is the overlapping mess the user saw.
        if self.picker_key.is_some() {
            return self.draw_picker(cr, theme, x, y, w);
        }
        let mut cy = y;

        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Un solo acento para todo el sistema",
            self.config.personalization.accent_global,
            Action::ToggleAccentGlobal,
        );

        // Big preview card of the effective accent.
        let accent = theme.palette.primary;
        let card_h = self.s(84.0);
        fill_rounded(cr, x, cy, w, card_h, theme.rounding.normal as f64, accent);
        draw_text(
            cr,
            &accent.to_hex(),
            &theme.fonts.family.monospace,
            self.fs(theme.fonts.size.large),
            pango::Weight::Bold,
            if accent.is_dark() { theme.palette.on_primary } else { theme.palette.on_primary },
            1.0,
            x + self.s(16.0),
            cy + self.s(30.0),
            Some(w - self.s(32.0)),
            false,
        );
        draw_text(
            cr,
            "Color de acento activo",
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            if accent.is_dark() { theme.palette.on_primary } else { theme.palette.on_primary },
            0.8,
            x + self.s(16.0),
            cy + self.s(56.0),
            Some(w - self.s(32.0)),
            true,
        );
        self.hits.push(Hit {
            x,
            y: cy,
            w,
            h: card_h,
            action: Action::OpenPicker("primary".into()),
        });
        cy += card_h + self.s(16.0);

        // Preset swatch row.
        const PRESETS: [&str; 12] = [
            "#B1C5FF", "#E0BBDD", "#B5CCBA", "#FFB4AB",
            "#FFD8E4", "#C0C6DC", "#8D6D8C", "#6076AC",
            "#F5C2E7", "#94E2D5", "#FAB387", "#F38BA8",
        ];
        let sw = self.s(34.0);
        let gap = self.s(10.0);
        let mut sx = x;
        for preset in PRESETS {
            let color = maple_theme::Rgba::from_hex(preset).unwrap_or_default();
            fill_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, color);
            stroke_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, 1.0, theme.colors.outline_variant);
            self.hits.push(Hit {
                x: sx,
                y: cy,
                w: sw,
                h: sw,
                action: Action::PickerPreset(preset.to_string()),
            });
            sx += sw + gap;
            if sx + sw > x + w {
                sx = x;
                cy += sw + gap;
            }
        }
        cy += sw + self.s(20.0);

        // Per-component accents when the global switch is off.
        if !self.config.personalization.accent_global {
            for name in maple_theme::COMPONENTS {
                let ov = self.config.personalization.components.get(name).cloned().unwrap_or_default();
                let color = ov
                    .accent
                    .as_deref()
                    .and_then(maple_theme::Rgba::from_hex)
                    .unwrap_or(theme.palette.primary);
                let row_h = self.s(44.0);
                fill_rounded(cr, x, cy, w, row_h, theme.rounding.small as f64, self.card_bg(theme, 2));
                draw_text(
                    cr,
                    name,
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.normal),
                    pango::Weight::Medium,
                    theme.colors.on_layer2,
                    1.0,
                    x + self.s(14.0),
                    cy + self.s(12.0),
                    Some(w * 0.4),
                    true,
                );
                // Colour chip on the right.
                let chip = self.s(24.0);
                let chip_x = x + w - chip - self.s(14.0);
                fill_rounded(cr, chip_x, cy + (row_h - chip) / 2.0, chip, chip, chip / 2.0, color);
                stroke_rounded(cr, chip_x, cy + (row_h - chip) / 2.0, chip, chip, chip / 2.0, 1.0, theme.colors.outline_variant);
                self.hits.push(Hit {
                    x,
                    y: cy,
                    w,
                    h: row_h,
                    action: Action::OpenComponentPicker(name.to_string()),
                });
                cy += row_h + self.s(6.0);
            }
        }

        cy
    }

    /// Animaciones: las tres escalas tipo Android (corta, media, larga) más el
    /// interruptor global y la velocidad.
    fn draw_animations(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let a = self.config.personalization.animation.clone();

        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Animaciones activadas",
            a.enabled,
            Action::ToggleAnimation,
        );

        // Three duration scales, like Android's "Animation duration scale".
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Duración corta",
            (a.short_ms as f32 / 400.0).clamp(0.0, 1.0),
            Action::SliderAnimShort,
        );
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Duración media",
            (a.medium_ms as f32 / 800.0).clamp(0.0, 1.0),
            Action::SliderAnimMedium,
        );
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Duración larga",
            (a.long_ms as f32 / 1500.0).clamp(0.0, 1.0),
            Action::SliderAnimLong,
        );

        // Global speed multiplier.
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Velocidad global",
            (a.speed / 2.0).clamp(0.0, 1.0),
            Action::SliderAnimation,
        );

        // Preview: a small bar that animates with the current medium duration.
        let info = format!(
            "corta {} ms · media {} ms · larga {} ms · velocidad {:.2}x",
            a.short_ms, a.medium_ms, a.long_ms, a.speed
        );
        draw_text(
            cr,
            &info,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.7,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(28.0);

        // Live preview bar.
        let bar_w = w;
        let bar_h = self.s(8.0);
        fill_rounded(cr, x, cy, bar_w, bar_h, bar_h / 2.0, self.card_bg(theme, 2));
        let t = self.anim_preview.clamp(0.0, 1.0) as f64;
        fill_rounded(cr, x, cy, bar_w * t, bar_h, bar_h / 2.0, theme.colors.primary);
        cy += bar_h + self.s(16.0);

        cy
    }

    /// Fondo de pantalla.
    fn draw_wallpaper(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Módulo de fondos activado",
            self.config.modules.wallpaper.enabled,
            Action::ToggleWallpaperModule,
        );
        let dir = self
            .config
            .modules
            .wallpaper
            .directory
            .clone()
            .unwrap_or_else(|| "~/Pictures/Wallpapers".into());
        draw_text(
            cr,
            &format!("Carpeta de fondos: {dir}"),
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.7,
            x,
            cy,
            Some(w),
            true,
        );
        cy + self.s(30.0)
    }

    /// Paneles: per-component scale and transparency (atomic customization).
    fn draw_panels(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;

        // Subcategoría: transparencia común.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Transparencia");
        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Transparencia global para todos los paneles",
            self.config.personalization.transparency_global,
            Action::ToggleTransparencyGlobal,
        );

        // Subcategoría: escala por componente.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Escala por componente");
        // One block per component with its own scale slider.
        for name in ["sidebar", "dock", "notifications", "osd", "media", "overview"] {
            let ov = self
                .config
                .personalization
                .components
                .get(name)
                .cloned()
                .unwrap_or_default();

            // Header row with the component name and its enable toggle.
            let enabled = ov.enabled.unwrap_or(true);
            cy = self.draw_toggle(
                cr,
                theme,
                x,
                cy,
                w,
                &format!("● {name}"),
                enabled,
                Action::ToggleComponent(name.to_string()),
            );

            // Its own scale slider (1.0 = inherit).
            let scale = ov.scale.unwrap_or(1.0);
            cy = self.draw_slider(
                cr,
                theme,
                x,
                cy,
                w,
                &format!("   escala de {name}"),
                (scale - 0.5) / 1.5,
                Action::SliderComponentScale(name.to_string()),
            );

            // Its own transparency, only when the global switch is off.
            if !self.config.personalization.transparency_global {
                let t = ov
                    .transparency
                    .unwrap_or(self.config.personalization.transparency.content_transparency);
                cy = self.draw_slider(
                    cr,
                    theme,
                    x,
                    cy,
                    w,
                    &format!("   transparencia de {name}"),
                    t,
                    Action::SliderComponentTransparency(name.to_string()),
                );
            }
            cy += self.s(8.0);
        }
        cy
    }

    /// Iconos y textos: todo lo que el usuario puede renombrar o reiconizar,
    /// reunido en un solo sitio en vez de repartido por otras páginas.
    /// Lanzador (SUPER+D): resultados, atajos y acciones.
    ///
    /// El launcher es ahora un módulo de maple-shell, así que sus ajustes
    /// viven aquí y no en `~/.config/caelestia/shell.json` como cuando era un
    /// binario suelto.
    fn draw_launcher(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let l = self.config.modules.launcher.clone();

        cy = self.section_label(cr, theme, x, cy, w, "Resultados");
        cy = self.draw_info(
            cr,
            theme,
            x,
            cy,
            w,
            &format!("Máximo de resultados visibles: {}", l.max_shown),
        );
        cy = self.draw_button(
            cr,
            theme,
            x,
            cy,
            w,
            "Cambiar el máximo",
            "format_list_numbered",
            true,
            Action::CycleLauncherMaxShown,
        );

        cy += self.s(6.0);
        cy = self.section_label(cr, theme, x, cy, w, "Teclado");
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Atajos vim (ctrl+j / ctrl+k)",
            l.vim_keybinds,
            Action::ToggleLauncherVim,
        );

        cy += self.s(6.0);
        cy = self.section_label(cr, theme, x, cy, w, "Acciones");
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Permitir acciones peligrosas (reiniciar, apagar…)",
            l.enable_dangerous_actions,
            Action::ToggleLauncherDangerous,
        );
        cy = self.draw_info(
            cr,
            theme,
            x,
            cy,
            w,
            &format!(
                "Prefijo de comandos: {}  ·  prefijo de campo: {}",
                l.action_prefix, l.special_prefix
            ),
        );

        cy += self.s(6.0);
        cy = self.section_label(cr, theme, x, cy, w, "Probar");
        cy = self.draw_button(
            cr,
            theme,
            x,
            cy,
            w,
            "Abrir el lanzador",
            "search",
            true,
            Action::OpenLauncher,
        );
        cy = self.draw_info(
            cr,
            theme,
            x,
            cy,
            w,
            "SUPER+D lo abre y lo cierra. Escribe \">\" para comandos y \":\" para buscar por campo.",
        );
        cy
    }

    fn draw_icons_and_text(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;

        // --- Iconos del dock derecho ---
        cy = self.draw_section_title(cr, theme, x, cy, w, "Dock derecho");
        // Every item the dock knows, in the order `Item::ALL` declares. The
        // list is generated from the enum so adding a variant cannot leave it
        // out of Ajustes.
        let dock_items: Vec<(&str, &str)> = crate::sidedock::Item::ALL
            .iter()
            .map(|i| (i.as_str(), i.label()))
            .collect();
        for (id, label) in dock_items {
            let on = self.config.modules.sidedock.items.iter().any(|i| i == id);
            cy = self.draw_toggle(
                cr,
                theme,
                x,
                cy,
                w,
                label,
                on,
                Action::ToggleDockItem(id.to_string()),
            );
        }

        // --- Iconos de aplicaciones ---
        cy = self.draw_section_title(cr, theme, x, cy, w, "Iconos de aplicaciones");
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Usar el icono real de cada aplicación",
            self.config.modules.bar.use_real_app_icons,
            Action::ToggleRealAppIcons,
        );
        draw_text(
            cr,
            "Los juegos de Wine/Proton comparten la clase steam_proton: se resuelven por título.",
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.smallest),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.6,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(24.0);

        // Overrides por título (lo que hace funcionar a los juegos Proton).
        cy = self.draw_section_title(cr, theme, x, cy, w, "Iconos por título de ventana");
        let mut titles: Vec<(String, String)> = self
            .config
            .modules
            .bar
            .icon_overrides
            .titles
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        titles.sort();
        if titles.is_empty() {
            draw_text(
                cr,
                "Sin overrides. Añade uno para que un juego use su icono propio.",
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.55,
                x,
                cy,
                Some(w),
                true,
            );
            cy += self.s(28.0);
        } else {
            for (title, icon) in titles {
                let row_h = self.s(40.0);
                fill_rounded(cr, x, cy, w, row_h, theme.rounding.small as f64, theme.colors.layer1);
                draw_text(
                    cr,
                    &title,
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.small),
                    pango::Weight::Medium,
                    theme.colors.on_layer1,
                    1.0,
                    x + self.s(12.0),
                    cy + self.s(6.0),
                    Some(w * 0.55),
                    true,
                );
                draw_text(
                    cr,
                    &icon,
                    &theme.fonts.family.monospace,
                    self.fs(theme.fonts.size.smallest),
                    pango::Weight::Normal,
                    theme.colors.on_layer1,
                    0.6,
                    x + self.s(12.0),
                    cy + self.s(22.0),
                    Some(w * 0.55),
                    true,
                );
                // Remove button.
                let bw = self.s(28.0);
                let bx = x + w - bw - self.s(10.0);
                fill_rounded(cr, bx, cy + (row_h - bw) / 2.0, bw, bw, bw / 2.0, self.card_bg(theme, 2));
                draw_icon(cr, theme, "close", self.s(14.0), theme.colors.on_layer2, 1.0, bx + bw / 2.0, cy + row_h / 2.0);
                self.hits.push(Hit {
                    x: bx,
                    y: cy,
                    w: bw,
                    h: row_h,
                    action: Action::RemoveIconOverride(title.clone()),
                });
                cy += row_h + self.s(4.0);
            }
        }

        // --- Añadir un override ---
        cy = self.draw_text_field(
            cr,
            theme,
            x,
            cy,
            w,
            "Título de la ventana (ej. Fortnite)",
            &self.override_title.clone(),
            TextField::OverrideTitle,
        );
        cy = self.draw_text_field(
            cr,
            theme,
            x,
            cy,
            w,
            "Nombre del icono (ej. applications-games)",
            &self.override_icon.clone(),
            TextField::OverrideIcon,
        );
        // Add button.
        let add_h = self.s(40.0);
        let can_add = !self.override_title.trim().is_empty()
            && !self.override_icon.trim().is_empty();
        let add_bg = if can_add {
            theme.colors.primary
        } else {
            theme.colors.layer2_disabled
        };
        fill_rounded(cr, x, cy, w, add_h, theme.rounding.small as f64, add_bg);
        draw_text(
            cr,
            "Añadir override",
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            if can_add {
                theme.colors.on_primary
            } else {
                theme.colors.on_layer2_disabled
            },
            1.0,
            x + self.s(14.0),
            cy + self.s(11.0),
            Some(w - self.s(28.0)),
            true,
        );
        if can_add {
            self.hits.push(Hit {
                x,
                y: cy,
                w,
                h: add_h,
                action: Action::AddIconOverride,
            });
        }
        cy += add_h + self.s(16.0);

        // --- Textos de la barra ---
        cy = self.draw_section_title(cr, theme, x, cy, w, "Textos de la barra");
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Mostrar la fecha bajo la hora",
            self.config.modules.bar.clock.show_date,
            Action::ToggleClockDate,
        );
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Mostrar el número del espacio",
            self.config.modules.bar.workspaces.always_show_numbers,
            Action::ToggleWorkspaceNumbers,
        );

        cy
    }

    /// A single-line text field. Clicking it focuses it; keystrokes are
    /// appended in the `Key` handler.
    fn draw_text_field(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        placeholder: &str,
        value: &str,
        field: TextField,
    ) -> f64 {
        let h = self.s(40.0);
        let focused = self.focused_field == Some(field);
        let bg = if focused {
            theme.colors.layer2_hover
        } else {
            theme.colors.layer1
        };
        fill_rounded(cr, x, y, w, h, theme.rounding.small as f64, bg);
        if focused {
            stroke_rounded(
                cr,
                x,
                y,
                w,
                h,
                theme.rounding.small as f64,
                2.0,
                theme.colors.primary,
            );
        }
        // A password field shows dots, never the key itself: the panel is
        // often on a shared screen.
        let masked;
        let text = if value.is_empty() {
            placeholder
        } else if field == TextField::WifiPassword {
            masked = "•".repeat(value.chars().count());
            &masked
        } else {
            value
        };
        let alpha = if value.is_empty() { 0.45 } else { 1.0 };
        draw_text(
            cr,
            text,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            alpha,
            x + self.s(12.0),
            y + self.s(11.0),
            Some(w - self.s(24.0)),
            true,
        );
        self.hits.push(Hit {
            x,
            y,
            w,
            h,
            action: Action::FocusField(field),
        });
        y + h + self.s(8.0)
    }

    /// A small section heading inside a page.
    fn draw_section_title(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        title: &str,
    ) -> f64 {
        draw_text(
            cr,
            title,
            &theme.fonts.family.title,
            self.fs(theme.fonts.size.small),
            pango::Weight::Semibold,
            theme.colors.primary,
            1.0,
            x,
            y,
            Some(w),
            true,
        );
        y + self.s(28.0)
    }

    /// Notificaciones.
    fn draw_notifications(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let n = self.config.modules.notifications.clone();

        // Subcategoría: comportamiento general.
        cy = self.draw_section_title(cr, theme, x, cy, w, "General");
        cy = self.draw_toggle(cr, theme, x, cy, w, "Notificaciones activadas", n.enabled, Action::ToggleNotifications);
        cy = self.draw_toggle(cr, theme, x, cy, w, "No molestar", n.do_not_disturb, Action::ToggleDnd);

        // Position: cycles through the six anchors.
        let pos_label = format!("Posición: {}", n.position);
        cy = self.draw_toggle(cr, theme, x, cy, w, &pos_label, true, Action::CycleNotifPosition);

        // Subcategoría: tiempos.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Tiempos");
        // Timeouts.
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Tiempo en pantalla",
            (n.timeout_ms as f32 / 30000.0).clamp(0.0, 1.0),
            Action::SliderNotifTimeout,
        );
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Tiempo mínimo (chat)",
            (n.min_timeout_ms as f32 / 60000.0).clamp(0.0, 1.0),
            Action::SliderNotifMinTimeout,
        );
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Tiempo mínimo Discord",
            (n.discord_min_timeout_ms as f32 / 60000.0).clamp(0.0, 1.0),
            Action::SliderNotifDiscordTimeout,
        );
        cy = self.draw_slider(
            cr, theme, x, cy, w,
            "Máximo visibles",
            (n.max_visible as f32 / 10.0).clamp(0.0, 1.0),
            Action::SliderNotifMaxVisible,
        );

        // Subcategoría: comportamiento.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Comportamiento");
        // Behaviour toggles.
        cy = self.draw_toggle(cr, theme, x, cy, w, "Agrupar por aplicación", n.group_by_app, Action::ToggleNotifGroup);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Mostrar icono de la app", n.show_app_icon, Action::ToggleNotifIcon);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Mostrar acciones", n.show_actions, Action::ToggleNotifActions);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Arrastrar para descartar", n.drag_to_dismiss, Action::ToggleNotifDrag);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Clic central para descartar", n.middle_click_dismiss, Action::ToggleNotifMiddle);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Fondo según urgencia", n.urgency_background, Action::ToggleNotifUrgencyBg);

        cy
    }

    /// Energía.
    fn draw_power(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let cy = y;
        // Live battery state from /sys.
        let mut lines = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
            for e in entries.flatten() {
                let p = e.path();
                if !e.file_name().to_string_lossy().starts_with("BAT") {
                    continue;
                }
                let cap = std::fs::read_to_string(p.join("capacity")).unwrap_or_default();
                let status = std::fs::read_to_string(p.join("status")).unwrap_or_default();
                lines.push(format!("Batería: {}% · {}", cap.trim(), status.trim()));
            }
        }
        if lines.is_empty() {
            lines.push("Sin batería detectada".into());
        }
        let mut yy = cy;
        for line in lines {
            draw_text(cr, &line, &theme.fonts.family.main, self.fs(theme.fonts.size.normal), pango::Weight::Normal, theme.colors.on_layer1, 0.9, x, yy, Some(w), true);
            yy += self.s(24.0);
        }
        yy + self.s(16.0)
    }

    /// Read the current timezone and the keyboard layouts from the system.
    ///
    /// Both are read from the live system, never from a hardcoded list: the
    /// timezone comes from `timedatectl` and the layouts from Hyprland's own
    /// `kb_layout`, so this page works on any machine and follows whatever the
    /// user configured in `~/.config/hypr`.
    fn refresh_system_info(&mut self) {
        self.timezone = std::process::Command::new("timedatectl")
            .args(["show", "--property=Timezone", "--value"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if self.timezones.is_empty() {
            self.timezones = std::process::Command::new("timedatectl")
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
                .unwrap_or_default();
        }
        self.kb_layouts = read_kb_layouts();
    }

    /// Apply a timezone. Needs root, so it goes through `pkexec`: the shell
    /// already runs a polkit agent, so the password dialog appears in-shell.
    fn apply_timezone(&mut self, tz: &str) {
        let ok = std::process::Command::new("pkexec")
            .args(["timedatectl", "set-timezone", tz])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        self.system_status = Some(if ok {
            format!("Zona horaria cambiada a {tz}")
        } else {
            format!("No se pudo cambiar la zona horaria a {tz}")
        });
        self.refresh_system_info();
    }

    /// Write the layout list back to Hyprland and make it take effect.
    ///
    /// `hyprctl keyword input:kb_layout` applies it live; the same value is
    /// written to the user's `~/.config/hypr/custom/keybinds.lua` so it
    /// survives a restart, because this Hyprland runs a Lua config and the
    /// keyword alone is not persisted anywhere.
    fn apply_kb_layouts(&mut self) {
        let joined = self.kb_layouts.join(",");
        let ok = std::process::Command::new("hyprctl")
            .args(["keyword", "input:kb_layout", &joined])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let persisted = persist_kb_layouts(&joined);
        self.system_status = Some(match (ok, persisted) {
            (true, true) => format!("Distribuciones: {joined}"),
            (true, false) => format!("Distribuciones: {joined} (no se pudo guardar en el config)"),
            (false, _) => "Hyprland rechazó el cambio de distribuciones".to_string(),
        });
        self.kb_layouts = read_kb_layouts();
    }

    /// Sistema: zona horaria, distribuciones de teclado y datos del equipo.
    ///
    /// Todo se lee del sistema en vivo: la zona horaria de `timedatectl` y las
    /// distribuciones del propio `input:kb_layout` de Hyprland. No hay ninguna
    /// lista hardcodeada, así que la página funciona en cualquier máquina.
    fn draw_system(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        if self.timezone.is_empty() && self.timezones.is_empty() {
            self.refresh_system_info();
        }

        // ---------------- Zona horaria ----------------
        cy = self.draw_section_title(cr, theme, x, cy, w, "Zona horaria");
        let current = if self.timezone.is_empty() {
            "Desconocida".to_string()
        } else {
            self.timezone.clone()
        };
        draw_text(
            cr,
            &format!("Actual: {current}"),
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer1,
            0.9,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(26.0);

        // 598 zonas son demasiadas para recorrerlas: se buscan.
        cy = self.draw_text_field(
            cr,
            theme,
            x,
            cy,
            w,
            "Buscar zona horaria (p. ej. Guayaquil, Madrid)",
            &self.tz_filter.clone(),
            TextField::TimezoneFilter,
        );

        let needle = self.tz_filter.to_lowercase();
        let matches: Vec<String> = self
            .timezones
            .iter()
            .filter(|tz| needle.is_empty() || tz.to_lowercase().contains(&needle))
            .take(if needle.is_empty() { 8 } else { 24 })
            .cloned()
            .collect();
        if matches.is_empty() {
            draw_text(
                cr,
                "Sin coincidencias",
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.5,
                x,
                cy,
                Some(w),
                true,
            );
            cy += self.s(24.0);
        } else {
            let current_tz = self.timezone.clone();
            for tz in matches {
                let selected = tz == current_tz;
                let label = tz.clone();
                cy = self.draw_button_secondary(
                    cr,
                    theme,
                    x,
                    cy,
                    w,
                    &label,
                    if selected { "check" } else { "public" },
                    true,
                    Action::SetTimezone(tz),
                );
            }
        }
        cy += self.s(8.0);

        // ---------------- Distribuciones de teclado ----------------
        cy = self.draw_section_title(cr, theme, x, cy, w, "Distribuciones de teclado");
        draw_text(
            cr,
            "La primera es la predeterminada. Se aplican en vivo y se guardan en ~/.config/hypr/custom/maple-keyboard.lua",
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.smallest),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.6,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(24.0);

        if self.kb_layouts.is_empty() {
            draw_text(
                cr,
                "No se pudo leer la configuración de teclado de Hyprland",
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.error,
                0.9,
                x,
                cy,
                Some(w),
                true,
            );
            cy += self.s(24.0);
        } else {
            for (i, layout) in self.kb_layouts.clone().iter().enumerate() {
                let label = if i == 0 {
                    format!("{layout}  ·  predeterminada")
                } else {
                    layout.clone()
                };
                let row_h = self.s(44.0);
                let btn_w = self.s(44.0);
                let name_w = w - btn_w * 2.0 - self.s(16.0);
                draw_text(
                    cr,
                    &label,
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.small),
                    if i == 0 {
                        pango::Weight::Semibold
                    } else {
                        pango::Weight::Normal
                    },
                    theme.colors.on_layer1,
                    1.0,
                    x,
                    cy + self.s(12.0),
                    Some(name_w),
                    true,
                );
                if i > 0 {
                    self.draw_button_secondary(
                        cr,
                        theme,
                        x + name_w + self.s(8.0),
                        cy,
                        btn_w,
                        "",
                        "star",
                        true,
                        Action::SetPrimaryLayout(layout.clone()),
                    );
                    self.draw_button_secondary(
                        cr,
                        theme,
                        x + name_w + btn_w + self.s(16.0),
                        cy,
                        btn_w,
                        "",
                        "delete",
                        true,
                        Action::RemoveKeyboardLayout(layout.clone()),
                    );
                }
                cy += row_h + self.s(6.0);
            }
        }

        cy = self.draw_text_field(
            cr,
            theme,
            x,
            cy,
            w,
            "Añadir distribución (us, es, latam, de, fr…)",
            &self.kb_input.clone(),
            TextField::LayoutInput,
        );
        cy = self.draw_button(
            cr,
            theme,
            x,
            cy,
            w,
            "Añadir distribución",
            "add",
            !self.kb_input.trim().is_empty(),
            Action::SubmitLayoutInput,
        );
        cy += self.s(8.0);

        // ---------------- Equipo ----------------
        cy = self.draw_section_title(cr, theme, x, cy, w, "Equipo");
        // Read straight from the system: no cached snapshot, so the page is
        // correct on any machine and after any change.
        let read = |path: &str| {
            std::fs::read_to_string(path)
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let hostname = read("/proc/sys/kernel/hostname");
        let kernel = read("/proc/sys/kernel/osrelease");
        let distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("PRETTY_NAME="))
                    .map(|l| l.trim_start_matches("PRETTY_NAME=").trim_matches('"').to_string())
            })
            .unwrap_or_default();
        let uptime = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
            .map(|secs| {
                let s = secs as u64;
                format!("{}d {}h {}min", s / 86400, (s % 86400) / 3600, (s % 3600) / 60)
            })
            .unwrap_or_default();
        let user = std::env::var("USER").unwrap_or_default();
        let rows: [(&str, String); 5] = [
            ("Equipo", hostname),
            ("Distribución", distro),
            ("Kernel", kernel),
            ("Uptime", uptime),
            ("Usuario", user),
        ];
        for (label, value) in rows {
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.smallest),
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.55,
                x,
                cy,
                Some(self.s(110.0)),
                true,
            );
            draw_text(
                cr,
                &value,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.smallest),
                pango::Weight::Medium,
                theme.colors.on_layer1,
                0.95,
                x + self.s(120.0),
                cy,
                Some(w - self.s(120.0)),
                true,
            );
            cy += self.s(22.0);
        }
        cy += self.s(8.0);

        if let Some(status) = self.system_status.clone() {
            draw_text(
                cr,
                &status,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.smallest),
                pango::Weight::Normal,
                theme.colors.primary,
                0.9,
                x,
                cy,
                Some(w),
                true,
            );
            cy += self.s(22.0);
        }

        cy = self.draw_button_secondary(
            cr,
            theme,
            x,
            cy,
            w,
            "Volver a leer del sistema",
            "refresh",
            true,
            Action::RefreshSystemInfo,
        );
        cy
    }

    /// WiFi: the radio, the hotspot and the available networks.
    fn draw_wifi(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        // Only the fast half: the Bluetooth scan blocks for 4 s and has
        // nothing to do with this page. Reading the combined snapshot here is
        // what made the WiFi switch take seconds to reflect the new state.
        let net = super::netstate::wifi();

        cy = self.draw_toggle(cr, theme, x, cy, w, "WiFi", net.wifi_on, Action::ToggleWifi);

        self.hotspot_active = net.hotspot_on;
        cy = self.draw_toggle(
            cr, theme, x, cy, w,
            "Punto de acceso (hotspot)",
            net.hotspot_on,
            Action::ToggleHotspot,
        );

        // --- Password prompt for the network the user picked ---
        //
        // A secured network cannot be joined without its key: `nmcli dev wifi
        // connect` answers "Se necesitan secretos" and the panel used to
        // swallow that, so tapping a network looked like it did nothing.
        if let Some(ssid) = self.wifi_pending.clone() {
            cy += self.s(6.0);
            cy = self.section_label(cr, theme, x, cy, w, &format!("Contraseña de {ssid}"));
            cy = self.draw_text_field(
                cr,
                theme,
                x,
                cy,
                w,
                "Contraseña de la red",
                &self.wifi_password.clone(),
                TextField::WifiPassword,
            );
            cy = self.draw_button(
                cr,
                theme,
                x,
                cy,
                w,
                "Conectar",
                "wifi",
                !self.wifi_password.is_empty(),
                Action::SubmitWifiPassword,
            );
            cy = self.draw_button_secondary(
                cr,
                theme,
                x,
                cy,
                w,
                "Cancelar",
                "close",
                true,
                Action::CancelWifiPassword,
            );
        }

        // --- Connection status ---
        if let Some(msg) = self.wifi_message.clone() {
            cy += self.s(4.0);
            cy = self.draw_info(cr, theme, x, cy, w, &msg);
        }

        // --- Editor of a saved network ---
        //
        // The gear next to a saved network opens this: DHCP or a fixed
        // address, custom DNS and whether it connects on its own. Saving
        // applies the profile and brings the link up, so the user does not
        // have to go back and tap the network again.
        if let Some(profile) = self.wifi_profile.clone() {
            cy += self.s(6.0);
            cy = self.section_label(cr, theme, x, cy, w, &format!("Ajustes de {}", profile.name));

            cy = self.draw_toggle(
                cr,
                theme,
                x,
                cy,
                w,
                "Conectar automáticamente",
                profile.autoconnect,
                Action::ToggleWifiAutoconnect,
            );
            cy = self.draw_toggle(
                cr,
                theme,
                x,
                cy,
                w,
                "IP manual (desactivado = DHCP)",
                profile.is_manual(),
                Action::ToggleWifiManual,
            );

            if profile.is_manual() {
                cy = self.draw_text_field(
                    cr,
                    theme,
                    x,
                    cy,
                    w,
                    "Dirección (192.168.1.50/24)",
                    &profile.addresses.clone(),
                    TextField::WifiAddress,
                );
                cy = self.draw_text_field(
                    cr,
                    theme,
                    x,
                    cy,
                    w,
                    "Puerta de enlace (192.168.1.1)",
                    &profile.gateway.clone(),
                    TextField::WifiGateway,
                );
            }
            cy = self.draw_text_field(
                cr,
                theme,
                x,
                cy,
                w,
                "DNS (1.1.1.1,8.8.8.8)",
                &profile.dns.clone(),
                TextField::WifiDns,
            );

            cy = self.draw_button(
                cr,
                theme,
                x,
                cy,
                w,
                "Guardar y conectar",
                "wifi",
                true,
                Action::SaveWifiProfile,
            );
            cy = self.draw_button_secondary(
                cr,
                theme,
                x,
                cy,
                w,
                "Olvidar esta red",
                "delete",
                true,
                Action::ForgetWifiProfile,
            );
            cy = self.draw_button_secondary(
                cr,
                theme,
                x,
                cy,
                w,
                "Cerrar",
                "close",
                true,
                Action::CloseWifiProfile,
            );
        }

        if net.wifi_on {
            cy = self.section_label(cr, theme, x, cy, w, "Redes disponibles");
            if net.networks.is_empty() {
                cy = self.draw_info(cr, theme, x, cy, w, "Sin redes detectadas");
            }
            for n in &net.networks {
                let saved = net.known.iter().any(|k| k == &n.ssid);
                cy = self.draw_net_row(
                    cr, theme, x, cy, w,
                    &n.ssid, n.signal, n.secured, n.active,
                    Action::ConnectWifi(n.ssid.clone()),
                    saved,
                );
            }
        }
        cy
    }

    /// Bluetooth: the radio and the devices it can see.
    ///
    /// Mirrors the WiFi page: a scan, then every device found with its signal
    /// strength. It used to list only `devices Paired`, which is empty on a
    /// machine with nothing paired yet — so the page looked broken next to
    /// WiFi, which lists every network it can see.
    fn draw_bluetooth(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let net = super::netstate::bt();

        cy = self.draw_toggle(cr, theme, x, cy, w, "Bluetooth", net.bt_on, Action::ToggleBluetooth);

        if net.bt_on {
            cy = self.section_label(cr, theme, x, cy, w, "Dispositivos");
            if net.bt_devices.is_empty() {
                cy = self.draw_info(
                    cr, theme, x, cy, w,
                    "Sin dispositivos detectados. Acerca uno y vuelve a abrir esta página.",
                );
            }
            for d in &net.bt_devices {
                // Signal strength as a 0..100 percentage, the same scale the
                // WiFi rows use: RSSI -100 dBm is 0 %, -40 dBm is 100 %.
                let signal = d
                    .rssi
                    .map(|r| ((r + 100).clamp(0, 60) * 100 / 60) as u8)
                    .unwrap_or(0);
                // Bluetooth devices have no NetworkManager profile, so no gear.
                cy = self.draw_net_row(
                    cr, theme, x, cy, w, &d.name, signal, false, d.connected,
                    Action::ConnectBt(d.mac.clone()),
                    false,
                );
            }
        }
        cy
    }

    /// Red: the active connections summary.
    fn draw_network(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let net = super::netstate::wifi();

        cy = self.section_label(cr, theme, x, cy, w, "Conexiones activas");
        if net.active_connections.is_empty() {
            cy = self.draw_info(cr, theme, x, cy, w, "Sin conexiones activas");
        }
        for text in &net.active_connections {
            cy = self.draw_info(cr, theme, x, cy, w, text);
        }
        cy
    }

    /// Small section heading.
    fn section_label(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, text: &str) -> f64 {
        draw_text(
            cr,
            text,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.smallest),
            pango::Weight::Bold,
            theme.colors.on_layer1,
            0.55,
            x,
            y,
            Some(w),
            true,
        );
        y + self.s(20.0)
    }

    /// One informational line.
    fn draw_info(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, text: &str) -> f64 {
        draw_text(
            cr,
            text,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.8,
            x,
            y,
            Some(w),
            true,
        );
        y + self.s(22.0)
    }

    /// A clickable network/device row.
    #[allow(clippy::too_many_arguments)]
    fn draw_net_row(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        name: &str,
        signal: u8,
        secured: bool,
        active: bool,
        action: Action,
        saved: bool,
    ) -> f64 {
        let row_h = self.s(44.0);
        let hover = self.hover_for(&action);
        // The active row used to be painted with a full `primary_container`
        // fill, which is a saturated blue: the SSID on top of it was barely
        // readable. A tinted wash of the same colour keeps the "this is the
        // one you are on" cue without drowning the text.
        let bg = if active {
            theme.colors.primary_container.with_alpha(0.35)
        } else {
            self.card_bg(theme, 1)
        };
        fill_rounded(cr, x, y, w, row_h, theme.rounding.small as f64, bg);
        if active {
            // A thin accent bar on the left marks the connected network
            // instead of filling the whole row with colour.
            fill_rounded(
                cr,
                x,
                y + self.s(8.0),
                self.s(3.0),
                row_h - self.s(16.0),
                self.s(1.5),
                theme.colors.primary,
            );
        }
        if hover > 0.002 {
            fill_rounded(
                cr,
                x,
                y,
                w,
                row_h,
                theme.rounding.small as f64,
                self.state_layer(theme, hover),
            );
        }

        let fg = theme.colors.on_layer1;

        // --- Gear for a saved network, on the LEFT with a divider ---
        //
        // Only saved networks have settings to edit: an unsaved one has no
        // profile yet, so a gear there would open an empty editor.
        let mut text_x = x + self.s(36.0);
        if saved {
            let gear_w = self.s(34.0);
            let gear_action = Action::OpenWifiProfile(name.to_string());
            let gear_hover = self.hover_for(&gear_action);
            if gear_hover > 0.002 {
                fill_rounded(
                    cr,
                    x + self.s(4.0),
                    y + self.s(6.0),
                    gear_w - self.s(4.0),
                    row_h - self.s(12.0),
                    theme.rounding.small as f64,
                    self.state_layer(theme, gear_hover),
                );
            }
            draw_icon(
                cr,
                theme,
                "settings",
                self.s(15.0),
                theme.colors.on_layer1,
                0.75,
                x + self.s(4.0) + (gear_w - self.s(4.0)) / 2.0,
                y + row_h / 2.0,
            );
            self.hits.push(Hit {
                x: x + self.s(4.0),
                y,
                w: gear_w - self.s(4.0),
                h: row_h,
                action: gear_action,
            });
            // Section divider between the gear and the network itself.
            fill_rounded(
                cr,
                x + gear_w + self.s(2.0),
                y + self.s(10.0),
                self.s(1.0),
                row_h - self.s(20.0),
                0.5,
                theme.colors.outline_variant.with_alpha(0.5),
            );
            // Leave room for the wifi glyph between the divider and the label:
            // the gear, the divider and the icon must not overlap.
            text_x = x + gear_w + self.s(30.0);
        }

        draw_icon(cr, theme, "wifi", self.s(16.0), fg, 0.9, text_x - self.s(18.0), y + row_h / 2.0);
        draw_text(
            cr,
            name,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            fg,
            1.0,
            text_x,
            y + self.s(12.0),
            Some(w - (text_x - x) - self.s(74.0)),
            true,
        );
        // Signal strength + lock on the right.
        if signal > 0 {
            let txt = format!("{signal}%");
            draw_text(
                cr,
                &txt,
                &theme.fonts.family.numbers,
                self.fs(theme.fonts.size.smallest),
                pango::Weight::Normal,
                fg,
                0.6,
                x + w - self.s(58.0),
                y + self.s(13.0),
                None,
                false,
            );
        }
        if secured {
            draw_icon(cr, theme, "lock", self.s(13.0), fg, 0.6, x + w - self.s(24.0), y + row_h / 2.0);
        }
        // The row's own hit must NOT cover the gear: `hit()` scans the list in
        // reverse, so a full-width row hit registered after the gear's stole
        // every click on it and the gear opened a connection instead of the
        // editor.
        let row_x = if saved { x + self.s(38.0) } else { x };
        self.hits.push(Hit {
            x: row_x,
            y,
            w: w - (row_x - x),
            h: row_h,
            action,
        });
        y + row_h + self.s(4.0)
    }

    /// Actualizaciones.
    fn draw_bar(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        // Subcategoría: apariencia de la barra.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Apariencia");
        cy = self.draw_toggle(cr, theme, x, cy, w, "Fondo de la barra", self.config.modules.bar.show_background, Action::ToggleBarBackground);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Divisores entre zonas", self.config.modules.bar.show_dividers, Action::ToggleDividers);

        // Subcategoría: contenido.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Contenido");
        cy = self.draw_toggle(cr, theme, x, cy, w, "Workspaces", self.config.modules.bar.workspaces.shown > 0, Action::ToggleWorkspaces);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Recursos: CPU", self.config.modules.bar.resources.always_show_cpu, Action::ToggleResourcesCpu);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Recursos: RAM", self.config.modules.bar.resources.always_show_ram, Action::ToggleResourcesRam);
        cy = self.draw_toggle(cr, theme, x, cy, w, "Fecha en el reloj", self.config.modules.bar.clock.show_date, Action::ToggleClockDate);

        // Subcategoría: iconos de estado.
        cy = self.draw_section_title(cr, theme, x, cy, w, "Iconos de estado");
        for id in ["audio", "microphone", "network", "bluetooth", "battery", "kbLayout"] {
            let enabled = self
                .config
                .modules
                .bar
                .status_icons
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.enabled)
                .unwrap_or(true);
            cy = self.draw_toggle(cr, theme, x, cy, w, &format!("Icono: {id}"), enabled, Action::ToggleStatusIcon(id.to_string()));
        }
        cy
    }

    /// Pantalla: monitores, resolución, escala, refresco, rotación y posición.
    ///
    /// Mirrors end4-pC's `MonitorConfigOption` page: a monitor selector, a
    /// visual layout preview and one row per parameter. Every change is applied
    /// live through `hyprctl eval` and persisted in `~/.config/hypr/monitors.lua`.
    fn draw_display(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;

        if self.monitors.is_empty() {
            cy = self.draw_info(
                cr,
                theme,
                x,
                cy,
                w,
                "No se detectaron monitores. Comprueba que Hyprland esté en ejecución.",
            );
            return cy;
        }

        // ---- Monitor selector: one chip per output ----
        cy = self.section_label(cr, theme, x, cy, w, "Monitores");
        let chip_h = self.s(38.0);
        let gap = self.s(8.0);
        let mut chip_x = x;
        for (i, m) in self.monitors.clone().iter().enumerate() {
            let label = m.name.clone();
            let (tw, _) = measure_text(
                &label,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Medium,
            );
            let chip_w = tw + self.s(34.0);
            if chip_x + chip_w > x + w {
                chip_x = x;
                cy += chip_h + gap;
            }
            let selected = i == self.selected_monitor;
            let hover = self.hover_for(&Action::SelectMonitor(i));
            let bg = if selected {
                theme.colors.primary_container
            } else {
                self.card_bg(theme, 2)
            };
            fill_rounded(cr, chip_x, cy, chip_w, chip_h, chip_h / 2.0, bg);
            if hover > 0.002 {
                fill_rounded(
                    cr,
                    chip_x,
                    cy,
                    chip_w,
                    chip_h,
                    chip_h / 2.0,
                    self.state_layer(theme, hover),
                );
            }
            let fg = if selected {
                theme.colors.on_primary_container
            } else {
                theme.colors.on_layer2
            };
            draw_icon(
                cr,
                theme,
                if m.enabled { "monitor" } else { "tv_off" },
                self.s(16.0),
                fg,
                1.0,
                chip_x + self.s(16.0),
                cy + chip_h / 2.0,
            );
            draw_text(
                cr,
                &label,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Medium,
                fg,
                1.0,
                chip_x + self.s(28.0),
                cy + self.s(10.0),
                Some(chip_w - self.s(34.0)),
                true,
            );
            self.hits.push(Hit {
                x: chip_x,
                y: cy,
                w: chip_w,
                h: chip_h,
                action: Action::SelectMonitor(i),
            });
            chip_x += chip_w + gap;
        }
        cy += chip_h + self.s(14.0);

        let Some(m) = self.monitors.get(self.selected_monitor).cloned() else {
            return cy;
        };

        // ---- Layout preview: the monitors drawn to scale ----
        cy = self.draw_monitor_layout(cr, theme, x, cy, w);

        // ---- Presentation mode ----
        cy = self.section_label(cr, theme, x, cy, w, "Modo de presentación");
        let current_mode = super::display::presentation_mode(&self.monitors, self.selected_monitor);
        for mode in [
            super::display::PresentationMode::Extend,
            super::display::PresentationMode::Duplicate,
            super::display::PresentationMode::Single,
        ] {
            let action = Action::SetPresentationMode(mode);
            let selected = current_mode == mode;
            let hover = self.hover_for(&action);
            let row_h = self.s(46.0);
            let bg = if selected {
                theme.colors.primary_container
            } else {
                self.card_bg(theme, 2)
            };
            fill_rounded(cr, x, cy, w, row_h, theme.rounding.small as f64, bg);
            if hover > 0.002 {
                fill_rounded(
                    cr,
                    x,
                    cy,
                    w,
                    row_h,
                    theme.rounding.small as f64,
                    self.state_layer(theme, hover),
                );
            }
            let fg = if selected {
                theme.colors.on_primary_container
            } else {
                theme.colors.on_layer2
            };
            draw_icon(
                cr,
                theme,
                mode.icon(),
                self.s(18.0),
                if selected { theme.colors.primary } else { fg },
                1.0,
                x + self.s(22.0),
                cy + row_h / 2.0,
            );
            draw_text(
                cr,
                mode.label(),
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Medium,
                fg,
                1.0,
                x + self.s(42.0),
                cy + self.s(13.0),
                Some(w - self.s(90.0)),
                true,
            );
            if selected {
                draw_icon(
                    cr,
                    theme,
                    "check_circle",
                    self.s(18.0),
                    theme.colors.primary,
                    1.0,
                    x + w - self.s(22.0),
                    cy + row_h / 2.0,
                );
            }
            self.hits.push(Hit {
                x,
                y: cy,
                w,
                h: row_h,
                action,
            });
            cy += row_h + self.s(6.0);
        }
        if self.monitors.len() > 1 {
            cy = self.draw_info(
                cr,
                theme,
                x,
                cy,
                w,
                match current_mode {
                    super::display::PresentationMode::Extend =>
                        "Cada pantalla tiene su propio espacio. Usa Posición X/Y para organizarlas.",
                    super::display::PresentationMode::Duplicate =>
                        "Las demás pantallas duplican la imagen de la pantalla seleccionada.",
                    super::display::PresentationMode::Single =>
                        "Solo la pantalla seleccionada está activa; las demás se desactivan.",
                    super::display::PresentationMode::Custom =>
                        "Distribución personalizada. Elige un modo para aplicarla a todas las pantallas.",
                },
            );
        }
        cy += self.s(8.0);

        // ---- Selected monitor header ----
        draw_text(
            cr,
            &format!("{} · {}", m.name, m.description),
            &theme.fonts.family.title,
            self.fs(theme.fonts.size.normal),
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            1.0,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(26.0);

        // ---- Enabled ----
        cy = self.draw_toggle(
            cr,
            theme,
            x,
            cy,
            w,
            "Pantalla activada",
            m.enabled,
            Action::ToggleMonitorEnabled,
        );

        if !m.enabled {
            cy = self.draw_info(
                cr,
                theme,
                x,
                cy,
                w,
                "Pantalla desactivada: el resto de ajustes no se aplican.",
            );
            return cy;
        }

        // ---- Resolution & refresh ----
        cy = self.draw_monitor_row(
            cr,
            theme,
            x,
            cy,
            w,
            "aspect_ratio",
            "Resolución y refresco",
            &m.mode_label(),
            Action::CycleMonitorMode,
        );

        // ---- Orientation ----
        cy = self.draw_monitor_row(
            cr,
            theme,
            x,
            cy,
            w,
            super::display::transform_icon(m.transform),
            "Orientación",
            super::display::transform_label(m.transform),
            Action::CycleMonitorTransform,
        );

        // ---- Scale: - / value / + ----
        cy = self.draw_monitor_stepper(
            cr,
            theme,
            x,
            cy,
            w,
            "zoom_in",
            "Escala",
            &format!("{:.2}x", m.scale),
            Action::NudgeMonitorScale(-5),
            Action::NudgeMonitorScale(5),
        );

        // ---- Position X / Y ----
        cy = self.draw_monitor_stepper(
            cr,
            theme,
            x,
            cy,
            w,
            "swap_horiz",
            "Posición X",
            &format!("{} px", m.x),
            Action::NudgeMonitorX(-100),
            Action::NudgeMonitorX(100),
        );
        cy = self.draw_monitor_stepper(
            cr,
            theme,
            x,
            cy,
            w,
            "swap_vert",
            "Posición Y",
            &format!("{} px", m.y),
            Action::NudgeMonitorY(-100),
            Action::NudgeMonitorY(100),
        );

        // ---- Refresh button ----
        cy += self.s(6.0);
        let bw = self.s(230.0);
        let bh = self.s(36.0);
        let hover = self.hover_for(&Action::RefreshMonitors);
        fill_rounded(
            cr,
            x,
            cy,
            bw,
            bh,
            theme.rounding.small as f64,
            theme.colors.primary,
        );
        if hover > 0.002 {
            fill_rounded(
                cr,
                x,
                cy,
                bw,
                bh,
                theme.rounding.small as f64,
                theme.colors.on_primary.with_alpha((0.12 * hover) as f32),
            );
        }
        draw_icon(
            cr,
            theme,
            "refresh",
            self.s(16.0),
            theme.colors.on_primary,
            1.0,
            x + self.s(20.0),
            cy + bh / 2.0,
        );
        draw_text(
            cr,
            "Volver a leer monitores",
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_primary,
            1.0,
            x + self.s(34.0),
            cy + self.s(10.0),
            Some(bw - self.s(44.0)),
            true,
        );
        self.hits.push(Hit {
            x,
            y: cy,
            w: bw,
            h: bh,
            action: Action::RefreshMonitors,
        });
        cy += bh + self.s(12.0);

        cy = self.draw_info(
            cr,
            theme,
            x,
            cy,
            w,
            "Los cambios se aplican al instante y se guardan en ~/.config/hypr/monitors.lua.",
        );
        cy
    }

    /// A labelled row with a value on the right; clicking cycles the value.
    #[allow(clippy::too_many_arguments)]
    fn draw_monitor_row(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        icon: &str,
        label: &str,
        value: &str,
        action: Action,
    ) -> f64 {
        let row_h = self.s(46.0);
        let hover = self.hover_for(&action);
        fill_rounded(cr, x, y, w, row_h, theme.rounding.small as f64, self.card_bg(theme, 2));
        if hover > 0.002 {
            fill_rounded(
                cr,
                x,
                y,
                w,
                row_h,
                theme.rounding.small as f64,
                self.state_layer(theme, hover),
            );
        }
        draw_icon(
            cr,
            theme,
            icon,
            self.s(18.0),
            theme.colors.primary,
            1.0,
            x + self.s(22.0),
            y + row_h / 2.0,
        );
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer2,
            1.0,
            x + self.s(42.0),
            y + self.s(13.0),
            Some(w * 0.5),
            true,
        );
        let (vw, _) = measure_text(
            value,
            &theme.fonts.family.numbers,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
        );
        draw_text(
            cr,
            value,
            &theme.fonts.family.numbers,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer2,
            0.85,
            x + w - vw - self.s(34.0),
            y + self.s(13.0),
            None,
            false,
        );
        draw_icon(
            cr,
            theme,
            "chevron_right",
            self.s(16.0),
            theme.colors.on_layer2,
            0.6,
            x + w - self.s(18.0),
            y + row_h / 2.0,
        );
        self.hits.push(Hit {
            x,
            y,
            w,
            h: row_h,
            action,
        });
        y + row_h + self.s(6.0)
    }

    /// A labelled row with `-` / value / `+` steppers.
    #[allow(clippy::too_many_arguments)]
    fn draw_monitor_stepper(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        icon: &str,
        label: &str,
        value: &str,
        minus: Action,
        plus: Action,
    ) -> f64 {
        let row_h = self.s(46.0);
        fill_rounded(cr, x, y, w, row_h, theme.rounding.small as f64, self.card_bg(theme, 2));
        draw_icon(
            cr,
            theme,
            icon,
            self.s(18.0),
            theme.colors.primary,
            1.0,
            x + self.s(22.0),
            y + row_h / 2.0,
        );
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer2,
            1.0,
            x + self.s(42.0),
            y + self.s(13.0),
            Some(w * 0.45),
            true,
        );

        // Value, centred between the two buttons.
        let btn = self.s(30.0);
        let plus_x = x + w - btn - self.s(8.0);
        let minus_x = plus_x - btn - self.s(4.0);
        let (vw, _) = measure_text(
            value,
            &theme.fonts.family.numbers,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
        );
        draw_text(
            cr,
            value,
            &theme.fonts.family.numbers,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer2,
            0.9,
            minus_x - vw - self.s(8.0),
            y + self.s(13.0),
            None,
            false,
        );

        for (bx, action, glyph) in [
            (minus_x, minus, "remove"),
            (plus_x, plus, "add"),
        ] {
            let hover = self.hover_for(&action);
            let bg = self.card_bg(theme, 3);
            fill_rounded(cr, bx, y + (row_h - btn) / 2.0, btn, btn, btn / 2.0, bg);
            if hover > 0.002 {
                fill_rounded(
                    cr,
                    bx,
                    y + (row_h - btn) / 2.0,
                    btn,
                    btn,
                    btn / 2.0,
                    self.state_layer(theme, hover),
                );
            }
            let fg = theme.colors.on_layer3;
            draw_icon(cr, theme, glyph, self.s(16.0), fg, 1.0, bx + btn / 2.0, y + row_h / 2.0);
            self.hits.push(Hit {
                x: bx,
                y: y + (row_h - btn) / 2.0,
                w: btn,
                h: btn,
                action,
            });
        }
        y + row_h + self.s(6.0)
    }

    /// Draw the monitors to scale, side by side, with the selected one
    /// highlighted. Mirrors end4-pC's `MonitorCanvas`.
    fn draw_monitor_layout(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let monitors = self.monitors.clone();
        if monitors.is_empty() {
            return y;
        }
        let canvas_h = self.s(120.0);
        fill_rounded(
            cr,
            x,
            y,
            w,
            canvas_h,
            theme.rounding.normal as f64,
            self.card_bg(theme, 2),
        );

        // Bounding box of the whole layout, in logical pixels.
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for m in &monitors {
            if !m.enabled {
                continue;
            }
            let (mw, mh) = if m.transform % 2 == 1 {
                (m.height, m.width)
            } else {
                (m.width, m.height)
            };
            min_x = min_x.min(m.x);
            min_y = min_y.min(m.y);
            max_x = max_x.max(m.x + mw as i32);
            max_y = max_y.max(m.y + mh as i32);
        }
        if min_x >= max_x || min_y >= max_y {
            return y + canvas_h + self.s(10.0);
        }
        let total_w = (max_x - min_x) as f64;
        let total_h = (max_y - min_y) as f64;
        let pad = self.s(12.0);
        let scale = ((w - pad * 2.0) / total_w).min((canvas_h - pad * 2.0) / total_h);
        let off_x = x + (w - total_w * scale) / 2.0;
        let off_y = y + (canvas_h - total_h * scale) / 2.0;

        for (i, m) in monitors.iter().enumerate() {
            if !m.enabled {
                continue;
            }
            let (mw, mh) = if m.transform % 2 == 1 {
                (m.height, m.width)
            } else {
                (m.width, m.height)
            };
            let rx = off_x + (m.x - min_x) as f64 * scale;
            let ry = off_y + (m.y - min_y) as f64 * scale;
            let rw = mw as f64 * scale;
            let rh = mh as f64 * scale;
            let selected = i == self.selected_monitor;
            let hover = self.hover_for(&Action::SelectMonitor(i));
            let fill = if selected {
                theme.colors.primary_container
            } else {
                self.card_bg(theme, 3)
            };
            fill_rounded(cr, rx, ry, rw, rh, self.s(4.0), fill);
            if hover > 0.002 {
                fill_rounded(
                    cr,
                    rx,
                    ry,
                    rw,
                    rh,
                    self.s(4.0),
                    self.state_layer(theme, hover),
                );
            }
            stroke_rounded(
                cr,
                rx,
                ry,
                rw,
                rh,
                self.s(4.0),
                if selected { 2.0 } else { 1.0 },
                if selected {
                    theme.colors.primary
                } else {
                    theme.colors.outline_variant
                },
            );
            let fg = if selected {
                theme.colors.on_primary_container
            } else {
                theme.colors.on_layer3
            };
            let (tw, _) = measure_text(
                &m.name,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.smallest),
                pango::Weight::Medium,
            );
            if tw < rw - self.s(6.0) {
                draw_text(
                    cr,
                    &m.name,
                    &theme.fonts.family.main,
                    self.fs(theme.fonts.size.smallest),
                    pango::Weight::Medium,
                    fg,
                    1.0,
                    rx + (rw - tw) / 2.0,
                    ry + rh / 2.0 - self.s(6.0),
                    None,
                    false,
                );
            }
            self.hits.push(Hit {
                x: rx,
                y: ry,
                w: rw,
                h: rh,
                action: Action::SelectMonitor(i),
            });
        }
        y + canvas_h + self.s(10.0)
    }

    fn draw_hyprland(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        // Reload button.
        let bw = self.s(160.0);
        let bh = self.s(36.0);
        fill_rounded(cr, x, cy, bw, bh, theme.rounding.small as f64, theme.colors.primary);
        let (tw, th) = measure_text("Recargar Hyprland", &theme.fonts.family.main, self.fs(theme.fonts.size.small), pango::Weight::Medium);
        draw_text(cr, "Recargar Hyprland", &theme.fonts.family.main, self.fs(theme.fonts.size.small), pango::Weight::Medium, theme.colors.on_primary, 1.0, x + (bw - tw) / 2.0, cy + (bh - th) / 2.0, None, false);
        self.hits.push(Hit { x, y: cy, w: bw, h: bh, action: Action::ReloadHyprland });
        cy += bh + self.s(16.0);

        // Live info from hyprctl, cached: this used to fork twice per frame.
        let version = super::sysprobe::hyprland_version();
        if !version.is_empty() {
            draw_text(cr, &version, &theme.fonts.family.main, self.fs(theme.fonts.size.small), pango::Weight::Normal, theme.colors.on_layer1, 0.8, x, cy, Some(w), true);
            cy += self.s(22.0);
        }
        for line in super::sysprobe::monitor_lines() {
            draw_text(cr, &line, &theme.fonts.family.main, self.fs(theme.fonts.size.small), pango::Weight::Normal, theme.colors.on_layer1, 0.7, x, cy, Some(w), true);
            cy += self.s(20.0);
        }
        cy
    }

    /// Actualizaciones de la shell: git + compilación incremental.
    ///
    /// Antes esta página listaba "componentes" con `installed_version`, que
    /// buscaba `~/.local/share/maple-shell/components/<name>/<name>`. Ese
    /// directorio no existe en una instalación desde git (maple-shell es UN
    /// binario con todos los módulos dentro), así que todo salía "no
    /// instalado" para siempre. Ahora se compara el commit instalado con el de
    /// GitHub y se compila solo lo que cambió.
    ///
    /// La consulta arranca sola al abrir la página: mientras busca se ve un
    /// indicador de espera y NO hay botón, porque todavía no se sabe si hay
    /// algo que actualizar. El botón aparece solo si hay cambios.
    fn draw_shell_updates(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let progress = maple_updater::progress::snapshot();
        let repo = maple_updater::git::repo_dir(self.config.updates.repo_path.as_deref());

        // La consulta se lanza sola la primera vez que se abre la página.
        if !self.shell_checked && !progress.busy() && repo.is_some() {
            self.shell_checked = true;
            self.start_shell_check();
        }

        let checking = progress.checking
            && progress.job == Some(maple_updater::progress::Job::Shell);
        let running = progress.running
            && progress.job == Some(maple_updater::progress::Job::Shell);

        // --- Estado ---
        cy = self.section_label(cr, theme, x, cy, w, "Estado");
        if checking {
            cy = self.draw_spinner(cr, theme, x, cy, w, "Buscando actualizaciones…");
        } else if running {
            cy = self.draw_progress(cr, theme, x, cy, w, &progress);
        } else {
            let status = self.shell_update_status.clone();
            match status {
                Some(text) => cy = self.draw_info(cr, theme, x, cy, w, &text),
                None => {
                    cy = self.draw_info(
                        cr,
                        theme,
                        x,
                        cy,
                        w,
                        "Sin comprobar todavía.",
                    );
                }
            }
            let plan = self.shell_plan.clone();
            if let Some(plan) = plan {
                if !plan.changed_crates.is_empty() {
                    cy = self.draw_info(
                        cr,
                        theme,
                        x,
                        cy,
                        w,
                        &format!("crates afectados: {}", plan.changed_crates.join(", ")),
                    );
                }
            }
        }

        // --- Botón: solo si hay cambios de verdad ---
        let has_updates = self
            .shell_plan
            .as_ref()
            .map(|p| !p.up_to_date())
            .unwrap_or(false);
        if has_updates && !progress.busy() {
            cy += self.s(10.0);
            cy = self.draw_button(
                cr,
                theme,
                x,
                cy,
                w,
                "Actualizar la shell",
                "system_update",
                true,
                Action::ApplyShellUpdates,
            );
        }
        cy
    }

    /// Actualizaciones del sistema: pacman, AUR y Flatpak con un solo botón.
    ///
    /// Igual que la página de la shell: la consulta arranca sola, mientras
    /// busca se ve el indicador de espera y el botón no existe todavía. Solo
    /// aparece cuando hay paquetes pendientes.
    fn draw_system_updates(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        let progress = maple_updater::progress::snapshot();
        let counts = super::sysprobe::system_counts();
        let ready = super::sysprobe::counts_ready();

        let checking = progress.checking
            && progress.job == Some(maple_updater::progress::Job::System);
        let running = progress.running
            && progress.job == Some(maple_updater::progress::Job::System);

        // --- Resumen de paquetes pendientes ---
        cy = self.section_label(cr, theme, x, cy, w, "Paquetes pendientes");
        if !ready || checking {
            cy = self.draw_spinner(cr, theme, x, cy, w, "Buscando actualizaciones…");
        } else {
            cy = self.draw_info(cr, theme, x, cy, w, &format!("pacman: {}", counts.pacman));
            cy = self.draw_info(cr, theme, x, cy, w, &format!("AUR: {}", counts.aur));
            cy = self.draw_info(cr, theme, x, cy, w, &format!("Flatpak: {}", counts.flatpak));
            cy = self.draw_info(
                cr,
                theme,
                x,
                cy,
                w,
                &format!("Total: {} paquetes pendientes", counts.total()),
            );
        }

        // --- Progreso del trabajo en curso ---
        if running {
            cy += self.s(6.0);
            cy = self.draw_progress(cr, theme, x, cy, w, &progress);
        }

        // --- Un solo botón, y solo si hay algo que actualizar ---
        //
        // `busy()` is process-wide and a Qt repair holds the slot too, so the
        // button is gated on a SYSTEM job specifically: a repair running in
        // the background must not hide the update button.
        let system_busy = progress.busy()
            && progress.job == Some(maple_updater::progress::Job::System);
        if ready && !counts.is_empty() && !system_busy {
            cy += self.s(10.0);
            cy = self.draw_button(
                cr,
                theme,
                x,
                cy,
                w,
                "Actualizar el sistema",
                "system_update",
                true,
                Action::ApplySystemUpdates,
            );
        }

        // --- Reparación de Qt: automática, sin botón ---
        //
        // No es una opción para el usuario: si se detectan paquetes de AUR
        // compilados contra un Qt anterior, se recompilan solos. La UI solo
        // avisa de que está trabajando y de que no hay que reiniciar.
        let stale = super::sysprobe::stale_qt_packages();
        let qt_ready = super::sysprobe::qt_ready();
        // Only packages not already rebuilt in this session: a system update
        // bumps qt6-base and makes a new one stale, and that one must be
        // repaired too.
        let pending: Vec<String> = stale
            .iter()
            .filter(|n| !self.qt_repaired.contains(n))
            .cloned()
            .collect();
        if qt_ready && !pending.is_empty() && !progress.busy() {
            self.qt_repaired.extend(pending.iter().cloned());
            self.start_qt_repair();
        }
        let qt_running = progress.running
            && progress.job == Some(maple_updater::progress::Job::QtRepair);
        if qt_running {
            cy += self.s(10.0);
            cy = self.draw_progress(cr, theme, x, cy, w, &progress);
            cy = self.draw_info(
                cr,
                theme,
                x,
                cy,
                w,
                "Reparando paquetes de Qt. No reinicies el equipo hasta que termine.",
            );
        }
        cy
    }

    /// Animated waiting indicator: a small rotating arc plus a label.
    ///
    /// Used while a check is in flight, when there is nothing to offer yet.
    fn draw_spinner(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
    ) -> f64 {
        let r = self.s(8.0);
        let cx = x + r;
        let cy_center = y + self.s(10.0);
        // The angle comes from the wall clock, so the arc turns without the
        // panel having to keep its own animation state.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64 / 1000.0)
            .unwrap_or(0.0);
        let start = (t * 4.0) % std::f64::consts::TAU;
        cr.new_sub_path();
        cr.arc(cx, cy_center, r, start, start + 1.6);
        cr.set_source_rgba(
            theme.colors.primary.r as f64,
            theme.colors.primary.g as f64,
            theme.colors.primary.b as f64,
            1.0,
        );
        cr.set_line_width(self.s(2.0));
        cr.stroke().ok();
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer1,
            0.85,
            x + r * 2.0 + self.s(10.0),
            y,
            Some(w - r * 2.0 - self.s(10.0)),
            true,
        );
        y + self.s(28.0)
    }

    /// Progress bar + phase label for a running (or finished) update job.
    fn draw_progress(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        progress: &maple_updater::progress::Progress,
    ) -> f64 {
        let mut cy = y;
        let label = if progress.running {
            format!("{} · {:.0}%", progress.phase, progress.fraction * 100.0)
        } else {
            progress.phase.clone()
        };
        let color = if progress.failed {
            theme.colors.error
        } else {
            theme.colors.primary
        };
        draw_text(
            cr,
            &label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            color,
            1.0,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(22.0);
        let bar_h = self.s(8.0);
        fill_rounded(cr, x, cy, w, bar_h, bar_h / 2.0, self.card_bg(theme, 2));
        let frac = progress.fraction.clamp(0.0, 1.0) as f64;
        if frac > 0.0 {
            fill_rounded(cr, x, cy, w * frac, bar_h, bar_h / 2.0, color);
        }
        cy += bar_h + self.s(8.0);
        if !progress.detail.is_empty() {
            cy = self.draw_info(cr, theme, x, cy, w, &progress.detail);
        }
        if let Some(result) = &progress.result {
            cy = self.draw_info(cr, theme, x, cy, w, result);
        }
        cy
    }

    /// A full-width action button. Disabled buttons are painted muted and do
    /// not register a hit, so a click on them does nothing.
    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        icon: &str,
        enabled: bool,
        action: Action,
    ) -> f64 {
        self.draw_button_styled(cr, theme, x, y, w, label, icon, enabled, action, true)
    }

    /// Secondary button: outlined instead of filled, so a dialog has ONE
    /// primary action. Painting "Cancelar" with the primary colour made it
    /// look like the thing to press.
    #[allow(clippy::too_many_arguments)]
    fn draw_button_secondary(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        icon: &str,
        enabled: bool,
        action: Action,
    ) -> f64 {
        self.draw_button_styled(cr, theme, x, y, w, label, icon, enabled, action, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button_styled(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        icon: &str,
        enabled: bool,
        action: Action,
        primary: bool,
    ) -> f64 {
        let h = self.s(44.0);
        let hover = if enabled { self.hover_for(&action) } else { 0.0 };
        let bg = if !primary {
            if hover > 0.002 {
                theme.colors.layer2_hover
            } else {
                self.card_bg(theme, 2)
            }
        } else if !enabled {
            theme.colors.layer2_disabled
        } else if hover > 0.002 {
            theme.colors.primary_hover
        } else {
            theme.colors.primary
        };
        fill_rounded(cr, x, y, w, h, theme.rounding.small as f64, bg);
        if !primary {
            stroke_rounded(
                cr,
                x,
                y,
                w,
                h,
                theme.rounding.small as f64,
                1.0,
                theme.colors.outline_variant,
            );
        }
        let fg = if !primary {
            theme.colors.on_layer2
        } else if enabled {
            theme.colors.on_primary
        } else {
            theme.colors.on_layer2_disabled
        };
        draw_icon(cr, theme, icon, self.s(18.0), fg, 1.0, x + self.s(24.0), y + h / 2.0);
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.normal),
            pango::Weight::Medium,
            fg,
            1.0,
            x + self.s(44.0),
            y + self.s(11.0),
            Some(w - self.s(60.0)),
            true,
        );
        if enabled {
            self.hits.push(Hit { x, y, w, h, action });
        }
        y + h + self.s(8.0)
    }

    fn draw_about(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let mut cy = y;
        draw_text(cr, "maple-shell", &theme.fonts.family.title, self.fs(theme.fonts.size.huge), pango::Weight::Bold, theme.colors.primary, 1.0, x, cy, Some(w), true);
        cy += self.s(30.0);
        draw_text(
            cr,
            &format!("Versión {}", env!("CARGO_PKG_VERSION")),
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.small),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            0.7,
            x,
            cy,
            Some(w),
            true,
        );
        cy += self.s(26.0);

        // Real system information, read live.
        let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "?".into());
        let distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("PRETTY_NAME="))
                    .map(|l| l.trim_start_matches("PRETTY_NAME=").trim_matches('"').to_string())
            })
            .unwrap_or_else(|| "Linux".into());
        let kernel = std::fs::read_to_string("/proc/version")
            .ok()
            .and_then(|s| s.split_whitespace().nth(2).map(String::from))
            .unwrap_or_default();
        let uptime = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .map(|f| f as u64)
            .unwrap_or(0);
        let user = std::env::var("USER").unwrap_or_default();
        let hypr = super::sysprobe::hyprland_version();

        let rows: [(&str, &str, String); 7] = [
            ("person", "Usuario", format!("{user}@{hostname}")),
            ("computer", "Sistema", distro),
            ("memory", "Kernel", kernel),
            ("schedule", "Encendido", format!("{}d {}h", uptime / 86400, (uptime % 86400) / 3600)),
            ("select_window_2", "Compositor", hypr),
            ("widgets", "Módulos", format!("{} módulos · {} providers", crate::MODULE_COUNT, maple_providers::PROVIDER_COUNT)),
            ("memory", "Render", "wl_shm + cairo/pango (sin Qt ni QML)".into()),
        ];
        for (icon, label, value) in rows {
            let row_h = self.s(40.0);
            fill_rounded(cr, x, cy, w, row_h, theme.rounding.small as f64, self.card_bg(theme, 2));
            draw_icon(cr, theme, icon, self.s(17.0), theme.colors.primary, 0.9, x + self.s(20.0), cy + row_h / 2.0);
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Medium,
                theme.colors.on_layer2,
                0.7,
                x + self.s(38.0),
                cy + self.s(11.0),
                Some(w * 0.3),
                true,
            );
            draw_text(
                cr,
                &value,
                &theme.fonts.family.main,
                self.fs(theme.fonts.size.small),
                pango::Weight::Normal,
                theme.colors.on_layer2,
                1.0,
                x + w * 0.34,
                cy + self.s(11.0),
                Some(w * 0.62),
                true,
            );
            cy += row_h + self.s(4.0);
        }
        cy + self.s(12.0)
    }

    /// Draw the visual colour picker: SV square, hue strip, hex field and
    /// preset swatches. Recorded rects are used for click/drag handling.
    fn draw_picker(&mut self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64) -> f64 {
        let Some(key) = self.picker_key.clone() else { return y };
        let mut cy = y;

        // Header: token name + current hex.
        let hex = hsv_to_hex(self.picker_h, self.picker_s, self.picker_v);
        draw_text(
            cr,
            &format!("Color: {key}"),
            &theme.fonts.family.title,
            self.fs(theme.fonts.size.normal),
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            1.0,
            x,
            cy,
            Some(w * 0.5),
            true,
        );
        // Hex field (opaque, monospace).
        let hw = self.s(96.0);
        let hh = self.s(28.0);
        let hx = x + w - hw - self.s(36.0);
        fill_rounded(cr, hx, cy - self.s(4.0), hw, hh, theme.rounding.small as f64, self.card_bg(theme, 2));
        draw_text(
            cr,
            &hex,
            &theme.fonts.family.monospace,
            self.fs(theme.fonts.size.small),
            pango::Weight::Bold,
            theme.colors.on_layer2,
            1.0,
            hx + self.s(10.0),
            cy + self.s(4.0),
            Some(hw - self.s(20.0)),
            false,
        );
        // Close button.
        let cw = self.s(24.0);
        fill_rounded(cr, x + w - cw, cy - self.s(4.0), cw, cw, cw / 2.0, self.card_bg(theme, 2));
        draw_icon(cr, theme, "close", self.s(14.0), theme.colors.on_layer2, 1.0, x + w - cw / 2.0, cy - self.s(4.0) + cw / 2.0);
        self.hits.push(Hit { x: x + w - cw, y: cy - self.s(4.0), w: cw, h: cw, action: Action::PickerClose });
        cy += hh + self.s(10.0);

        // SV square: white->hue horizontally, transparent->black vertically.
        let sq = w.min(self.s(260.0));
        let sq_h = sq * 0.62;
        self.draw_sv_square(cr, theme, x, cy, sq, sq_h);
        self.picker_sv = Some((x, cy, sq, sq_h));
        // Register the square as a hit target. Without this the picker stored
        // its geometry but never exposed it to `hit()`, so a press on the
        // square matched nothing and the colour could not be dragged at all.
        self.hits.push(Hit {
            x,
            y: cy,
            w: sq,
            h: sq_h,
            action: Action::PickerSv,
        });

        // Marker on the SV square.
        let mx = x + self.picker_s as f64 * sq;
        let my = cy + (1.0 - self.picker_v as f64) * sq_h;
        cr.new_sub_path();
        cr.arc(mx, my, self.s(6.0), 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        cr.set_line_width(2.0);
        cr.stroke().ok();
        cr.new_sub_path();
        cr.arc(mx, my, self.s(6.0) + 1.5, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.8);
        cr.set_line_width(1.0);
        cr.stroke().ok();

        // Hue strip to the right of the square.
        let hx2 = x + sq + self.s(16.0);
        let hw2 = self.s(22.0);
        let steps = 36;
        for i in 0..steps {
            let t = i as f64 / steps as f64;
            let rr = maple_theme::Rgba::from_hex(&hsv_to_hex((t * 360.0) as f32, 1.0, 1.0)).unwrap_or_default();
            fill_rounded(cr, hx2, cy + t * sq_h, hw2, sq_h / steps as f64 + 1.5, 0.0, rr);
        }
        self.picker_hue = Some((hx2, cy, hw2, sq_h));
        // Same for the hue strip: it needs a hit rect to be draggable.
        self.hits.push(Hit {
            x: hx2 - self.s(3.0),
            y: cy,
            w: hw2 + self.s(6.0),
            h: sq_h,
            action: Action::PickerHue,
        });
        let hy = cy + (self.picker_h as f64 / 360.0) * sq_h;
        fill_rounded(cr, hx2 - self.s(3.0), hy - self.s(2.0), hw2 + self.s(6.0), self.s(4.0), self.s(2.0), theme.colors.on_surface);
        cy += sq_h + self.s(12.0);

        // Preset swatches.
        const PRESETS: [&str; 10] = [
            "#B1C5FF", "#E0BBDD", "#B5CCBA", "#FFB4AB", "#FFD8E4",
            "#C0C6DC", "#8D6D8C", "#6076AC", "#FFFFFF", "#000000",
        ];
        let sw = self.s(26.0);
        let gap = self.s(8.0);
        let mut sx = x;
        for preset in PRESETS {
            let color = maple_theme::Rgba::from_hex(preset).unwrap_or_default();
            fill_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, color);
            stroke_rounded(cr, sx, cy, sw, sw, theme.rounding.small as f64, 1.0, theme.colors.outline_variant);
            self.hits.push(Hit { x: sx, y: cy, w: sw, h: sw, action: Action::PickerPreset(preset.to_string()) });
            sx += sw + gap;
        }
        cy + sw + self.s(12.0)
    }

    /// SV square: hue on the horizontal axis, lightness on the vertical.
    fn draw_sv_square(&self, cr: &Context, theme: &Theme, x: f64, y: f64, w: f64, h: f64) {
        let pure = maple_theme::Rgba::from_hex(&hsv_to_hex(self.picker_h, 1.0, 1.0)).unwrap_or_default();
        // Vertical black gradient on top of the pure hue.
        let grad = pangocairo::cairo::LinearGradient::new(0.0, y, 0.0, y + h);
        grad.add_color_stop_rgba(0.0, pure.r as f64, pure.g as f64, pure.b as f64, 1.0);
        grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
        cr.rectangle(x, y, w, h);
        cr.set_source(&grad).ok();
        cr.fill().ok();
        // Horizontal white gradient.
        let grad2 = pangocairo::cairo::LinearGradient::new(x, 0.0, x + w, 0.0);
        grad2.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
        grad2.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        cr.rectangle(x, y, w, h);
        cr.set_source(&grad2).ok();
        cr.fill().ok();
        stroke_rounded(cr, x, y, w, h, 0.0, 1.0, theme.colors.outline_variant);
    }

    // -- widgets ------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        value: bool,
        action: Action,
    ) -> f64 {
        // Hover: a subtle row highlight behind the label and the switch,
        // faded in/out by the animation instead of snapping.
        let hover = self.hover_for(&action);
        let press = self.press_for(&action);
        if hover > 0.002 {
            fill_rounded(
                cr,
                x - self.s(8.0),
                y - self.s(2.0),
                w + self.s(16.0),
                self.s(40.0),
                theme.rounding.small as f64,
                theme.colors.layer2_hover.with_alpha(hover as f32),
            );
        }
        if press > 0.002 {
            // Press pulse: a brighter overlay that fades out on its own.
            fill_rounded(
                cr,
                x - self.s(8.0),
                y - self.s(2.0),
                w + self.s(16.0),
                self.s(40.0),
                theme.rounding.small as f64,
                theme.colors.primary.with_alpha((0.10 * press) as f32),
            );
        }
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.normal),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            1.0,
            x,
            y + self.s(6.0),
            Some(w - self.s(70.0)),
            true,
        );
        let sw_w = self.s(48.0);
        let sw_h = self.s(26.0);
        let sx = x + w - sw_w;
        let sy = y + self.s(2.0);
        let bg = if value { theme.colors.primary } else { self.card_bg(theme, 2) };
        fill_rounded(cr, sx, sy, sw_w, sw_h, sw_h / 2.0, bg);
        let knob = self.s(20.0);
        let kx = if value { sx + sw_w - knob - self.s(3.0) } else { sx + self.s(3.0) };
        fill_rounded(cr, kx, sy + self.s(3.0), knob, knob, knob / 2.0, theme.colors.on_primary);
        // Whole row is the target, not just the switch: clicking the label
        // must toggle it too (Android behaviour). The rect is exactly the row
        // this control occupies: extending it past the row made it overlap the
        // slider drawn right below, and `hit()` (which scans in reverse) then
        // picked the slider for presses on the toggle's bottom edge.
        self.hits.push(Hit {
            x: x - self.s(8.0),
            y,
            w: w + self.s(16.0),
            h: self.s(44.0),
            action,
        });
        y + self.s(44.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_slider(
        &mut self,
        cr: &Context,
        theme: &Theme,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        value: f32,
        action: Action,
    ) -> f64 {
        // Inset the control so it does not run edge to edge: a slider that
        // spans the whole content width reads as a divider, not a control.
        let inset = self.s(28.0);
        let x = x + inset;
        let w = (w - inset * 2.0).max(self.s(120.0));
        let v = value.clamp(0.0, 1.0);
        // Same full-row hover as the toggles: the highlight has to cover the
        // whole row, not just the label, or the pointer feedback looks broken.
        // Faded by the animation instead of snapping.
        let hover = self.hover_for(&action);
        let press = self.press_for(&action);
        if hover > 0.002 {
            fill_rounded(
                cr,
                x - self.s(8.0),
                y - self.s(4.0),
                w + self.s(16.0),
                self.s(46.0),
                theme.rounding.small as f64,
                theme.colors.layer2_hover.with_alpha(hover as f32),
            );
        }
        if press > 0.002 {
            fill_rounded(
                cr,
                x - self.s(8.0),
                y - self.s(4.0),
                w + self.s(16.0),
                self.s(46.0),
                theme.rounding.small as f64,
                theme.colors.primary.with_alpha((0.10 * press) as f32),
            );
        }
        draw_text(
            cr,
            label,
            &theme.fonts.family.main,
            self.fs(theme.fonts.size.normal),
            pango::Weight::Normal,
            theme.colors.on_layer1,
            1.0,
            x,
            y,
            Some(w - self.s(80.0)),
            true,
        );
        // Show the real value, not the normalized slider position: a scale of
        // 1.0 sits at 33% of the track but must read "1.00x".
        let display = match action {
            Action::SliderRounding
            | Action::SliderSizes
            | Action::SliderFonts => format!("{:.2}x", 0.5 + v * 1.5),
            Action::SliderAnimation => format!("{:.2}x", v * 2.0),
            _ => format!("{:.0}%", v * 100.0),
        };
        let (pw, _) = measure_text(&display, &theme.fonts.family.numbers, self.fs(theme.fonts.size.small), pango::Weight::Medium);
        draw_text(
            cr,
            &display,
            &theme.fonts.family.numbers,
            self.fs(theme.fonts.size.small),
            pango::Weight::Medium,
            theme.colors.on_layer1,
            0.8,
            x + w - pw,
            y + self.s(2.0),
            None,
            false,
        );
        let track_y = y + self.s(30.0);
        // The track thickens smoothly with the hover instead of jumping from
        // 8 to 10 px, and the knob grows with it.
        let track_h = self.s(8.0) + self.s(2.0) * hover;
        fill_rounded(cr, x, track_y, w, track_h, track_h / 2.0, self.card_bg(theme, 2));
        fill_rounded(cr, x, track_y, w * v as f64, track_h, track_h / 2.0, theme.colors.primary);
        let knob = self.s(18.0) + self.s(2.0) * hover;
        let kx = x + w * v as f64 - knob / 2.0;
        fill_rounded(cr, kx, track_y + track_h / 2.0 - knob / 2.0, knob, knob, knob / 2.0, theme.colors.primary);
        // The whole row is clickable (label + value + track), not just the
        // 26px track: clicking the label must move the slider too. The rect is
        // exactly this row so it never overlaps the control above or below.
        self.hits.push(Hit {
            x: x - self.s(8.0),
            y,
            w: w + self.s(16.0),
            h: self.s(62.0),
            action: action.clone(),
        });
        self.tracks.insert(format!("{action:?}"), (x, w));
        y + self.s(62.0)
    }
}

#[cfg(test)]
mod system_page_tests {
    use super::*;

    fn ctx(w: i32, h: i32) -> (pangocairo::cairo::ImageSurface, Context) {
        let surf = pangocairo::cairo::ImageSurface::create(
            pangocairo::cairo::Format::ARgb32,
            w,
            h,
        )
        .expect("image surface");
        let cr = Context::new(&surf).expect("cairo context");
        (surf, cr)
    }

    /// The System page must render without panicking and must register the
    /// timezone and keyboard-layout controls as clickable hits.
    #[test]
    fn system_page_draws_and_registers_hits() {
        let mut s = Settings::new();
        s.page = Page::System;
        s.refresh_system_info();
        let theme = Theme::default();
        let (_surf, cr) = ctx(900, 1200);
        let before = s.hits.len();
        let end = s.draw_system(&cr, &theme, 20.0, 20.0, 700.0);
        assert!(end > 20.0, "the page must consume vertical space");
        assert!(
            s.hits.len() > before,
            "the page must register clickable controls"
        );
        // The timezone filter and the layout input are both focusable fields.
        let has_tz_field = s
            .hits
            .iter()
            .any(|h| matches!(h.action, Action::FocusField(TextField::TimezoneFilter)));
        let has_layout_field = s
            .hits
            .iter()
            .any(|h| matches!(h.action, Action::FocusField(TextField::LayoutInput)));
        assert!(has_tz_field, "the timezone filter must be focusable");
        assert!(has_layout_field, "the layout input must be focusable");
    }

    /// The timezone list is read from the system, never hardcoded.
    #[test]
    fn timezones_come_from_the_system() {
        let mut s = Settings::new();
        s.refresh_system_info();
        assert!(
            !s.timezones.is_empty(),
            "timedatectl must provide the timezone list"
        );
        assert!(
            s.timezones.iter().any(|tz| tz.contains('/')),
            "timezones look like Area/City"
        );
        assert!(
            !s.timezone.is_empty(),
            "the current timezone must be detected"
        );
    }

    /// The keyboard layouts come from Hyprland, not from a constant.
    #[test]
    fn keyboard_layouts_come_from_hyprland() {
        let layouts = read_kb_layouts();
        // On a machine without Hyprland this is empty; when it is present it
        // must be a real list of codes.
        for l in &layouts {
            assert!(!l.is_empty(), "a layout code cannot be empty");
            assert!(!l.contains(','), "codes are split, not joined: {l}");
        }
    }

    /// Filtering the timezone list narrows it down.
    #[test]
    fn timezone_filter_narrows_the_list() {
        let mut s = Settings::new();
        s.refresh_system_info();
        let total = s.timezones.len();
        s.tz_filter = "Guayaquil".into();
        let needle = s.tz_filter.to_lowercase();
        let matches = s
            .timezones
            .iter()
            .filter(|tz| tz.to_lowercase().contains(&needle))
            .count();
        assert!(matches > 0, "Guayaquil must exist in the tz database");
        assert!(matches < total, "the filter must narrow the list");
    }
}
