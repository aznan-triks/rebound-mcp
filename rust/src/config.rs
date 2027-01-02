use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::SystemTime;

use anyhow::{Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns `~/.easy-mcp` on all platforms. Checks `USERPROFILE` first on Windows and `HOME`
/// first on Unix (matching Node's `os.homedir()`) so isolated test homes never touch the real profile.
pub fn user_home() -> PathBuf {
    #[cfg(target_os = "windows")]
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir);
    #[cfg(not(target_os = "windows"))]
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir);
    home.unwrap_or_else(|| PathBuf::from("."))
}

static CUSTOM_HOME_OVERRIDE: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

pub fn default_easy_mcp_home() -> PathBuf {
    user_home().join(".easy-mcp")
}

/// OS-level pointer file storing a user-chosen custom config/data directory.
/// Isolated automatically when test suites override `LOCALAPPDATA` / `HOME` / `XDG_CONFIG_HOME`.
pub fn data_dir_pointer_file() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return PathBuf::from(local).join("rebound-mcp").join("data-dir.txt");
            }
        }
        return user_home()
            .join("AppData")
            .join("Local")
            .join("rebound-mcp")
            .join("data-dir.txt");
    }
    #[cfg(target_os = "macos")]
    {
        return user_home()
            .join("Library")
            .join("Application Support")
            .join("rebound-mcp")
            .join("data-dir.txt");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("rebound-mcp").join("data-dir.txt");
            }
        }
        user_home()
            .join(".config")
            .join("rebound-mcp")
            .join("data-dir.txt")
    }
}

fn read_pointer_dir(path: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_env_vars(trimmed);
    let p = PathBuf::from(expanded);
    if p.as_os_str().is_empty() {
        None
    } else {
        Some(p)
    }
}

pub fn portable_pointer_file() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    Some(dir.join("rebound-home.txt"))
}

pub fn is_env_home_locked() -> bool {
    std::env::var("REBOUND_MCP_HOME")
        .or_else(|_| std::env::var("EASY_MCP_HOME"))
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn is_custom_data_dir() -> bool {
    let current = easy_mcp_home();
    let default_dir = default_easy_mcp_home();
    !display_path(&current).eq_ignore_ascii_case(&display_path(&default_dir))
}

/// Overrides the config/data directory for the current process only (`--config-dir`).
/// Validates writability without modifying the global OS pointer file (`data-dir.txt`).
pub fn set_process_data_dir_override(target_raw: &str) -> Result<PathBuf> {
    let trimmed = target_raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        anyhow::bail!("--config-dir requires a non-empty directory path");
    }
    let expanded = PathBuf::from(expand_env_vars(trimmed));
    fs::create_dir_all(&expanded)
        .with_context(|| format!("Cannot create config directory: {}", expanded.display()))?;
    let resolved = fs::canonicalize(&expanded)
        .map(|p| PathBuf::from(display_path(&p)))
        .unwrap_or(expanded);
    verify_dir_writable(&resolved)?;
    let lock = CUSTOM_HOME_OVERRIDE.get_or_init(|| RwLock::new(None));
    *lock.write().unwrap() = Some(resolved.clone());
    invalidate_config_caches();
    Ok(resolved)
}

pub fn easy_mcp_home() -> PathBuf {
    if let Some(lock) = CUSTOM_HOME_OVERRIDE.get() {
        if let Some(p) = lock.read().unwrap().as_ref() {
            return p.clone();
        }
    }
    if let Ok(env_dir) = std::env::var("REBOUND_MCP_HOME").or_else(|_| std::env::var("EASY_MCP_HOME")) {
        let trimmed = env_dir.trim().trim_matches('"');
        if !trimmed.is_empty() {
            return PathBuf::from(expand_env_vars(trimmed));
        }
    }
    // Unit tests run on the developer's machine: they never touch the installed app's data.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("rebound-unit-tests-{}", std::process::id()));
    #[cfg(not(test))]
    installed_home()
}

#[cfg_attr(test, allow(dead_code))]
fn installed_home() -> PathBuf {
    if let Some(port_ptr) = portable_pointer_file() {
        if let Some(p) = read_pointer_dir(&port_ptr) {
            return p;
        }
    }
    if let Some(p) = read_pointer_dir(&data_dir_pointer_file()) {
        return p;
    }
    default_easy_mcp_home()
}

