//! XKB provider: active keyboard layout from Hyprland.
//! Publishes `keyboard.state` with `{layout, variant}`.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn active_layout() -> Option<(String, String)> {
    let out = Command::new("hyprctl").args(["devices", "-j"]).output().ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let kb = v["keyboards"].as_array()?.first()?;
    let layout = kb["layout"].as_str().unwrap_or("us").to_string();
    let active = kb["active_layout_index"].as_u64().unwrap_or(0) as usize;
    // `layout` is a comma-separated list; pick the active one.
    let current = layout
        .split(',')
        .nth(active)
        .unwrap_or("us")
        .trim()
        .to_string();
    Some((current, layout))
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let mut last = String::new();
    loop {
        if let Some((current, all)) = active_layout() {
            if current != last {
                last = current.clone();
                publish(
                    &mut client,
                    "keyboard.state",
                    serde_json::json!({
                        "layout": current,
                        "available": all,
                    }),
                );
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
