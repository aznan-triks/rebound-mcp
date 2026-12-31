use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::config::write_atomic;
use crate::history::hist_dir;
use crate::security::{is_secret_rel_path, rel_of};

pub const SCENE_MAX: usize = 120;
pub const SCENE_TEXT_MAX: u64 = 200 * 1024;
pub const SCENE_TOTAL_TEXT_BUDGET: usize = 2 * 1024 * 1024;
pub const SCENE_INIT_MAX_EVENTS: usize = 50;
pub const TREE_MAX: usize = 3000;
pub const TREE_CACHE_TTL: Duration = Duration::from_secs(20);
const LCS_MAX: usize = 250_000;
const HIGHLIGHT_MAX_LINE: usize = 2_000;
const PRE_RAW_KEEP_MAX: usize = 48 * 1024;
const PRE_READ_MAX_LINES: usize = 1_200;
pub const SCENE_FILE_DEFAULT_LIMIT: usize = 300;
pub const SCENE_FILE_MAX_LIMIT: usize = 1_000;
const SCENE_FILE_COUNT_MAX_BYTES: u64 = 25 * 1024 * 1024;
const SCENE_FILE_RAW_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TreeCache {
    pub root: PathBuf,
    pub rels: Vec<String>,
    pub is_cut: bool,
    pub entree_apercu: String,
    pub built_at: Instant,
}

#[derive(Debug)]
pub struct SceneLog {
    pub seq: u64,
    pub events: VecDeque<Value>,
    pub persist_path: Option<PathBuf>,
    save_scheduled: Arc<AtomicBool>,
    pending_save: Arc<Mutex<Option<(PathBuf, u64, Vec<Value>)>>>,
    pub tree_cache: Option<TreeCache>,
}

impl Default for SceneLog {
    fn default() -> Self {
        Self {
            seq: 0,
            events: VecDeque::new(),
            persist_path: None,
            save_scheduled: Arc::new(AtomicBool::new(false)),
            pending_save: Arc::new(Mutex::new(None)),
            tree_cache: None,
        }
    }
}

fn event_text_bytes(ev: &Value) -> usize {
    let mut n = 0usize;
    for k in ["avant", "apres", "contenu", "sortie"] {
        if let Some(s) = ev.get(k).and_then(|v| v.as_str()) {
            n += s.len();
        }
    }
    n
}

fn strip_event_text(ev: &mut Value) {
    if let Some(obj) = ev.as_object_mut() {
        for k in ["avant", "apres", "contenu"] {
            if obj.get(k).and_then(|v| v.as_str()).is_some() {
                obj.remove(k);
            }
        }
    }
}

fn write_scene_snapshot(path: &Path, seq: u64, events: &[Value]) {
    let payload = json!({
        "seq": seq,
        "events": events,
    });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = write_atomic(path, &bytes, false);
    }
}

impl SceneLog {
    pub fn load_for_project(project_root: &Path) -> Self {
        let path = hist_dir(project_root).join("scene.json");
        let mut log = Self {
            seq: 0,
            events: VecDeque::new(),
            persist_path: Some(path.clone()),
            save_scheduled: Arc::new(AtomicBool::new(false)),
            pending_save: Arc::new(Mutex::new(None)),
            tree_cache: None,
        };
        if let Ok(raw) = crate::config::read_json_text(&path) {
            let read = serde_json::from_str::<Value>(&raw);
            if read.is_err() {
                crate::config::set_aside_damaged(&path);
            }
            if let Ok(val) = read {
                let mut max_ev_seq = 0u64;
                if let Some(arr) = val.get("events").and_then(|v| v.as_array()) {
                    let start = arr.len().saturating_sub(SCENE_MAX);
                    for ev in &arr[start..] {
                        if ev.is_object() {
                            if let Some(s) = ev.get("seq").and_then(|v| v.as_u64()) {
                                max_ev_seq = max_ev_seq.max(s);
                            }
                            log.events.push_back(ev.clone());
                        }
                    }
                }
                let saved_seq = val.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                log.seq = saved_seq.max(max_ev_seq);
                log.enforce_budget();
            }
        }
        log
    }

    pub fn switch_project(&mut self, project_root: &Path) {
        *self = Self::load_for_project(project_root);
    }

    pub fn get_cached_tree(&self, root: &Path, ttl: Duration) -> Option<(Vec<String>, bool, String)> {
        let c = self.tree_cache.as_ref()?;
        if c.root == root && c.built_at.elapsed() < ttl {
            Some((c.rels.clone(), c.is_cut, c.entree_apercu.clone()))
        } else {
            None
        }
    }

    pub fn set_cached_tree(
        &mut self,
        root: PathBuf,
        rels: Vec<String>,
        is_cut: bool,
        entree_apercu: String,
    ) {
        self.tree_cache = Some(TreeCache {
            root,
            rels,
            is_cut,
            entree_apercu,
            built_at: Instant::now(),
        });
    }

    pub fn apply_tree_event(&mut self, ev: &Map<String, Value>) {
        let kind = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if kind == "cmd" {
            self.tree_cache = None;
            return;
        }
        if kind != "ecrit" {
            return;
        }
        let Some(cache) = self.tree_cache.as_mut() else {
            return;
        };
        let chemin = ev.get("chemin").and_then(|v| v.as_str()).unwrap_or("").trim();
        if chemin.is_empty() || is_secret_rel_path(chemin) || classify_path_zone(chemin) != "project" {
            return;
        }
        let exists = ev.get("existe").and_then(|v| v.as_bool()).unwrap_or(true);
        let is_html = {
            let low = chemin.to_ascii_lowercase();
            low.ends_with(".html") || low.ends_with(".htm")
        };
        if exists {
            if !cache.rels.iter().any(|r| r == chemin) {
                if cache.rels.len() < TREE_MAX {
                    cache.rels.push(chemin.to_string());
                    if is_html {
                        cache.entree_apercu = choose_preview_entry(&cache.rels);
                    }
                } else {
                    cache.is_cut = true;
                }
            }
        } else {
            let before = cache.rels.len();
            cache.rels.retain(|r| r != chemin);
            if cache.rels.len() != before && cache.entree_apercu == chemin {
                cache.entree_apercu = choose_preview_entry(&cache.rels);
            }
        }
    }

    fn enforce_budget(&mut self) {
        let mut total: usize = self.events.iter().map(event_text_bytes).sum();
        if total <= SCENE_TOTAL_TEXT_BUDGET {
            return;
        }
        let keep_tail = 8usize;
        let max_strip = self.events.len().saturating_sub(keep_tail);
        for i in 0..max_strip {
            if total <= SCENE_TOTAL_TEXT_BUDGET {
                break;
            }
            let sz = event_text_bytes(&self.events[i]);
            if sz > 0 {
                strip_event_text(&mut self.events[i]);
                total = total.saturating_sub(sz);
            }
        }
    }

