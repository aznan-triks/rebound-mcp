//! Project & default MCP server icon resolution.
//!
//! Serves a public favicon/icon for web AI clients (Gemini, Claude, ChatGPT, browsers)
//! and builds MCP `serverInfo.icons` (2025-11-25 spec):
//! 1. Windows folder custom icon via `desktop.ini` (`IconResource` / `IconFile`).
//! 2. Conventional icon files inside the project folder (`favicon.*`, `icon.*`, `icone.*`, `logo.*`, `apple-touch-icon.png`).
//! 3. Fallback to the embedded default `rebound-mcp` logo (`rust/icone.ico` and its embedded PNG frames).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const DEFAULT_ICO: &[u8] = include_bytes!("../icone.ico");
const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;
const MAX_INLINE_DATA_URI_BYTES: usize = 48 * 1024;
const MAX_SITE_OVERLAY_DATA_URI_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct ResolvedIcon {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub ext: &'static str,
    #[cfg_attr(not(test), allow(dead_code))]
    pub is_project: bool,
}

/// Returns the default embedded 256px PNG frame for desktop launchers (Linux hicolor icon, etc.).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn default_png_256() -> Option<Vec<u8>> {
    extract_png_from_ico(DEFAULT_ICO, 256)
}

pub fn public_icon_subpath(pathname: &str) -> Option<&'static str> {
    let trimmed = pathname.trim_end_matches('/');
    const ROUTES: &[&str] = &[
        "/favicon.ico",
        "/icon",
        "/icon.ico",
        "/icon.png",
        "/icon.svg",
        "/apple-touch-icon.png",
        "/apple-touch-icon-precomposed.png",
        "/logo.png",
        "/logo.svg",
    ];
    for &route in ROUTES {
        if trimmed == route || trimmed.ends_with(route) {
            return Some(route);
        }
    }
    None
}

/// Minimal public HTML stub for tunneled root requests (`GET /` or `GET /<slug>/`)
/// so web AI clients and favicon scrapers discover the server icon via `<link rel="icon">`.
pub fn public_icon_discovery_html(slug: Option<&str>) -> String {
    let prefix = match slug.map(|s| s.trim_matches('/')).filter(|s| !s.is_empty()) {
        Some(s) => format!("/{s}"),
        None => String::new(),
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>rebound-mcp</title>\
<link rel=\"icon\" type=\"image/png\" sizes=\"256x256\" href=\"{prefix}/icon.png\">\
<link rel=\"icon\" type=\"image/x-icon\" href=\"{prefix}/favicon.ico\">\
<link rel=\"shortcut icon\" href=\"{prefix}/favicon.ico\">\
<link rel=\"apple-touch-icon\" href=\"{prefix}/apple-touch-icon.png\">\
<meta property=\"og:image\" content=\"{prefix}/icon.png\">\
</head><body></body></html>"
    )
}

fn mime_and_ext_for_path(p: &Path) -> Option<(&'static str, &'static str)> {
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ico" => Some(("image/x-icon", "ico")),
        "png" => Some(("image/png", "png")),
        "svg" => Some(("image/svg+xml; charset=utf-8", "svg")),
        "webp" => Some(("image/webp", "webp")),
        "jpg" | "jpeg" => Some(("image/jpeg", "jpg")),
        _ => None,
    }
}

fn read_icon_file(path: &Path) -> Option<ResolvedIcon> {
    let (mime, ext) = mime_and_ext_for_path(path)?;
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() as usize > MAX_ICON_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    Some(ResolvedIcon {
        bytes,
        mime,
        ext,
        is_project: true,
    })
}

fn decode_windows_1252(bytes: &[u8]) -> String {
    const CP1252_HIGH: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
        '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
        '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
        '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (0x80..=0x9F).contains(&b) {
            out.push(CP1252_HIGH[(b - 0x80) as usize]);
        } else {
            out.push(b as char);
        }
    }
    out
}

fn decode_ini_text(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let u16s: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let u16s: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        let slice = if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &raw[3..]
        } else {
            raw
        };
        match std::str::from_utf8(slice) {
            Ok(s) => s.to_string(),
            Err(_) => decode_windows_1252(slice),
        }
    }
}

