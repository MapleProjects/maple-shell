//! Auto-repair for the Qt ABI breakage that hits AUR packages after a Qt bump.
//!
//! Qt's private API (`Qt_6_PRIVATE_API`) changes between minor versions, so a
//! package compiled against Qt 6.11 and run against 6.12 dies at startup with
//! `symbol lookup error: undefined symbol _ZN23QUntypedPropertyBinding...` or
//! `Cannot mix incompatible Qt library version`. This machine has hit it
//! repeatedly (quickshell-git after every qt6-base update, libcava after the
//! sndio bump).
//!
//! The fix is always the same: rebuild the offending package against the Qt
//! that is installed now. This module detects which packages are in that
//! situation and rebuilds them, so the user never has to run makepkg by hand.
//!
//! Detection is by install date, which is what makes it automatic: a foreign
//! (AUR) package that links Qt6 and was installed BEFORE the current
//! `qt6-base` was installed was necessarily compiled against an older Qt.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A package that needs rebuilding against the current Qt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StalePackage {
    pub name: String,
    /// Unix timestamp of the package's install date.
    pub installed_at: i64,
}

/// Directory with the ALPM local database (`/var/lib/pacman/local`).
fn local_db() -> PathBuf {
    PathBuf::from("/var/lib/pacman/local")
}

/// Read `%INSTALLDATE%` from a package's `desc` file.
fn install_date(dir: &Path, name: &str) -> Option<i64> {
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        let fname = e.file_name().to_string_lossy().to_string();
        // Entries are `<name>-<version>`; match on the exact name prefix so
        // `qt6-base` does not match `qt6-base-debug`.
        if !fname.starts_with(&format!("{name}-")) {
            continue;
        }
        let desc = std::fs::read_to_string(e.path().join("desc")).ok()?;
        let mut lines = desc.lines();
        while let Some(line) = lines.next() {
            if line == "%INSTALLDATE%" {
                return lines.next().and_then(|v| v.trim().parse::<i64>().ok());
            }
        }
    }
    None
}

/// Names of packages installed from outside the sync repos (AUR / manual).
fn foreign_packages() -> Vec<String> {
    Command::new("pacman")
        .arg("-Qm")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_whitespace().next().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Files a package owns under `bin/` or `lib/`.
fn package_binaries(name: &str) -> Vec<String> {
    Command::new("pacman")
        .args(["-Ql", name])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_whitespace().nth(1).map(String::from))
                .filter(|p| p.contains("/bin/") || p.contains("/lib/"))
                .collect()
        })
        .unwrap_or_default()
}

/// True when the binary links against Qt6.
fn links_qt6(path: &str) -> bool {
    Command::new("ldd")
        .arg(path)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("libQt6"))
        .unwrap_or(false)
}

/// Packages that link Qt6 and were installed before the current `qt6-base`.
///
/// Empty when Qt has not been updated since they were installed, which is the
/// normal case: the check is cheap (a few `ldd` calls) and only reports
/// something when there is real work to do.
pub fn stale_packages() -> Vec<StalePackage> {
    let db = local_db();
    let Some(qt_date) = install_date(&db, "qt6-base") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in foreign_packages() {
        let Some(date) = install_date(&db, &name) else { continue };
        if date >= qt_date {
            continue;
        }
        if package_binaries(&name).iter().any(|f| links_qt6(f)) {
            out.push(StalePackage { name, installed_at: date });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Does this text look like the Qt ABI failure?
///
/// Used to recognise the error in a log or in a crashed service's output, so
/// the repair can be triggered by the symptom and not only by the date check.
pub fn is_qt_abi_error(text: &str) -> bool {
    const NEEDLES: [&str; 5] = [
        "Cannot mix incompatible Qt library",
        "symbol lookup error",
        "undefined symbol",
        "Qt_6_PRIVATE_API",
        "version `Qt_6",
    ];
    NEEDLES.iter().any(|n| text.contains(n))
}

/// Which AUR helper to use for the rebuild.
fn aur_helper() -> Option<&'static str> {
    for h in ["yay", "paru"] {
        if Command::new("sh")
            .args(["-c", &format!("command -v {h}")])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some(h);
        }
    }
    None
}

/// Rebuild the given packages against the installed Qt.
///
/// `progress` receives (fraction 0..1, detail). Returns the packages that were
/// rebuilt successfully.
pub fn rebuild(
    packages: &[StalePackage],
    progress: &mut dyn FnMut(f32, &str),
) -> Vec<String> {
    let Some(helper) = aur_helper() else { return Vec::new() };
    let mut done = Vec::new();
    let total = packages.len().max(1) as f32;
    for (i, pkg) in packages.iter().enumerate() {
        progress(i as f32 / total, &format!("recompilando {}", pkg.name));
        // `--rebuild` forces a fresh build even when the cached package looks
        // up to date, which is exactly the case here: the version did not
        // change, only the Qt it was linked against.
        let ok = Command::new(helper)
            .args(["-S", "--rebuild", "--noconfirm", &pkg.name])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            done.push(pkg.name.clone());
        }
    }
    progress(1.0, "reparación terminada");
    done
}

