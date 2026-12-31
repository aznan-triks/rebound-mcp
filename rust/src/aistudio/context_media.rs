use super::*;

// ---- Repo Context Pack, Studio Media & Swarm Orchestration Helpers ----

pub(super) fn is_context_pack_priority_file(rel: &str) -> u8 {
    let low = rel.to_ascii_lowercase();
    let fname = low.rsplit('/').next().unwrap_or(&low);
    match fname {
        "agents.md" | "claude.md" | "next_session.md" => 0,
        "readme.md" | "package.json" | "cargo.toml" | "pyproject.toml" | "go.mod" | "tsconfig.json" => 1,
        "main.rs" | "lib.rs" | "index.ts" | "index.js" | "app.tsx" | "app.js" | "server.js" => 2,
        _ if low.ends_with(".md") || low.ends_with(".toml") || low.ends_with(".json") => 3,
        _ => 4,
    }
}

pub(super) fn is_context_pack_text_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "md" | "txt"
            | "rs"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "py"
            | "go"
            | "java"
            | "kt"
            | "cs"
            | "cpp"
            | "c"
            | "h"
            | "hpp"
            | "lua"
            | "luau"
            | "html"
            | "css"
            | "scss"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "sql"
            | "sh"
            | "ps1"
            | "xml"
            | "vue"
            | "svelte"
    )
}

pub fn build_repo_context_pack(folder: &Path, max_chars: usize) -> Result<Value> {
    let rules = crate::config::current_rules_for_project(folder);
    build_repo_context_pack_with_rules(folder, max_chars, &rules)
}

/// Keeps from a `git diff` only the files the assistant may read (secret and blocked files dropped).
pub(super) fn readable_git_diff(diff: &str, folder: &Path, rules: &crate::config::RulesConfig) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut keep = false;
    for line in diff.lines() {
        if let Some(names) = line.strip_prefix("diff --git ") {
            // `a/<old> b/<new>`, each quoted when it holds unusual characters: a name that cannot be
            // read back is left out.
            keep = !names.contains('"')
                && names.strip_prefix("a/").and_then(|n| n.split_once(" b/")).is_some_and(|(old, new)| {
                    [old, new].iter().all(|rel| {
                        crate::security::assert_read_allowed(rules, rel, &folder.join(rel), rel).is_ok()
                    })
                });
        }
        if keep {
            kept.push(line);
        }
    }
    kept.join("
")
}