fn parse_desktop_ini_icon_path(project_root: &Path) -> Option<PathBuf> {
    let ini_path = project_root.join("desktop.ini");
    let raw = fs::read(&ini_path).ok()?;
    let text = decode_ini_text(&raw);

    let mut in_shell_section = false;
    let mut icon_resource: Option<String> = None;
    let mut icon_file: Option<String> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            in_shell_section = sec.eq_ignore_ascii_case(".ShellClassInfo");
            continue;
        }
        if !in_shell_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("IconResource") && !val.is_empty() {
                icon_resource = Some(val.to_string());
            } else if key.eq_ignore_ascii_case("IconFile") && !val.is_empty() {
                icon_file = Some(val.to_string());
            }
        }
    }

    let raw_val = icon_resource.or(icon_file)?;
    // Strip trailing ",index" (e.g. "assets\\logo.ico,0" or "C:\\path\\icon.ico,-1")
    let path_part = match raw_val.rsplit_once(',') {
        Some((left, right)) if right.trim().parse::<i32>().is_ok() => left.trim(),
        _ => raw_val.trim(),
    };
    let clean = path_part.trim_matches('"').trim();
    if clean.is_empty() {
        return None;
    }

    // Expand basic %USERPROFILE% / %LOCALAPPDATA% / %APPDATA% if present
    let expanded = expand_simple_env(clean);
    let candidate = PathBuf::from(&expanded);
    let resolved = if candidate.is_absolute() {
        candidate
    } else {
        project_root.join(candidate)
    };
    // Only allow actual image files (skip shell32.dll / exe / non-image files)
    mime_and_ext_for_path(&resolved)?;
    is_public_icon(project_root, &resolved).then_some(resolved)
}

/// The icon is served without a token and its path comes from a project file: outside the project only true icon
/// formats are allowed, never a photo or a screenshot.
fn is_public_icon(project_root: &Path, file: &Path) -> bool {
    let (Ok(root), Ok(real)) = (fs::canonicalize(project_root), fs::canonicalize(file)) else {
        return false;
    };
    let is_icon = real
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ico") || e.eq_ignore_ascii_case("svg"));
    real.is_file() && (is_icon || real.starts_with(root))
}

fn expand_simple_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(rel_end) = input[i + 1..].find('%') {
                let var = &input[i + 1..i + 1 + rel_end];
                if !var.is_empty()
                    && var.len() <= 48
                    && var
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(' || c == ')' || c == ' ')
                {
                    if let Ok(val) = std::env::var(var).or_else(|_| std::env::var(var.to_ascii_uppercase())) {
                        out.push_str(&val);
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Extract the smallest embedded PNG frame from a multi-size `.ico` that fits within `max_bytes`.
fn extract_smallest_png_from_ico(ico: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<&[u8]> = None;
    for i in 0..count {
        let base = 6 + i * 16;
        let size = u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]]) as usize;
        let offset = u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]]) as usize;
        if size < 8 || size > max_bytes || offset.checked_add(size).is_none_or(|end| end > ico.len()) {
            continue;
        }
        let slice = &ico[offset..offset + size];
        if !slice.starts_with(b"\x89PNG\r\n\x1a\n") {
            continue;
        }
        if best.is_none_or(|b| slice.len() < b.len()) {
            best = Some(slice);
        }
    }
    best.map(|s| s.to_vec())
}

/// Extract an embedded PNG frame from a multi-size `.ico` buffer, preferring `preferred_size`.
pub fn extract_png_from_ico(ico: &[u8], preferred_size: u32) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }

    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let base = 6 + i * 16;
        let w = if ico[base] == 0 { 256u32 } else { ico[base] as u32 };
        let size = u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]]) as usize;
        let offset = u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]]) as usize;
        if size < 8 || offset.checked_add(size).is_none_or(|end| end > ico.len()) {
            continue;
        }
        let slice = &ico[offset..offset + size];
        if !slice.starts_with(b"\x89PNG\r\n\x1a\n") {
            continue;
        }
        let diff = w.abs_diff(preferred_size);
        match best {
            None => best = Some((diff, slice)),
            Some((best_diff, _)) if diff < best_diff => best = Some((diff, slice)),
            _ => {}
        }
    }
    best.map(|(_, s)| s.to_vec())
}

