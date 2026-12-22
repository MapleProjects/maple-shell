//! Desktop entries for the launcher: scan, parse and launch.
//!
//! Ported from the standalone `maple-launcher` binary so the launcher can live
//! inside maple-shell. The scanning rules are the same ones the standalone
//! used, because they are what makes every app on this machine show up with
//! the right name and icon:
//!
//! * `OnlyShowIn` / `NotShowIn` are honoured for Hyprland and wlroots;
//! * `NoDisplay`, `Hidden` and a missing `TryExec` drop the entry;
//! * `Name[xx]` / `Comment[xx]` / `GenericName[xx]` are preferred when the
//!   locale matches, so the list reads in the user's language;
//! * `%f`, `%U`, `%i`… are expanded the way the spec says;
//! * launch frequency is persisted in a small sqlite database, which is what
//!   makes the most-used apps float to the top.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

/// One application from a `.desktop` file.
#[derive(Debug, Clone)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub categories: String,
    pub keywords: String,
    pub startup_wm_class: String,
    pub exec_raw: String,
    pub command: Vec<String>,
    pub working_dir: Option<String>,
    pub run_in_terminal: bool,
    pub icon_name: String,
    pub frequency: i64,
    pub is_favourite: bool,
}

/// Every application the launcher can offer.
pub struct AppRegistry {
    pub apps: Vec<AppEntry>,
    db: Option<AppDb>,
}

impl AppRegistry {
    pub fn load(cfg: &maple_config::LauncherConfig) -> Self {
        let db = AppDb::open(&apps_db_path());
        let freqs = db.as_ref().map(|d| d.load_frequencies()).unwrap_or_default();
        let apps = scan_desktop_entries(cfg, &freqs);
        AppRegistry { apps, db }
    }

    pub fn reload(&mut self, cfg: &maple_config::LauncherConfig) {
        let freqs = self
            .db
            .as_ref()
            .map(|d| d.load_frequencies())
            .unwrap_or_default();
        self.apps = scan_desktop_entries(cfg, &freqs);
    }

    /// Run the app at `idx`, bumping its launch counter.
    pub fn launch(&mut self, idx: usize, cfg: &maple_config::LauncherConfig) {
        let Some(app) = self.apps.get_mut(idx) else { return };
        app.frequency += 1;
        let id = app.id.clone();
        let cmd = app.command.clone();
        let work_dir = app.working_dir.clone();
        let in_term = app.run_in_terminal;

        if let Some(db) = &self.db {
            db.increment_frequency(&id);
        }
        if cmd.is_empty() {
            return;
        }

        if in_term {
            let mut full = cfg.terminal.clone();
            if full.is_empty() {
                full.push("tilix".to_string());
            }
            full.push("-e".to_string());
            full.extend(cmd);
            launch_isolated(&full, work_dir.as_deref());
        } else {
            launch_isolated(&cmd, work_dir.as_deref());
        }
    }
}

/// Where the launch-frequency database lives.
pub fn apps_db_path() -> PathBuf {
    xdg_state_home().join("maple-shell/apps.sqlite")
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn xdg_config_home() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn xdg_state_home() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/state"))
}

pub fn xdg_data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
}

/// Launch a command detached, in its own systemd scope so it survives the
/// launcher and does not inherit its cgroup.
pub fn launch_isolated(command: &[String], working_dir: Option<&str>) {
    if command.is_empty() {
        return;
    }
    let cmd = command.to_vec();
    let wd = working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    thread::spawn(move || {
        let mut proc = Command::new("systemd-run");
        proc.args(["--user", "--collect", "--quiet", "--slice=app.slice"]);
        if let Some(ref dir) = wd {
            proc.arg(format!("--working-directory={dir}"));
        }
        proc.arg("--");
        proc.args(&cmd);
        proc.stdin(Stdio::null());
        proc.stdout(Stdio::null());
        proc.stderr(Stdio::null());

        if let Ok(mut child) = proc.spawn() {
            let _ = child.wait();
        } else {
            let mut fallback = Command::new(&cmd[0]);
            fallback.args(&cmd[1..]);
            if let Some(ref dir) = wd {
                fallback.current_dir(dir);
            }
            fallback.stdin(Stdio::null());
            fallback.stdout(Stdio::null());
            fallback.stderr(Stdio::null());
            if let Ok(mut child) = fallback.spawn() {
                let _ = child.wait();
            }
        }
    });
}

