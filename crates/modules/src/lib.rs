//! `maple-modules` — the UI modules of maple-shell.
//!
//! Every module implements [`maple_core::Module`] and paints exclusively with
//! [`maple_theme::Theme`] tokens, so the centralized `personalization` section
//! (colors, transparency, rounding, sizes, fonts, animation) applies uniformly
//! to the whole shell.

pub mod bar;
pub mod bgcache;
pub mod calendar;
pub mod polkit;
pub mod resources;
pub mod corners;
pub mod background;
pub mod display;
pub mod netstate;
pub mod sysprobe;
pub mod dock;
pub mod launcher;
pub mod lock;
pub mod media;
pub mod notifications;
pub mod osd;
pub mod overview;
pub mod pam;
pub mod session;
pub mod settings;
pub mod sidedock;
pub mod wallpaper;
pub mod wifi;
pub mod wifi_profile;

/// Number of UI modules shipped with maple-shell (shown in the About page).
pub const MODULE_COUNT: usize = 16;

/// Shared helper: resolve the theme from the config file, falling back to the
/// default theme if the config cannot be read.
pub fn load_theme() -> maple_theme::Theme {
    maple_config::Config::load()
        .map(|c| c.theme())
        .unwrap_or_default()
}

/// Shared helper: resolve the full config, falling back to defaults.
pub fn load_config() -> maple_config::Config {
    maple_config::Config::load().unwrap_or_default()
}
