use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use globset::GlobBuilder;
use regex::{Regex, RegexBuilder};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::config::{display_path, easy_mcp_home, RulesConfig};

pub fn sha256_hex(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn safe_equal(a: &str, b: &str) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn is_secret_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    ) {
        return false;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\.env|^\.netrc$|^\.npmrc$|^\.pypirc$|^id_(rsa|ed25519|ecdsa)|\.(pem|key|p12|pfx|kdbx)$|secret|credential|(^|[._-])tokens?(\.(json|txt)|$)|password|cookie",
        )
        .expect("valid secret regex")
    });
    re.is_match(segment)
}

pub fn is_secret_rel_path(rel: &str) -> bool {
    rel.split(['/', '\\']).any(is_secret_segment)
}

/// Lexical path normalization (resolves `.` and `..` without hitting the filesystem).
pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Canonicalizes `abs`, or the deepest existing ancestor if `abs` does not yet exist,
/// appending the remaining non-existent suffix.
pub fn realpath_or_ancestor(abs: &Path) -> PathBuf {
    let mut cur = abs.to_path_buf();
    let mut tail = Vec::new();
    let mut hops = 0;
    loop {
        if let Ok(canon) = fs::canonicalize(&cur) {
            let mut result = canon;
            for part in tail.into_iter().rev() {
                result.push(part);
            }
            return result;
        }
        // A link whose target does not exist yet: a write would create that target, so judge the target.
        if hops < 40 {
            if let Ok(target) = fs::read_link(&cur) {
                hops += 1;
                cur.pop();
                cur = normalize_lexical(&cur.join(target));
                continue;
            }
        }
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if !cur.pop() {
            return abs.to_path_buf();
        }
    }
}

pub fn resolve_in_project(project_root: &Path, input: &str, skip_jail: bool) -> Result<PathBuf> {
    if input.starts_with('@') {
        bail!("Read-only folder: {input} (the @ folders can be read, never written)");
    }
    let rel_input = if input.is_empty() { "." } else { input };
    let abs = normalize_lexical(&project_root.join(rel_input));
    if skip_jail {
        refuse_trailing_dot(rel_input, input)?;
        return Ok(abs);
    }
    jail_in(project_root, project_root, rel_input, input)
}

/// Windows drops the dots and spaces that end a name, unless the path starts with `\\?\`: `server.pem.` would open
/// `server.pem` under a name no rule knows.
fn refuse_trailing_dot(input: &str, shown: &str) -> Result<()> {
    let odd = |name: &str| name.ends_with(['.', ' ']) && !matches!(name, "." | "..");
    if cfg!(windows) && input.split(['/', '\\']).any(odd) {
        bail!("Path not allowed (a name ends with a dot or a space): {shown}");
    }
    Ok(())
}

pub fn resolve_read(
    project_root: &Path,
    read_only_folders: &HashMap<String, PathBuf>,
    input: &str,
    skip_jail: bool,
) -> Result<PathBuf> {
    if let Some(rest) = input.strip_prefix('@') {
        let mut parts = rest.splitn(2, ['/', '\\']);
        let name = parts.next().unwrap_or("");
        let sub = parts.next().unwrap_or(".");
        if name.is_empty() {
            let known: Vec<String> = read_only_folders.keys().map(|k| format!("@{k}")).collect();
            bail!(
                "Read-only folders: {}",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            );
        }
        let Some(root) = read_only_folders.get(name) else {
            let known: Vec<String> = read_only_folders.keys().map(|k| format!("@{k}")).collect();
            bail!(
                "Unknown read-only folder: @{name} (known: {})",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            );
        };
        return jail_in(project_root, root, if sub.is_empty() { "." } else { sub }, input);
    }
    resolve_in_project(project_root, input, skip_jail)
}

pub fn jail_in(project_root: &Path, root_dir: &Path, rel_input: &str, shown: &str) -> Result<PathBuf> {
    refuse_trailing_dot(rel_input, shown)?;
    let abs = normalize_lexical(&root_dir.join(rel_input));

    // Windows ADS (file::$DATA) — block cross-platform for NTFS safety, plus 8.3 short names (DIR~1) on Windows.
    // Check 8.3 short names on user input / relative path inside the project (never on ancestor
    // directories like %TEMP% containing RUNNER~1 on Windows CI runners).
    {
        // Without the `\\?\` prefix canonicalize adds, or its `C:` would count as a stream colon (same check as server.js).
        let s = crate::config::display_path(&abs);
        let lower = s.to_ascii_lowercase();
        if lower.contains("::$") || lower.contains("$data") {
            bail!("Path not allowed (stream or short name): {shown}");
        }
        #[cfg(target_os = "windows")]
        {
            if s.len() > 2 && s[2..].contains(':') {
                bail!("Path not allowed (stream or short name): {shown}");
            }
            static SHORT_RE: OnceLock<Regex> = OnceLock::new();
            let re = SHORT_RE.get_or_init(|| Regex::new(r"(?:^|[\\/])[^\\/]*~\d").unwrap());
            if re.is_match(rel_input) {
                bail!("Path not allowed (stream or short name): {shown}");
            }
        }
    }

    let is_lecture = root_dir != project_root;
    let canon_root = if is_lecture {
        root_dir.to_path_buf()
    } else {
        realpath_or_ancestor(project_root)
    };
    let abs_for_rel = if is_lecture {
        abs.clone()
    } else {
        let joined = canon_root.join(rel_input);
        normalize_lexical(&joined)
    };

    let rel = if let Ok(r) = abs_for_rel.strip_prefix(&canon_root) {
        r.to_path_buf()
    } else if let Ok(r) = abs.strip_prefix(root_dir) {
        r.to_path_buf()
    } else {
        bail!("Path escapes project folder: {shown}");
    };

    #[cfg(target_os = "windows")]
    {
        static SHORT_RE_REL: OnceLock<Regex> = OnceLock::new();
        let re = SHORT_RE_REL.get_or_init(|| Regex::new(r"(?:^|[\\/])[^\\/]*~\d").unwrap());
        let rel_str = rel.to_string_lossy();
        if re.is_match(&rel_str) {
            bail!("Path not allowed (stream or short name): {shown}");
        }
    }

    if is_lecture {
        for comp in rel.components() {
            if let Component::Normal(seg) = comp {
                if is_secret_segment(&seg.to_string_lossy()) {
                    bail!("Secret file is never lent: {shown}");
                }
            }
        }
        let real = realpath_or_ancestor(&abs);
        let first_seg = rel.components().next().map(|c| root_dir.join(c.as_os_str()));
        let inside_root = real.starts_with(realpath_or_ancestor(root_dir));
        let inside_first = first_seg
            .map(|f| real.starts_with(realpath_or_ancestor(&f)))
            .unwrap_or(false);
        if !inside_root && !inside_first {
            bail!("Path escapes project folder (external link): {shown}");
        }
        return Ok(abs);
    }

    let real = realpath_or_ancestor(&abs_for_rel);
    if !real.starts_with(&canon_root) {
        bail!("Path escapes project folder: {shown}");
    }
    Ok(abs_for_rel)
}

