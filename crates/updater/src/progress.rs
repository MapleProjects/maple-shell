//! Shared progress state for long-running update jobs.
//!
//! The settings panel paints on the UI thread and must never block, but an
//! update takes minutes (a `cargo build --release` alone is ~15 s, a full
//! `pacman -Su` can be minutes). The job therefore runs on a worker thread and
//! publishes its state here; the panel polls [`snapshot`] on every frame and
//! draws a progress bar from it.
//!
//! Two different things are tracked:
//!
//! * a **check** — asking GitHub / pacman / AUR / Flatpak what is pending. It
//!   is short but network-bound, and the UI must show "buscando…" instead of
//!   offering a button for something it has not measured yet.
//! * a **job** — actually downloading and installing. It reports a [`Stage`]
//!   so the bar can say whether it is downloading or installing, which is what
//!   the user asked to see.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// What kind of job is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// maple-shell itself (git pull + cargo build + install + restart).
    Shell,
    /// The machine (pacman + AUR + Flatpak).
    System,
    /// Automatic rebuild of AUR packages linked against an older Qt.
    ///
    /// Its own variant so it does not collide with a system update: the two
    /// are independent, and a repair must not hide the "update" button.
    QtRepair,
}

/// Which part of a job is running. Drives the label and the bar colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Asking what is pending. No bar yet, just a spinner.
    Checking,
    /// Fetching packages / sources.
    Downloading,
    /// Writing packages to disk.
    Installing,
    /// Compiling (shell only).
    Building,
    /// Restarting the shell (shell only).
    Restarting,
    /// Finished, successfully or not.
    Done,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Checking => "Buscando actualizaciones",
            Stage::Downloading => "Descargando",
            Stage::Installing => "Instalando",
            Stage::Building => "Compilando",
            Stage::Restarting => "Reiniciando",
            Stage::Done => "Listo",
        }
    }
}

/// State of the current (or last) check/job.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// True while a job (download/install) is running.
    pub running: bool,
    /// True while a check is running.
    pub checking: bool,
    /// Which job.
    pub job: Option<Job>,
    /// Current stage.
    pub stage: Option<Stage>,
    /// Human label of the current phase ("Descargando", "Instalando AUR"…).
    pub phase: String,
    /// Fraction 0..1 of the whole job.
    pub fraction: f32,
    /// Extra detail (command being run, package list…).
    pub detail: String,
    /// Final message when the job finished, success or failure.
    pub result: Option<String>,
    /// True when the last finished job failed.
    pub failed: bool,
}

impl Progress {
    /// True while anything is in flight (check or job).
    pub fn busy(&self) -> bool {
        self.running || self.checking
    }
}

struct Shared {
    progress: Mutex<Progress>,
    /// Last git plan produced by a "check for shell updates" run. Kept apart
    /// from `Progress` because it is structured data the panel renders, not a
    /// status line.
    plan: Mutex<Option<crate::git::GitPlan>>,
    /// Bumped on every change so the UI can tell "something moved" without
    /// comparing the whole struct.
    generation: AtomicU64,
    /// Single-flight guard: only one check or job at a time.
    busy: AtomicBool,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared {
        progress: Mutex::new(Progress::default()),
        plan: Mutex::new(None),
        generation: AtomicU64::new(0),
        busy: AtomicBool::new(false),
    })
}

