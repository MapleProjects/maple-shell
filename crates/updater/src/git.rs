//! Git-based updater for maple-shell itself.
//!
//! The old manifest updater assumed each component (bar, dock, …) was a
//! separate binary published as a GitHub release asset. That is not how this
//! project is built: `maple-shell` is ONE binary that contains every module, so
//! `~/.local/share/maple-shell/components/<name>/<name>` never exists and the
//! panel showed "no instalado" for every component forever.
//!
//! This module replaces that with what the project actually is: a git
//! checkout. It asks GitHub what changed since the installed commit, maps the
//! changed files to workspace crates, and rebuilds only when something really
//! changed. Cargo's own incremental build then recompiles just the crates that
//! were touched.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What changed upstream since the installed commit.
#[derive(Debug, Clone, Default)]
pub struct GitPlan {
    pub repo: PathBuf,
    pub branch: String,
    /// Short sha of the installed commit.
    pub local: String,
    /// Short sha of the upstream commit.
    pub remote: String,
    /// Commits the local checkout is behind.
    pub behind: usize,
    /// Files that differ between the two commits.
    pub changed_files: Vec<String>,
    /// Workspace crates touched by those files (`core`, `modules`, …).
    pub changed_crates: Vec<String>,
}

impl GitPlan {
    pub fn up_to_date(&self) -> bool {
        self.behind == 0
    }
    /// One-line summary for the panel.
    pub fn summary(&self) -> String {
        if self.up_to_date() {
            return format!("Al día · {}", self.local);
        }
        if self.changed_crates.is_empty() {
            format!("{} commit(s) nuevos · {}", self.behind, self.local)
        } else {
            format!(
                "{} commit(s) nuevos · {}",
                self.behind,
                self.changed_crates.join(", ")
            )
        }
    }
}

/// Locate the git checkout of maple-shell.
///
/// Order: explicit config path, `MAPLE_SHELL_REPO`, the directory the running
/// binary was built from (recorded at compile time), then the usual dev
/// locations. Returns `None` when the shell was installed from a package and
/// there is no checkout to update from.
pub fn repo_dir(configured: Option<&str>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = configured {
        candidates.push(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("MAPLE_SHELL_REPO") {
        candidates.push(PathBuf::from(p));
    }
    // `CARGO_MANIFEST_DIR` of the crate that compiled this code: the workspace
    // root is two levels up from crates/updater.
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join("Proyectos/maple-shell"));
        candidates.push(home.join("maple-shell"));
    }
    for c in candidates {
        if is_repo(&c) {
            return Some(c.canonicalize().unwrap_or(c));
        }
    }
    None
}

fn is_repo(path: &Path) -> bool {
    path.join(".git").exists() && path.join("Cargo.toml").exists()
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    if !out.status.success() {
        anyhow::bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Fetch from origin and compare the local HEAD with the upstream branch.
///
/// Network-bound (one `git fetch`), so callers must run it off the UI thread.
pub fn plan(repo: &Path) -> Result<GitPlan> {
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "main".into());
    git(repo, &["fetch", "--quiet", "origin"])?;

    let local = git(repo, &["rev-parse", "--short", "HEAD"])?.trim().to_string();
    let upstream_ref = format!("origin/{branch}");
    let remote = git(repo, &["rev-parse", "--short", &upstream_ref])?.trim().to_string();

    let behind: usize = git(repo, &["rev-list", "--count", &format!("HEAD..{upstream_ref}")])?
        .trim()
        .parse()
        .unwrap_or(0);

    let mut changed_files = Vec::new();
    let mut changed_crates = Vec::new();
    if behind > 0 {
        let diff = git(repo, &["diff", "--name-only", &format!("HEAD..{upstream_ref}")])?;
        for line in diff.lines().filter(|l| !l.trim().is_empty()) {
            changed_files.push(line.to_string());
            if let Some(crate_name) = crate_of(line) {
                if !changed_crates.contains(&crate_name) {
                    changed_crates.push(crate_name);
                }
            }
        }
        changed_crates.sort();
    }

    Ok(GitPlan {
        repo: repo.to_path_buf(),
        branch,
        local,
        remote,
        behind,
        changed_files,
        changed_crates,
    })
}

/// Map a repository path to the workspace crate it belongs to.
///
/// `crates/modules/src/settings.rs` -> `modules`. Files outside `crates/`
/// (Cargo.toml, install.sh, docs) return `None`: they do not map to a crate
/// but still force a rebuild, which the caller handles by checking
/// `changed_files`.
pub fn crate_of(path: &str) -> Option<String> {
    let mut parts = path.split('/');
    if parts.next()? != "crates" {
        return None;
    }
    parts.next().map(|s| s.to_string())
}

/// Progress phases reported while applying an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Pull,
    Build,
    Install,
    Restart,
    Done,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Pull => "Descargando cambios",
            Phase::Build => "Compilando",
            Phase::Install => "Instalando",
            Phase::Restart => "Reiniciando la shell",
            Phase::Done => "Listo",
        }
    }
    /// Fraction of the whole operation this phase starts at.
    pub fn base(self) -> f32 {
        match self {
            Phase::Pull => 0.05,
            Phase::Build => 0.20,
            Phase::Install => 0.85,
            Phase::Restart => 0.93,
            Phase::Done => 1.0,
        }
    }
    /// Stage the UI shows for this phase.
    pub fn stage(self) -> crate::progress::Stage {
        use crate::progress::Stage;
        match self {
            Phase::Pull => Stage::Downloading,
            Phase::Build => Stage::Building,
            Phase::Install => Stage::Installing,
            Phase::Restart => Stage::Restarting,
            Phase::Done => Stage::Done,
        }
    }
}

