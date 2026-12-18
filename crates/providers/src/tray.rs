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
            state.items.push(TrayItem {
                service: svc.clone(),
                path: path.clone(),
                title: svc.clone(),
                icon: String::new(),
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
