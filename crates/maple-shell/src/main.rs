//! `maple-shell` — supervisor and CLI.
//!
//! Subcommands:
//!   maple-shell run [module]   run the supervisor (or a single module)
//!   maple-shell bar|dock|notifications|osd|overview|lock|wallpaper|settings
//!   maple-shell update check   compare installed components with the manifest
//!   maple-shell update apply   download + swap only changed components
//!   maple-shell import         migrate end4-pC/caelestia config
//!   maple-shell theme          print the resolved theme as JSON

use anyhow::Result;
use maple_config::Config;
use maple_core::LayerApp;
use maple_ipc::BusServer;
use std::process::Command;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("run");

    match cmd {
        "run" => {
            if let Some(module) = args.get(1) {
                run_module(module)
            } else {
                run_supervisor()
            }
        }
        "bar" => run_module("bar"),
        "dock" => run_module("dock"),
        "notifications" => run_module("notifications"),
        "osd" => run_module("osd"),
        "overview" => run_module("overview"),
        "launcher" => run_module("launcher"),
        "lock" => run_module("lock"),
        "wallpaper" => run_module("wallpaper"),
        "settings" => run_module("settings"),
        "wifi" => run_module("wifi"),
        "session" => run_module("session"),
        "sidebar" => run_module("sidebar"),
        "sidedock" => run_module("sidedock"),
        "media" => run_module("media"),
        "polkit" => run_module("polkit"),
        "resources" => run_module("resources"),
        "corners" => run_module("corners"),
        "background" => run_module("background"),
        "toggle-launcher" => toggle_module("launcher"),
        "toggle-settings" => toggle_module("settings"),
        "toggle-wifi" => toggle_module("wifi"),
        "toggle-session" => toggle_module("session"),
        "toggle-sidebar" => toggle_module("sidebar"),
        "toggle-media" => toggle_module("media"),
        "toggle-resources" => toggle_module("resources"),
        "update" => {
            let action = args.get(1).map(|s| s.as_str()).unwrap_or("check");
            update_cmd(action, &args)
        }
        "import" => import_cmd(),
        "theme" => {
            let cfg = Config::load()?;
            let theme = cfg.theme();
            println!("{}", serde_json::to_string_pretty(&theme)?);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            eprintln!("unknown command: {other}");
            print_help();
            std::process::exit(2);
        }
    }
}

fn print_help() {
    println!(
        "maple-shell — native Rust shell for Hyprland\n\n\
         USAGE:\n  \
         maple-shell run [module]     run supervisor or a single module\n  \
         maple-shell bar|dock|notifications|osd|overview|lock|wallpaper|settings|wifi|session|sidebar\n  \
         maple-shell toggle-settings|toggle-wifi|toggle-session|toggle-sidebar\n  \
         maple-shell update check     compare installed components with manifest\n  \
         maple-shell update apply     download + swap changed components\n  \
         maple-shell import           migrate end4-pC/caelestia config\n  \
         maple-shell theme            print resolved theme JSON"
    );
}

