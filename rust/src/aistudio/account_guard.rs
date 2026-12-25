use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{easy_mcp_home, write_atomic};

const WINDOW_10M_MS: u64 = 10 * 60 * 1000;
const WINDOW_30M_MS: u64 = 30 * 60 * 1000;
const WINDOW_60M_MS: u64 = 60 * 60 * 1000;
const DEFAULT_SUSPENSION_LOCK_MS: u64 = 24 * 60 * 60 * 1000;
const DEFAULT_CAPTCHA_LOCK_MS: u64 = 15 * 60 * 1000;
const DEFAULT_UNUSUAL_LOCK_MS: u64 = 30 * 60 * 1000;
const HEALTHY_TURNS_FOR_DECAY: u32 = 8;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceShieldPolicy {
    pub max_concurrent_tabs: usize,
    pub cap_10m: usize,
    pub cap_60m: usize,
    pub min_gap_sec: u64,
    pub jitter_min_sec: u64,
    pub jitter_max_sec: u64,
    pub poll_min_sec: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountGuardRecord {
    #[serde(default)]
    pub action_timestamps_ms: Vec<u64>,
    #[serde(default)]
    pub throttle_timestamps_ms: Vec<u64>,
    #[serde(default)]
    pub healthy_turns_since_throttle: u32,
    #[serde(default)]
    pub locked_until_ms: u64,
    #[serde(default)]
    pub lock_kind: String,
    #[serde(default)]
    pub lock_reason: String,
    #[serde(default)]
    pub last_risk_snippet: String,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountGuardStore {
    #[serde(default)]
    pub accounts: BTreeMap<String, AccountGuardRecord>,
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn normalize_surface_id(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low.contains("deepseek") {
        "deepseek".to_string()
    } else if low.contains("qwen") {
        "qwen".to_string()
    } else if low.contains("claude") {
        "claude".to_string()
    } else if low.contains("aistudio") || low.contains("ai_studio") || low.contains("ai-studio") {
        "ai_studio".to_string()
    } else if low.contains("gemini") {
        "gemini".to_string()
    } else if low.contains("chatgpt") || low.contains("openai") {
        "chatgpt".to_string()
    } else if low.is_empty() {
        "web".to_string()
    } else {
        low.chars()
            .take(32)
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect()
    }
}

pub fn normalize_shield_profile(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cautious" | "strict" | "prudent" => "cautious",
        "free" | "open" | "libre" | "off" => "free",
        _ => "balanced",
    }
}

pub fn normalize_account_key(surface: &str, profile_key: &str) -> String {
    let surf = normalize_surface_id(surface);
    let cleaned: String = profile_key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prof = if cleaned.is_empty() { "default" } else { cleaned.as_str() };
    format!("{surf}:{prof}")
}

pub fn policy_for_surface(surface: &str, shield_profile: &str) -> SurfaceShieldPolicy {
    let surf = normalize_surface_id(surface);
    let base = match surf.as_str() {
        "deepseek" => SurfaceShieldPolicy {
            max_concurrent_tabs: 1,
            cap_10m: 12,
            cap_60m: 45,
            min_gap_sec: 9,
            jitter_min_sec: 3,
            jitter_max_sec: 8,
            poll_min_sec: 20,
        },
        "qwen" => SurfaceShieldPolicy {
            max_concurrent_tabs: 2,
            cap_10m: 15,
            cap_60m: 55,
            min_gap_sec: 7,
            jitter_min_sec: 2,
            jitter_max_sec: 6,
            poll_min_sec: 15,
        },
        "claude" | "chatgpt" => SurfaceShieldPolicy {
            max_concurrent_tabs: 2,
            cap_10m: 20,
            cap_60m: 70,
            min_gap_sec: 4,
            jitter_min_sec: 1,
            jitter_max_sec: 4,
            poll_min_sec: 12,
        },
        "gemini" | "ai_studio" => SurfaceShieldPolicy {
            max_concurrent_tabs: 3,
            cap_10m: 25,
            cap_60m: 90,
            min_gap_sec: 3,
            jitter_min_sec: 1,
            jitter_max_sec: 3,
            poll_min_sec: 10,
        },
        _ => SurfaceShieldPolicy {
            max_concurrent_tabs: 2,
            cap_10m: 20,
            cap_60m: 70,
            min_gap_sec: 4,
            jitter_min_sec: 1,
            jitter_max_sec: 4,
            poll_min_sec: 12,
        },
    };

    match normalize_shield_profile(shield_profile) {
        "cautious" => SurfaceShieldPolicy {
            max_concurrent_tabs: 1,
            cap_10m: ((base.cap_10m * 7) / 10).max(4),
            cap_60m: ((base.cap_60m * 7) / 10).max(15),
            min_gap_sec: ((base.min_gap_sec * 14) / 10).max(base.min_gap_sec + 2),
            jitter_min_sec: base.jitter_min_sec + 1,
            jitter_max_sec: base.jitter_max_sec + 4,
            poll_min_sec: base.poll_min_sec + 5,
        },
        "free" => SurfaceShieldPolicy {
            max_concurrent_tabs: base.max_concurrent_tabs.max(3),
            cap_10m: 0,
            cap_60m: 0,
            min_gap_sec: 0,
            jitter_min_sec: 0,
            jitter_max_sec: 0,
            poll_min_sec: 0,
        },
        _ => base,
    }
}

fn prune_window(list: &mut Vec<u64>, window_ms: u64, now_ms: u64) {
    let cutoff = now_ms.saturating_sub(window_ms);
    let max_future = now_ms.saturating_add(60_000);
    list.retain(|&ts| ts > cutoff && ts <= max_future);
    list.sort_unstable();
}

impl AccountGuardStore {
    fn entry_mut(&mut self, key: &str, now_ms: u64) -> &mut AccountGuardRecord {
        let rec = self.accounts.entry(key.to_string()).or_default();
        prune_window(&mut rec.action_timestamps_ms, WINDOW_60M_MS, now_ms);
        prune_window(&mut rec.throttle_timestamps_ms, WINDOW_30M_MS, now_ms);
        if rec.locked_until_ms > 0 && now_ms >= rec.locked_until_ms {
            rec.locked_until_ms = 0;
            rec.lock_kind.clear();
            rec.lock_reason.clear();
        }
        rec
    }

    pub fn snapshot(
        &mut self,
        surface: &str,
        profile_key: &str,
        shield_profile: &str,
        active_tabs: usize,
        now_ms: u64,
    ) -> Value {
        let key = normalize_account_key(surface, profile_key);
        let surf = normalize_surface_id(surface);
        let preset = normalize_shield_profile(shield_profile);
        let policy = policy_for_surface(&surf, preset);
        let rec = self.entry_mut(&key, now_ms).clone();

        let cutoff_10m = now_ms.saturating_sub(WINDOW_10M_MS);
        let count_10m = rec
            .action_timestamps_ms
            .iter()
            .filter(|&&ts| ts > cutoff_10m)
            .count();
        let count_60m = rec.action_timestamps_ms.len();
        let throttle_30m = rec.throttle_timestamps_ms.len();
        let last_action_ms = rec.action_timestamps_ms.last().copied().unwrap_or(0);

        let locked = rec.locked_until_ms > now_ms;
        let lock_remaining_sec = if locked {
            (rec.locked_until_ms.saturating_sub(now_ms) + 999) / 1000
        } else {
            0
        };

        let mut wait_seconds: u64 = 0;
        let mut reason = String::new();
        let mut allowed = true;

        if locked {
            allowed = false;
            wait_seconds = lock_remaining_sec;
            reason = if !rec.lock_reason.is_empty() {
                rec.lock_reason.clone()
            } else {
                format!("account_locked ({})", rec.lock_kind)
            };
        } else if policy.cap_10m > 0 && count_10m >= policy.cap_10m {
            allowed = false;
            if let Some(&oldest_10m) = rec.action_timestamps_ms.iter().find(|&&ts| ts > cutoff_10m) {
                wait_seconds = ((oldest_10m.saturating_add(WINDOW_10M_MS)).saturating_sub(now_ms) + 999) / 1000;
            }
            wait_seconds = wait_seconds.max(5);
            reason = format!("shield_cap_10m ({count_10m}/{})", policy.cap_10m);
        } else if policy.cap_60m > 0 && count_60m >= policy.cap_60m {
            allowed = false;
            if let Some(&oldest_60m) = rec.action_timestamps_ms.first() {
                wait_seconds = ((oldest_60m.saturating_add(WINDOW_60M_MS)).saturating_sub(now_ms) + 999) / 1000;
            }
            wait_seconds = wait_seconds.max(5);
            reason = format!("shield_cap_60m ({count_60m}/{})", policy.cap_60m);
        } else if policy.min_gap_sec > 0 && last_action_ms > 0 {
            let elapsed_ms = now_ms.saturating_sub(last_action_ms);
            let target_ms = policy.min_gap_sec.saturating_mul(1000);
            if elapsed_ms < target_ms {
                wait_seconds = ((target_ms - elapsed_ms) + 999) / 1000;
                reason = format!("shared_min_gap ({wait_seconds}s)");
            }
        }

        let concurrency_exceeded =
            policy.max_concurrent_tabs > 0 && active_tabs >= policy.max_concurrent_tabs;

        let temperature = if locked {
            "locked"
        } else if throttle_30m >= 2
            || (policy.cap_10m > 0 && count_10m >= policy.cap_10m)
            || (policy.cap_60m > 0 && count_60m >= policy.cap_60m)
        {
            "red"
        } else if throttle_30m == 1
            || (policy.cap_10m > 0 && count_10m * 4 >= policy.cap_10m * 3)
            || (policy.cap_60m > 0 && count_60m * 5 >= policy.cap_60m * 4)
        {
            "orange"
        } else if (policy.cap_10m > 0 && count_10m * 2 >= policy.cap_10m)
            || (policy.cap_60m > 0 && count_60m * 2 >= policy.cap_60m)
        {
            "yellow"
        } else {
            "green"
        };

        let escalate_safe_mode = throttle_30m >= 2 && preset != "free";

        json!({
            "ok": true,
            "accountKey": key,
            "surface": surf,
            "shieldProfile": preset,
            "allowed": allowed,
            "waitSeconds": wait_seconds,
            "reason": reason,
            "temperature": temperature,
            "locked": locked,
            "lockKind": rec.lock_kind,
            "lockReason": rec.lock_reason,
            "lockedUntilMs": rec.locked_until_ms,
            "lockRemainingSec": lock_remaining_sec,
            "lastRiskSnippet": rec.last_risk_snippet,
            "count10m": count_10m,
            "cap10m": policy.cap_10m,
            "count60m": count_60m,
            "cap60m": policy.cap_60m,
            "throttle30m": throttle_30m,
            "healthyTurnsSinceThrottle": rec.healthy_turns_since_throttle,
            "lastActionMs": last_action_ms,
            "activeTabs": active_tabs,
            "maxConcurrentTabs": policy.max_concurrent_tabs,
            "concurrencyExceeded": concurrency_exceeded,
            "escalateSafeMode": escalate_safe_mode,
            "policy": policy,
        })
    }

    pub fn record_action(
        &mut self,
        surface: &str,
        profile_key: &str,
        shield_profile: &str,
        now_ms: u64,
    ) -> Value {
        let key = normalize_account_key(surface, profile_key);
        {
            let rec = self.entry_mut(&key, now_ms);
            rec.action_timestamps_ms.push(now_ms);
            if !rec.throttle_timestamps_ms.is_empty() {
                rec.healthy_turns_since_throttle = rec.healthy_turns_since_throttle.saturating_add(1);
                if rec.healthy_turns_since_throttle >= HEALTHY_TURNS_FOR_DECAY {
                    rec.throttle_timestamps_ms.remove(0);
                    rec.healthy_turns_since_throttle = 0;
                }
            }
            rec.updated_at_ms = now_ms;
        }
        self.snapshot(surface, profile_key, shield_profile, 0, now_ms)
    }

    pub fn report_risk(
        &mut self,
        surface: &str,
        profile_key: &str,
        shield_profile: &str,
        kind: &str,
        reason: &str,
        locked_until_ms: u64,
        snippet: &str,
        now_ms: u64,
    ) -> Value {
        let key = normalize_account_key(surface, profile_key);
        let norm_kind = kind.trim().to_ascii_lowercase();
        {
            let rec = self.entry_mut(&key, now_ms);
            rec.healthy_turns_since_throttle = 0;
            if !snippet.trim().is_empty() {
                rec.last_risk_snippet = snippet.trim().chars().take(220).collect();
            }
            match norm_kind.as_str() {
                "account_suspended" | "policy_violation" | "account_restricted" => {
                    let target_until = if locked_until_ms > now_ms {
                        locked_until_ms
                    } else {
                        now_ms.saturating_add(DEFAULT_SUSPENSION_LOCK_MS)
                    };
                    rec.locked_until_ms = rec.locked_until_ms.max(target_until);
                    rec.lock_kind = "account_suspended".to_string();
                    rec.lock_reason = if reason.trim().is_empty() {
                        "Account suspended / policy notice detected".to_string()
                    } else {
                        reason.trim().chars().take(180).collect()
                    };
                }
                "captcha_challenge" | "human_verification" => {
                    let target_until = if locked_until_ms > now_ms {
                        locked_until_ms
                    } else {
                        now_ms.saturating_add(DEFAULT_CAPTCHA_LOCK_MS)
                    };
                    rec.locked_until_ms = rec.locked_until_ms.max(target_until);
                    rec.lock_kind = "captcha_challenge".to_string();
                    rec.lock_reason = if reason.trim().is_empty() {
                        "Human verification / CAPTCHA challenge detected".to_string()
                    } else {
                        reason.trim().chars().take(180).collect()
                    };
                }
                "unusual_activity" => {
                    let target_until = if locked_until_ms > now_ms {
                        locked_until_ms
                    } else {
                        now_ms.saturating_add(DEFAULT_UNUSUAL_LOCK_MS)
                    };
                    rec.locked_until_ms = rec.locked_until_ms.max(target_until);
                    rec.lock_kind = "unusual_activity".to_string();
                    rec.lock_reason = if reason.trim().is_empty() {
                        "Unusual activity warning detected".to_string()
                    } else {
                        reason.trim().chars().take(180).collect()
                    };
                }
                _ => {
                    // frequency_throttle or other warning
                    rec.throttle_timestamps_ms.push(now_ms);
                    prune_window(&mut rec.throttle_timestamps_ms, WINDOW_30M_MS, now_ms);
                }
            }
            rec.updated_at_ms = now_ms;
        }
        self.snapshot(surface, profile_key, shield_profile, 0, now_ms)
    }

    pub fn unlock(
        &mut self,
        surface: &str,
        profile_key: &str,
        shield_profile: &str,
        now_ms: u64,
    ) -> Value {
        let key = normalize_account_key(surface, profile_key);
        if let Some(rec) = self.accounts.get_mut(&key) {
            rec.locked_until_ms = 0;
            rec.lock_kind.clear();
            rec.lock_reason.clear();
            rec.throttle_timestamps_ms.clear();
            rec.healthy_turns_since_throttle = 0;
            rec.updated_at_ms = now_ms;
        }
        self.snapshot(surface, profile_key, shield_profile, 0, now_ms)
    }
}

fn guard_store_path() -> PathBuf {
    easy_mcp_home().join("account-guard.json")
}

fn load_store_from_disk() -> AccountGuardStore {
    let path = guard_store_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AccountGuardStore::default();
    };
    serde_json::from_str::<AccountGuardStore>(&raw).unwrap_or_default()
}

fn save_store_to_disk(store: &AccountGuardStore) {
    if let Ok(bytes) = serde_json::to_vec_pretty(store) {
        let _ = write_atomic(&guard_store_path(), &bytes, false);
    }
}

fn global_guard() -> &'static Mutex<AccountGuardStore> {
    static STORE: OnceLock<Mutex<AccountGuardStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(load_store_from_disk()))
}

