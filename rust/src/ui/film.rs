use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::*;

pub(super) const MAX_FILM_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub(super) const DEFAULT_MAX_RECORDINGS: usize = 20;
pub(super) const DEFAULT_MAX_RECORDINGS_MB: u64 = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecordingMeta {
    pub id: String,
    pub title: String,
    pub project: String,
    pub mode: String, // "live" | "replay"
    pub created_at: String,
    pub duration_ms: u64,
    pub raw_ext: String, // "webm" | "mp4"
    pub raw_bytes: u64,
    pub mp4_bytes: u64,
    pub status: String, // "uploading" | "probing" | "encoding" | "ready" | "error"
    pub progress_pct: u8,
    pub encoded_sec: f64,
    pub encoder: String,
    pub pinned: bool,
    pub error: String,
}

impl RecordingMeta {
    pub(super) fn to_status_json(&self) -> Value {
        let done = matches!(self.status.as_str(), "ready" | "error");
        let ok = self.status == "ready";
        json!({
            "id": self.id,
            "title": self.title,
            "project": self.project,
            "mode": self.mode,
            "createdAt": self.created_at,
            "durationMs": self.duration_ms,
            "rawExt": self.raw_ext,
            "rawBytes": self.raw_bytes,
            "mp4Bytes": self.mp4_bytes,
            "status": self.status,
            "progressPct": self.progress_pct,
            "encodedSec": self.encoded_sec,
            "encoder": self.encoder,
            "pinned": self.pinned,
            "error": self.error,
            // Legacy compatibility fields
            "fini": done,
            "ok": ok,
            "encodeur": self.encoder,
            "erreur": self.error,
        })
    }

    pub(super) fn total_bytes(&self) -> u64 {
        self.raw_bytes.saturating_add(self.mp4_bytes)
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "uploading" | "probing" | "encoding")
    }
}

pub(super) fn recordings_root() -> PathBuf {
    easy_mcp_home().join("recordings")
}

pub(super) fn is_valid_recording_id(id: &str) -> bool {
    let len = id.len();
    (6..=64).contains(&len)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(super) fn sanitize_raw_ext(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mp4" => "mp4".to_string(),
        _ => "webm".to_string(),
    }
}

pub(super) fn sanitize_mode(raw: &str) -> String {
    if raw.trim().eq_ignore_ascii_case("replay") {
        "replay".to_string()
    } else {
        "live".to_string()
    }
}

fn sanitize_header_text(headers: &HeaderMap, name: &str, max_chars: usize) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            percent_encoding::percent_decode_str(s.trim())
                .decode_utf8_lossy()
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(max_chars)
                .collect::<String>()
        })
        .unwrap_or_default()
}

pub(super) fn retention_limits() -> (usize, u64) {
    let cfg = load_config();
    let max_count = cfg
        .get("ui")
        .and_then(|v| v.get("maxRecordings"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 200))
        .unwrap_or(DEFAULT_MAX_RECORDINGS);
    let max_mb = cfg
        .get("ui")
        .and_then(|v| v.get("maxRecordingsMb"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(50, 10_000))
        .unwrap_or(DEFAULT_MAX_RECORDINGS_MB);
    (max_count, max_mb)
}

pub(super) fn save_recording_meta(dir: &Path, meta: &RecordingMeta) -> Result<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(meta)?;
    write_atomic(&dir.join("meta.json"), &bytes, false)?;
    Ok(())
}

pub(super) fn load_recording_meta(dir: &Path) -> Option<RecordingMeta> {
    let raw = fs::read_to_string(dir.join("meta.json")).ok()?;
    serde_json::from_str::<RecordingMeta>(&raw).ok()
}

