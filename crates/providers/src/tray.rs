//! Tray provider: discovers StatusNotifierItems on the session bus and
//! publishes `tray.state` with the registered items.
//!
//! Implements the `org.kde.StatusNotifierWatcher` service so applications
//! register their tray icons with maple-shell instead of a missing host.

use crate::publish;
use maple_ipc::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::interface;
use zbus::object_server::SignalEmitter;

/// A registered tray item.
#[derive(Debug, Clone)]
pub struct TrayItem {
    pub service: String,
    pub path: String,
    pub title: String,
    pub icon: String,
}

#[derive(Default)]
pub struct TrayState {
    pub items: Vec<TrayItem>,
    pub client: Option<Client>,
}

/// Read `Title` and `IconName` from a StatusNotifierItem over D-Bus.
///
/// `IconName` is a themed icon name; `IconPixmap` (raw ARGB) is the fallback
/// some apps use instead. We only take the name: the bar resolves it through
/// the same icon lookup as application icons.
fn query_item_metadata(service: &str, path: &str) -> (String, String) {
    // `gdbus` prints a clean `(<'value'>,)` line, unlike dbus-send.
    let read = |prop: &str| -> String {
        let out = std::process::Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                service,
                "--object-path",
                path,
                "--method",
                "org.freedesktop.DBus.Properties.Get",
                "org.kde.StatusNotifierItem",
                prop,
            ])
            .output();
        let Ok(out) = out else { return String::new() };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        // Output looks like: (<'Discord'>,)
        text.split('\'')
            .nth(1)
            .unwrap_or("")
            .to_string()
    };
    let title = read("Title");
    let mut icon = read("IconName");
    // Many apps (Discord, qBittorrent) ship no themed icon name and only an
    // `IconPixmap` (raw ARGB32). Dump it to a PNG the bar can load.
    if icon.is_empty() {
        if let Some(path) = read_icon_pixmap(service, path) {
            icon = path;
        }
    }
    (title, icon)
}

/// Convert an item's `IconPixmap` property into a PNG on disk.
///
/// The property is `a(iiay)`: width, height, then ARGB32 bytes in network
/// order. `gdbus` prints it as a nested array, which is painful to parse, so
/// the conversion is delegated to a tiny Python one-liner that writes the PNG
/// and prints its path. Returns `None` when the item has no pixmap.
fn read_icon_pixmap(service: &str, path: &str) -> Option<String> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("maple-shell/tray");
    std::fs::create_dir_all(&dir).ok()?;
    let out_path = dir.join(format!(
        "{}.png",
        service.replace([':', '.'], "_")
    ));
    if out_path.exists() {
        return Some(out_path.to_string_lossy().to_string());
    }

    let script = r#"
import subprocess, sys, struct, zlib
svc, path, out = sys.argv[1], sys.argv[2], sys.argv[3]
r = subprocess.run(["gdbus","call","--session","--dest",svc,"--object-path",path,
    "--method","org.freedesktop.DBus.Properties.Get",
    "org.kde.StatusNotifierItem","IconPixmap"], capture_output=True, text=True)
txt = r.stdout
import re
nums = [int(n) for n in re.findall(r"\b(\d+)\b", txt)]
if len(nums) < 3:
    sys.exit(1)
w, h = nums[0], nums[1]
data = bytes(nums[2:])
if len(data) < w*h*4:
    sys.exit(1)
# ARGB32 network order -> RGBA rows
rows = []
for y in range(h):
    row = bytearray(b"\x00")
    for x in range(w):
        i = (y*w + x)*4
        a, rr, gg, bb = data[i], data[i+1], data[i+2], data[i+3]
        row += bytes((rr, gg, bb, a))
    rows.append(bytes(row))
raw = b"".join(rows)
def chunk(t, d):
    c = struct.pack(">I", len(d)) + t + d
    return c + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(raw, 9))
png += chunk(b"IEND", b"")
open(out, "wb").write(png)
"#;
    let status = std::process::Command::new("python3")
        .args(["-c", script, service, path, &out_path.to_string_lossy()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    if status.success() && out_path.exists() {
        Some(out_path.to_string_lossy().to_string())
    } else {
        None
    }
}

struct StatusNotifierWatcher {
    state: Arc<Mutex<TrayState>>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl StatusNotifierWatcher {
    /// Called by applications to register their tray icon.
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let (svc, path) = match service.split_once('/') {
            Some((s, p)) => (s.to_string(), format!("/{p}")),
            None => (service.clone(), "/StatusNotifierItem".to_string()),
        };

        // Scope the guard so it is dropped before the `.await` below: a
        // std::sync::MutexGuard is not Send and would make the future non-Send.
        {
            let mut state = self.state.lock().unwrap();
            if state.items.iter().any(|i| i.service == svc && i.path == path) {
                return Ok(());
            }
            // Ask the item for its icon and title over D-Bus. Without this the
            // tray published empty icons and the bar had nothing to draw.
            let (title, icon) = query_item_metadata(&svc, &path);
            state.items.push(TrayItem {
                service: svc.clone(),
                path: path.clone(),
                title: if title.is_empty() { svc.clone() } else { title },
                icon,
            });

            let payload = serde_json::json!({
                "count": state.items.len(),
                "items": state.items.iter().map(|i| serde_json::json!({
                    "service": i.service,
                    "path": i.path,
                    "title": i.title,
                    "icon": i.icon,
                })).collect::<Vec<_>>(),
            });
            publish(&mut state.client, "tray.state", payload);
        }

        let _ = Self::status_notifier_item_registered(&emitter, &service).await;
        Ok(())
    }

    async fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    async fn registered_status_notifier_items(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state
            .items
            .iter()
            .map(|i| format!("{}{}", i.service, i.path))
            .collect()
    }

    #[zbus(property)]
    async fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;
}

/// Run the tray watcher. Blocks the calling thread.
pub fn run() {
    let state = Arc::new(Mutex::new(TrayState {
        client: Client::connect_default().ok(),
        ..Default::default()
    }));

    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("[provider-tray] tokio runtime: {e}");
            return;
        }
    };

    runtime.block_on(async move {
        let watcher = StatusNotifierWatcher { state: state.clone() };
        let builder = zbus::connection::Builder::session()
            .name("org.kde.StatusNotifierWatcher")
            .serve_at("/StatusNotifierWatcher", watcher);

        match builder.build().await {
            Ok(_conn) => {
                eprintln!("[provider-tray] serving org.kde.StatusNotifierWatcher");
                // Publish an empty snapshot so modules know the host is up.
                {
                    let mut s = state.lock().unwrap();
                    publish(
                        &mut s.client,
                        "tray.state",
                        serde_json::json!({ "count": 0, "items": [] }),
                    );
                }
                std::future::pending::<()>().await;
            }
            Err(e) => eprintln!("[provider-tray] build: {e}"),
        }
    });
}

/// Snapshot of the current tray items (used by tests and the dock).
pub fn snapshot(state: &Arc<Mutex<TrayState>>) -> HashMap<String, String> {
    state
        .lock()
        .unwrap()
        .items
        .iter()
        .map(|i| (i.service.clone(), i.title.clone()))
        .collect()
}

/// Keep the unused import warning away while the module grows.
#[allow(dead_code)]
fn _keep(_: Duration) {}