/// Current state, cheap to call every frame.
pub fn snapshot() -> Progress {
    shared()
        .progress
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// Bumped on every state change; the panel repaints when it moves.
pub fn generation() -> u64 {
    shared().generation.load(Ordering::Relaxed)
}

/// True while a job is running. Used to refuse starting a second one.
pub fn is_running() -> bool {
    shared().busy.load(Ordering::Relaxed)
}

/// Try to claim the single slot for a job. Returns false when one is running.
pub fn try_start(job: Job) -> bool {
    if shared().busy.swap(true, Ordering::SeqCst) {
        return false;
    }
    update(|p| {
        p.running = true;
        p.checking = false;
        p.job = Some(job);
        // The stage is set by the first `set_stage` from the worker: guessing
        // "Descargando" here showed the wrong label for a job that starts by
        // compiling.
        p.stage = None;
        p.phase = "Iniciando".into();
        p.fraction = 0.0;
        p.detail.clear();
        p.result = None;
        p.failed = false;
    });
    true
}

/// Try to claim the slot for a check. Returns false when something is running.
pub fn try_start_check(job: Job) -> bool {
    if shared().busy.swap(true, Ordering::SeqCst) {
        return false;
    }
    update(|p| {
        p.running = false;
        p.checking = true;
        p.job = Some(job);
        p.stage = Some(Stage::Checking);
        p.phase = Stage::Checking.label().into();
        p.fraction = 0.0;
        p.detail.clear();
        p.result = None;
        p.failed = false;
    });
    true
}

/// Publish a stage change from the worker thread.
pub fn set_stage(stage: Stage, label: &str, fraction: f32, detail: &str) {
    update(|p| {
        p.stage = Some(stage);
        p.phase = label.to_string();
        p.fraction = fraction.clamp(0.0, 1.0);
        p.detail = detail.to_string();
    });
}

/// Publish a phase change from the worker thread (keeps the current stage).
pub fn set_phase(phase: &str, fraction: f32, detail: &str) {
    update(|p| {
        p.phase = phase.to_string();
        p.fraction = fraction.clamp(0.0, 1.0);
        p.detail = detail.to_string();
    });
}

/// Mark a check finished. `message` is shown in the panel.
pub fn finish_check(message: &str, failed: bool) {
    update(|p| {
        p.checking = false;
        p.stage = Some(Stage::Done);
        p.phase = if failed { "Error".into() } else { "Listo".into() };
        p.result = Some(message.to_string());
        p.failed = failed;
    });
    shared().busy.store(false, Ordering::SeqCst);
}

/// Mark the job finished. `message` is shown in the panel.
pub fn finish(message: &str, failed: bool) {
    update(|p| {
        p.running = false;
        p.checking = false;
        p.fraction = 1.0;
        p.stage = Some(Stage::Done);
        p.phase = if failed { "Error".into() } else { "Listo".into() };
        p.result = Some(message.to_string());
        p.failed = failed;
    });
    shared().busy.store(false, Ordering::SeqCst);
}

/// Publish the plan from a finished check.
pub fn set_plan(plan: crate::git::GitPlan) {
    if let Ok(mut g) = shared().plan.lock() {
        *g = Some(plan);
    }
    shared().generation.fetch_add(1, Ordering::Relaxed);
}

/// Last known plan, if a check has run.
pub fn plan() -> Option<crate::git::GitPlan> {
    shared().plan.lock().ok().and_then(|g| g.clone())
}

fn update(f: impl FnOnce(&mut Progress)) {
    if let Ok(mut g) = shared().progress.lock() {
        f(&mut g);
    }
    shared().generation.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_job_is_refused_while_one_runs() {
        // The slot is process-wide, so this test owns it: start, check, finish.
        assert!(try_start(Job::Shell), "first job must be accepted");
        assert!(is_running());
        assert!(!try_start(Job::System), "second job must be refused");
        assert!(!try_start_check(Job::System), "a check must be refused too");
        finish("ok", false);
        assert!(!is_running());
        assert!(try_start(Job::System), "slot must be free again");
        finish("ok", false);
    }

    #[test]
    fn a_check_marks_the_state_as_checking_not_running() {
        assert!(try_start_check(Job::System));
        let s = snapshot();
        assert!(s.checking, "a check must set `checking`");
        assert!(!s.running, "a check is not a job");
        assert!(s.busy(), "busy() must cover both");
        assert_eq!(s.stage, Some(Stage::Checking));
        finish_check("al día", false);
        let s = snapshot();
        assert!(!s.checking);
        assert!(!s.busy());
        assert_eq!(s.result.as_deref(), Some("al día"));
    }

    #[test]
    fn stage_updates_are_visible_in_the_snapshot() {
        assert!(try_start(Job::System));
        set_stage(Stage::Downloading, "Descargando pacman", 0.2, "pacman -Syuw");
        let s = snapshot();
        assert_eq!(s.stage, Some(Stage::Downloading));
        assert_eq!(s.phase, "Descargando pacman");
        assert!((s.fraction - 0.2).abs() < 1e-6);
        assert_eq!(s.detail, "pacman -Syuw");
        assert!(s.running);
        set_stage(Stage::Installing, "Instalando pacman", 0.5, "pacman -Su");
        assert_eq!(snapshot().stage, Some(Stage::Installing));
        finish("listo", false);
        let s = snapshot();
        assert!(!s.running);
        assert_eq!(s.result.as_deref(), Some("listo"));
        assert!(!s.failed);
    }

    #[test]
    fn generation_moves_on_every_change() {
        let a = generation();
        set_phase("x", 0.1, "");
        assert!(generation() > a);
    }
}
