//! Hyprland provider: reads the compositor event socket (`socket2.sock`) and
//! publishes `hyprland.*` topics. Also does an initial `hyprctl` snapshot so
//! modules have state immediately after startup.

use crate::publish;
use maple_ipc::Client;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;

/// Locate the Hyprland event socket (`$XDG_RUNTIME_DIR/hypr/<instance>/.socket2.sock`).
pub fn event_socket_path() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let hypr_dir = PathBuf::from(runtime).join("hypr");
    let entries = std::fs::read_dir(&hypr_dir).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(".socket2.sock");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

/// Read and publish the complete monitor list.
///
/// Kept separate from the other state: a hotplug event must update the whole
/// list, not just forward the event name, or late UI subscribers never learn
/// which outputs were added or removed.
fn publish_monitors(client: &mut Option<Client>) {
    // Include disabled outputs: a connected HDMI with disabled=true must stay
    // visible in Settings so the user can switch it back on.
    if let Ok(out) = Command::new("hyprctl").args(["monitors", "all", "-j"]).output() {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            publish(client, "hyprland.monitors", v);
        }
    }
}

/// Publish an initial snapshot of workspaces, active window and monitors.
fn publish_snapshot(client: &mut Option<Client>) {
    if let Ok(out) = Command::new("hyprctl").args(["workspaces", "-j"]).output() {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            publish(client, "hyprland.workspaces", v);
        }
    }
    if let Ok(out) = Command::new("hyprctl").args(["activewindow", "-j"]).output() {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            publish(client, "hyprland.activewindow", v);
        }
    }
    publish_monitors(client);
    publish_active_workspace(client);
    publish_clients(client);
}

/// Publish the focused workspace id. `hyprctl activewindow` reports an empty
/// workspace when the focused workspace has no windows, so the bar needs this
/// separate topic to highlight empty workspaces correctly.
fn publish_active_workspace(client: &mut Option<Client>) {
    let Ok(out) = Command::new("hyprctl").args(["activeworkspace", "-j"]).output() else { return };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
    let id = v["id"].as_i64().unwrap_or(0);
    publish(client, "hyprland.activeworkspace", serde_json::json!({ "id": id }));
}

/// Pure core of the fullscreen decision: given `hyprctl clients -j`, `hyprctl
/// monitors -j` and the focused window address, return `(active, monitors)`
/// for the `hyprland.fullscreen` topic.
///
/// A window only counts when it is on what its monitor is showing RIGHT NOW.
/// A fullscreen game on workspace 1 keeps existing (and keeps `fullscreen: 2`)
/// after switching to workspace 2, but it is no longer on screen, so it must
/// not keep the shell hidden.
fn fullscreen_state(
    clients: &[serde_json::Value],
    monitors: &[serde_json::Value],
    focused: Option<&str>,
) -> (bool, Vec<String>) {
    let monitor_names: Vec<String> = monitors
        .iter()
        .map(|m| m["name"].as_str().unwrap_or("").to_string())
        .collect();
    let mut active = false;
    let mut fullscreen_monitors: Vec<String> = Vec::new();
    for c in clients {
        // `fullscreen` is Hyprland's eFullscreenMode bitmask: 1 = maximized
        // (keeps the bar and the gaps), 2 = real fullscreen (covers the whole
        // screen). Only the real one may hide the shell; testing `!= 0` hid it
        // for a merely maximized window.
        let fs = (c["fullscreen"].as_i64().unwrap_or(0) & 2) != 0;
        if !fs {
            continue;
        }
        // Unmapped windows and windows parked on a hidden special workspace
        // are not on screen either.
        if !c["mapped"].as_bool().unwrap_or(true) || c["hidden"].as_bool().unwrap_or(false) {
            continue;
        }
        let name = usize::try_from(c["monitor"].as_i64().unwrap_or(-1))
            .ok()
            .and_then(|i| monitor_names.get(i))
            .cloned()
            .unwrap_or_default();
        let Some(m) = monitors.iter().find(|m| m["name"].as_str() == Some(name.as_str())) else {
            continue;
        };
        let ws = c["workspace"]["id"].as_i64().unwrap_or(0);
        let special = c["workspace"]["type"].as_str() == Some("special");
        let active_ws = m["activeWorkspace"]["id"].as_i64().unwrap_or(0);
        let special_ws = m["specialWorkspace"]["id"].as_i64().unwrap_or(0);
        // The window must be on the workspace its monitor is displaying: the
        // active one, or the special one while it is open (it floats over the
        // active workspace and is visible too).
        let on_screen = ws == active_ws || (special && special_ws != 0 && ws == special_ws);
        if !on_screen {
            continue;
        }
        if focused == c["address"].as_str() {
            active = true;
        }
        if !name.is_empty() && !fullscreen_monitors.contains(&name) {
            fullscreen_monitors.push(name);
        }
    }
    (active, fullscreen_monitors)
}

