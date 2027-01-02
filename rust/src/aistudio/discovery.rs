use super::*;

// ---- Browser CDP Discovery & Dedicated Window Launcher ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CdpEndpoint {
    pub browser: String,
    pub port: u16,
    pub ws_path: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub window_titles: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenBrowserWindow {
    pub hwnd: u64,
    pub pid: u32,
    pub browser_id: String,
    pub browser_name: String,
    pub profile: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cdp_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedTabInfo {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub browser: String,
}

pub fn normalize_browser_family(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() || low == "auto" {
        return "auto".to_string();
    }
    if low.contains("librewolf") {
        return "librewolf".to_string();
    }
    if low.contains("waterfox") {
        return "waterfox".to_string();
    }
    if low.contains("firefox") || low.contains("gecko") {
        return "firefox".to_string();
    }
    if low == "zen" || low.contains("zen browser") || low.contains("zen (") {
        return "zen".to_string();
    }
    if low.contains("brave") {
        return "brave".to_string();
    }
    if low.contains("edge") || low.contains("msedge") {
        return "edge".to_string();
    }
    if low.contains("vivaldi") {
        return "vivaldi".to_string();
    }
    if low.contains("chromium") {
        return "chromium".to_string();
    }
    if low.contains("chrome") {
        return "chrome".to_string();
    }
    low
}

pub fn endpoint_identity_key(ep: &CdpEndpoint) -> String {
    if let Some(pid) = ep.pid.filter(|&p| p > 0) {
        format!("pid:{pid}")
    } else {
        format!("port:{}", ep.port)
    }
}

pub fn deduplicate_cdp_endpoints(endpoints: Vec<CdpEndpoint>) -> Vec<CdpEndpoint> {
    let mut found = Vec::with_capacity(endpoints.len());
    let mut seen_ports: HashSet<u16> = HashSet::new();
    let mut seen_pids: HashSet<u32> = HashSet::new();
    for ep in endpoints {
        if !seen_ports.insert(ep.port) {
            continue;
        }
        if let Some(pid) = ep.pid.filter(|&p| p > 0) {
            if !seen_pids.insert(pid) {
                continue;
            }
        }
        found.push(ep);
    }
    found
}

pub(super) fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
    let mut lines = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let path = lines.next()?.to_string();
    if port == 0 || !path.starts_with('/') {
        return None;
    }
    Some((port, path))
}

pub(super) fn candidate_devtools_active_port_files() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut push_candidate = |label: String, path: PathBuf| {
        let norm = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
        if seen_paths.insert(norm) {
            out.push((label, path));
        }
    };
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            push_candidate("Chrome".into(), base.join(r"Google\Chrome\User Data\DevToolsActivePort"));
            push_candidate("Edge".into(), base.join(r"Microsoft\Edge\User Data\DevToolsActivePort"));
            push_candidate("Brave".into(), base.join(r"BraveSoftware\Brave-Browser\User Data\DevToolsActivePort"));
            push_candidate("Vivaldi".into(), base.join(r"Vivaldi\User Data\DevToolsActivePort"));
            push_candidate("Edge Beta".into(), base.join(r"Microsoft\Edge Beta\User Data\DevToolsActivePort"));
            push_candidate("Chrome Beta".into(), base.join(r"Google\Chrome Beta\User Data\DevToolsActivePort"));
            push_candidate("Chrome Canary".into(), base.join(r"Google\Chrome SxS\User Data\DevToolsActivePort"));
            push_candidate("Chromium".into(), base.join(r"Chromium\User Data\DevToolsActivePort"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let sup = home.join("Library/Application Support");
            push_candidate("Chrome".into(), sup.join("Google/Chrome/DevToolsActivePort"));
            push_candidate("Edge".into(), sup.join("Microsoft Edge/DevToolsActivePort"));
            push_candidate("Brave".into(), sup.join("BraveSoftware/Brave-Browser/DevToolsActivePort"));
            push_candidate("Chromium".into(), sup.join("Chromium/DevToolsActivePort"));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = dirs::home_dir() {
            let cfg = home.join(".config");
            push_candidate("Chrome".into(), cfg.join("google-chrome/DevToolsActivePort"));
            push_candidate("Edge".into(), cfg.join("microsoft-edge/DevToolsActivePort"));
            push_candidate("Brave".into(), cfg.join("BraveSoftware/Brave-Browser/DevToolsActivePort"));
            push_candidate("Chromium".into(), cfg.join("chromium/DevToolsActivePort"));
        }
    }
    for (label, folder) in [
        ("AI Studio Window", "aistudio-browser"),
        ("Brave (AI Studio)", "aistudio-browser-brave"),
        ("Edge (AI Studio)", "aistudio-browser-edge"),
        ("Vivaldi (AI Studio)", "aistudio-browser-vivaldi"),
        ("Chromium (AI Studio)", "aistudio-browser-chromium"),
    ] {
        push_candidate(label.into(), easy_mcp_home().join(folder).join("DevToolsActivePort"));
    }
    // Dynamically include any running Chromium instance with a custom --user-data-dir=...
    for (label, user_data_dir) in crate::platform::discover_chromium_custom_user_data_dirs() {
        push_candidate(label, user_data_dir.join("DevToolsActivePort"));
    }
    out
}

