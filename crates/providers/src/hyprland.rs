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

/// Publish the window list (class + workspace) so the bar can render app icons
/// per workspace, plus which monitors own a fullscreen window.
///
/// `hyprland.fullscreen` carries two things:
///   * `active`   — some focused window is fullscreen (popups hide on this).
///   * `monitors` — names of the outputs that currently show a fullscreen
///                  window. Multi-output modules (bar, sidedock, corners) hide
///                  ONLY on those screens: a game on HDMI-A-1 must not blank
///                  the bar on the laptop panel.
fn publish_clients(client: &mut Option<Client>) {
    let Ok(out) = Command::new("hyprctl").args(["clients", "-j"]).output() else { return };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
    let Some(arr) = v.as_array() else { return };

    // Monitor index -> output name. `clients -j` reports `monitor` as an index
    // into the `monitors -j` array, not as a name.
    let monitor_names: Vec<String> = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|m| {
            m.as_array().map(|a| {
                a.iter()
                    .map(|x| x["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
        })
        .unwrap_or_default();

    // Which window is focused RIGHT NOW. `fullscreen` must describe the
    // focused window only: a fullscreen game sitting on another workspace used
    // to keep the whole shell hidden after switching away from it, because any
    // fullscreen window anywhere set the flag.
    let focused_address = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["address"].as_str().map(|s| s.to_string()));

    let mut windows = Vec::new();
    let mut fullscreen = false;
    let mut fullscreen_monitors: Vec<String> = Vec::new();
    for c in arr {
        let class = c["class"].as_str().unwrap_or("").to_string();
        let ws = c["workspace"]["id"].as_i64().unwrap_or(0);
        let title = c["title"].as_str().unwrap_or("").to_string();
        let fs = c["fullscreen"].as_i64().unwrap_or(0) != 0
            || c["fullscreenClient"].as_i64().unwrap_or(0) != 0;
        // Only the focused window can hide the shell.
        let is_focused = focused_address
            .as_deref()
            .map(|a| c["address"].as_str() == Some(a))
            .unwrap_or(false);
        if fs && is_focused {
            fullscreen = true;
        }
        // Per-monitor: ANY fullscreen window blanks the shell on its own
        // screen, focused or not. That is what makes a game on the TV leave
        // the laptop panel usable.
        if fs {
            let idx = c["monitor"].as_i64().unwrap_or(-1);
            if let Some(name) = usize::try_from(idx).ok().and_then(|i| monitor_names.get(i)) {
                if !name.is_empty() && !fullscreen_monitors.contains(name) {
                    fullscreen_monitors.push(name.clone());
                }
            }
        }
        windows.push(serde_json::json!({
            "class": class,
            "workspace": ws,
            "title": title,
            "fullscreen": fs,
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