pub fn verify_dir_writable(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("Cannot create directory: {}", dir.display()))?;
    let probe = dir.join(format!(".rebound-write-probe-{}-{}", std::process::id(), random_hex(4)));
    fs::write(&probe, b"ok")
        .with_context(|| format!("Directory is not writable: {}", dir.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

pub fn data_dir_status() -> Value {
    let current = easy_mcp_home();
    let default_dir = default_easy_mcp_home();
    let pointer = data_dir_pointer_file();
    let env_locked = is_env_home_locked();
    let is_custom = !display_path(&current).eq_ignore_ascii_case(&display_path(&default_dir));
    let (writable, err) = match verify_dir_writable(&current) {
        Ok(()) => (true, String::new()),
        Err(e) => (false, e.to_string()),
    };
    json!({
        "current": display_path(&current),
        "defaultDir": display_path(&default_dir),
        "pointerFile": display_path(&pointer),
        "isCustom": is_custom,
        "envLocked": env_locked,
        "writable": writable,
        "error": err,
    })
}

fn copy_dir_recursive_missing(src: &Path, dst: &Path, avoid_root: Option<&Path>) -> usize {
    let mut copied = 0usize;
    let Ok(rd) = fs::read_dir(src) else {
        return 0;
    };
    let avoid_canon = avoid_root.map(|a| fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf()));
    let _ = fs::create_dir_all(dst);
    let dst_canon = fs::canonicalize(dst).unwrap_or_else(|_| dst.to_path_buf());
    for ent in rd.flatten() {
        let p = ent.path();
        let target = dst.join(ent.file_name());
        if p.is_dir() {
            let p_canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if p_canon == dst_canon || avoid_canon.as_ref().is_some_and(|a| p_canon == *a) {
                continue;
            }
            copied += copy_dir_recursive_missing(&p, &target, avoid_root);
        } else if p.is_file() && !target.exists() && fs::copy(&p, &target).is_ok() {
            copied += 1;
        }
    }
    copied
}

/// Everything rebound keeps in its data folder: moved with it, deleted by a factory reset.
const DATA_FILES: [&str; 12] = [
    "config.json",
    "permanent-instances.json",
    "interface.json",
    "recent-projects.json",
    "token",
    "ext-token",
    "sandbox.json",
    "update-check.json",
    "update-prefs.json",
    "account-guard.json",
    "aistudio.json",
    "rejected-hooks.json",
];
const DATA_DIRS: [&str; 3] = ["historique", "captures", "transcripts"];

/// Whether rebound itself gives this kind of name to what it creates in `dir` ("" = the data folder).
/// The data folder can be any folder of the user, so a reset touches nothing else.
fn is_own_data_name(dir: &str, name: &str) -> bool {
    static OWN: OnceLock<HashMap<&str, regex::Regex>> = OnceLock::new();
    let own = OWN.get_or_init(|| {
        [
            ("", r"^((activite|admin)-\d+\.json|debug\.log(\.1)?|\..+\.\d+\.[0-9a-f]{8}\.tmp)$"),
            ("historique", r"^[0-9a-f]{16}$"),
            ("captures", r"^\d+-\d+-\d+-.+\.[a-z0-9]{2,5}$"),
            ("transcripts", r"^session-.+\.jsonl$"),
            ("logs", r"^serve-\d+\.log$"),
        ]
        .into_iter()
        .map(|(dir, re)| (dir, regex::Regex::new(re).expect("valid data name regex")))
        .collect()
    });
    own.get(dir).is_some_and(|re| re.is_match(name))
}

/// Switches the active config/data directory (or resets to default when `target` is empty).
/// Validates writability before changing anything, optionally migrates existing config files,
/// updates both persistent pointer files (`data-dir.txt` and portable `rebound-home.txt` if present),
/// and hot-reloads the in-process path.
pub fn set_custom_data_dir(target_raw: &str, migrate: bool) -> Result<Value> {
    if is_env_home_locked() {
        anyhow::bail!(
            "Config directory is locked by REBOUND_MCP_HOME / EASY_MCP_HOME environment variable"
        );
    }
    let old_dir = easy_mcp_home();
    let trimmed = target_raw.trim().trim_matches('"');
    let reset_default = trimmed.is_empty();
    let new_dir = if reset_default {
        default_easy_mcp_home()
    } else {
        let expanded = PathBuf::from(expand_env_vars(trimmed));
        fs::create_dir_all(&expanded)
            .with_context(|| format!("Cannot create config directory: {}", expanded.display()))?;
        fs::canonicalize(&expanded)
            .map(|p| PathBuf::from(display_path(&p)))
            .unwrap_or(expanded)
    };

    verify_dir_writable(&new_dir)?;

    let same_dir = display_path(&old_dir).eq_ignore_ascii_case(&display_path(&new_dir));
    let mut migrated = 0usize;
    if migrate && !same_dir && old_dir.is_dir() {
        for fname in DATA_FILES {
            let src = old_dir.join(fname);
            let dst = new_dir.join(fname);
            if src.is_file() && !dst.exists() {
                fs::copy(&src, &dst)
                    .with_context(|| format!("The data folder was not changed: cannot copy {}", display_path(&src)))?;
                migrated += 1;
            }
        }
        for dname in DATA_DIRS.into_iter().chain(["recordings"]) {
            let src = old_dir.join(dname);
            if src.is_dir() {
                migrated += copy_dir_recursive_missing(&src, &new_dir.join(dname), Some(&new_dir));
            }
        }
    }

    let pointer = data_dir_pointer_file();
    let portable_ptr = portable_pointer_file();
    let is_default = reset_default
        || display_path(&new_dir).eq_ignore_ascii_case(&display_path(&default_easy_mcp_home()));
    if is_default {
        let _ = fs::remove_file(&pointer);
        if let Some(ref pp) = portable_ptr {
            if pp.is_file() {
                let _ = fs::remove_file(pp);
            }
        }
        let lock = CUSTOM_HOME_OVERRIDE.get_or_init(|| RwLock::new(None));
        *lock.write().unwrap() = None;
    } else {
        let content = format!("{}\n", display_path(&new_dir));
        write_atomic(&pointer, content.as_bytes(), false)?;
        if let Some(ref pp) = portable_ptr {
            if pp.is_file() {
                write_atomic(pp, content.as_bytes(), false)?;
            }
        }
        let lock = CUSTOM_HOME_OVERRIDE.get_or_init(|| RwLock::new(None));
        *lock.write().unwrap() = Some(new_dir.clone());
    }
    invalidate_config_caches();

    Ok(json!({
        "oldDir": display_path(&old_dir),
        "newDir": display_path(&new_dir),
        "migrated": migrated,
        "pointerFile": display_path(&pointer),
        "isCustom": !is_default,
    }))
}

/// Deletes all rebound-mcp configuration, state, history, logs, sandbox config, and pointer files
/// in the given paths. Separated for deterministic unit testing without touching real user data.
pub fn factory_reset_in_dir(
    home_dir: &Path,
    sandbox_cfg_path: Option<&Path>,
    pointer_files: &[PathBuf],
) -> Result<Value> {
    let mut removed_files = 0usize;
    let mut removed_dirs = 0usize;
    let mut removed_pointers = 0usize;

    for fname in DATA_FILES {
        let p = home_dir.join(fname);
        if p.is_file() && fs::remove_file(&p).is_ok() {
            removed_files += 1;
        }
    }
    let own_entries = |dir: &str| -> Vec<PathBuf> {
        let Ok(rd) = fs::read_dir(home_dir.join(dir)) else {
            return Vec::new();
        };
        rd.flatten()
            .filter(|ent| is_own_data_name(dir, &ent.file_name().to_string_lossy()))
            .map(|ent| ent.path())
            .collect()
    };
    for p in own_entries("") {
        if p.is_file() && fs::remove_file(&p).is_ok() {
            removed_files += 1;
        }
    }
    for dname in DATA_DIRS.into_iter().chain(["logs"]) {
        for p in own_entries(dname) {
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
        // Only an empty folder goes: whatever is left in it is not ours.
        if fs::remove_dir(home_dir.join(dname)).is_ok() {
            removed_dirs += 1;
        }
    }

    if let Some(sb) = sandbox_cfg_path {
        if sb.is_file() && fs::remove_file(sb).is_ok() {
            removed_files += 1;
        }
    }

    for ptr in pointer_files {
        if ptr.is_file() && fs::remove_file(ptr).is_ok() {
            removed_pointers += 1;
        }
    }

    Ok(json!({
        "removedFiles": removed_files,
        "removedDirs": removed_dirs,
        "removedPointers": removed_pointers,
    }))
}

/// Performs a full factory reset: removes all rebound-mcp configuration, tokens, undo history,
/// logs, sandbox config, and custom data-dir pointers, then reloads default paths in-process.
pub fn perform_factory_reset() -> Result<Value> {
    let old_dir = easy_mcp_home();
    let default_dir = default_easy_mcp_home();
    let sb_cfg = sandbox_config_file();
    let mut pointers = vec![data_dir_pointer_file()];
    if let Some(pp) = portable_pointer_file() {
        pointers.push(pp);
    }

    let mut report = factory_reset_in_dir(&old_dir, Some(&sb_cfg), &pointers)?;
    // If the user had a custom data-dir, also clean stale config files in default_dir if different.
    let same_dir = display_path(&old_dir).eq_ignore_ascii_case(&display_path(&default_dir));
    if !same_dir && default_dir.is_dir() {
        if let Ok(extra) = factory_reset_in_dir(&default_dir, None, &[]) {
            if let Some(obj) = report.as_object_mut() {
                let rf = obj["removedFiles"].as_u64().unwrap_or(0) + extra["removedFiles"].as_u64().unwrap_or(0);
                let rd = obj["removedDirs"].as_u64().unwrap_or(0) + extra["removedDirs"].as_u64().unwrap_or(0);
                obj.insert("removedFiles".into(), json!(rf));
                obj.insert("removedDirs".into(), json!(rd));
            }
        }
    }

    if let Some(lock) = CUSTOM_HOME_OVERRIDE.get() {
        *lock.write().unwrap() = None;
    }
    invalidate_config_caches();

    let new_dir = easy_mcp_home();
    if let Some(obj) = report.as_object_mut() {
        obj.insert("oldDir".into(), json!(display_path(&old_dir)));
        obj.insert("newDir".into(), json!(display_path(&new_dir)));
        obj.insert("envLocked".into(), json!(is_env_home_locked()));
    }
    Ok(report)
}

/// Returns the platform-appropriate local state directory:
/// - Windows: `%LOCALAPPDATA%`
/// - Linux: `$XDG_DATA_HOME/easy-mcp` or `~/.local/share/easy-mcp`
/// - macOS: `~/Library/Application Support/easy-mcp`
pub fn local_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local);
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(easy_mcp_home)
        .join("easy-mcp")
}

pub fn config_file() -> PathBuf {
    easy_mcp_home().join("config.json")
}

/// Returns the sandbox configuration file path:
/// - `<repo>/bac-a-sable/config.json` when running from a source checkout that has `bac-a-sable/`
/// - `~/.easy-mcp/sandbox.json` otherwise (standalone prebuilt binary on Linux/macOS/Windows)
pub fn sandbox_config_file() -> PathBuf {
    let repo_dir = find_repo_root().join("bac-a-sable");
    let repo_cfg = repo_dir.join("config.json");
    if repo_cfg.is_file() || repo_dir.is_dir() {
        return repo_cfg;
    }
    easy_mcp_home().join("sandbox.json")
}

pub fn token_file() -> PathBuf {
    easy_mcp_home().join("token")
}

pub fn ext_token_file() -> PathBuf {
    easy_mcp_home().join("ext-token")
}

fn ui_port_file() -> PathBuf {
    easy_mcp_home().join("ui-port")
}

/// Port of the previous run. The Firefox package and the userscript carry it: a new one at each start cut them off.
pub fn last_ui_port() -> Option<u16> {
    fs::read_to_string(ui_port_file()).ok()?.trim().parse().ok().filter(|p| *p >= 1024)
}

pub fn remember_ui_port(port: u16) {
    if last_ui_port() != Some(port) {
        let _ = write_atomic(&ui_port_file(), format!("{port}\n").as_bytes(), false);
    }
}

pub fn recent_projects_file() -> PathBuf {
    easy_mcp_home().join("recent-projects.json")
}

pub fn permanent_instances_file() -> PathBuf {
    easy_mcp_home().join("permanent-instances.json")
}

pub fn captures_dir() -> PathBuf {
    easy_mcp_home().join("captures")
}

pub fn activity_file(port: u16) -> PathBuf {
    easy_mcp_home().join(format!("activite-{port}.json"))
}

pub fn admin_file(port: u16) -> PathBuf {
    easy_mcp_home().join(format!("admin-{port}.json"))
}

pub fn ui_server_file() -> PathBuf {
    local_state_dir().join("easy-mcp-interface.json")
}

pub fn sandbox_state_file() -> PathBuf {
    local_state_dir().join("easy-mcp-bac-a-sable.json")
}

pub fn supervisor_state_file() -> PathBuf {
    local_state_dir().join("easy-mcp-superviseur.json")
}

pub fn supervisor_log_file() -> PathBuf {
    local_state_dir().join("easy-mcp-superviseur.log")
}

pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Text of a JSON file, without the byte-order mark some editors (Notepad, PowerShell) put first.
pub fn read_json_text(path: &Path) -> std::io::Result<String> {
    let text = fs::read_to_string(path)?;
    Ok(text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text))
}

/// Reads a saved file: `None` when it is absent or empty, an error when it is there but unusable.
fn read_saved<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let text = match read_json_text(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => anyhow::bail!("{} cannot be read ({e})", display_path(path)),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| anyhow::anyhow!("{} is damaged ({e}); repair it or delete it", display_path(path)))
}

/// Renames a damaged file so that the next save does not replace what it still holds.
pub fn set_aside_damaged(path: &Path) {
    let kept = path.with_extension(format!("damaged-{}.json", chrono::Utc::now().format("%Y%m%d-%H%M%S")));
    match fs::rename(path, &kept) {
        Ok(()) => crate::debug_log::error("data", format!("{} was damaged; kept as {}", path.display(), kept.display())),
        Err(e) => crate::debug_log::error("data", format!("{} is damaged and cannot be kept aside: {e}", path.display())),
    }
}

pub fn load_json_object(path: &Path) -> Map<String, Value> {
    read_saved(path).ok().flatten().unwrap_or_default()
}