/// Parse KDE/Dolphin `.directory` file (`[Desktop Entry]` -> `Icon=<path>`) on Linux/Unix.
fn parse_linux_directory_icon_path(project_root: &Path) -> Option<PathBuf> {
    let dir_file = project_root.join(".directory");
    let text = fs::read_to_string(&dir_file).ok()?;
    let mut in_entry = false;
    let mut icon_val: Option<String> = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            in_entry = sec.eq_ignore_ascii_case("Desktop Entry");
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("Icon") && !v.trim().is_empty() {
                icon_val = Some(v.trim().trim_matches('"').to_string());
                break;
            }
        }
    }
    let clean = icon_val?;
    let expanded = if let Some(rest) = clean.strip_prefix("~/") {
        crate::config::user_home().join(rest)
    } else {
        let p = PathBuf::from(&clean);
        if p.is_absolute() {
            p
        } else {
            project_root.join(p)
        }
    };
    mime_and_ext_for_path(&expanded)?;
    is_public_icon(project_root, &expanded).then_some(expanded)
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let low = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut search_from = 0;
    while let Some(pos) = low[search_from..].find(&needle) {
        let abs = search_from + pos;
        let prev_ok = abs == 0
            || tag.as_bytes()[abs - 1].is_ascii_whitespace()
            || tag.as_bytes()[abs - 1] == b'<';
        if !prev_ok {
            search_from = abs + needle.len();
            continue;
        }
        let after = tag[abs + needle.len()..].trim_start();
        if let Some(rest) = after.strip_prefix('"') {
            return rest.split('"').next().map(|s| s.trim().to_string());
        }
        if let Some(rest) = after.strip_prefix('\'') {
            return rest.split('\'').next().map(|s| s.trim().to_string());
        }
        return after
            .split(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .next()
            .map(|s| s.trim().to_string());
    }
    None
}

/// Discover a site/project icon declared via `<link rel="icon" href="...">` in common entry HTML files.
fn parse_html_link_icon(project_root: &Path, root_canon: Option<&Path>) -> Option<PathBuf> {
    const HTML_CANDIDATES: &[&str] = &[
        "index.html",
        "public/index.html",
        "src/index.html",
        "app/index.html",
        "site/index.html",
        "web/index.html",
        "interface/index.html",
    ];
    for rel_html in HTML_CANDIDATES {
        let html_path = project_root.join(rel_html);
        if !html_path.is_file() {
            continue;
        }
        let raw = match fs::read(&html_path) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let slice = &raw[..raw.len().min(24 * 1024)];
        let text = String::from_utf8_lossy(slice);
        let low = text.to_ascii_lowercase();
        let html_dir = html_path.parent().unwrap_or(project_root);
        let mut idx = 0;
        while let Some(start) = low[idx..].find("<link") {
            let abs = idx + start;
            let Some(end_rel) = text[abs..].find('>') else {
                break;
            };
            let tag = &text[abs..=abs + end_rel];
            idx = abs + end_rel + 1;
            let Some(rel_val) = extract_html_attr(tag, "rel") else {
                continue;
            };
            let rel_low = rel_val.to_ascii_lowercase();
            let is_icon_rel = rel_low
                .split_whitespace()
                .any(|tok| matches!(tok, "icon" | "apple-touch-icon" | "apple-touch-icon-precomposed"))
                || rel_low == "shortcut icon";
            if !is_icon_rel {
                continue;
            }
            let Some(href_raw) = extract_html_attr(tag, "href") else {
                continue;
            };
            let href = href_raw.split(['?', '#']).next().unwrap_or("").trim();
            if href.is_empty()
                || href.starts_with("http://")
                || href.starts_with("https://")
                || href.starts_with("data:")
                || href.starts_with("//")
            {
                continue;
            }
            let rel_clean = href.trim_start_matches("./").trim_start_matches('/');
            if rel_clean.is_empty() || rel_clean.contains("..") {
                continue;
            }
            let try_paths = if href.starts_with('/') {
                vec![
                    project_root.join("public").join(rel_clean),
                    project_root.join("static").join(rel_clean),
                    project_root.join(rel_clean),
                    html_dir.join(rel_clean),
                ]
            } else {
                vec![html_dir.join(rel_clean), project_root.join(rel_clean)]
            };
            for cand in try_paths {
                if !cand.is_file() || mime_and_ext_for_path(&cand).is_none() {
                    continue;
                }
                if let (Some(rc), Ok(cc)) = (root_canon, fs::canonicalize(&cand)) {
                    if !cc.starts_with(rc) {
                        continue;
                    }
                }
                return Some(cand);
            }
        }
    }
    None
}