/// Blocks writes to `.git` internals, `.gitmodules`, `.gitattributes`, or `git~1` when shell is disabled.
pub fn assert_not_git_internal(project_root: &Path, abs: &Path, disable_shell: bool) -> Result<()> {
    if !disable_shell {
        return Ok(());
    }
    let canon_root = realpath_or_ancestor(project_root);
    let canon_abs = realpath_or_ancestor(abs);
    let candidates = [
        canon_abs.strip_prefix(&canon_root).ok(),
        abs.strip_prefix(project_root).ok(),
    ];
    for rel in candidates.into_iter().flatten() {
        let norm = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let segs: Vec<&str> = norm.split('/').collect();
        let has_git_short = segs
            .iter()
            .any(|s| s.starts_with("git~") && s.chars().nth(4).is_some_and(|c| c.is_ascii_digit()));
        if segs.contains(&".gitmodules")
            || segs.contains(&".gitattributes")
            || segs.contains(&".git")
            || has_git_short
        {
            bail!("Writing git internals is blocked while the shell is disabled");
        }
    }
    Ok(())
}

/// Returns a clean forward-slash relative path for display/logging.
pub fn rel_of(project_root: &Path, read_only_folders: &HashMap<String, PathBuf>, abs: &Path) -> String {
    let canon_root = realpath_or_ancestor(project_root);
    if let Ok(r) = abs.strip_prefix(&canon_root).or_else(|_| abs.strip_prefix(project_root)) {
        let s = r.to_string_lossy().replace('\\', "/");
        return if s.is_empty() { ".".to_string() } else { s };
    }
    for (name, dir) in read_only_folders {
        if let Ok(r) = abs.strip_prefix(dir) {
            let s = r.to_string_lossy().replace('\\', "/");
            return if s.is_empty() {
                format!("@{name}")
            } else {
                format!("@{name}/{s}")
            };
        }
    }
    abs.to_string_lossy().replace('\\', "/")
}

/// Returns true if an IP address is private, loopback, link-local, or otherwise non-public (SSRF protection).
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_v4(mapped);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || v6 == Ipv6Addr::LOCALHOST
        }
    }
}

fn is_private_v4(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        || (a == 100 && (64..=127).contains(&b)) // CGNAT / Tailscale 100.64.0.0/10
}

pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h == "::1" || h == "[::1]" || h.starts_with("[::1]:") {
        return true;
    }
    let bare = h.split(':').next().unwrap_or("");
    matches!(bare, "127.0.0.1" | "localhost")
}

pub fn host_allowed(host: &str, port: u16, public_url: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    let h = host.to_ascii_lowercase();
    if h == format!("127.0.0.1:{port}")
        || h == format!("localhost:{port}")
        || h == format!("[::1]:{port}")
        || h == "127.0.0.1"
        || h == "localhost"
        || h == "[::1]"
    {
        return true;
    }
    let bare = h.split(':').next().unwrap_or("");
    if bare.ends_with(".trycloudflare.com") || bare.ends_with(".ts.net") {
        return true;
    }
    if !public_url.is_empty() {
        if let Ok(u) = url::Url::parse(public_url) {
            if let Some(pub_host) = u.host_str() {
                let pub_port = u.port();
                let expected = match pub_port {
                    Some(p) => format!("{pub_host}:{p}").to_ascii_lowercase(),
                    None => pub_host.to_ascii_lowercase(),
                };
                if h == expected || h == pub_host.to_ascii_lowercase() {
                    return true;
                }
            }
        }
    }
    false
}

fn matches_glob_pattern(pattern: &str, path: &str) -> bool {
    let norm_pat = pattern.replace('\\', "/");
    let Ok(glob) = GlobBuilder::new(&norm_pat).case_insensitive(true).build() else {
        return false;
    };
    let matcher = glob.compile_matcher();
    matcher.is_match(path) || (!norm_pat.contains('/') && path.rsplit('/').next().is_some_and(|name| matcher.is_match(name)))
}

fn rule_matches_path(p: &str, path: &str, allow_substring: bool) -> bool {
    let has_regex_special = p
        .chars()
        .any(|c| matches!(c, '+' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\'));
    let looks_like_glob = p.contains("**")
        || (p.contains('*') && !has_regex_special && !p.contains(".*"));
    if looks_like_glob && matches_glob_pattern(p, path) {
        return true;
    }
    let pl = p.replace('\\', "/").to_ascii_lowercase();
    let path_l = path.to_ascii_lowercase();
    if is_full_path(p) && (path_l == pl || (allow_substring && path_l.contains(&pl))) {
        return true; // a Windows path is no regular expression
    }
    if has_regex_special || p.contains('*') || p.contains('?') {
        if let Ok(re) = RegexBuilder::new(p).case_insensitive(true).build() {
            return re.is_match(path);
        }
        if matches_glob_pattern(p, path) {
            return true;
        }
    }
    path_l == pl || path_l.ends_with(&format!("/{pl}")) || (allow_substring && path_l.contains(&pl))
}

fn is_full_path(p: &str) -> bool {
    p.starts_with(['/', '\\']) || p.as_bytes().get(1) == Some(&b':')
}

/// The project folder (or the lent folder `@name`), with its final slash, when `rel` is inside it.
fn root_above(rel: &str, abs: &str) -> Option<String> {
    let lent = rel.strip_prefix('@').map(|r| r.split_once('/').map_or("", |(_, inside)| inside));
    [Some(if rel == "." { "" } else { rel }), lent].into_iter().flatten().find_map(|inside| match inside {
        "" => Some(format!("{abs}/")),
        _ => abs.strip_suffix(inside).filter(|root| root.ends_with('/')).map(str::to_string),
    })
}

/// A rule is about what is inside the project: a folder above it with the same name would block everything.
/// Only a rule written as a full path looks above.
pub fn matches_rule_pattern(pattern: &str, rel: &str, abs: &str, allow_substring: bool) -> bool {
    let p = pattern.trim();
    if p.is_empty() {
        return false;
    }
    let rel_n = rel.replace('\\', "/");
    let abs_n = abs.replace('\\', "/");
    if rule_matches_path(p, &rel_n, allow_substring) {
        return true;
    }
    if !rule_matches_path(p, &abs_n, allow_substring) {
        return false;
    }
    match root_above(&rel_n, &abs_n) {
        // Would it match any file of the project? Then it is about the folders above.
        Some(root) if !is_full_path(p) => !rule_matches_path(p, &format!("{root}\u{1}"), allow_substring),
        _ => true,
    }
}

pub fn is_path_blocked_by_rules(rules: &RulesConfig, rel: &str, abs: &Path) -> bool {
    let abs_s = display_path(abs);
    rules
        .blocked_paths
        .iter()
        .any(|pat| matches_rule_pattern(pat, rel, &abs_s, true))
}

pub fn assert_read_allowed(rules: &RulesConfig, rel: &str, abs: &Path, shown: &str) -> Result<()> {
    if !rules.allow_secret_files && is_secret_rel_path(rel) {
        bail!("Secret file is never lent: {shown}");
    }
    if is_path_blocked_by_rules(rules, rel, abs) {
        bail!("Path blocked by rules: {shown}");
    }
    Ok(())
}

/// Validates and resolves project-relative file paths for background CDP browser uploads.
/// Rejects absolute paths, path traversal outside the project folder, secret files, blocked rules,
/// and missing/non-regular files. Returns `(rel_path, clean_abs_path)` pairs.
pub fn resolve_browser_upload_paths(
    project_root: &Path,
    rules: &RulesConfig,
    raw_paths: &[String],
    skip_jail: bool,
) -> Result<Vec<(String, String)>> {
    if raw_paths.is_empty() {
        bail!("Missing 'paths': provide at least one project-relative file path to upload");
    }
    let empty_ro = HashMap::new();
    let mut out = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            bail!("Empty file path in browser_upload 'paths'");
        }
        let p = Path::new(trimmed);
        if !skip_jail && (trimmed.starts_with('/') || trimmed.starts_with('\\') || p.is_absolute() || p.has_root()) {
            bail!("Absolute path not allowed for browser_upload (use project-relative paths): {trimmed}");
        }
        let abs = resolve_in_project(project_root, trimmed, skip_jail)?;
        let rel = rel_of(project_root, &empty_ro, &abs);
        assert_read_allowed(rules, &rel, &abs, trimmed)?;
        if !abs.is_file() {
            bail!("File not found (or not a regular file): {trimmed}");
        }
        out.push((rel, display_path(&abs)));
    }
    Ok(out)
}