/// Why the settings of this project cannot be trusted, if so: a guard the user wrote may not be applied.
pub fn settings_problem(project_root: &Path) -> Option<String> {
    if let Err(e) = read_saved::<Map<String, Value>>(&config_file()) {
        return Some(e.to_string());
    }
    let invalid = &current_rules_for_project(project_root).invalid_fields;
    (!invalid.is_empty()).then(|| {
        format!("these rules of config.json have the wrong type of value: {}", invalid.join(", "))
    })
}

/// Keeps the previous version of a settings file next to it; a damaged one never replaces the last good copy.
pub fn keep_backup(path: &Path) {
    if read_saved::<Map<String, Value>>(path).is_ok_and(|v| v.is_some()) {
        let _ = fs::copy(path, path.with_extension("json.bak"));
    }
}

/// A damaged file still holds what the user saved: writing over it would lose that for good.
fn assert_not_damaged(path: &Path) -> Result<()> {
    let checked = if path.file_name().is_some_and(|n| n == "config.json") {
        read_saved::<Map<String, Value>>(path).map(|_| ())
    } else if path == permanent_instances_file() {
        read_saved::<Vec<PermanentInstance>>(path).map(|_| ())
    } else {
        Ok(())
    };
    // One message, since most callers only show the outer one.
    checked.map_err(|e| anyhow::anyhow!("Nothing was saved: {e:#}"))
}

pub fn load_config() -> Map<String, Value> {
    load_json_object(&config_file())
}

/// Normalizes a project folder path into a stable lookup key (canonicalized when existing,
/// forward slashes, no trailing slash, case-insensitive on Windows).
pub fn normalize_project_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let disp = display_path(&resolved).replace('\\', "/");
    let trimmed = if disp.len() > 1 && !disp.ends_with(":/") {
        disp.trim_end_matches('/')
    } else {
        disp.as_str()
    };
    #[cfg(target_os = "windows")]
    {
        trimmed.to_ascii_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        trimmed.to_string()
    }
}

/// Returns the stored display path key for a project (preserving original casing when canonicalized).
pub fn canonical_project_display(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let disp = display_path(&resolved);
    if disp.len() > 3 {
        disp.trim_end_matches(['/', '\\']).to_string()
    } else {
        disp
    }
}

pub fn find_project_override_key(cfg: &Map<String, Value>, project_root: &Path) -> Option<String> {
    let projects = cfg.get("projects")?.as_object()?;
    let target = normalize_project_key(project_root);
    if target.is_empty() {
        return None;
    }
    for k in projects.keys() {
        if normalize_project_key(Path::new(k)) == target {
            return Some(k.clone());
        }
    }
    None
}

pub fn load_project_overrides_from(cfg: &Map<String, Value>, project_root: &Path) -> Map<String, Value> {
    let Some(key) = find_project_override_key(cfg, project_root) else {
        return Map::new();
    };
    cfg.get("projects")
        .and_then(|v| v.as_object())
        .and_then(|p| p.get(&key))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn load_project_overrides(project_root: &Path) -> Map<String, Value> {
    load_project_overrides_from(&load_config(), project_root)
}

/// Merges global config with per-project overrides:
/// - Top-level scalars/objects override global values
/// - `rules` merges field-by-field; `rules.tasks` appends/overrides by task `name`
/// - `mcpServers` merges server-by-server and field-by-field within each server
pub fn merge_project_config(global: &Map<String, Value>, proj: &Map<String, Value>) -> Map<String, Value> {
    let mut out = global.clone();
    out.remove("projects");
    for (k, v) in proj {
        if k == "projects" {
            continue;
        }
        if k == "rules" {
            if let Some(proj_rules) = v.as_object() {
                let mut merged_rules = out
                    .get("rules")
                    .and_then(|r| r.as_object())
                    .cloned()
                    .unwrap_or_default();
                for (rk, rv) in proj_rules {
                    if rk == "tasks" {
                        if let Some(proj_tasks) = rv.as_array() {
                            let mut combined = merged_rules
                                .get("tasks")
                                .and_then(|t| t.as_array())
                                .cloned()
                                .unwrap_or_default();
                            for pt in proj_tasks {
                                if let Some(name) = pt.get("name").and_then(|x| x.as_str()) {
                                    combined.retain(|gt| {
                                        gt.get("name").and_then(|x| x.as_str()) != Some(name)
                                    });
                                }
                                combined.push(pt.clone());
                            }
                            merged_rules.insert("tasks".to_string(), Value::Array(combined));
                            continue;
                        }
                    }
                    merged_rules.insert(rk.clone(), rv.clone());
                }
                out.insert("rules".to_string(), Value::Object(merged_rules));
                continue;
            }
        }
        if k == "mcpServers" || k == "lspServers" || k == "sandbox" {
            if let Some(proj_srvs) = v.as_object() {
                let mut merged_srvs = out
                    .get(k)
                    .and_then(|s| s.as_object())
                    .cloned()
                    .unwrap_or_default();
                for (sk, sv) in proj_srvs {
                    if let (Some(Value::Object(base_srv)), Some(ov_srv)) =
                        (merged_srvs.get(sk), sv.as_object())
                    {
                        let mut combined_srv = base_srv.clone();
                        for (fk, fv) in ov_srv {
                            combined_srv.insert(fk.clone(), fv.clone());
                        }
                        merged_srvs.insert(sk.clone(), Value::Object(combined_srv));
                    } else {
                        merged_srvs.insert(sk.clone(), sv.clone());
                    }
                }
                out.insert(k.clone(), Value::Object(merged_srvs));
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

pub fn effective_config_for_project(project_root: &Path) -> Map<String, Value> {
    let global = load_config();
    let proj = load_project_overrides_from(&global, project_root);
    if proj.is_empty() {
        let mut out = global;
        out.remove("projects");
        return out;
    }
    merge_project_config(&global, &proj)
}

/// Returns the effective tunnel mode (`"funnel"`, `"cloudflare"`, or `"none"`) for a project folder.
pub fn effective_tunnel_mode_for_folder(folder: &str) -> String {
    let cfg = if folder.trim().is_empty() {
        load_config()
    } else {
        effective_config_for_project(Path::new(folder))
    };
    cfg.get("tunnel")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "funnel" | "cloudflare" | "none"))
        .unwrap_or_else(|| "funnel".to_string())
}

pub fn load_sandbox_overrides_for_project(project_root: &Path) -> Map<String, Value> {
    load_project_overrides_from(&load_config(), project_root)
        .get("sandbox")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default()
}

pub fn effective_worktree_isolation(cfg: &Map<String, Value>) -> bool {
    if let Some(b) = cfg.get("worktreeIsolation").and_then(|v| v.as_bool()) {
        return b;
    }
    cfg.get("sandbox")
        .and_then(|s| s.get("worktreeParSeance"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn count_project_overrides(proj: &Map<String, Value>) -> usize {
    let mut n = 0usize;
    for (k, v) in proj {
        if k == "rules" || k == "mcpServers" || k == "lspServers" || k == "sandbox" {
            if let Some(sub) = v.as_object() {
                n += sub.len();
                continue;
            }
        }
        n += 1;
    }
    n
}

pub fn project_override_badges(proj: &Map<String, Value>) -> Vec<String> {
    let mut badges = Vec::new();
    if proj.get("readOnly").and_then(|v| v.as_bool()) == Some(true) {
        badges.push("ro".to_string());
    }
    if proj.get("disableShell").and_then(|v| v.as_bool()) == Some(false) {
        badges.push("shell".to_string());
    }
    if proj.get("allowPrivateNetwork").and_then(|v| v.as_bool()) == Some(true) {
        badges.push("lan".to_string());
    }
    if proj.get("skipJail").and_then(|v| v.as_bool()) == Some(true) {
        badges.push("no-jail".to_string());
    }
    if let Some(tm) = proj.get("trustMode").and_then(|v| v.as_str()) {
        badges.push(format!("trust:{}", normalize_trust_mode(tm)));
    }
    if proj
        .get("rules")
        .and_then(|r| r.get("tasks"))
        .and_then(|t| t.as_array())
        .is_some_and(|a| !a.is_empty())
    {
        badges.push("tasks".to_string());
    }
    if proj
        .get("mcpServers")
        .and_then(|m| m.as_object())
        .is_some_and(|m| !m.is_empty())
    {
        badges.push("mcp".to_string());
    }
    if proj
        .get("lspServers")
        .and_then(|m| m.as_object())
        .is_some_and(|m| !m.is_empty())
    {
        badges.push("lsp".to_string());
    }
    if proj
        .get("sandbox")
        .and_then(|m| m.as_object())
        .is_some_and(|m| !m.is_empty())
    {
        badges.push("sandbox".to_string());
    }
    if effective_worktree_isolation(proj) {
        badges.push("worktree".to_string());
    }
    badges
}

pub fn set_nested_value(obj: &mut Map<String, Value>, dotted: &str, val: Value) {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.len() == 1 {
        obj.insert(parts[0].to_string(), val);
        return;
    }
    let entry = obj
        .entry(parts[0].to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(sub) = entry.as_object_mut() {
        set_nested_value(sub, &parts[1..].join("."), val);
    }
}

pub fn remove_nested_value(obj: &mut Map<String, Value>, dotted: &str) -> bool {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.len() == 1 {
        return obj.remove(parts[0]).is_some();
    }
    let mut removed = false;
    let mut now_empty = false;
    if let Some(Value::Object(sub)) = obj.get_mut(parts[0]) {
        removed = remove_nested_value(sub, &parts[1..].join("."));
        now_empty = sub.is_empty();
    }
    if now_empty {
        obj.remove(parts[0]);
    }
    removed
}

pub fn has_nested_key(obj: &Map<String, Value>, dotted: &str) -> bool {
    let parts: Vec<&str> = dotted.split('.').collect();
    let mut cur: Option<&Value> = obj.get(parts[0]);
    for part in parts.iter().skip(1) {
        cur = cur.and_then(|v| v.get(*part));
    }
    cur.is_some()
}

/// Held from the reading of the settings to their writing, by any thread or program of Rebound: of two changes saved at the same time, both stay.
/// After two seconds the save goes on without it, since a stuck program must not block the settings.
pub fn settings_lock() -> Option<fs::File> {
    let dir = easy_mcp_home();
    fs::create_dir_all(&dir).ok()?;
    let file = fs::File::create(dir.join("config.lock")).ok()?;
    for _ in 0..200 {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(fs::TryLockError::Error(_)) => return None,
        }
    }
    None
}

pub fn update_project_overrides(
    project_root: &Path,
    updater: impl FnOnce(&mut Map<String, Value>),
) -> Result<()> {
    let _lock = settings_lock();
    update_project_overrides_locked(project_root, updater)
}

/// For a caller that already holds `settings_lock()`.
pub fn update_project_overrides_locked(
    project_root: &Path,
    updater: impl FnOnce(&mut Map<String, Value>),
) -> Result<()> {
    let path = config_file();
    assert_not_damaged(&path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    keep_backup(&path);
    let mut cfg = load_config();
    let existing_key = find_project_override_key(&cfg, project_root);
    let key = existing_key.unwrap_or_else(|| canonical_project_display(project_root));

    let mut proj_map = cfg
        .get("projects")
        .and_then(|v| v.as_object())
        .and_then(|p| p.get(&key))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    updater(&mut proj_map);

    // Clean empty nested objects
    if proj_map
        .get("rules")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.is_empty())
    {
        proj_map.remove("rules");
    }
    if proj_map
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.is_empty())
    {
        proj_map.remove("mcpServers");
    }
    if proj_map
        .get("lspServers")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.is_empty())
    {
        proj_map.remove("lspServers");
    }
    if proj_map
        .get("sandbox")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.is_empty())
    {
        proj_map.remove("sandbox");
    }

    let projects = cfg
        .entry("projects".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !projects.is_object() {
        *projects = Value::Object(Map::new());
    }
    if let Some(pmap) = projects.as_object_mut() {
        if proj_map.is_empty() {
            pmap.remove(&key);
        } else {
            pmap.insert(key, Value::Object(proj_map));
        }
    }
    if cfg
        .get("projects")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.is_empty())
    {
        cfg.remove("projects");
    }

    let json = serde_json::to_string_pretty(&Value::Object(cfg))? + "\n";
    write_atomic(&path, json.as_bytes(), false)?;
    invalidate_config_caches();
    Ok(())
}

static CONFIG_GEN: AtomicU64 = AtomicU64::new(1);

pub fn invalidate_config_caches() {
    CONFIG_GEN.fetch_add(1, Ordering::SeqCst);
}

pub fn normalize_trust_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "undoable" => "undoable".to_string(),
        "full" => "full".to_string(),
        _ => "standard".to_string(),
    }
}

#[allow(dead_code)]
pub fn load_trust_mode() -> String {
    if let Ok(env_v) = std::env::var("EASY_MCP_TRUST_MODE") {
        if !env_v.trim().is_empty() {
            return normalize_trust_mode(&env_v);
        }
    }
    load_config()
        .get("trustMode")
        .and_then(|v| v.as_str())
        .map(normalize_trust_mode)
        .unwrap_or_else(|| "standard".to_string())
}

#[allow(dead_code)]
pub fn current_trust_mode() -> String {
    if let Ok(env_v) = std::env::var("EASY_MCP_TRUST_MODE") {
        if !env_v.trim().is_empty() {
            return normalize_trust_mode(&env_v);
        }
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, String);
    static CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((ref p, cached_m, cached_g, ref mode)) = *guard {
        if *p == cfg_path && cached_m == mtime && cached_g == epoch {
            return mode.clone();
        }
    }
    let fresh = load_trust_mode();
    *guard = Some((cfg_path, mtime, epoch, fresh.clone()));
    fresh
}

pub fn load_trust_mode_for_project(project_root: &Path) -> String {
    if let Ok(env_v) = std::env::var("EASY_MCP_TRUST_MODE") {
        if !env_v.trim().is_empty() {
            return normalize_trust_mode(&env_v);
        }
    }
    effective_config_for_project(project_root)
        .get("trustMode")
        .and_then(|v| v.as_str())
        .map(normalize_trust_mode)
        .unwrap_or_else(|| "standard".to_string())
}

pub fn current_trust_mode_for_project(project_root: &Path) -> String {
    if let Ok(env_v) = std::env::var("EASY_MCP_TRUST_MODE") {
        if !env_v.trim().is_empty() {
            return normalize_trust_mode(&env_v);
        }
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, String);
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let key = normalize_project_key(project_root);
    let mut guard = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((p, cached_m, cached_g, mode)) = guard.get(&key) {
        if *p == cfg_path && *cached_m == mtime && *cached_g == epoch {
            return mode.clone();
        }
    }
    let fresh = load_trust_mode_for_project(project_root);
    guard.insert(key, (cfg_path, mtime, epoch, fresh.clone()));
    fresh
}

pub fn normalize_auto_approve_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "safe" | "smart" => "safe".to_string(),
        "session" | "all" | "auto" => "session".to_string(),
        _ => "off".to_string(),
    }
}