/// Resolve a custom icon from the project folder (Windows `desktop.ini`, Linux `.directory`, conventional icon files, or HTML `<link rel="icon">`).
pub fn resolve_project_icon(project_root: &Path) -> Option<ResolvedIcon> {
    if let Some(ini_icon) = parse_desktop_ini_icon_path(project_root) {
        if let Some(ic) = read_icon_file(&ini_icon) {
            return Some(ic);
        }
    }
    if let Some(dir_icon) = parse_linux_directory_icon_path(project_root) {
        if let Some(ic) = read_icon_file(&dir_icon) {
            return Some(ic);
        }
    }

    let root_canon = fs::canonicalize(project_root).ok();
    const NAMES: &[&str] = &[
        "favicon.ico",
        "favicon.png",
        "favicon.svg",
        "favicon.webp",
        "icon.ico",
        "icon.png",
        "icon.svg",
        "icon.webp",
        "icone.ico",
        "icone.png",
        "icone.svg",
        "icone.webp",
        "logo.ico",
        "logo.png",
        "logo.svg",
        "logo.webp",
        "apple-touch-icon.png",
    ];
    const SUBDIRS: &[&str] = &[
        "",
        "public",
        "static",
        "assets",
        "app",
        "src",
        "src/assets",
        "icons",
        "images",
        "img",
        "media",
        "medias",
        "medias/icone",
        "web",
        "site",
        "client/public",
        "frontend/public",
        "static/img",
        "public/images",
        "assets/images",
        "assets/icons",
        "interface",
        "rust",
    ];

    for sub in SUBDIRS {
        let dir = if sub.is_empty() {
            project_root.to_path_buf()
        } else {
            project_root.join(sub)
        };
        if !dir.is_dir() {
            continue;
        }
        for name in NAMES {
            let cand = dir.join(name);
            if !cand.is_file() {
                continue;
            }
            // Prevent symlink escapes outside the project folder
            if let (Some(rc), Ok(cc)) = (&root_canon, fs::canonicalize(&cand)) {
                if !cc.starts_with(rc) {
                    continue;
                }
            }
            if let Some(ic) = read_icon_file(&cand) {
                return Some(ic);
            }
        }
    }

    if let Some(html_icon) = parse_html_link_icon(project_root, root_canon.as_deref()) {
        if let Some(ic) = read_icon_file(&html_icon) {
            return Some(ic);
        }
    }
    None
}

/// Resolve the HTTP icon response for a public icon route (`/favicon.ico`, `/icon.png`, etc.).
pub fn resolve_http_icon(project_root: &Path, pathname: &str) -> ResolvedIcon {
    let wants_png = matches!(
        pathname,
        "/icon.png" | "/apple-touch-icon.png" | "/apple-touch-icon-precomposed.png" | "/logo.png"
    );

    if let Some(proj) = resolve_project_icon(project_root) {
        if wants_png && proj.ext == "ico" {
            if let Some(png) = extract_png_from_ico(&proj.bytes, 256) {
                return ResolvedIcon {
                    bytes: png,
                    mime: "image/png",
                    ext: "png",
                    is_project: true,
                };
            }
        }
        return proj;
    }

    if wants_png {
        if let Some(png) = extract_png_from_ico(DEFAULT_ICO, 256) {
            return ResolvedIcon {
                bytes: png,
                mime: "image/png",
                ext: "png",
                is_project: false,
            };
        }
    }
    ResolvedIcon {
        bytes: DEFAULT_ICO.to_vec(),
        mime: "image/x-icon",
        ext: "ico",
        is_project: false,
    }
}

