//! System updates: pacman, AUR and Flatpak behind one entry point.
//!
//! The panel used to print "Actualiza con: sudo pacman -Syu · yay -Sua" and
//! leave the user to type it. This module does the work: it counts what is
//! pending in each source and applies everything with a single call, reporting
//! progress so the UI can draw a bar.
//!
//! Each source is split in two steps so the bar can show what is really
//! happening:
//!
//! 1. **download** — `pacman -Syuw` / `yay -Syua --noconfirm` fetch the
//!    packages without touching the system;
//! 2. **install** — `pacman -Su` / `yay -Sua --noconfirm` write them.
//!
//! The commands run strictly one after another: the next one starts only when
//! the previous finished, which is what the user asked for ("el propio shell
//! lanzará los comandos secuencialmente una vez el anterior se complete").
//!
//! AUR is the delicate one: `yay`/`paru` ask about clean builds and about
//! editing PKGBUILDs. Every prompt is answered "yes" up front
//! (`--noconfirm --answerclean All --answerdiff None --answeredit None`) so the
//! run never stops waiting for input the panel cannot provide.
//!
//! Flatpak is included because this machine syncs it from an ALPM hook
//! (`/etc/pacman.d/hooks/95-flatpak-update.hook`), so a pacman transaction
//! already updates Flatpak apps; the count is shown so the user can see it.

use crate::progress::Stage;
use std::process::Command;

/// Pending updates per source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemCounts {
    pub pacman: usize,
    pub aur: usize,
    pub flatpak: usize,
}

impl SystemCounts {
    pub fn total(&self) -> usize {
        self.pacman + self.aur + self.flatpak
    }
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// Which package helper is available for AUR work.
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

fn count_lines(cmd: &str, args: &[&str]) -> usize {
    Command::new(cmd)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

/// Count pending updates in every source. Network-bound (pacman -Sy databases
/// and the AUR RPC), so callers must run it off the UI thread.
pub fn counts() -> SystemCounts {
    let pacman = count_lines("checkupdates", &[]);
    let aur = aur_helper()
        .map(|h| count_lines(h, &["-Qua"]))
        .unwrap_or(0);
    let flatpak = count_lines("flatpak", &["remote-ls", "--updates"]);
    SystemCounts { pacman, aur, flatpak }
}

/// Result of a system update run.
#[derive(Debug, Clone, Default)]
pub struct SystemReport {
    pub pacman_ok: bool,
    pub aur_ok: bool,
    pub flatpak_ok: bool,
    /// Last error line, if any step failed.
    pub error: Option<String>,
}

impl SystemReport {
    pub fn all_ok(&self) -> bool {
        self.error.is_none()
    }
}

/// Run one command, reporting success. Never blocks on a password prompt:
/// `sudo -n` fails fast when the user has no passwordless sudo, instead of
/// hanging the whole update behind an invisible prompt.
fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("error desconocido")
        .trim()
        .to_string();
    Err(format!("{cmd}: {last}"))
}

/// Run one command while creeping the progress bar through its slice.
///
/// pacman and yay print progress bars of their own, but parsing them is
/// fragile and they are hidden anyway (the panel shows its own bar). Instead
/// the bar eases towards the end of the slice while the command runs, so the
/// user can see the step is alive instead of staring at a frozen 0 %.
fn run_with_progress(
    cmd: &str,
    args: &[&str],
    progress: &mut dyn FnMut(Stage, &str, f32, &str),
    stage: Stage,
    label: &str,
    base: f32,
    span: f32,
) -> Result<(), String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("{cmd}: {e}"))?;
    let mut step = 0.0f32;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    progress(stage, label, base + span, "");
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                let last = err
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("error desconocido")
                    .trim()
                    .to_string();
                return Err(format!("{cmd}: {last}"));
            }
            Ok(None) => {
                step = (step + 0.02).min(0.9);
                progress(stage, label, base + span * step, "");
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            Err(e) => return Err(format!("{cmd}: {e}")),
        }
    }
}