pub(super) fn load_recordings_from_disk(root: &Path) -> HashMap<String, RecordingMeta> {
    let mut map = HashMap::new();
    let Ok(rd) = fs::read_dir(root) else {
        return map;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(mut meta) = load_recording_meta(&dir) else {
            continue;
        };
        if !is_valid_recording_id(&meta.id) {
            continue;
        }
        let raw_path = dir.join(format!("raw.{}", sanitize_raw_ext(&meta.raw_ext)));
        let mp4_path = dir.join("film.mp4");
        meta.raw_bytes = fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
        meta.mp4_bytes = fs::metadata(&mp4_path).map(|m| m.len()).unwrap_or(0);
        if meta.raw_bytes == 0 && meta.mp4_bytes == 0 {
            continue;
        }
        // Recover recordings left mid-encode by a previous process exit.
        if meta.is_active() {
            if meta.mp4_bytes > 0 {
                meta.status = "ready".to_string();
                meta.progress_pct = 100;
                meta.error.clear();
            } else {
                meta.status = "error".to_string();
                meta.progress_pct = 0;
                meta.error = "interrupted by restart".to_string();
            }
            let _ = save_recording_meta(&dir, &meta);
        }
        map.insert(meta.id.clone(), meta);
    }
    map
}

pub(super) fn enforce_retention_in(
    root: &Path,
    active_ids: &HashSet<String>,
    max_count: usize,
    max_bytes: u64,
) -> Vec<String> {
    let mut entries: Vec<(RecordingMeta, u64)> = Vec::new();
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(meta) = load_recording_meta(&dir) else {
            continue;
        };
        let raw_sz = fs::metadata(dir.join(format!("raw.{}", sanitize_raw_ext(&meta.raw_ext))))
            .map(|m| m.len())
            .unwrap_or(0);
        let mp4_sz = fs::metadata(dir.join("film.mp4")).map(|m| m.len()).unwrap_or(0);
        entries.push((meta, raw_sz.saturating_add(mp4_sz)));
    }
    // Sort oldest first so we evict the oldest non-pinned, non-active recordings.
    entries.sort_by(|a, b| a.0.created_at.cmp(&b.0.created_at).then(a.0.id.cmp(&b.0.id)));

    let mut total_count = entries.len();
    let mut total_bytes: u64 = entries.iter().map(|(_, sz)| *sz).sum();
    let mut removed = Vec::new();

    for (meta, sz) in entries {
        if total_count <= max_count && total_bytes <= max_bytes {
            break;
        }
        if meta.pinned || meta.is_active() || active_ids.contains(&meta.id) {
            continue;
        }
        let dir = root.join(&meta.id);
        if fs::remove_dir_all(&dir).is_ok() {
            total_count = total_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(sz);
            removed.push(meta.id);
        }
    }
    removed
}

pub(super) fn parse_ffmpeg_progress_line(line: &str) -> Option<f64> {
    let trimmed = line.trim();
    if let Some(val) = trimmed.strip_prefix("out_time_us=") {
        let us = val.trim().parse::<i64>().ok()?;
        if us >= 0 {
            return Some(us as f64 / 1_000_000.0);
        }
        return None;
    }
    if let Some(val) = trimmed.strip_prefix("out_time=") {
        let v = val.trim();
        if v.is_empty() || v == "N/A" || v.starts_with('-') {
            return None;
        }
        let mut parts = v.split(':');
        let h: f64 = parts.next()?.parse().ok()?;
        let m: f64 = parts.next()?.parse().ok()?;
        let s: f64 = parts.next()?.parse().ok()?;
        let secs = h * 3600.0 + m * 60.0 + s;
        if secs.is_finite() && secs >= 0.0 {
            return Some(secs);
        }
    }
    None
}

pub(super) fn compute_progress_pct(encoded_sec: f64, duration_sec: f64) -> u8 {
    if !encoded_sec.is_finite() || encoded_sec <= 0.0 || !duration_sec.is_finite() || duration_sec <= 0.05 {
        return 0;
    }
    ((encoded_sec / duration_sec) * 100.0).clamp(1.0, 99.0).round() as u8
}