/// Folder where the browser behind this endpoint keeps its profiles.
pub fn browser_data_dir_of(ep: &CdpEndpoint) -> Option<PathBuf> {
    candidate_devtools_active_port_files().into_iter().find_map(|(_, file)| {
        let (port, path) = parse_devtools_active_port(&std::fs::read_to_string(&file).ok()?)?;
        (port == ep.port && path == ep.ws_path).then(|| file.parent().map(PathBuf::from))?
    })
}

/// Address and data folder of the running browser that listens on this port.
pub(crate) fn running_browser(port: u16, family: &str) -> Option<(String, PathBuf)> {
    candidate_devtools_active_port_files().into_iter().filter(|(label, _)| normalize_browser_family(label) == family).find_map(|(_, file)| {
        let (found, ws_path) = parse_devtools_active_port(&std::fs::read_to_string(&file).ok()?)?;
        (found == port).then(|| Some((ws_path, file.parent()?.to_path_buf())))?
    })
}

/// Same folder for every browser the user may have, running or not (Rebound's own windows left out).
pub fn browser_data_dirs() -> Vec<PathBuf> {
    let ours = easy_mcp_home();
    let all = candidate_devtools_active_port_files().into_iter().filter_map(|(_, f)| f.parent().map(PathBuf::from));
    all.filter(|d| !d.starts_with(&ours)).collect()
}

/// Validates that a live process owning a `DevToolsActivePort` TCP port actually belongs to a
/// Chromium-family browser (and matches the expected browser family when specific), rejecting
/// stale `DevToolsActivePort` files whose ephemeral port was later recycled by an unrelated app.
pub fn process_name_matches_expected_browser(proc_name: &str, expected_browser: &str) -> bool {
    let Some(actual_label) = crate::platform::chromium_browser_label_from_proc_name(proc_name) else {
        return false;
    };
    let expected_fam = normalize_browser_family(expected_browser);
    if expected_fam.is_empty()
        || expected_fam == "auto"
        || expected_fam == "chromium"
        || expected_fam == "ai studio window"
        || expected_fam == "custom"
    {
        return true;
    }
    let actual_fam = normalize_browser_family(actual_label);
    actual_fam == expected_fam
}