pub fn assert_write_allowed(rules: &RulesConfig, rel: &str, abs: &Path, shown: &str) -> Result<()> {
    if is_path_blocked_by_rules(rules, rel, abs) {
        bail!("Path blocked by rules: {shown}");
    }
    let abs_s = display_path(abs);
    if rules
        .read_only_files
        .iter()
        .any(|pat| matches_rule_pattern(pat, rel, &abs_s, false))
    {
        bail!("Protected file cannot be modified: {shown}");
    }
    Ok(())
}

pub fn read_rule_warning(rules: &RulesConfig, rel: &str, abs: &Path) -> String {
    let abs_s = display_path(abs);
    if rules
        .warn_on_read
        .iter()
        .any(|pat| matches_rule_pattern(pat, rel, &abs_s, false))
    {
        format!("\n[rule note: protected/generated file ({rel}) - do not edit directly]")
    } else {
        String::new()
    }
}

/// Blocks shell commands that directly hijack the user's physical mouse cursor or steal window focus.
/// Deliberately skips dev/search commands (git, cargo, npm, node test-*, rg, grep, findstr, pytest)
/// so mentioning Win32/pyautogui symbols in source code or tests never causes false positives.
/// Dev/search/test commands that may legitimately mention input APIs in source or patterns.
fn is_dev_or_test_command(trimmed: &str) -> bool {
    static DEV_PREFIX_RE: OnceLock<Regex> = OnceLock::new();
    let dev_prefix = DEV_PREFIX_RE.get_or_init(|| {
        Regex::new(r#"(?i)^(?:git|cargo|rustc|npm|npx|pnpm|yarn|rg|grep|egrep|fgrep|findstr|select-string|pytest|jest|vitest)\b"#).unwrap()
    });
    if dev_prefix.is_match(trimmed) {
        return true;
    }
    static TEST_RUNNER_RE: OnceLock<Regex> = OnceLock::new();
    let test_runner = TEST_RUNNER_RE.get_or_init(|| {
        Regex::new(r#"(?i)^(?:node|pwsh|powershell(?:\.exe)?)\s+(?:[^\n]*\b)?(?:test[-_a-z0-9./\\]*\.(?:js|ps1)|-file\s+\S*test\S*)"#).unwrap()
    });
    test_runner.is_match(trimmed)
}

pub fn assert_command_respects_user_mouse(command: &str) -> Result<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() || is_dev_or_test_command(trimmed) {
        return Ok(());
    }
    static HIJACK_RE: OnceLock<Regex> = OnceLock::new();
    let hijack = HIJACK_RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)",
            r"(?:\b(?:SetCursorPos|mouse_event|SendInput)\s*\()",
            r"|(?:\[System\.Windows\.Forms\.Cursor\]::Position\s*=)",
            r"|(?:\.AppActivate\s*\()",
            r"|(?:\b(?:pyautogui|pydirectinput)\.(?:moveTo|moveRel|move|click|doubleClick|rightClick|mouseDown|mouseUp|dragTo|dragRel|scroll|hscroll|vscroll)\s*\()",
            r"|(?:\bpynput\.mouse\b)",
            r"|(?:(?:^|[\s;&|(])(?:xdotool|ydotool)\s+[^;&|\n]*\b(?:mousemove|mousemove_relative|click|mousedown|mouseup)\b)",
            r"|(?:(?:^|[\s;&|(])cliclick\s+)",
            r"|(?:(?:^|[\s;&|(])nircmd(?:\.exe)?\s+(?:setcursor|movecursor|sendmouse)\b)"
        )).unwrap()
    });
    if let Some(m) = hijack.find(trimmed) {
        bail!(
            "Blocked by rules.protectUserMouse (matched '{}'): moving or clicking the user's physical mouse or stealing focus is forbidden. Use virtual_mouse (independent background cursor overlay) or ext_call cua-driver with delivery_mode='background' + element_token / browser_click instead.",
            m.as_str().trim()
        );
    }
    Ok(())
}

/// Blocks shell commands that inject keystrokes into the user's physical keyboard stream or
/// rewrite their key state (same dev/test exemptions as the mouse guard).
pub fn assert_command_respects_user_keyboard(command: &str) -> Result<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() || is_dev_or_test_command(trimmed) {
        return Ok(());
    }
    static KEYS_RE: OnceLock<Regex> = OnceLock::new();
    let keys = KEYS_RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)",
            r"(?:\b(?:keybd_event|SendInput|SetKeyboardState|BlockInput)\s*\()",
            r"|(?:\.SendKeys\s*\()",
            r"|(?:\[System\.Windows\.Forms\.SendKeys\]::Send(?:Wait)?\s*\()",
            r"|(?:\b(?:pyautogui|pydirectinput)\.(?:write|typewrite|press|hotkey|keyDown|keyUp)\s*\()",
            r"|(?:\bpynput\.keyboard\b)",
            r"|(?:\bkeyboard\.(?:write|press|release|send|press_and_release)\s*\()",
            r"|(?:(?:^|[\s;&|(])(?:xdotool|ydotool)\s+[^;&|\n]*\b(?:type|key|keydown|keyup)\b)",
            r"|(?:(?:^|[\s;&|(])nircmd(?:\.exe)?\s+(?:sendkeypress|sendkey)\b)"
        ))
        .unwrap()
    });
    if let Some(m) = keys.find(trimmed) {
        bail!(
            "Blocked by rules.protectUserKeyboard (matched '{}'): typing through the user's physical keyboard or changing their key state is forbidden. Use virtual_mouse press_key / hotkey / type_text (independent background virtual keyboard) instead.",
            m.as_str().trim()
        );
    }
    Ok(())
}