    /// Persist `scene.json` asynchronously (debounced) so rapid MCP tool calls never block on disk I/O
    /// and trailing events arriving during the debounce window are always flushed.
    pub fn schedule_save(&self) {
        let Some(path) = self.persist_path.clone() else { return };
        let snapshot = (path, self.seq, self.events.iter().cloned().collect::<Vec<_>>());
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            *self.pending_save.lock().unwrap() = Some(snapshot);
            if self.save_scheduled.swap(true, Ordering::AcqRel) {
                return;
            }
            let flag = self.save_scheduled.clone();
            let pending = self.pending_save.clone();
            handle.spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let item = pending.lock().unwrap().take();
                    if let Some((p, seq, events)) = item {
                        let _ = tokio::task::spawn_blocking(move || {
                            write_scene_snapshot(&p, seq, &events);
                        })
                        .await;
                    }
                    flag.store(false, Ordering::Release);
                    if pending.lock().unwrap().is_some() && !flag.swap(true, Ordering::AcqRel) {
                        continue;
                    }
                    break;
                }
            });
        } else {
            write_scene_snapshot(&snapshot.0, snapshot.1, &snapshot.2);
        }
    }

    pub fn push(&mut self, mut ev: Map<String, Value>) {
        self.apply_tree_event(&ev);
        self.seq += 1;
        ev.insert("seq".into(), json!(self.seq));
        ev.insert("ts".into(), json!(Utc::now().to_rfc3339()));
        self.events.push_back(Value::Object(ev));
        while self.events.len() > SCENE_MAX {
            self.events.pop_front();
        }
        self.enforce_budget();
        self.schedule_save();
    }

    /// Events that left the ring buffer before a reader at `since_seq` could fetch them.
    pub fn lost_since(&self, since_seq: u64) -> u64 {
        match self.events.front().and_then(|e| e.get("seq")).and_then(|v| v.as_u64()) {
            Some(oldest) if since_seq > 0 => oldest.saturating_sub(since_seq + 1),
            _ => 0,
        }
    }

    pub fn since(&self, since_seq: u64, session_filter: &str) -> Vec<Value> {
        let mut out: Vec<Value> = self
            .events
            .iter()
            .filter(|e| {
                let seq = e.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                if seq <= since_seq {
                    return false;
                }
                if session_filter.is_empty() {
                    return true;
                }
                e.get("sessionId").and_then(|v| v.as_str()).unwrap_or("") == session_filter
            })
            .cloned()
            .collect();
        if since_seq == 0 && out.len() > SCENE_INIT_MAX_EVENTS {
            out = out.split_off(out.len() - SCENE_INIT_MAX_EVENTS);
        }
        out
    }
}

// ---- Native Rust Studio Diff, Windowing, Syntax Highlighting & Preview Selection ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOp {
    pub kind: char, // ' ', '-', '+'
    pub text: String,
    pub line_no: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowOp {
    Line(DiffOp),
    Skip(usize),
}

pub fn diff_lines(before: &str, after: &str) -> Vec<DiffOp> {
    let a: Vec<&str> = if before.is_empty() {
        Vec::new()
    } else {
        before.split('\n').collect()
    };
    let b: Vec<&str> = if after.is_empty() {
        Vec::new()
    } else {
        after.split('\n').collect()
    };

    let mut debut = 0usize;
    while debut < a.len() && debut < b.len() && a[debut] == b[debut] {
        debut += 1;
    }
    let mut fin = 0usize;
    while fin < a.len() - debut
        && fin < b.len() - debut
        && a[a.len() - 1 - fin] == b[b.len() - 1 - fin]
    {
        fin += 1;
    }

    let ma = &a[debut..a.len() - fin];
    let mb = &b[debut..b.len() - fin];
    let mut middle: Vec<(char, &str)> = Vec::with_capacity(ma.len() + mb.len());

    if ma.len().saturating_mul(mb.len()) <= LCS_MAX {
        let w = mb.len() + 1;
        let mut lcs = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                lcs[i * w + j] = if ma[i] == mb[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < ma.len() || j < mb.len() {
            if i < ma.len() && j < mb.len() && ma[i] == mb[j] {
                middle.push((' ', mb[j]));
                i += 1;
                j += 1;
            } else if i < ma.len()
                && (j >= mb.len() || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1])
            {
                middle.push(('-', ma[i]));
                i += 1;
            } else {
                middle.push(('+', mb[j]));
                j += 1;
            }
        }
    } else {
        for &t in ma {
            middle.push(('-', t));
        }
        for &t in mb {
            middle.push(('+', t));
        }
    }

    let mut ops = Vec::with_capacity(debut + middle.len() + fin);
    let mut n = 0usize;
    for &t in &b[..debut] {
        n += 1;
        ops.push(DiffOp {
            kind: ' ',
            text: t.to_string(),
            line_no: n,
        });
    }
    for (kind, t) in middle {
        let line_no = if kind == '-' {
            0
        } else {
            n += 1;
            n
        };
        ops.push(DiffOp {
            kind,
            text: t.to_string(),
            line_no,
        });
    }
    for &t in &b[b.len() - fin..] {
        n += 1;
        ops.push(DiffOp {
            kind: ' ',
            text: t.to_string(),
            line_no: n,
        });
    }
    ops
}

pub fn window_ops(ops: Vec<DiffOp>, around: usize) -> Vec<WindowOp> {
    let len = ops.len();
    if len == 0 {
        return Vec::new();
    }
    let mut near = vec![false; len];
    let mut any_change = false;
    for (i, op) in ops.iter().enumerate() {
        if op.kind != ' ' {
            any_change = true;
            let lo = i.saturating_sub(around);
            let hi = (i + around).min(len - 1);
            for slot in &mut near[lo..=hi] {
                *slot = true;
            }
        }
    }
    if !any_change {
        return ops
            .into_iter()
            .take(around * 2)
            .map(WindowOp::Line)
            .collect();
    }
    let mut out = Vec::new();
    let mut gap = 0usize;
    for (op, keep) in ops.into_iter().zip(near.into_iter()) {
        if keep {
            if gap > 0 {
                out.push(WindowOp::Skip(gap));
                gap = 0;
            }
            out.push(WindowOp::Line(op));
        } else {
            gap += 1;
        }
    }
    if gap > 0 {
        out.push(WindowOp::Skip(gap));
    }
    out
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn keywords_set() -> &'static HashSet<&'static str> {
    static KW: OnceLock<HashSet<&'static str>> = OnceLock::new();
    KW.get_or_init(|| {
        "function const let var local end then if else elseif for while return import from export class def async await new true false nil null None True False in of do and or not self this try catch except with yield break continue switch case match fn pub use struct impl type interface enum extends implements static readonly private public protected mut ref where trait mod crate super unsafe extern move loop"
            .split(' ')
            .collect()
    })
}

fn html_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(<!--[\s\S]*?(?:-->|$)|</?[A-Za-z][\w:-]*|/?>|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|\b[A-Za-z_:][\w:-]*=)"#).unwrap()
    })
}

