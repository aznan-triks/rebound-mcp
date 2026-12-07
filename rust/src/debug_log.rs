use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{easy_mcp_home, load_config, APP_VERSION};

const MAX_MEM_ENTRIES: usize = 400;
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugEntry {
    pub seq: u64,
    pub ts: String,
    pub level: String, // "DEBUG" | "INFO" | "WARN" | "ERROR"
    pub scope: String,
    pub message: String,
}

#[derive(Default)]
struct DebugState {
    seq: u64,
    entries: VecDeque<DebugEntry>,
}

static DEBUG_STATE: OnceLock<Mutex<DebugState>> = OnceLock::new();
static DEBUG_OVERRIDE: OnceLock<AtomicBool> = OnceLock::new();
static DEBUG_OVERRIDE_SET: AtomicBool = AtomicBool::new(false);

fn state_lock() -> &'static Mutex<DebugState> {
    DEBUG_STATE.get_or_init(|| Mutex::new(DebugState::default()))
}

pub fn debug_log_path() -> PathBuf {
    easy_mcp_home().join("debug.log")
}

pub fn serve_log_path(port: u16) -> PathBuf {
    easy_mcp_home().join("logs").join(format!("serve-{port}.log"))
}

pub fn set_debug_runtime_enabled(enabled: bool) {
    let flag = DEBUG_OVERRIDE.get_or_init(|| AtomicBool::new(enabled));
    flag.store(enabled, Ordering::SeqCst);
    DEBUG_OVERRIDE_SET.store(true, Ordering::SeqCst);
}