fn run_module(name: &str) -> Result<()> {
    let cfg = Config::load()?;
    let theme = cfg.theme();
    // On-demand modules (opened from a `toggle-*` binding) must never run
    // twice: two settings panels stacked on each other is a bug. The lock is
    // held for the whole lifetime of the process and released on exit; a new
    // instance takes over by terminating the previous one.
    let _module_lock = if is_on_demand(name) {
        Some(acquire_module_lock(name)?)
    } else {
        None
    };
    match name {
        "bar" => LayerApp::run(maple_modules::bar::spec(), Box::new(maple_modules::bar::Bar::new()), theme),
        "dock" => LayerApp::run(maple_modules::dock::spec(), Box::new(maple_modules::dock::Dock::new()), theme),
        "notifications" => LayerApp::run(
            maple_modules::notifications::spec(),
            Box::new(maple_modules::notifications::Notifications::new()),
            theme,
        ),
        "osd" => LayerApp::run(maple_modules::osd::spec(), Box::new(maple_modules::osd::Osd::new()), theme),
        "overview" => LayerApp::run(
            maple_modules::overview::spec(),
            Box::new(maple_modules::overview::Overview::new()),
            theme,
        ),
        "lock" => LayerApp::run(maple_modules::lock::spec(), Box::new(maple_modules::lock::Lock::new()), theme),
        "wallpaper" => LayerApp::run(
            maple_modules::wallpaper::spec(),
            Box::new(maple_modules::wallpaper::Wallpaper::new()),
            theme,
        ),
        "settings" => LayerApp::run(
            maple_modules::settings::spec(),
            Box::new(maple_modules::settings::Settings::new()),
            theme,
        ),
        "launcher" => LayerApp::run(
            maple_modules::launcher::spec(),
            Box::new(maple_modules::launcher::Launcher::new()),
            theme,
        ),
        "wifi" => LayerApp::run(
            maple_modules::wifi::spec(),
            Box::new(maple_modules::wifi::WifiMenu::new()),
            theme,
        ),
        "session" => LayerApp::run(
            maple_modules::session::spec(),
            Box::new(maple_modules::session::SessionMenu::new()),
            theme,
        ),
        "sidebar" => LayerApp::run(
            maple_modules::sidebar::spec(),
            Box::new(maple_modules::sidebar::Sidebar::new()),
            theme,
        ),
        "sidedock" => LayerApp::run(
            maple_modules::sidedock::spec(),
            Box::new(maple_modules::sidedock::SideDock::new()),
            theme,
        ),
        "media" => LayerApp::run(
            maple_modules::media::spec(),
            Box::new(maple_modules::media::MediaControls::new()),
            theme,
        ),
        "polkit" => LayerApp::run(
            maple_modules::polkit::spec(),
            Box::new(maple_modules::polkit::Polkit::new()),
            theme,
        ),
        "resources" => LayerApp::run(
            maple_modules::resources::spec(),
            Box::new(maple_modules::resources::ResourcesPanel::new()),
            theme,
        ),
        "corners" => LayerApp::run(
            maple_modules::corners::spec(),
            Box::new(maple_modules::corners::ScreenCorners::new()),
            theme,
        ),
        "background" => LayerApp::run(
            maple_modules::background::spec(),
            Box::new(maple_modules::background::Background::new()),
            theme,
        ),
        other => anyhow::bail!("unknown module: {other}"),
    }
}

/// Toggle an on-demand module: if its pidfile points to a live process, kill
/// it (closing the panel); otherwise spawn it detached.
/// Find a running module process by scanning `/proc/<pid>/cmdline` for
/// `<exe> <name>`. This catches modules spawned by the supervisor, which do
/// not write a pidfile.
/// Modules opened on demand from a `toggle-*` binding. They get a
/// single-instance lock; the resident ones spawned by the supervisor do not.
fn is_on_demand(name: &str) -> bool {
    matches!(
        name,
        "settings" | "wifi" | "session" | "sidebar" | "resources" | "launcher"
    )
}

/// Take the per-module single-instance lock, taking over from a previous
/// instance.
///
/// The `toggle-*` path used to kill only the pid in the pidfile, so a second
/// instance that had been started another way (a manual `maple-shell settings`,
/// a crash of the supervisor that respawned the module…) stayed alive and  the
/// next toggle left both on screen. The lock makes the invariant absolute:
/// exactly one process holds `<name>.lock`, and a new one closes the old one.
fn acquire_module_lock(name: &str) -> Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;

    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let dir = base.join("maple-shell");
    std::fs::create_dir_all(&dir)?;
    let lock_path = dir.join(format!("{name}.lock"));
    let pidfile = dir.join(format!("{name}.pid"));

    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)?;

    let mut locked =
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !locked {
        // Another instance is alive: close it and take its place.
        if let Ok(text) = std::fs::read_to_string(&pidfile) {
            if let Ok(pid) = text.trim().parse::<i32>() {
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
        // Also sweep every other instance by command line: the pidfile may be
        // stale (it only stores the last process that wrote it).
        for pid in find_module_pids(name) {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        // The lock is released when the holder exits; give it a moment.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
        while !locked && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            locked =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        }
        if !locked {
            anyhow::bail!("otra instancia de {name} sigue viva");
        }
    }
    let _ = std::fs::write(&pidfile, std::process::id().to_string());
    Ok(file)
}

/// Every running module process matching `<exe> <name>`.
fn find_module_pids(name: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid) = fname.to_str().and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        if pid == std::process::id() as i32 {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let args: Vec<&str> = cmdline
            .split(|b| *b == 0)
            .filter_map(|s| std::str::from_utf8(s).ok())
            .filter(|s| !s.is_empty())
            .collect();
        if args.len() == 2 && args[1] == name && args[0].ends_with("maple-shell") {
            out.push(pid);
        }
    }
    out
}

fn toggle_module(name: &str) -> Result<()> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let pidfile = base.join(format!("maple-shell/{name}.pid"));

    // 1) Sweep EVERY instance, not just the one the pidfile points to. A stale
    //    pidfile (the last process to write it may have died) used to leave a
    //    second panel on screen, so the next toggle opened yet another one.
    let mut killed = false;
    if let Ok(text) = std::fs::read_to_string(&pidfile) {
        if let Ok(pid) = text.trim().parse::<i32>() {
            if unsafe { libc::kill(pid, 0) } == 0 {
                unsafe { libc::kill(pid, libc::SIGTERM) };
                killed = true;
            }
        }
    }
    for pid in find_module_pids(name) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
        killed = true;
    }
    if killed {
        let _ = std::fs::remove_file(&pidfile);
        return Ok(());
    }

    let exe = std::env::current_exe()?;
    let child = Command::new(&exe)
        .arg(name)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    if let Some(parent) = pidfile.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&pidfile, child.id().to_string());
    Ok(())
}