fn css_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(/\*[\s\S]*?(?:\*/|$)|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|#[0-9a-fA-F]{3,8}\b|--[\w-]+|\b\d[\d._]*(?:px|em|rem|%|vh|vw|s|ms|deg|fr)?\b|[A-Za-z-]+\s*:|@[A-Za-z-]+)"#).unwrap()
    })
}

fn json_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"("(?:[^"\\]|\\.)*"|\b(?:true|false|null)\b|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b)"#).unwrap()
    })
}

fn code_regex(comment: &str) -> &'static Regex {
    static RE_SLASH: OnceLock<Regex> = OnceLock::new();
    static RE_DASH: OnceLock<Regex> = OnceLock::new();
    static RE_HASH: OnceLock<Regex> = OnceLock::new();
    static RE_SEMI: OnceLock<Regex> = OnceLock::new();
    match comment {
        "--" => RE_DASH.get_or_init(|| {
            Regex::new(r#"(--.*$|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|`[^`]*`?|\b\d[\d._]*\b|[A-Za-z_]\w*)"#).unwrap()
        }),
        "#" => RE_HASH.get_or_init(|| {
            Regex::new(r#"(#.*$|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|`[^`]*`?|\b\d[\d._]*\b|[A-Za-z_]\w*)"#).unwrap()
        }),
        ";" => RE_SEMI.get_or_init(|| {
            Regex::new(r#"(;.*$|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|`[^`]*`?|\b\d[\d._]*\b|[A-Za-z_]\w*)"#).unwrap()
        }),
        _ => RE_SLASH.get_or_init(|| {
            Regex::new(r#"(//.*$|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|`[^`]*`?|\b\d[\d._]*\b|[A-Za-z_]\w*)"#).unwrap()
        }),
    }
}

pub fn highlight_line(line: &str, ext: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    if line.len() > HIGHLIGHT_MAX_LINE {
        return escape_html(line);
    }
    let ext_low = ext.to_ascii_lowercase();
    let mut out = String::with_capacity(line.len() + 32);
    let mut pos = 0usize;

    match ext_low.as_str() {
        "html" | "htm" | "xml" | "svg" => {
            for m in html_regex().find_iter(line) {
                out.push_str(&escape_html(&line[pos..m.start()]));
                let s = m.as_str();
                if s.ends_with('=') && !s.starts_with('<') && !s.starts_with('"') && !s.starts_with('\'') {
                    let attr = &s[..s.len() - 1];
                    out.push_str("<span class=\"n\">");
                    out.push_str(&escape_html(attr));
                    out.push_str("</span>=");
                } else {
                    let cls = if s.starts_with("<!--") {
                        "c"
                    } else if s.starts_with('<') || s.ends_with('>') {
                        "k"
                    } else if s.starts_with('"') || s.starts_with('\'') {
                        "s"
                    } else {
                        "n"
                    };
                    out.push_str("<span class=\"");
                    out.push_str(cls);
                    out.push_str("\">");
                    out.push_str(&escape_html(s));
                    out.push_str("</span>");
                }
                pos = m.end();
            }
        }
        "css" | "scss" => {
            for m in css_regex().find_iter(line) {
                out.push_str(&escape_html(&line[pos..m.start()]));
                let s = m.as_str();
                if s.ends_with(':') && !s.starts_with("/*") && !s.starts_with('"') && !s.starts_with('\'') {
                    let prop = &s[..s.len() - 1];
                    out.push_str("<span class=\"k\">");
                    out.push_str(&escape_html(prop));
                    out.push_str("</span>:");
                } else {
                    let cls = if s.starts_with("/*") {
                        "c"
                    } else if s.starts_with('"') || s.starts_with('\'') {
                        "s"
                    } else if s.starts_with('#')
                        || s.as_bytes().first().is_some_and(|b| b.is_ascii_digit())
                    {
                        "n"
                    } else {
                        "k"
                    };
                    out.push_str("<span class=\"");
                    out.push_str(cls);
                    out.push_str("\">");
                    out.push_str(&escape_html(s));
                    out.push_str("</span>");
                }
                pos = m.end();
            }
        }
        "json" => {
            let bytes = line.as_bytes();
            for m in json_regex().find_iter(line) {
                out.push_str(&escape_html(&line[pos..m.start()]));
                let s = m.as_str();
                let cls = if s.starts_with('"') {
                    let rest = &bytes[m.end()..];
                    let mut idx = 0;
                    while idx < rest.len() && (rest[idx] == b' ' || rest[idx] == b'\t') {
                        idx += 1;
                    }
                    if idx < rest.len() && rest[idx] == b':' {
                        "k"
                    } else {
                        "s"
                    }
                } else if s.starts_with('-')
                    || s.as_bytes().first().is_some_and(|b| b.is_ascii_digit())
                {
                    "n"
                } else {
                    "k"
                };
                out.push_str("<span class=\"");
                out.push_str(cls);
                out.push_str("\">");
                out.push_str(&escape_html(s));
                out.push_str("</span>");
                pos = m.end();
            }
        }
        _ => {
            let comment = match ext_low.as_str() {
                "lua" | "luau" | "sql" | "hs" => "--",
                "py" | "sh" | "ps1" | "psm1" | "rb" | "yml" | "yaml" | "toml" | "r" => "#",
                "ini" => ";",
                _ => "//",
            };
            let kw = keywords_set();
            for m in code_regex(comment).find_iter(line) {
                out.push_str(&escape_html(&line[pos..m.start()]));
                let s = m.as_str();
                let first = s.as_bytes().first().copied().unwrap_or(0);
                let cls = if first == b'"' || first == b'\'' || first == b'`' {
                    "s"
                } else if first.is_ascii_digit() {
                    "n"
                } else if first.is_ascii_alphabetic() || first == b'_' {
                    if kw.contains(s) { "k" } else { "" }
                } else {
                    "c"
                };
                if cls.is_empty() {
                    out.push_str(&escape_html(s));
                } else {
                    out.push_str("<span class=\"");
                    out.push_str(cls);
                    out.push_str("\">");
                    out.push_str(&escape_html(s));
                    out.push_str("</span>");
                }
                pos = m.end();
            }
        }
    }

    out.push_str(&escape_html(&line[pos..]));
    out
}

const INTRA_TOKEN_DP_MAX: usize = 2_400;
const INTRA_PAIR_BLOCK_MAX: usize = 40;

fn tokenize_intra(s: &str) -> Vec<(&str, usize, usize)> {
    let mut out = Vec::new();
    let mut iter = s.char_indices().peekable();
    let mut char_idx = 0usize;
    let classify = |c: char| -> u8 {
        if c.is_ascii_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    while let Some(&(byte_start, first_ch)) = iter.peek() {
        let cls = classify(first_ch);
        let tok_char_start = char_idx;
        let mut byte_end = byte_start;
        while let Some(&(b, ch)) = iter.peek() {
            if classify(ch) != cls {
                break;
            }
            byte_end = b + ch.len_utf8();
            char_idx += 1;
            iter.next();
        }
        out.push((&s[byte_start..byte_end], tok_char_start, char_idx));
    }
    out
}

fn merge_char_ranges(ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if s >= e {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

/// Computes changed character-index spans `[start, end)` between a removed line and an added line.
/// Matches `interface/scene-logique.js` (`diffIntraLigne`) while running natively in Rust.
pub fn diff_intra_line(before: &str, after: &str) -> (Vec<(usize, usize)>, Vec<(usize, usize)>) {
    if before.is_empty() || after.is_empty() || before == after {
        return (Vec::new(), Vec::new());
    }
    let a_chars = before.chars().count();
    let b_chars = after.chars().count();
    if a_chars > HIGHLIGHT_MAX_LINE || b_chars > HIGHLIGHT_MAX_LINE {
        return (Vec::new(), Vec::new());
    }
    let max_len = a_chars.max(b_chars);
    let ta = tokenize_intra(before);
    let tb = tokenize_intra(after);
    let (del, add) = if ta.len().saturating_mul(tb.len()) <= INTRA_TOKEN_DP_MAX {
        let n = ta.len();
        let m = tb.len();
        let w = m + 1;
        let mut dp = vec![0u16; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if ta[i].0 == tb[j].0 {
                    dp[(i + 1) * w + j + 1].saturating_add(1)
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                };
            }
        }
        let mut del_raw = Vec::new();
        let mut add_raw = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < n || j < m {
            if i < n && j < m && ta[i].0 == tb[j].0 {
                i += 1;
                j += 1;
            } else if i < n && (j >= m || dp[(i + 1) * w + j] >= dp[i * w + j + 1]) {
                del_raw.push((ta[i].1, ta[i].2));
                i += 1;
            } else {
                add_raw.push((tb[j].1, tb[j].2));
                j += 1;
            }
        }
        (merge_char_ranges(del_raw), merge_char_ranges(add_raw))
    } else {
        let ca: Vec<char> = before.chars().collect();
        let cb: Vec<char> = after.chars().collect();
        let mut p = 0usize;
        while p < ca.len() && p < cb.len() && ca[p] == cb[p] {
            p += 1;
        }
        let mut s = 0usize;
        while s < ca.len() - p && s < cb.len() - p && ca[ca.len() - 1 - s] == cb[cb.len() - 1 - s] {
            s += 1;
        }
        let mut del_raw = Vec::new();
        let mut add_raw = Vec::new();
        if p < ca.len() - s {
            del_raw.push((p, ca.len() - s));
        }
        if p < cb.len() - s {
            add_raw.push((p, cb.len() - s));
        }
        (del_raw, add_raw)
    };

    let del_len: usize = del.iter().map(|(s, e)| e - s).sum();
    let add_len: usize = add.iter().map(|(s, e)| e - s).sum();
    let common = a_chars.saturating_sub(del_len).min(b_chars.saturating_sub(add_len));
    if common * 4 < max_len {
        return (Vec::new(), Vec::new());
    }
    (del, add)
}

/// Wraps logical character ranges `[start, end)` inside syntax-highlighted HTML without breaking
/// HTML tags or entities.
pub fn mark_html_ranges(html: &str, ranges: &[(usize, usize)], cls: &str) -> String {
    if html.is_empty() || ranges.is_empty() || cls.is_empty() {
        return html.to_string();
    }
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() + ranges.len() * (cls.len() + 24));
    let mut i = 0usize;
    let mut pos = 0usize;
    let mut r_idx = 0usize;
    let mut in_mark = false;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(rel_end) = html[i..].find('>') else {
                out.push_str(&html[i..]);
                break;
            };
            let end_tag = i + rel_end;
            let was_marked = in_mark;
            if was_marked {
                out.push_str("</span>");
                in_mark = false;
            }
            out.push_str(&html[i..=end_tag]);
            i = end_tag + 1;
            if was_marked && r_idx < ranges.len() && pos >= ranges[r_idx].0 && pos < ranges[r_idx].1 {
                out.push_str("<span class=\"");
                out.push_str(cls);
                out.push_str("\">");
                in_mark = true;
            }
            continue;
        }
        while r_idx < ranges.len() && pos >= ranges[r_idx].1 {
            if in_mark {
                out.push_str("</span>");
                in_mark = false;
            }
            r_idx += 1;
        }
        let active = r_idx < ranges.len() && pos >= ranges[r_idx].0 && pos < ranges[r_idx].1;
        if active && !in_mark {
            out.push_str("<span class=\"");
            out.push_str(cls);
            out.push_str("\">");
            in_mark = true;
        } else if !active && in_mark {
            out.push_str("</span>");
            in_mark = false;
        }

        if bytes[i] == b'&' {
            if let Some(rel_semi) = html[i + 1..].find(';') {
                if rel_semi < 8 {
                    let end_ent = i + 1 + rel_semi;
                    out.push_str(&html[i..=end_ent]);
                    i = end_ent + 1;
                    pos += 1;
                    continue;
                }
            }
        }
        if let Some(ch) = html[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
            pos += 1;
        } else {
            break;
        }
    }
    if in_mark {
        out.push_str("</span>");
    }
    out
}

fn enrich_pre_ops_intra(ops_json: &mut [Value]) {
    let len = ops_json.len();
    let mut i = 0usize;
    while i < len {
        if ops_json[i].get("t").and_then(|v| v.as_str()) != Some("-") {
            i += 1;
            continue;
        }
        let rem_start = i;
        while i < len && ops_json[i].get("t").and_then(|v| v.as_str()) == Some("-") {
            i += 1;
        }
        let rem_end = i;
        let add_start = i;
        while i < len && ops_json[i].get("t").and_then(|v| v.as_str()) == Some("+") {
            i += 1;
        }
        let add_end = i;
        let pairs = INTRA_PAIR_BLOCK_MAX.min(rem_end - rem_start).min(add_end - add_start);
        for k in 0..pairs {
            let r_idx = rem_start + k;
            let a_idx = add_start + k;
            let (rem_x, rem_h) = {
                let obj = &ops_json[r_idx];
                (
                    obj.get("x").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    obj.get("h").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            };
            let (add_x, add_h) = {
                let obj = &ops_json[a_idx];
                (
                    obj.get("x").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    obj.get("h").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            };
            if rem_x.is_empty() || add_x.is_empty() {
                continue;
            }
            let (del_ranges, add_ranges) = diff_intra_line(&rem_x, &add_x);
            if !del_ranges.is_empty() {
                let marked = mark_html_ranges(&rem_h, &del_ranges, "diff-seg-del");
                if let Some(m) = ops_json[r_idx].as_object_mut() {
                    m.insert("hm".into(), json!(marked));
                }
            }
            if !add_ranges.is_empty() {
                let marked = mark_html_ranges(&add_h, &add_ranges, "diff-seg-add");
                if let Some(m) = ops_json[a_idx].as_object_mut() {
                    m.insert("hm".into(), json!(marked));
                }
            }
        }
    }
}

/// Entry page for site preview: shallowest `.html`/`.htm`, preferring `index.html`; empty if none.
pub fn choose_preview_entry(files: &[String]) -> String {
    let mut pages: Vec<&String> = files
        .iter()
        .filter(|c| {
            let low = c.to_ascii_lowercase();
            (low.ends_with(".html") || low.ends_with(".htm"))
                && !low.contains("/node_modules/")
                && !low.starts_with("node_modules/")
                && !low.contains("/.git/")
                && !low.starts_with(".git/")
        })
        .collect();
    pages.sort_by(|a, b| {
        let depth_a = a.split('/').count();
        let depth_b = b.split('/').count();
        let idx_a = if a.to_ascii_lowercase().ends_with("/index.html")
            || a.to_ascii_lowercase().ends_with("/index.htm")
            || a.eq_ignore_ascii_case("index.html")
            || a.eq_ignore_ascii_case("index.htm")
        {
            0u8
        } else {
            1u8
        };
        let idx_b = if b.to_ascii_lowercase().ends_with("/index.html")
            || b.to_ascii_lowercase().ends_with("/index.htm")
            || b.eq_ignore_ascii_case("index.html")
            || b.eq_ignore_ascii_case("index.htm")
        {
            0u8
        } else {
            1u8
        };
        depth_a.cmp(&depth_b).then(idx_a.cmp(&idx_b)).then(a.cmp(b))
    });
    pages.first().map(|s| (*s).clone()).unwrap_or_default()
}

/// Classifies a display path into its spatial zone: "project", "shared" (@folder), or "host" (outside project).
pub fn classify_path_zone(shown: &str) -> &'static str {
    let s = shown.trim();
    if s.starts_with('@') {
        return "shared";
    }
    let b = s.as_bytes();
    if s.starts_with('/')
        || s.starts_with("//")
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
    {
        return "host";
    }
    "project"
}

/// Detects a non-zero exit code prefix (`Exit code: N`) in command output.
pub fn parse_exit_code(text: &str) -> Option<i32> {
    let first = text.lines().next()?.trim();
    let rest = first.strip_prefix("Exit code:")?.trim();
    rest.parse::<i32>().ok()
}

/// Detects a local HTTP dev server URL (`http://localhost:...` or `http://127.0.0.1:...`) in shell output.
pub fn detect_local_server_url(text: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"https?://(?:127\.0\.0\.1|localhost|0\.0\.0\.0|\[::1\]):(\d{2,5})(?:/[^\s"'<>)\]]*)?"#).unwrap()
    });
    if let Some(m) = re.find_iter(text).next() {
        let raw = m.as_str().trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':'));
        let normalized = raw
            .replace("http://0.0.0.0:", "http://127.0.0.1:")
            .replace("https://0.0.0.0:", "https://127.0.0.1:");
        return Some(normalized);
    }
    None
}

