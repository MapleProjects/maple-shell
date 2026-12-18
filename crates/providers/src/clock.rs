//! Clock provider: publishes `clock.time` every second.

use crate::publish;
use maple_ipc::Client;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let secs = now.as_secs();
        let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
        publish(
            &mut client,
            "clock.time",
            serde_json::json!({
                "epoch": secs,
                "hour": h,
                "minute": m,
                "second": s,
            }),
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}