fn text_opens_direct_devtools_active_port(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    if !low.contains("devtoolsactiveport") {
        return false;
    }
    static WS_CONNECT_RE: OnceLock<Regex> = OnceLock::new();
    let ws_re = WS_CONNECT_RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)",
            r"(?:ws://|wss://)",
            r"|(?:\bwebsocket\s*\.\s*create_connection\b)",
            r"|(?:\bwebsockets\s*\.\s*connect\b)",
            r"|(?:\bnew\s+websocket\s*\()",
            r"|(?:\bconnect_over_cdp\b|\bconnectovercdp\b)",
            r"|(?:\bcdpclient\s*\()",
            r"|(?:\btarget\.(?:gettargets|attachtotarget|createtarget)\b)",
            r"|(?:\bclientwebsocket\b)"
        ))
        .unwrap()
    });
    ws_re.is_match(text)
}

fn read_text_capped(path: &Path, max_bytes: usize) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > (max_bytes as u64) * 4 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let slice = &bytes[..bytes.len().min(max_bytes)];
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn collect_local_import_candidates(script_path: &Path, content: &str) -> Vec<PathBuf> {
    let Some(parent) = script_path.parent() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let ext = script_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "py" {
        static PY_IMP_RE: OnceLock<Regex> = OnceLock::new();
        let re = PY_IMP_RE.get_or_init(|| {
            Regex::new(r"(?m)^\s*(?:from\s+([A-Za-z_][A-Za-z0-9_]*)\s+import\b|import\s+([A-Za-z_][A-Za-z0-9_]*))").unwrap()
        });
        for cap in re.captures_iter(content) {
            let mod_name = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
            if !mod_name.is_empty() {
                let cand = parent.join(format!("{mod_name}.py"));
                if cand.is_file() {
                    out.push(cand);
                }
            }
        }
    } else if matches!(ext.as_str(), "js" | "mjs" | "cjs" | "ts") {
        static JS_IMP_RE: OnceLock<Regex> = OnceLock::new();
        let re = JS_IMP_RE.get_or_init(|| {
            Regex::new(r#"(?:require\s*\(\s*['"](\./[^'"]+)['"]\s*\)|from\s+['"](\./[^'"]+)['"])"#).unwrap()
        });
        for cap in re.captures_iter(content) {
            let raw = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
            if raw.is_empty() {
                continue;
            }
            let base = parent.join(raw);
            if base.is_file() {
                out.push(base);
                continue;
            }
            for suffix in ["js", "mjs", "cjs", "ts"] {
                let with_ext = base.with_extension(suffix);
                if with_ext.is_file() {
                    out.push(with_ext);
                    break;
                }
            }
        }
    }
    out
}

/// Blocks shell commands or local scripts that open a direct WebSocket to Chrome/Brave/Edge
/// `DevToolsActivePort` (every fresh handshake pops Chromium's "Allow remote debugging?" modal
/// on the user's screen). Guides agents to `web_agent_sessions`, `browser_upload`, or the
/// zero-popup `rebound-mcp cdp` multiplexer. Opt-out via `REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1`.
pub fn assert_command_respects_cdp_single_owner(command: &str, cwd: &Path) -> Result<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() || is_dev_or_test_command(trimmed) {
        return Ok(());
    }
    let env_bypass = std::env::var("REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if env_bypass
        || trimmed
            .to_ascii_uppercase()
            .contains("REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1")
    {
        return Ok(());
    }

    if text_opens_direct_devtools_active_port(trimmed) {
        bail!(
            "Blocked direct DevToolsActivePort WebSocket command: opening a raw WebSocket to Chrome/Brave/Edge DevToolsActivePort triggers Chromium's \"Allow remote debugging?\" modal on every call. Use web_agent_sessions, browser_upload, or `rebound-mcp cdp` (multiplexed through rebound-mcp's single already-approved bridge with zero popups) instead. Set REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1 only if you explicitly intend to trigger a browser approval modal."
        );
    }

    static INTERP_RE: OnceLock<Regex> = OnceLock::new();
    let interp_re = INTERP_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s;&|(])(?:python3?|py|node|bun|deno|pwsh|powershell)(?:\.exe)?\b")
            .unwrap()
    });
    if !interp_re.is_match(trimmed) {
        return Ok(());
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    static SCRIPT_PATH_RE: OnceLock<Regex> = OnceLock::new();
    let script_re = SCRIPT_PATH_RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s"'=])([^\s"'=;&|]+\.(?:py|js|mjs|cjs|ts|ps1))\b"#).unwrap()
    });
    for cap in script_re.captures_iter(trimmed) {
        if let Some(m) = cap.get(1) {
            let p = PathBuf::from(m.as_str());
            let resolved = if p.is_absolute() { p } else { cwd.join(p) };
            if resolved.is_file() {
                roots.push(resolved);
            }
        }
    }

    // Also inspect `python -c "sys.path.insert(0, '<dir>'); import <mod>"` local module imports.
    static SYSPATH_RE: OnceLock<Regex> = OnceLock::new();
    let syspath_re = SYSPATH_RE.get_or_init(|| {
        Regex::new(r#"sys\.path\.(?:insert\s*\(\s*\d+\s*,\s*|append\s*\(\s*)['"]([^'"]+)['"]"#)
            .unwrap()
    });
    static INLINE_IMP_RE: OnceLock<Regex> = OnceLock::new();
    let inline_imp_re = INLINE_IMP_RE.get_or_init(|| {
        Regex::new(r"\b(?:from\s+([A-Za-z_][A-Za-z0-9_]*)\s+import|import\s+([A-Za-z_][A-Za-z0-9_]*))\b")
            .unwrap()
    });
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    for cap in syspath_re.captures_iter(trimmed) {
        if let Some(m) = cap.get(1) {
            let d = PathBuf::from(m.as_str());
            let resolved = if d.is_absolute() { d } else { cwd.join(d) };
            if resolved.is_dir() {
                search_dirs.push(resolved);
            }
        }
    }
    if !search_dirs.is_empty() {
        for cap in inline_imp_re.captures_iter(trimmed) {
            let mod_name = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
            if mod_name.is_empty() || matches!(mod_name, "sys" | "os" | "json" | "time" | "pathlib") {
                continue;
            }
            for dir in &search_dirs {
                let cand = dir.join(format!("{mod_name}.py"));
                if cand.is_file() {
                    roots.push(cand);
                }
            }
        }
    }

    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut queue: Vec<(PathBuf, u8)> = roots.into_iter().take(4).map(|p| (p, 0)).collect();
    while let Some((path, depth)) = queue.pop() {
        let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !visited.insert(canon) || visited.len() > 8 {
            continue;
        }
        let Some(content) = read_text_capped(&path, 128 * 1024) else {
            continue;
        };
        if text_opens_direct_devtools_active_port(&content) {
            let label = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("script");
            bail!(
                "Blocked script '{label}' because it opens a direct WebSocket to Chrome/Brave/Edge DevToolsActivePort (which triggers Chromium's \"Allow remote debugging?\" modal on every call). Use web_agent_sessions, browser_upload, or `rebound-mcp cdp` (multiplexed through rebound-mcp's single already-approved bridge, zero popups) instead. Set REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1 to bypass intentionally."
            );
        }
        if depth == 0 {
            for child in collect_local_import_candidates(&path, &content).into_iter().take(4) {
                queue.push((child, 1));
            }
        }
    }

    Ok(())
}

