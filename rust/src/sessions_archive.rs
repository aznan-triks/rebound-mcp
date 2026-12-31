use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{random_hex, write_atomic};
use crate::history::hist_dir;
use crate::scene::pre_render_event;
use crate::security::is_secret_rel_path;

pub const ARCHIVE_VERSION: u32 = 1;
pub const ARCHIVE_MAX_EVENTS: usize = 500;
pub const ARCHIVE_MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_MAX_SESSIONS: usize = 30;
pub const AUTO_CHECKPOINT_MIN_EVENTS: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionArchiveSummary {
    pub version: u32,
    pub id: String,
    pub title: String,
    pub project: String,
    pub created_at: String,
    pub ended_at: String,
    pub event_count: usize,
    pub pinned: bool,
    pub auto: bool,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionArchive {
    pub version: u32,
    pub id: String,
    pub title: String,
    pub project: String,
    pub created_at: String,
    pub ended_at: String,
    pub event_count: usize,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub auto: bool,
    #[serde(default)]
    pub sessions: Vec<Value>,
    #[serde(default)]
    pub events: Vec<Value>,
}

impl SessionArchive {
    pub fn summary(&self, size_bytes: u64) -> SessionArchiveSummary {
        SessionArchiveSummary {
            version: self.version,
            id: self.id.clone(),
            title: self.title.clone(),
            project: self.project.clone(),
            created_at: self.created_at.clone(),
            ended_at: self.ended_at.clone(),
            event_count: self.event_count,
            pinned: self.pinned,
            auto: self.auto,
            size_bytes,
        }
    }
}

pub fn sessions_dir(project_root: &Path) -> PathBuf {
    hist_dir(project_root).join("sessions")
}

pub fn is_valid_session_archive_id(id: &str) -> bool {
    let len = id.len();
    (6..=72).contains(&len)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn sanitize_title(raw: &str, fallback: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    if clean.is_empty() {
        fallback.to_string()
    } else {
        clean
    }
}

fn event_text_len(ev: &Value) -> usize {
    let mut n = 0usize;
    for k in ["avant", "apres", "contenu", "sortie"] {
        if let Some(s) = ev.get(k).and_then(|v| v.as_str()) {
            n += s.len();
        }
    }
    n
}

fn strip_event_large_text(ev: &mut Value) {
    if let Some(obj) = ev.as_object_mut() {
        for k in ["avant", "apres", "contenu"] {
            if obj.get(k).and_then(|v| v.as_str()).is_some() {
                obj.remove(k);
            }
        }
    }
}

fn sanitize_events_for_archive(raw_events: &[Value]) -> Vec<Value> {
    let start = raw_events.len().saturating_sub(ARCHIVE_MAX_EVENTS);
    let mut events: Vec<Value> = raw_events[start..]
        .iter()
        .filter(|ev| {
            let Some(obj) = ev.as_object() else {
                return false;
            };
            if let Some(p) = obj.get("chemin").and_then(|v| v.as_str()) {
                if is_secret_rel_path(p) {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect();

    let mut total: usize = events.iter().map(event_text_len).sum();
    if total > ARCHIVE_MAX_TEXT_BYTES {
        let keep_tail = 12usize;
        let max_strip = events.len().saturating_sub(keep_tail);
        for ev in events.iter_mut().take(max_strip) {
            if total <= ARCHIVE_MAX_TEXT_BYTES {
                break;
            }
            let sz = event_text_len(ev);
            if sz > 0 {
                strip_event_large_text(ev);
                total = total.saturating_sub(sz);
            }
        }
    }
    events
}

/// Removes the oldest archives beyond `max_sessions`, never `just_saved`: an imported one can be the oldest.
fn enforce_session_retention_in(dir: &Path, max_sessions: usize, just_saved: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(String, String, bool, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(arch) = serde_json::from_str::<SessionArchive>(&raw) else {
            continue;
        };
        items.push((arch.ended_at, arch.id, arch.pinned, p));
    }
    if items.len() <= max_sessions {
        return;
    }
    // Oldest first so we remove oldest non-pinned archives.
    items.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut remaining = items.len();
    for (_, _, pinned, path) in items {
        if remaining <= max_sessions {
            break;
        }
        if pinned || path == just_saved {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            remaining = remaining.saturating_sub(1);
        }
    }
}

pub fn save_session_archive_in(
    dir: &Path,
    title: &str,
    project_label: &str,
    raw_events: &[Value],
    sessions: &[Value],
    auto: bool,
    max_sessions: usize,
) -> Result<SessionArchiveSummary> {
    let events = sanitize_events_for_archive(raw_events);
    if events.is_empty() {
        bail!("no events to save");
    }
    let now = Utc::now();
    let created_at = events
        .first()
        .and_then(|e| e.get("ts"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| now.to_rfc3339());
    let ended_at = events
        .last()
        .and_then(|e| e.get("ts"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| now.to_rfc3339());

    let default_title = format!("Session {}", now.format("%Y-%m-%d %H:%M"));
    let clean_title = sanitize_title(title, &default_title);
    let id = format!("sess-{}-{}", now.format("%Y%m%d-%H%M%S"), random_hex(4));

    let archive = SessionArchive {
        version: ARCHIVE_VERSION,
        id: id.clone(),
        title: clean_title,
        project: project_label.to_string(),
        created_at,
        ended_at,
        event_count: events.len(),
        pinned: false,
        auto,
        sessions: sessions.to_vec(),
        events,
    };

    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{id}.json"));
    let bytes = serde_json::to_vec(&archive)?;
    let size_bytes = bytes.len() as u64;
    write_atomic(&path, &bytes, false)?;
    enforce_session_retention_in(dir, max_sessions.max(1), &path);
    Ok(archive.summary(size_bytes))
}

pub fn save_session_archive(
    project_root: &Path,
    title: &str,
    project_label: &str,
    raw_events: &[Value],
    sessions: &[Value],
    auto: bool,
) -> Result<SessionArchiveSummary> {
    save_session_archive_in(
        &sessions_dir(project_root),
        title,
        project_label,
        raw_events,
        sessions,
        auto,
        DEFAULT_MAX_SESSIONS,
    )
}

pub fn list_session_archives_in(dir: &Path) -> Vec<SessionArchiveSummary> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(arch) = serde_json::from_str::<SessionArchive>(&raw) else {
            continue;
        };
        out.push(arch.summary(size_bytes));
    }
    out.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then(b.id.cmp(&a.id)));
    out
}

pub fn list_session_archives(project_root: &Path) -> Vec<SessionArchiveSummary> {
    list_session_archives_in(&sessions_dir(project_root))
}

pub fn load_session_archive_in(dir: &Path, id: &str, pre_render: bool) -> Result<Option<Value>> {
    if !is_valid_session_archive_id(id) {
        return Ok(None);
    }
    let path = dir.join(format!("{id}.json"));
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)?;
    let mut arch: SessionArchive = serde_json::from_str(&raw)?;
    if pre_render {
        arch.events = arch
            .events
            .iter()
            .map(|e| pre_render_event(e, 40))
            .collect();
    }
    Ok(Some(json!(arch)))
}

pub fn load_session_archive(
    project_root: &Path,
    id: &str,
    pre_render: bool,
) -> Result<Option<Value>> {
    load_session_archive_in(&sessions_dir(project_root), id, pre_render)
}

pub fn delete_session_archive_in(dir: &Path, id: &str) -> Result<bool> {
    if !is_valid_session_archive_id(id) {
        return Ok(false);
    }
    let path = dir.join(format!("{id}.json"));
    if !path.is_file() {
        return Ok(false);
    }
    fs::remove_file(&path)?;
    Ok(true)
}

pub fn delete_session_archive(project_root: &Path, id: &str) -> Result<bool> {
    delete_session_archive_in(&sessions_dir(project_root), id)
}

pub fn update_session_archive_meta_in(
    dir: &Path,
    id: &str,
    title: Option<&str>,
    pinned: Option<bool>,
) -> Result<Option<SessionArchiveSummary>> {
    if !is_valid_session_archive_id(id) {
        return Ok(None);
    }
    let path = dir.join(format!("{id}.json"));
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)?;
    let mut arch: SessionArchive = serde_json::from_str(&raw)?;
    if let Some(t) = title {
        let clean = sanitize_title(t, "");
        if clean.is_empty() {
            bail!("empty title");
        }
        arch.title = clean;
    }
    if let Some(p) = pinned {
        arch.pinned = p;
    }
    let bytes = serde_json::to_vec(&arch)?;
    let size_bytes = bytes.len() as u64;
    write_atomic(&path, &bytes, false)?;
    Ok(Some(arch.summary(size_bytes)))
}

pub fn update_session_archive_meta(
    project_root: &Path,
    id: &str,
    title: Option<&str>,
    pinned: Option<bool>,
) -> Result<Option<SessionArchiveSummary>> {
    update_session_archive_meta_in(&sessions_dir(project_root), id, title, pinned)
}

pub fn import_session_archive_in(
    dir: &Path,
    payload: &Value,
    default_project: &str,
    max_sessions: usize,
) -> Result<SessionArchiveSummary> {
    let events = payload
        .get("events")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("missing events array"))?;
    if events.is_empty() {
        bail!("imported session has no events");
    }
    let title = payload
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Imported session");
    let project = payload
        .get("project")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_project);
    let sessions = payload
        .get("sessions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    save_session_archive_in(dir, title, project, &events, &sessions, false, max_sessions)
}

pub fn import_session_archive(
    project_root: &Path,
    payload: &Value,
    default_project: &str,
) -> Result<SessionArchiveSummary> {
    import_session_archive_in(
        &sessions_dir(project_root),
        payload,
        default_project,
        DEFAULT_MAX_SESSIONS,
    )
}

/// Automatic non-destructive checkpoint on project switch or clean server shutdown.
/// Skips if fewer than 2 events or if the newest saved archive already captured the same endpoint.
pub fn auto_checkpoint_session_in(
    dir: &Path,
    project_label: &str,
    raw_events: &[Value],
    sessions: &[Value],
    reason: &str,
    max_sessions: usize,
) -> Option<SessionArchiveSummary> {
    if raw_events.len() < AUTO_CHECKPOINT_MIN_EVENTS {
        return None;
    }
    // Compare what an archive really keeps: secret files are left out of it.
    let kept = sanitize_events_for_archive(raw_events);
    let last_ts = kept
        .last()
        .and_then(|e| e.get("ts"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let existing = list_session_archives_in(dir);
    if let Some(latest) = existing.first() {
        if latest.event_count == kept.len() && !last_ts.is_empty() && latest.ended_at == last_ts {
            return None;
        }
    }
    let title = format!("Auto ({reason}) {}", Utc::now().format("%Y-%m-%d %H:%M"));
    save_session_archive_in(dir, &title, project_label, raw_events, sessions, true, max_sessions).ok()
}

pub fn auto_checkpoint_session(
    project_root: &Path,
    project_label: &str,
    raw_events: &[Value],
    sessions: &[Value],
    reason: &str,
) -> Option<SessionArchiveSummary> {
    auto_checkpoint_session_in(
        &sessions_dir(project_root),
        project_label,
        raw_events,
        sessions,
        reason,
        DEFAULT_MAX_SESSIONS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_events(n: usize) -> Vec<Value> {
        (1..=n)
            .map(|i| {
                json!({
                    "seq": i,
                    "ts": format!("2026-12-16T12:00:{:02}Z", i % 60),
                    "type": "ecrit",
                    "outil": "write_file",
                    "chemin": format!("src/file_{i}.rs"),
                    "avant": "let a = 1;\n",
                    "apres": format!("let a = {i};\n"),
                    "existe": true,
                    "sessionId": "sess-1"
                })
            })
            .collect()
    }

    #[test]
    fn save_list_load_pin_rename_delete_and_filter_secrets() {
        let dir = std::env::temp_dir().join(format!("rebound-sess-arch-{}", random_hex(6)));
        let _ = fs::remove_dir_all(&dir);
        let mut events = mk_events(3);
        events.push(json!({
            "seq": 4,
            "ts": "2026-12-16T12:00:04Z",
            "type": "lu",
            "chemin": ".env",
            "contenu": "API_KEY=secret"
        }));
        let sessions = vec![json!({ "id": "sess-1", "title": "Main agent" })];

        let saved = save_session_archive_in(&dir, "Refactor demo", "demo-proj", &events, &sessions, false, 10).unwrap();
        assert_eq!(saved.title, "Refactor demo");
        assert_eq!(saved.event_count, 3, "secret .env event must be stripped");

        let list = list_session_archives_in(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, saved.id);

        let loaded = load_session_archive_in(&dir, &saved.id, true).unwrap().unwrap();
        assert_eq!(loaded["events"].as_array().unwrap().len(), 3);
        assert!(loaded["events"][0].get("ops").is_some(), "pre_render should compute diff ops");

        let renamed = update_session_archive_meta_in(&dir, &saved.id, Some("Renamed"), Some(true))
            .unwrap()
            .unwrap();
        assert_eq!(renamed.title, "Renamed");
        assert!(renamed.pinned);

        assert!(delete_session_archive_in(&dir, &saved.id).unwrap());
        assert!(list_session_archives_in(&dir).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn retention_respects_pinned_and_auto_checkpoint_deduplicates() {
        let dir = std::env::temp_dir().join(format!("rebound-sess-ret-{}", random_hex(6)));
        let _ = fs::remove_dir_all(&dir);
        let ev1 = vec![
            json!({ "seq": 1, "ts": "2026-12-16T10:00:01Z", "type": "lu", "chemin": "a.rs" }),
            json!({ "seq": 2, "ts": "2026-12-16T10:00:02Z", "type": "lu", "chemin": "b.rs" }),
        ];
        let s1 = save_session_archive_in(&dir, "First", "p", &ev1, &[], false, 2).unwrap();
        update_session_archive_meta_in(&dir, &s1.id, None, Some(true)).unwrap();

        let ev2 = vec![
            json!({ "seq": 1, "ts": "2026-12-16T10:01:01Z", "type": "lu", "chemin": "c.rs" }),
            json!({ "seq": 2, "ts": "2026-12-16T10:01:02Z", "type": "lu", "chemin": "d.rs" }),
        ];
        let s2 = save_session_archive_in(&dir, "Second", "p", &ev2, &[], false, 2).unwrap();

        // Auto checkpoint on same ev2 must deduplicate (return None).
        assert!(auto_checkpoint_session_in(&dir, "p", &ev2, &[], "shutdown", 2).is_none());

        // Saving a 3rd archive with max_sessions=2 must evict s2 (unpinned) and keep s1 (pinned).
        let ev3 = vec![
            json!({ "seq": 1, "ts": "2026-12-16T10:02:01Z", "type": "lu", "chemin": "e.rs" }),
            json!({ "seq": 2, "ts": "2026-12-16T10:02:02Z", "type": "lu", "chemin": "f.rs" }),
        ];
        let s3 = auto_checkpoint_session_in(&dir, "p", &ev3, &[], "switch", 2).unwrap();
        assert!(s3.auto);
        let list = list_session_archives_in(&dir);
        assert_eq!(list.len(), 2);
        let ids: Vec<&str> = list.iter().map(|x| x.id.as_str()).collect();
        assert!(ids.contains(&s1.id.as_str()));
        assert!(ids.contains(&s3.id.as_str()));
        assert!(!ids.contains(&s2.id.as_str()));

        // Import round-trip works.
        let imported = import_session_archive_in(
            &dir,
            &json!({ "title": "Imported JSON", "events": ev1 }),
            "p",
            5,
        )
        .unwrap();
        assert_eq!(imported.title, "Imported JSON");
        assert_eq!(imported.event_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_import_survives_a_full_archive_list() {
        let dir = std::env::temp_dir().join(format!("rebound-sess-old-{}", random_hex(6)));
        for name in ["a", "b"] {
            save_session_archive_in(&dir, name, "p", &mk_events(3), &[], false, 2).unwrap();
        }
        let old = json!({ "title": "Old", "events": [{ "seq": 1, "ts": "2020-01-01T00:00:00Z", "type": "lu", "chemin": "a.rs" }] });
        let imported = import_session_archive_in(&dir, &old, "p", 2).unwrap();
        let ids: Vec<String> = list_session_archives_in(&dir).into_iter().map(|a| a.id).collect();
        assert!(ids.len() == 2 && ids.contains(&imported.id), "{ids:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn checkpoints_with_a_secret_file_are_not_repeated() {
        let dir = std::env::temp_dir().join(format!("rebound-sess-dup-{}", random_hex(6)));
        let mut events = mk_events(3);
        events.push(json!({ "seq": 4, "ts": "2026-12-16T12:00:04Z", "type": "lu", "chemin": ".env" }));
        assert!(auto_checkpoint_session_in(&dir, "p", &events, &[], "switch", 5).is_some());
        assert!(auto_checkpoint_session_in(&dir, "p", &events, &[], "shutdown", 5).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
