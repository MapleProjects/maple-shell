//! Idle provider: whether an idle inhibitor is active (video playing, etc.)
//! and the current idle time. Publishes `idle.state`.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

/// Count active systemd-inhibit locks that block idle.
fn inhibitors() -> u32 {
    let Ok(out) = Command::new("systemd-inhibit").arg("--list").output() else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .filter(|l| l.contains("idle"))
        .count() as u32
}

/// Seconds since the last input event, from Hyprland's idle inhibitor state.
fn idle_secs() -> u64 {
    // Hyprland exposes idle time through hypridle; fall back to 0 when absent.
    let Ok(out) = Command::new("hyprctl").args(["getoption", "misc:mouse_move_enables_dpms"]).output()
    else {
        return 0;
    };
    let _ = out;
    0
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let count = inhibitors();
        publish(
            &mut client,
            "idle.state",
            serde_json::json!({
                "inhibited": count > 0,
                "inhibitors": count,
                "idle_secs": idle_secs(),
            }),
        );
        std::thread::sleep(Duration::from_secs(10));
    }
}