pub fn assert_command_allowed(rules: &RulesConfig, command: &str) -> Result<()> {
    if rules.protect_user_mouse {
        assert_command_respects_user_mouse(command)?;
    }
    if rules.protect_user_keyboard {
        assert_command_respects_user_keyboard(command)?;
    }
    if rules.block_unsafe_git {
        static FORCE_RE: OnceLock<Regex> = OnceLock::new();
        static NOVERIFY_RE: OnceLock<Regex> = OnceLock::new();
        static ADD_ALL_RE: OnceLock<Regex> = OnceLock::new();
        let force_re = FORCE_RE.get_or_init(|| {
            Regex::new(r#"(?i)(?:^|[\s;&|(])git\s+(?:-C\s+(?:"[^"]+"|'[^']+'|\S+)\s+)*push\b[^;&|\n]*(?:\s|^)(-f|--force(?:-with-lease)?)(?:\s|=|$)"#).unwrap()
        });
        let noverify_re = NOVERIFY_RE.get_or_init(|| {
            Regex::new(r#"(?i)(?:^|[\s;&|(])git\s+[^;&|\n]*(?:\s|^)--no-verify(?:\s|$)"#).unwrap()
        });
        let add_all_re = ADD_ALL_RE.get_or_init(|| {
            Regex::new(r#"(?:^|[\s;&|(])git\s+(?:-C\s+(?:"[^"]+"|'[^']+'|\S+)\s+)*add\b[^;&|\n]*(?:\s|^)(-A|--all)(?:\s|$)"#).unwrap()
        });
        if force_re.is_match(command) || noverify_re.is_match(command) || add_all_re.is_match(command) {
            bail!("Unsafe git command blocked by rules (force-push, --no-verify, and git add -A are not allowed)");
        }
    }
    for pat in &rules.blocked_paths {
        if matches_rule_pattern(pat, command, command, true) {
            bail!("Command blocked by rules (blocked path): {pat}");
        }
    }
    for pat in &rules.blocked_commands {
        let matched = RegexBuilder::new(pat)
            .case_insensitive(true)
            .build()
            .map(|re| re.is_match(command))
            .unwrap_or_else(|_| command.to_ascii_lowercase().contains(&pat.to_ascii_lowercase()));
        if matched {
            bail!("Command blocked by rules");
        }
    }
    Ok(())
}

/// Where git finds a repository: its working folder, its own data, and the data shared between linked worktrees.
struct GitDirs {
    top: PathBuf,
    own: PathBuf,
    shared: PathBuf,
}

fn read_git_pointer(file: &Path, prefix: &str) -> Result<PathBuf> {
    let raw = fs::read_to_string(file).with_context(|| format!("Cannot read {}", display_path(file)))?;
    let target = raw.lines().next().and_then(|l| l.trim().strip_prefix(prefix)).map(str::trim).unwrap_or("");
    if target.is_empty() {
        bail!("Invalid Git pointer: {}", display_path(file));
    }
    Ok(realpath_or_ancestor(&normalize_lexical(&file.parent().unwrap_or(file).join(target))))
}

fn shared_git_dir(own: &Path) -> Result<PathBuf> {
    let pointer = own.join("commondir");
    if pointer.is_file() { read_git_pointer(&pointer, "") } else { Ok(own.to_path_buf()) }
}

/// Same test as git: a valid `HEAD`, `objects` and `refs`.
fn is_git_dir(dir: &Path) -> Result<bool> {
    let Ok(head) = fs::read(dir.join("HEAD")) else {
        return Ok(false);
    };
    let head = String::from_utf8_lossy(&head);
    let valid = match head.strip_prefix("ref:") {
        Some(target) => target.trim_start().starts_with("refs/"),
        None => head.trim().len() >= 40 && head.trim().chars().all(|c| c.is_ascii_hexdigit()),
    };
    let shared = shared_git_dir(dir)?;
    Ok(valid && shared.join("objects").exists() && shared.join("refs").exists())
}

/// Finds the repository git would use from `repo`, walking up like git does.
fn find_git_dirs(repo: &Path) -> Result<Option<GitDirs>> {
    let start = realpath_or_ancestor(repo);
    for top in start.ancestors() {
        let dot = top.join(".git");
        if dot.exists() {
            let own = if dot.is_file() { read_git_pointer(&dot, "gitdir:")? } else { realpath_or_ancestor(&dot) };
            if !is_git_dir(&own)? {
                bail!("{} is damaged: git refused on host", display_path(&dot));
            }
            let shared = shared_git_dir(&own)?;
            return Ok(Some(GitDirs { top: top.to_path_buf(), own, shared }));
        }
        if is_git_dir(top)? {
            bail!("{} holds Git data without a .git folder: git refused on host (needs user review)", display_path(top));
        }
    }
    Ok(None)
}

fn read_git_config(path: &Path) -> Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => bail!("Cannot read {}: {e}", display_path(path)),
    }
}

/// Every settings file of the repository itself (not the user's own `~/.gitconfig`).
fn git_config_text(repo: &Path) -> Result<String> {
    let Some(dirs) = find_git_dirs(repo)? else {
        return Ok(String::new());
    };
    let mut files = vec![dirs.shared.join("config"), dirs.shared.join("config.worktree")];
    if dirs.own != dirs.shared {
        files.push(dirs.own.join("config.worktree"));
    }
    let texts = files.iter().map(|p| read_git_config(p)).collect::<Result<Vec<_>>>()?;
    Ok(texts.join("\n"))
}

// A key may follow its section on the same line: `[core] sshCommand = ...`.
fn git_danger_re() -> &'static Regex {
    static DANGER_RE: OnceLock<Regex> = OnceLock::new();
    DANGER_RE.get_or_init(|| {
        Regex::new(r"(?im)(?:^|\])\s*(?:\[\s*(?:filter|include|includeif|pager|alias|protocol)\b|(?:[a-z0-9]*command|gitproxy|program|cmd|external|askpass|editor|pager|textconv|helper|proxy|uploadpack|receivepack|worktree)\s*=)").unwrap()
    })
}