/// Extracts `(filename, dims)` from a saved capture marker `[image ..., saved: .../file.png]`.
pub fn extract_capture_meta(text: &str) -> Option<(String, String)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"\[image\s+[^\],\s]+(?:\s+(\d+x\d+))?,\s*\d+\s*bytes,\s*saved:\s*([^\]]+)\]"#).unwrap()
    });
    let caps = re.captures(text)?;
    let dims = caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
    let saved_raw = caps.get(2)?.as_str().trim();
    let fname = Path::new(saved_raw).file_name()?.to_string_lossy().into_owned();
    if fname.is_empty() {
        None
    } else {
        Some((fname, dims))
    }
}

/// Validates and resolves a capture filename inside `capture_root` (no traversal).
pub fn resolve_capture_file(capture_root: &Path, name: &str) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 160
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return None;
    }
    let ext = trimmed.rsplit('.').next()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
        return None;
    }
    let full = capture_root.join(trimmed);
    if full.is_file() {
        Some(full)
    } else {
        None
    }
}

/// Returns the most recently modified capture files in `capture_root`.
pub fn list_recent_captures(capture_root: &Path, limit: usize) -> Vec<Value> {
    let Ok(rd) = fs::read_dir(capture_root) else {
        return Vec::new();
    };
    let mut items: Vec<(std::time::SystemTime, String, u64)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
            continue;
        };
        let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            items.push((mtime, name, meta.len()));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items
        .into_iter()
        .take(limit)
        .map(|(_, name, size)| json!({ "name": name, "size": size }))
        .collect()
}