pub fn is_debug_enabled() -> bool {
    if DEBUG_OVERRIDE_SET.load(Ordering::SeqCst) {
        if let Some(flag) = DEBUG_OVERRIDE.get() {
            return flag.load(Ordering::SeqCst);
        }
    }
    if let Ok(v) = std::env::var("REBOUND_MCP_DEBUG").or_else(|_| std::env::var("EASY_MCP_DEBUG")) {
        let low = v.trim().to_ascii_lowercase();
        if matches!(low.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
        if matches!(low.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
    }
    load_config()
        .get("debug")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Redacts MCP tokens, Bearer headers, and admin secrets before writing any log line.
pub fn sanitize_debug_text(raw: &str) -> String {
    static RE_PATH_TOK: OnceLock<Regex> = OnceLock::new();
    static RE_QS_TOK: OnceLock<Regex> = OnceLock::new();
    static RE_BEARER: OnceLock<Regex> = OnceLock::new();
    static RE_FLAG_TOK: OnceLock<Regex> = OnceLock::new();
    static RE_KV_TOK: OnceLock<Regex> = OnceLock::new();

    let r_path = RE_PATH_TOK.get_or_init(|| {
        Regex::new(r"(?i)(/(?:mcp|sse)/)([A-Za-z0-9._~-]{12,})").unwrap()
    });
    let r_qs = RE_QS_TOK.get_or_init(|| {
        Regex::new(r"(?i)([?&](?:token|t|admin|secret)=)([^&\s]+)").unwrap()
    });
    let r_bearer = RE_BEARER.get_or_init(|| {
        Regex::new(r"(?i)(Bearer\s+)([A-Za-z0-9._~+/=-]{8,})").unwrap()
    });
    let r_flag = RE_FLAG_TOK.get_or_init(|| {
        Regex::new(r"(?i)(--token\s+)(\S+)").unwrap()
    });
    let r_kv = RE_KV_TOK.get_or_init(|| {
        Regex::new(r#"(?i)((?:x-token|x-easy-mcp-admin|readOnlyToken|adminSecret)["':=\s]+)([A-Za-z0-9._~-]{8,})"#).unwrap()
    });

    let s = r_path.replace_all(raw, "${1}[REDACTED]");
    let s = r_qs.replace_all(&s, "${1}[REDACTED]");
    let s = r_bearer.replace_all(&s, "${1}[REDACTED]");
    let s = r_flag.replace_all(&s, "${1}[REDACTED]");
    let s = r_kv.replace_all(&s, "${1}[REDACTED]");
    s.chars().take(2000).collect()
}

pub fn log_event(level: &str, scope: &str, message: &str) {
    let lvl = match level.to_ascii_uppercase().as_str() {
        "ERROR" | "ERR" => "ERROR",
        "WARN" | "WARNING" => "WARN",
        "DEBUG" | "TRACE" => "DEBUG",
        _ => "INFO",
    };
    let always_keep = matches!(lvl, "WARN" | "ERROR");
    if !always_keep && !is_debug_enabled() {
        return;
    }

    let clean_msg = sanitize_debug_text(message).replace(['\r', '\n'], " ");
    let clean_scope = scope.trim().chars().take(48).collect::<String>();
    let ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    let entry = {
        let mut guard = state_lock().lock().unwrap();
        guard.seq += 1;
        let e = DebugEntry {
            seq: guard.seq,
            ts: ts.clone(),
            level: lvl.to_string(),
            scope: clean_scope.clone(),
            message: clean_msg.clone(),
        };
        guard.entries.push_back(e.clone());
        while guard.entries.len() > MAX_MEM_ENTRIES {
            guard.entries.pop_front();
        }
        e
    };

    let path = debug_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_file_name("debug.log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&path, &rotated);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(
            f,
            "[{}] [{}] [pid:{}] [{}] {}",
            entry.ts,
            entry.level,
            std::process::id(),
            entry.scope,
            entry.message
        );
    }
}

pub fn info(scope: &str, message: impl AsRef<str>) {
    log_event("INFO", scope, message.as_ref());
}

pub fn warn(scope: &str, message: impl AsRef<str>) {
    log_event("WARN", scope, message.as_ref());
}

pub fn error(scope: &str, message: impl AsRef<str>) {
    log_event("ERROR", scope, message.as_ref());
}

pub fn read_recent_entries(limit: usize, min_level: &str) -> Vec<DebugEntry> {
    let want_rank = match min_level.to_ascii_uppercase().as_str() {
        "ERROR" => 3,
        "WARN" => 2,
        "INFO" => 1,
        _ => 0,
    };
    let rank_of = |lvl: &str| match lvl {
        "ERROR" => 3,
        "WARN" => 2,
        "INFO" => 1,
        _ => 0,
    };
    let guard = state_lock().lock().unwrap();
    let max_n = limit.clamp(1, MAX_MEM_ENTRIES);
    guard
        .entries
        .iter()
        .rev()
        .filter(|e| rank_of(&e.level) >= want_rank)
        .take(max_n)
        .cloned()
        .collect()
}

pub fn read_log_tail(max_lines: usize) -> Vec<String> {
    let path = debug_log_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let lines: Vec<String> = raw.lines().map(sanitize_debug_text).collect();
    let n = max_lines.clamp(1, 500);
    if lines.len() <= n {
        lines
    } else {
        lines[lines.len() - n..].to_vec()
    }
}

pub fn read_serve_log_tail(port: u16, max_lines: usize) -> String {
    let path = serve_log_path(port);
    let Ok(raw) = fs::read_to_string(&path) else {
        return String::new();
    };
    let lines: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(sanitize_debug_text)
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let start = lines.len().saturating_sub(max_lines.max(1));
    lines[start..].join(" | ")
}

pub fn clear_logs() -> bool {
    {
        let mut guard = state_lock().lock().unwrap();
        guard.entries.clear();
    }
    let path = debug_log_path();
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(path.with_file_name("debug.log.1"));
    true
}

pub fn debug_status_json(limit: usize, level: &str) -> Value {
    let path = debug_log_path();
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let mem = read_recent_entries(limit, level);
    let tail = read_log_tail(limit.min(200));
    json!({
        "enabled": is_debug_enabled(),
        "version": APP_VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "logPath": path.to_string_lossy(),
        "logSize": size,
        "dataDir": easy_mcp_home().to_string_lossy(),
        "entries": mem,
        "tail": tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_redacts_tokens_and_secrets() {
        let raw = "POST /mcp/abcdef1234567890abcdef --token deadbeef12345678 Authorization: Bearer secret_tok_99999?token=xyz123&x=1";
        let clean = sanitize_debug_text(raw);
        assert!(!clean.contains("abcdef1234567890abcdef"));
        assert!(!clean.contains("deadbeef12345678"));
        assert!(!clean.contains("secret_tok_99999"));
        assert!(!clean.contains("xyz123"));
        assert!(clean.contains("/mcp/[REDACTED]"));
        assert!(clean.contains("--token [REDACTED]"));
        assert!(clean.contains("Bearer [REDACTED]"));
    }

    #[test]
    fn warn_and_error_record_even_when_debug_off() {
        set_debug_runtime_enabled(false);
        warn("test_scope", "disk warning test /mcp/0123456789abcdef0123");
        let recent = read_recent_entries(10, "WARN");
        assert!(recent.iter().any(|e| e.scope == "test_scope" && e.message.contains("/mcp/[REDACTED]")));
    }
}
