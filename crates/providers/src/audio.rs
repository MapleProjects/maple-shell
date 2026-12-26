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
        // Per-application volume. Published separately from `audio.state`
        // because it changes on a different rhythm: the sink volume is one
        // number, the stream list is a subprocess per poll.
        publish(
            &mut client,
            "audio.streams",
            serde_json::json!({
                "sinks": sink_list()
                    .into_iter()
                    .map(|d| serde_json::json!({
                        "name": d.name,
                        "description": d.description,
                        "default": d.default,
                        "volume": d.volume,
                        "muted": d.muted,
                    }))
                    .collect::<Vec<_>>(),
                "sources": source_list()
                    .into_iter()
                    .map(|d| serde_json::json!({
                        "name": d.name,
                        "description": d.description,
                        "default": d.default,
                        "volume": d.volume,
                        "muted": d.muted,
                    }))
                    .collect::<Vec<_>>(),
                "streams": sink_inputs()
                    .into_iter()
                    .map(|s| serde_json::json!({
                        "index": s.index,
                        "app": s.app,
                        "volume": s.volume,
                        "muted": s.muted,
                    }))
                    .collect::<Vec<_>>(),
            }),
        );
        std::thread::sleep(Duration::from_millis(1500));
    }
}

// ---------------------------------------------------------------------------
// Device and per-application volume
// ---------------------------------------------------------------------------

/// One output or input device, as the volume popover lists it.
#[derive(Debug, Clone)]
pub struct Device {
    /// PipeWire/PulseAudio node name (`alsa_output.pci-…`).
    pub name: String,
    /// Human description (`Headphones`, `HDMI / DisplayPort 1 Output`).
    pub description: String,
    /// True for the current default sink/source.
    pub default: bool,
    /// Linear volume 0..=1.5.
    pub volume: f64,
    pub muted: bool,
}

/// One playing stream: an application with an open sink-input.
#[derive(Debug, Clone)]
pub struct Stream {
    /// `pactl` sink-input index, needed to change its volume.
    pub index: u32,
    /// `application.name` (Roblox, Vivaldi…).
    pub app: String,
    /// Linear volume 0..=1.5. This is the per-app value the user set, which is
    /// what makes Mapleblox sit at 4 % while everything else is at 100 %.
    pub volume: f64,
    pub muted: bool,
}

/// Parse the `Volume:` line of a `pactl list` block into a linear 0..=1.5 value.
///
/// `pactl` prints `Volume: front-left: 2796 /   4% / -84.00 dB,   front-right: …`.
/// The percentage is the one PipeWire actually applies, so it is the value the
/// user recognises; the raw 0..65536 number is used when present because the
/// percentage is truncated to an integer and a 4 % stream would read as 4 %
/// even at 4.9 %.
fn parse_volume_line(line: &str) -> Option<f64> {
    // Prefer the raw channel value: `front-left: 2796 / 4% / -84.00 dB`.
    if let Some(rest) = line.split("front-left:").nth(1) {
        if let Some(raw) = rest.split('/').next() {
            if let Ok(v) = raw.trim().parse::<f64>() {
                return Some((v / 65536.0).clamp(0.0, 1.5));
            }
        }
    }
    // Fallback: the first percentage on the line.
    let pct = line.split('%').next()?.split_whitespace().last()?;
    pct.parse::<f64>().ok().map(|p| (p / 100.0).clamp(0.0, 1.5))
}

/// Split `pactl list <kind>` output into one block per node.
///
/// The split is on a BLANK LINE, not on the literal `"\n\n"`: `pactl` emits
/// `\r\n` on some builds and a trailing space on the blank line on others, and
/// splitting on the exact two-byte sequence then returned the whole listing as
/// a single block — one device instead of all of them. Splitting on "a line
/// that is empty after trimming" works for every variant.
fn pactl_blocks(kind: &str) -> Vec<String> {
    let Some(out) = run_cmd(&["pactl", "list", kind]) else {
        return Vec::new();
    };
    split_blocks(&out)
}

/// Pure block splitter, split out from [`pactl_blocks`] so it can be tested
/// without a running audio server.
fn split_blocks(out: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in out.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                blocks.push(current.join("\n"));
                current.clear();
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        blocks.push(current.join("\n"));
    }
    blocks
}

/// Field value from a `pactl` block: `Name: foo` -> `foo`.
fn block_field(block: &str, key: &str) -> Option<String> {
    block.lines().find_map(|l| {
        let l = l.trim();
        l.strip_prefix(key)
            .and_then(|r| r.strip_prefix(':'))
            .map(|v| v.trim().to_string())
    })
}

fn block_volume(block: &str) -> f64 {
    block
        .lines()
        .find(|l| l.trim_start().starts_with("Volume:"))
        .and_then(parse_volume_line)
        .unwrap_or(0.0)
}

fn block_muted(block: &str) -> bool {
    block
        .lines()
        .find(|l| l.trim_start().starts_with("Mute:"))
        .map(|l| l.contains("yes"))
        .unwrap_or(false)
}

/// Every real output device, default first.
///
/// `easyeffects_sink` is skipped: it is an internal trampoline of the
/// EasyEffects graph, never a device the user wants to route to.
pub fn sink_list() -> Vec<Device> {
    let default = default_sink();
    pactl_blocks("sinks")
        .into_iter()
        .filter_map(|b| {
            let name = block_field(&b, "Name")?;
            if name == "easyeffects_sink" {
                return None;
            }
            let description = block_field(&b, "Description").unwrap_or_else(|| name.clone());
            Some(Device {
                default: default.as_deref() == Some(name.as_str()),
                name,
                description,
                volume: block_volume(&b),
                muted: block_muted(&b),
            })
        })
        .collect()
}