pub fn image_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

/// Pre-computes diff, windowing, stats, and syntax-highlighted HTML in Rust for Studio (`pre=1`),
/// eliminating heavy JS LCS/regex work and shrinking WebView2 heap pressure.
pub fn pre_render_event(ev: &Value, context: usize) -> Value {
    let Some(obj) = ev.as_object() else {
        return ev.clone();
    };
    let kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let chemin = obj.get("chemin").and_then(|v| v.as_str()).unwrap_or("");
    let ext = chemin.rsplit('.').next().unwrap_or("");

    match kind {
        "ecrit" => {
            let avant = obj.get("avant").and_then(|v| v.as_str());
            let apres = obj.get("apres").and_then(|v| v.as_str());
            let mut out = Map::new();
            for k in ["seq", "ts", "type", "outil", "chemin", "zone", "existe", "erreur", "changeId", "sessionId"] {
                if let Some(v) = obj.get(k) {
                    out.insert(k.into(), v.clone());
                }
            }
            if avant.is_none() && apres.is_none() {
                out.insert("avant".into(), Value::Null);
                out.insert("apres".into(), Value::Null);
                out.insert("plus".into(), json!(0));
                out.insert("moins".into(), json!(0));
                return Value::Object(out);
            }
            let av_s = avant.unwrap_or("");
            let ap_s = apres.unwrap_or("");
            let diff = diff_lines(av_s, ap_s);
            let plus = diff.iter().filter(|o| o.kind == '+').count();
            let moins = diff.iter().filter(|o| o.kind == '-').count();
            let win = window_ops(diff, context);
            let mut ops_json: Vec<Value> = win
                .into_iter()
                .map(|w| match w {
                    WindowOp::Skip(s) => json!({ "t": "…", "s": s }),
                    WindowOp::Line(op) => {
                        let h = highlight_line(&op.text, ext);
                        if op.kind == '+' {
                            json!({ "t": "+", "n": op.line_no, "x": op.text, "h": h })
                        } else if op.kind == '-' {
                            json!({ "t": "-", "n": 0, "x": op.text, "h": h })
                        } else {
                            json!({ "t": " ", "n": op.line_no, "h": h })
                        }
                    }
                })
                .collect();
            enrich_pre_ops_intra(&mut ops_json);

            out.insert("ops".into(), Value::Array(ops_json));
            out.insert("intra".into(), json!(true));
            out.insert("plus".into(), json!(plus));
            out.insert("moins".into(), json!(moins));
            out.insert("estNeuf".into(), json!(avant.is_none()));
            // Omit `avant` completely in pre-rendered mode; keep `apres` only when small.
            if let Some(s) = apres {
                if s.len() <= PRE_RAW_KEEP_MAX {
                    out.insert("apres".into(), json!(s));
                } else {
                    out.insert("tronque".into(), json!(true));
                }
            }
            Value::Object(out)
        }
        "lu" => {
            let mut out = Map::new();
            for k in [
                "seq", "ts", "type", "outil", "chemin", "zone", "ok", "debut", "fin", "motif",
                "isDir", "entrees", "sessionId",
            ] {
                if let Some(v) = obj.get(k) {
                    out.insert(k.into(), v.clone());
                }
            }
            if let Some(txt) = obj.get("contenu").and_then(|v| v.as_str()) {
                let lines: Vec<&str> = if txt.is_empty() {
                    Vec::new()
                } else {
                    txt.split('\n').collect()
                };
                let total_lines = lines.len();
                let rendered: Vec<String> = lines
                    .iter()
                    .take(PRE_READ_MAX_LINES)
                    .map(|l| highlight_line(l, ext))
                    .collect();
                out.insert("lignesHtml".into(), json!(rendered));
                out.insert("totalLignes".into(), json!(total_lines));
                if txt.len() <= PRE_RAW_KEEP_MAX {
                    out.insert("contenu".into(), json!(txt));
                } else {
                    out.insert("tronque".into(), json!(true));
                }
            }
            Value::Object(out)
        }
        _ => ev.clone(),
    }
}