fn default_auto_approve() -> String {
    "off".to_string()
}

fn default_image_max_bytes() -> u64 {
    8 * 1024 * 1024
}

pub fn save_config_patch(patch: Map<String, Value>) -> Result<()> {
    let _lock = settings_lock();
    let path = config_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut current = load_config();
    for (k, v) in patch {
        if k.contains('.') {
            set_nested_value(&mut current, &k, v);
        } else {
            current.insert(k, v);
        }
    }
    let json = serde_json::to_string_pretty(&Value::Object(current))? + "\n";
    write_atomic(&path, json.as_bytes(), false)?;
    invalidate_config_caches();
    Ok(())
}

pub fn write_atomic(path: &Path, bytes: &[u8], owner_only: bool) -> Result<()> {
    assert_not_damaged(path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory: {}", parent.display()))?;
    }
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!(".{fname}.{}.{}.tmp", std::process::id(), random_hex(4)));
    fs::write(&tmp, bytes)
        .with_context(|| format!("failed to write temp file: {}", tmp.display()))?;
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    let _ = owner_only;

    let mut last_err = None;
    for attempt in 0..6u32 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 5 {
                    std::thread::sleep(std::time::Duration::from_millis(35 * (attempt as u64 + 1)));
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if fs::copy(&tmp, path).is_ok() {
            let _ = fs::remove_file(&tmp);
            return Ok(());
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err.unwrap()).with_context(|| format!("atomic rename failed: {}", path.display()))
}

pub fn load_or_create_token(explicit: Option<&str>, rotate: bool) -> String {
    if let Some(t) = explicit.filter(|s| !s.trim().is_empty()) {
        return t.trim().to_string();
    }
    if let Ok(env_t) = std::env::var("EASY_MCP_TOKEN") {
        if !env_t.trim().is_empty() {
            return env_t.trim().to_string();
        }
    }
    let path = token_file();
    if !rotate {
        if let Ok(saved) = fs::read_to_string(&path) {
            let trimmed = saved.trim();
            if trimmed.len() >= 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                return trimmed.to_string();
            }
        }
    }
    let fresh = random_hex(24);
    let _ = write_atomic(&path, format!("{fresh}\n").as_bytes(), true);
    fresh
}

/// Loads or generates the persistent least-privilege bridge token shared with the unpacked
/// Chrome/Firefox browser extension and Tampermonkey userscript (never the UI admin token).
pub fn load_or_create_ext_token() -> String {
    let path = ext_token_file();
    if let Ok(saved) = fs::read_to_string(&path) {
        let trimmed = saved.trim();
        if trimmed.len() >= 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return trimmed.to_string();
        }
    }
    let fresh = random_hex(24);
    let _ = write_atomic(&path, format!("{fresh}\n").as_bytes(), true);
    fresh
}

pub fn load_recent_projects() -> Vec<String> {
    fs::read_to_string(recent_projects_file())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

pub fn add_recent_project(dir: &str) -> Vec<String> {
    let mut list = vec![dir.to_string()];
    for item in load_recent_projects() {
        if !list.iter().any(|x| x.eq_ignore_ascii_case(&item)) {
            list.push(item);
        }
    }
    list.truncate(10);
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = write_atomic(&recent_projects_file(), json.as_bytes(), false);
    }
    list
}

