//! Tray provider: discovers StatusNotifierItems on the session bus and
//! publishes `tray.state` with the registered items.
//!
//! Implements the `org.kde.StatusNotifierWatcher` service so applications
//! register their tray icons with maple-shell instead of a missing host.
//!
//! Everything is read over D-Bus with zbus. The previous implementation shelled
//! out to `gdbus` and parsed its text output with a Python one-liner, which is
//! why no icon ever reached the bar: `gdbus` prints byte arrays as
//! `[byte 0x89, 0x50, …]` and the parser only matched decimal numbers, so every
//! `IconPixmap` conversion failed and the items that only ship a pixmap (OBS,
//! Chrome, ZapFast, most Electron/Qt apps) ended up with an empty icon.

use crate::publish;
use maple_ipc::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::interface;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::OwnedObjectPath;

/// A registered tray item.
#[derive(Debug, Clone, Default)]
pub struct TrayItem {
    pub service: String,
    pub path: String,
    pub title: String,
    /// Themed icon name from `IconName` (may be empty).
    pub icon: String,
    /// Absolute path of the PNG rendered from `IconPixmap` (may be empty).
    pub pixmap: String,
    /// True when the pixmap is a single-colour glyph (white/black on
    /// transparent): the bar tints it with the theme colour instead of
    /// painting it verbatim, which would vanish on a light background.
    pub mono: bool,
    pub id: String,
    pub status: String,
    /// Object path of the item's `com.canonical.dbusmenu` menu, if it has one.
    pub menu: String,
    /// PID of the process that owns the item's bus name.
    pub pid: i32,
}

#[derive(Default)]
pub struct TrayState {
    pub items: Vec<TrayItem>,
    pub client: Option<Client>,
}

/// Proxy for the remote `org.kde.StatusNotifierItem` interface.
///
/// Typed properties instead of hand-parsed text: `IconPixmap` is `a(iiay)` and
/// deserialises straight into `Vec<(i32, i32, Vec<u8>)>`.
#[zbus::proxy(interface = "org.kde.StatusNotifierItem")]
trait StatusNotifierItem {
    #[zbus(property)]
    fn icon_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn icon_pixmap(&self) -> zbus::Result<Vec<(i32, i32, Vec<u8>)>>;
    #[zbus(property)]
    fn attention_icon_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> zbus::Result<Vec<(i32, i32, Vec<u8>)>>;
    #[zbus(property)]
    fn title(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn status(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn menu(&self) -> zbus::Result<OwnedObjectPath>;
    fn activate(&self, x: i32, y: i32) -> zbus::Result<()>;
}

/// Directory where `IconPixmap` PNGs are cached.
fn pixmap_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("maple-shell/tray")
}

/// Render an ARGB32 pixmap (network byte order) to a PNG on disk.
///
/// The file name carries a hash of the pixels, so an app that changes its icon
/// gets a new path and the bar's icon cache cannot serve the stale one.
fn write_pixmap_png(service: &str, w: i32, h: i32, data: &[u8]) -> Option<(String, bool)> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    if data.len() < w * h * 4 {
        return None;
    }
    // A glyph that is one flat colour (white or black) is a symbolic icon
    // shipped as a pixmap: the bar must tint it or it disappears on a light
    // background.
    let mut opaque = 0usize;
    let mut light = 0usize;
    let mut dark = 0usize;
    for px in data[..w * h * 4].chunks_exact(4) {
        let (a, r, g, b) = (px[0], px[1], px[2], px[3]);
        if a < 40 {
            continue;
        }
        opaque += 1;
        if r >= 200 && g >= 200 && b >= 200 {
            light += 1;
        } else if r <= 60 && g <= 60 && b <= 60 {
            dark += 1;
        }
    }
    let mono = opaque > 0 && (light * 100 / opaque >= 92 || dark * 100 / opaque >= 92);
    let dir = pixmap_dir();
    std::fs::create_dir_all(&dir).ok()?;

    // FNV-1a over the pixels: cheap, stable, and enough to key the cache.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &data[..w * h * 4] {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    let stem = format!(
        "{}-{:016x}",
        service.replace([':', '.', '/'], "_"),
        hash
    );
    let out_path = dir.join(format!("{stem}.png"));
    if out_path.exists() {
        return Some((out_path.to_string_lossy().to_string(), mono));
    }

    // Cairo's ARgb32 is native-endian BGRA with premultiplied alpha; the SNI
    // pixmap is A,R,G,B in network order with straight alpha.
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    {
        let stride = surface.stride() as usize;
        let mut buf = surface.data().ok()?;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let a = data[i] as u32;
                let r = data[i + 1] as u32;
                let g = data[i + 2] as u32;
                let b = data[i + 3] as u32;
                let o = y * stride + x * 4;
                buf[o] = ((b * a + 127) / 255) as u8;
                buf[o + 1] = ((g * a + 127) / 255) as u8;
                buf[o + 2] = ((r * a + 127) / 255) as u8;
                buf[o + 3] = a as u8;
            }
        }
    }
    let mut file = std::fs::File::create(&out_path).ok()?;
    surface.write_to_png(&mut file).ok()?;

    // Drop the previous renders of this same item so the runtime dir does not
    // grow with one file per icon change.
    let prefix = format!("{}-", service.replace([':', '.', '/'], "_"));
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(&prefix) && e.path() != out_path {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Some((out_path.to_string_lossy().to_string(), mono))
}

