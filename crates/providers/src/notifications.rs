//! Notifications provider: owns `org.freedesktop.Notifications` on the session
//! bus, so maple-shell replaces the notification daemon (dunst/mako) and the
//! popup module receives every notification through the IPC bus.
//!
//! Publishes `notifications.push` with `{id, app, summary, body, urgency}` and
//! `notifications.closed` with `{id}`.

use crate::publish;
use maple_ipc::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::interface;
use zbus::object_server::SignalEmitter;

/// A notification as received over D-Bus.
#[derive(Debug, Clone)]
pub struct Notification {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub urgency: u8,
}

/// Shared state of the notification server.
#[derive(Default)]
pub struct NotificationsState {
    next_id: u32,
    /// Live notifications, keyed by id.
    pub items: HashMap<u32, Notification>,
    /// Bus client used to publish to maple-shell modules.
    pub client: Option<Client>,
}

impl NotificationsState {
    fn alloc_id(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.next_id
    }
}

/// The D-Bus interface implementation.
struct NotificationsServer {
    state: Arc<Mutex<NotificationsState>>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationsServer {
    /// `Notify(app_name, replaces_id, app_icon, summary, body, actions, hints, expire_timeout)`
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        hints: HashMap<String, zbus::zvariant::OwnedVariant>,
        _expire_timeout: i32,
    ) -> u32 {
        let urgency = hints
            .get("urgency")
            .and_then(|v| u8::try_from(v.clone()).ok())
            .unwrap_or(1);

        let mut state = self.state.lock().unwrap();
        let id = if replaces_id != 0 && state.items.contains_key(&replaces_id) {
            replaces_id
        } else {
            state.alloc_id()
        };

        let n = Notification {
            id,
            app_name: app_name.clone(),
            summary: summary.clone(),
            body: body.clone(),
            urgency,
        };
        state.items.insert(id, n);

        publish(
            &mut state.client,
            "notifications.push",
            serde_json::json!({
                "id": id,
                "app": app_name,
                "summary": summary,
                "body": body,
                "urgency": urgency,
            }),
        );
        id
    }

    async fn close_notification(&self, id: u32) {
        let mut state = self.state.lock().unwrap();
        state.items.remove(&id);
        publish(
            &mut state.client,
            "notifications.closed",
            serde_json::json!({ "id": id }),
        );
    }

    async fn get_capabilities(&self) -> Vec<String> {
        vec![
            "body".into(),
            "body-markup".into(),
            "actions".into(),
            "persistence".into(),
        ]
    }

    async fn get_server_information(&self) -> (String, String, String, String) {
        (
            "maple-shell".into(),
            "MapleProjects".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: String,
    ) -> zbus::Result<()>;
}

/// Run the notification server. Blocks the calling thread.
pub fn run() {
    let state = Arc::new(Mutex::new(NotificationsState {
        client: Client::connect_default().ok(),
        ..Default::default()
    }));

    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("[provider-notifications] tokio runtime: {e}");
            return;
        }
    };

    runtime.block_on(async move {
        let server = NotificationsServer { state: state.clone() };
        // zbus 6.7: `Builder` is fully fluent; errors are recorded internally
        // and surface from `build()`.
        let builder = zbus::connection::Builder::session()
            .name("org.freedesktop.Notifications")
            .serve_at("/org/freedesktop/Notifications", server);

        match builder.build().await {
            Ok(_conn) => {
                eprintln!("[provider-notifications] serving org.freedesktop.Notifications");
                // Keep the connection alive forever.
                std::future::pending::<()>().await;
            }
            Err(e) => eprintln!("[provider-notifications] build: {e}"),
        }
    });
}
