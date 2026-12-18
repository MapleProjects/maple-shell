//! Integration tests for the maple-shell IPC bus.
//!
//! These exercise the real Unix socket server: subscription filtering, the
//! retained-state replay that lets late modules receive the current state, and
//! multi-client fan-out.

use maple_ipc::{BusServer, Client, Message};
use std::time::Duration;

fn temp_socket(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "maple-ipc-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("bus.sock")
}

#[test]
fn subscriber_only_receives_matching_topics() {
    let path = temp_socket("filter");
    let server = BusServer::bind(&path).unwrap();

    let mut sub = Client::connect(&path).unwrap();
    sub.subscribe(&["hyprland."]).unwrap();

    let mut pubc = Client::connect(&path).unwrap();
    pubc.publish(&Message::new("audio.state", serde_json::json!({"volume": 0.5})))
        .unwrap();
    pubc.publish(&Message::new("hyprland.workspaces", serde_json::json!([{"id": 1}])))
        .unwrap();

    let msg = sub
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .expect("expected a message");
    assert_eq!(msg.topic, "hyprland.workspaces");
    assert_eq!(msg.payload[0]["id"], 1);

    server.shutdown();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn retained_state_is_replayed_to_late_subscribers() {
    let path = temp_socket("retained");
    let server = BusServer::bind(&path).unwrap();

    // Publish BEFORE anyone subscribes: this is the real-world case where a
    // provider starts before the UI modules.
    let mut pubc = Client::connect(&path).unwrap();
    pubc.publish(&Message::new(
        "resources.state",
        serde_json::json!({"cpu_percent": 42.0}),
    ))
    .unwrap();
    std::thread::sleep(Duration::from_millis(150));

    // A module that starts later must still receive the current state.
    let mut late = Client::connect(&path).unwrap();
    late.subscribe(&["resources."]).unwrap();

    let msg = late
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .expect("retained state must be replayed");
    assert_eq!(msg.topic, "resources.state");
    assert_eq!(msg.payload["cpu_percent"], 42.0);

    server.shutdown();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn retained_state_keeps_only_the_latest_value() {
    let path = temp_socket("latest");
    let server = BusServer::bind(&path).unwrap();

    let mut pubc = Client::connect(&path).unwrap();
    for v in [1, 2, 3] {
        pubc.publish(&Message::new("clock.time", serde_json::json!({"second": v})))
            .unwrap();
    }
    std::thread::sleep(Duration::from_millis(150));

    let mut late = Client::connect(&path).unwrap();
    late.subscribe(&["clock."]).unwrap();

    let msg = late.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    assert_eq!(msg.payload["second"], 3, "only the newest value is retained");

    server.shutdown();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn multiple_subscribers_all_receive_the_message() {
    let path = temp_socket("fanout");
    let server = BusServer::bind(&path).unwrap();

    let mut a = Client::connect(&path).unwrap();
    a.subscribe(&["theme."]).unwrap();
    let mut b = Client::connect(&path).unwrap();
    b.subscribe(&["theme."]).unwrap();

    let mut pubc = Client::connect(&path).unwrap();
    pubc.publish(&Message::new("theme.changed", serde_json::json!({"source": "test"})))
        .unwrap();

    for sub in [&mut a, &mut b] {
        let msg = sub.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!(msg.topic, "theme.changed");
    }

    server.shutdown();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn empty_subscription_list_receives_nothing() {
    let path = temp_socket("nosub");
    let server = BusServer::bind(&path).unwrap();

    let mut sub = Client::connect(&path).unwrap();
    // No subscribe() call at all.
    let mut pubc = Client::connect(&path).unwrap();
    pubc.publish(&Message::new("audio.state", serde_json::json!({})))
        .unwrap();

    let got = sub.recv_timeout(Duration::from_millis(400)).unwrap();
    assert!(got.is_none(), "unsubscribed client must not receive messages");

    server.shutdown();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
