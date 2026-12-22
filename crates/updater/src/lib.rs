//! `maple-updater` — updates for maple-shell and for the system.
//!
//! Two independent things live here:
//!
//! * [`git`] — updates for maple-shell itself. The shell is ONE binary built
//!   from a git checkout, so the updater asks GitHub what changed since the
//!   installed commit, maps the changed files to workspace crates and rebuilds
//!   only when something really changed.
//! * [`system`] — updates for the machine: pacman, AUR and Flatpak, with a
//!   single entry point and progress reporting.
//!
//! The old manifest-based component updater is kept below for the release
//! artifacts it still knows how to verify, but it is no longer what the panel
//! uses: it looked for `~/.local/share/maple-shell/components/<name>/<name>`,
//! which never exists in a git install, so every component read "no instalado".

pub mod git;
pub mod progress;
pub mod qtfix;
pub mod system;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The manifest published with each GitHub release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub notes: String,
    pub components: HashMap<String, ComponentEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentEntry {
    pub version: String,
    pub sha256: String,
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

/// Result of checking for updates.
#[derive(Debug, Clone, Default)]
pub struct UpdatePlan {
    pub manifest_version: String,
    /// Components whose installed hash differs from the manifest.
    pub changed: Vec<String>,
    /// Components already up to date.
    pub unchanged: Vec<String>,
}

impl UpdatePlan {
    pub fn has_updates(&self) -> bool {
        !self.changed.is_empty()
    }
}

/// Default components directory: `~/.local/lib/maple-shell/components`.
pub fn default_components_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("maple-shell/components")
}

/// Default manifest URL for a repository + channel.
pub fn default_manifest_url(repository: &str, channel: &str) -> String {
    format!("https://github.com/{repository}/releases/download/{channel}/manifest.json")
}

/// Fetch and parse a manifest from a URL.
pub fn fetch_manifest(url: &str) -> Result<Manifest> {
    let mut resp = ureq::get(url)
        .header("User-Agent", "maple-shell-updater")
        .call()
        .with_context(|| format!("fetching manifest {url}"))?;
    let text = resp.body_mut().read_to_string()?;
    let manifest: Manifest = serde_json::from_str(&text).context("parsing manifest")?;
    Ok(manifest)
}

/// Compute the sha256 of a file as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(sha256_bytes(&data))
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Path where a component binary lives.
pub fn component_path(components_dir: &Path, name: &str) -> PathBuf {
    components_dir.join(name).join(name)
}

/// Compare the manifest against what is installed and produce an update plan.
pub fn plan_updates(manifest: &Manifest, components_dir: &Path) -> UpdatePlan {
    let mut plan = UpdatePlan { manifest_version: manifest.version.clone(), ..Default::default() };
    for (name, entry) in &manifest.components {
        let path = component_path(components_dir, name);
        let installed = sha256_file(&path).ok();
        if installed.as_deref() == Some(entry.sha256.as_str()) {
            plan.unchanged.push(name.clone());
        } else {
            plan.changed.push(name.clone());
        }
    }
    plan.changed.sort();
    plan.unchanged.sort();
    plan
}

/// Download a component, verify its sha256 and atomically swap it into place.
/// Returns the path of the installed binary.
pub fn install_component(components_dir: &Path, name: &str, entry: &ComponentEntry) -> Result<PathBuf> {
    let dir = components_dir.join(name);
    std::fs::create_dir_all(&dir)?;

    let mut resp = ureq::get(&entry.url)
        .header("User-Agent", "maple-shell-updater")
        .call()
        .with_context(|| format!("downloading {name} from {}", entry.url))?;
    let data = resp.body_mut().read_to_vec()?;

    let actual = sha256_bytes(&data);
    if !actual.eq_ignore_ascii_case(&entry.sha256) {
        anyhow::bail!(
            "hash mismatch for {name}: expected {}, got {actual}",
            entry.sha256
        );
    }

    let final_path = component_path(components_dir, name);
    let tmp_path = dir.join(format!("{name}.new"));
    std::fs::write(&tmp_path, &data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755))?;
    }

    // Keep the previous binary so a bad update can be rolled back.
    if final_path.exists() {
        let backup = dir.join(format!("{name}.bak"));
        let _ = std::fs::copy(&final_path, &backup);
    }

    std::fs::rename(&tmp_path, &final_path)?;

    // Record the installed version next to the binary.
    std::fs::write(dir.join("version"), &entry.version)?;
    Ok(final_path)
}

/// Apply an update plan: download and swap only the changed components.
/// Returns the list of components that were updated.
pub fn apply_updates(
    manifest: &Manifest,
    plan: &UpdatePlan,
    components_dir: &Path,
) -> Result<Vec<String>> {
    let mut updated = Vec::new();
    for name in &plan.changed {
        let Some(entry) = manifest.components.get(name) else { continue };
        install_component(components_dir, name, entry)?;
        updated.push(name.clone());
    }
    Ok(updated)
}

/// Read the installed version of a component, if any.
pub fn installed_version(components_dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(components_dir.join(name).join("version"))
        .ok()
        .map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable() {
        assert_eq!(
            sha256_bytes(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn plan_detects_changed_components() {
        let dir = std::env::temp_dir().join(format!("maple-updater-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bar")).unwrap();
        std::fs::write(dir.join("bar/bar"), b"old").unwrap();

        let mut components = HashMap::new();
        components.insert(
            "bar".to_string(),
            ComponentEntry {
                version: "0.2.0".into(),
                sha256: sha256_bytes(b"new"),
                url: "http://example.invalid/bar".into(),
                size: 3,
            },
        );
        components.insert(
            "dock".to_string(),
            ComponentEntry {
                version: "0.1.0".into(),
                sha256: sha256_bytes(b"dock"),
                url: "http://example.invalid/dock".into(),
                size: 4,
            },
        );
        let manifest = Manifest {
            version: "0.2.0".into(),
            channel: "stable".into(),
            notes: String::new(),
            components,
        };
        let plan = plan_updates(&manifest, &dir);
        assert_eq!(plan.changed, vec!["bar".to_string(), "dock".to_string()]);
        assert!(plan.unchanged.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Roll a component back to its previous binary (`.bak`).
pub fn rollback_component(components_dir: &Path, name: &str) -> Result<PathBuf> {
    let dir = components_dir.join(name);
    let backup = dir.join(format!("{name}.bak"));
    let final_path = component_path(components_dir, name);
    if !backup.exists() {
        anyhow::bail!("no backup available for {name}");
    }
    std::fs::copy(&backup, &final_path)?;
    Ok(final_path)
}

/// Send a desktop notification through `notify-send` (best effort).
pub fn notify(summary: &str, body: &str) {
    let _ = std::process::Command::new("notify-send")
        .args(["-a", "maple-shell", summary, body])
        .output();
}

/// Check for updates and notify the user when any component changed.
/// Returns the plan so callers can act on it.
pub fn check_and_notify(repository: &str, channel: &str) -> Result<UpdatePlan> {
    let url = default_manifest_url(repository, channel);
    let manifest = fetch_manifest(&url)?;
    let dir = default_components_dir();
    let plan = plan_updates(&manifest, &dir);
    if plan.has_updates() {
        notify(
            "maple-shell: actualizaciones disponibles",
            &format!(
                "{} componente(s): {}",
                plan.changed.len(),
                plan.changed.join(", ")
            ),
        );
    }
    Ok(plan)
}