pub fn remove_recent_project_in_home(home_dir: &Path, dir: &str) -> bool {
    let target = normalize_project_key(Path::new(dir));
    if target.is_empty() {
        return false;
    }
    let rec_path = home_dir.join("recent-projects.json");
    let list: Vec<String> = fs::read_to_string(&rec_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default();
    let orig_len = list.len();
    let filtered: Vec<String> = list
        .into_iter()
        .filter(|item| normalize_project_key(Path::new(item)) != target)
        .collect();
    if filtered.len() == orig_len {
        return false;
    }
    if let Ok(json) = serde_json::to_string_pretty(&filtered) {
        let _ = write_atomic(&rec_path, json.as_bytes(), false);
    }
    true
}

#[allow(dead_code)]
pub fn remove_recent_project(dir: &str) -> bool {
    remove_recent_project_in_home(&easy_mcp_home(), dir)
}

/// Removes all stored rebound-mcp configuration for `project_root` inside `home_dir`
/// (`config.json -> projects[*]`, `recent-projects.json`, and `historique/<hash>`).
/// Never touches any file inside `project_root` itself.
pub fn purge_project_config_in_home(home_dir: &Path, project_root: &Path) -> Result<Value> {
    let target = normalize_project_key(project_root);
    let mut removed_overrides = 0usize;
    let cfg_path = home_dir.join("config.json");
    if cfg_path.is_file() {
        let mut cfg: Map<String, Value> = read_saved(&cfg_path)?.unwrap_or_default();
        let mut matching_keys: Vec<String> = Vec::new();
        if let Some(pmap) = cfg.get("projects").and_then(|v| v.as_object()) {
            for k in pmap.keys() {
                if !target.is_empty() && normalize_project_key(Path::new(k)) == target {
                    matching_keys.push(k.clone());
                }
            }
        }
        if !matching_keys.is_empty() {
            keep_backup(&cfg_path);
            if let Some(pmap) = cfg.get_mut("projects").and_then(|v| v.as_object_mut()) {
                for k in matching_keys {
                    if pmap.remove(&k).is_some() {
                        removed_overrides += 1;
                    }
                }
            }
            if cfg
                .get("projects")
                .and_then(|v| v.as_object())
                .is_some_and(|m| m.is_empty())
            {
                cfg.remove("projects");
            }
            let json = serde_json::to_string_pretty(&Value::Object(cfg))? + "\n";
            write_atomic(&cfg_path, json.as_bytes(), false)?;
            invalidate_config_caches();
        }
    }

    let removed_recent = remove_recent_project_in_home(home_dir, &project_root.to_string_lossy());

    let mut removed_history = 0usize;
    let hist_base = home_dir.join("historique");
    if hist_base.is_dir() {
        let disp = canonical_project_display(project_root);
        let raw_str = project_root.to_string_lossy().into_owned();
        let mut candidates = vec![
            raw_str.clone(),
            raw_str.replace('\\', "/"),
            raw_str.replace('/', "\\"),
            disp.clone(),
            disp.replace('\\', "/"),
            disp.replace('/', "\\"),
        ];
        if !target.is_empty() {
            candidates.push(target.clone());
            candidates.push(target.replace('/', "\\"));
        }
        let mut seen_hashes = std::collections::HashSet::new();
        for c in candidates {
            let key = c.to_ascii_lowercase();
            let hash = crate::security::sha256_hex(&key)[..16].to_string();
            if seen_hashes.insert(hash.clone()) {
                let d = hist_base.join(&hash);
                if d.is_dir() && fs::remove_dir_all(&d).is_ok() {
                    removed_history += 1;
                }
            }
        }
    }

    Ok(json!({
        "removedOverrides": removed_overrides,
        "removedRecent": removed_recent,
        "removedHistory": removed_history,
    }))
}

pub fn purge_project_config(project_root: &Path) -> Result<Value> {
    purge_project_config_in_home(&easy_mcp_home(), project_root)
}

/// Locates the repository root (the directory containing `interface/` and `bac-a-sable/`),
/// checking the executable directory, its ancestors, and the current working directory.
pub fn find_repo_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("interface").join("index.html").is_file() {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            if ancestor.join("interface").join("index.html").is_file() {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn parse_read_only_folders(raw: Value) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    let Some(obj) = raw.as_object() else {
        return out;
    };
    for (name, val) in obj {
        let valid_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
        if !valid_name {
            continue;
        }
        if let Some(p) = val.as_str() {
            let pb = PathBuf::from(p);
            if pb.exists() {
                let resolved = fs::canonicalize(&pb).unwrap_or(pb);
                out.insert(name.clone(), resolved);
            }
        }
    }
    out
}

/// Loads read-only lent folders (`@name/path`) from `EASY_MCP_LECTURE` or config `lecture`.
#[allow(dead_code)]
pub fn load_read_only_folders() -> HashMap<String, PathBuf> {
    let raw: Value = std::env::var("EASY_MCP_LECTURE")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| load_config().get("lecture").cloned())
        .unwrap_or(Value::Object(Map::new()));
    parse_read_only_folders(raw)
}

pub fn load_read_only_folders_for_project(project_root: &Path) -> HashMap<String, PathBuf> {
    let raw: Value = std::env::var("EASY_MCP_LECTURE")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| effective_config_for_project(project_root).get("lecture").cloned())
        .unwrap_or(Value::Object(Map::new()));
    parse_read_only_folders(raw)
}

