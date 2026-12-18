//! Updates provider: counts pending package updates (pacman + AUR) and
//! publishes `updates.state`. Refreshes every 30 minutes.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn count_pacman() -> u32 {
    Command::new("checkupdates")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().count() as u32)
        .unwrap_or(0)
}

fn count_aur() -> u32 {
    for helper in ["yay", "paru"] {
        if let Ok(o) = Command::new(helper).arg("-Qua").output() {
            if o.status.success() {
                return String::from_utf8_lossy(&o.stdout).lines().count() as u32;
            }
        }
    }
    0
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        let pacman = count_pacman();
        let aur = count_aur();
        publish(
            &mut client,
            "updates.state",
            serde_json::json!({
                "pacman": pacman,
                "aur": aur,
                "total": pacman + aur,
            }),
        );
        std::thread::sleep(Duration::from_secs(1800));
    }
}
