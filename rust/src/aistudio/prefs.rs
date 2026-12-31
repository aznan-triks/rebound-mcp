use super::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledBrowser {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStudioPrefs {
    pub browser: String,
    pub persistent: bool,
    #[serde(default)]
    pub auto_approve_cdp_prompt: bool,
    #[serde(default)]
    pub hide_remote_debugging_banner: bool,
    #[serde(default)]
    pub auto_link_browsers: Vec<String>,
    #[serde(default = "default_bridge_mode")]
    pub mode: String,
    #[serde(default)]
    pub auto_inject: bool,
    /// Consecutive auto-execution turn cap; 0 = unlimited.
    #[serde(default = "default_max_consecutive_turns")]
    pub max_consecutive_turns: u32,
    #[serde(default = "default_turn_delay_ms")]
    pub turn_delay_ms: u64,
    #[serde(default = "default_result_budget_chars")]
    pub result_budget_chars: usize,
    #[serde(default = "default_context_warn_pct")]
    pub context_warn_pct: u8,
    #[serde(default = "default_context_critical_pct")]
    pub context_critical_pct: u8,
    #[serde(default = "default_true_bool")]
    pub auto_wrap_up_enabled: bool,
    #[serde(default = "default_auto_wrap_up_pct")]
    pub auto_wrap_up_pct: u8,
    #[serde(default = "default_true_bool")]
    pub auto_max_output: bool,
    #[serde(default = "default_true_bool")]
    pub auto_retry_errors: bool,
    #[serde(default = "default_true_bool")]
    pub virtual_cursor: bool,
    #[serde(default = "default_true_bool")]
    pub auto_submit_seed: bool,
    #[serde(default = "default_true_bool")]
    pub auto_pilot: bool,
    #[serde(default)]
    pub dynamic_thinking: bool,
    #[serde(default)]
    pub default_profile: String,
    #[serde(default)]
    pub custom_profiles: Vec<Value>,
    #[serde(default)]
    pub prompt_preset_by_profile: std::collections::BTreeMap<String, String>,
}

pub(super) fn default_bridge_mode() -> String {
    "full_auto".to_string()
}
pub(super) fn default_max_consecutive_turns() -> u32 {
    25
}
pub(super) fn default_turn_delay_ms() -> u64 {
    120
}
pub(super) fn default_result_budget_chars() -> usize {
    220_000
}
pub(super) fn default_context_warn_pct() -> u8 {
    60
}
pub(super) fn default_context_critical_pct() -> u8 {
    80
}
pub(super) fn default_auto_wrap_up_pct() -> u8 {
    90
}
pub(super) fn default_true_bool() -> bool {
    true
}

impl Default for AiStudioPrefs {
    fn default() -> Self {
        Self {
            browser: "auto".to_string(),
            persistent: false,
            auto_approve_cdp_prompt: false,
            hide_remote_debugging_banner: false,
            auto_link_browsers: Vec::new(),
            mode: default_bridge_mode(),
            auto_inject: false,
            max_consecutive_turns: default_max_consecutive_turns(),
            turn_delay_ms: default_turn_delay_ms(),
            result_budget_chars: default_result_budget_chars(),
            context_warn_pct: default_context_warn_pct(),
            context_critical_pct: default_context_critical_pct(),
            auto_wrap_up_enabled: true,
            auto_wrap_up_pct: default_auto_wrap_up_pct(),
            auto_max_output: true,
            auto_retry_errors: true,
            virtual_cursor: true,
            auto_submit_seed: true,
            auto_pilot: true,
            dynamic_thinking: false,
            default_profile: String::new(),
            custom_profiles: Vec::new(),
            prompt_preset_by_profile: std::collections::BTreeMap::new(),
        }
    }
}

pub(super) fn normalize_auto_link_list(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in items {
        let fam = normalize_browser_family(raw);
        if fam.is_empty() || fam == "auto" {
            continue;
        }
        if seen.insert(fam.clone()) {
            out.push(fam);
        }
    }
    out
}

pub fn load_aistudio_prefs() -> AiStudioPrefs {
    let cfg = crate::config::load_config();
    let Some(obj) = cfg.get("aistudio").and_then(|v| v.as_object()) else {
        return AiStudioPrefs::default();
    };
    let browser = obj
        .get("browser")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();
    let persistent = obj
        .get("persistent")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let auto_approve_cdp_prompt = obj
        .get("autoApproveCdpPrompt")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let hide_remote_debugging_banner = obj
        .get("hideRemoteDebuggingBanner")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let raw_auto_link: Vec<String> = obj
        .get("autoLinkBrowsers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let auto_link_browsers = normalize_auto_link_list(&raw_auto_link);
    let mode = obj
        .get("mode")
        .and_then(|v| v.as_str())
        .filter(|m| matches!(*m, "full_auto" | "read_auto" | "manual"))
        .unwrap_or("full_auto")
        .to_string();
    let auto_inject = obj
        .get("autoInject")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let max_consecutive_turns = obj
        .get("maxConsecutiveTurns")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(5000) as u32)
        .unwrap_or(25);
    let turn_delay_ms = obj
        .get("turnDelayMs")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(30_000))
        .unwrap_or(120);
    let result_budget_chars = obj
        .get("resultBudgetChars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(32_000, 800_000))
        .unwrap_or(220_000);
    let context_warn_pct = obj
        .get("contextWarnPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(20, 95) as u8)
        .unwrap_or(60);
    let context_critical_pct = obj
        .get("contextCriticalPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp((context_warn_pct as u64).saturating_add(5).min(99), 99) as u8)
        .unwrap_or(80u8.max(context_warn_pct.saturating_add(5).min(99)));
    let auto_wrap_up_enabled = obj
        .get("autoWrapUpEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_wrap_up_pct = obj
        .get("autoWrapUpPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(50, 99) as u8)
        .unwrap_or(90);
    let auto_max_output = obj
        .get("autoMaxOutput")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_retry_errors = obj
        .get("autoRetryErrors")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let virtual_cursor = obj
        .get("virtualCursor")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_submit_seed = obj
        .get("autoSubmitSeed")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_pilot = obj
        .get("autoPilot")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let dynamic_thinking = obj
        .get("dynamicThinking")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let default_profile = obj
        .get("defaultProfile")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let custom_profiles = obj
        .get("customProfiles")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut prompt_preset_by_profile = std::collections::BTreeMap::new();
    if let Some(map) = obj.get("promptPresetByProfile").and_then(|v| v.as_object()) {
        for (k, v) in map.iter().take(64) {
            let ck = normalize_profile_preset_key(k);
            if let Some(raw_preset) = v.as_str() {
                prompt_preset_by_profile.insert(ck, normalize_prompt_preset(raw_preset));
            }
        }
    }
    AiStudioPrefs {
        browser,
        persistent,
        auto_approve_cdp_prompt,
        hide_remote_debugging_banner,
        auto_link_browsers,
        mode,
        auto_inject,
        max_consecutive_turns,
        turn_delay_ms,
        result_budget_chars,
        context_warn_pct,
        context_critical_pct,
        auto_wrap_up_enabled,
        auto_wrap_up_pct,
        auto_max_output,
        auto_retry_errors,
        virtual_cursor,
        auto_submit_seed,
        auto_pilot,
        dynamic_thinking,
        default_profile,
        custom_profiles,
        prompt_preset_by_profile,
    }
}

impl AiStudioPrefs {
    /// Single source of truth for applying and clamping bridge setting patches
    /// (shared by both persisted `save_aistudio_bridge_patch` and runtime `BridgeSettings`).
    pub(super) fn apply_bridge_patch(
        &mut self,
        patch_obj: &serde_json::Map<String, Value>,
    ) -> serde_json::Map<String, Value> {
        let mut cfg_patch = serde_json::Map::new();
        if let Some(m) = patch_obj.get("mode").and_then(|v| v.as_str()) {
            if matches!(m, "full_auto" | "read_auto" | "manual") {
                self.mode = m.to_string();
                cfg_patch.insert("aistudio.mode".to_string(), json!(self.mode));
            }
        }
        if let Some(ai) = patch_obj.get("autoInject").and_then(|v| v.as_bool()) {
            self.auto_inject = ai;
            cfg_patch.insert("aistudio.autoInject".to_string(), json!(self.auto_inject));
        }
        if let Some(mt) = patch_obj.get("maxConsecutiveTurns").and_then(|v| v.as_u64()) {
            // 0 = unlimited; non-zero clamped up to 5000 (no artificial 25 or 100 hardcap)
            self.max_consecutive_turns = mt.min(5000) as u32;
            cfg_patch.insert(
                "aistudio.maxConsecutiveTurns".to_string(),
                json!(self.max_consecutive_turns),
            );
        }
        if let Some(td) = patch_obj.get("turnDelayMs").and_then(|v| v.as_u64()) {
            self.turn_delay_ms = td.min(30_000);
            cfg_patch.insert("aistudio.turnDelayMs".to_string(), json!(self.turn_delay_ms));
        }
        if let Some(rb) = patch_obj.get("resultBudgetChars").and_then(|v| v.as_u64()) {
            self.result_budget_chars = (rb as usize).clamp(32_000, 800_000);
            cfg_patch.insert(
                "aistudio.resultBudgetChars".to_string(),
                json!(self.result_budget_chars),
            );
        }
        if let Some(cw) = patch_obj.get("contextWarnPct").and_then(|v| v.as_u64()) {
            self.context_warn_pct = cw.clamp(20, 95) as u8;
            if self.context_critical_pct <= self.context_warn_pct {
                self.context_critical_pct = (self.context_warn_pct + 5).min(99);
                cfg_patch.insert(
                    "aistudio.contextCriticalPct".to_string(),
                    json!(self.context_critical_pct),
                );
            }
            cfg_patch.insert(
                "aistudio.contextWarnPct".to_string(),
                json!(self.context_warn_pct),
            );
        }
        if let Some(cc) = patch_obj.get("contextCriticalPct").and_then(|v| v.as_u64()) {
            self.context_critical_pct =
                cc.clamp((self.context_warn_pct as u64).saturating_add(5).min(99), 99) as u8;
            cfg_patch.insert(
                "aistudio.contextCriticalPct".to_string(),
                json!(self.context_critical_pct),
            );
        }
        if let Some(aw) = patch_obj.get("autoWrapUpEnabled").and_then(|v| v.as_bool()) {
            self.auto_wrap_up_enabled = aw;
            cfg_patch.insert(
                "aistudio.autoWrapUpEnabled".to_string(),
                json!(self.auto_wrap_up_enabled),
            );
        }
        if let Some(awp) = patch_obj.get("autoWrapUpPct").and_then(|v| v.as_u64()) {
            self.auto_wrap_up_pct = awp.clamp(50, 99) as u8;
            cfg_patch.insert(
                "aistudio.autoWrapUpPct".to_string(),
                json!(self.auto_wrap_up_pct),
            );
        }
        if let Some(amo) = patch_obj.get("autoMaxOutput").and_then(|v| v.as_bool()) {
            self.auto_max_output = amo;
            cfg_patch.insert(
                "aistudio.autoMaxOutput".to_string(),
                json!(self.auto_max_output),
            );
        }
        if let Some(are) = patch_obj.get("autoRetryErrors").and_then(|v| v.as_bool()) {
            self.auto_retry_errors = are;
            cfg_patch.insert(
                "aistudio.autoRetryErrors".to_string(),
                json!(self.auto_retry_errors),
            );
        }
        if let Some(vc) = patch_obj.get("virtualCursor").and_then(|v| v.as_bool()) {
            self.virtual_cursor = vc;
            cfg_patch.insert(
                "aistudio.virtualCursor".to_string(),
                json!(self.virtual_cursor),
            );
        }
        if let Some(asb) = patch_obj.get("autoSubmitSeed").and_then(|v| v.as_bool()) {
            self.auto_submit_seed = asb;
            cfg_patch.insert(
                "aistudio.autoSubmitSeed".to_string(),
                json!(self.auto_submit_seed),
            );
        }
        if let Some(ap) = patch_obj.get("autoPilot").and_then(|v| v.as_bool()) {
            self.auto_pilot = ap;
            cfg_patch.insert("aistudio.autoPilot".to_string(), json!(self.auto_pilot));
        }
        if let Some(dt) = patch_obj.get("dynamicThinking").and_then(|v| v.as_bool()) {
            self.dynamic_thinking = dt;
            cfg_patch.insert(
                "aistudio.dynamicThinking".to_string(),
                json!(self.dynamic_thinking),
            );
        }
        if let Some(dp) = patch_obj.get("defaultProfile").and_then(|v| v.as_str()) {
            self.default_profile = dp.trim().chars().take(48).collect();
            cfg_patch.insert(
                "aistudio.defaultProfile".to_string(),
                json!(self.default_profile),
            );
        }
        if let Some(cp) = patch_obj.get("customProfiles").and_then(|v| v.as_array()) {
            self.custom_profiles = cp.iter().take(24).cloned().collect();
            cfg_patch.insert(
                "aistudio.customProfiles".to_string(),
                json!(self.custom_profiles),
            );
        }
        if let Some(hb) = patch_obj
            .get("hideRemoteDebuggingBanner")
            .and_then(|v| v.as_bool())
        {
            self.hide_remote_debugging_banner = hb;
            cfg_patch.insert(
                "aistudio.hideRemoteDebuggingBanner".to_string(),
                json!(self.hide_remote_debugging_banner),
            );
        }
        cfg_patch
    }

    pub(super) fn bridge_settings_json(&self) -> Value {
        json!({
            "mode": self.mode,
            "autoInject": self.auto_inject,
            "maxConsecutiveTurns": self.max_consecutive_turns,
            "turnDelayMs": self.turn_delay_ms,
            "resultBudgetChars": self.result_budget_chars,
            "contextWarnPct": self.context_warn_pct,
            "contextCriticalPct": self.context_critical_pct,
            "autoWrapUpEnabled": self.auto_wrap_up_enabled,
            "autoWrapUpPct": self.auto_wrap_up_pct,
            "autoMaxOutput": self.auto_max_output,
            "autoRetryErrors": self.auto_retry_errors,
            "virtualCursor": self.virtual_cursor,
            "autoSubmitSeed": self.auto_submit_seed,
            "autoPilot": self.auto_pilot,
            "dynamicThinking": self.dynamic_thinking,
            "hideRemoteDebuggingBanner": self.hide_remote_debugging_banner,
            "defaultProfile": self.default_profile,
            "customProfiles": self.custom_profiles,
            "promptPresetByProfile": self.prompt_preset_by_profile,
        })
    }

    pub(super) fn bridge_settings_sig(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.mode,
            self.auto_inject,
            self.max_consecutive_turns,
            self.turn_delay_ms,
            self.result_budget_chars,
            self.context_warn_pct,
            self.context_critical_pct,
            self.auto_wrap_up_enabled,
            self.auto_wrap_up_pct,
            self.auto_max_output,
            self.auto_retry_errors,
            self.virtual_cursor,
            self.auto_submit_seed,
            self.auto_pilot,
            self.dynamic_thinking,
            self.hide_remote_debugging_banner,
            self.default_profile,
            serde_json::to_string(&self.custom_profiles).unwrap_or_default()
        )
    }
}

pub fn normalize_prompt_preset(raw: &str) -> String {
    if raw.trim().eq_ignore_ascii_case("dev") {
        "dev".to_string()
    } else {
        "general".to_string()
    }
}

pub fn normalize_profile_preset_key(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .take(96)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn resolve_cdp_profile_key(browser: &str, profiles: &[String], requested_key: &str) -> String {
    let req = normalize_profile_preset_key(requested_key);
    if req.starts_with("profile:") {
        return req;
    }
    if profiles.len() == 1 {
        let p = normalize_profile_preset_key(&profiles[0]);
        if p != "default" {
            return format!("profile:{p}:{req}");
        }
    }
    let fam = normalize_browser_family(browser);
    if !fam.is_empty() && fam != "auto" {
        return format!("{fam}:{req}");
    }
    req
}

pub fn get_prompt_preset_for_profile(profile_key: &str) -> String {
    let key = normalize_profile_preset_key(profile_key);
    let prefs = load_aistudio_prefs();
    prefs
        .prompt_preset_by_profile
        .get(&key)
        .cloned()
        .unwrap_or_else(|| "general".to_string())
}

pub fn set_prompt_preset_for_profile(profile_key: &str, preset: &str) -> (String, String) {
    let key = normalize_profile_preset_key(profile_key);
    let val = normalize_prompt_preset(preset);
    let mut cur = load_aistudio_prefs();
    cur.prompt_preset_by_profile.insert(key.clone(), val.clone());
    let mut patch = serde_json::Map::new();
    patch.insert(
        "aistudio.promptPresetByProfile".to_string(),
        json!(cur.prompt_preset_by_profile),
    );
    let _ = crate::config::save_config_patch(patch);
    AISTUDIO_PREFS_REV.fetch_add(1, Ordering::Relaxed);
    (key, val)
}

pub fn save_aistudio_bridge_patch(patch_obj: &serde_json::Map<String, Value>) -> AiStudioPrefs {
    let mut cur = load_aistudio_prefs();
    let cfg_patch = cur.apply_bridge_patch(patch_obj);
    if !cfg_patch.is_empty() {
        let _ = crate::config::save_config_patch(cfg_patch);
        AISTUDIO_PREFS_REV.fetch_add(1, Ordering::Relaxed);
    }
    cur
}

pub fn save_aistudio_prefs(
    browser: Option<&str>,
    persistent: Option<bool>,
    auto_approve_cdp_prompt: Option<bool>,
    auto_link_browsers: Option<&[String]>,
) -> AiStudioPrefs {
    let mut cur = load_aistudio_prefs();
    if let Some(b) = browser {
        let trimmed = b.trim();
        cur.browser = if trimmed.is_empty() {
            "auto".to_string()
        } else {
            trimmed.to_string()
        };
    }
    if let Some(p) = persistent {
        cur.persistent = p;
    }
    if let Some(a) = auto_approve_cdp_prompt {
        cur.auto_approve_cdp_prompt = a;
    }
    if let Some(list) = auto_link_browsers {
        cur.auto_link_browsers = normalize_auto_link_list(list);
    }
    let mut patch = serde_json::Map::new();
    patch.insert("aistudio.browser".to_string(), json!(cur.browser));
    patch.insert("aistudio.persistent".to_string(), json!(cur.persistent));
    patch.insert(
        "aistudio.autoApproveCdpPrompt".to_string(),
        json!(cur.auto_approve_cdp_prompt),
    );
    patch.insert(
        "aistudio.autoLinkBrowsers".to_string(),
        json!(cur.auto_link_browsers),
    );
    let _ = crate::config::save_config_patch(patch);
    cur
}

/// Evaluates whether agent Ask-mode notifications are enabled from persisted UI prefs
/// (`notifSound` master switch AND `notifOnAgentAsk` dedicated toggle, both defaulting to `true`).
pub(crate) fn parse_agent_ask_notif_from_ui_prefs(prefs: &serde_json::Map<String, Value>) -> bool {
    let master = prefs
        .get("notifSound")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let ask = prefs
        .get("notifOnAgentAsk")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    master && ask
}

/// Account-risk alerts only obey the master switch: muting "Ask mode" must not hide a suspension.
pub(crate) fn agent_notif_enabled_for(prefs: &serde_json::Map<String, Value>, reason: &str) -> bool {
    match reason {
        "account_suspended" | "captcha_challenge" | "unusual_activity" | "safe_escalation" => {
            prefs.get("notifSound").and_then(|v| v.as_bool()).unwrap_or(true)
        }
        _ => parse_agent_ask_notif_from_ui_prefs(prefs),
    }
}

pub fn is_agent_ask_notif_enabled(reason: &str) -> bool {
    let path = easy_mcp_home().join("interface.json");
    let raw = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return true,
    };
    let Some(obj) = serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|v| v.as_object().cloned())
    else {
        return true;
    };
    agent_notif_enabled_for(&obj, reason)
}
