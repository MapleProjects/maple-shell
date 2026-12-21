//! Audio provider: sink/source state via `wpctl` (PipeWire) with `pactl`
//! fallback. Publishes `audio.state` and accepts `audio.set_volume`,
//! `audio.toggle_mute` commands from the bus.
//!
//! It also owns the **automatic device failover**: when the sink the system is
//! pointing at disappears (headphones unplugged, HDMI monitor powered off, a
//! USB DAC removed), PipeWire leaves the default pointing at a sink that no
//! longer exists and every app goes silent. The provider notices, picks the
//! best remaining sink and switches to it.

use crate::publish;
use maple_ipc::Client;
use std::process::Command;
use std::time::Duration;

fn run_cmd(args: &[&str]) -> Option<String> {
    Command::new(args[0])
        .args(&args[1..])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

/// Parse `wpctl get-volume @DEFAULT_AUDIO_SINK@` -> "Volume: 0.65 [MUTED]"
fn parse_wpctl_volume(out: &str) -> (f64, bool) {
    let muted = out.contains("MUTED");
    let vol = out
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    (vol, muted)
}

fn sink_state() -> (f64, bool) {
    if let Some(out) = run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]) {
        return parse_wpctl_volume(&out);
    }
    // pactl fallback
    let vol = run_cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"])
        .and_then(|o| {
            o.split('%')
                .next()
                .and_then(|s| s.split_whitespace().last())
                .and_then(|v| v.parse::<f64>().ok())
        })
        .map(|p| p / 100.0)
        .unwrap_or(0.0);
    let muted = run_cmd(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"])
        .map(|o| o.contains("yes"))
        .unwrap_or(false);
    (vol, muted)
}

fn source_muted() -> bool {
    run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .map(|o| o.contains("MUTED"))
        .unwrap_or(false)
}

pub fn set_volume(delta: f64) {
    let (cur, _) = sink_state();
    let next = (cur + delta).clamp(0.0, 1.5);
    let _ = Command::new("wpctl")
        .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{next:.2}")])
        .output();
}

pub fn toggle_mute() {
    let _ = Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        .output();
}

pub fn toggle_mic_mute() {
    let _ = Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
        .output();
}

// ---------------------------------------------------------------------------
// Automatic device failover
// ---------------------------------------------------------------------------