pub(super) async fn tcp_port_open(port: u16) -> bool {
    tokio::time::timeout(
        Duration::from_millis(120),
        TcpStream::connect(format!("{LOOPBACK_HOST}:{port}")),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
}

pub(super) fn is_likely_web_browser_targets(targets: &[Value]) -> bool {
    let pages: Vec<&str> = targets
        .iter()
        .filter(|t| t["type"].as_str() == Some("page"))
        .map(|t| t["url"].as_str().unwrap_or(""))
        .collect();
    if pages.is_empty() {
        return true;
    }
    pages.iter().any(|u| {
        let low = u.trim().to_ascii_lowercase();
        low.is_empty()
            || low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with("chrome://")
            || low.starts_with("chrome-extension://")
            || low.starts_with("edge://")
            || low.starts_with("brave://")
            || low.starts_with("vivaldi://")
            || low.starts_with("about:")
            || low.starts_with("devtools://")
            || low.starts_with("file://")
    })
}

pub(super) async fn probe_http_ws_path(client: &reqwest::Client, port: u16) -> Option<String> {
    let url = loopback_url(port, "/json/version");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(220))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let ws_url = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str())?;
    let parsed = url::Url::parse(ws_url).ok()?;
    Some(parsed.path().to_string())
}

/// Resolves the canonical browser label for an HTTP CDP endpoint without letting
/// Chromium's generic `/json/version` `"Browser": "Chrome/..."` string overwrite
/// the actual browser process (`Brave`, `Edge`, `Vivaldi`, etc.) or specific hint label.
pub fn resolve_http_cdp_browser_label(
    hint_label: &str,
    proc_label: Option<&str>,
    json_browser: Option<&str>,
) -> String {
    if let Some(pl) = proc_label.map(str::trim).filter(|s| !s.is_empty()) {
        return pl.to_string();
    }
    let hint_trim = hint_label.trim();
    let hint_fam = normalize_browser_family(hint_trim);
    let hint_is_specific = !hint_trim.is_empty()
        && !matches!(
            hint_fam.as_str(),
            "" | "auto" | "chromium" | "custom" | "explicit cdp" | "ai studio window"
        );
    if hint_is_specific {
        return hint_trim.to_string();
    }
    if let Some(jb) = json_browser.map(str::trim).filter(|s| !s.is_empty()) {
        return jb.to_string();
    }
    if !hint_trim.is_empty() {
        hint_trim.to_string()
    } else {
        "Chromium".to_string()
    }
}

pub async fn probe_http_cdp_port(client: &reqwest::Client, port: u16, label: &str) -> Option<CdpEndpoint> {
    let url = loopback_url(port, "/json/version");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(220))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let ws_url = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str())?;
    let parsed = url::Url::parse(ws_url).ok()?;
    // Skip embedded Electron/CEF apps (e.g. TeamSpeak tsui://) whose pages are not web browser tabs
    if let Ok(list_resp) = client
        .get(&loopback_url(port, "/json/list"))
        .timeout(Duration::from_millis(220))
        .send()
        .await
    {
        if list_resp.status().is_success() {
            if let Ok(Value::Array(targets)) = list_resp.json::<Value>().await {
                if !is_likely_web_browser_targets(&targets) {
                    return None;
                }
            }
        }
    }
    let resolved_port = parsed.port().unwrap_or(port);
    let pid = listening_pid(resolved_port);
    let proc_label = pid
        .and_then(crate::platform::process_name_for_pid)
        .and_then(|pn| crate::platform::chromium_browser_label_from_proc_name(&pn));
    let json_browser = val
        .get("Browser")
        .and_then(|v| v.as_str())
        .map(|s| s.split('/').next().unwrap_or(label).trim().to_string())
        .filter(|s| !s.is_empty());
    let browser = resolve_http_cdp_browser_label(label, proc_label, json_browser.as_deref());
    Some(CdpEndpoint {
        browser,
        port: resolved_port,
        ws_path: parsed.path().to_string(),
        source: format!("http:{port}"),
        pid,
        profiles: Vec::new(),
        window_titles: Vec::new(),
    })
}

/// The browser behind a port an agent names. The everyday browser only says its port in a file, which
/// `discover_cdp_endpoints(Some(port))` skips once the port itself has not answered: hence the search without a port.
pub async fn cdp_endpoints_on_port(port: u16) -> Result<Vec<CdpEndpoint>> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(800))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    if let Some(ep) = probe_http_cdp_port(&client, port, "Explicit CDP").await {
        return Ok(vec![ep]);
    }
    let mut found = discover_cdp_endpoints(None).await;
    found.retain(|ep| ep.port == port);
    if found.is_empty() {
        bail!("No Chromium CDP endpoint responded on 127.0.0.1:{port}");
    }
    Ok(found)
}