/// Standard base64 encoder (RFC 4648) with zero extra dependencies.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn resolved_icon_to_data_url(proj: &ResolvedIcon, max_bytes: usize) -> Option<(String, &'static str, Option<&'static str>)> {
    if proj.ext == "ico" {
        if let Some(png) = extract_png_from_ico(&proj.bytes, 64) {
            if png.len() <= max_bytes {
                return Some((
                    format!("data:image/png;base64,{}", base64_encode(&png)),
                    "image/png",
                    Some("64x64"),
                ));
            }
        }
        if let Some(png) = extract_smallest_png_from_ico(&proj.bytes, max_bytes) {
            return Some((
                format!("data:image/png;base64,{}", base64_encode(&png)),
                "image/png",
                None,
            ));
        }
        if proj.bytes.len() <= max_bytes {
            return Some((
                format!("data:image/x-icon;base64,{}", base64_encode(&proj.bytes)),
                "image/x-icon",
                None,
            ));
        }
        return None;
    }
    if proj.bytes.len() <= max_bytes {
        let clean_mime = proj.mime.split(';').next().unwrap_or(proj.mime).trim();
        return Some((
            format!("data:{clean_mime};base64,{}", base64_encode(&proj.bytes)),
            clean_mime,
            None,
        ));
    }
    None
}

/// Default `rebound-mcp` logo as a compact 64×64 PNG data URI for web site overlays (AI Studio, Gemini Web).
pub fn default_icon_data_url() -> String {
    if let Some(png64) = extract_png_from_ico(DEFAULT_ICO, 64) {
        return format!("data:image/png;base64,{}", base64_encode(&png64));
    }
    format!("data:image/x-icon;base64,{}", base64_encode(DEFAULT_ICO))
}

/// Fast TTL-cached check telling whether a project folder has a custom folder/project icon
/// (vs falling back to the generic `rebound-mcp` logo).
pub fn has_project_icon(project_root: &Path) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Instant, bool)>>> = OnceLock::new();
    const TTL: Duration = Duration::from_secs(30);
    if project_root.as_os_str().is_empty() {
        return false;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = project_root.to_path_buf();
    if let Ok(guard) = cache.lock() {
        if let Some((ts, val)) = guard.get(&key) {
            if ts.elapsed() < TTL {
                return *val;
            }
        }
    }
    let found = resolve_project_icon(project_root).is_some();
    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 256 {
            guard.retain(|_, (ts, _)| ts.elapsed() < TTL);
        }
        guard.insert(key, (Instant::now(), found));
    }
    found
}

/// Resolve a project folder's icon as an inline `data:` URI plus whether it came from a custom
/// folder/project icon (`true`) rather than the default `rebound-mcp` logo (`false`).
pub fn project_icon_data_url_with_flag(project_root: &Path) -> (String, bool) {
    if let Some(proj) = resolve_project_icon(project_root) {
        if let Some((uri, _, _)) = resolved_icon_to_data_url(&proj, MAX_SITE_OVERLAY_DATA_URI_BYTES) {
            return (uri, true);
        }
    }
    (default_icon_data_url(), false)
}

