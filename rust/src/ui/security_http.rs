use super::*;

pub(super) fn split_origin_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let s = tok.trim();
        if !s.is_empty() && !s.contains('\r') && !s.contains('\n') && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    out
}

/// Splits comma/semicolon/newline-separated settings lists while preserving internal spaces
/// (required for paths like `C:\Program Files\...` and commands like `git push --force`).
pub(super) fn split_comma_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| matches!(c, ',' | ';' | '\n' | '\r')) {
        let s = tok.trim();
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    out
}

pub(super) fn configured_ui_string_list(key: &str) -> Vec<String> {
    let cfg = load_config();
    let Some(val) = cfg.get("ui").and_then(|v| v.get(key)) else {
        return Vec::new();
    };
    if let Some(arr) = val.as_array() {
        let mut out = Vec::new();
        for item in arr {
            if let Some(s) = item.as_str() {
                for clean in split_origin_list(s) {
                    if !out.contains(&clean) {
                        out.push(clean);
                    }
                }
            }
        }
        return out;
    }
    if let Some(s) = val.as_str() {
        return split_origin_list(s);
    }
    Vec::new()
}

pub(super) fn effective_embed_origins(state: &UiState) -> String {
    let mut list = configured_ui_string_list("embedOrigins");
    for s in &state.cli_embed_origins {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list.join(" ")
}

pub(super) fn effective_cors_origins(state: &UiState) -> Vec<String> {
    let mut list = configured_ui_string_list("corsOrigins");
    for s in &state.cli_cors_origins {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list
}

pub(super) fn effective_allowed_hosts(state: &UiState) -> Vec<String> {
    let mut list = configured_ui_string_list("allowedHosts");
    for s in &state.cli_allowed_hosts {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list
}

pub(super) fn configured_read_only_token() -> Option<String> {
    let cfg = load_config();
    cfg.get("ui")
        .and_then(|v| v.get("readOnlyToken"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.len() >= 16)
        .map(str::to_string)
}

pub(super) fn host_without_port(host: &str) -> &str {
    let h = host.trim();
    if let Some(rest) = h.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &h[..=end + 1];
        }
    }
    h.rsplit_once(':').map(|(left, _)| left).unwrap_or(h)
}

pub(super) fn is_allowed_ui_host(host: &str, port: u16, bind_host: &str, allowed: &[String]) -> bool {
    let h = host.trim();
    if h.is_empty() {
        return false;
    }
    let expected_ip = format!("127.0.0.1:{port}");
    let expected_lh = format!("localhost:{port}");
    let expected_v6 = format!("[::1]:{port}");
    if h.eq_ignore_ascii_case(&expected_ip)
        || h.eq_ignore_ascii_case(&expected_lh)
        || h.eq_ignore_ascii_case(&expected_v6)
    {
        return true;
    }
    if !bind_host.is_empty() && bind_host != "0.0.0.0" && bind_host != "::" {
        let expected_bind = format!("{bind_host}:{port}");
        if h.eq_ignore_ascii_case(&expected_bind) {
            return true;
        }
    }
    let bare = host_without_port(h);
    for entry in allowed {
        let pat = entry.trim();
        if pat.is_empty() {
            continue;
        }
        if pat == "*" || h.eq_ignore_ascii_case(pat) || bare.eq_ignore_ascii_case(pat) {
            return true;
        }
        if let Some(suffix) = pat.strip_prefix("*.") {
            let low = bare.to_ascii_lowercase();
            let suf_low = suffix.to_ascii_lowercase();
            if low == suf_low || low.ends_with(&format!(".{suf_low}")) {
                return true;
            }
        }
    }
    false
}

pub(super) fn cors_origin_for(origin: &str, allowed: &[String]) -> Option<String> {
    let o = origin.trim();
    if o.is_empty() || o.contains('\r') || o.contains('\n') {
        return None;
    }
    for entry in allowed {
        let pat = entry.trim();
        if pat == "*" {
            return Some("*".to_string());
        }
        if pat.eq_ignore_ascii_case(o) {
            return Some(o.to_string());
        }
    }
    None
}

pub(super) fn apply_ui_cors(resp: &mut Response, req_origin: Option<&str>, allowed: &[String]) {
    let Some(origin) = req_origin else {
        return;
    };
    let Some(allow_val) = cors_origin_for(origin, allowed) else {
        return;
    };
    if let Ok(v) = allow_val.parse() {
        resp.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    resp.headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS".parse().unwrap());
    resp.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "X-Token, Authorization, Content-Type".parse().unwrap(),
    );
    resp.headers_mut().insert(header::VARY, "Origin".parse().unwrap());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AuthScope {
    Admin,
    ReadOnly,
}

pub(super) fn extract_request_token<'a>(
    headers: &'a HeaderMap,
    query: &'a HashMap<String, String>,
    allow_query: bool,
) -> &'a str {
    if let Some(v) = headers
        .get("x-token")
        .or_else(|| headers.get("x-easy-mcp-token"))
        .and_then(|v| v.to_str().ok())
    {
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    if allow_query {
        if let Some(t) = query.get("t").map(String::as_str) {
            if !t.is_empty() {
                return t;
            }
        }
    }
    ""
}

pub(super) fn authenticate_ui_request(
    state: &UiState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    allow_query: bool,
) -> Option<AuthScope> {
    let tok = extract_request_token(headers, query, allow_query);
    if tok.is_empty() {
        return None;
    }
    if safe_equal(tok, &state.token) {
        return Some(AuthScope::Admin);
    }
    if let Some(ro) = configured_read_only_token() {
        if safe_equal(tok, &ro) {
            return Some(AuthScope::ReadOnly);
        }
    }
    None
}

pub(super) fn ui_security_headers(resp: &mut Response, embed_origins: &str) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    resp.headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    let ancestors = if embed_origins.trim().is_empty() {
        "frame-ancestors 'self'".to_string()
    } else {
        format!("frame-ancestors 'self' {}", embed_origins.trim())
    };
    let csp = format!(
        "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; frame-src http://127.0.0.1:* http://localhost:*; media-src 'self' blob:; {ancestors}"
    );
    if let Ok(val) = csp.parse() {
        resp.headers_mut().insert(header::CONTENT_SECURITY_POLICY, val);
    }
}