pub fn check_account_guard_for_spawn_or_send(
    surface: &str,
    profile_key: &str,
    active_tabs_on_surface: usize,
    is_spawn: bool,
) -> Result<()> {
    let now = now_epoch_ms();
    let snap = {
        let mut guard = global_guard().lock().unwrap_or_else(|e| e.into_inner());
        guard.snapshot(surface, profile_key, "balanced", active_tabs_on_surface, now)
    };
    let surf = normalize_surface_id(surface);
    if snap["locked"].as_bool().unwrap_or(false) {
        let kind = snap["lockKind"].as_str().unwrap_or("locked");
        let reason = snap["lockReason"].as_str().unwrap_or("account risk lock active");
        let rem_sec = snap["lockRemainingSec"].as_u64().unwrap_or(0);
        let rem_min = (rem_sec + 59) / 60;
        bail!(
            "Account Shield blocked {} on '{}': {} [{}] (~{} min remaining). Unlock manually in the browser vignette only once the account is safe.",
            if is_spawn { "spawn" } else { "send" },
            surf,
            reason,
            kind,
            rem_min
        );
    }
    let temp = snap["temperature"].as_str().unwrap_or("green");
    if temp == "red" {
        let reason = snap["reason"].as_str().unwrap_or("rate/throttle budget saturated");
        let wait_sec = snap["waitSeconds"].as_u64().unwrap_or(0);
        bail!(
            "Account Shield blocked {} on '{}': account temperature is RED ({}, wait ~{}s) to prevent account suspension.",
            if is_spawn { "spawn" } else { "send" },
            surf,
            reason,
            wait_sec
        );
    }
    if is_spawn && snap["concurrencyExceeded"].as_bool().unwrap_or(false) {
        let max_c = snap["maxConcurrentTabs"].as_u64().unwrap_or(1);
        bail!(
            "Account Shield refused parallel spawn on '{}': {} active tab(s) already open (max {} concurrent tab(s) on this surface to avoid anti-bot detection). Close or reuse the existing tab.",
            surf,
            active_tabs_on_surface,
            max_c
        );
    }
    Ok(())
}