pub(super) fn build_repo_context_pack_with_rules(
    folder: &Path,
    max_chars: usize,
    rules: &crate::config::RulesConfig,
) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let proj_name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();
    let mut all_files: Vec<(String, PathBuf, u64)> = Vec::new();
    let walker = ignore::WalkBuilder::new(folder)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|ent| {
            let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
            !matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "venv"
                    | "__pycache__"
                    | ".obsidian"
                    | "dist"
                    | "build"
                    | ".next"
                    | ".claude-archives"
            )
        })
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let abs = entry.path();
        let Ok(rel_p) = abs.strip_prefix(folder) else {
            continue;
        };
        let rel = rel_p.to_string_lossy().replace('\\', "/");
        if rel.is_empty()
            || crate::security::is_secret_rel_path(&rel)
            || crate::security::assert_read_allowed(rules, &rel, abs, &rel).is_err()
        {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        all_files.push((rel, abs.to_path_buf(), size));
        if all_files.len() >= 1500 {
            break;
        }
    }
    all_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::with_capacity(max_chars.min(200_000));
    out.push_str(&format!("# Rebound Context Pack — {proj_name}\n\n"));
    out.push_str(&format!(
        "- Root: `{}`\n- Indexed files: {} (secrets & ignored paths excluded)\n\n",
        folder.display(),
        all_files.len()
    ));
    out.push_str("## Project Tree\n```\n");
    for (rel, _, size) in all_files.iter().take(400) {
        out.push_str(&format!("{rel} ({size} B)\n"));
    }
    if all_files.len() > 400 {
        out.push_str(&format!("... (+{} more files)\n", all_files.len() - 400));
    }
    out.push_str("```\n\n## Key File Snapshots\n");

    let mut ranked: Vec<&(String, PathBuf, u64)> = all_files
        .iter()
        .filter(|(_, abs, size)| *size > 0 && *size <= 96_000 && is_context_pack_text_ext(abs))
        .collect();
    ranked.sort_by(|a, b| {
        is_context_pack_priority_file(&a.0)
            .cmp(&is_context_pack_priority_file(&b.0))
            .then_with(|| a.0.len().cmp(&b.0.len()))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut files_included = 0usize;
    let per_file_cap = (max_chars / 8).clamp(4_000, 18_000);
    for (rel, abs, _) in ranked {
        if out.len() + 256 >= max_chars {
            break;
        }
        let Ok(raw) = fs::read_to_string(abs) else {
            continue;
        };
        let remaining = max_chars.saturating_sub(out.len() + 160);
        let cap = remaining.min(per_file_cap);
        if cap < 300 {
            break;
        }
        let body = if raw.chars().count() > cap {
            truncate_smart(&raw, cap)
        } else {
            raw
        };
        let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("");
        out.push_str(&format!("\n### `{rel}`\n```{ext}\n{body}\n```\n"));
        files_included += 1;
    }

    let safe_slug: String = proj_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let filename = format!("rebound-context-{}.md", if safe_slug.is_empty() { "project" } else { &safe_slug });
    let data_b64 = base64_encode(out.as_bytes());
    Ok(json!({
        "ok": true,
        "project": proj_name,
        "filename": filename,
        "mimeType": "text/markdown",
        "chars": out.len(),
        "filesIncluded": files_included,
        "totalFiles": all_files.len(),
        "content": out,
        "data": data_b64,
    }))
}

pub(super) fn build_multi_repo_context_pack(targets: &[(String, PathBuf)], max_chars: usize) -> Result<Value> {
    if targets.len() == 1 {
        return build_repo_context_pack(&targets[0].1, max_chars);
    }
    let per_budget = (max_chars / targets.len().max(1)).max(16_000);
    let mut combined = String::new();
    let mut total_included = 0usize;
    let mut total_files = 0usize;
    let mut names = Vec::new();
    for (name, dir) in targets {
        if let Ok(pack) = build_repo_context_pack(dir, per_budget) {
            if let Some(txt) = pack["content"].as_str() {
                if !combined.is_empty() {
                    combined.push_str("\n\n---\n\n");
                }
                combined.push_str(txt);
                total_included += pack["filesIncluded"].as_u64().unwrap_or(0) as usize;
                total_files += pack["totalFiles"].as_u64().unwrap_or(0) as usize;
                names.push(name.clone());
            }
        }
    }
    if combined.is_empty() {
        bail!("Could not build Context Pack from selected project folders.");
    }
    let filename = format!("rebound-context-{}-projects.md", names.len());
    let data_b64 = base64_encode(combined.as_bytes());
    Ok(json!({
        "ok": true,
        "project": names.join(" + "),
        "filename": filename,
        "mimeType": "text/markdown",
        "chars": combined.len(),
        "filesIncluded": total_included,
        "totalFiles": total_files,
        "content": combined,
        "data": data_b64,
    }))
}

pub(super) fn media_mime_from_ext(ext: &str) -> Option<&'static str> {
    crate::config::media_mime_for_ext(ext)
}

pub(super) fn attachment_mime_from_ext(ext: &str) -> &'static str {
    crate::config::attachment_mime_for_ext(ext)
}

pub(super) fn has_parent_dir_component(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Validates and resolves 1..=6 relative paths inside `folder` for native CDP `DOM.setFileInputFiles`
/// (zero base64 overhead, supports large videos/PDFs/Office docs up to 64 MB while enforcing
/// project boundary, secret-file guards, and `rules.blocked_paths`).
pub(super) fn resolve_project_attachment_paths(
    folder: &Path,
    rel_paths: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let rules = crate::config::current_rules_for_project(folder);
    resolve_project_attachment_paths_with_rules(folder, rel_paths, &rules)
}

pub(super) fn resolve_project_attachment_paths_with_rules(
    folder: &Path,
    rel_paths: &[String],
    rules: &crate::config::RulesConfig,
) -> Result<(Vec<String>, Vec<String>)> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut abs_paths: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in rel_paths.iter().take(6) {
        let rel = raw.trim().replace('\\', "/").trim_start_matches('/').to_string();
        if rel.is_empty()
            || has_parent_dir_component(&rel)
            || rel.starts_with('/')
            || Path::new(&rel).is_absolute()
        {
            errors.push(format!("{raw}: invalid relative path"));
            continue;
        }
        if crate::security::is_secret_rel_path(&rel) {
            errors.push(format!("{rel}: blocked secret file"));
            continue;
        }
        let abs = folder.join(&rel);
        let Ok(canon) = fs::canonicalize(&abs) else {
            errors.push(format!("{rel}: file not found"));
            continue;
        };
        if !canon.starts_with(&root_canon) || !canon.is_file() {
            errors.push(format!("{rel}: outside project folder or not a file"));
            continue;
        }
        if let Err(e) = crate::security::assert_read_allowed(rules, &rel, &canon, &rel) {
            errors.push(e.to_string());
            continue;
        }
        let Ok(meta) = fs::metadata(&canon) else {
            errors.push(format!("{rel}: cannot read metadata"));
            continue;
        };
        if meta.len() == 0 {
            errors.push(format!("{rel}: empty file"));
            continue;
        }
        if meta.len() > 64 * 1024 * 1024 {
            errors.push(format!("{rel}: exceeds 64 MB attachment limit"));
            continue;
        }
        // Strip Windows verbatim prefix `\\?\` so Chromium's DOM.setFileInputFiles accepts the path cleanly.
        let path_str = canon.to_string_lossy().to_string();
        let clean_path = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str).to_string();
        abs_paths.push(clean_path);
    }
    if abs_paths.is_empty() {
        bail!("No valid project files resolved ({})", errors.join("; "));
    }
    Ok((abs_paths, errors))
}

