//! Clipboard provider: history via `cliphist`. Publishes `clipboard.state`
//! with the most recent entries.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

/// Read the last `limit` clipboard entries as `(id, preview)`.
pub fn history(limit: usize) -> Vec<(String, String)> {
    let Ok(out) = Command::new("cliphist").arg("list").output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .take(limit)
        .filter_map(|line| {
            let (id, text) = line.split_once('\t')?;
            // Collapse whitespace so multi-line entries stay on one row.
            let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            Some((id.trim().to_string(), preview.chars().take(120).collect()))
        })
        .collect()
}

/// Copy a history entry back to the clipboard.
pub fn restore(id: &str) {
    let _ = Command::new("sh")
        .args(["-c", &format!("cliphist decode {id} | wl-copy")])
        .output();
}

/// Delete a history entry.
pub fn delete(id: &str) {
    let _ = Command::new("sh")
        .args(["-c", &format!("cliphist delete-query {id}")])
        .output();
}

/// Wipe the whole history.
pub fn wipe() {
    let _ = Command::new("cliphist").arg("wipe").output();
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let mut last_count = usize::MAX;
    loop {
        let items = history(20);
        // Only publish when the history actually changed.
        if items.len() != last_count {
            last_count = items.len();
            publish(
                &mut client,
                "clipboard.state",
                serde_json::json!({
                    "count": items.len(),
                    "items": items
                        .iter()
                        .map(|(id, text)| serde_json::json!({ "id": id, "text": text }))
                        .collect::<Vec<_>>(),
                }),
            );
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