fn check_git_config_text(cfg: &str) -> Result<()> {
    if let Some(m) = git_danger_re().find(cfg) {
        bail!(
            ".git/config contains \"{}\", which could launch a program: git refused on host (needs user review)",
            m.as_str().trim_start_matches(']').trim()
        );
    }
    Ok(())
}

/// What even `git status` would run: content filters, and other files pulled into the settings. The filter that
/// `git lfs install --local` writes is the one exception.
fn check_git_read_config(cfg: &str) -> Result<()> {
    static LFS_RE: OnceLock<Regex> = OnceLock::new();
    static READ_RE: OnceLock<Regex> = OnceLock::new();
    let lfs = LFS_RE.get_or_init(|| {
        Regex::new(r#"(?m)^\s*\[filter "lfs"\][ \t\r]*\n(?:[ \t]*(?:clean = git-lfs clean -- %f|smudge = git-lfs smudge (?:--skip )?-- %f|process = git-lfs filter-process(?: --skip)?|required = true)[ \t\r]*(?:\n|\z))+"#).unwrap()
    });
    let danger = READ_RE.get_or_init(|| {
        Regex::new(r#"(?im)(?:^|\])\s*(?:\[\s*(?:filter|include|includeif)\b|\[\s*lfs[\s".]+(?:customtransfer|extension)|(?:clean|smudge|process)\s*=)"#).unwrap()
    });
    if let Some(m) = danger.find(&lfs.replace_all(cfg, "\n")) {
        bail!(
            ".git/config contains \"{}\", which could launch a program: git refused on host (needs user review)",
            m.as_str().trim_start_matches(']').trim()
        );
    }
    Ok(())
}

/// Refuses a repository whose own settings would start a program on `git status` or `git diff`, submodules
/// included: git looks into each of them with its own settings.
fn assert_git_read_safe(repo: &Path, depth: usize) -> Result<()> {
    let Some(dirs) = find_git_dirs(repo)? else {
        return Ok(());
    };
    if depth > 20 {
        bail!("Submodules nested too deep in {}: git refused on host", display_path(&dirs.top));
    }
    let cfg = git_config_text(&dirs.top)?;
    check_git_read_config(&cfg)?;
    static WORKTREE_RE: OnceLock<Regex> = OnceLock::new();
    let moved = WORKTREE_RE.get_or_init(|| Regex::new(r"(?im)(?:^|\])\s*worktree\s*=\s*(.*?)\s*$").unwrap());
    if dirs.own == dirs.shared {
        for caps in moved.captures_iter(&cfg) {
            let target = normalize_lexical(&dirs.own.join(caps[1].trim_matches('"')));
            if realpath_or_ancestor(&target) != dirs.top {
                bail!(".git/config points at another folder ({}): git refused on host (needs user review)", &caps[1]);
            }
        }
    }
    let index = git_output(&dirs.top, &["ls-files", "--stage", "-z"], false, false, GIT_MAX)?;
    for sub in index.split('\0').filter_map(|e| e.strip_prefix("160000 ")).filter_map(|e| e.split_once('\t')) {
        let dir = dirs.top.join(sub.1);
        if dir.join(".git").exists() {
            assert_git_read_safe(&dir, depth + 1)?;
        }
    }
    Ok(())
}

/// A git command that lasts longer is stuck (network, sign-in window): it is stopped.
const GIT_MAX: Duration = Duration::from_secs(300);

/// Runs git on this computer for an agent. Unless the user allows it (`allow_unsafe`), a repository that would
/// start a program of its own is refused.
pub fn run_host_git(repo: &Path, args: &[&str], allow_unsafe: bool) -> Result<String> {
    if !allow_unsafe {
        assert_git_read_safe(repo, 0)?;
    }
    // Fetching missing objects on the fly would use the repository's own network settings.
    let may_fetch = allow_unsafe || git_config_text(repo).and_then(|cfg| check_git_config_text(&cfg)).is_ok();
    git_output(repo, args, allow_unsafe, may_fetch, GIT_MAX)
}

fn git_output(repo: &Path, args: &[&str], allow_hooks: bool, may_fetch: bool, limit: Duration) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo).args(["--no-pager", "-c", "core.pager=cat", "-c", "core.fsmonitor=false"]);
    if !allow_hooks {
        let no_hooks = easy_mcp_home().join("sans-hooks");
        let _ = fs::create_dir_all(&no_hooks);
        cmd.args(["-c", &format!("core.hooksPath={}", no_hooks.display()), "-c", "commit.gpgsign=false"]);
    }
    if !may_fetch {
        cmd.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "none");
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = cmd.spawn().context("failed to run git")?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(child.wait_with_output()));
    let out = match rx.recv_timeout(limit) {
        Ok(out) => out.context("failed to run git")?,
        Err(_) => {
            crate::platform::kill_process_tree(pid);
            bail!("git {} did not finish within {} s and was stopped", args.join(" "), limit.as_secs());
        }
    };
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(err.trim_end());
    }
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), text.trim());
    }
    Ok(text.trim_end().to_string())
}

pub fn assert_host_git_safe(repo: &Path, shown: &str) -> Result<()> {
    let dotgit = repo.join(".git");
    if !dotgit.exists() {
        bail!("No git repository in {shown}");
    }
    if !dotgit.is_dir() {
        bail!(".git is a file (linked worktree): git refused on host");
    }
    check_git_config_text(&git_config_text(repo)?)
}

/// Host git safety check for a server-managed session worktree: validates the main repo's
/// `.git/config` + `config.worktree`, ensures the worktree `.git` file points inside
/// `<main_repo>/.git/worktrees/`, and validates the worktree's own `config.worktree` if present.
pub fn assert_host_git_safe_managed_worktree(
    main_repo: &Path,
    wt_repo: &Path,
    shown: &str,
) -> Result<()> {
    assert_host_git_safe(main_repo, shown)?;
    let wt_dotgit = wt_repo.join(".git");
    if !wt_dotgit.is_file() {
        bail!("Managed session worktree is missing .git pointer in {shown}");
    }
    let resolved = read_git_pointer(&wt_dotgit, "gitdir:")?;
    let expected_parent = realpath_or_ancestor(&main_repo.join(".git").join("worktrees"));
    if !resolved.starts_with(&expected_parent) {
        bail!("Managed worktree .git pointer escapes repository admin dir: {shown}");
    }
    check_git_config_text(&git_config_text(wt_repo)?)
}