/// What `apply` did.
#[derive(Debug, Clone, Default)]
pub struct ApplyReport {
    pub pulled: bool,
    pub built: bool,
    pub installed: bool,
    pub restarted: bool,
    pub crates: Vec<String>,
}

/// Pull, rebuild and install.
///
/// `progress` is called with (phase, fraction 0..1, detail). It runs on the
/// caller's thread, so the caller decides how to surface it.
pub fn apply(repo: &Path, progress: &mut dyn FnMut(Phase, f32, &str)) -> Result<ApplyReport> {
    let mut report = ApplyReport::default();

    progress(Phase::Pull, Phase::Pull.base(), "git pull");
    let before = git(repo, &["rev-parse", "HEAD"])?;
    git(repo, &["pull", "--ff-only", "--quiet"])?;
    let after = git(repo, &["rev-parse", "HEAD"])?;
    report.pulled = before != after;

    // Which crates changed between the two commits, so the report can say what
    // was rebuilt instead of a generic "updated".
    if report.pulled {
        let diff = git(repo, &["diff", "--name-only", &format!("{before}..{after}")])?;
        for line in diff.lines() {
            if let Some(c) = crate_of(line) {
                if !report.crates.contains(&c) {
                    report.crates.push(c);
                }
            }
        }
        report.crates.sort();
    }

    if !report.pulled {
        progress(Phase::Done, 1.0, "sin cambios");
        return Ok(report);
    }

    progress(Phase::Build, Phase::Build.base(), "cargo build --release");
    let status = Command::new("cargo")
        .current_dir(repo)
        .args(["build", "--release"])
        .status()
        .context("running cargo build")?;
    if !status.success() {
        anyhow::bail!("cargo build --release failed");
    }
    report.built = true;

    progress(Phase::Install, Phase::Install.base(), "instalando binario");
    let built = repo.join("target/release/maple-shell");
    let dest = install_path();
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(&built, &dest)
        .with_context(|| format!("copying {} to {}", built.display(), dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
    }
    report.installed = true;

    progress(Phase::Restart, Phase::Restart.base(), "systemctl --user restart");
    let ok = Command::new("systemctl")
        .args(["--user", "restart", "maple-shell"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    report.restarted = ok;

    progress(Phase::Done, 1.0, "actualizado");
    Ok(report)
}

/// Where the installed binary lives.
pub fn install_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".local/bin/maple-shell")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_of_maps_workspace_paths() {
        assert_eq!(crate_of("crates/modules/src/settings.rs").as_deref(), Some("modules"));
        assert_eq!(crate_of("crates/core/src/lib.rs").as_deref(), Some("core"));
        assert_eq!(crate_of("Cargo.toml"), None);
        assert_eq!(crate_of("docs/README.md"), None);
    }

    #[test]
    fn plan_summary_reports_crates() {
        let p = GitPlan {
            behind: 3,
            local: "abc1234".into(),
            changed_crates: vec!["core".into(), "modules".into()],
            ..Default::default()
        };
        let s = p.summary();
        assert!(s.contains("3 commit"), "{s}");
        assert!(s.contains("core, modules"), "{s}");
        assert!(!p.up_to_date());
    }

    #[test]
    fn up_to_date_plan_has_no_changes() {
        let p = GitPlan { local: "abc1234".into(), ..Default::default() };
        assert!(p.up_to_date());
        assert!(p.summary().contains("Al día"));
    }
}