pub async fn discover_cdp_endpoints(preferred_port: Option<u16>) -> Vec<CdpEndpoint> {
    discover_cdp_endpoints_excluding(preferred_port, &HashSet::new()).await
}

pub async fn discover_cdp_endpoints_excluding(
    preferred_port: Option<u16>,
    skip_ports: &HashSet<u16>,
) -> Vec<CdpEndpoint> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(350))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // Probe preferred port, DevToolsActivePort entries, and fallback HTTP ports concurrently.
    let mut join_set: tokio::task::JoinSet<(usize, Option<CdpEndpoint>)> = tokio::task::JoinSet::new();
    let mut priority: usize = 0;

    let mut probed_ports: HashSet<u16> = skip_ports.clone();
    if let Some(p) = preferred_port.filter(|&p| p > 0) {
        probed_ports.insert(p);
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, p, "Custom").await) });
    }

    for (browser, file_path) in candidate_devtools_active_port_files() {
        if let Ok(raw) = fs::read_to_string(&file_path) {
            if let Some((port, ws_path)) = parse_devtools_active_port(&raw) {
                if !probed_ports.insert(port) {
                    continue;
                }
                let idx = priority;
                priority += 1;
                let c = client.clone();
                let browser_name = browser;
                join_set.spawn(async move {
                    if !tcp_port_open(port).await {
                        return (idx, None);
                    }
                    let pid = listening_pid(port);
                    // Reject stale DevToolsActivePort files whose ephemeral port was recycled by an
                    // unrelated process or a different browser family.
                    if let Some(owner_pid) = pid {
                        if let Some(proc_name) = crate::platform::process_name_for_pid(owner_pid) {
                            if !process_name_matches_expected_browser(&proc_name, &browser_name) {
                                return (idx, None);
                            }
                        }
                    }
                    // If an HTTP CDP /json/version endpoint responds on this port with a different
                    // ws_path, the DevToolsActivePort file is stale (another app now owns the port).
                    // If it responds with the SAME ws_path, this instance was launched with
                    // `--remote-debugging-port` (no approval modal) -> classify as `http:<port>` so
                    // we never spawn the UIA modal approver or treat it as prompted.
                    // Note: chrome://inspect/#remote-debugging does not serve /json/version -> None -> prompted.
                    let source = if let Some(live_ws_path) = probe_http_ws_path(&c, port).await {
                        if live_ws_path != ws_path {
                            return (idx, None);
                        }
                        format!("http:{port}")
                    } else {
                        "DevToolsActivePort".to_string()
                    };
                    (
                        idx,
                        Some(CdpEndpoint {
                            browser: browser_name,
                            port,
                            ws_path,
                            source,
                            pid,
                            profiles: Vec::new(),
                            window_titles: Vec::new(),
                        }),
                    )
                });
            }
        }
    }

    for port in [9222u16, DEFAULT_LAUNCH_CDP_PORT, 9223] {
        if !probed_ports.insert(port) {
            continue;
        }
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, port, "Chromium").await) });
    }

    // Also probe any other loopback TCP port owned by a running Chromium-family process
    // (discovers multi-instance browsers launched with custom --remote-debugging-port=<N>).
    for (port, _pid, label) in crate::platform::chromium_loopback_listeners() {
        if !probed_ports.insert(port) {
            continue;
        }
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, port, &label).await) });
    }

    let mut ranked: Vec<(usize, CdpEndpoint)> = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, Some(ep))) = res {
            let is_explicit = preferred_port == Some(ep.port);
            if !is_explicit
                && ep
                    .pid
                    .map(crate::platform::is_third_party_automation_chromium_pid)
                    .unwrap_or(false)
            {
                continue;
            }
            ranked.push((idx, ep));
        }
    }
    ranked.sort_by_key(|(idx, _)| *idx);

    deduplicate_cdp_endpoints(ranked.into_iter().map(|(_, ep)| ep).collect())
}