pub(super) fn parse_ffprobe_json(stdout: &[u8]) -> Result<(u32, u32, Option<f64>)> {
    let val: Value = serde_json::from_slice(stdout)?;
    let stream = val
        .get("streams")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| anyhow::anyhow!("missing video stream"))?;
    let w = stream.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let h = stream.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if w == 0 || h == 0 {
        anyhow::bail!("unreadable recording");
    }
    let dur = val
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| {
            d.as_f64()
                .or_else(|| d.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
        .filter(|d| d.is_finite() && *d > 0.0);
    Ok((w, h, dur))
}

/// Parses a single HTTP `Range: bytes=start-end` header against `total_len`.
pub(super) fn parse_http_byte_range(header_val: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = header_val.trim().strip_prefix("bytes=")?;
    // Multiple ranges are not supported; handle standard single range.
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        let parsed: u64 = end_s.parse().ok()?;
        parsed.min(total_len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

pub(super) fn film_file_path_for_variant(
    dir: &Path,
    meta: &RecordingMeta,
    variant: &str,
) -> Option<(PathBuf, &'static str, &'static str)> {
    let raw_ext = sanitize_raw_ext(&meta.raw_ext);
    let raw_path = dir.join(format!("raw.{raw_ext}"));
    let mp4_path = dir.join("film.mp4");
    match variant {
        "raw" => {
            if raw_path.is_file() {
                let mime = if raw_ext == "mp4" { "video/mp4" } else { "video/webm" };
                let ext = if raw_ext == "mp4" { "mp4" } else { "webm" };
                Some((raw_path, mime, ext))
            } else {
                None
            }
        }
        "auto" => {
            if mp4_path.is_file() && meta.status == "ready" {
                Some((mp4_path, "video/mp4", "mp4"))
            } else if raw_path.is_file() {
                let mime = if raw_ext == "mp4" { "video/mp4" } else { "video/webm" };
                let ext = if raw_ext == "mp4" { "mp4" } else { "webm" };
                Some((raw_path, mime, ext))
            } else {
                None
            }
        }
        _ => {
            // Explicit "mp4" (default): never silently return unencoded raw webm.
            if mp4_path.is_file() && meta.status == "ready" {
                Some((mp4_path, "video/mp4", "mp4"))
            } else {
                None
            }
        }
    }
}

fn spawn_compression_task(state: UiState, id: String) {
    let root = recordings_root();
    let dir = root.join(&id);
    let films = state.films.clone();
    tokio::spawn(async move {
        let (raw_ext, initial_dur_ms) = {
            let mut map = films.lock().unwrap();
            let Some(meta) = map.get_mut(&id) else {
                return;
            };
            meta.status = "probing".to_string();
            meta.progress_pct = 0;
            meta.encoded_sec = 0.0;
            meta.error.clear();
            let _ = save_recording_meta(&dir, meta);
            (sanitize_raw_ext(&meta.raw_ext), meta.duration_ms)
        };

        let source_path = dir.join(format!("raw.{raw_ext}"));
        let fallback_dur_sec = initial_dur_ms as f64 / 1000.0;
        let last_disk_write = Arc::new(Mutex::new(Instant::now()));

        let films_cb = films.clone();
        let id_cb = id.clone();
        let dir_cb = dir.clone();
        let last_write_cb = last_disk_write.clone();

        let res = encode_vfr_h264_with_progress(
            &dir,
            &source_path,
            fallback_dur_sec,
            move |phase, pct, encoded_sec, probed_dur_ms| {
                let mut map = films_cb.lock().unwrap();
                if let Some(meta) = map.get_mut(&id_cb) {
                    meta.status = phase.to_string();
                    meta.progress_pct = pct;
                    meta.encoded_sec = (encoded_sec * 10.0).round() / 10.0;
                    if let Some(dms) = probed_dur_ms {
                        if meta.duration_ms == 0 || dms > 0 {
                            meta.duration_ms = dms;
                        }
                    }
                    let mut last = last_write_cb.lock().unwrap();
                    if last.elapsed() >= Duration::from_secs(1) {
                        let _ = save_recording_meta(&dir_cb, meta);
                        *last = Instant::now();
                    }
                }
            },
        )
        .await;

        let mut active_ids = HashSet::new();
        {
            let mut map = films.lock().unwrap();
            if let Some(meta) = map.get_mut(&id) {
                match res {
                    Ok((enc, mp4_bytes)) => {
                        meta.status = "ready".to_string();
                        meta.progress_pct = 100;
                        meta.encoder = enc;
                        meta.mp4_bytes = mp4_bytes;
                        meta.error.clear();
                    }
                    Err(e) => {
                        meta.status = "error".to_string();
                        meta.progress_pct = 0;
                        meta.error = e.to_string();
                    }
                }
                let _ = save_recording_meta(&dir, meta);
            }
            for (k, v) in map.iter() {
                if v.is_active() {
                    active_ids.insert(k.clone());
                }
            }
        }

        let (max_count, max_mb) = retention_limits();
        let pruned = enforce_retention_in(&root, &active_ids, max_count, max_mb * 1024 * 1024);
        if !pruned.is_empty() {
            let mut map = films.lock().unwrap();
            for pid in pruned {
                map.remove(&pid);
            }
        }
    });
}

pub(super) async fn handle_ui_film_upload(
    State(state): State<UiState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let allowed_hosts = effective_allowed_hosts(&state);
    if !is_allowed_ui_host(host, state.port, &state.bind_host, &allowed_hosts) {
        return (StatusCode::FORBIDDEN, Json(json!({ "erreur": "host denied" }))).into_response();
    }
    if authenticate_ui_request(&state, &headers, &HashMap::new(), false) != Some(AuthScope::Admin) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "erreur": "invalid token" }))).into_response();
    }
    let embed_origins = effective_embed_origins(&state);

    let project = sanitize_header_text(&headers, "x-film-project", 120);
    let mode = sanitize_mode(&sanitize_header_text(&headers, "x-film-mode", 24));
    let raw_ext = sanitize_raw_ext(&sanitize_header_text(&headers, "x-film-ext", 12));
    let duration_ms = headers
        .get("x-film-duration-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let explicit_title = sanitize_header_text(&headers, "x-film-title", 120);
    let want_compress = headers
        .get("x-film-compress")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim() != "0" && !s.trim().eq_ignore_ascii_case("false"))
        .unwrap_or(state.has_ffmpeg);

    let id = format!(
        "rec-{}-{}",
        Utc::now().format("%Y%m%d-%H%M%S"),
        random_hex(4)
    );
    let root = recordings_root();
    let dir = root.join(&id);
    if fs::create_dir_all(&dir).is_err() {
        let mut resp = (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erreur": "recordings folder creation failed" })),
        )
            .into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }

    let source_path = dir.join(format!("raw.{raw_ext}"));
    let mut file = match tokio::fs::File::create(&source_path).await {
        Ok(f) => f,
        Err(_) => {
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erreur": "write failed" })),
            )
                .into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
    };

    let mut total: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                drop(file);
                let _ = fs::remove_dir_all(&dir);
                let mut resp = (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "erreur": format!("upload interrupted: {e}") })),
                )
                    .into_response();
                ui_security_headers(&mut resp, &embed_origins);
                return resp;
            }
        };
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_FILM_UPLOAD_BYTES {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "erreur": "recording exceeds 512 MB limit" })),
            )
                .into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
        if file.write_all(&bytes).await.is_err() {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erreur": "write failed" })),
            )
                .into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
    }
    if file.flush().await.is_err() || total == 0 {
        drop(file);
        let _ = fs::remove_dir_all(&dir);
        let (code, msg) = if total == 0 {
            (StatusCode::BAD_REQUEST, "empty recording")
        } else {
            (StatusCode::INTERNAL_SERVER_ERROR, "write failed")
        };
        let mut resp = (code, Json(json!({ "erreur": msg }))).into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }
    drop(file);

    let title = if !explicit_title.is_empty() {
        explicit_title
    } else if !project.is_empty() {
        if mode == "replay" {
            format!("{project} (replay)")
        } else {
            project.clone()
        }
    } else if mode == "replay" {
        "Studio replay".to_string()
    } else {
        "Studio recording".to_string()
    };

    let should_encode = want_compress && state.has_ffmpeg;
    let meta = RecordingMeta {
        id: id.clone(),
        title,
        project,
        mode,
        created_at: Utc::now().to_rfc3339(),
        duration_ms,
        raw_ext: raw_ext.clone(),
        raw_bytes: total,
        mp4_bytes: 0,
        status: if should_encode {
            "probing".to_string()
        } else {
            "ready".to_string()
        },
        progress_pct: if should_encode { 0 } else { 100 },
        encoded_sec: 0.0,
        encoder: String::new(),
        pinned: false,
        error: String::new(),
    };
    if save_recording_meta(&dir, &meta).is_err() {
        let _ = fs::remove_dir_all(&dir);
        let mut resp = (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erreur": "failed to write recording metadata" })),
        )
            .into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }

    let mut active_ids = HashSet::new();
    active_ids.insert(id.clone());
    {
        let mut map = state.films.lock().unwrap();
        map.insert(id.clone(), meta.clone());
        for (k, v) in map.iter() {
            if v.is_active() {
                active_ids.insert(k.clone());
            }
        }
    }

    let (max_count, max_mb) = retention_limits();
    let pruned = enforce_retention_in(&root, &active_ids, max_count, max_mb * 1024 * 1024);
    if !pruned.is_empty() {
        let mut map = state.films.lock().unwrap();
        for pid in pruned {
            map.remove(&pid);
        }
    }

    if should_encode {
        spawn_compression_task(state.clone(), id.clone());
    }

    let mut resp = Json(json!({
        "id": id,
        "meta": meta.to_status_json(),
    }))
    .into_response();
    ui_security_headers(&mut resp, &embed_origins);
    resp
}