/// Acquire an exclusive lock so only one supervisor can run. Without this,
/// launching `maple-shell run` twice draws two bars on top of each other.
fn acquire_single_instance_lock() -> Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;

    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let dir = base.join("maple-shell");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("supervisor.lock");

    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)?;

    // LOCK_EX | LOCK_NB: fail immediately if another supervisor holds it.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        anyhow::bail!(
            "another maple-shell supervisor is already running (lock: {})",
            path.display()
        );
    }
    // Record our pid for debugging.
    let _ = std::fs::write(dir.join("supervisor.pid"), std::process::id().to_string());
    Ok(file)
}

fn run_supervisor() -> Result<()> {
    // Held for the whole lifetime of the supervisor; released on exit.
    let _lock = acquire_single_instance_lock()?;

    let cfg = Config::load()?;

    // Start the IPC bus.
    let bus = BusServer::bind(&maple_ipc::default_socket_path())?;
    eprintln!("[maple-shell] bus listening on {}", bus.path().display());

    // Start providers (hyprland, clock, resources).
    maple_providers::spawn_all()?;

    // Spawn enabled modules as child processes.
    let exe = std::env::current_exe()?;
    let mut children = Vec::new();
    // Only the always-visible modules stay resident. dock, overview, lock,
    // wallpaper, settings, wifi, session and sidebar are on-demand: they are
    // spawned by their `toggle-*` subcommands so they cost 0 MB while closed.
    let modules: Vec<(&str, bool)> = vec![
        ("bar", cfg.modules.bar.enabled),
        ("notifications", cfg.modules.notifications.enabled),
        ("osd", cfg.modules.osd.enabled),
        ("media", true),
        ("corners", true),
        ("background", true),
        // Floating status dock on the right edge.
        ("sidedock", cfg.modules.sidedock.enabled),
    ];
    for (name, enabled) in modules {
        if !enabled {
            continue;
        }
        let child = Command::new(&exe).arg(name).spawn()?;
        eprintln!("[maple-shell] spawned module {name} (pid {})", child.id());
        children.push((name.to_string(), child));
    }

    // Wait for children; restart any that exit unexpectedly.
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        for (name, child) in children.iter_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                eprintln!("[maple-shell] module {name} exited: {status}");
                if let Ok(new_child) = Command::new(&exe).arg(name.as_str()).spawn() {
                    *child = new_child;
                }
            }
        }
    }
}

fn update_cmd(action: &str, args: &[String]) -> Result<()> {
    let cfg = Config::load()?;
    let url = cfg
        .updates
        .manifest_url
        .clone()
        .unwrap_or_else(|| {
            maple_updater::default_manifest_url(&cfg.updates.repository, &cfg.updates.channel)
        });
    let manifest = maple_updater::fetch_manifest(&url)?;
    let dir = maple_updater::default_components_dir();
    let plan = maple_updater::plan_updates(&manifest, &dir);

    match action {
        "check" => {
            println!("manifest version: {}", plan.manifest_version);
            if plan.has_updates() {
                println!("updates available: {}", plan.changed.join(", "));
            } else {
                println!("everything is up to date");
            }
            Ok(())
        }
        "apply" => {
            let updated = maple_updater::apply_updates(&manifest, &plan, &dir)?;
            if updated.is_empty() {
                println!("nothing to update");
            } else {
                println!("updated: {}", updated.join(", "));
                maple_updater::notify(
                    "maple-shell actualizado",
                    &format!("{} componente(s) actualizados", updated.len()),
                );
            }
            Ok(())
        }
        "rollback" => {
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("");
            if name.is_empty() {
                anyhow::bail!("usage: maple-shell update rollback <component>");
            }
            let path = maple_updater::rollback_component(&dir, name)?;
            println!("rolled back {name} -> {}", path.display());
            Ok(())
        }
        other => anyhow::bail!("unknown update action: {other}"),
    }
}

fn import_cmd() -> Result<()> {
    let mut cfg = Config::load()?;
    let n = cfg.import_legacy()?;
    cfg.save_to(&maple_config::default_config_path())?;
    println!("migrated {n} fields from end4-pC/caelestia into {}", maple_config::default_config_path().display());
    Ok(())
}