/// Publish the window list (class + workspace) so the bar can render app icons
/// per workspace, plus which monitors own a fullscreen window.
///
/// `hyprland.fullscreen` carries two things:
///   * `active`   — the focused window is fullscreen (popups hide on this).
///   * `monitors` — names of the outputs whose VISIBLE workspace currently
///                  shows a fullscreen window. Multi-output modules (bar,
///                  sidedock) hide ONLY on those screens: a game on HDMI-A-1
///                  must not blank the bar on the laptop panel, and a game on
///                  workspace 1 must not blank the bar after switching to
///                  workspace 2 on the same screen.
fn publish_clients(client: &mut Option<Client>) {
    let Ok(out) = Command::new("hyprctl").args(["clients", "-j"]).output() else { return };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
    let Some(arr) = v.as_array() else { return };

    // Monitor index -> output name, plus the workspace each output is showing
    // right now. `clients -j` reports `monitor` as an index into the
    // `monitors -j` array, not as a name.
    let monitors: Vec<serde_json::Value> = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|m| m.as_array().cloned())
        .unwrap_or_default();
    let monitor_names: Vec<String> = monitors
        .iter()
        .map(|x| x["name"].as_str().unwrap_or("").to_string())
        .collect();

    // Which window is focused RIGHT NOW. `active` must describe the focused
    // window only: a fullscreen game sitting on another workspace used to keep
    // the whole shell hidden after switching away from it.
    let focused_address = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["address"].as_str().map(|s| s.to_string()));

    let (fullscreen, fullscreen_monitors) =
        fullscreen_state(arr, &monitors, focused_address.as_deref());

    let mut windows = Vec::new();
    for c in arr {
        let class = c["class"].as_str().unwrap_or("").to_string();
        let ws = c["workspace"]["id"].as_i64().unwrap_or(0);
        let title = c["title"].as_str().unwrap_or("").to_string();
        let fs = (c["fullscreen"].as_i64().unwrap_or(0) & 2) != 0;
        windows.push(serde_json::json!({
            "class": class,
            "workspace": ws,
            "title": title,
            "fullscreen": fs,
            // Output name the window lives on. The bar draws one surface per
            // screen and must list only the workspaces of its own output, so
            // the name travels with every window instead of being resolved
            // again per frame.
            "monitor": usize::try_from(c["monitor"].as_i64().unwrap_or(-1))
                .ok()
                .and_then(|i| monitor_names.get(i))
                .cloned()
                .unwrap_or_default(),
            // Area is what end4-pC uses to pick the workspace's dominant
            // window (`biggestWindowForWorkspace`): the icon shown on a
            // workspace is the app with the largest window, not the last one.
            "width": c["size"][0].as_i64().unwrap_or(0),
            "height": c["size"][1].as_i64().unwrap_or(0),
            // Lower focusHistoryID = more recently focused (0 is current).
            "focus": c["focusHistoryID"].as_i64().unwrap_or(i64::MAX),
            "mapped": c["mapped"].as_bool().unwrap_or(true),
            "hidden": c["hidden"].as_bool().unwrap_or(false),
        }));
    }
    publish(client, "hyprland.clients", serde_json::json!(windows));
    publish(
        client,
        "hyprland.fullscreen",
        serde_json::json!({ "active": fullscreen, "monitors": fullscreen_monitors }),
    );
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    publish_snapshot(&mut client);

    let Some(sock) = event_socket_path() else {
        // No Hyprland socket: keep the thread alive but idle.
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    };

    // Periodic re-publish on its OWN thread. Doing it inside the event loop
    // meant it only ran when an event arrived, so a quiet desktop (or a
    // fullscreen game swallowing events) never refreshed the state and the
    // shell stayed hidden after switching workspaces.
    //
    // It re-publishes the WHOLE snapshot, not only `clients`: a module that
    // starts after the initial snapshot (or restarts) would otherwise never
    // receive `hyprland.workspaces` / `hyprland.activeworkspace` until the next
    // workspace event, leaving the bar with an empty workspace list.
    {
        std::thread::spawn(move || {
            // Its own bus connection: `Client` is not `Clone`.
            let mut ticker: Option<Client> = Client::connect_default().ok();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3));
                publish_snapshot(&mut ticker);
            }
        });
    }

    loop {
        match UnixStream::connect(&sock) {
            Ok(stream) => {
                let reader = BufReader::new(stream);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    handle_event(&mut client, &line);
                }
            }
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn handle_event(client: &mut Option<Client>, line: &str) {
    let mut parts = line.splitn(3, ">>");
    let event = parts.next().unwrap_or("");
    let data = parts.next().unwrap_or("");
    let payload = serde_json::json!({ "event": event, "data": data });

    match event {
        "workspace" | "workspacev2" | "createworkspace" | "destroyworkspace"
        | "moveworkspace" | "renameworkspace" => {
            publish(client, "hyprland.workspace_event", payload);
            if let Ok(out) = Command::new("hyprctl").args(["workspaces", "-j"]).output() {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    publish(client, "hyprland.workspaces", v);
                }
            }
            publish_active_workspace(client);
            publish_clients(client);
        }
        "activewindow" | "activewindowv2" | "windowtitle" | "windowtitlev2" => {
            publish(client, "hyprland.window_event", payload);
            if let Ok(out) = Command::new("hyprctl").args(["activewindow", "-j"]).output() {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    publish(client, "hyprland.activewindow", v);
                }
            }
            publish_clients(client);
        }
        "openwindow" | "closewindow" | "movewindow" | "movewindowv2" | "fullscreen" => {
            publish(client, "hyprland.window_event", payload);
            publish_clients(client);
        }
        "monitoradded" | "monitoraddedv2" | "monitorremoved" | "monitorremovedv2" => {
            publish(client, "hyprland.monitor_event", payload);
            // The socket event can arrive while the DRM output is still being
            // configured. Publish immediately and once more shortly after so
            // the settings page gets the final name, mode and enabled state.
            publish_monitors(client);
            let mut delayed: Option<Client> = Client::connect_default().ok();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(250));
                publish_monitors(&mut delayed);
            });
            publish_clients(client);
        }
        _ => {
            publish(client, "hyprland.event", payload);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn monitor(name: &str, active_ws: i64, special_ws: i64) -> serde_json::Value {
        json!({
            "name": name,
            "activeWorkspace": { "id": active_ws, "type": "normal" },
            "specialWorkspace": { "id": special_ws, "type": if special_ws == 0 { "" } else { "special" } },
        })
    }

    fn client(
        address: &str,
        monitor: i64,
        ws: i64,
        ws_type: &str,
        fullscreen: i64,
    ) -> serde_json::Value {
        json!({
            "address": address,
            "class": "game",
            "monitor": monitor,
            "workspace": { "id": ws, "type": ws_type },
            "fullscreen": fullscreen,
            "mapped": true,
            "hidden": false,
        })
    }

    /// THE BUG: a fullscreen game on workspace 1 kept the shell hidden after
    /// switching to workspace 2 on the same monitor, because the window still
    /// exists and is still fullscreen — it is just not on screen anymore.
    #[test]
    fn fullscreen_on_a_hidden_workspace_does_not_hide_the_shell() {
        let monitors = vec![monitor("eDP-1", 2, 0)];
        let clients = vec![client("0x1", 0, 1, "normal", 2)];
        let (active, monitors_fs) = fullscreen_state(&clients, &monitors, Some("0x2"));
        assert!(!active, "the focused window is not the fullscreen one");
        assert!(
            monitors_fs.is_empty(),
            "workspace 2 is showing: the shell must be visible, got {monitors_fs:?}"
        );
    }

    /// While the game's own workspace IS the visible one, the shell hides.
    #[test]
    fn fullscreen_on_the_visible_workspace_hides_the_shell() {
        let monitors = vec![monitor("eDP-1", 1, 0)];
        let clients = vec![client("0x1", 0, 1, "normal", 2)];
        let (active, monitors_fs) = fullscreen_state(&clients, &monitors, Some("0x1"));
        assert!(active, "the focused window is fullscreen");
        assert_eq!(monitors_fs, vec!["eDP-1".to_string()]);
    }

    /// `fullscreen: 1` is Hyprland's "maximized" mode: it keeps the gaps and
    /// the bar, so it must not hide the shell.
    #[test]
    fn maximized_is_not_fullscreen() {
        let monitors = vec![monitor("eDP-1", 1, 0)];
        let clients = vec![client("0x1", 0, 1, "normal", 1)];
        let (active, monitors_fs) = fullscreen_state(&clients, &monitors, Some("0x1"));
        assert!(!active, "maximized keeps the bar");
        assert!(monitors_fs.is_empty(), "maximized must not hide the shell");
    }

    /// A game on the TV must not blank the bar on the laptop panel.
    #[test]
    fn fullscreen_is_per_monitor() {
        let monitors = vec![monitor("eDP-1", 2, 0), monitor("HDMI-A-1", 11, 0)];
        let clients = vec![client("0x1", 1, 11, "normal", 2)];
        let (_, monitors_fs) = fullscreen_state(&clients, &monitors, Some("0x2"));
        assert_eq!(monitors_fs, vec!["HDMI-A-1".to_string()]);
    }

    /// A fullscreen window on an OPEN special workspace is visible, so it
    /// hides the shell; on a closed one it is not.
    #[test]
    fn special_workspace_only_counts_while_open() {
        let clients = vec![client("0x1", 0, -99, "special", 2)];
        let open = vec![monitor("eDP-1", 2, -99)];
        let (_, monitors_fs) = fullscreen_state(&clients, &open, Some("0x1"));
        assert_eq!(monitors_fs, vec!["eDP-1".to_string()]);

        let closed = vec![monitor("eDP-1", 2, 0)];
        let (_, monitors_fs) = fullscreen_state(&clients, &closed, Some("0x1"));
        assert!(monitors_fs.is_empty(), "a closed special workspace is not on screen");
    }

    /// Unmapped windows and windows parked on a hidden special workspace are
    /// not on screen either.
    #[test]
    fn unmapped_and_hidden_windows_do_not_count() {
        let monitors = vec![monitor("eDP-1", 1, 0)];
        let mut unmapped = client("0x1", 0, 1, "normal", 2);
        unmapped["mapped"] = json!(false);
        let (_, monitors_fs) = fullscreen_state(&[unmapped], &monitors, Some("0x1"));
        assert!(monitors_fs.is_empty(), "an unmapped window is not on screen");

        let mut hidden = client("0x2", 0, 1, "normal", 2);
        hidden["hidden"] = json!(true);
        let (_, monitors_fs) = fullscreen_state(&[hidden], &monitors, Some("0x2"));
        assert!(monitors_fs.is_empty(), "a hidden window is not on screen");
    }
}