/// Decodes and writes generated AI Studio media (PNG, JPEG, WebP, SVG, WAV, MP3, MP4) safely inside
/// `<project>/<output_dir>/` with pre-create symlink confinement, project write-rule checks,
/// non-overwriting unique filenames, and undoable history tracking (`undo_change`).
pub(super) fn save_generated_media_to_project(
    folder: &Path,
    project_name: &str,
    output_dir: &str,
    items: &[Value],
) -> Result<Value> {
    let rules = crate::config::current_rules_for_project(folder);
    save_generated_media_to_project_with_rules(folder, project_name, output_dir, items, &rules)
}

pub(super) fn save_generated_media_to_project_with_rules(
    folder: &Path,
    project_name: &str,
    output_dir: &str,
    items: &[Value],
    rules: &crate::config::RulesConfig,
) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let rel_dir = output_dir
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    if rel_dir.is_empty()
        || has_parent_dir_component(&rel_dir)
        || Path::new(&rel_dir).is_absolute()
        || crate::security::is_secret_rel_path(&rel_dir)
    {
        bail!("Invalid or blocked output directory: {output_dir}");
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let dest_dir = folder.join(&rel_dir);
    // Verify symlink confinement BEFORE creating any directories on disk.
    let pre_canon = crate::security::realpath_or_ancestor(&dest_dir);
    if !pre_canon.starts_with(&root_canon) {
        bail!("Output directory escapes project folder");
    }
    crate::security::assert_write_allowed(rules, &rel_dir, &pre_canon, &rel_dir)?;
    fs::create_dir_all(&dest_dir)
        .with_context(|| format!("failed to create output directory {}", dest_dir.display()))?;
    let dest_dir_canon = fs::canonicalize(&dest_dir).unwrap_or_else(|_| dest_dir.clone());
    if !dest_dir_canon.starts_with(&root_canon) {
        bail!("Output directory escapes project folder");
    }

    let empty_ro: HashMap<String, PathBuf> = HashMap::new();
    let mut saved: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut hist_steps: Vec<crate::history::HistoryStep> = Vec::new();
    for (idx, item) in items.iter().take(12).enumerate() {
        let Some(b64) = item.get("data").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
            errors.push(format!("item #{}: missing base64 data", idx + 1));
            continue;
        };
        let Some(bytes) = crate::mcp_hub::decode_base64(b64) else {
            errors.push(format!("item #{}: invalid base64 payload", idx + 1));
            continue;
        };
        if bytes.is_empty() || bytes.len() > 48 * 1024 * 1024 {
            errors.push(format!("item #{}: invalid size ({} bytes)", idx + 1, bytes.len()));
            continue;
        }
        let mime = item
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("image/png");
        let default_ext = crate::config::ext_for_mime(mime);
        let raw_name = item
            .get("filename")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("aistudio-asset-{}.{default_ext}", idx + 1));
        let base_only = Path::new(&raw_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("asset");
        let clean_name: String = base_only
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' })
            .take(96)
            .collect();
        let clean_name = clean_name.trim_matches('.').to_string();
        let clean_name = if clean_name.is_empty() {
            format!("aistudio-asset-{}.{default_ext}", idx + 1)
        } else if !clean_name.contains('.') {
            format!("{clean_name}.{default_ext}")
        } else {
            clean_name
        };

        let mut candidate_name = clean_name.clone();
        let mut target = dest_dir_canon.join(&candidate_name);
        if target.exists() {
            let stem = Path::new(&clean_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("asset");
            let ext = Path::new(&clean_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or(default_ext);
            let mut found_free = false;
            for suffix in 2..=999u32 {
                let next_nm = format!("{stem}-{suffix}.{ext}");
                let next_path = dest_dir_canon.join(&next_nm);
                if !next_path.exists() {
                    candidate_name = next_nm;
                    target = next_path;
                    found_free = true;
                    break;
                }
            }
            if !found_free {
                errors.push(format!("{rel_dir}/{clean_name}: too many conflicting files (999+)"));
                continue;
            }
        }
        let rel_path = format!("{rel_dir}/{candidate_name}");
        if crate::security::is_secret_rel_path(&rel_path) {
            errors.push(format!("{rel_path}: blocked secret path"));
            continue;
        }
        if let Err(e) = crate::security::assert_write_allowed(rules, &rel_path, &target, &rel_path) {
            errors.push(e.to_string());
            continue;
        }
        let snap = crate::history::snapshot_path(folder, &empty_ro, &target).ok();
        match crate::config::write_atomic(&target, &bytes, false) {
            Ok(()) => {
                if let Some(step) = snap {
                    hist_steps.push(step);
                }
                saved.push(json!({
                    "path": rel_path,
                    "filename": candidate_name,
                    "mimeType": mime,
                    "size": bytes.len(),
                }));
            }
            Err(e) => errors.push(format!("{rel_path}: {e}")),
        }
    }
    if saved.is_empty() {
        bail!("Failed to save any generated media ({})", errors.join("; "));
    }
    let change_id = if !hist_steps.is_empty() {
        crate::history::record_change(
            folder,
            "aistudio_extract_media",
            &format!("save {} AI Studio media file(s) to {rel_dir}", saved.len()),
            hist_steps,
            "aistudio",
        )
        .ok()
    } else {
        None
    };
    Ok(json!({
        "ok": true,
        "project": project_name,
        "outputDir": rel_dir,
        "count": saved.len(),
        "changeId": change_id,
        "saved": saved,
        "errors": errors,
    }))
}

pub(super) fn read_project_files_for_attachment(
    folder: &Path,
    project_name: &str,
    rel_paths: &[String],
) -> Result<Value> {
    let rules = crate::config::current_rules_for_project(folder);
    read_project_files_for_attachment_with_rules(folder, project_name, rel_paths, &rules)
}

pub(super) fn read_project_files_for_attachment_with_rules(
    folder: &Path,
    project_name: &str,
    rel_paths: &[String],
    rules: &crate::config::RulesConfig,
) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut items: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in rel_paths.iter().take(6) {
        let rel = raw.trim().replace('\\', "/").trim_start_matches('/').to_string();
        if rel.is_empty()
            || has_parent_dir_component(&rel)
            || rel.starts_with('/')
            || Path::new(&rel).is_absolute()
        {
            errors.push(format!("{raw}: invalid relative path"));
            continue;
        }
        if crate::security::is_secret_rel_path(&rel) {
            errors.push(format!("{rel}: blocked secret file"));
            continue;
        }
        let abs = folder.join(&rel);
        let Ok(canon) = fs::canonicalize(&abs) else {
            errors.push(format!("{rel}: file not found"));
            continue;
        };
        if !canon.starts_with(&root_canon) || !canon.is_file() {
            errors.push(format!("{rel}: outside project folder or not a file"));
            continue;
        }
        if let Err(e) = crate::security::assert_read_allowed(rules, &rel, &canon, &rel) {
            errors.push(e.to_string());
            continue;
        }
        let Ok(meta) = fs::metadata(&canon) else {
            errors.push(format!("{rel}: cannot read metadata"));
            continue;
        };
        let len = meta.len();
        if len == 0 {
            errors.push(format!("{rel}: empty file"));
            continue;
        }
        if len > 32 * 1024 * 1024 {
            errors.push(format!("{rel}: exceeds 32 MB attachment limit"));
            continue;
        }
        match fs::read(&canon) {
            Ok(bytes) => {
                let ext = canon
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let mime = attachment_mime_from_ext(&ext);
                let fname = canon
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("attachment")
                    .to_string();
                items.push(json!({
                    "path": rel,
                    "filename": fname,
                    "mimeType": mime,
                    "size": len,
                    "data": base64_encode(&bytes),
                }));
            }
            Err(e) => errors.push(format!("{rel}: {e}")),
        }
    }
    if items.is_empty() {
        bail!(
            "No files could be prepared for attachment ({})",
            errors.join("; ")
        );
    }
    Ok(json!({
        "ok": true,
        "project": project_name,
        "items": items,
        "errors": errors,
    }))
}