fn app_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = xdg_data_home();
    dirs.push(data_home.join("applications"));
    dirs.push(data_home.join("flatpak/exports/share/applications"));

    let data_dirs =
        env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for base in data_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(base).join("applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs
}

fn scan_desktop_entries(
    cfg: &maple_config::LauncherConfig,
    freqs: &HashMap<String, i64>,
) -> Vec<AppEntry> {
    let lang = env::var("LC_MESSAGES")
        .or_else(|_| env::var("LANG"))
        .unwrap_or_default();
    let lang_short = lang.split(['.', '_']).next().unwrap_or("").to_string();

    let mut seen_ids = HashSet::new();
    let mut entries = Vec::new();

    for dir in app_directories() {
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(&dir, &dir, &mut files);
        for (id, path) in files {
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            if cfg.hidden_apps.iter().any(|h| h == &id) {
                continue;
            }
            if let Some(entry) =
                parse_desktop_file(&id, &path, &lang_short, freqs, &cfg.favourite_apps)
            {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        b.frequency
            .cmp(&a.frequency)
            .then_with(|| b.is_favourite.cmp(&a.is_favourite))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for item in rd.flatten() {
        let path = item.path();
        if path.is_dir() {
            collect_desktop_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop") {
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel_str = rel.to_string_lossy();
            let id = rel_str
                .strip_suffix(".desktop")
                .unwrap_or(&rel_str)
                .replace('/', "-");
            out.push((id, path));
        }
    }
}

fn parse_desktop_file(
    id: &str,
    path: &Path,
    lang: &str,
    freqs: &HashMap<String, i64>,
    favourites: &[String],
) -> Option<AppEntry> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;

    let mut entry_type = String::new();
    let mut name = String::new();
    let mut name_loc = String::new();
    let mut generic_name = String::new();
    let mut generic_loc = String::new();
    let mut comment = String::new();
    let mut comment_loc = String::new();
    let mut categories = String::new();
    let mut keywords = String::new();
    let mut startup_wm_class = String::new();
    let mut exec_raw = String::new();
    let mut icon_name = String::new();
    let mut working_dir = None;
    let mut run_in_terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut only_show_in = String::new();
    let mut not_show_in = String::new();
    let mut try_exec = String::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_desktop_entry {
                break;
            }
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else { continue };
        let key = key.trim();
        let val = val.trim();

        match key {
            "Type" => entry_type = val.to_string(),
            "Name" => name = val.to_string(),
            "GenericName" => generic_name = val.to_string(),
            "Comment" => comment = val.to_string(),
            "Categories" => categories = val.replace(';', " "),
            "Keywords" => keywords = val.replace(';', " "),
            "StartupWMClass" => startup_wm_class = val.to_string(),
            "Exec" => exec_raw = val.to_string(),
            "Icon" => icon_name = val.to_string(),
            "Path" => {
                if !val.is_empty() {
                    working_dir = Some(val.to_string());
                }
            }
            "Terminal" => run_in_terminal = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "OnlyShowIn" => only_show_in = val.to_string(),
            "NotShowIn" => not_show_in = val.to_string(),
            "TryExec" => try_exec = val.to_string(),
            k if !lang.is_empty() && k.starts_with("Name[") => {
                let loc = &k[5..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    name_loc = val.to_string();
                }
            }
            k if !lang.is_empty() && k.starts_with("GenericName[") => {
                let loc = &k[12..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    generic_loc = val.to_string();
                }
            }
            k if !lang.is_empty() && k.starts_with("Comment[") => {
                let loc = &k[8..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    comment_loc = val.to_string();
                }
            }
            _ => {}
        }
    }

    if entry_type != "Application" || no_display || hidden || name.is_empty() || exec_raw.is_empty()
    {
        return None;
    }
    if !only_show_in.is_empty()
        && !only_show_in
            .split(';')
            .any(|s| s.eq_ignore_ascii_case("Hyprland") || s.eq_ignore_ascii_case("wlroots"))
    {
        return None;
    }
    if !not_show_in.is_empty()
        && not_show_in
            .split(';')
            .any(|s| s.eq_ignore_ascii_case("Hyprland"))
    {
        return None;
    }
    if !try_exec.is_empty() && !command_exists(&try_exec) {
        return None;
    }

    let final_name = if !name_loc.is_empty() { name_loc } else { name };
    let final_generic = if !generic_loc.is_empty() {
        generic_loc
    } else {
        generic_name
    };
    let final_comment = if !comment_loc.is_empty() {
        comment_loc
    } else {
        comment
    };

    let command = parse_exec(&exec_raw, &final_name, &icon_name);
    if command.is_empty() {
        return None;
    }

    let frequency = freqs.get(id).copied().unwrap_or(0);
    let is_favourite = favourites.iter().any(|f| f == id);

    Some(AppEntry {
        id: id.to_string(),
        name: final_name,
        generic_name: final_generic,
        comment: final_comment,
        categories,
        keywords,
        startup_wm_class,
        exec_raw,
        command,
        working_dir,
        run_in_terminal,
        icon_name,
        frequency,
        is_favourite,
    })
}

fn command_exists(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.is_absolute() {
        return p.exists();
    }
    let path_env = env::var("PATH").unwrap_or_default();
    path_env
        .split(':')
        .any(|dir| Path::new(dir).join(bin).is_file())
}

/// Split an `Exec=` line into argv, honouring quotes and the field codes.
fn parse_exec(raw: &str, app_name: &str, icon_name: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        match tok.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
            "%c" => out.push(app_name.to_string()),
            "%i" => {
                if !icon_name.is_empty() {
                    out.push("--icon".to_string());
                    out.push(icon_name.to_string());
                }
            }
            _ => {
                let cleaned = tok
                    .replace("%%", "%")
                    .replace("%f", "")
                    .replace("%F", "")
                    .replace("%u", "")
                    .replace("%U", "");
                if !cleaned.is_empty() {
                    out.push(cleaned);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Launch-frequency database
// ---------------------------------------------------------------------------

#[repr(C)]
struct Sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

const SQLITE_OK: std::os::raw::c_int = 0;
const SQLITE_ROW: std::os::raw::c_int = 100;
const SQLITE_OPEN_READWRITE: std::os::raw::c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: std::os::raw::c_int = 0x0000_0004;

unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const std::os::raw::c_char,
        pp_db: *mut *mut Sqlite3,
        flags: std::os::raw::c_int,
        z_vfs: *const std::os::raw::c_char,
    ) -> std::os::raw::c_int;
    fn sqlite3_close(db: *mut Sqlite3) -> std::os::raw::c_int;
    fn sqlite3_exec(
        db: *mut Sqlite3,
        sql: *const std::os::raw::c_char,
        callback: Option<
            extern "C" fn(
                *mut std::os::raw::c_void,
                std::os::raw::c_int,
                *mut *mut std::os::raw::c_char,
                *mut *mut std::os::raw::c_char,
            ) -> std::os::raw::c_int,
        >,
        arg: *mut std::os::raw::c_void,
        errmsg: *mut *mut std::os::raw::c_char,
    ) -> std::os::raw::c_int;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        z_sql: *const std::os::raw::c_char,
        n_byte: std::os::raw::c_int,
        pp_stmt: *mut *mut Sqlite3Stmt,
        pz_tail: *mut *const std::os::raw::c_char,
    ) -> std::os::raw::c_int;
    fn sqlite3_bind_text(
        stmt: *mut Sqlite3Stmt,
        idx: std::os::raw::c_int,
        val: *const std::os::raw::c_char,
        n: std::os::raw::c_int,
        destructor: *const std::os::raw::c_void,
    ) -> std::os::raw::c_int;
    fn sqlite3_step(stmt: *mut Sqlite3Stmt) -> std::os::raw::c_int;
    fn sqlite3_column_text(
        stmt: *mut Sqlite3Stmt,
        i_col: std::os::raw::c_int,
    ) -> *const std::os::raw::c_char;
    fn sqlite3_column_int(stmt: *mut Sqlite3Stmt, i_col: std::os::raw::c_int) -> std::os::raw::c_int;
    fn sqlite3_finalize(stmt: *mut Sqlite3Stmt) -> std::os::raw::c_int;
    fn sqlite3_free(ptr: *mut std::os::raw::c_void);
}

/// Launch counters, so the most-used apps float to the top.
pub struct AppDb {
    db: *mut Sqlite3,
}

impl AppDb {
    pub fn open(path: &Path) -> Option<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let c_path = std::ffi::CString::new(path.to_string_lossy().as_bytes()).ok()?;
        let mut db: *mut Sqlite3 = std::ptr::null_mut();
        let rc = unsafe {
            sqlite3_open_v2(
                c_path.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                std::ptr::null(),
            )
        };
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                unsafe { sqlite3_close(db) };
            }
            return None;
        }
        let instance = Self { db };
        instance.exec("PRAGMA busy_timeout = 1000;");
        instance.exec(
            "CREATE TABLE IF NOT EXISTS frequencies (id TEXT PRIMARY KEY, frequency INTEGER);",
        );
        Some(instance)
    }

    fn exec(&self, sql: &str) {
        let Ok(c_sql) = std::ffi::CString::new(sql) else { return };
        let mut errmsg: *mut std::os::raw::c_char = std::ptr::null_mut();
        unsafe {
            sqlite3_exec(
                self.db,
                c_sql.as_ptr(),
                None,
                std::ptr::null_mut(),
                &mut errmsg,
            );
            if !errmsg.is_null() {
                sqlite3_free(errmsg as *mut std::os::raw::c_void);
            }
        }
    }

    pub fn load_frequencies(&self) -> HashMap<String, i64> {
        let mut map = HashMap::new();
        let Ok(c_sql) = std::ffi::CString::new("SELECT id, frequency FROM frequencies;") else {
            return map;
        };
        let mut stmt: *mut Sqlite3Stmt = std::ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(self.db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return map;
        }
        loop {
            let step_rc = unsafe { sqlite3_step(stmt) };
            if step_rc != SQLITE_ROW {
                break;
            }
            let text_ptr = unsafe { sqlite3_column_text(stmt, 0) };
            let freq = unsafe { sqlite3_column_int(stmt, 1) } as i64;
            if !text_ptr.is_null() {
                let id = unsafe { std::ffi::CStr::from_ptr(text_ptr) }
                    .to_string_lossy()
                    .into_owned();
                map.insert(id, freq);
            }
        }
        unsafe { sqlite3_finalize(stmt) };
        map
    }

    pub fn increment_frequency(&self, id: &str) {
        let Ok(c_sql) = std::ffi::CString::new(
            "INSERT INTO frequencies (id, frequency) VALUES (?1, 1) ON CONFLICT(id) DO UPDATE SET frequency = frequency + 1;",
        ) else {
            return;
        };
        let Ok(c_id) = std::ffi::CString::new(id) else { return };
        let mut stmt: *mut Sqlite3Stmt = std::ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(self.db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return;
        }
        // SQLITE_TRANSIENT = -1
        let transient = (-1isize) as *const std::os::raw::c_void;
        unsafe {
            sqlite3_bind_text(stmt, 1, c_id.as_ptr(), -1, transient);
            sqlite3_step(stmt);
            sqlite3_finalize(stmt);
        }
    }
}

impl Drop for AppDb {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe { sqlite3_close(self.db) };
            self.db = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_field_codes_are_expanded() {
        let argv = parse_exec("firefox %u --name %c", "Firefox", "firefox");
        assert_eq!(argv, vec!["firefox", "--name", "Firefox"]);
    }

    #[test]
    fn quoted_exec_arguments_survive() {
        let argv = parse_exec("\"/opt/My App/run\" --flag 'a b'", "X", "");
        assert_eq!(argv, vec!["/opt/My App/run", "--flag", "a b"]);
    }

    #[test]
    fn the_registry_finds_real_apps() {
        let cfg = maple_config::LauncherConfig::default();
        let reg = AppRegistry::load(&cfg);
        assert!(
            reg.apps.len() > 5,
            "expected the desktop entries to be scanned, got {}",
            reg.apps.len()
        );
        // Every entry must have a name and a command, or it cannot be shown
        // or launched.
        for app in &reg.apps {
            assert!(!app.name.is_empty(), "entry without a name: {}", app.id);
            assert!(!app.command.is_empty(), "entry without a command: {}", app.id);
        }
    }
}
