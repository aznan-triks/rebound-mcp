use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use chrono::{DateTime, Duration, Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};

use crate::config::{
    activity_file, easy_mcp_home, expand_env_vars, load_json_object, sandbox_config_file,
    sandbox_state_file, supervisor_log_file, supervisor_state_file, AdminRecord,
};
use crate::platform::{is_process_alive, listening_pid};

/// Lists live running rebound-mcp server instances discovered from `<home>/admin-*.json`,
/// pruning stale records whose process is no longer alive.
pub fn list_running_instances() -> Vec<AdminRecord> {
    let mut out = Vec::new();
    let dir = easy_mcp_home();
    if let Ok(rd) = fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let fname = ent.file_name().to_string_lossy().into_owned();
            if fname.starts_with("admin-") && fname.ends_with(".json") {
                if let Ok(txt) = fs::read_to_string(ent.path()) {
                    if let Ok(rec) = serde_json::from_str::<AdminRecord>(&txt) {
                        let alive = !rec.admin.is_empty()
                            && (is_process_alive(rec.pid)
                                || listening_pid(rec.port) == Some(rec.pid));
                        if alive {
                            out.push(rec);
                        } else {
                            let _ = fs::remove_file(ent.path());
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| (!a.sandbox).cmp(&(!b.sandbox)).then(a.port.cmp(&b.port)));
    out
}

#[derive(Debug, Clone)]
pub struct SupervisorSettings {
    pub auto_off: bool,
    pub idle_minutes: f64,
    pub win_startup: bool,
    pub port: u16,
    pub work_dir: String,
}

impl Default for SupervisorSettings {
    fn default() -> Self {
        Self {
            auto_off: true,
            idle_minutes: 15.0,
            win_startup: true,
            port: 9494,
            work_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoxState {
    #[serde(rename = "easyMcpPid", default)]
    pub easy_mcp_pid: Option<u32>,
    #[serde(rename = "allumeLe", default)]
    pub started_at: String,
    #[serde(default)]
    pub dossier: String,
    #[serde(default)]
    pub synchro: bool,
    #[serde(default)]
    pub moteur: String,
    #[serde(rename = "binaireConteneur", default)]
    pub custom_cli: String,
    #[serde(rename = "wslDistro", default)]
    pub wsl_distro: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityState {
    pub pid: u32,
    #[serde(rename = "dernierAppel", default)]
    pub last_call: Option<String>,
    #[serde(rename = "tachesEnCours", default)]
    pub running_jobs: u64,
    #[serde(rename = "ecritLe", default)]
    pub written_at: String,
}

#[derive(Debug, Clone)]
pub struct SupervisorDecision {
    pub state: &'static str,  // eteint | allume | allumage | extinction | abandonne
    pub action: &'static str, // rien | avertir | eteindre | nettoyer
    pub remaining_minutes: Option<f64>,
}

struct SupSettingsCache {
    checked_at: Instant,
    mtime: Option<SystemTime>,
    settings: SupervisorSettings,
}

pub fn load_supervisor_settings() -> SupervisorSettings {
    static CACHE: OnceLock<Mutex<Option<SupSettingsCache>>> = OnceLock::new();
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    let now = Instant::now();
    let cfg_path = sandbox_config_file();

    if let Some(c) = guard.as_ref() {
        if now.duration_since(c.checked_at) < std::time::Duration::from_secs(2) {
            return c.settings.clone();
        }
        let cur_mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
        if cur_mtime == c.mtime {
            let s = c.settings.clone();
            if let Some(cm) = guard.as_mut() {
                cm.checked_at = now;
            }
            return s;
        }
    }

    let mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let obj = load_json_object(&cfg_path);
    let mut s = SupervisorSettings::default();
    if let Some(sup) = obj.get("superviseur").and_then(|v| v.as_object()) {
        if let Some(b) = sup.get("extinctionAuto").and_then(|v| v.as_bool()) {
            s.auto_off = b;
        }
        if let Some(n) = sup.get("delaiMinutes").and_then(|v| v.as_f64()) {
            s.idle_minutes = n;
        }
        if let Some(b) = sup.get("demarrageWindows").and_then(|v| v.as_bool()) {
            s.win_startup = b;
        }
    }
    if let Some(p) = obj.get("port").and_then(|v| v.as_u64()) {
        s.port = p as u16;
    }
    if let Some(d) = obj.get("dossierTravail").and_then(|v| v.as_str()) {
        s.work_dir = expand_env_vars(d);
    }
    *guard = Some(SupSettingsCache {
        checked_at: now,
        mtime,
        settings: s.clone(),
    });
    s
}

pub fn parse_local_datetime(raw: &str) -> Option<DateTime<Local>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Local));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S") {
        return Local.from_local_datetime(&naive).single();
    }
    None
}

pub fn decide_supervisor(
    now: DateTime<Local>,
    operation: &str,
    box_state: Option<&BoxState>,
    activity: Option<&ActivityState>,
    server_alive: bool,
    settings: &SupervisorSettings,
    keep_until: Option<DateTime<Local>>,
    warned_at: Option<DateTime<Local>>,
) -> SupervisorDecision {
    if !operation.is_empty() {
        let st = match operation {
            "allumage" => "allumage",
            "extinction" => "extinction",
            _ => "allumage",
        };
        return SupervisorDecision {
            state: st,
            action: "rien",
            remaining_minutes: None,
        };
    }
    let Some(bs) = box_state else {
        return SupervisorDecision {
            state: "eteint",
            action: "rien",
            remaining_minutes: None,
        };
    };
    let started = parse_local_datetime(&bs.started_at).unwrap_or(now);
    let activity_matches = activity
        .and_then(|a| parse_local_datetime(&a.written_at))
        .is_some_and(|w| w >= started - Duration::seconds(5));

    if !(server_alive && activity_matches) {
        if now - started < Duration::minutes(3) {
            return SupervisorDecision {
                state: "allumage",
                action: "rien",
                remaining_minutes: None,
            };
        }
        return SupervisorDecision {
            state: "abandonne",
            action: "nettoyer",
            remaining_minutes: None,
        };
    }

    let act = activity.unwrap();
    let mut last = started;
    if let Some(call_ts) = act.last_call.as_deref().and_then(parse_local_datetime) {
        if call_ts > last {
            last = call_ts;
        }
    }
    if act.running_jobs > 0 {
        if let Some(w) = parse_local_datetime(&act.written_at) {
            if now - w < Duration::minutes(3) {
                last = now;
            }
        }
    }

    let elapsed_min = (now - last).num_seconds() as f64 / 60.0;
    let remaining = settings.idle_minutes - elapsed_min;
    let mut decision = SupervisorDecision {
        state: "allume",
        action: "rien",
        remaining_minutes: Some(remaining),
    };

    if !settings.auto_off {
        return decision;
    }
    if keep_until.is_some_and(|k| k > now) {
        return decision;
    }
    let warned = warned_at.is_some_and(|w| w > last);
    if remaining <= 0.0 && warned && warned_at.is_some_and(|w| (now - w).num_seconds() >= 55) {
        decision.action = "eteindre";
    } else if remaining <= 1.0 && !warned {
        decision.action = "avertir";
    }
    decision
}

pub fn read_box_state() -> Option<BoxState> {
    fs::read_to_string(sandbox_state_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn read_activity(port: u16) -> Option<ActivityState> {
    fs::read_to_string(activity_file(port))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn read_keep_until() -> Option<DateTime<Local>> {
    let obj = load_json_object(&supervisor_state_file());
    obj.get("garderJusqua")
        .and_then(|v| v.as_str())
        .and_then(parse_local_datetime)
}

pub fn append_supervisor_log(msg: &str) {
    let path = supervisor_log_file();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {msg}", Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

/// Runs the cross-platform headless supervisor loop (auto-shutdown on idle, dead sandbox cleanup).
pub async fn run_supervisor_loop() -> anyhow::Result<()> {
    // One supervisor at a time: the window and the startup entry can both run this loop.
    let lock = fs::File::create(supervisor_log_file().with_extension("lock"))?;
    while lock.try_lock().is_err() {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
    append_supervisor_log("Rust supervisor started");
    let mut warned_at: Option<DateTime<Local>> = None;
    loop {
        let settings = load_supervisor_settings();
        let box_state = read_box_state();
        let activity = read_activity(settings.port);
        let alive = activity.as_ref().is_some_and(|a| is_process_alive(a.pid));
        let keep_until = read_keep_until();
        let now = Local::now();

        let decision = decide_supervisor(
            now,
            "",
            box_state.as_ref(),
            activity.as_ref(),
            alive,
            &settings,
            keep_until,
            warned_at,
        );

        match decision.action {
            "avertir" => {
                warned_at = Some(now);
                append_supervisor_log("Sandbox idle warning: auto-shutdown in 1 minute");
            }
            "eteindre" | "nettoyer" => {
                append_supervisor_log(&format!(
                    "Supervisor triggering sandbox stop (action={})",
                    decision.action
                ));
                let _ = crate::sandbox::stop_sandbox(false).await;
                warned_at = None;
            }
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    }
}

pub fn ensure_startup_entry(enabled: bool) -> &'static str {
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let startup_dir = std::path::PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup");
            let startup = startup_dir.join("rebound-mcp Supervisor.cmd");
            let legacy_startup = startup_dir.join("Easy MCP Supervisor.cmd");
            let ps_lnk = startup_dir.join("rebound-mcp - Supervisor.lnk");
            let legacy_ps_lnk = startup_dir.join("Easy MCP - Supervisor.lnk");
            if !enabled {
                let mut removed = false;
                for p in [&startup, &legacy_startup, &ps_lnk, &legacy_ps_lnk] {
                    if p.exists() && fs::remove_file(p).is_ok() {
                        removed = true;
                    }
                }
                return if removed { "removed" } else { "absent" };
            }
            for old in [&legacy_startup, &ps_lnk, &legacy_ps_lnk] {
                if old.exists() {
                    let _ = fs::remove_file(old);
                }
            }
            if let Ok(exe) = std::env::current_exe() {
                let raw = exe.to_string_lossy();
                let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
                // cmd.exe reads the file in the OEM code page: an accent in the path needs UTF-8 first.
                let content = format!("@echo off\r\nchcp 65001 >nul\r\nstart \"\" /B \"{clean}\" supervisor\r\n");
                if fs::write(&startup, content).is_ok() {
                    return "added";
                }
            }
        }
        return "absent";
    }
    #[cfg(target_os = "macos")]
    {
        let home = crate::config::user_home();
        let agents_dir = home.join("Library").join("LaunchAgents");
        let plist = agents_dir.join("com.reboundmcp.supervisor.plist");
        let legacy = agents_dir.join("com.easymcp.supervisor.plist");
        if !enabled {
            let mut removed = false;
            for p in [&plist, &legacy] {
                if p.exists() && fs::remove_file(p).is_ok() {
                    removed = true;
                }
            }
            return if removed { "removed" } else { "absent" };
        }
        if legacy.exists() {
            let _ = fs::remove_file(&legacy);
        }
        if let Ok(exe) = std::env::current_exe() {
            let _ = fs::create_dir_all(&agents_dir);
            let exe_xml = exe
                .display()
                .to_string()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let content = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>com.reboundmcp.supervisor</string>\n<key>ProgramArguments</key><array><string>{exe_xml}</string><string>supervisor</string></array>\n<key>RunAtLoad</key><true/>\n</dict></plist>\n"
            );
            if fs::write(&plist, content).is_ok() {
                return "added";
            }
        }
        return "absent";
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(cfg) = dirs::config_dir() {
            let auto_dir = cfg.join("autostart");
            let desktop = auto_dir.join("rebound-mcp-supervisor.desktop");
            let legacy = auto_dir.join("easy-mcp-supervisor.desktop");
            if !enabled {
                let mut removed = false;
                for p in [&desktop, &legacy] {
                    if p.exists() && fs::remove_file(p).is_ok() {
                        removed = true;
                    }
                }
                return if removed { "removed" } else { "absent" };
            }
            if legacy.exists() {
                let _ = fs::remove_file(&legacy);
            }
            if let Ok(exe) = std::env::current_exe() {
                let _ = fs::create_dir_all(&auto_dir);
                let exe_esc = exe.display().to_string().replace('"', "\\\"");
                let content = format!(
                    "[Desktop Entry]\nType=Application\nName=rebound-mcp Supervisor\nExec=\"{exe_esc}\" supervisor\nHidden=false\nX-GNOME-Autostart-enabled=true\n"
                );
                if fs::write(&desktop, content).is_ok() {
                    return "added";
                }
            }
        }
        return "absent";
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = enabled;
        "absent"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_time() -> DateTime<Local> {
        let naive = NaiveDateTime::parse_from_str("2026-11-24T20:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        Local.from_local_datetime(&naive).single().unwrap()
    }

    fn mk_box(t: DateTime<Local>, min_ago: i64) -> BoxState {
        BoxState {
            easy_mcp_pid: Some(1),
            started_at: (t - Duration::minutes(min_ago)).format("%Y-%m-%dT%H:%M:%S").to_string(),
            dossier: String::new(),
            synchro: false,
            moteur: String::new(),
            custom_cli: String::new(),
            wsl_distro: String::new(),
        }
    }

    fn mk_act(
        t: DateTime<Local>,
        call_min_ago: Option<i64>,
        running_jobs: u64,
        written_min_ago: Option<i64>,
    ) -> ActivityState {
        let w = written_min_ago.unwrap_or_else(|| call_min_ago.unwrap_or(59));
        ActivityState {
            pid: 1,
            last_call: call_min_ago.map(|m| (t - Duration::minutes(m)).to_utc().to_rfc3339()),
            running_jobs,
            written_at: (t - Duration::minutes(w)).to_utc().to_rfc3339(),
        }
    }

    #[test]
    fn supervisor_decision_matrix_matches_legacy_spec() {
        let t = base_time();
        let cfg = SupervisorSettings {
            auto_off: true,
            idle_minutes: 15.0,
            ..Default::default()
        };

        // Nothing started -> eteint / rien
        let d = decide_supervisor(t, "", None, None, true, &cfg, None, None);
        assert_eq!((d.state, d.action), ("eteint", "rien"));

        // Operation running -> allumage / rien
        let bs60 = mk_box(t, 60);
        let act5 = mk_act(t, Some(5), 0, None);
        let d = decide_supervisor(t, "allumage", Some(&bs60), Some(&act5), true, &cfg, None, None);
        assert_eq!((d.state, d.action), ("allumage", "rien"));

        // Server not ready yet (1 min) -> wait
        let bs1 = mk_box(t, 1);
        let d = decide_supervisor(t, "", Some(&bs1), None, false, &cfg, None, None);
        assert_eq!(d.action, "rien");

        // Server dead after 10 min -> abandonne / nettoyer
        let bs10 = mk_box(t, 10);
        let d = decide_supervisor(t, "", Some(&bs10), None, false, &cfg, None, None);
        assert_eq!((d.state, d.action), ("abandonne", "nettoyer"));

        // Stale activity file from previous run (reused PID) -> nettoyer
        let act_old = mk_act(t, None, 0, Some(30));
        let d = decide_supervisor(t, "", Some(&bs10), Some(&act_old), true, &cfg, None, None);
        assert_eq!(d.action, "nettoyer");

        // Last call 5 min ago -> ~10 min left
        let d = decide_supervisor(t, "", Some(&bs60), Some(&act5), true, &cfg, None, None);
        assert_eq!(d.action, "rien");
        assert_eq!(d.remaining_minutes.unwrap().round() as i64, 10);

        // 14.5 min idle -> avertir
        let act_14_5 = ActivityState {
            pid: 1,
            last_call: Some((t - Duration::seconds(14 * 60 + 30)).to_utc().to_rfc3339()),
            running_jobs: 0,
            written_at: (t - Duration::seconds(14 * 60 + 30)).to_utc().to_rfc3339(),
        };
        let d = decide_supervisor(t, "", Some(&bs60), Some(&act_14_5), true, &cfg, None, None);
        assert_eq!(d.action, "avertir");

        // Timeout passed and warned 1 min ago -> eteindre
        let act16 = mk_act(t, Some(16), 0, None);
        let d = decide_supervisor(
            t,
            "",
            Some(&bs60),
            Some(&act16),
            true,
            &cfg,
            None,
            Some(t - Duration::minutes(1)),
        );
        assert_eq!(d.action, "eteindre");

        // Warned 20 s ago -> keep waiting
        let d = decide_supervisor(
            t,
            "",
            Some(&bs60),
            Some(&act16),
            true,
            &cfg,
            None,
            Some(t - Duration::seconds(20)),
        );
        assert_eq!(d.action, "rien");

        // Warning older than last activity -> warn again
        let d = decide_supervisor(
            t,
            "",
            Some(&bs60),
            Some(&act16),
            true,
            &cfg,
            None,
            Some(t - Duration::minutes(30)),
        );
        assert_eq!(d.action, "avertir");

        // Running job with fresh activity file -> rien, ~15 min left
        let act_job_fresh = mk_act(t, Some(40), 1, Some(1));
        let d = decide_supervisor(t, "", Some(&bs60), Some(&act_job_fresh), true, &cfg, None, None);
        assert_eq!(d.action, "rien");
        assert!(d.remaining_minutes.unwrap() >= 14.9);

        // Running job with stale activity file (10 min) -> avertir
        let act_job_stale = mk_act(t, Some(40), 1, Some(10));
        let d = decide_supervisor(t, "", Some(&bs60), Some(&act_job_stale), true, &cfg, None, None);
        assert_eq!(d.action, "avertir");

        // Auto-shutdown disabled -> rien
        let cfg_off = SupervisorSettings {
            auto_off: false,
            idle_minutes: 15.0,
            ..Default::default()
        };
        let act40 = mk_act(t, Some(40), 0, None);
        let d = decide_supervisor(t, "", Some(&bs60), Some(&act40), true, &cfg_off, None, None);
        assert_eq!(d.action, "rien");

        // Keep running active -> rien; expired -> avertir
        let d = decide_supervisor(
            t,
            "",
            Some(&bs60),
            Some(&act40),
            true,
            &cfg,
            Some(t + Duration::minutes(30)),
            None,
        );
        assert_eq!(d.action, "rien");
        let d = decide_supervisor(
            t,
            "",
            Some(&bs60),
            Some(&act40),
            true,
            &cfg,
            Some(t - Duration::minutes(1)),
            None,
        );
        assert_eq!(d.action, "avertir");

        // No calls yet: counts from startup time (3 min ago -> 12 min left)
        let bs3 = mk_box(t, 3);
        let act_no_call = mk_act(t, None, 0, Some(2));
        let d = decide_supervisor(t, "", Some(&bs3), Some(&act_no_call), true, &cfg, None, None);
        assert_eq!(d.action, "rien");
        assert_eq!(d.remaining_minutes.unwrap().round() as i64, 12);
    }

    #[test]
    fn parse_local_datetime_handles_utc_and_naive() {
        let u = parse_local_datetime("2026-11-24T19:00:00.000Z").expect("RFC3339 UTC");
        assert_eq!(u.to_utc().to_rfc3339(), "2026-11-24T19:00:00+00:00");
        let l = parse_local_datetime("2026-11-24T19:00:00").expect("naive local");
        assert_eq!(l.format("%Y-%m-%dT%H:%M:%S").to_string(), "2026-11-24T19:00:00");
        assert!(parse_local_datetime("   ").is_none());
    }
}