/// Arguments for the AUR helper that answer every prompt up front.
///
/// `yay`/`paru` ask whether to clean the build dir, show the diff and edit the
/// PKGBUILD. The panel cannot answer those, so the run would hang forever.
/// "Always accept the changes" is what the user asked for.
fn aur_args(helper: &str, action: &str) -> Vec<String> {
    let mut args = vec![action.to_string(), "--noconfirm".to_string()];
    if helper == "yay" {
        args.push("--answerclean".into());
        args.push("All".into());
        args.push("--answerdiff".into());
        args.push("None".into());
        args.push("--answeredit".into());
        args.push("None".into());
    } else {
        // paru uses a single flag for the same behaviour.
        args.push("--batchinstall".into());
        args.push("--skipreview".into());
    }
    args
}

/// Apply every pending update: pacman, then AUR, then Flatpak.
///
/// `progress` receives (stage, label, fraction 0..1, detail). The commands run
/// strictly sequentially: each one starts only after the previous finished.
pub fn apply(progress: &mut dyn FnMut(Stage, &str, f32, &str)) -> SystemReport {
    let mut report = SystemReport::default();

    // ---- pacman: sync, download, install ----
    progress(Stage::Downloading, "Sincronizando bases de datos", 0.02, "pacman -Sy");
    let _ = run("sudo", &["-n", "pacman", "-Sy", "--noconfirm"]);

    let _ = run_with_progress(
        "sudo",
        &["-n", "pacman", "-Syuw", "--noconfirm"],
        progress,
        Stage::Downloading,
        "Descargando pacman",
        0.05,
        0.20,
    );

    match run_with_progress(
        "sudo",
        &["-n", "pacman", "-Su", "--noconfirm"],
        progress,
        Stage::Installing,
        "Instalando pacman",
        0.25,
        0.30,
    ) {
        Ok(()) => report.pacman_ok = true,
        Err(e) => report.error = Some(e),
    }

    // ---- AUR: download, then install ----
    if let Some(helper) = aur_helper() {
        let dl = aur_args(helper, "-Syua");
        let dl_refs: Vec<&str> = dl.iter().map(|s| s.as_str()).collect();
        let _ = run_with_progress(
            helper,
            &dl_refs,
            progress,
            Stage::Downloading,
            "Descargando AUR",
            0.55,
            0.15,
        );

        let inst = aur_args(helper, "-Sua");
        let inst_refs: Vec<&str> = inst.iter().map(|s| s.as_str()).collect();
        match run_with_progress(
            helper,
            &inst_refs,
            progress,
            Stage::Installing,
            "Instalando AUR",
            0.70,
            0.20,
        ) {
            Ok(()) => report.aur_ok = true,
            Err(e) => {
                if report.error.is_none() {
                    report.error = Some(e);
                }
            }
        }
    } else {
        report.aur_ok = true;
    }

    // ---- Flatpak ----
    match run_with_progress(
        "flatpak",
        &["update", "-y", "--noninteractive"],
        progress,
        Stage::Installing,
        "Instalando Flatpak",
        0.90,
        0.08,
    ) {
        Ok(()) => report.flatpak_ok = true,
        Err(e) => {
            if report.error.is_none() {
                report.error = Some(e);
            }
        }
    }

    progress(Stage::Done, "Listo", 1.0, "sistema actualizado");
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_total_adds_every_source() {
        let c = SystemCounts { pacman: 3, aur: 2, flatpak: 1 };
        assert_eq!(c.total(), 6);
        assert!(!c.is_empty());
        assert!(SystemCounts::default().is_empty());
    }

    #[test]
    fn aur_args_answer_every_prompt() {
        // yay asks about clean/diff/edit; all three must be answered or the
        // run hangs waiting for input the panel cannot give.
        let yay = aur_args("yay", "-Sua");
        assert!(yay.contains(&"--noconfirm".to_string()));
        assert!(yay.contains(&"--answerclean".to_string()));
        assert!(yay.contains(&"--answerdiff".to_string()));
        assert!(yay.contains(&"--answeredit".to_string()));
        // paru uses its own flags.
        let paru = aur_args("paru", "-Sua");
        assert!(paru.contains(&"--noconfirm".to_string()));
        assert!(paru.contains(&"--skipreview".to_string()));
    }
}