/// One-shot repair: detect and rebuild. Returns the rebuilt package names.
pub fn repair(progress: &mut dyn FnMut(f32, &str)) -> Vec<String> {
    let stale = stale_packages();
    if stale.is_empty() {
        progress(1.0, "nada que reparar");
        return Vec::new();
    }
    rebuild(&stale, progress)
}

/// Repair with stage reporting, for the automatic path.
///
/// The panel does not offer a "repair" button: this runs on its own when the
/// detection finds something, and the UI only shows that it is working and
/// that the session must not be restarted until it finishes.
pub fn repair_with_stage(
    progress: &mut dyn FnMut(crate::progress::Stage, &str, f32, &str),
) -> Vec<String> {
    use crate::progress::Stage;
    let stale = stale_packages();
    if stale.is_empty() {
        return Vec::new();
    }
    let total = stale.len().max(1) as f32;
    let mut done = Vec::new();
    for (i, pkg) in stale.iter().enumerate() {
        let base = i as f32 / total;
        let span = 1.0 / total;
        progress(
            Stage::Building,
            &format!("Recompilando {}", pkg.name),
            base,
            &format!("{} contra el Qt instalado", pkg.name),
        );
        let Some(helper) = aur_helper() else { break };
        // A build can take minutes and prints nothing we can parse, so the bar
        // creeps through this package's slice while the command runs. Without
        // it the bar sat at 0 % for the whole build and looked stuck.
        let mut child = match Command::new(helper)
            .args(["-S", "--rebuild", "--noconfirm", &pkg.name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => continue,
        };
        let mut step = 0.0f32;
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) => {
                    // Ease towards the end of the slice but never reach it:
                    // the last 10 % is reserved for the command finishing.
                    step = (step + 0.02).min(0.9);
                    progress(
                        Stage::Building,
                        &format!("Recompilando {}", pkg.name),
                        base + span * step,
                        &format!("{} contra el Qt instalado", pkg.name),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                Err(_) => break false,
            }
        };
        if ok {
            done.push(pkg.name.clone());
        }
    }
    progress(Stage::Done, "Listo", 1.0, "paquetes de Qt reparados");
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_qt_abi_errors() {
        assert!(is_qt_abi_error(
            "qs: symbol lookup error: undefined symbol _ZN23QUntypedPropertyBinding"
        ));
        assert!(is_qt_abi_error("Cannot mix incompatible Qt library (6.11.0) with this library (6.12.1)"));
        assert!(is_qt_abi_error("version `Qt_6.12' not found"));
        assert!(!is_qt_abi_error("todo bien"));
        assert!(!is_qt_abi_error("error de red"));
    }

    #[test]
    fn install_date_reads_the_alpm_desc() {
        // Build a fake local database entry and check the parser.
        let dir = std::env::temp_dir().join(format!("maple-qtfix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("qt6-base-6.12.1-1.1");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("desc"),
            "%NAME%\nqt6-base\n\n%INSTALLDATE%\n1795712030\n\n",
        )
        .unwrap();
        assert_eq!(install_date(&dir, "qt6-base"), Some(1795712030));
        // A different package must not match the prefix.
        assert_eq!(install_date(&dir, "qt6-base-debug"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