/// Cross-platform VFR H.264 re-encoder with live `-progress pipe:1` streaming updates.
/// Prefers `libx264` with `mpdecimate` + animation tuning for compact UI/code recordings,
/// falling back to hardware encoders (VideoToolbox / NVENC / AMF / QSV) if unavailable.
pub(super) async fn encode_vfr_h264_with_progress<F>(
    dir: &Path,
    source: &Path,
    fallback_dur_sec: f64,
    mut on_progress: F,
) -> Result<(String, u64)>
where
    F: FnMut(&str, u8, f64, Option<u64>) + Send,
{
    let output = dir.join("film.mp4");
    let tmp_output = dir.join("film.tmp.mp4");
    let ffprobe_bin =
        crate::platform::resolve_command("ffprobe", &[]).unwrap_or_else(|| "ffprobe".to_string());
    let ffmpeg_bin =
        crate::platform::resolve_command("ffmpeg", &[]).unwrap_or_else(|| "ffmpeg".to_string());

    on_progress("probing", 0, 0.0, None);

    let mut probe_cmd = Command::new(&ffprobe_bin);
    probe_cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:format=duration",
            "-of",
            "json",
        ])
        .arg(source);
    #[cfg(target_os = "windows")]
    {
        probe_cmd.creation_flags(0x0800_0000);
    }
    let probe = probe_cmd.output().await?;
    let (w, h, probed_dur_sec) = parse_ffprobe_json(&probe.stdout)?;
    let duration_sec = probed_dur_sec.unwrap_or(fallback_dur_sec);
    let probed_dur_ms = probed_dur_sec.map(|d| (d * 1000.0).round() as u64);

    let w_even = (w + 1) & !1;
    let h_even = (h + 1) & !1;
    let vf = format!(
        "mpdecimate,scale={w_even}:{h_even}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w_even}:{h_even}:-1:-1,format=yuv420p"
    );

    let mut encoders: Vec<(&str, Vec<&str>)> = vec![(
        "libx264",
        vec![
            "-preset",
            "fast",
            "-crf",
            "28",
            "-maxrate",
            "2500k",
            "-bufsize",
            "5000k",
            "-profile:v",
            "high",
            "-tune",
            "animation",
            "-g",
            "240",
        ],
    )];
    #[cfg(target_os = "macos")]
    encoders.push((
        "h264_videotoolbox",
        vec!["-q:v", "55", "-profile:v", "high", "-g", "240"],
    ));
    encoders.push((
        "h264_nvenc",
        vec![
            "-preset",
            "p5",
            "-rc",
            "vbr",
            "-cq",
            "30",
            "-b:v",
            "0",
            "-maxrate",
            "2500k",
            "-bufsize",
            "5000k",
            "-profile:v",
            "high",
            "-g",
            "240",
        ],
    ));
    encoders.push((
        "h264_amf",
        vec![
            "-quality",
            "quality",
            "-rc",
            "cqp",
            "-qp_i",
            "30",
            "-qp_p",
            "32",
            "-profile:v",
            "high",
            "-g",
            "240",
        ],
    ));
    encoders.push((
        "h264_qsv",
        vec![
            "-preset",
            "medium",
            "-global_quality",
            "30",
            "-profile:v",
            "high",
            "-g",
            "240",
        ],
    ));

    let mut last_err = String::new();
    for (enc, opts) in encoders {
        let _ = fs::remove_file(&tmp_output);
        on_progress("encoding", 1, 0.0, probed_dur_ms);

        let mut cmd = Command::new(&ffmpeg_bin);
        cmd.args([
            "-v",
            "error",
            "-nostats",
            "-progress",
            "pipe:1",
            "-y",
            "-fflags",
            "+genpts",
            "-i",
        ])
        .arg(source)
        .args(["-an", "-vf", &vf, "-fps_mode", "vfr", "-c:v", enc])
        .args(&opts)
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(&tmp_output)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut err_r) = stderr {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut err_r, &mut buf).await;
            }
            String::from_utf8_lossy(&buf).trim().to_string()
        });

        if let Some(out_r) = stdout {
            let mut lines = BufReader::new(out_r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(secs) = parse_ffmpeg_progress_line(&line) {
                    let pct = compute_progress_pct(secs, duration_sec);
                    on_progress("encoding", pct, secs, probed_dur_ms);
                }
            }
        }

        let status = child.wait().await;
        let err_txt = stderr_task.await.unwrap_or_default();
        if let Ok(st) = status {
            if st.success() {
                if let Ok(meta) = fs::metadata(&tmp_output) {
                    if meta.len() > 0 {
                        let _ = fs::remove_file(&output);
                        fs::rename(&tmp_output, &output)?;
                        return Ok((enc.to_string(), meta.len()));
                    }
                }
            }
        }
        let _ = fs::remove_file(&tmp_output);
        if !err_txt.is_empty() {
            last_err = err_txt;
        }
    }
    anyhow::bail!("no video encoder worked: {last_err}")
}

