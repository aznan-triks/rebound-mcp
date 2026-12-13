use super::*;

pub(super) const MAX_FILM_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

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

    let id = random_hex(12);
    let dir = std::env::temp_dir().join(format!("easy-mcp-film-{id}"));
    if fs::create_dir_all(&dir).is_err() {
        let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "temp folder creation failed" }))).into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }
    let source_path = dir.join("source");
    let mut file = match tokio::fs::File::create(&source_path).await {
        Ok(f) => f,
        Err(_) => {
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "write failed" }))).into_response();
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
                let mut resp = (StatusCode::BAD_REQUEST, Json(json!({ "erreur": format!("upload interrupted: {e}") }))).into_response();
                ui_security_headers(&mut resp, &embed_origins);
                return resp;
            }
        };
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_FILM_UPLOAD_BYTES {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "erreur": "recording exceeds 512 MB limit" }))).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
        if file.write_all(&bytes).await.is_err() {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "write failed" }))).into_response();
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

    state.films.lock().unwrap().insert(
        id.clone(),
        FilmJob {
            dir: dir.clone(),
            done: false,
            ok: false,
            encoder: String::new(),
            error: String::new(),
        },
    );

    let films = state.films.clone();
    let job_id = id.clone();
    tokio::spawn(async move {
        let res = encode_vfr_h264(&dir).await;
        if let Some(job) = films.lock().unwrap().get_mut(&job_id) {
            job.done = true;
            match res {
                Ok(enc) => {
                    job.ok = true;
                    job.encoder = enc;
                }
                Err(e) => {
                    job.ok = false;
                    job.error = e.to_string();
                    let _ = fs::remove_dir_all(&job.dir);
                }
            }
        }
    });

    let mut resp = Json(json!({ "id": id })).into_response();
    ui_security_headers(&mut resp, &embed_origins);
    resp
}

/// Cross-platform VFR H.264 re-encoder (replaces `interface/film.ps1`).
/// Prefers `libx264` with `mpdecimate` + animation tuning for ultra-compact UI/code recordings,
/// falling back to hardware encoders (VideoToolbox / NVENC / AMF / QSV) if unavailable.
pub(super) async fn encode_vfr_h264(dir: &Path) -> Result<String> {
    let source = dir.join("source");
    let output = dir.join("film.mp4");
    let ffprobe_bin = crate::platform::resolve_command("ffprobe", &[]).unwrap_or_else(|| "ffprobe".to_string());
    let ffmpeg_bin = crate::platform::resolve_command("ffmpeg", &[]).unwrap_or_else(|| "ffmpeg".to_string());
    let mut probe_cmd = Command::new(&ffprobe_bin);
    probe_cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&source);
    #[cfg(target_os = "windows")]
    {
        probe_cmd.creation_flags(0x0800_0000);
    }
    let probe = probe_cmd.output().await?;
    let dims = String::from_utf8_lossy(&probe.stdout).trim().to_string();
    let mut parts = dims.split(',');
    let w: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let h: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    if w == 0 || h == 0 {
        anyhow::bail!("unreadable recording");
    }
    let w_even = (w + 1) & !1;
    let h_even = (h + 1) & !1;
    let vf = format!(
        "mpdecimate,scale={w_even}:{h_even}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w_even}:{h_even}:-1:-1,format=yuv420p"
    );

    let mut encoders: Vec<(&str, Vec<&str>)> = vec![
        ("libx264", vec!["-preset", "fast", "-crf", "28", "-maxrate", "2500k", "-bufsize", "5000k", "-profile:v", "high", "-tune", "animation", "-g", "240"]),
    ];
    #[cfg(target_os = "macos")]
    encoders.push(("h264_videotoolbox", vec!["-q:v", "55", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_nvenc", vec!["-preset", "p5", "-rc", "vbr", "-cq", "30", "-b:v", "0", "-maxrate", "2500k", "-bufsize", "5000k", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "30", "-qp_p", "32", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_qsv", vec!["-preset", "medium", "-global_quality", "30", "-profile:v", "high", "-g", "240"]));

    let mut last_err = String::new();
    for (enc, opts) in encoders {
        let mut cmd = Command::new(&ffmpeg_bin);
        cmd.args(["-v", "error", "-y", "-fflags", "+genpts", "-i"])
            .arg(&source)
            .args(["-an", "-vf", &vf, "-fps_mode", "vfr", "-c:v", enc])
            .args(&opts)
            .args(["-movflags", "+faststart"])
            .arg(&output);
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000);
        }
        if let Ok(out) = cmd.output().await {
            if out.status.success() {
                return Ok(enc.to_string());
            }
            last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        }
    }
    anyhow::bail!("no video encoder worked: {last_err}")
}

pub(super) fn handle_ui_film_status(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let mut films = state.films.lock().unwrap();
    let Some(job) = films.get(id) else {
        return Json(json!({ "fini": true, "ok": false, "erreur": "unknown recording" })).into_response();
    };
    if !job.done {
        return Json(json!({ "fini": false })).into_response();
    }
    if job.ok {
        Json(json!({ "fini": true, "ok": true, "encodeur": job.encoder })).into_response()
    } else {
        let err = job.error.clone();
        films.remove(id);
        Json(json!({ "fini": true, "ok": false, "erreur": err })).into_response()
    }
}

pub(super) fn handle_ui_film_download(state: &UiState, query: &HashMap<String, String>) -> Response {
    let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
    let job = state.films.lock().unwrap().remove(id);
    let Some(j) = job else {
        return (StatusCode::NOT_FOUND, Json(json!({ "erreur": "unknown recording" }))).into_response();
    };
    let read_res = fs::read(j.dir.join("film.mp4"));
    let _ = fs::remove_dir_all(&j.dir);
    match read_res {
        Ok(bytes) if !bytes.is_empty() => {
            (StatusCode::OK, [(header::CONTENT_TYPE, "video/mp4")], bytes).into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "compressed video missing" }))).into_response(),
    }
}
