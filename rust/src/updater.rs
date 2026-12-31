//! GitHub Releases update checker, ETag-cached multi-version changelog,
//! background pre-staging, streaming SHA-256/magic/smoke-test verification,
//! zero-race relaunch, and 1-click rollback.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{easy_mcp_home, write_atomic, APP_VERSION};
use crate::platform::is_process_alive;
use crate::security::safe_equal;

pub const GITHUB_REPO: &str = "aznan-triks/rebound-mcp";
const DEFAULT_CHECK_INTERVAL_HOURS: u32 = 6;
const MAX_RELEASE_NOTES_CHARS: usize = 18000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePrefs {
    #[serde(default = "default_channel")]
    pub channel: String, // "stable" | "prerelease"
    #[serde(default = "default_true")]
    pub auto_check: bool,
    #[serde(default = "default_check_interval_hours")]
    pub check_interval_hours: u32, // 0 (manual), 1, 6, 24
    #[serde(default)]
    pub auto_download: bool,
}

fn default_channel() -> String {
    "stable".to_string()
}
fn default_true() -> bool {
    true
}
fn default_check_interval_hours() -> u32 {
    DEFAULT_CHECK_INTERVAL_HOURS
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            channel: default_channel(),
            auto_check: true,
            check_interval_hours: DEFAULT_CHECK_INTERVAL_HOURS,
            auto_download: false,
        }
    }
}

impl UpdatePrefs {
    pub fn normalized(mut self) -> Self {
        self.channel = if self.channel.eq_ignore_ascii_case("prerelease")
            || self.channel.eq_ignore_ascii_case("beta")
        {
            "prerelease".to_string()
        } else {
            "stable".to_string()
        };
        if !matches!(self.check_interval_hours, 0 | 1 | 6 | 24) {
            self.check_interval_hours = DEFAULT_CHECK_INTERVAL_HOURS;
        }
        if self.check_interval_hours == 0 {
            self.auto_check = false;
        }
        self
    }