/// Read every property of an item and merge it into the published state.
///
/// Called at registration time and again from the maintenance loop: apps
/// routinely register BEFORE they export their icon, so a single read at
/// registration left most items with an empty icon forever.
async fn refresh_item(
    state: &Arc<Mutex<TrayState>>,
    conn: &zbus::Connection,
    service: &str,
    path: &str,
) -> bool {
    let proxy = match StatusNotifierItemProxy::builder(conn)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .destination(service.to_string())
        .path(path.to_string())
        .build()
        .await
    {
        Ok(p) => p,
        Err(_) => return false,
    };

    let title = proxy.title().await.unwrap_or_default();
    let id = proxy.id().await.unwrap_or_default();
    let status = proxy.status().await.unwrap_or_default();
    let menu = proxy
        .menu()
        .await
        .map(|p| p.to_string())
        .unwrap_or_default();
    let mut icon = proxy.icon_name().await.unwrap_or_default();
    let mut pixmap = String::new();
    let mut mono = false;
    if let Ok(list) = proxy.icon_pixmap().await {
        if let Some((w, h, data)) = list
            .into_iter()
            .max_by_key(|(w, h, _)| (*w as i64) * (*h as i64))
        {
            if let Some((path, m)) = write_pixmap_png(service, w, h, &data) {
                pixmap = path;
                mono = m;
            }
        }
    }
    // Attention icon: shown while the app asks for attention (a new message).
    if icon.is_empty() && pixmap.is_empty() {
        icon = proxy.attention_icon_name().await.unwrap_or_default();
        if icon.is_empty() {
            if let Ok(list) = proxy.attention_icon_pixmap().await {
                if let Some((w, h, data)) = list
                    .into_iter()
                    .max_by_key(|(w, h, _)| (*w as i64) * (*h as i64))
                {
                    if let Some((path, m)) = write_pixmap_png(service, w, h, &data) {
                        pixmap = path;
                        mono = m;
                    }
                }
            }
        }
    }

    let pid = match zbus::fdo::DBusProxy::new(conn).await {
        Ok(dbus) => match zbus::names::BusName::try_from(service) {
            Ok(bus) => dbus
                .get_connection_unix_process_id(bus)
                .await
                .map(|p| p as i32)
                .unwrap_or(0),
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    // Display name: the item's Title, else its Id, else the process name of
    // the bus owner. Chrome/Vivaldi register with an empty Title and an Id like
    // `chrome_status_icon_1`, which read as ":1.203" in the tray panel.
    let display = if !title.is_empty() {
        title.clone()
    } else if !id.is_empty() {
        id.clone()
    } else if pid > 0 {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };

    let mut s = state.lock().unwrap();
    let Some(item) = s
        .items
        .iter_mut()
        .find(|i| i.service == service && i.path == path)
    else {
        return false;
    };
    let changed = item.title != display
        || item.icon != icon
        || item.pixmap != pixmap
        || item.mono != mono
        || item.id != id
        || item.status != status
        || item.menu != menu
        || item.pid != pid;
    if changed {
        if !display.is_empty() {
            item.title = display;
        }
        item.icon = icon;
        item.pixmap = pixmap;
        item.mono = mono;
        item.id = id;
        item.status = status;
        item.menu = menu;
        if pid > 0 {
            item.pid = pid;
        }
    }
    changed
}

/// Publish the current item list on the bus.
fn publish_state(state: &Arc<Mutex<TrayState>>) {
    let mut s = state.lock().unwrap();
    let payload = serde_json::json!({
        "count": s.items.len(),
        "items": s.items.iter().map(|i| serde_json::json!({
            "service": i.service,
            "path": i.path,
            "title": i.title,
            "icon": i.icon,
            "pixmap": i.pixmap,
            "mono": i.mono,
            "id": i.id,
            "status": i.status,
            "menu": i.menu,
            "pid": i.pid,
        })).collect::<Vec<_>>(),
    });
    publish(&mut s.client, "tray.state", payload);
}

struct StatusNotifierWatcher {
    state: Arc<Mutex<TrayState>>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl StatusNotifierWatcher {
    /// Called by applications to register their tray icon.
    ///
    /// `service` is either `busname/objectpath`, a bare bus name, or an object
    /// path only (Steam and the ayatana items do this): in the last two cases
    /// the item's bus name is the caller's unique name.
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = header
            .sender()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let (svc, path) = if let Some((s, p)) = service.split_once('/') {
            let svc = if s.is_empty() { sender.clone() } else { s.to_string() };
            (svc, format!("/{p}"))
        } else if service.starts_with('/') {
            (sender.clone(), service.clone())
        } else if service.is_empty() {
            (sender.clone(), "/StatusNotifierItem".to_string())
        } else {
            (service.clone(), "/StatusNotifierItem".to_string())
        };
        if svc.is_empty() {
            return Ok(());
        }

        let is_new = {
            let mut state = self.state.lock().unwrap();
            if state.items.iter().any(|i| i.service == svc && i.path == path) {
                false
            } else {
                state.items.push(TrayItem {
                    service: svc.clone(),
                    path: path.clone(),
                    ..Default::default()
                });
                true
            }
        };
        if is_new {
            publish_state(&self.state);
        }

        // Read the metadata off the interface handler: the item may not have
        // exported its properties yet, and the maintenance loop retries.
        let state = self.state.clone();
        let conn = conn.clone();
        let (svc2, path2) = (svc.clone(), path.clone());
        tokio::spawn(async move {
            if refresh_item(&state, &conn, &svc2, &path2).await {
                publish_state(&state);
            }
        });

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

/// Adopt items that registered with a previous watcher instance.
///
/// Apps only call `RegisterStatusNotifierItem` when the watcher appears; after
/// a shell restart most of them never re-register, so the tray came back empty
/// until every app was restarted. Scanning the bus for the standard
/// `org.kde.StatusNotifierItem-<pid>-<n>` names recovers them.
async fn adopt_existing(conn: &zbus::Connection, state: &Arc<Mutex<TrayState>>) {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return;
    };
    let Ok(names) = dbus.list_names().await else {
        return;
    };
    for name in names {
        let name = name.to_string();
        if !name.starts_with("org.kde.StatusNotifierItem-") {
            continue;
        }
        let path = "/StatusNotifierItem".to_string();
        let is_new = {
            let mut s = state.lock().unwrap();
            if s.items.iter().any(|i| i.service == name && i.path == path) {
                false
            } else {
                s.items.push(TrayItem {
                    service: name.clone(),
                    path: path.clone(),
                    ..Default::default()
                });
                true
            }
        };
        if is_new {
            refresh_item(state, conn, &name, &path).await;
        }
    }
    publish_state(state);
}

/// Keep the item list honest: drop items whose bus name vanished and retry the
/// metadata of items that still have no icon.
async fn maintain(state: Arc<Mutex<TrayState>>, conn: zbus::Connection) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            continue;
        };
        let snapshot: Vec<(String, String, bool)> = {
            let s = state.lock().unwrap();
            s.items
                .iter()
                .map(|i| (i.service.clone(), i.path.clone(), i.icon.is_empty() && i.pixmap.is_empty()))
                .collect()
        };
        let mut dirty = false;
        for (service, path, needs_icon) in snapshot {
            let alive = match service.clone().try_into() {
                Ok(bus) => dbus.name_has_owner(bus).await.unwrap_or(true),
                Err(_) => false,
            };
            if !alive {
                let mut s = state.lock().unwrap();
                s.items.retain(|i| !(i.service == service && i.path == path));
                dirty = true;
                continue;
            }
            if needs_icon && refresh_item(&state, &conn, &service, &path).await {
                dirty = true;
            }
        }
        if dirty {
            publish_state(&state);
        }
    }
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
            Ok(conn) => {
                eprintln!("[provider-tray] serving org.kde.StatusNotifierWatcher");
                // Publish an empty snapshot so modules know the host is up.
                publish_state(&state);
                let st = state.clone();
                let c = conn.clone();
                tokio::spawn(async move { adopt_existing(&c, &st).await });
                let st = state.clone();
                tokio::spawn(async move { maintain(st, conn).await });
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Live probe: reads the metadata of every StatusNotifierItem on the
    /// session bus and checks that the icon actually arrives.
    ///
    /// Ignored by default because it needs a running session bus with tray
    /// apps; run with `cargo test -p maple-providers -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_items_expose_an_icon() {
        let conn = zbus::Connection::session().await.expect("session bus");
        let dbus = zbus::fdo::DBusProxy::new(&conn).await.expect("dbus proxy");
        let names = dbus.list_names().await.expect("list names");
        let state = Arc::new(Mutex::new(TrayState::default()));
        let mut found = 0;
        for name in names {
            let name = name.to_string();
            if !name.starts_with("org.kde.StatusNotifierItem-") {
                continue;
            }
            state.lock().unwrap().items.push(TrayItem {
                service: name.clone(),
                path: "/StatusNotifierItem".into(),
                ..Default::default()
            });
            refresh_item(&state, &conn, &name, "/StatusNotifierItem").await;
            found += 1;
        }
        let s = state.lock().unwrap();
        for i in &s.items {
            println!(
                "{} title={:?} icon={:?} pixmap={:?} pid={} status={:?}",
                i.service, i.title, i.icon, i.pixmap, i.pid, i.status
            );
        }
        if found == 0 {
            eprintln!("no StatusNotifierItem on the bus; nothing to check");
            return;
        }
        assert!(
            s.items.iter().any(|i| !i.icon.is_empty() || !i.pixmap.is_empty()),
            "no item exposed an icon"
        );
    }
}