pub(super) fn handle_ui_films_list(state: &UiState) -> Response {
    let root = recordings_root();
    let disk = load_recordings_from_disk(&root);
    let mut merged: HashMap<String, RecordingMeta> = disk;
    {
        let mem = state.films.lock().unwrap();
        for (id, meta) in mem.iter() {
            merged.insert(id.clone(), meta.clone());
        }
    }
    let mut list: Vec<RecordingMeta> = merged.into_values().collect();
    list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
    let total_bytes: u64 = list.iter().map(|m| m.total_bytes()).sum();
    let (max_recordings, max_recordings_mb) = retention_limits();
    let items: Vec<Value> = list.iter().map(|m| m.to_status_json()).collect();
    Json(json!({
        "ok": true,
        "recordings": items,
        "count": items.len(),
        "totalBytes": total_bytes,
        "maxRecordings": max_recordings,
        "maxRecordingsMb": max_recordings_mb,
        "hasFfmpeg": state.has_ffmpeg,
    }))
    .into_response()
}

pub(super) fn handle_ui_film_status(
    state: &UiState,
    query: &HashMap<String, String>,
    body: &Bytes,
) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let id = b
        .get("id")
        .and_then(|v| v.as_str())
        .or_else(|| query.get("id").map(|s| s.as_str()))
        .unwrap_or("");
    if !is_valid_recording_id(id) {
        return Json(json!({ "fini": true, "ok": false, "erreur": "unknown recording" }))
            .into_response();
    }
    if let Some(meta) = state.films.lock().unwrap().get(id).cloned() {
        return Json(meta.to_status_json()).into_response();
    }
    let dir = recordings_root().join(id);
    if let Some(meta) = load_recording_meta(&dir) {
        return Json(meta.to_status_json()).into_response();
    }
    Json(json!({ "fini": true, "ok": false, "erreur": "unknown recording" })).into_response()
}