/// Returns read-only lent folders with automatic hot-reload when `config.json` changes on disk.
#[allow(dead_code)]
pub fn current_read_only_folders() -> Arc<HashMap<String, PathBuf>> {
    if std::env::var("EASY_MCP_LECTURE").is_ok() {
        return Arc::new(load_read_only_folders());
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, Arc<HashMap<String, PathBuf>>);
    static CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((ref p, cached_m, cached_g, ref map)) = *guard {
        if *p == cfg_path && cached_m == mtime && cached_g == epoch {
            return Arc::clone(map);
        }
    }
    let fresh = Arc::new(load_read_only_folders());
    *guard = Some((cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

pub fn current_read_only_folders_for_project(project_root: &Path) -> Arc<HashMap<String, PathBuf>> {
    if std::env::var("EASY_MCP_LECTURE").is_ok() {
        return Arc::new(load_read_only_folders_for_project(project_root));
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, Arc<HashMap<String, PathBuf>>);
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let key = normalize_project_key(project_root);
    let mut guard = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((p, cached_m, cached_g, map)) = guard.get(&key) {
        if *p == cfg_path && *cached_m == mtime && *cached_g == epoch {
            return Arc::clone(map);
        }
    }
    let fresh = Arc::new(load_read_only_folders_for_project(project_root));
    guard.insert(key, (cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

fn default_true() -> bool {
    true
}

fn default_task_policy() -> String {
    "ask".to_string()
}

fn default_param_type() -> String {
    "string".to_string()
}

fn default_ext_policy() -> String {
    "ask".to_string()
}

fn default_ext_timeout_ms() -> u64 {
    10_000
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskParamSpec {
    #[serde(rename = "type", default = "default_param_type")]
    pub param_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTask {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default = "default_task_policy")]
    pub policy: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: HashMap<String, TaskParamSpec>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_ext_policy")]
    pub policy: String,
    #[serde(default)]
    pub allow_tools: Vec<String>,
    #[serde(default)]
    pub deny_tools: Vec<String>,
    #[serde(default)]
    pub auto_tools: Vec<String>,
    #[serde(default = "default_ext_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_lsp_timeout_ms() -> u64 {
    12_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub language_ids: Vec<String>,
    #[serde(default)]
    pub initialization_options: Option<Value>,
    #[serde(default)]
    pub settings: Option<Value>,
    #[serde(default = "default_lsp_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesConfig {
    #[serde(default)]
    pub blocked_paths: Vec<String>,
    #[serde(default)]
    pub read_only_files: Vec<String>,
    #[serde(default)]
    pub warn_on_read: Vec<String>,
    #[serde(default)]
    pub blocked_commands: Vec<String>,
    #[serde(default = "default_true")]
    pub block_unsafe_git: bool,
    #[serde(default)]
    pub allow_secret_files: bool,
    #[serde(default)]
    pub allow_unsafe_host_git: bool,
    #[serde(default = "default_auto_approve")]
    pub auto_approve_requests: String,
    #[serde(default = "default_true")]
    pub auto_discover_skills: bool,
    #[serde(default)]
    pub skill_dirs: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_discover_hooks: bool,
    #[serde(default = "default_true")]
    pub auto_inject_project_context: bool,
    #[serde(default = "default_true")]
    pub auto_discover_mcp: bool,
    #[serde(default)]
    pub mcp_config_files: Vec<String>,
    #[serde(default = "default_true")]
    pub ocr_external_images: bool,
    #[serde(default)]
    pub pass_external_images: bool,
    /// Protect the user's physical mouse and active focus: enforce background virtual-cursor mode on cua-driver, block physical-mouse MCP/shell hijacking.
    #[serde(default = "default_true")]
    pub protect_user_mouse: bool,
    /// Protect the user's physical keyboard and modifier/lock key state: background-only keystrokes on cua-driver, block physical-keyboard MCP/shell injection.
    #[serde(default = "default_true")]
    pub protect_user_keyboard: bool,
    /// read_file on an image (png, jpg, gif, webp) returns it as an MCP image block up to this size.
    #[serde(default = "default_image_max_bytes")]
    pub image_max_bytes: u64,
    #[serde(default)]
    pub extra_instructions: String,
    #[serde(default)]
    pub instructions_file: String,
    #[serde(default)]
    pub pre_tool_hook: String,
    #[serde(default)]
    pub post_tool_hook: String,
    #[serde(default)]
    pub tasks: Vec<ProjectTask>,
    /// Rules present in the settings with a value that cannot be read: not applied, so writes are refused.
    #[serde(skip)]
    pub invalid_fields: Vec<String>,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            blocked_paths: Vec::new(),
            read_only_files: Vec::new(),
            warn_on_read: Vec::new(),
            blocked_commands: Vec::new(),
            block_unsafe_git: true,
            allow_secret_files: false,
            allow_unsafe_host_git: false,
            auto_approve_requests: "off".to_string(),
            auto_discover_skills: true,
            skill_dirs: Vec::new(),
            auto_discover_hooks: true,
            auto_inject_project_context: true,
            auto_discover_mcp: true,
            mcp_config_files: Vec::new(),
            ocr_external_images: true,
            pass_external_images: false,
            protect_user_mouse: true,
            protect_user_keyboard: true,
            image_max_bytes: default_image_max_bytes(),
            extra_instructions: String::new(),
            instructions_file: String::new(),
            pre_tool_hook: String::new(),
            post_tool_hook: String::new(),
            tasks: Vec::new(),
            invalid_fields: Vec::new(),
        }
    }
}

fn clean_rule_list(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// One unreadable rule must not switch off the others: keeps those that read on their own, names the rest.
fn readable_rules(val: Value) -> RulesConfig {
    let Value::Object(fields) = val else {
        let invalid_fields = if val.is_null() { Vec::new() } else { vec!["rules".to_string()] };
        return RulesConfig { invalid_fields, ..Default::default() };
    };
    let mut kept = Map::new();
    let mut invalid_fields = Vec::new();
    for (name, value) in fields {
        let alone = Value::Object(Map::from_iter([(name.clone(), value.clone())]));
        if RulesConfig::deserialize(&alone).is_ok() {
            kept.insert(name, value);
        } else if !value.is_null() {
            invalid_fields.push(name);
        }
    }
    let readable = serde_json::from_value(Value::Object(kept)).unwrap_or_default();
    RulesConfig { invalid_fields, ..readable }
}

fn parse_rules_value(raw_val: Option<Value>) -> RulesConfig {
    let Some(val) = raw_val else {
        return RulesConfig::default();
    };
    let mut cfg = match RulesConfig::deserialize(&val) {
        Ok(cfg) => cfg,
        Err(_) => readable_rules(val),
    };
    cfg.blocked_paths = clean_rule_list(cfg.blocked_paths);
    cfg.read_only_files = clean_rule_list(cfg.read_only_files);
    cfg.warn_on_read = clean_rule_list(cfg.warn_on_read);
    cfg.blocked_commands = clean_rule_list(cfg.blocked_commands);
    cfg.skill_dirs = clean_rule_list(cfg.skill_dirs);
    cfg.mcp_config_files = clean_rule_list(cfg.mcp_config_files);
    cfg.auto_approve_requests = normalize_auto_approve_mode(&cfg.auto_approve_requests);
    cfg.extra_instructions = cfg.extra_instructions.trim().to_string();
    cfg.instructions_file = cfg.instructions_file.trim().to_string();
    cfg.pre_tool_hook = cfg.pre_tool_hook.trim().to_string();
    cfg.post_tool_hook = cfg.post_tool_hook.trim().to_string();
    cfg
}

pub fn load_rules() -> RulesConfig {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_RULES")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| load_config().get("rules").cloned());
    parse_rules_value(raw_val)
}

pub fn load_rules_for_project(project_root: &Path) -> RulesConfig {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_RULES")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| effective_config_for_project(project_root).get("rules").cloned());
    parse_rules_value(raw_val)
}

fn parse_mcp_servers_value(raw_val: Option<Value>) -> HashMap<String, ExternalMcpServerConfig> {
    let Some(Value::Object(obj)) = raw_val else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (name, val) in obj {
        let valid = !name.trim().is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !valid {
            continue;
        }
        if let Ok(mut cfg) = serde_json::from_value::<ExternalMcpServerConfig>(val) {
            cfg.allow_tools = clean_rule_list(cfg.allow_tools);
            cfg.deny_tools = clean_rule_list(cfg.deny_tools);
            cfg.auto_tools = clean_rule_list(cfg.auto_tools);
            cfg.policy = match cfg.policy.trim().to_ascii_lowercase().as_str() {
                "auto" => "auto".to_string(),
                "deny" => "deny".to_string(),
                _ => "ask".to_string(),
            };
            out.insert(name, cfg);
        }
    }
    out
}

#[allow(dead_code)]
pub fn load_mcp_servers() -> HashMap<String, ExternalMcpServerConfig> {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_SERVERS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| load_config().get("mcpServers").cloned());
    parse_mcp_servers_value(raw_val)
}

pub fn load_mcp_servers_for_project(project_root: &Path) -> HashMap<String, ExternalMcpServerConfig> {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_SERVERS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| effective_config_for_project(project_root).get("mcpServers").cloned());
    parse_mcp_servers_value(raw_val)
}

#[allow(dead_code)]
pub fn current_mcp_servers() -> Arc<HashMap<String, ExternalMcpServerConfig>> {
    if std::env::var("EASY_MCP_SERVERS")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Arc::new(load_mcp_servers());
    }
    type CacheEntry = (
        PathBuf,
        Option<SystemTime>,
        u64,
        Arc<HashMap<String, ExternalMcpServerConfig>>,
    );
    static CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((ref p, cached_m, cached_g, ref map)) = *guard {
        if *p == cfg_path && cached_m == mtime && cached_g == epoch {
            return Arc::clone(map);
        }
    }
    let fresh = Arc::new(load_mcp_servers());
    *guard = Some((cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

pub fn current_mcp_servers_for_project(
    project_root: &Path,
) -> Arc<HashMap<String, ExternalMcpServerConfig>> {
    if std::env::var("EASY_MCP_SERVERS")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Arc::new(load_mcp_servers_for_project(project_root));
    }
    type CacheEntry = (
        PathBuf,
        Option<SystemTime>,
        u64,
        Arc<HashMap<String, ExternalMcpServerConfig>>,
    );
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let key = normalize_project_key(project_root);
    let mut guard = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((p, cached_m, cached_g, map)) = guard.get(&key) {
        if *p == cfg_path && *cached_m == mtime && *cached_g == epoch {
            return Arc::clone(map);
        }
    }
    let fresh = Arc::new(load_mcp_servers_for_project(project_root));
    guard.insert(key, (cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

fn parse_lsp_servers_value(raw_val: Option<Value>) -> HashMap<String, LspServerConfig> {
    let Some(Value::Object(obj)) = raw_val else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (name, val) in obj {
        let valid = !name.trim().is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !valid {
            continue;
        }
        if let Ok(mut cfg) = serde_json::from_value::<LspServerConfig>(val) {
            cfg.command = cfg.command.trim().to_string();
            cfg.cwd = cfg.cwd.trim().to_string();
            cfg.extensions = clean_rule_list(cfg.extensions)
                .into_iter()
                .map(|e| {
                    let low = e.to_ascii_lowercase();
                    if low.starts_with('.') {
                        low
                    } else {
                        format!(".{low}")
                    }
                })
                .collect();
            cfg.language_ids = clean_rule_list(cfg.language_ids)
                .into_iter()
                .map(|l| l.to_ascii_lowercase())
                .collect();
            if cfg.timeout_ms == 0 {
                cfg.timeout_ms = default_lsp_timeout_ms();
            }
            out.insert(name, cfg);
        }
    }
    out
}

pub fn load_lsp_servers() -> HashMap<String, LspServerConfig> {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_LSP_SERVERS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| load_config().get("lspServers").cloned());
    parse_lsp_servers_value(raw_val)
}

pub fn load_lsp_servers_for_project(project_root: &Path) -> HashMap<String, LspServerConfig> {
    let raw_val: Option<Value> = std::env::var("EASY_MCP_LSP_SERVERS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| effective_config_for_project(project_root).get("lspServers").cloned());
    parse_lsp_servers_value(raw_val)
}

pub fn current_lsp_servers_for_project(
    project_root: &Path,
) -> Arc<HashMap<String, LspServerConfig>> {
    if std::env::var("EASY_MCP_LSP_SERVERS")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Arc::new(load_lsp_servers_for_project(project_root));
    }
    type CacheEntry = (
        PathBuf,
        Option<SystemTime>,
        u64,
        Arc<HashMap<String, LspServerConfig>>,
    );
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let key = normalize_project_key(project_root);
    let mut guard = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((p, cached_m, cached_g, map)) = guard.get(&key) {
        if *p == cfg_path && *cached_m == mtime && *cached_g == epoch {
            return Arc::clone(map);
        }
    }
    let fresh = Arc::new(load_lsp_servers_for_project(project_root));
    guard.insert(key, (cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

#[allow(dead_code)]
pub fn current_rules() -> Arc<RulesConfig> {
    if std::env::var("EASY_MCP_RULES")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Arc::new(load_rules());
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, Arc<RulesConfig>);
    static CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((ref p, cached_m, cached_g, ref rules)) = *guard {
        if *p == cfg_path && cached_m == mtime && cached_g == epoch {
            return Arc::clone(rules);
        }
    }
    let fresh = Arc::new(load_rules());
    *guard = Some((cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

pub fn current_rules_for_project(project_root: &Path) -> Arc<RulesConfig> {
    if std::env::var("EASY_MCP_RULES")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Arc::new(load_rules_for_project(project_root));
    }
    type CacheEntry = (PathBuf, Option<SystemTime>, u64, Arc<RulesConfig>);
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    let cfg_path = config_file();
    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let epoch = CONFIG_GEN.load(Ordering::SeqCst);
    let key = normalize_project_key(project_root);
    let mut guard = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some((p, cached_m, cached_g, rules)) = guard.get(&key) {
        if *p == cfg_path && *cached_m == mtime && *cached_g == epoch {
            return Arc::clone(rules);
        }
    }
    let fresh = Arc::new(load_rules_for_project(project_root));
    guard.insert(key, (cfg_path, mtime, epoch, Arc::clone(&fresh)));
    fresh
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminRecord {
    pub pid: u32,
    pub port: u16,
    pub admin: String,
    // Defaults: records written by server.js lack these fields; they must still parse so dead ones get cleaned up.
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub sandbox: bool,
    #[serde(rename = "startedAt", default)]
    pub started_at: String,
}

fn default_autostart_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermanentInstance {
    pub id: String,
    pub slug: String,
    pub folder: String,
    pub port: u16,
    pub token: String,
    #[serde(default = "default_autostart_true")]
    pub autostart: bool,
}

pub fn slugify_folder(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches(['/', '\\']);
    let leaf = trimmed
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(trimmed);
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in leaf.chars() {
        let mapped = match ch.to_lowercase().next().unwrap_or(ch) {
            'a'..='z' | '0'..='9' => Some(ch.to_ascii_lowercase()),
            '\u{00e0}'..='\u{00e5}' => Some('a'),
            '\u{00e7}' => Some('c'),
            '\u{00e8}'..='\u{00eb}' => Some('e'),
            '\u{00ec}'..='\u{00ef}' => Some('i'),
            '\u{00f1}' => Some('n'),
            '\u{00f2}'..='\u{00f6}' => Some('o'),
            '\u{00f9}'..='\u{00fc}' => Some('u'),
            '\u{00fd}' | '\u{00ff}' => Some('y'),
            _ => None,
        };
        if let Some(c) = mapped {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let clean = out.trim_matches('-').to_string();
    if clean.is_empty() || matches!(clean.as_str(), "mcp" | "sse" | "messages" | "api" | "dashboard") {
        "project".to_string()
    } else {
        clean
    }
}

pub fn unique_slug(desired: &str, existing: &[PermanentInstance]) -> String {
    let base = slugify_folder(desired);
    if !existing.iter().any(|i| i.slug.eq_ignore_ascii_case(&base)) {
        return base;
    }
    for n in 2..=9999 {
        let cand = format!("{base}-{n}");
        if !existing.iter().any(|i| i.slug.eq_ignore_ascii_case(&cand)) {
            return cand;
        }
    }
    format!("{base}-{}", random_hex(3))
}

pub fn next_permanent_port(existing: &[PermanentInstance]) -> u16 {
    for p in 9501..=10500 {
        if p == 9511 {
            continue;
        }
        if existing.iter().any(|i| i.port == p) {
            continue;
        }
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
    9501
}

pub fn load_permanent_instances() -> Vec<PermanentInstance> {
    let path = permanent_instances_file();
    read_saved(&path).unwrap_or_else(|e| {
        crate::debug_log::error("config", e.to_string());
        None
    }).unwrap_or_default()
}

pub fn save_permanent_instances(list: &[PermanentInstance]) -> Result<()> {
    let path = permanent_instances_file();
    let bytes = serde_json::to_vec_pretty(list)?;
    write_atomic(&path, &bytes, true)
}

/// Path for display: drops the Windows verbatim prefix (`\\?\`) that `fs::canonicalize` adds.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

pub fn expand_env_vars(input: &str) -> String {
    let mut out = input.to_string();
    // 1. Expand Windows-style %VAR%
    let mut cursor = 0;
    while let Some(rel_start) = out[cursor..].find('%') {
        let start = cursor + rel_start;
        if let Some(rel_end) = out[start + 1..].find('%') {
            let end = start + 1 + rel_end;
            let var_name = &out[start + 1..end];
            if !var_name.is_empty() && var_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                if let Ok(val) = std::env::var(var_name) {
                    out.replace_range(start..=end, &val);
                    cursor = start + val.len();
                    continue;
                }
            }
            cursor = end + 1;
            continue;
        }
        break;
    }
    // 2. Expand POSIX-style ${VAR} and $VAR
    let mut posix = String::with_capacity(out.len());
    let bytes = out.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'{' {
                if let Some(rel_close) = out[i + 2..].find('}') {
                    let var_name = &out[i + 2..i + 2 + rel_close];
                    if !var_name.is_empty()
                        && var_name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        if let Ok(val) = std::env::var(var_name) {
                            posix.push_str(&val);
                            i = i + 2 + rel_close + 1;
                            continue;
                        }
                    }
                }
            } else if bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_' {
                let mut end = i + 2;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                let var_name = &out[i + 1..end];
                if let Ok(val) = std::env::var(var_name) {
                    posix.push_str(&val);
                    i = end;
                    continue;
                }
            }
        }
        let ch = out[i..].chars().next().unwrap();
        posix.push(ch);
        i += ch.len_utf8();
    }
    out = posix;
    // 3. Expand leading ~, ~/ or ~\ using user_home() (respects HOME/USERPROFILE overrides)
    if out == "~" {
        return user_home().to_string_lossy().into_owned();
    }
    if let Some(rest) = out.strip_prefix("~/").or_else(|| out.strip_prefix("~\\")) {
        return user_home().join(rest).to_string_lossy().into_owned();
    }
    out
}

/// Single source of truth for image MIME types supported across MCP tools & AI Studio.
pub fn image_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Single source of truth for non-image multimodal MIME types (audio, video, PDF, Office/OpenDocument).
pub fn multimodal_media_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "ogg" => Some("audio/ogg"),
        "m4a" => Some("audio/mp4"),
        "flac" => Some("audio/flac"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        "pdf" => Some("application/pdf"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "doc" => Some("application/msword"),
        "dotx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.template"),
        "odt" => Some("application/vnd.oasis.opendocument.text"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "ppt" => Some("application/vnd.ms-powerpoint"),
        "odp" => Some("application/vnd.oasis.opendocument.presentation"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "xls" => Some("application/vnd.ms-excel"),
        "ods" => Some("application/vnd.oasis.opendocument.spreadsheet"),
        _ => None,
    }
}

/// Returns a MIME type for any supported image or multimodal media/document file extension.
pub fn media_mime_for_ext(ext: &str) -> Option<&'static str> {
    image_mime_for_ext(ext).or_else(|| multimodal_media_mime_for_ext(ext))
}

/// Returns the best MIME type for attaching any project file (media, Office doc, or text/markup).
pub fn attachment_mime_for_ext(ext: &str) -> &'static str {
    if let Some(m) = media_mime_for_ext(ext) {
        return m;
    }
    match ext.to_ascii_lowercase().as_str() {
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "svg" => "image/svg+xml",
        "xml" => "text/xml",
        _ => "text/plain",
    }
}

/// Reverse lookup from MIME type (ignoring parameters like `;charset=utf-8`) to canonical extension.
pub fn ext_for_mime(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "audio/wav" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" => "ogg",
        "audio/mp4" => "m4a",
        "audio/flac" => "flac",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "application/pdf" => "pdf",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template" => "dotx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.oasis.opendocument.presentation" => "odp",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        _ => "bin",
    }
}

/// Returns true when `mime` represents an Office or OpenDocument binary document.
pub fn is_office_document_mime(mime: &str) -> bool {
    mime.contains("wordprocessingml")
        || mime.contains("presentationml")
        || mime.contains("spreadsheetml")
        || mime.contains("opendocument")
        || matches!(
            mime,
            "application/msword" | "application/vnd.ms-powerpoint" | "application/vnd.ms-excel"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_folder_normalizes_and_avoids_reserved() {
        assert_eq!(slugify_folder(r"C:\projects\My Project 2026\"), "my-project-2026");
        assert_eq!(slugify_folder("/srv/projects/Cafe\u{00e9}"), "cafee");
        assert_eq!(slugify_folder("mcp"), "project");
        assert_eq!(slugify_folder("///"), "project");
    }

    #[test]
    fn unique_slug_appends_numeric_suffix_on_collision() {
        let existing = vec![
            PermanentInstance {
                id: "1".into(),
                slug: "app".into(),
                folder: "/a/app".into(),
                port: 9501,
                token: "t1".into(),
                autostart: true,
            },
            PermanentInstance {
                id: "2".into(),
                slug: "app-2".into(),
                folder: "/b/app".into(),
                port: 9502,
                token: "t2".into(),
                autostart: true,
            },
        ];
        assert_eq!(unique_slug("/c/app", &existing), "app-3");
        assert_eq!(unique_slug("/c/other", &existing), "other");
    }

    #[test]
    fn trust_mode_normalizes_known_and_defaults_to_standard() {
        assert_eq!(normalize_trust_mode("undoable"), "undoable");
        assert_eq!(normalize_trust_mode("FULL"), "full");
        assert_eq!(normalize_trust_mode("standard"), "standard");
        assert_eq!(normalize_trust_mode("invalid"), "standard");
        assert_eq!(normalize_trust_mode(""), "standard");
    }

    #[test]
    fn merge_project_config_inherits_global_and_overrides_fields() {
        let global: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "readOnly": false,
            "disableShell": true,
            "trustMode": "standard",
            "budgetAppelMs": 15000,
            "rules": {
                "blockUnsafeGit": true,
                "blockedPaths": [".env"],
                "extraInstructions": "Global note",
                "tasks": [
                    { "name": "lint", "program": "npm", "args": ["run", "lint"], "policy": "ask" },
                    { "name": "test", "program": "npm", "args": ["test"], "policy": "ask" }
                ]
            },
            "mcpServers": {
                "gh": { "enabled": true, "command": "gh-mcp", "policy": "ask" }
            }
        }))
        .unwrap();

        let proj: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "trustMode": "undoable",
            "rules": {
                "blockedPaths": [".env", "secrets/**"],
                "tasks": [
                    { "name": "test", "program": "cargo", "args": ["test"], "policy": "auto" },
                    { "name": "build", "program": "cargo", "args": ["build"], "policy": "ask" }
                ]
            },
            "mcpServers": {
                "gh": { "enabled": false }
            }
        }))
        .unwrap();

        let merged = merge_project_config(&global, &proj);
        assert_eq!(merged["readOnly"], serde_json::json!(false));
        assert_eq!(merged["disableShell"], serde_json::json!(true));
        assert_eq!(merged["trustMode"], serde_json::json!("undoable"));
        assert_eq!(merged["budgetAppelMs"], serde_json::json!(15000));
        assert_eq!(merged["rules"]["blockUnsafeGit"], serde_json::json!(true));
        assert_eq!(merged["rules"]["extraInstructions"], serde_json::json!("Global note"));
        assert_eq!(merged["rules"]["blockedPaths"], serde_json::json!([".env", "secrets/**"]));

        let tasks = merged["rules"]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 3);
        let test_task = tasks.iter().find(|t| t["name"] == "test").unwrap();
        assert_eq!(test_task["program"], serde_json::json!("cargo"));
        assert_eq!(test_task["policy"], serde_json::json!("auto"));

        assert_eq!(merged["mcpServers"]["gh"]["enabled"], serde_json::json!(false));
        assert_eq!(merged["mcpServers"]["gh"]["command"], serde_json::json!("gh-mcp"));
    }

    #[test]
    fn remove_nested_value_prunes_empty_parent_objects() {
        let mut obj: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "rules": { "extraInstructions": "only me" },
            "sandbox": { "moteur": "wsl-bwrap", "worktreeParSeance": true },
            "readOnly": true
        }))
        .unwrap();
        assert!(remove_nested_value(&mut obj, "rules.extraInstructions"));
        assert!(!obj.contains_key("rules"));
        assert_eq!(count_project_overrides(&obj), 3);
        let badges = project_override_badges(&obj);
        assert!(badges.contains(&"ro".to_string()));
        assert!(badges.contains(&"sandbox".to_string()));
        assert!(badges.contains(&"worktree".to_string()));
        assert!(effective_worktree_isolation(&obj));
        assert!(remove_nested_value(&mut obj, "sandbox.moteur"));
        assert!(remove_nested_value(&mut obj, "sandbox.worktreeParSeance"));
        assert!(!obj.contains_key("sandbox"));
        assert_eq!(count_project_overrides(&obj), 1);
    }

    #[test]
    fn expand_env_vars_supports_posix_windows_and_tilde() {
        let home_str = user_home().to_string_lossy().into_owned();
        assert_eq!(expand_env_vars("~"), home_str);
        assert_eq!(
            expand_env_vars("~/projects/demo"),
            user_home().join("projects/demo").to_string_lossy()
        );
        // PATH is always set on Windows, Linux, and macOS
        let path_val = std::env::var("PATH").unwrap_or_default();
        assert_eq!(expand_env_vars("${PATH}/x"), format!("{path_val}/x"));
        assert_eq!(expand_env_vars("$PATH/y"), format!("{path_val}/y"));
        assert_eq!(expand_env_vars("%PATH%/z"), format!("{path_val}/z"));
        assert_eq!(expand_env_vars("$UNSET_REBOUND_VAR_999/a"), "$UNSET_REBOUND_VAR_999/a");
    }

    #[test]
    fn copy_dir_recursive_missing_skips_nested_destination() {
        let base = std::env::temp_dir().join(format!("rebound-copy-loop-{}", random_hex(6)));
        let hist = base.join("historique");
        let nested_new = hist.join("nested-cfg");
        fs::create_dir_all(&nested_new).unwrap();
        fs::write(hist.join("a.txt"), b"hello").unwrap();
        let copied = copy_dir_recursive_missing(&hist, &nested_new.join("historique"), Some(&nested_new));
        assert_eq!(copied, 1);
        assert!(nested_new.join("historique").join("a.txt").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn factory_reset_in_dir_wipes_all_state_and_pointers() {
        let base = std::env::temp_dir().join(format!("rebound-factory-reset-{}", random_hex(6)));
        let home = base.join("home");
        let sb_dir = base.join("bac-a-sable");
        let ptr_dir = base.join("pointers");
        fs::create_dir_all(home.join("historique").join("0123456789abcdef")).unwrap();
        fs::create_dir_all(home.join("captures")).unwrap();
        fs::create_dir_all(&sb_dir).unwrap();
        fs::create_dir_all(&ptr_dir).unwrap();

        for f in [
            "config.json",
            "permanent-instances.json",
            "interface.json",
            "recent-projects.json",
            "token",
            "sandbox.json",
            "update-check.json",
            "debug.log",
            "activite-9100.json",
            "admin-9100.json",
        ] {
            fs::write(home.join(f), b"data").unwrap();
        }
        fs::write(home.join("historique").join("0123456789abcdef").join("c1.json"), b"{}").unwrap();
        let sb_cfg = sb_dir.join("config.json");
        fs::write(&sb_cfg, b"{\"moteur\":\"docker\"}").unwrap();
        let ptr1 = ptr_dir.join("data-dir.txt");
        let ptr2 = ptr_dir.join("rebound-home.txt");
        fs::write(&ptr1, b"H:/custom\n").unwrap();
        fs::write(&ptr2, b"H:/custom\n").unwrap();

        let res = factory_reset_in_dir(&home, Some(&sb_cfg), &[ptr1.clone(), ptr2.clone()]).unwrap();
        assert_eq!(res["removedFiles"].as_u64().unwrap(), 11);
        assert_eq!(res["removedDirs"].as_u64().unwrap(), 2);
        assert_eq!(res["removedPointers"].as_u64().unwrap(), 2);
        assert!(!home.join("config.json").exists());
        assert!(!home.join("token").exists());
        assert!(!home.join("historique").exists());
        assert!(!sb_cfg.exists());
        assert!(!ptr1.exists());
        assert!(!ptr2.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn factory_reset_leaves_files_that_are_not_ours() {
        let base = std::env::temp_dir().join(format!("rebound-reset-shared-{}", random_hex(6)));
        let theirs = ["logs/a.txt", "captures/holiday.png", "historique/notes/n.txt", "build.log", "draft.tmp"];
        for f in theirs.iter().chain(&["config.json", "historique/0123456789abcdef/journal.jsonl"]) {
            fs::create_dir_all(base.join(f).parent().unwrap()).unwrap();
            fs::write(base.join(f), b"x").unwrap();
        }
        factory_reset_in_dir(&base, None, &[]).unwrap();
        for f in theirs {
            assert!(base.join(f).is_file(), "{f} was deleted");
        }
        assert!(!base.join("config.json").exists() && !base.join("historique/0123456789abcdef").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn purge_project_config_clears_overrides_recent_and_history_without_touching_folder() {
        let base = std::env::temp_dir().join(format!("rebound-purge-proj-{}", random_hex(6)));
        let home = base.join("home");
        let proj_a = base.join("proj-a");
        let proj_b = base.join("proj-b");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj_a).unwrap();
        fs::create_dir_all(&proj_b).unwrap();
        let user_file = proj_a.join("keep-me.txt");
        fs::write(&user_file, b"important user data").unwrap();

        let disp_a = canonical_project_display(&proj_a);
        let disp_b = canonical_project_display(&proj_b);
        let cfg = json!({
            "readOnly": false,
            "projects": {
                disp_a.clone(): { "readOnly": true, "tunnel": "none" },
                disp_b.clone(): { "disableShell": false }
            }
        });
        fs::write(home.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
        fs::write(
            home.join("recent-projects.json"),
            serde_json::to_string_pretty(&vec![&disp_a, &disp_b]).unwrap(),
        )
        .unwrap();

        let hash_a = crate::security::sha256_hex(&disp_a.to_ascii_lowercase())[..16].to_string();
        let hist_a = home.join("historique").join(&hash_a);
        fs::create_dir_all(&hist_a).unwrap();
        fs::write(hist_a.join("journal.jsonl"), b"{}\n").unwrap();

        let res = purge_project_config_in_home(&home, &proj_a).unwrap();
        assert_eq!(res["removedOverrides"].as_u64().unwrap(), 1);
        assert!(res["removedRecent"].as_bool().unwrap());
        assert_eq!(res["removedHistory"].as_u64().unwrap(), 1);

        let after_cfg = load_json_object(&home.join("config.json"));
        let projs = after_cfg["projects"].as_object().unwrap();
        assert!(!projs.contains_key(&disp_a));
        assert!(projs.contains_key(&disp_b));

        let recents: Vec<String> =
            serde_json::from_str(&fs::read_to_string(home.join("recent-projects.json")).unwrap())
                .unwrap();
        assert_eq!(recents, vec![disp_b]);
        assert!(!hist_a.exists());
        assert_eq!(fs::read_to_string(&user_file).unwrap(), "important user data");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn shared_mime_table_roundtrips_media_and_office_docs() {
        for (ext, expected_mime) in [
            ("png", "image/png"),
            ("MP4", "video/mp4"),
            ("pdf", "application/pdf"),
            ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            ("odt", "application/vnd.oasis.opendocument.text"),
        ] {
            let mime = media_mime_for_ext(ext).expect(ext);
            assert_eq!(mime, expected_mime);
            assert_eq!(ext_for_mime(mime), ext.to_ascii_lowercase());
        }
        assert!(is_office_document_mime(media_mime_for_ext("docx").unwrap()));
        assert!(!is_office_document_mime("image/png"));
        assert_eq!(attachment_mime_for_ext("svg"), "image/svg+xml");
        assert_eq!(ext_for_mime("image/png; charset=binary"), "png");
    }
}
