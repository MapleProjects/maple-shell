//! `maple-providers` — background state collectors that publish to the IPC bus.
//!
//! One provider per domain (hyprland, clock, resources, audio, network,
//! bluetooth, battery). UI modules subscribe to the topics they need instead of
//! polling the system themselves.

pub mod audio;
pub mod battery;
pub mod brightness;
pub mod clipboard;
pub mod bluetooth;
pub mod clock;
pub mod hyprland;
pub mod idle;
pub mod keyboard;
pub mod localtime;
pub mod media;
pub mod network;
pub mod notifications;
pub mod resources;
pub mod system;
pub mod tray;
pub mod updates;
pub mod weather;

use anyhow::Result;
use maple_ipc::{Client, Message};

/// Number of state providers shipped with maple-shell.
pub const PROVIDER_COUNT: usize = 17;

/// Publish a message on the bus, reconnecting if the socket dropped.
pub fn publish(client: &mut Option<Client>, topic: &str, payload: serde_json::Value) {
    if client.is_none() {
        *client = Client::connect_default().ok();
    }
    if let Some(c) = client.as_mut() {
        if c.publish(&Message::new(topic, payload)).is_err() {
            *client = None;
        }
    }
}

/// Run all providers in background threads. Returns immediately.
pub fn spawn_all() -> Result<()> {
    let providers: Vec<(&str, fn())> = vec![
        ("provider-hyprland", hyprland::run),
        ("provider-clock", clock::run),
        ("provider-resources", resources::run),
        ("provider-audio", audio::run),
        ("provider-network", network::run),
        ("provider-bluetooth", bluetooth::run),
        ("provider-battery", battery::run),
        ("provider-weather", weather::run),
        ("provider-updates", updates::run),
        ("provider-notifications", notifications::run),
        ("provider-media", media::run_provider),
        ("provider-brightness", brightness::run),
        ("provider-clipboard", clipboard::run),
        ("provider-keyboard", keyboard::run),
        ("provider-idle", idle::run),
        ("provider-system", system::run),
        ("provider-tray", tray::run),
    ];
    for (name, f) in providers {
        std::thread::Builder::new().name(name.into()).spawn(f)?;
    }
    Ok(())
}
