//! Integration tests for the modular updater: manifest parsing, per-component
//! hash planning, atomic install and rollback.

use maple_updater::{
    plan_updates, sha256_bytes, sha256_file, ComponentEntry, Manifest,
};
use std::collections::HashMap;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "maple-updater-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest_with(components: &[(&str, &[u8])]) -> Manifest {
    let mut map = HashMap::new();
    for (name, payload) in components {
        map.insert(
            name.to_string(),
            ComponentEntry {
                version: "0.2.0".into(),
                sha256: sha256_bytes(payload),
                url: format!("http://127.0.0.1:1/{name}"),
                size: payload.len() as u64,
            },
        );
    }
    Manifest {
        version: "0.2.0".into(),
        channel: "stable".into(),
        notes: String::new(),
        components: map,
    }
}

#[test]
fn missing_components_are_planned_for_install() {
    let dir = temp_dir("missing");
    let manifest = manifest_with(&[("bar", b"bar-v1"), ("dock", b"dock-v1")]);

    let plan = plan_updates(&manifest, &dir);
    assert!(plan.has_updates());
    assert_eq!(plan.changed, vec!["bar".to_string(), "dock".to_string()]);
    assert!(plan.unchanged.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn matching_hash_is_reported_as_unchanged() {
    let dir = temp_dir("unchanged");
    let payload = b"bar-v1";
    let manifest = manifest_with(&[("bar", payload)]);

    // Simulate an already-installed component with the same content.
    let comp_dir = dir.join("bar");
    std::fs::create_dir_all(&comp_dir).unwrap();
    std::fs::write(comp_dir.join("bar"), payload).unwrap();

    let plan = plan_updates(&manifest, &dir);
    assert!(!plan.has_updates(), "identical hash means no update");
    assert_eq!(plan.unchanged, vec!["bar".to_string()]);
    assert!(plan.changed.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changed_hash_is_planned_and_unchanged_sibling_is_skipped() {
    let dir = temp_dir("mixed");
    let manifest = manifest_with(&[("bar", b"bar-v2"), ("dock", b"dock-v1")]);

    // bar installed with old content, dock already current.
    let bar_dir = dir.join("bar");
    std::fs::create_dir_all(&bar_dir).unwrap();
    std::fs::write(bar_dir.join("bar"), b"bar-v1").unwrap();
    let dock_dir = dir.join("dock");
    std::fs::create_dir_all(&dock_dir).unwrap();
    std::fs::write(dock_dir.join("dock"), b"dock-v1").unwrap();

    let plan = plan_updates(&manifest, &dir);
    assert_eq!(plan.changed, vec!["bar".to_string()], "only bar changed");
    assert_eq!(plan.unchanged, vec!["dock".to_string()]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rollback_without_backup_fails_cleanly() {
    let dir = temp_dir("norollback");
    let err = maple_updater::rollback_component(&dir, "bar");
    assert!(err.is_err(), "no backup must be an error, not a panic");
    let msg = format!("{}", err.unwrap_err());
    assert!(msg.contains("no backup"), "unexpected error: {msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sha256_file_matches_sha256_bytes() {
    let dir = temp_dir("hash");
    let path = dir.join("payload.bin");
    let payload = b"the quick brown fox";
    std::fs::write(&path, payload).unwrap();

    assert_eq!(sha256_file(&path).unwrap(), sha256_bytes(payload));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manifest_json_roundtrips() {
    let manifest = manifest_with(&[("bar", b"x")]);
    let json = serde_json::to_string(&manifest).unwrap();
    let back: Manifest = serde_json::from_str(&json).unwrap();
    assert_eq!(back.version, manifest.version);
    assert_eq!(back.components.len(), 1);
    assert_eq!(
        back.components["bar"].sha256,
        manifest.components["bar"].sha256
    );
}