pub fn read_scene_text(
    project_root: &Path,
    read_only_folders: &HashMap<String, PathBuf>,
    abs: &Path,
) -> (Option<String>, String) {
    let rel = rel_of(project_root, read_only_folders, abs);
    if is_secret_rel_path(&rel) {
        return (None, String::new());
    }
    let meta = match fs::metadata(abs) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, String::new()),
        Err(e) => return (None, e.to_string()),
    };
    if !meta.is_file() || meta.len() > SCENE_TEXT_MAX {
        return (None, String::new());
    }
    match fs::read(abs) {
        Ok(buf) => {
            if buf.contains(&0) {
                (None, String::new())
            } else {
                (Some(String::from_utf8_lossy(&buf).into_owned()), String::new())
            }
        }
        Err(e) => (None, e.to_string()),
    }
}

pub fn read_scene_file_window(
    project_root: &Path,
    read_only_folders: &HashMap<String, PathBuf>,
    abs: &Path,
    offset: usize,
    limit: usize,
    include_raw: bool,
) -> Value {
    let rel = rel_of(project_root, read_only_folders, abs);
    if is_secret_rel_path(&rel) {
        return json!({ "ok": false, "texte": null, "raison": "secret", "existe": abs.exists() });
    }
    let meta = match fs::metadata(abs) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return json!({ "ok": false, "texte": null, "raison": "missing", "existe": false });
        }
        Err(e) => {
            return json!({ "ok": false, "texte": null, "raison": "error", "erreur": e.to_string(), "existe": false });
        }
    };
    if meta.is_dir() {
        return json!({ "ok": false, "texte": null, "raison": "dir", "existe": true });
    }
    if !meta.is_file() {
        return json!({ "ok": false, "texte": null, "raison": "binary", "taille": meta.len(), "existe": true });
    }
    let size = meta.len();
    let mut file = match fs::File::open(abs) {
        Ok(f) => f,
        Err(e) => {
            return json!({ "ok": false, "texte": null, "raison": "error", "erreur": e.to_string(), "existe": true });
        }
    };
    let mut probe = [0u8; 8192];
    let probe_n = match file.read(&mut probe) {
        Ok(n) => n,
        Err(e) => {
            return json!({ "ok": false, "texte": null, "raison": "error", "erreur": e.to_string(), "existe": true });
        }
    };
    if probe[..probe_n].contains(&0) {
        let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("");
        if let Some(mime) = image_mime_for_ext(ext) {
            return json!({
                "ok": false,
                "texte": null,
                "raison": "binary",
                "isImage": true,
                "mime": mime,
                "taille": size,
                "existe": true
            });
        }
        return json!({ "ok": false, "texte": null, "raison": "binary", "taille": size, "existe": true });
    }
    if let Err(e) = file.seek(SeekFrom::Start(0)) {
        return json!({ "ok": false, "texte": null, "raison": "error", "erreur": e.to_string(), "existe": true });
    }

    let start_line = offset.max(1);
    let capped_limit = limit.clamp(1, SCENE_FILE_MAX_LIMIT);
    let end_line = start_line.saturating_add(capped_limit).saturating_sub(1);
    let count_all = size <= SCENE_FILE_COUNT_MAX_BYTES;
    let ext = rel.rsplit('.').next().unwrap_or("");

    let mut reader = BufReader::new(file);
    let mut buf = Vec::with_capacity(256);
    let mut rendered: Vec<String> = Vec::with_capacity(capped_limit.min(512));
    let mut line_no: usize = 0;
    let mut has_more = false;

    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                line_no += 1;
                if line_no >= start_line && line_no <= end_line {
                    if buf.ends_with(b"\n") {
                        buf.pop();
                    }
                    if buf.ends_with(b"\r") {
                        buf.pop();
                    }
                    let line_str = String::from_utf8_lossy(&buf);
                    rendered.push(highlight_line(&line_str, ext));
                } else if line_no > end_line {
                    has_more = true;
                    if !count_all {
                        break;
                    }
                }
            }
            Err(e) => {
                return json!({ "ok": false, "texte": null, "raison": "error", "erreur": e.to_string(), "existe": true });
            }
        }
    }

    let total_lines: Option<usize> = if count_all {
        has_more = end_line < line_no;
        Some(line_no)
    } else if has_more {
        None
    } else {
        Some(line_no)
    };
    let actual_fin = if rendered.is_empty() {
        start_line.saturating_sub(1)
    } else {
        start_line + rendered.len() - 1
    };
    let has_prev = start_line > 1;

    let texte: Option<String> = if (include_raw && size <= SCENE_FILE_RAW_MAX_BYTES)
        || (!include_raw && start_line == 1 && !has_more && size <= PRE_RAW_KEEP_MAX as u64)
    {
        fs::read(abs)
            .ok()
            .filter(|b| !b.contains(&0))
            // Only text that can be saved back as it was: a lossy copy would replace every accent.
            .and_then(|b| String::from_utf8(b).ok())
    } else {
        None
    };

    let mut out = Map::new();
    out.insert("ok".into(), json!(true));
    out.insert("lignesHtml".into(), json!(rendered));
    out.insert("debut".into(), json!(start_line));
    out.insert("fin".into(), json!(actual_fin));
    out.insert("totalLignes".into(), json!(total_lines));
    out.insert("hasPrev".into(), json!(has_prev));
    out.insert("hasMore".into(), json!(has_more));
    out.insert("taille".into(), json!(size));
    out.insert("existe".into(), json!(true));
    if let Some(t) = texte {
        out.insert("hash".into(), json!(crate::security::sha256_hex(&t)));
        out.insert("texte".into(), json!(t));
    }
    Value::Object(out)
}