    pub fn ttl_secs(&self) -> i64 {
        let hrs = if self.check_interval_hours == 0 {
            24
        } else {
            self.check_interval_hours
        };
        (hrs as i64) * 3600
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEntry {
    pub version: String,
    pub tag: String,
    pub published_at: String,
    pub prerelease: bool,
    pub url: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RollbackInfo {
    pub available: bool,
    pub previous_version: String,
    pub installed_version: String,
    pub installed_at: String,
    pub binary_path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub active: bool,
    pub phase: String, // "idle" | "checking" | "downloading" | "verifying" | "smoketest" | "installing" | "restarting" | "done" | "error"
    pub step: u8,      // 0=download, 1=verify, 2=smoketest, 3=install/restart
    pub target_version: String,
    pub bytes_downloaded: u64,
    pub bytes_total: u64,
    pub percent: u8,
    pub speed_bps: u64,
    pub detail: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRelaunchState {
    pub from_version: String,
    pub to_version: String,
    pub restarted_perm_ids: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksum_url: String,
    pub checked_at: String,
    pub error: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub asset_size: u64,
    #[serde(default)]
    pub is_prerelease: bool,
    #[serde(default = "default_channel")]
    pub channel: String,
    #[serde(default)]
    pub etag: String,
    #[serde(default)]
    pub sha256_available: bool,
    #[serde(default)]
    pub can_self_update: bool,
    #[serde(default)]
    pub self_update_reason: String,
    #[serde(default)]
    pub staged_version: String,
    #[serde(default)]
    pub staged_sha256: String,
    #[serde(default)]
    pub releases_behind: usize,
    #[serde(default)]
    pub releases: Vec<ReleaseEntry>,
    #[serde(default)]
    pub rollback: Option<RollbackInfo>,
    #[serde(default)]
    pub just_updated_from: String,
    #[serde(default)]
    pub prefs: UpdatePrefs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedMeta {
    version: String,
    asset_name: String,
    binary_path: String,
    sha256: String,
    sha256_verified: bool,
    staged_at: String,
}

fn cache_path() -> PathBuf {
    easy_mcp_home().join("update-check.json")
}

fn prefs_path() -> PathBuf {
    easy_mcp_home().join("update-prefs.json")
}

fn stage_root_dir() -> PathBuf {
    easy_mcp_home().join("update-stage")
}

fn staged_meta_path() -> PathBuf {
    stage_root_dir().join("staged.json")
}

fn rollback_dir() -> PathBuf {
    easy_mcp_home().join("rollback")
}

fn rollback_meta_path() -> PathBuf {
    rollback_dir().join("meta.json")
}

fn relaunch_state_path() -> PathBuf {
    easy_mcp_home().join("update-relaunch-state.json")
}

pub fn load_update_prefs() -> UpdatePrefs {
    fs::read_to_string(prefs_path())
        .ok()
        .and_then(|s| serde_json::from_str::<UpdatePrefs>(&s).ok())
        .unwrap_or_default()
        .normalized()
}

pub fn save_update_prefs(prefs: &UpdatePrefs) -> Result<UpdatePrefs> {
    let clean = prefs.clone().normalized();
    let bytes = serde_json::to_vec_pretty(&clean)?;
    write_atomic(&prefs_path(), &bytes, false)?;
    Ok(clean)
}

pub fn save_relaunch_state(state: &UpdateRelaunchState) {
    if let Ok(bytes) = serde_json::to_vec_pretty(state) {
        let _ = write_atomic(&relaunch_state_path(), &bytes, false);
    }
}

pub fn take_relaunch_state() -> Option<UpdateRelaunchState> {
    let path = relaunch_state_path();
    let raw = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_str(&raw).ok()
}

pub fn load_rollback_info() -> Option<RollbackInfo> {
    let raw = fs::read_to_string(rollback_meta_path()).ok()?;
    let mut info: RollbackInfo = serde_json::from_str(&raw).ok()?;
    let exists = !info.binary_path.is_empty() && Path::new(&info.binary_path).is_file();
    info.available = exists && !info.previous_version.is_empty() && info.previous_version != APP_VERSION;
    if info.available {
        Some(info)
    } else {
        None
    }
}

fn load_staged_meta_for(version: &str) -> Option<StagedMeta> {
    if version.is_empty() {
        return None;
    }
    let raw = fs::read_to_string(staged_meta_path()).ok()?;
    let meta: StagedMeta = serde_json::from_str(&raw).ok()?;
    if meta.version.trim() != version.trim() {
        return None;
    }
    if !Path::new(&meta.binary_path).is_file() {
        return None;
    }
    Some(meta)
}

fn check_exe_dir_writable(exe: &Path) -> (bool, String) {
    let Some(dir) = exe.parent() else {
        return (false, "Cannot determine executable directory".to_string());
    };
    let probe = dir.join(format!(".rebound-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new().create(true).write(true).truncate(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            (true, String::new())
        }
        Err(e) => (
            false,
            format!("Install folder is not writable ({}): {}", dir.display(), e),
        ),
    }
}

pub fn enrich_update_info(info: &mut UpdateInfo, just_updated_from: &str) {
    let prefs = load_update_prefs();
    info.current_version = APP_VERSION.to_string();
    info.prefs = prefs.clone();
    if info.channel.is_empty() {
        info.channel = prefs.channel;
    }
    info.update_available =
        !info.latest_version.is_empty() && is_newer(&info.latest_version, APP_VERSION);
    info.sha256_available = !info.checksum_url.is_empty();
    info.rollback = load_rollback_info();
    if !just_updated_from.is_empty() {
        info.just_updated_from = just_updated_from.to_string();
    }
    if info.update_available {
        if let Some(st) = load_staged_meta_for(&info.latest_version) {
            info.staged_version = st.version;
            info.staged_sha256 = st.sha256;
        } else {
            info.staged_version.clear();
            info.staged_sha256.clear();
        }
    } else {
        info.staged_version.clear();
        info.staged_sha256.clear();
    }
    if info.asset_url.is_empty() || info.asset_name.is_empty() {
        info.can_self_update = false;
        if info.update_available {
            info.self_update_reason = format!(
                "No downloadable binary asset found for {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
        } else {
            info.self_update_reason.clear();
        }
    } else if let Ok(exe) = std::env::current_exe() {
        let (ok, reason) = check_exe_dir_writable(&exe);
        info.can_self_update = ok;
        info.self_update_reason = reason;
    } else {
        info.can_self_update = false;
        info.self_update_reason = "Cannot locate current executable".to_string();
    }
}

/// Parse dotted semver numbers (ignoring leading 'v' and any pre-release suffix).
pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Parse full semver including optional pre-release identifiers (e.g. `3.24.0-rc.1`).
pub fn parse_semver_full(v: &str) -> Option<((u64, u64, u64), Option<String>)> {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let without_build = clean.split('+').next().unwrap_or(clean);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.trim().is_empty() => (c, Some(p.trim().to_ascii_lowercase())),
        _ => (without_build, None),
    };
    let nums = parse_semver(core)?;
    Some((nums, pre))
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut it_a = a.split('.');
    let mut it_b = b.split('.');
    loop {
        match (it_a.next(), it_b.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(sa), Some(sb)) => {
                if sa == sb {
                    continue;
                }
                match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => return na.cmp(&nb),
                    (Ok(_), Err(_)) => return std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => return std::cmp::Ordering::Greater,
                    (Err(_), Err(_)) => return sa.cmp(sb),
                }
            }
        }
    }
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let (Some((l_core, l_pre)), Some((c_core, c_pre))) =
        (parse_semver_full(latest), parse_semver_full(current))
    else {
        return false;
    };
    if l_core != c_core {
        return l_core > c_core;
    }
    match (l_pre, c_pre) {
        (None, None) => false,
        (None, Some(_)) => true, // Stable release is newer than prerelease of same version
        (Some(_), None) => false,
        (Some(lp), Some(cp)) => compare_prerelease(&lp, &cp) == std::cmp::Ordering::Greater,
    }
}

fn load_cached_update_raw() -> Option<UpdateInfo> {
    let raw = fs::read_to_string(cache_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn load_cached_update() -> Option<UpdateInfo> {
    let mut info = load_cached_update_raw()?;
    enrich_update_info(&mut info, "");
    Some(info)
}

fn save_cached_update(info: &UpdateInfo) {
    if let Ok(bytes) = serde_json::to_vec_pretty(info) {
        let _ = write_atomic(&cache_path(), &bytes, false);
    }
}

fn cache_is_fresh_for(info: &UpdateInfo, current_ver: &str, channel: &str, ttl_secs: i64) -> bool {
    if !info.error.is_empty() || info.checked_at.is_empty() {
        return false;
    }
    if info.current_version.trim() != current_ver.trim() {
        return false;
    }
    let cached_chan = if info.channel.is_empty() {
        "stable"
    } else {
        info.channel.as_str()
    };
    if !cached_chan.eq_ignore_ascii_case(channel) {
        return false;
    }
    let Ok(ts) = DateTime::parse_from_rfc3339(&info.checked_at) else {
        return false;
    };
    let age = Utc::now()
        .signed_duration_since(ts.with_timezone(&Utc))
        .num_seconds();
    (0..ttl_secs).contains(&age)
}

fn arch_matches(low_name: &str, arch: &str) -> bool {
    let has_arm = low_name.contains("arm64") || low_name.contains("aarch64");
    let has_x64 =
        low_name.contains("x64") || low_name.contains("x86_64") || low_name.contains("amd64");
    let has_universal = low_name.contains("universal");
    match arch {
        "aarch64" => has_arm || has_universal,
        "x86_64" => has_x64 || has_universal || (!has_arm && !has_x64),
        _ => !has_arm && !has_x64,
    }
}

fn pick_release_assets_for(
    assets: &[serde_json::Value],
    os: &str,
    arch: &str,
) -> (String, String, u64, String) {
    let mut bin_candidate: Option<(String, String, u64)> = None;
    let mut archive_candidate: Option<(String, String, u64)> = None;
    let mut checksum_url = String::new();

    for a in assets {
        let name = a
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let url = a
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        if name.is_empty() || url.is_empty() {
            continue;
        }
        let low = name.to_ascii_lowercase();
        if low.contains("sha256") || low.contains("checksum") {
            if checksum_url.is_empty() {
                checksum_url = url.clone();
            }
            continue;
        }
        if !low.contains("rebound") && !low.contains("easy-mcp") {
            continue;
        }
        if !arch_matches(&low, arch) {
            continue;
        }
        match os {
            "windows" => {
                if low.ends_with(".exe") {
                    bin_candidate = Some((name, url, size));
                } else if low.ends_with(".zip")
                    && (low.contains("win")
                        || (!low.contains("linux")
                            && !low.contains("macos")
                            && !low.contains("darwin")))
                {
                    if archive_candidate.is_none() {
                        archive_candidate = Some((name, url, size));
                    }
                }
            }
            "linux" => {
                if low.ends_with(".exe")
                    || low.ends_with(".msi")
                    || low.ends_with(".dmg")
                    || low.ends_with(".pkg")
                {
                    continue;
                }
                if !low.contains("linux") {
                    continue;
                }
                if low.ends_with(".tar.gz") || low.ends_with(".tgz") || low.ends_with(".zip") {
                    if archive_candidate.is_none() {
                        archive_candidate = Some((name, url, size));
                    }
                } else if bin_candidate.is_none() {
                    bin_candidate = Some((name, url, size));
                }
            }
            "macos" => {
                if low.ends_with(".exe") || low.ends_with(".msi") {
                    continue;
                }
                if !low.contains("macos") && !low.contains("darwin") {
                    continue;
                }
                if low.ends_with(".tar.gz") || low.ends_with(".tgz") || low.ends_with(".zip") {
                    if archive_candidate.is_none() {
                        archive_candidate = Some((name, url, size));
                    }
                } else if !low.ends_with(".dmg")
                    && !low.ends_with(".pkg")
                    && bin_candidate.is_none()
                {
                    bin_candidate = Some((name, url, size));
                }
            }
            _ => {}
        }
    }

    if let Some((n, u, sz)) = bin_candidate.or(archive_candidate) {
        (n, u, sz, checksum_url)
    } else {
        (String::new(), String::new(), 0, checksum_url)
    }
}

fn pick_release_assets(assets: &[serde_json::Value]) -> (String, String, u64, String) {
    pick_release_assets_for(assets, std::env::consts::OS, std::env::consts::ARCH)
}

fn build_combined_release_notes(
    releases: &[ReleaseEntry],
    current_ver: &str,
    latest_ver: &str,
) -> (String, usize) {
    let newer: Vec<&ReleaseEntry> = releases
        .iter()
        .filter(|r| is_newer(&r.version, current_ver))
        .collect();
    if newer.is_empty() {
        let single = releases
            .iter()
            .find(|r| r.version == latest_ver)
            .or_else(|| releases.first())
            .map(|r| r.notes.clone())
            .unwrap_or_default();
        return (single.chars().take(MAX_RELEASE_NOTES_CHARS).collect(), 0);
    }
    let count = newer.len();
    if count == 1 {
        return (
            newer[0].notes.chars().take(MAX_RELEASE_NOTES_CHARS).collect(),
            1,
        );
    }
    let mut combined = String::new();
    for (idx, rel) in newer.iter().enumerate() {
        if idx > 0 {
            combined.push_str("\n\n---\n\n");
        }
        let date_short = rel.published_at.get(..10).unwrap_or("");
        if date_short.is_empty() {
            combined.push_str(&format!("## v{}\n", rel.version));
        } else {
            combined.push_str(&format!("## v{} ({})\n", rel.version, date_short));
        }
        if rel.notes.trim().is_empty() {
            combined.push_str("(No release notes)");
        } else {
            combined.push_str(rel.notes.trim());
        }
        if combined.chars().count() >= MAX_RELEASE_NOTES_CHARS {
            break;
        }
    }
    (combined.chars().take(MAX_RELEASE_NOTES_CHARS).collect(), count)
}

fn parse_releases_list(
    list: &[serde_json::Value],
    include_prerelease: bool,
    current_ver: &str,
) -> Option<(serde_json::Value, Vec<ReleaseEntry>)> {
    let mut filtered: Vec<&serde_json::Value> = Vec::new();
    for item in list {
        if item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let is_pre = item
            .get("prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_pre && !include_prerelease {
            continue;
        }
        filtered.push(item);
    }
    if filtered.is_empty() {
        return None;
    }

    let mut entries: Vec<ReleaseEntry> = Vec::new();
    let mut best_idx = 0usize;
    let mut best_ver = String::new();

    for (idx, item) in filtered.iter().enumerate() {
        let tag = item
            .get("tag_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let ver = tag.trim_start_matches(['v', 'V']).to_string();
        if ver.is_empty() {
            continue;
        }
        if best_ver.is_empty() || is_newer(&ver, &best_ver) {
            best_ver = ver.clone();
            best_idx = idx;
        }
        if entries.len() < 12 {
            entries.push(ReleaseEntry {
                version: ver,
                tag,
                published_at: item
                    .get("published_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                prerelease: item
                    .get("prerelease")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                url: item
                    .get("html_url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                notes: item
                    .get("body")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(8000)
                    .collect(),
            });
        }
    }

    // Sort entries newest-first by semver
    entries.sort_by(|a, b| {
        if a.version == b.version {
            std::cmp::Ordering::Equal
        } else if is_newer(&a.version, &b.version) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    let _ = current_ver;
    Some((filtered[best_idx].clone(), entries))
}

fn default_asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86_64") => Some("rebound-mcp-windows-x64.exe"),
        ("linux", "x86_64") => Some("rebound-mcp-linux-x64.tar.gz"),
        ("linux", "aarch64") => Some("rebound-mcp-linux-arm64.tar.gz"),
        ("macos", "aarch64") => Some("rebound-mcp-macos-arm64.tar.gz"),
        ("macos", "x86_64") => Some("rebound-mcp-macos-x64.tar.gz"),
        _ => None,
    }
}

fn extract_tag_from_release_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/');
    let (_, tag) = clean.rsplit_once("/releases/tag/")?;
    let trimmed = tag.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return None;
    }
    Some(trimmed.to_string())
}

fn format_rate_limit_error(reset_header: Option<&str>) -> String {
    if let Some(raw) = reset_header {
        if let Ok(reset_epoch) = raw.trim().parse::<i64>() {
            let now = Utc::now().timestamp();
            let diff = reset_epoch - now;
            if diff > 0 && diff < 7200 {
                let mins = ((diff + 59) / 60).max(1);
                return format!("GitHub API rate limit reached (resets in ~{mins} min)");
            }
        }
    }
    "GitHub API rate limit reached (try again later)".to_string()
}

fn merge_cached_on_error(info: &mut UpdateInfo, cached_opt: Option<UpdateInfo>) {
    let Some(cached) = cached_opt else {
        return;
    };
    if !cached.error.is_empty() || !cached.channel.eq_ignore_ascii_case(&info.channel) {
        return;
    }
    if info.latest_version.is_empty() {
        info.latest_version = cached.latest_version;
    }
    if info.published_at.is_empty() {
        info.published_at = cached.published_at;
    }
    if info.release_url.is_empty() {
        info.release_url = cached.release_url;
    }
    if info.release_notes.is_empty() {
        info.release_notes = cached.release_notes;
    }
    if info.releases.is_empty() {
        info.releases = cached.releases;
        info.releases_behind = cached.releases_behind;
    }
    if info.asset_name.is_empty() {
        info.asset_name = cached.asset_name;
        info.asset_url = cached.asset_url;
        info.asset_size = cached.asset_size;
        info.checksum_url = cached.checksum_url;
    }
    if info.etag.is_empty() {
        info.etag = cached.etag;
    }
}

async fn check_latest_via_web_redirect(
    client: &reqwest::Client,
    cached_opt: Option<&UpdateInfo>,
    clean_prefs: &UpdatePrefs,
) -> Option<UpdateInfo> {
    let web_url = format!("https://github.com/{GITHUB_REPO}/releases/latest");
    let resp = client
        .head(&web_url)
        .header("User-Agent", format!("rebound-mcp/{APP_VERSION}"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let tag = extract_tag_from_release_url(resp.url().as_str())?;
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    if latest.is_empty() {
        return None;
    }
    let mut info = UpdateInfo {
        current_version: APP_VERSION.to_string(),
        latest_version: latest.clone(),
        release_url: format!("https://github.com/{GITHUB_REPO}/releases/tag/{tag}"),
        checked_at: Utc::now().to_rfc3339(),
        channel: clean_prefs.channel.clone(),
        prefs: clean_prefs.clone(),
        ..Default::default()
    };
    if let Some(asset_name) = default_asset_name_for(std::env::consts::OS, std::env::consts::ARCH) {
        info.asset_name = asset_name.to_string();
        info.asset_url = format!(
            "https://github.com/{GITHUB_REPO}/releases/download/{tag}/{asset_name}"
        );
        info.checksum_url = format!(
            "https://github.com/{GITHUB_REPO}/releases/download/{tag}/SHA256SUMS.txt"
        );
    }
    if let Some(cached) = cached_opt {
        if cached.error.is_empty() && cached.channel.eq_ignore_ascii_case(&clean_prefs.channel) {
            info.releases = cached.releases.clone();
            if cached.latest_version == latest {
                info.published_at = cached.published_at.clone();
                info.release_notes = cached.release_notes.clone();
                info.releases_behind = cached.releases_behind;
                if cached.asset_size > 0 {
                    info.asset_size = cached.asset_size;
                }
            } else if !info.releases.is_empty() {
                let (notes, behind) =
                    build_combined_release_notes(&info.releases, APP_VERSION, &latest);
                info.release_notes = notes;
                info.releases_behind = behind.max(usize::from(is_newer(&latest, APP_VERSION)));
            }
        }
    }
    if info.releases_behind == 0 && is_newer(&latest, APP_VERSION) {
        info.releases_behind = 1;
    }
    enrich_update_info(&mut info, "");
    save_cached_update(&info);
    Some(info)
}

pub async fn check_for_update_with_prefs(
    client: &reqwest::Client,
    force: bool,
    prefs: &UpdatePrefs,
) -> UpdateInfo {
    let clean_prefs = prefs.clone().normalized();
    let cached_opt = load_cached_update_raw();

    if !force {
        if let Some(mut cached) = cached_opt.clone() {
            if cache_is_fresh_for(
                &cached,
                APP_VERSION,
                &clean_prefs.channel,
                clean_prefs.ttl_secs(),
            ) {
                enrich_update_info(&mut cached, "");
                return cached;
            }
        }
    }

    let include_prerelease = clean_prefs.channel == "prerelease";
    let mut info = UpdateInfo {
        current_version: APP_VERSION.to_string(),
        checked_at: Utc::now().to_rfc3339(),
        channel: clean_prefs.channel.clone(),
        prefs: clean_prefs.clone(),
        ..Default::default()
    };

    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases?per_page=10");
    let mut req = client
        .get(&url)
        .header("User-Agent", format!("rebound-mcp/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(10));

    let cached_etag = cached_opt
        .as_ref()
        .filter(|c| {
            c.channel.eq_ignore_ascii_case(&clean_prefs.channel)
                && !c.etag.is_empty()
                && c.error.is_empty()
                && (!force || (!c.releases.is_empty() && !c.asset_url.is_empty()))
        })
        .map(|c| c.etag.clone());
    if let Some(ref etag) = cached_etag {
        req = req.header("If-None-Match", etag);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            info.error = format!("GitHub unreachable: {e}");
            merge_cached_on_error(&mut info, cached_opt);
            enrich_update_info(&mut info, "");
            return info;
        }
    };

    if resp.status().as_u16() == 304 {
        if let Some(mut cached) = cached_opt {
            cached.checked_at = Utc::now().to_rfc3339();
            cached.error.clear();
            cached.channel = clean_prefs.channel.clone();
            enrich_update_info(&mut cached, "");
            save_cached_update(&cached);
            return cached;
        }
    }

    if resp.status().as_u16() == 404 {
        info.latest_version = APP_VERSION.to_string();
        info.release_url = format!("https://github.com/{GITHUB_REPO}/releases");
        enrich_update_info(&mut info, "");
        save_cached_update(&info);
        return info;
    }

    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let rate_rem = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let rate_reset = resp
            .headers()
            .get("x-ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let is_rate_limited = (code == 403 && rate_rem == "0") || code == 429;
        if is_rate_limited {
            // Quota-free fallback: resolve GitHub's /releases/latest web redirect (no REST API quota).
            if let Some(fallback) =
                check_latest_via_web_redirect(client, cached_opt.as_ref(), &clean_prefs).await
            {
                return fallback;
            }
            info.error = format_rate_limit_error(rate_reset.as_deref());
        } else {
            info.error = format!("GitHub API HTTP {code}");
        }
        merge_cached_on_error(&mut info, cached_opt);
        enrich_update_info(&mut info, "");
        return info;
    }

    let next_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let Ok(val) = resp.json::<serde_json::Value>().await else {
        info.error = "Invalid GitHub release payload".to_string();
        enrich_update_info(&mut info, "");
        return info;
    };

    let Some(arr) = val.as_array() else {
        info.error = "Unexpected GitHub releases format".to_string();
        enrich_update_info(&mut info, "");
        return info;
    };

    let Some((top, entries)) = parse_releases_list(arr, include_prerelease, APP_VERSION) else {
        info.latest_version = APP_VERSION.to_string();
        info.release_url = format!("https://github.com/{GITHUB_REPO}/releases");
        info.etag = next_etag;
        enrich_update_info(&mut info, "");
        save_cached_update(&info);
        return info;
    };

    let tag = top
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    info.latest_version = if latest.is_empty() {
        APP_VERSION.to_string()
    } else {
        latest
    };
    info.is_prerelease = top
        .get("prerelease")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    info.published_at = top
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    info.release_url = top
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or(&format!("https://github.com/{GITHUB_REPO}/releases"))
        .to_string();
    info.etag = next_etag;

    let (combined_notes, behind) =
        build_combined_release_notes(&entries, APP_VERSION, &info.latest_version);
    info.release_notes = combined_notes;
    info.releases_behind = behind;
    info.releases = entries;

    if let Some(assets) = top.get("assets").and_then(|v| v.as_array()) {
        let (aname, aurl, asize, curl) = pick_release_assets(assets);
        info.asset_name = aname;
        info.asset_url = aurl;
        info.asset_size = asize;
        info.checksum_url = curl;
    }

    enrich_update_info(&mut info, "");
    save_cached_update(&info);
    info
}

fn parse_expected_sha256(body: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.to_ascii_lowercase();
    let mut bare_hashes: Vec<String> = Vec::new();
    let mut saw_named_entries = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash_tok) = parts.next() else {
            continue;
        };
        let clean_hash = hash_tok.trim_start_matches('*');
        if clean_hash.len() == 64 && clean_hash.chars().all(|c| c.is_ascii_hexdigit()) {
            let h = clean_hash.to_ascii_lowercase();
            let rest = trimmed[hash_tok.len()..]
                .trim()
                .trim_start_matches('*')
                .to_ascii_lowercase();
            if rest.is_empty() {
                bare_hashes.push(h);
            } else {
                saw_named_entries = true;
                let file_only = rest.rsplit(['/', '\\']).next().unwrap_or(&rest);
                if file_only == target || rest == target {
                    return Some(h);
                }
            }
        }
    }
    if !saw_named_entries && bare_hashes.len() == 1 {
        return bare_hashes.into_iter().next();
    }
    None
}

fn find_binary_in_dir(dir: &Path) -> Option<PathBuf> {
    let mut fallback: Option<PathBuf> = None;
    for entry in walkdir::WalkDir::new(dir)
        .max_depth(3)
        .into_iter()
        .flatten()
    {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        #[cfg(target_os = "windows")]
        if name == "easy-mcp.exe" || name == "rebound-mcp.exe" {
            return Some(p.to_path_buf());
        } else if name.ends_with(".exe") && fallback.is_none() {
            fallback = Some(p.to_path_buf());
        }
        #[cfg(not(target_os = "windows"))]
        if name == "easy-mcp" || name == "rebound-mcp" {
            return Some(p.to_path_buf());
        } else if (name.starts_with("rebound-mcp") || name.starts_with("easy-mcp"))
            && !name.ends_with(".txt")
            && !name.ends_with(".md")
            && fallback.is_none()
        {
            fallback = Some(p.to_path_buf());
        }
    }
    fallback
}

fn verify_binary_magic(bin_path: &Path) -> Result<()> {
    let head = fs::read(bin_path).context("Cannot read downloaded binary")?;
    if head.len() < 4096 {
        bail!(
            "Downloaded binary is suspiciously small ({} bytes)",
            head.len()
        );
    }
    #[cfg(target_os = "windows")]
    if &head[0..2] != b"MZ" {
        bail!("Downloaded file is not a valid Windows PE executable");
    }
    #[cfg(target_os = "linux")]
    if &head[0..4] != b"\x7FELF" {
        bail!("Downloaded file is not a valid Linux ELF executable");
    }
    #[cfg(target_os = "macos")]
    {
        let m = &head[0..4];
        let ok = m == [0xCF, 0xFA, 0xED, 0xFE]
            || m == [0xFE, 0xED, 0xFA, 0xCF]
            || m == [0xCA, 0xFE, 0xBA, 0xBE]
            || m == [0xBE, 0xBA, 0xFE, 0xCA];
        if !ok {
            bail!("Downloaded file is not a valid macOS Mach-O executable");
        }
    }
    Ok(())
}

fn smoke_test_binary(bin_path: &Path, expected_version: &str) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(bin_path, fs::Permissions::from_mode(0o755));
    }
    let mut cmd = std::process::Command::new(bin_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .with_context(|| format!("Failed to execute smoke test on {}", bin_path.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "New binary failed --version smoke test (exit {:?}): {}",
            out.status.code(),
            err.trim()
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if stdout.is_empty() {
        bail!("New binary returned empty --version output");
    }
    if !expected_version.is_empty() {
        let want_core = expected_version.trim().trim_start_matches(['v', 'V']);
        if !stdout.contains(want_core) {
            bail!(
                "New binary version mismatch: expected {want_core}, got '{stdout}'"
            );
        }
    }
    Ok(stdout)
}

fn set_progress(
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
    update: impl FnOnce(&mut UpdateProgress),
) {
    if let Some(lock) = progress {
        if let Ok(mut g) = lock.write() {
            update(&mut g);
        }
    }
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

/// Download, verify SHA-256 + magic header + `--version` smoke test, and cache in `<data-dir>/update-stage/`.
pub async fn stage_update(
    client: &reqwest::Client,
    info: &UpdateInfo,
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
) -> Result<(PathBuf, String)> {
    if info.asset_url.is_empty() || info.asset_name.is_empty() {
        bail!(
            "No downloadable binary asset found in GitHub release {}",
            info.latest_version
        );
    }

    // The background download and the Install button share one folder: the second waits, then reuses the result.
    static STAGE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _stage_guard = STAGE_LOCK.lock().await;

    // Reuse an already staged & verified binary for this exact version if its SHA-256 still matches.
    if let Some(meta) = load_staged_meta_for(&info.latest_version) {
        let bin = PathBuf::from(&meta.binary_path);
        if let Ok(actual) = sha256_file(&bin) {
            if safe_equal(&actual, &meta.sha256) {
                set_progress(progress, |p| {
                    p.active = true;
                    p.phase = "verifying".to_string();
                    p.step = 1;
                    p.target_version = info.latest_version.clone();
                    p.percent = 100;
                    p.detail = format!("Using pre-downloaded v{}", info.latest_version);
                });
                return Ok((bin, actual));
            }
        }
    }

    let stage_dir = stage_root_dir();
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)?;

    let safe_asset_name = Path::new(&info.asset_name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .context("Invalid release asset name")?
        .to_string();
    let dl_path = stage_dir.join(&safe_asset_name);

    set_progress(progress, |p| {
        p.active = true;
        p.phase = "downloading".to_string();
        p.step = 0;
        p.target_version = info.latest_version.clone();
        p.bytes_downloaded = 0;
        p.bytes_total = info.asset_size;
        p.percent = 0;
        p.speed_bps = 0;
        p.detail = format!("Downloading {safe_asset_name}...");
        p.error.clear();
    });

    let resp = client
        .get(&info.asset_url)
        .header("User-Agent", format!("rebound-mcp/{APP_VERSION}"))
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .context("Download failed")?;
    if !resp.status().is_success() {
        let _ = fs::remove_dir_all(&stage_dir);
        bail!(
            "Release asset download failed (HTTP {})",
            resp.status().as_u16()
        );
    }

    let total = resp.content_length().unwrap_or(info.asset_size);
    let mut file = fs::File::create(&dl_path)?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let started = Instant::now();
    let mut last_report = Instant::now();
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.context("Download stream interrupted")?;
        file.write_all(&chunk)?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        if last_report.elapsed() >= Duration::from_millis(120) || (total > 0 && downloaded >= total)
        {
            last_report = Instant::now();
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed = (downloaded as f64 / elapsed) as u64;
            let pct = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
            set_progress(progress, |p| {
                p.bytes_downloaded = downloaded;
                p.bytes_total = total;
                p.percent = pct;
                p.speed_bps = speed;
            });
        }
    }
    file.flush()?;
    drop(file);

    let asset_sha = hex::encode(hasher.finalize());
    let mut sha_verified = false;

    set_progress(progress, |p| {
        p.phase = "verifying".to_string();
        p.step = 1;
        p.bytes_downloaded = downloaded;
        p.bytes_total = total.max(downloaded);
        p.percent = 100;
        p.detail = "Verifying SHA-256 checksum...".to_string();
    });

    if !info.checksum_url.is_empty() {
        let c_resp = client
            .get(&info.checksum_url)
            .header("User-Agent", format!("rebound-mcp/{APP_VERSION}"))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .context("Failed to fetch SHA-256 checksum")?;
        if !c_resp.status().is_success() {
            let _ = fs::remove_dir_all(&stage_dir);
            bail!(
                "SHA-256 checksum download failed (HTTP {})",
                c_resp.status().as_u16()
            );
        }
        let c_text = c_resp
            .text()
            .await
            .context("Failed to read SHA-256 checksum body")?;
        let Some(expected) = parse_expected_sha256(&c_text, &safe_asset_name) else {
            let _ = fs::remove_dir_all(&stage_dir);
            bail!("SHA-256 checksum entry missing for {safe_asset_name}");
        };
        if !safe_equal(&asset_sha, &expected) {
            let _ = fs::remove_dir_all(&stage_dir);
            bail!("SHA-256 checksum mismatch for {safe_asset_name}");
        }
        sha_verified = true;
    }

    let low_name = safe_asset_name.to_ascii_lowercase();
    let new_bin = if low_name.ends_with(".zip")
        || low_name.ends_with(".tar.gz")
        || low_name.ends_with(".tgz")
    {
        let extract_dir = stage_dir.join("extracted");
        fs::create_dir_all(&extract_dir)?;
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let status = if low_name.ends_with(".tar.gz") || low_name.ends_with(".tgz") {
                std::process::Command::new("tar")
                    .args(["-xzf"])
                    .arg(&dl_path)
                    .arg("-C")
                    .arg(&extract_dir)
                    .creation_flags(0x0800_0000)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
            } else {
                std::process::Command::new("pwsh")
                    .args([
                        "-NoProfile",
                        "-Command",
                        &format!(
                            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                            dl_path.display().to_string().replace('\'', "''"),
                            extract_dir.display().to_string().replace('\'', "''")
                        ),
                    ])
                    .creation_flags(0x0800_0000)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
            };
            if !status.map(|s| s.success()).unwrap_or(false) {
                let _ = fs::remove_dir_all(&stage_dir);
                bail!("Failed to extract release archive");
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let status = if low_name.ends_with(".tar.gz") || low_name.ends_with(".tgz") {
                std::process::Command::new("tar")
                    .args(["-xzf"])
                    .arg(&dl_path)
                    .arg("-C")
                    .arg(&extract_dir)
                    .status()
            } else {
                std::process::Command::new("unzip")
                    .args(["-o", "-q"])
                    .arg(&dl_path)
                    .arg("-d")
                    .arg(&extract_dir)
                    .status()
            };
            if !status.map(|s| s.success()).unwrap_or(false) {
                let _ = fs::remove_dir_all(&stage_dir);
                bail!("Failed to extract release archive");
            }
        }
        find_binary_in_dir(&extract_dir).context("No executable found inside release archive")?
    } else {
        dl_path.clone()
    };

    set_progress(progress, |p| {
        p.phase = "smoketest".to_string();
        p.step = 2;
        p.detail = format!("Validating v{} binary (--version)...", info.latest_version);
    });

    if let Err(e) = verify_binary_magic(&new_bin) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(e);
    }
    if let Err(e) = smoke_test_binary(&new_bin, &info.latest_version) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(e);
    }

    let bin_sha = if new_bin == dl_path {
        asset_sha
    } else {
        sha256_file(&new_bin)?
    };
    let meta = StagedMeta {
        version: info.latest_version.clone(),
        asset_name: safe_asset_name,
        binary_path: new_bin.to_string_lossy().into_owned(),
        sha256: bin_sha.clone(),
        sha256_verified: sha_verified,
        staged_at: Utc::now().to_rfc3339(),
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&meta) {
        let _ = write_atomic(&staged_meta_path(), &bytes, false);
    }
    Ok((new_bin, bin_sha))
}

fn save_rollback_backup(current_exe: &Path, target_version: &str) -> Result<()> {
    let dir = rollback_dir();
    fs::create_dir_all(&dir)?;
    #[cfg(target_os = "windows")]
    let backup_bin = dir.join("prev-binary.exe");
    #[cfg(not(target_os = "windows"))]
    let backup_bin = dir.join("prev-binary");
    fs::copy(current_exe, &backup_bin).context("Failed to snapshot current binary for rollback")?;
    let sha = sha256_file(&backup_bin)?;
    let meta = RollbackInfo {
        available: true,
        previous_version: APP_VERSION.to_string(),
        installed_version: target_version.to_string(),
        installed_at: Utc::now().to_rfc3339(),
        binary_path: backup_bin.to_string_lossy().into_owned(),
        sha256: sha,
    };
    let bytes = serde_json::to_vec_pretty(&meta)?;
    write_atomic(&rollback_meta_path(), &bytes, false)?;
    Ok(())
}

fn strip_wait_pid_args(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a == "--wait-pid" {
            skip_next = true;
            continue;
        }
        if a.starts_with("--wait-pid=") {
            continue;
        }
        out.push(a);
    }
    out
}

/// `<exe>.old`, or a unique name while a server started before the last update still runs from it.
fn free_backup_path(current_exe: &Path, exe_name: &str) -> PathBuf {
    let backup = current_exe.with_file_name(format!("{exe_name}.old"));
    let _ = fs::remove_file(&backup);
    if backup.exists() {
        return current_exe.with_file_name(format!("{exe_name}.{}.old", std::process::id()));
    }
    backup
}

fn swap_and_relaunch(
    new_bin: &Path,
    target_version: &str,
    save_rollback: bool,
    relaunch_self: bool,
) -> Result<()> {
    let current_exe = std::env::current_exe().context("Cannot locate current executable")?;
    let exe_dir = current_exe.parent().unwrap_or(Path::new("."));

    if save_rollback {
        let _ = save_rollback_backup(&current_exe, target_version);
    }

    let staged_target = exe_dir.join(format!(".rebound-update-{}.tmp", std::process::id()));
    fs::copy(new_bin, &staged_target).context("Cannot copy update next to executable")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_target, fs::Permissions::from_mode(0o755))?;
    }

    let exe_name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rebound-mcp");
    let backup = free_backup_path(&current_exe, exe_name);
    if let Err(e) = fs::rename(&current_exe, &backup) {
        let _ = fs::remove_file(&staged_target);
        bail!("Cannot move running binary aside: {e}");
    }
    if let Err(e) = fs::rename(&staged_target, &current_exe) {
        let _ = fs::rename(&backup, &current_exe);
        let _ = fs::remove_file(&staged_target);
        bail!("Cannot install new binary: {e}");
    }

    if relaunch_self {
        let mut args = strip_wait_pid_args(std::env::args().skip(1).collect());
        let mut launch_args = vec!["--wait-pid".to_string(), std::process::id().to_string()];
        launch_args.append(&mut args);

        let mut relaunch = std::process::Command::new(&current_exe);
        relaunch
            .args(&launch_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            relaunch.creation_flags(0x0800_0000);
        }
        relaunch.spawn().context("Failed to launch updated binary")?;
    }
    Ok(())
}

/// Atomically backup current binary for rollback, replace it with `new_bin`, and optionally relaunch with `--wait-pid`.
pub fn finalize_swap_and_relaunch(
    new_bin: &Path,
    target_version: &str,
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
    relaunch_self: bool,
) -> Result<String> {
    set_progress(progress, |p| {
        p.phase = "installing".to_string();
        p.step = 3;
        p.detail = format!("Installing v{target_version} and saving rollback backup...");
    });
    if let Err(e) = swap_and_relaunch(new_bin, target_version, true, relaunch_self) {
        set_progress(progress, |p| {
            p.active = false;
            p.phase = "error".to_string();
            p.error = e.to_string();
            p.detail = e.to_string();
        });
        return Err(e);
    }
    let _ = fs::remove_dir_all(stage_root_dir());
    set_progress(progress, |p| {
        p.active = true;
        p.phase = "restarting".to_string();
        p.step = 3;
        p.percent = 100;
        p.detail = format!("Restarting into rebound-mcp v{target_version}...");
    });
    Ok(target_version.to_string())
}

/// Download (or reuse staged), verify, backup for rollback, swap executable, and relaunch cleanly.
pub async fn install_update_with_progress(
    client: &reqwest::Client,
    info: &UpdateInfo,
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
    relaunch_self: bool,
) -> Result<String> {
    let (new_bin, _sha) = stage_update(client, info, progress).await?;
    finalize_swap_and_relaunch(&new_bin, &info.latest_version, progress, relaunch_self)
}

/// Validate rollback backup (SHA-256, magic header, `--version` smoke test) without modifying running binaries.
pub fn verify_rollback_backup(
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
) -> Result<(RollbackInfo, PathBuf)> {
    let Some(rb) = load_rollback_info() else {
        bail!("No rollback backup available");
    };
    let backup_path = PathBuf::from(&rb.binary_path);
    set_progress(progress, |p| {
        p.active = true;
        p.phase = "verifying".to_string();
        p.step = 1;
        p.target_version = rb.previous_version.clone();
        p.percent = 100;
        p.detail = format!("Verifying rollback backup v{}...", rb.previous_version);
        p.error.clear();
    });

    let actual_sha = sha256_file(&backup_path).context("Cannot read rollback binary")?;
    if !rb.sha256.is_empty() && !safe_equal(&actual_sha, &rb.sha256) {
        bail!("Rollback binary SHA-256 verification failed");
    }
    verify_binary_magic(&backup_path)?;

    set_progress(progress, |p| {
        p.phase = "smoketest".to_string();
        p.step = 2;
        p.detail = format!("Testing rollback binary v{}...", rb.previous_version);
    });
    smoke_test_binary(&backup_path, &rb.previous_version)?;
    Ok((rb, backup_path))
}

/// Swap a verified rollback binary back in place and optionally relaunch with `--wait-pid`.
pub fn apply_rollback_and_relaunch(
    rb: &RollbackInfo,
    backup_path: &Path,
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
    relaunch_self: bool,
) -> Result<String> {
    set_progress(progress, |p| {
        p.phase = "installing".to_string();
        p.step = 3;
        p.detail = format!("Restoring v{}...", rb.previous_version);
    });
    if let Err(e) = swap_and_relaunch(backup_path, &rb.previous_version, false, relaunch_self) {
        set_progress(progress, |p| {
            p.active = false;
            p.phase = "error".to_string();
            p.error = e.to_string();
            p.detail = e.to_string();
        });
        return Err(e);
    }
    let _ = fs::remove_file(rollback_meta_path());
    set_progress(progress, |p| {
        p.active = true;
        p.phase = "restarting".to_string();
        p.step = 3;
        p.percent = 100;
        p.detail = format!("Restarting into v{}...", rb.previous_version);
    });
    Ok(rb.previous_version.clone())
}

/// Roll back to the previously snapshotted binary in `<data-dir>/rollback/`.
pub fn rollback_update(
    progress: Option<&Arc<RwLock<UpdateProgress>>>,
    relaunch_self: bool,
) -> Result<String> {
    let (rb, backup_path) = verify_rollback_backup(progress)?;
    apply_rollback_and_relaunch(&rb, &backup_path, progress, relaunch_self)
}

/// Wait for an exiting previous process (passed via `--wait-pid`) so single-instance lock never races.
pub fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_process_alive(pid) {
            // Brief extra settle for OS port/file handle release
            std::thread::sleep(Duration::from_millis(180));
            return;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
            let entries = exe.parent().and_then(|d| fs::read_dir(d).ok());
            for old in entries.into_iter().flatten().flatten() {
                let old_name = old.file_name().to_string_lossy().into_owned();
                if old_name.starts_with(&format!("{name}.")) && old_name.ends_with(".old") {
                    let _ = fs::remove_file(old.path());
                }
            }
        }
        let legacy_old = exe.with_extension("exe.old");
        if legacy_old.is_file() {
            let _ = fs::remove_file(legacy_old);
        }
    }
}

/// CLI entrypoint for `rebound-mcp update`.
pub async fn run_cli_update(
    install: bool,
    rollback: bool,
    prerelease: bool,
    json_out: bool,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()?;

    if rollback {
        let ver = rollback_update(None, false)?;
        if json_out {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "ok": true,
                    "rolledBackTo": ver,
                    "previousVersion": APP_VERSION,
                }))?
            );
        } else {
            println!("Rolled back rebound-mcp to v{ver}. Restart rebound-mcp to use it.");
        }
        return Ok(());
    }

    let mut prefs = load_update_prefs();
    if prerelease {
        prefs.channel = "prerelease".to_string();
    }
    let info = check_for_update_with_prefs(&client, true, &prefs).await;
    if !info.error.is_empty() {
        if json_out {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else {
            eprintln!("Update check failed: {}", info.error);
        }
        bail!("{}", info.error);
    }

    if !install {
        if json_out {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else if info.update_available {
            println!(
                "Update available: v{} -> v{} (channel: {})",
                info.current_version, info.latest_version, info.channel
            );
            if !info.asset_name.is_empty() {
                let mb = (info.asset_size as f64) / (1024.0 * 1024.0);
                println!("Asset: {} ({:.1} MB, SHA-256: {})", info.asset_name, mb, if info.sha256_available { "yes" } else { "no" });
            }
            if !info.release_url.is_empty() {
                println!("Release: {}", info.release_url);
            }
            println!("Run `rebound-mcp update --install` to download, verify, and install.");
        } else {
            println!(
                "rebound-mcp v{} is up to date (channel: {}).",
                info.current_version, info.channel
            );
        }
        return Ok(());
    }

    if !info.update_available {
        if json_out {
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "updated": false,
                "version": info.current_version,
                "message": "Already up to date"
            }))?);
        } else {
            println!("rebound-mcp v{} is already up to date.", info.current_version);
        }
        return Ok(());
    }

    let installed_ver = install_update_with_progress(&client, &info, None, false).await?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "ok": true,
            "updated": true,
            "fromVersion": APP_VERSION,
            "version": installed_ver,
        }))?);
    } else {
        println!("Updated rebound-mcp v{APP_VERSION} -> v{installed_ver} (rollback backup saved).");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-31: updated from the command line while the window was open, the window could no longer update itself.
    #[cfg(windows)]
    #[test]
    fn an_old_binary_still_running_does_not_block_the_next_update() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("rebound-swap-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        let old = dir.join("app.exe.old");
        fs::write(&exe, b"new").unwrap();
        fs::write(&old, b"old").unwrap();
        assert_eq!(free_backup_path(&exe, "app.exe"), old, "a free name is reused");

        fs::write(&old, b"old").unwrap();
        let running = fs::OpenOptions::new().read(true).share_mode(1).open(&old).unwrap();
        let backup = free_backup_path(&exe, "app.exe");
        assert_ne!(backup, old);
        fs::rename(&exe, &backup).expect("the running binary moves aside");
        drop(running);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn semver_comparison_works_including_prereleases() {
        assert!(is_newer("3.8.0", "3.7.1"));
        assert!(is_newer("v4.0.0", "3.9.9"));
        assert!(is_newer("3.7.2", "3.7.1"));
        assert!(!is_newer("3.7.1", "3.7.1"));
        assert!(!is_newer("3.6.9", "3.7.1"));
        // Prerelease ordering
        assert!(is_newer("3.24.0", "3.24.0-rc.1"));
        assert!(!is_newer("3.24.0-rc.1", "3.24.0"));
        assert!(is_newer("3.24.0-rc.2", "3.24.0-rc.1"));
        assert!(is_newer("3.24.0-rc.1", "3.24.0-beta.9"));
        assert!(is_newer("3.24.0-beta.1", "3.23.9"));
    }

    #[test]
    fn update_cache_invalidates_on_version_or_channel_change() {
        let fresh = UpdateInfo {
            current_version: "3.15.1".to_string(),
            latest_version: "3.15.2".to_string(),
            update_available: true,
            channel: "stable".to_string(),
            checked_at: Utc::now().to_rfc3339(),
            ..Default::default()
        };
        assert!(cache_is_fresh_for(&fresh, "3.15.1", "stable", 3600));
        assert!(!cache_is_fresh_for(&fresh, "3.16.0", "stable", 3600));
        assert!(!cache_is_fresh_for(&fresh, "3.15.1", "prerelease", 3600));
    }

    #[test]
    fn checksum_parser_matches_asset_or_single_line() {
        let sum = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  rebound-mcp-win-x64.exe\n";
        assert_eq!(
            parse_expected_sha256(sum, "rebound-mcp-win-x64.exe").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(parse_expected_sha256(sum, "other-asset.exe"), None);
        assert_eq!(
            parse_expected_sha256(
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
                "any.exe"
            )
            .as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
    }

    #[test]
    fn release_asset_picker_matches_os_and_arch_with_size() {
        let assets = vec![
            serde_json::json!({"name": "rebound-mcp-windows-x64.exe", "browser_download_url": "u-win", "size": 12345678}),
            serde_json::json!({"name": "rebound-mcp-linux-x64.tar.gz", "browser_download_url": "u-lin-x64", "size": 9000000}),
            serde_json::json!({"name": "rebound-mcp-linux-arm64.tar.gz", "browser_download_url": "u-lin-arm64", "size": 8800000}),
            serde_json::json!({"name": "rebound-mcp-macos-arm64.tar.gz", "browser_download_url": "u-mac-arm64", "size": 9100000}),
            serde_json::json!({"name": "rebound-mcp-macos-x64.tar.gz", "browser_download_url": "u-mac-x64", "size": 9200000}),
            serde_json::json!({"name": "SHA256SUMS.txt", "browser_download_url": "u-sha", "size": 512}),
        ];
        assert_eq!(
            pick_release_assets_for(&assets, "windows", "x86_64"),
            ("rebound-mcp-windows-x64.exe".into(), "u-win".into(), 12345678, "u-sha".into())
        );
        assert_eq!(
            pick_release_assets_for(&assets, "linux", "x86_64"),
            ("rebound-mcp-linux-x64.tar.gz".into(), "u-lin-x64".into(), 9000000, "u-sha".into())
        );
        assert_eq!(
            pick_release_assets_for(&assets, "linux", "aarch64"),
            ("rebound-mcp-linux-arm64.tar.gz".into(), "u-lin-arm64".into(), 8800000, "u-sha".into())
        );
        assert_eq!(
            pick_release_assets_for(&assets, "macos", "aarch64"),
            ("rebound-mcp-macos-arm64.tar.gz".into(), "u-mac-arm64".into(), 9100000, "u-sha".into())
        );
        assert_eq!(
            pick_release_assets_for(&assets, "macos", "x86_64"),
            ("rebound-mcp-macos-x64.tar.gz".into(), "u-mac-x64".into(), 9200000, "u-sha".into())
        );
    }

    #[test]
    fn multi_version_release_list_filters_prerelease_and_combines_notes() {
        let raw = vec![
            serde_json::json!({"tag_name": "v3.25.0-rc.1", "prerelease": true, "draft": false, "published_at": "2026-12-10T10:00:00Z", "html_url": "u3", "body": "RC feature"}),
            serde_json::json!({"tag_name": "v3.24.0", "prerelease": false, "draft": false, "published_at": "2026-12-09T10:00:00Z", "html_url": "u2", "body": "Updater overhaul"}),
            serde_json::json!({"tag_name": "v3.23.0", "prerelease": false, "draft": false, "published_at": "2026-12-08T10:00:00Z", "html_url": "u1", "body": "Icons everywhere"}),
            serde_json::json!({"tag_name": "v3.22.0", "prerelease": false, "draft": false, "published_at": "2026-12-07T10:00:00Z", "html_url": "u0", "body": "Old"}),
        ];
        let (top_stable, entries_stable) = parse_releases_list(&raw, false, "3.22.0").unwrap();
        assert_eq!(top_stable["tag_name"], "v3.24.0");
        let (notes, behind) = build_combined_release_notes(&entries_stable, "3.22.0", "3.24.0");
        assert_eq!(behind, 2);
        assert!(notes.contains("v3.24.0"));
        assert!(notes.contains("v3.23.0"));
        assert!(!notes.contains("RC feature"));

        let (top_pre, _) = parse_releases_list(&raw, true, "3.22.0").unwrap();
        assert_eq!(top_pre["tag_name"], "v3.25.0-rc.1");
    }

    #[test]
    fn strip_wait_pid_removes_previous_wait_flag() {
        let cleaned = strip_wait_pid_args(vec![
            "--wait-pid".into(),
            "1234".into(),
            "ui".into(),
            "--wait-pid=5678".into(),
            "--debug".into(),
        ]);
        assert_eq!(cleaned, vec!["ui", "--debug"]);
    }

    #[test]
    fn quota_free_redirect_helpers_and_cache_merge_work() {
        assert_eq!(
            extract_tag_from_release_url("https://github.com/aznan-triks/rebound-mcp/releases/tag/v3.29.2").as_deref(),
            Some("v3.29.2")
        );
        assert_eq!(
            extract_tag_from_release_url("https://github.com/aznan-triks/rebound-mcp/releases/tag/v3.29.2/?foo=1").as_deref(),
            Some("v3.29.2")
        );
        assert_eq!(
            extract_tag_from_release_url("https://github.com/aznan-triks/rebound-mcp/releases"),
            None
        );
        assert_eq!(default_asset_name_for("windows", "x86_64"), Some("rebound-mcp-windows-x64.exe"));
        assert_eq!(default_asset_name_for("linux", "aarch64"), Some("rebound-mcp-linux-arm64.tar.gz"));
        assert_eq!(default_asset_name_for("macos", "aarch64"), Some("rebound-mcp-macos-arm64.tar.gz"));

        let future = (Utc::now().timestamp() + 600).to_string();
        let msg = format_rate_limit_error(Some(&future));
        assert!(msg.contains("resets in ~"), "got: {msg}");

        let cached = UpdateInfo {
            current_version: "3.28.0".into(),
            latest_version: "3.29.1".into(),
            channel: "stable".into(),
            release_notes: "Cached notes".into(),
            release_url: "https://example.invalid/rel".into(),
            ..Default::default()
        };
        let mut failed = UpdateInfo {
            current_version: "3.28.0".into(),
            channel: "stable".into(),
            error: "GitHub API rate limit reached".into(),
            ..Default::default()
        };
        merge_cached_on_error(&mut failed, Some(cached));
        assert_eq!(failed.latest_version, "3.29.1");
        assert_eq!(failed.release_notes, "Cached notes");
        assert!(!failed.error.is_empty());
    }
}