pub(super) fn collect_latest_media_in_dirs(dirs: &[PathBuf]) -> Result<Value> {
    let mut best: Option<(std::time::SystemTime, PathBuf, &'static str, u64)> = None;
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for ent in walkdir::WalkDir::new(dir).max_depth(3).into_iter().flatten() {
            if !ent.file_type().is_file() {
                continue;
            }
            let p = ent.path();
            let Some(ext) = p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()) else {
                continue;
            };
            let Some(mime) = media_mime_from_ext(&ext) else {
                continue;
            };
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            let len = meta.len();
            if len == 0 || len > 32 * 1024 * 1024 {
                continue;
            }
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().map(|b| mtime > b.0).unwrap_or(true) {
                best = Some((mtime, p.to_path_buf(), mime, len));
            }
        }
    }
    let Some((_, path, mime, size)) = best else {
        bail!("No recent Studio capture or video recording found.");
    };
    let bytes = fs::read(&path)?;
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("studio-media")
        .to_string();
    Ok(json!({
        "ok": true,
        "filename": fname,
        "mimeType": mime,
        "size": size,
        "path": path.to_string_lossy(),
        "data": base64_encode(&bytes),
    }))
}

/// Validates and resolves capture filenames strictly inside `captures_dir()` for native CDP attachment.
pub(super) fn resolve_capture_attachment_paths(capture_names: &[String]) -> (Vec<String>, Vec<String>) {
    let cap_root = crate::config::captures_dir();
    resolve_capture_attachment_paths_in(&cap_root, capture_names)
}

