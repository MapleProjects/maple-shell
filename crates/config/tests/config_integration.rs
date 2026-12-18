//! Integration tests for the config loader, the legacy importer and the
//! personalization → theme pipeline.

use maple_config::Config;
use std::path::PathBuf;

fn temp_config(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "maple-config-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("config.json")
}

#[test]
fn default_config_roundtrips_through_disk() {
    let path = temp_config("roundtrip");
    let cfg = Config::default();
    cfg.save_to(&path).unwrap();

    let loaded = Config::load_from(&path).unwrap();
    assert_eq!(loaded.version, cfg.version);
    assert_eq!(loaded.modules.bar.vertical, cfg.modules.bar.vertical);
    assert_eq!(
        loaded.personalization.ui_scale,
        cfg.personalization.ui_scale
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn partial_config_uses_defaults_for_missing_fields() {
    let path = temp_config("partial");
    // Only one field set: everything else must fall back to defaults.
    std::fs::write(
        &path,
        r#"{"personalization":{"ui_scale":1.5}}"#,
    )
    .unwrap();

    let cfg = Config::load_from(&path).unwrap();
    assert_eq!(cfg.personalization.ui_scale, 1.5);
    // Defaults preserved.
    assert!(cfg.modules.bar.enabled);
    assert_eq!(cfg.personalization.fonts.scale, 1.0);
    assert_eq!(cfg.updates.repository, "MapleProjects/maple-shell");

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn ui_scale_clamps_and_never_goes_to_zero() {
    // A zero/negative scale must not collapse the whole shell.
    let mut cfg = Config::default();
    cfg.personalization.ui_scale = 0.0;
    let theme = cfg.theme();
    assert!(theme.ui_scale >= 0.5, "scale clamped to the safe minimum");

    cfg.personalization.ui_scale = 99.0;
    let theme = cfg.theme();
    assert!(theme.ui_scale <= 2.0, "scale clamped to the safe maximum");
}

#[test]
fn personalization_propagates_to_the_theme() {
    let mut cfg = Config::default();
    cfg.personalization.colors.insert("primary".into(), "#FF0000".into());
    cfg.personalization.transparency.enabled = true;
    cfg.personalization.transparency.background_transparency = 0.5;
    cfg.personalization.transparency.content_transparency = 0.5;

    let theme = cfg.theme();
    assert!((theme.palette.primary.r - 1.0).abs() < 1e-5);
    assert!(theme.palette.primary.g < 1e-5);
    // An opaque background cannot survive a 0.5 transparency setting.
    assert!(theme.colors.layer0.a < 1.0);
}

#[test]
fn transparency_disabled_makes_layers_opaque() {
    let mut cfg = Config::default();
    cfg.personalization.transparency.enabled = false;
    let theme = cfg.theme();
    assert!(
        (theme.colors.layer0.a - 1.0).abs() < 1e-6,
        "layer0 must be opaque when transparency is off"
    );
}

#[test]
fn bar_config_defaults_match_end4pc_appearance() {
    // Regression guard: the shipped default must keep the vertical,
    // transparent, panel-style bar that end4-pC uses.
    let cfg = Config::default();
    let bar = &cfg.modules.bar;
    assert!(bar.vertical, "bar is vertical by default");
    assert_eq!(bar.corner_style, 4, "panel corner style");
    assert!(!bar.show_background, "transparent over the wallpaper");
    assert_eq!(bar.borderless, "transparent");
    assert!(bar.show_dividers);
}

#[test]
fn status_icons_include_the_expected_entries() {
    let cfg = Config::default();
    let ids: Vec<&str> = cfg
        .modules
        .bar
        .status_icons
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    for expected in ["audio", "microphone", "network", "bluetooth", "battery", "kbLayout"] {
        assert!(ids.contains(&expected), "missing status icon: {expected}");
    }
}