pub(super) fn handle_ui_film_download(
    state: &UiState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Response {
    let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
    if !is_valid_recording_id(id) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "erreur": "unknown recording" })),
        )
            .into_response();
    }
    let dir = recordings_root().join(id);
    let meta = state
        .films
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .or_else(|| load_recording_meta(&dir));
    let Some(meta) = meta else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "erreur": "unknown recording" })),
        )
            .into_response();
    };

    let variant = query.get("variant").map(|s| s.as_str()).unwrap_or("mp4");
    let Some((file_path, mime, ext)) = film_file_path_for_variant(&dir, &meta, variant) else {
        let code = if variant == "mp4" && meta.is_active() {
            StatusCode::CONFLICT
        } else {
            StatusCode::NOT_FOUND
        };
        return (
            code,
            Json(json!({ "erreur": "requested video variant unavailable" })),
        )
            .into_response();
    };

    let Ok(fmeta) = fs::metadata(&file_path) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "erreur": "video file missing" })),
        )
            .into_response();
    };
    let total_len = fmeta.len();
    if total_len == 0 {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erreur": "empty video file" })),
        )
            .into_response();
    }

    let safe_name: String = meta
        .title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim()
        .replace(' ', "-");
    let filename = if safe_name.is_empty() {
        format!("{}.{ext}", meta.id)
    } else {
        format!("{safe_name}.{ext}")
    };
    let want_download = query
        .get("download")
        .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let Some((start, end)) = parse_http_byte_range(range_hdr, total_len) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{total_len}"))],
                Body::empty(),
            )
                .into_response();
        };
        let chunk_len = (end - start + 1) as usize;
        let Ok(mut f) = fs::File::open(&file_path) else {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erreur": "failed to read video" })),
            )
                .into_response();
        };
        if f.seek(SeekFrom::Start(start)).is_err() {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erreur": "seek failed" })),
            )
                .into_response();
        }
        let mut buf = vec![0u8; chunk_len];
        if f.read_exact(&mut buf).is_err() {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erreur": "read failed" })),
            )
                .into_response();
        }
        let mut resp = (StatusCode::PARTIAL_CONTENT, buf).into_response();
        let h = resp.headers_mut();
        h.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static(mime));
        h.insert(header::ACCEPT_RANGES, axum::http::HeaderValue::from_static("bytes"));
        if let Ok(v) = axum::http::HeaderValue::from_str(&format!("bytes {start}-{end}/{total_len}")) {
            h.insert(header::CONTENT_RANGE, v);
        }
        if let Ok(v) = axum::http::HeaderValue::from_str(&chunk_len.to_string()) {
            h.insert(header::CONTENT_LENGTH, v);
        }
        return resp;
    }

    match fs::read(&file_path) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static(mime));
            h.insert(header::ACCEPT_RANGES, axum::http::HeaderValue::from_static("bytes"));
            if let Ok(v) = axum::http::HeaderValue::from_str(&total_len.to_string()) {
                h.insert(header::CONTENT_LENGTH, v);
            }
            if want_download {
                if let Ok(v) = axum::http::HeaderValue::from_str(&format!(
                    "attachment; filename=\"{filename}\""
                )) {
                    h.insert(header::CONTENT_DISPOSITION, v);
                }
            }
            resp
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erreur": "failed to read video" })),
        )
            .into_response(),
    }
}