/// The sink the system is currently pointing at, or `None` when there is none.
fn default_sink() -> Option<String> {
    run_cmd(&["pactl", "get-default-sink"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Every real output sink that currently exists.
///
/// `easyeffects_sink` is skipped: it is an internal trampoline of the
/// EasyEffects graph, never a device the user wants to be routed to.
fn available_sinks() -> Vec<String> {
    run_cmd(&["pactl", "list", "sinks", "short"])
        .map(|out| {
            out.lines()
                .filter_map(|l| l.split('\t').nth(1).map(|s| s.to_string()))
                .filter(|n| !n.is_empty() && n != "easyeffects_sink")
                .collect()
        })
        .unwrap_or_default()
}

/// Pick the best sink to fall back to.
///
/// Order of preference:
///   1. the sink the user marked as preferred in `~/.config/audio-out/config`
///      (`preferred_sink=`), if it still exists;
///   2. wired headphones, then the laptop speakers, then HDMI/DisplayPort —
///      a device that is physically there beats a monitor that may be off;
///   3. whatever is left.
fn pick_fallback(available: &[String]) -> Option<String> {
    if available.is_empty() {
        return None;
    }
    // 1. The user's preferred sink.
    if let Some(pref) = preferred_sink() {
        if available.iter().any(|s| *s == pref) {
            return Some(pref);
        }
    }
    // 2. Rank by kind.
    let rank = |name: &str| -> u8 {
        let n = name.to_lowercase();
        if n.contains("headphone") || n.contains("headset") {
            0
        } else if n.contains("hdmi") || n.contains("displayport") {
            2
        } else {
            1
        }
    };
    available
        .iter()
        .min_by_key(|s| rank(s))
        .cloned()
}

/// `preferred_sink=` from the audio-out config, if set.
fn preferred_sink() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::PathBuf::from(home).join(".config/audio-out/config");
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("preferred_sink="))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Switch the default sink and move every playing stream to it.
///
/// Moving the streams matters: changing the default only affects NEW streams,
/// so anything already playing would keep going to the dead device.
fn switch_to(sink: &str) -> bool {
    let ok = Command::new("pactl")
        .args(["set-default-sink", sink])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        return false;
    }
    // Move the existing streams.
    if let Some(out) = run_cmd(&["pactl", "list", "sink-inputs", "short"]) {
        for line in out.lines() {
            if let Some(id) = line.split('\t').next() {
                let _ = Command::new("pactl")
                    .args(["move-sink-input", id, sink])
                    .output();
            }
        }
    }
    true
}

/// Check that the default sink still exists; if it does not, switch to the
/// best available one. Returns the new sink name when a failover happened.
fn ensure_default_sink() -> Option<String> {
    let available = available_sinks();
    let current = default_sink();
    let next = decide_failover(current.as_deref(), &available)?;
    if switch_to(&next) {
        Some(next)
    } else {
        None
    }
}

/// Pure decision: given the current default and the sinks that exist, return
/// the sink to switch to, or `None` when nothing has to change.
///
/// Split out from [`ensure_default_sink`] so the rule can be tested without
/// touching the real audio server.
fn decide_failover(current: Option<&str>, available: &[String]) -> Option<String> {
    if available.is_empty() {
        return None;
    }
    let alive = current
        .map(|c| available.iter().any(|s| s == c))
        .unwrap_or(false);
    if alive {
        return None;
    }
    pick_fallback(available)
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    loop {
        // Failover first: if the device the system points at is gone, every
        // reading below would be about a sink that no longer exists.
        if let Some(new_sink) = ensure_default_sink() {
            publish(
                &mut client,
                "audio.failover",
                serde_json::json!({ "sink": new_sink }),
            );
        }

        let (volume, muted) = sink_state();
        let mic_muted = source_muted();
        publish(
            &mut client,
            "audio.state",
            serde_json::json!({
                "volume": volume,
                "muted": muted,
                "mic_muted": mic_muted,
                "sink": default_sink().unwrap_or_default(),
            }),
        );
        std::thread::sleep(Duration::from_millis(1500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_prefers_headphones_over_hdmi() {
        let sinks = vec![
            "alsa_output.pci-0000_01_00.1.hdmi-stereo".to_string(),
            "alsa_output.pci-0000_00_1f.3.HiFi__Headphones__sink".to_string(),
            "alsa_output.pci-0000_00_1f.3.HiFi__HDMI1__sink".to_string(),
        ];
        let picked = pick_fallback(&sinks).unwrap();
        assert!(
            picked.contains("Headphones"),
            "headphones must win over HDMI, got {picked}"
        );
    }

    #[test]
    fn fallback_returns_none_with_no_sinks() {
        assert!(pick_fallback(&[]).is_none());
    }

    #[test]
    fn fallback_uses_the_last_sink_when_it_is_the_only_one() {
        let sinks = vec!["alsa_output.pci-0000_01_00.1.hdmi-stereo".to_string()];
        assert_eq!(pick_fallback(&sinks).as_deref(), Some(sinks[0].as_str()));
    }

    #[test]
    fn fallback_prefers_a_non_hdmi_sink_over_hdmi() {
        let sinks = vec![
            "alsa_output.pci-0000_01_00.1.hdmi-stereo".to_string(),
            "alsa_output.pci-0000_00_1f.3.analog-stereo".to_string(),
        ];
        let picked = pick_fallback(&sinks).unwrap();
        assert!(
            picked.contains("analog"),
            "a local analog sink must beat HDMI, got {picked}"
        );
    }

    #[test]
    fn failover_triggers_when_the_default_sink_is_gone() {
        // The HDMI monitor was powered off: its sink no longer exists, but the
        // system still points at it.
        let available = vec![
            "alsa_output.pci-0000_00_1f.3.HiFi__Headphones__sink".to_string(),
            "alsa_output.pci-0000_00_1f.3.HiFi__HDMI1__sink".to_string(),
        ];
        let next = decide_failover(Some("alsa_output.pci-0000_01_00.1.hdmi-stereo"), &available);
        assert_eq!(
            next.as_deref(),
            Some("alsa_output.pci-0000_00_1f.3.HiFi__Headphones__sink"),
            "must fall back to the headphones"
        );
    }

    #[test]
    fn failover_does_nothing_while_the_default_sink_exists() {
        let available = vec![
            "alsa_output.pci-0000_01_00.1.hdmi-stereo".to_string(),
            "alsa_output.pci-0000_00_1f.3.HiFi__Headphones__sink".to_string(),
        ];
        let next = decide_failover(Some("alsa_output.pci-0000_01_00.1.hdmi-stereo"), &available);
        assert!(next.is_none(), "must not switch while the sink is alive");
    }

    #[test]
    fn failover_triggers_when_there_is_no_default_at_all() {
        let available = vec!["alsa_output.pci-0000_01_00.1.hdmi-stereo".to_string()];
        let next = decide_failover(None, &available);
        assert_eq!(next.as_deref(), Some(available[0].as_str()));
    }

    #[test]
    fn failover_does_nothing_when_no_sink_exists() {
        assert!(decide_failover(Some("anything"), &[]).is_none());
    }
}