pub(super) fn resolve_capture_attachment_paths_in(
    cap_root: &Path,
    capture_names: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut abs_paths: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in capture_names.iter().take(6) {
        let name = raw.trim();
        let Some(full) = crate::scene::resolve_capture_file(cap_root, name) else {
            errors.push(format!("{raw}: capture not found or invalid"));
            continue;
        };
        let Ok(meta) = fs::metadata(&full) else {
            errors.push(format!("{name}: cannot read metadata"));
            continue;
        };
        if meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
            errors.push(format!("{name}: invalid capture size"));
            continue;
        }
        let path_str = full.to_string_lossy().to_string();
        let clean = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str).to_string();
        abs_paths.push(clean);
    }
    (abs_paths, errors)
}

pub(super) fn read_capture_files_for_attachment(capture_names: &[String]) -> (Vec<Value>, Vec<String>) {
    let cap_root = crate::config::captures_dir();
    read_capture_files_for_attachment_in(&cap_root, capture_names)
}

pub(super) fn read_capture_files_for_attachment_in(
    cap_root: &Path,
    capture_names: &[String],
) -> (Vec<Value>, Vec<String>) {
    let mut items: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in capture_names.iter().take(6) {
        let name = raw.trim();
        let Some(full) = crate::scene::resolve_capture_file(cap_root, name) else {
            errors.push(format!("{raw}: capture not found or invalid"));
            continue;
        };
        let Ok(meta) = fs::metadata(&full) else {
            errors.push(format!("{name}: cannot read metadata"));
            continue;
        };
        let len = meta.len();
        if len == 0 || len > 32 * 1024 * 1024 {
            errors.push(format!("{name}: invalid capture size"));
            continue;
        }
        match fs::read(&full) {
            Ok(bytes) => {
                let ext = full
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let mime = attachment_mime_from_ext(&ext);
                let fname = full
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("capture.png")
                    .to_string();
                items.push(json!({
                    "path": fname,
                    "filename": fname,
                    "mimeType": mime,
                    "size": len,
                    "data": base64_encode(&bytes),
                }));
            }
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    (items, errors)
}

pub(super) fn collect_latest_studio_media() -> Result<Value> {
    let dirs = vec![
        crate::config::captures_dir(),
        easy_mcp_home().join("recordings"),
        std::env::temp_dir().join("rebound-recordings"),
    ];
    collect_latest_media_in_dirs(&dirs)
}