pub(super) fn handle_ui_film_action(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let action = b.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let root = recordings_root();

    if action == "prune" {
        let delete_all_unpinned = b.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
        let active_ids: HashSet<String> = state
            .films
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, m)| m.is_active())
            .map(|(k, _)| k.clone())
            .collect();
        let (max_count, max_mb) = if delete_all_unpinned {
            (0usize, 0u64)
        } else {
            retention_limits()
        };
        let removed = enforce_retention_in(&root, &active_ids, max_count, max_mb * 1024 * 1024);
        if !removed.is_empty() {
            let mut map = state.films.lock().unwrap();
            for rid in &removed {
                map.remove(rid);
            }
        }
        return Json(json!({ "ok": true, "removed": removed })).into_response();
    }

    if !is_valid_recording_id(id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "erreur": "invalid recording id" })),
        )
            .into_response();
    }
    let dir = root.join(id);

    match action {
        "delete" => {
            state.films.lock().unwrap().remove(id);
            let _ = fs::remove_dir_all(&dir);
            Json(json!({ "ok": true, "id": id })).into_response()
        }
        "pin" | "unpin" => {
            let pinned = action == "pin";
            let mut map = state.films.lock().unwrap();
            let mut meta = map
                .get(id)
                .cloned()
                .or_else(|| load_recording_meta(&dir));
            let Some(ref mut m) = meta else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "erreur": "unknown recording" })),
                )
                    .into_response();
            };
            m.pinned = pinned;
            let _ = save_recording_meta(&dir, m);
            let out = m.to_status_json();
            map.insert(id.to_string(), m.clone());
            Json(json!({ "ok": true, "meta": out })).into_response()
        }
        "rename" => {
            let new_title: String = b
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect();
            if new_title.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "erreur": "empty title" })),
                )
                    .into_response();
            }
            let mut map = state.films.lock().unwrap();
            let mut meta = map
                .get(id)
                .cloned()
                .or_else(|| load_recording_meta(&dir));
            let Some(ref mut m) = meta else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "erreur": "unknown recording" })),
                )
                    .into_response();
            };
            m.title = new_title;
            let _ = save_recording_meta(&dir, m);
            let out = m.to_status_json();
            map.insert(id.to_string(), m.clone());
            Json(json!({ "ok": true, "meta": out })).into_response()
        }
        "retry-compress" => {
            if !state.has_ffmpeg {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "erreur": "ffmpeg unavailable" })),
                )
                    .into_response();
            }
            let mut map = state.films.lock().unwrap();
            let mut meta = map
                .get(id)
                .cloned()
                .or_else(|| load_recording_meta(&dir));
            let Some(ref mut m) = meta else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "erreur": "unknown recording" })),
                )
                    .into_response();
            };
            if m.is_active() {
                return Json(json!({ "ok": true, "meta": m.to_status_json() })).into_response();
            }
            let raw_path = dir.join(format!("raw.{}", sanitize_raw_ext(&m.raw_ext)));
            if !raw_path.is_file() {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "erreur": "raw source missing" })),
                )
                    .into_response();
            }
            m.status = "probing".to_string();
            m.progress_pct = 0;
            m.encoded_sec = 0.0;
            m.error.clear();
            let _ = save_recording_meta(&dir, m);
            let out = m.to_status_json();
            map.insert(id.to_string(), m.clone());
            drop(map);
            spawn_compression_task(state.clone(), id.to_string());
            Json(json!({ "ok": true, "meta": out })).into_response()
        }
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "erreur": "unknown film action" })),
        )
            .into_response(),
    }
}