pub fn repo_hooks(repo: &Path, names: &[&str]) -> Vec<String> {
    static HOOKS_PATH_RE: OnceLock<Regex> = OnceLock::new();
    let re = HOOKS_PATH_RE.get_or_init(|| Regex::new(r"(?im)(?:^|\])\s*hookspath\s*=\s*(.+?)\s*$").unwrap());
    let cfg = git_config_text(repo).unwrap_or_default();
    let hooks_dir = if let Some(caps) = re.captures(&cfg) {
        let raw = caps[1].trim().trim_matches('"');
        let p = PathBuf::from(raw);
        if p.is_absolute() { p } else { repo.join(p) }
    } else {
        repo.join(".git").join("hooks")
    };
    names
        .iter()
        .filter(|n| hooks_dir.join(n).is_file())
        .map(|n| n.to_string())
        .collect()
}

#[cfg(test)]
mod rules_tests {
    use super::*;

    #[test]
    fn secret_allows_templates_blocks_env() {
        assert!(is_secret_segment(".env"));
        assert!(is_secret_segment(".env.local"));
        assert!(!is_secret_segment(".env.example"));
        assert!(!is_secret_segment(".env.sample"));
        assert!(!is_secret_segment(".env.template"));
    }

    #[test]
    fn a_rule_is_not_about_the_folders_above_the_project() {
        let hit = |pat: &str, rel: &str, abs: &str| matches_rule_pattern(pat, rel, abs, true);
        // The project sits below a folder that has the name of the rule (every temporary folder of a Mac is below /private).
        for (pat, rel, abs) in [
            ("private", "LOCKED.md", "/private/var/T/p/LOCKED.md"),
            ("private", ".", "/private/var/T/p"),
            ("private", "@ref/a.txt", "/private/ref/a.txt"),
            ("private", "@ref", "/private/ref"),
            ("projects", "src/a.rs", "D:/work/projects/x/src/a.rs"),
            ("**/private/**", "a.txt", "/private/var/T/p/a.txt"),
            ("priv.te/+", "a.txt", "/private/var/T/p/a.txt"),
        ] {
            assert!(!hit(pat, rel, abs), "{pat} blocks {abs}");
        }
        // Inside the project, across its own name, or written as a full path: still blocked.
        for (pat, rel, abs) in [
            ("private", "private/a.txt", "/private/var/T/p/private/a.txt"),
            ("private", "@ref/private/a.txt", "/data/ref/private/a.txt"),
            ("x/private", "private/a.txt", "D:/work/projects/x/private/a.txt"),
            ("**/private/**", "sub/private/a.txt", "/private/var/T/p/sub/private/a.txt"),
            ("D:/work/projects", "src/a.rs", "D:/work/projects/x/src/a.rs"),
            (r"D:\work\projects\x\src", "src/a.rs", "D:/work/projects/x/src/a.rs"),
            ("/private/var", "a.txt", "/private/var/T/p/a.txt"),
            ("private", "/private/other/a.txt", "/private/other/a.txt"),
        ] {
            assert!(hit(pat, rel, abs), "{pat} lets {abs} through");
        }
        assert!(matches_rule_pattern("D:/p/KEEP.md", "KEEP.md", "D:/p/KEEP.md", false), "a read-only file named by its full path");
    }

    #[test]
    fn rule_patterns_and_unsafe_git() {
        let mut r = RulesConfig::default();
        r.blocked_paths = vec!["private-dir".into(), r"\.obsidian".into(), "secrets/**".into(), "*.secret".into()];
        r.read_only_files = vec!["KANBAN.md".into(), "recu-verif.json".into()];
        r.warn_on_read = vec!["KANBAN.md".into()];
        r.blocked_commands = vec![r"\brm\s+-rf\s+/".into()];

        assert!(assert_read_allowed(&r, "private-dir/a.txt", Path::new("D:/p/private-dir/a.txt"), "private-dir/a.txt").is_err());
        assert!(assert_read_allowed(&r, ".obsidian/app.json", Path::new("D:/p/.obsidian/app.json"), ".obsidian/app.json").is_err());
        assert!(assert_read_allowed(&r, "secrets/nested/api.txt", Path::new("D:/p/secrets/nested/api.txt"), "secrets/nested/api.txt").is_err());
        assert!(assert_read_allowed(&r, "sub/token.secret", Path::new("D:/p/sub/token.secret"), "sub/token.secret").is_err());
        assert!(assert_read_allowed(&r, "src/main.rs", Path::new("D:/p/src/main.rs"), "src/main.rs").is_ok());
        assert!(assert_write_allowed(&r, "KANBAN.md", Path::new("D:/p/KANBAN.md"), "KANBAN.md").is_err());
        assert!(assert_write_allowed(&r, ".git/recu-verif.json", Path::new("D:/p/.git/recu-verif.json"), ".git/recu-verif.json").is_err());
        assert!(!read_rule_warning(&r, "KANBAN.md", Path::new("D:/p/KANBAN.md")).is_empty());

        assert!(assert_command_allowed(&r, "git push --force origin main").is_err());
        assert!(assert_command_allowed(&r, "git commit --no-verify -m x").is_err());
        assert!(assert_command_allowed(&r, "git add -A").is_err());
        assert!(assert_command_allowed(&r, "git add -- a.txt").is_ok());
        assert!(assert_command_allowed(&r, "rm -rf /tmp").is_err());

        // protect_user_mouse blocks physical mouse hijacking while preserving dev/search commands
        assert!(assert_command_allowed(&r, "python -c \"import pyautogui; pyautogui.click(100, 200)\"").is_err());
        assert!(assert_command_allowed(&r, "pwsh -Command \"[System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point(10,10)\"").is_err());
        assert!(assert_command_allowed(&r, "powershell -Command \"Add-Type ... SetCursorPos(10, 20)\"").is_err());
        assert!(assert_command_allowed(&r, "xdotool mousemove 100 200 click 1").is_err());
        assert!(assert_command_allowed(&r, "cliclick c:100,200").is_err());
        assert!(assert_command_allowed(&r, "nircmd setcursor 50 50").is_err());
        assert!(assert_command_allowed(&r, "rg SetCursorPos rust/src").is_ok());
        assert!(assert_command_allowed(&r, "git grep SendInput").is_ok());
        assert!(assert_command_allowed(&r, "cargo test --release").is_ok());
        assert!(assert_command_allowed(&r, "node test-rust.js").is_ok());
        r.protect_user_mouse = false;
        assert!(assert_command_allowed(&r, "cliclick c:100,200").is_ok());
        r.protect_user_mouse = true;

        // protect_user_keyboard blocks physical keystroke injection, not dev/search commands
        r.protect_user_mouse = false;
        assert!(assert_command_allowed(&r, "python -c \"import pyautogui; pyautogui.hotkey('ctrl', 's')\"").is_err());
        assert!(assert_command_allowed(&r, "python -c \"import pyautogui; pyautogui.write('hi')\"").is_err());
        assert!(assert_command_allowed(&r, "powershell -Command \"(New-Object -ComObject WScript.Shell).SendKeys('^s')\"").is_err());
        assert!(assert_command_allowed(&r, "pwsh -c \"[System.Windows.Forms.SendKeys]::SendWait('x')\"").is_err());
        assert!(assert_command_allowed(&r, "powershell -Command \"Add-Type ... keybd_event(0x11, 0, 0, 0)\"").is_err());
        assert!(assert_command_allowed(&r, "xdotool type hello").is_err());
        assert!(assert_command_allowed(&r, "xdotool key ctrl+s").is_err());
        assert!(assert_command_allowed(&r, "nircmd sendkeypress ctrl+s").is_err());
        assert!(assert_command_allowed(&r, "python -c \"import keyboard; keyboard.write('x')\"").is_err());
        assert!(assert_command_allowed(&r, "rg keybd_event rust/src").is_ok());
        assert!(assert_command_allowed(&r, "git grep SendKeys").is_ok());
        assert!(assert_command_allowed(&r, "echo keyboard shortcuts").is_ok());
        r.protect_user_keyboard = false;
        assert!(assert_command_allowed(&r, "xdotool type hello").is_ok());
        r.protect_user_keyboard = true;
        r.protect_user_mouse = true;

        assert!(assert_read_allowed(&r, ".env", Path::new("D:/p/.env"), ".env").is_err());
        r.allow_secret_files = true;
        assert!(assert_read_allowed(&r, ".env", Path::new("D:/p/.env"), ".env").is_ok());
    }