/// Lists project files honoring `.gitignore`, skipping `.git` and `node_modules`, with a time budget.
pub fn list_project_files(root: &Path, budget: Duration) -> (Vec<PathBuf>, bool) {
    let deadline = Instant::now() + budget;
    let mut files = Vec::new();
    let mut cut = false;
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git"
                    | "node_modules"
                    | ".venv"
                    | "venv"
                    | "__pycache__"
                    | "target"
                    | ".rebound-worktrees"
            )
        })
        .build();

    for entry in walker {
        if Instant::now() > deadline || files.len() >= TREE_MAX + 1 {
            cut = true;
            break;
        }
        if let Ok(ent) = entry {
            if ent.file_type().is_some_and(|ft| ft.is_file()) {
                files.push(ent.into_path());
            }
        }
    }
    (files, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_since_counts_events_evicted_before_the_reader_caught_up() {
        let mut log = SceneLog::default();
        for _ in 0..(SCENE_MAX + 5) {
            log.push(Map::new());
        }
        // Seqs 1..=5 were evicted; a reader that saw seq 2 missed 3, 4 and 5.
        assert_eq!(log.lost_since(2), 3);
        assert_eq!(log.lost_since(5), 0);
        assert_eq!(log.lost_since(log.seq), 0);
        // A first read is a fresh view, not a gap.
        assert_eq!(log.lost_since(0), 0);
    }

    #[test]
    fn diff_and_window_match_js_semantics() {
        let ops = diff_lines("a\nb\nc", "a\nX\nc");
        let sig: Vec<String> = ops.iter().map(|o| format!("{}{}", o.kind, o.line_no)).collect();
        assert_eq!(sig.join(","), " 1,-0,+2, 3");

        let before: String = (0..200).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let after = before.replace("l100", "CHANGE");
        let win = window_ops(diff_lines(&before, &after), 3);
        assert!(matches!(win.first(), Some(WindowOp::Skip(97))));
        assert!(matches!(win.last(), Some(WindowOp::Skip(96))));

        let pre = pre_render_event(
            &json!({
                "type": "ecrit",
                "chemin": "demo.js",
                "avant": "const speed = 16;\n",
                "apres": "const speed = 24;\n",
                "existe": true
            }),
            3,
        );
        let pre_ops = pre["ops"].as_array().unwrap();
        let rem = pre_ops.iter().find(|o| o["t"] == "-").unwrap();
        let add = pre_ops.iter().find(|o| o["t"] == "+").unwrap();
        assert_eq!(pre["intra"], json!(true));
        assert_eq!(rem["x"], "const speed = 16;");
        assert_eq!(add["x"], "const speed = 24;");
        assert!(rem["hm"].as_str().unwrap().contains(r#"<span class="diff-seg-del">16</span>"#));
        assert!(add["hm"].as_str().unwrap().contains(r#"<span class="diff-seg-add">24</span>"#));
        assert!(!rem["h"].as_str().unwrap().contains("diff-seg-del"));
        assert!(!add["h"].as_str().unwrap().contains("diff-seg-add"));
    }

    #[test]
    fn diff_intra_line_and_mark_html_ranges_preserve_entities_and_utf8() {
        let before = "const label = \"caf\u{00E9} <1>\";";
        let after = "const label = \"caf\u{00E9} <2>\";";
        let (del, add) = diff_intra_line(before, after);
        assert_eq!(del.len(), 1);
        assert_eq!(add.len(), 1);
        let h_before = highlight_line(before, "js");
        let h_after = highlight_line(after, "js");
        let m_del = mark_html_ranges(&h_before, &del, "diff-seg-del");
        let m_add = mark_html_ranges(&h_after, &add, "diff-seg-add");
        assert!(m_del.contains(r#"<span class="diff-seg-del">1</span>"#), "got: {m_del}");
        assert!(m_add.contains(r#"<span class="diff-seg-add">2</span>"#), "got: {m_add}");
        assert!(m_del.contains("&lt;") && m_add.contains("&lt;"));

        // Completely unrelated lines skip noisy full-line marking (< 25% common)
        let (d_none, a_none) = diff_intra_line("alpha()", "zzzzzzzzzzzz()");
        assert!(d_none.is_empty() && a_none.is_empty());
    }

    #[test]
    fn highlight_escapes_html_and_caps_minified() {
        let h = highlight_line(r#"const x = "<img onerror=1>" + 42 // note"#, "js");
        assert!(!h.contains("<img"));
        assert!(h.contains(r#"<span class="k">const</span>"#));
        assert!(h.contains(r#"<span class="n">42</span>"#));
        assert!(h.contains(r#"<span class="c">// note</span>"#));

        let big = "a".repeat(HIGHLIGHT_MAX_LINE + 50);
        let hb = highlight_line(&big, "js");
        assert_eq!(hb.len(), big.len());
    }

    #[test]
    fn choose_preview_picks_shallowest_index() {
        let list: Vec<String> = vec![
            "docs/a.html".into(),
            "web/index.html".into(),
            "b.html".into(),
            "node_modules/x/index.html".into(),
        ];
        assert_eq!(choose_preview_entry(&list), "b.html");
        let list2: Vec<String> = vec!["a/z.html".into(), "a/index.html".into()];
        assert_eq!(choose_preview_entry(&list2), "a/index.html");
    }

    #[test]
    fn read_scene_file_window_chunks_large_and_classifies_reasons() {
        let dir = std::env::temp_dir().join(format!("rebound-scene-win-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let ro = HashMap::new();

        // Large text file (> SCENE_TEXT_MAX = 200 KiB)
        let big = dir.join("big.js");
        let content: String = (1..=3500)
            .map(|i| format!("const line_{i} = \"{}\";", "x".repeat(70)))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(content.len() as u64 > SCENE_TEXT_MAX);
        fs::write(&big, &content).unwrap();

        let w1 = read_scene_file_window(&dir, &ro, &big, 1, 200, false);
        assert_eq!(w1["ok"], true);
        assert_eq!(w1["debut"], 1);
        assert_eq!(w1["fin"], 200);
        assert_eq!(w1["totalLignes"], 3500);
        assert_eq!(w1["hasPrev"], false);
        assert_eq!(w1["hasMore"], true);
        assert_eq!(w1["lignesHtml"].as_array().unwrap().len(), 200);
        assert!(w1.get("texte").is_none());

        let w2 = read_scene_file_window(&dir, &ro, &big, 3401, 200, false);
        assert_eq!(w2["ok"], true);
        assert_eq!(w2["debut"], 3401);
        assert_eq!(w2["fin"], 3500);
        assert_eq!(w2["hasPrev"], true);
        assert_eq!(w2["hasMore"], false);
        assert_eq!(w2["lignesHtml"].as_array().unwrap().len(), 100);

        // Binary file
        let bin = dir.join("img.bin");
        fs::write(&bin, [0x89u8, 0x50, 0x4e, 0x47, 0x00, 0x01]).unwrap();
        let wb = read_scene_file_window(&dir, &ro, &bin, 1, 100, false);
        assert_eq!(wb["ok"], false);
        assert_eq!(wb["raison"], "binary");

        // Secret file
        let sec = dir.join(".env");
        fs::write(&sec, "SECRET=123\n").unwrap();
        let ws = read_scene_file_window(&dir, &ro, &sec, 1, 100, false);
        assert_eq!(ws["ok"], false);
        assert_eq!(ws["raison"], "secret");

        // Directory
        let wd = read_scene_file_window(&dir, &ro, &dir, 1, 100, false);
        assert_eq!(wd["ok"], false);
        assert_eq!(wd["raison"], "dir");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn schedule_save_flushes_trailing_events_within_debounce_window() {
        let dir = std::env::temp_dir().join(format!("rebound-scene-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("scene.json");
        let mut log = SceneLog {
            persist_path: Some(path.clone()),
            ..Default::default()
        };
        for i in 1..=5 {
            let mut ev = Map::new();
            ev.insert("type".into(), json!("lu"));
            ev.insert("chemin".into(), json!(format!("f{i}.txt")));
            log.push(ev);
        }
        tokio::time::sleep(Duration::from_millis(550)).await;
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["seq"], 5);
        assert_eq!(saved["events"].as_array().unwrap().len(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zone_exit_code_dev_url_and_capture_helpers() {
        assert_eq!(classify_path_zone("src/main.rs"), "project");
        assert_eq!(classify_path_zone("@docs/readme.md"), "shared");
        assert_eq!(classify_path_zone("X:/work/notes.txt"), "host");
        assert_eq!(classify_path_zone("/etc/hosts"), "host");

        assert_eq!(parse_exit_code("Exit code: 1\n\nerror"), Some(1));
        assert_eq!(parse_exit_code("Exit code: 0\n\nok"), Some(0));
        assert_eq!(parse_exit_code("Started job-1"), None);

        assert_eq!(
            detect_local_server_url("Local: http://localhost:5173/app ready"),
            Some("http://localhost:5173/app".to_string())
        );
        assert_eq!(
            detect_local_server_url("Listening on http://0.0.0.0:3000."),
            Some("http://127.0.0.1:3000".to_string())
        );

        let cap_txt = "[image image/png 1280x720, 42000 bytes, saved: /tmp/captures/cua_123.png]";
        assert_eq!(
            extract_capture_meta(cap_txt),
            Some(("cua_123.png".to_string(), "1280x720".to_string()))
        );

        let dir = std::env::temp_dir().join(format!("rebound-cap-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("shot_1.png");
        fs::write(&p, b"\x89PNG").unwrap();
        assert!(resolve_capture_file(&dir, "shot_1.png").is_some());
        assert!(resolve_capture_file(&dir, "../shot_1.png").is_none());
        assert!(resolve_capture_file(&dir, "shot_1.txt").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_tree_cache_updates_on_writes_and_invalidates_on_cmd() {
        let root = PathBuf::from("demo-root");
        let mut log = SceneLog::default();
        log.set_cached_tree(
            root.clone(),
            vec!["src/main.rs".into(), "index.html".into()],
            false,
            "index.html".into(),
        );
        let hit = log.get_cached_tree(&root, TREE_CACHE_TTL).unwrap();
        assert_eq!(hit.0.len(), 2);
        assert_eq!(hit.2, "index.html");

        // Adding a new project file updates cache incrementally without re-walking disk
        let mut ev_add = Map::new();
        ev_add.insert("type".into(), json!("ecrit"));
        ev_add.insert("chemin".into(), json!("src/new.rs"));
        ev_add.insert("existe".into(), json!(true));
        log.push(ev_add);
        let hit2 = log.get_cached_tree(&root, TREE_CACHE_TTL).unwrap();
        assert!(hit2.0.iter().any(|p| p == "src/new.rs"));

        // Deleting index.html removes it and clears entree_apercu
        let mut ev_del = Map::new();
        ev_del.insert("type".into(), json!("ecrit"));
        ev_del.insert("chemin".into(), json!("index.html"));
        ev_del.insert("existe".into(), json!(false));
        log.push(ev_del);
        let hit3 = log.get_cached_tree(&root, TREE_CACHE_TTL).unwrap();
        assert!(!hit3.0.iter().any(|p| p == "index.html"));
        assert_eq!(hit3.2, "");

        // Shell commands invalidate cache cleanly
        let mut ev_cmd = Map::new();
        ev_cmd.insert("type".into(), json!("cmd"));
        ev_cmd.insert("commande".into(), json!("git status"));
        log.push(ev_cmd);
        assert!(log.get_cached_tree(&root, TREE_CACHE_TTL).is_none());
    }

    #[test]
    fn text_that_is_not_utf8_is_shown_but_not_offered_for_editing() {
        let dir = std::env::temp_dir().join(format!("rebound-scene-latin-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, bytes, editable) in [("old.txt", &b"caf\xE9\n"[..], false), ("new.txt", "caf\u{e9}\n".as_bytes(), true)] {
            let file = dir.join(name);
            fs::write(&file, bytes).unwrap();
            let shown = read_scene_file_window(&dir, &HashMap::new(), &file, 1, 100, true);
            assert_eq!(shown["ok"], true, "{shown}");
            assert_eq!(shown["texte"].is_string(), editable, "{shown}");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