/// Every real input device, default first. Monitor sources are skipped: they
/// are the loopback of an output, not a microphone.
pub fn source_list() -> Vec<Device> {
    let default = run_cmd(&["pactl", "get-default-source"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    pactl_blocks("sources")
        .into_iter()
        .filter_map(|b| {
            let name = block_field(&b, "Name")?;
            if name.ends_with(".monitor") {
                return None;
            }
            let description = block_field(&b, "Description").unwrap_or_else(|| name.clone());
            Some(Device {
                default: default.as_deref() == Some(name.as_str()),
                name,
                description,
                volume: block_volume(&b),
                muted: block_muted(&b),
            })
        })
        .collect()
}

/// Every application currently playing audio.
///
/// This is where the per-app volume lives: WirePlumber persists it in
/// `~/.local/state/wireplumber/stream-properties` and applies it to the
/// sink-input when the app opens a stream. Mapleblox is stored there at
/// `channelVolumes [0.042556, 0.042556]`, which is the 4 % the user hears.
pub fn sink_inputs() -> Vec<Stream> {
    pactl_blocks("sink-inputs")
        .into_iter()
        .filter_map(|b| {
            let index = block_field(&b, "Sink Input")
                .or_else(|| block_field(&b, "index"))
                .and_then(|v| v.trim_start_matches('#').parse::<u32>().ok())?;
            // `application.name` is the friendly one; fall back to the binary.
            let app = block_field(&b, "application.name")
                .map(|s| s.trim_matches('"').to_string())
                .or_else(|| block_field(&b, "application.process.binary"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Aplicación".to_string());
            Some(Stream {
                index,
                app,
                volume: block_volume(&b),
                muted: block_muted(&b),
            })
        })
        .collect()
}

/// Set one application's volume. `index` is the sink-input id.
pub fn set_stream_volume(index: u32, volume: f64) {
    let pct = (volume.clamp(0.0, 1.5) * 100.0).round();
    let _ = Command::new("pactl")
        .args(["set-sink-input-volume", &index.to_string(), &format!("{pct}%")])
        .output();
}

pub fn toggle_stream_mute(index: u32) {
    let _ = Command::new("pactl")
        .args(["set-sink-input-mute", &index.to_string(), "toggle"])
        .output();
}

/// Switch the default output and move every playing stream to it.
pub fn set_default_sink(name: &str) {
    let _ = Command::new("pactl").args(["set-default-sink", name]).output();
    // Changing the default only affects NEW streams; anything already playing
    // would keep going to the old device.
    if let Some(out) = run_cmd(&["pactl", "list", "sink-inputs", "short"]) {
        for line in out.lines() {
            if let Some(id) = line.split('\t').next() {
                let _ = Command::new("pactl")
                    .args(["move-sink-input", id, name])
                    .output();
            }
        }
    }
}

pub fn set_default_source(name: &str) {
    let _ = Command::new("pactl").args(["set-default-source", name]).output();
}

/// Set the volume of a specific sink or source by node name.
pub fn set_device_volume(name: &str, volume: f64) {
    let pct = (volume.clamp(0.0, 1.5) * 100.0).round();
    let _ = Command::new("pactl")
        .args(["set-sink-volume", name, &format!("{pct}%")])
        .output();
}

pub fn set_source_volume(name: &str, volume: f64) {
    let pct = (volume.clamp(0.0, 1.5) * 100.0).round();
    let _ = Command::new("pactl")
        .args(["set-source-volume", name, &format!("{pct}%")])
        .output();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The block splitter must survive the CRLF and trailing-space variants
    /// `pactl` emits on different builds. Splitting on the literal "\n\n"
    /// returned the whole listing as ONE block, so the popover showed a single
    /// device no matter how many were connected.
    #[test]
    fn pactl_blocks_splits_on_any_blank_line() {
        let lf = "Sink #1\n\tName: a\n\tVolume: front-left: 65536 / 100% / 0 dB\n\nSink #2\n\tName: b\n";
        let crlf = "Sink #1\r\n\tName: a\r\n\r\nSink #2\r\n\tName: b\r\n";
        let spaced = "Sink #1\n\tName: a\n   \nSink #2\n\tName: b\n";
        for raw in [lf, crlf, spaced] {
            let blocks = split_blocks(raw);
            assert_eq!(blocks.len(), 2, "expected 2 blocks from {raw:?}");
            assert!(blocks[0].contains("Name: a"));
            assert!(blocks[1].contains("Name: b"));
        }
    }

    /// A device list is whatever the system reports: no name is special-cased.
    #[test]
    fn device_names_are_not_hardcoded() {
        let raw = "Sink #7\n\tName: some_future_dac.usb\n\tDescription: Fancy USB DAC\n\tVolume: front-left: 32768 / 50% / -18 dB\n\tMute: no\n";
        let blocks = split_blocks(raw);
        assert_eq!(blocks.len(), 1);
        assert_eq!(block_field(&blocks[0], "Name").as_deref(), Some("some_future_dac.usb"));
        assert_eq!(
            block_field(&blocks[0], "Description").as_deref(),
            Some("Fancy USB DAC")
        );
        assert!((block_volume(&blocks[0]) - 0.5).abs() < 0.01);
        assert!(!block_muted(&blocks[0]));
    }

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