    #[test]
    fn jail_in_allows_short_name_ancestor_but_blocks_short_name_inside_project() {
        let root = std::env::temp_dir().join(format!("easy-mcp-RUNNER~1-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let ok_res = jail_in(&root, &root, "a.txt", "a.txt");
        assert!(ok_res.is_ok(), "unexpected error: {:?}", ok_res.err());
        #[cfg(target_os = "windows")]
        {
            assert!(jail_in(&root, &root, "GIT~1/config", "GIT~1/config").is_err());
            assert!(jail_in(&root, &root, "sub/DIR~1/x.txt", "sub/DIR~1/x.txt").is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_trailing_dot_or_space_never_opens_a_secret_file() {
        let dir = std::env::temp_dir().join(format!("rebound-dot-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        for name in ["server.pem", "sub/.netrc", "private.txt"] {
            fs::write(dir.join(name), "hidden").unwrap();
        }
        let rules = RulesConfig { blocked_paths: vec!["private.txt".into()], ..Default::default() };
        let mut leaks = Vec::new();
        for root in [dir.clone(), fs::canonicalize(&dir).unwrap()] {
            for name in ["server.pem.", "server.pem ", "sub/.netrc.", "private.txt.", "server.pem"] {
                let absolute = dir.join(name).to_string_lossy().into_owned();
                for (input, skip_jail) in [(name, false), (name, true), (&absolute, false), (&absolute, true)] {
                    let opened = resolve_read(&root, &HashMap::new(), input, skip_jail).and_then(|abs| {
                        assert_read_allowed(&rules, &rel_of(&root, &HashMap::new(), &abs), &abs, input)?;
                        Ok(fs::read_to_string(abs)?)
                    });
                    if opened.is_ok() {
                        let kind = if input == name { "relative" } else { "absolute" };
                        leaks.push(format!("{name:?} {kind} root={} skip_jail={skip_jail}", root == dir));
                    }
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);
        assert!(leaks.is_empty(), "opened:\n{}", leaks.join("\n"));
    }

    #[test]
    fn resolve_browser_upload_paths_enforces_jail_and_secrets() {
        let root = std::env::temp_dir().join(format!("easy-mcp-upload-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/ok.txt"), "hello").unwrap();
        std::fs::write(root.join(".env"), "SECRET=1").unwrap();

        let rules = RulesConfig::default();
        let ok = resolve_browser_upload_paths(&root, &rules, &["data/ok.txt".into()], false).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].0, "data/ok.txt");
        assert!(ok[0].1.ends_with("ok.txt"));

        assert!(resolve_browser_upload_paths(&root, &rules, &[".env".into()], false).is_err());
        assert!(resolve_browser_upload_paths(&root, &rules, &["../outside.txt".into()], false).is_err());
        assert!(resolve_browser_upload_paths(&root, &rules, &["/etc/passwd".into()], false).is_err());
        assert!(resolve_browser_upload_paths(&root, &rules, &["data/missing.txt".into()], false).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cdp_single_owner_guard_blocks_direct_devtools_active_port_scripts_and_allows_safe_commands() {
        let root = std::env::temp_dir().join(format!("easy-mcp-cdp-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(
            root.join("scripts/aistudio_nb3_cdp.py"),
            "import websocket\nws = f'ws://127.0.0.1:9224'\ndtap = 'DevToolsActivePort'\nwebsocket.create_connection(ws)\n",
        )
        .unwrap();
        std::fs::write(
            root.join("scripts/aistudio_audit_cdp.py"),
            "import aistudio_nb3_cdp as nb3\nprint('audit')\n",
        )
        .unwrap();
        std::fs::write(
            root.join("scripts/safe_helper.py"),
            "print('hello world')\n",
        )
        .unwrap();

        // Direct inline WebSocket to DevToolsActivePort is blocked
        assert!(assert_command_respects_cdp_single_owner(
            "python -c \"p=open('DevToolsActivePort').read(); import websocket; websocket.create_connection('ws://127.0.0.1:9224/x')\"",
            &root
        )
        .is_err());
        // Direct script calling DevToolsActivePort WebSocket is blocked
        assert!(assert_command_respects_cdp_single_owner(
            "python scripts/aistudio_nb3_cdp.py --inspect",
            &root
        )
        .is_err());
        // Wrapper script importing a sibling DevToolsActivePort helper is blocked
        assert!(assert_command_respects_cdp_single_owner(
            "python scripts/aistudio_audit_cdp.py inspect --target-id ABC",
            &root
        )
        .is_err());
        // Inline `python -c` adding scripts dir to sys.path and importing helper is blocked
        assert!(assert_command_respects_cdp_single_owner(
            "python -c \"import sys; sys.path.insert(0, 'scripts'); import aistudio_nb3_cdp as m; m.CDPClient()\"",
            &root
        )
        .is_err());

        // Safe scripts, plain reads, dev/test commands, and explicit opt-out remain allowed
        assert!(assert_command_respects_cdp_single_owner("python scripts/safe_helper.py", &root).is_ok());
        assert!(assert_command_respects_cdp_single_owner("rg DevToolsActivePort rust/src", &root).is_ok());
        assert!(assert_command_respects_cdp_single_owner("cat DevToolsActivePort", &root).is_ok());
        assert!(assert_command_respects_cdp_single_owner(
            "REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1 python scripts/aistudio_nb3_cdp.py",
            &root
        )
        .is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }
}
