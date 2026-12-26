//! Clock provider: publishes `clock.time` every second.
//!
//! The hour is LOCAL, not UTC. Computing it as `(epoch / 3600) % 24` gave UTC,
//! so a machine on `America/Guayaquil` (-05) showed 20:17 while the desktop
//! clock said 15:17. See [`crate::localtime`].

use crate::publish;
use maple_ipc::Client;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let local = crate::localtime::from_epoch(secs as libc::time_t);
        let (h, m, s) = match local {
            Some(t) => (t.hour, t.minute, t.second),
            // No timezone information: fall back to UTC rather than showing
            // nothing, but this should not happen on a normal system.
            None => (
                ((secs / 3600) % 24) as u32,
                ((secs / 60) % 60) as u32,
                (secs % 60) as u32,
            ),
        };
        publish(
            &mut client,
            "clock.time",
            serde_json::json!({
                "epoch": secs,
                "hour": h,
                "minute": m,
                "second": s,
                // The date travels with the time so every consumer agrees on
                // which day it is, including the calendar's "today".
                "year": local.map(|t| t.year),
                "month": local.map(|t| t.month),
                "day": local.map(|t| t.day),
            }),
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}