pub fn record_global_account_action(surface: &str, profile_key: &str) {
    let now = now_epoch_ms();
    let mut guard = global_guard().lock().unwrap_or_else(|e| e.into_inner());
    let _ = guard.record_action(surface, profile_key, "balanced", now);
    save_store_to_disk(&guard);
}

pub fn report_global_account_risk(
    surface: &str,
    profile_key: &str,
    kind: &str,
    reason: &str,
    locked_until_ms: u64,
    snippet: &str,
) -> Value {
    let now = now_epoch_ms();
    let mut guard = global_guard().lock().unwrap_or_else(|e| e.into_inner());
    let res = guard.report_risk(
        surface,
        profile_key,
        "balanced",
        kind,
        reason,
        locked_until_ms,
        snippet,
        now,
    );
    save_store_to_disk(&guard);
    res
}

pub fn handle_account_guard_rpc(kind: &str, msg: &Value) -> Value {
    let surface = msg
        .get("surface")
        .or_else(|| msg.get("adapter"))
        .and_then(|v| v.as_str())
        .unwrap_or("web");
    let profile_key = msg
        .get("profileKey")
        .or_else(|| msg.get("browser"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let shield_profile = msg
        .get("shieldProfile")
        .and_then(|v| v.as_str())
        .unwrap_or("balanced");
    let active_tabs = msg
        .get("activeTabs")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let now = now_epoch_ms();

    let mut guard = global_guard().lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        "ACCOUNT_GUARD_CHECK" | "ACCOUNT_GUARD_STATUS" => {
            guard.snapshot(surface, profile_key, shield_profile, active_tabs, now)
        }
        "ACCOUNT_GUARD_RECORD" => {
            let res = guard.record_action(surface, profile_key, shield_profile, now);
            save_store_to_disk(&guard);
            res
        }
        "ACCOUNT_GUARD_REPORT_RISK" => {
            let risk_kind = msg
                .get("kind")
                .or_else(|| msg.get("riskKind"))
                .and_then(|v| v.as_str())
                .unwrap_or("frequency_throttle");
            let reason = msg.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            let locked_until_ms = msg
                .get("lockedUntilMs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let snippet = msg.get("snippet").and_then(|v| v.as_str()).unwrap_or("");
            let res = guard.report_risk(
                surface,
                profile_key,
                shield_profile,
                risk_kind,
                reason,
                locked_until_ms,
                snippet,
                now,
            );
            save_store_to_disk(&guard);
            res
        }
        "ACCOUNT_GUARD_UNLOCK" => {
            let res = guard.unlock(surface, profile_key, shield_profile, now);
            save_store_to_disk(&guard);
            res
        }
        _ => json!({ "ok": false, "error": format!("Unknown account guard rpc: {kind}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_policy_and_sliding_caps_work_as_designed() {
        let mut store = AccountGuardStore::default();
        let t0: u64 = 1_700_000_000_000;

        let p_ds = policy_for_surface("deepseek", "balanced");
        assert_eq!(p_ds.max_concurrent_tabs, 1);
        assert_eq!(p_ds.cap_10m, 12);
        assert_eq!(p_ds.cap_60m, 45);
        assert_eq!(p_ds.min_gap_sec, 9);

        let p_cautious = policy_for_surface("deepseek", "cautious");
        assert!(p_cautious.cap_10m < p_ds.cap_10m);
        assert!(p_cautious.min_gap_sec > p_ds.min_gap_sec);

        // Record 12 actions spaced 12s apart -> hits 10m cap (12/12) and turns RED.
        for i in 0..12u64 {
            let _ = store.record_action("deepseek", "chrome:p1", "balanced", t0 + i * 12_000);
        }
        let s12 = store.snapshot("deepseek", "chrome:p1", "balanced", 1, t0 + 12 * 12_000);
        assert_eq!(s12["allowed"], false);
        assert_eq!(s12["temperature"], "red");
        assert_eq!(s12["concurrencyExceeded"], true);
        assert!(s12["waitSeconds"].as_u64().unwrap_or(0) > 0);

        // Free profile bypasses soft budget caps, but NEVER bypasses critical account suspension locks.
        let s_free = store.snapshot("deepseek", "chrome:p1", "free", 1, t0 + 12 * 12_000);
        assert_eq!(s_free["allowed"], true);

        let lock_until = t0 + 86_400_000;
        let s_lock = store.report_risk(
            "deepseek",
            "chrome:p1",
            "free",
            "account_suspended",
            "Policy suspension until tomorrow",
            lock_until,
            "account suspended",
            t0 + 200_000,
        );
        assert_eq!(s_lock["locked"], true);
        assert_eq!(s_lock["allowed"], false);
        assert_eq!(s_lock["temperature"], "locked");

        // Manual unlock clears lock and throttle history.
        let s_unlock = store.unlock("deepseek", "chrome:p1", "balanced", t0 + 210_000);
        assert_eq!(s_unlock["locked"], false);
    }

    #[test]
    fn throttle_escalation_triggers_safe_mode_and_decays_slowly() {
        let mut store = AccountGuardStore::default();
        let t0: u64 = 1_700_000_000_000;

        let s1 = store.report_risk(
            "deepseek",
            "default",
            "balanced",
            "frequency_throttle",
            "too fast",
            0,
            "Messages trop frequentes",
            t0,
        );
        assert_eq!(s1["temperature"], "orange");
        assert_eq!(s1["escalateSafeMode"], false);

        let s2 = store.report_risk(
            "deepseek",
            "default",
            "balanced",
            "frequency_throttle",
            "too fast again",
            0,
            "Messages trop frequentes",
            t0 + 60_000,
        );
        assert_eq!(s2["temperature"], "red");
        assert_eq!(s2["escalateSafeMode"], true);

        // 7 healthy turns do not clear throttle yet; 8th clears oldest throttle.
        for i in 1..=7u64 {
            let st = store.record_action("deepseek", "default", "balanced", t0 + 60_000 + i * 20_000);
            assert_eq!(st["throttle30m"], 2);
        }
        let st8 = store.record_action("deepseek", "default", "balanced", t0 + 60_000 + 8 * 20_000);
        assert_eq!(st8["throttle30m"], 1);
    }
}