/// Build the MCP `serverInfo.icons` array (2025-11-25 spec) for `initialize`.
/// Uses the project folder's icon when present, falling back to the default `rebound-mcp` logo.
pub fn mcp_server_icons(project_root: &Path, public_url: &str) -> Vec<Value> {
    let mut icons = Vec::new();
    let base = public_url.trim().trim_end_matches('/');
    let has_http_base = base.starts_with("https://") || base.starts_with("http://");

    if let Some(proj) = resolve_project_icon(project_root) {
        if has_http_base {
            if proj.ext == "ico" && extract_png_from_ico(&proj.bytes, 256).is_some() {
                icons.push(json!({
                    "src": format!("{base}/icon.png"),
                    "mimeType": "image/png",
                    "sizes": ["256x256"]
                }));
            }
            let route = match proj.ext {
                "svg" => "icon.svg",
                "png" => "icon.png",
                "ico" => "favicon.ico",
                _ => "icon",
            };
            let clean_mime = proj.mime.split(';').next().unwrap_or(proj.mime).trim();
            icons.push(json!({
                "src": format!("{base}/{route}"),
                "mimeType": clean_mime
            }));
        }
        if let Some((uri, mime, size_opt)) = resolved_icon_to_data_url(&proj, MAX_INLINE_DATA_URI_BYTES) {
            let mut obj = json!({
                "src": uri,
                "mimeType": mime
            });
            if let Some(sz) = size_opt {
                obj["sizes"] = json!([sz]);
            }
            icons.push(obj);
        }
        if !icons.is_empty() {
            return icons;
        }
    }

    // Default rebound-mcp icon
    if has_http_base {
        icons.push(json!({
            "src": format!("{base}/icon.png"),
            "mimeType": "image/png",
            "sizes": ["256x256"]
        }));
    }
    if let Some(png64) = extract_png_from_ico(DEFAULT_ICO, 64) {
        icons.push(json!({
            "src": format!("data:image/png;base64,{}", base64_encode(&png64)),
            "mimeType": "image/png",
            "sizes": ["64x64"]
        }));
    }
    icons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tokenless_icon_route_never_serves_a_photo_from_outside_the_project() {
        let project = temp_dir("public-in");
        let outside = temp_dir("public-out");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&outside).unwrap();
        for f in [project.join("logo.png"), outside.join("photo.png"), outside.join("app.ico")] {
            fs::write(f, b"x").unwrap();
        }
        assert!(is_public_icon(&project, &project.join("logo.png")));
        assert!(is_public_icon(&project, &outside.join("app.ico")));
        assert!(!is_public_icon(&project, &outside.join("photo.png")));
        let climbing = project.join("..").join(outside.file_name().unwrap()).join("photo.png");
        assert!(!is_public_icon(&project, &climbing));
        let _ = fs::remove_dir_all(&project);
        let _ = fs::remove_dir_all(&outside);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "rebound-icon-test-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn default_ico_yields_embedded_png_frames() {
        let png64 = extract_png_from_ico(DEFAULT_ICO, 64).expect("64px PNG frame");
        assert!(png64.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png64.len() < MAX_INLINE_DATA_URI_BYTES);
        let png256 = extract_png_from_ico(DEFAULT_ICO, 256).expect("256px PNG frame");
        assert!(png256.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn empty_project_falls_back_to_default_icon() {
        let dir = temp_dir("empty");
        let ico = resolve_http_icon(&dir, "/favicon.ico");
        assert!(!ico.is_project);
        assert_eq!(ico.mime, "image/x-icon");

        let png = resolve_http_icon(&dir, "/icon.png");
        assert!(!png.is_project);
        assert_eq!(png.mime, "image/png");
        assert!(png.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let base = format!("{}://{}/proj", "https", "example.invalid");
        let icons = mcp_server_icons(&dir, &base);
        assert!(icons.iter().any(|v| v["src"] == format!("{base}/icon.png")));
        assert!(icons
            .iter()
            .any(|v| v["src"].as_str().unwrap_or("").starts_with("data:image/png;base64,")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_favicon_and_desktop_ini_take_priority() {
        let dir = temp_dir("custom");
        let fake_png = b"\x89PNG\r\n\x1a\nproject-png";
        fs::write(dir.join("favicon.png"), fake_png).unwrap();
        let ic = resolve_http_icon(&dir, "/favicon.ico");
        assert!(ic.is_project);
        assert_eq!(ic.mime, "image/png");
        assert_eq!(ic.bytes, fake_png);

        // desktop.ini overrides conventional project files
        let fake_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        fs::write(dir.join("folder-badge.svg"), fake_svg).unwrap();
        fs::write(
            dir.join("desktop.ini"),
            "[.ShellClassInfo]\r\nIconResource=folder-badge.svg,0\r\n",
        )
        .unwrap();
        let ic2 = resolve_http_icon(&dir, "/favicon.ico");
        assert!(ic2.is_project);
        assert_eq!(ic2.ext, "svg");
        assert_eq!(ic2.bytes, fake_svg);

        // UTF-16 LE desktop.ini is also supported
        let utf16_txt = "[.ShellClassInfo]\r\nIconResource=folder-badge.svg,0\r\n";
        let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
        for u in utf16_txt.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(dir.join("desktop.ini"), utf16_bytes).unwrap();
        let ic3 = resolve_http_icon(&dir, "/icon.png");
        assert!(ic3.is_project);
        assert_eq!(ic3.bytes, fake_svg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_directory_icon_is_resolved() {
        let dir = temp_dir("kde-dir");
        let fake_png = b"\x89PNG\r\n\x1a\nkde-folder-icon";
        fs::write(dir.join("custom-folder.png"), fake_png).unwrap();
        fs::write(
            dir.join(".directory"),
            "[Desktop Entry]\nIcon=./custom-folder.png\n",
        )
        .unwrap();
        let ic = resolve_http_icon(&dir, "/favicon.ico");
        assert!(ic.is_project);
        assert_eq!(ic.mime, "image/png");
        assert_eq!(ic.bytes, fake_png);
        assert!(default_png_256().is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_icon_subpaths_and_html_discovery_work() {
        assert_eq!(public_icon_subpath("/favicon.ico"), Some("/favicon.ico"));
        assert_eq!(public_icon_subpath("/mcp/favicon.ico"), Some("/favicon.ico"));
        assert_eq!(public_icon_subpath("/mcp/secret-token/icon.png"), Some("/icon.png"));
        assert_eq!(public_icon_subpath("/mcp/secret-token"), None);

        let html = public_icon_discovery_html(Some("easy-mcp"));
        assert!(html.contains("href=\"/easy-mcp/icon.png\""));
        assert!(html.contains("href=\"/easy-mcp/favicon.ico\""));
        let root_html = public_icon_discovery_html(None);
        assert!(root_html.contains("href=\"/icon.png\""));
    }

    #[test]
    fn project_ico_exposes_png_first_in_server_info_icons() {
        let dir = temp_dir("ico-png-first");
        fs::write(dir.join("favicon.ico"), DEFAULT_ICO).unwrap();
        let base = format!("{}://{}/demo", "https", "example.invalid");
        let icons = mcp_server_icons(&dir, &base);
        assert!(!icons.is_empty());
        assert_eq!(icons[0]["src"], format!("{base}/icon.png"));
        assert_eq!(icons[0]["mimeType"], "image/png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn website_html_link_icon_and_cp1252_desktop_ini_work() {
        let dir = temp_dir("site-html-icon");
        fs::create_dir_all(dir.join("img")).unwrap();
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
        fs::write(dir.join("img").join("brand-mark.svg"), svg).unwrap();
        fs::write(
            dir.join("index.html"),
            "<!doctype html><html><head><link rel=\"icon\" href=\"/img/brand-mark.svg?v=2\"></head></html>",
        )
        .unwrap();
        let ic = resolve_project_icon(&dir).expect("HTML link icon should resolve");
        assert_eq!(ic.ext, "svg");
        assert_eq!(ic.bytes, svg);
        let (data_url, is_custom) = project_icon_data_url_with_flag(&dir);
        assert!(data_url.starts_with("data:image/svg+xml;base64,"));
        assert!(is_custom);
        assert!(has_project_icon(&dir));
        let empty_dir = temp_dir("empty-flag");
        let (def_url, def_custom) = project_icon_data_url_with_flag(&empty_dir);
        assert!(def_url.starts_with("data:image/"));
        assert!(!def_custom);
        assert!(!has_project_icon(&empty_dir));
        let _ = fs::remove_dir_all(&empty_dir);
        let _ = fs::remove_dir_all(&dir);

        // Windows-1252 encoded desktop.ini with accented filename
        let dir2 = temp_dir("cp1252-ini");
        let png = b"\x89PNG\r\n\x1a\naccented";
        fs::write(dir2.join("ic\u{00F4}ne.png"), png).unwrap();
        let mut raw_ini = b"[.ShellClassInfo]\r\nIconResource=ic".to_vec();
        raw_ini.push(0xF4); // Latin small letter o with circumflex in Windows-1252
        raw_ini.extend_from_slice(b"ne.png,0\r\n");
        fs::write(dir2.join("desktop.ini"), raw_ini).unwrap();
        let ic2 = resolve_project_icon(&dir2).expect("CP1252 desktop.ini should resolve");
        assert_eq!(ic2.bytes, png);
        let _ = fs::remove_dir_all(&dir2);

        // BMP-only .ico (no embedded PNG) still produces inline data:image/x-icon fallback
        let dir3 = temp_dir("bmp-ico");
        let fake_bmp_ico = [0u8, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 40, 0, 0, 0, 22, 0, 0, 0];
        fs::write(dir3.join("favicon.ico"), fake_bmp_ico).unwrap();
        let icons3 = mcp_server_icons(&dir3, "");
        assert_eq!(icons3.len(), 1);
        assert_eq!(icons3[0]["mimeType"], "image/x-icon");
        assert!(icons3[0]["src"].as_str().unwrap_or("").starts_with("data:image/x-icon;base64,"));
        let _ = fs::remove_dir_all(&dir3);
    }
}
