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

pub(super) fn candidate_devtools_active_port_files() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            out.push(("Chrome", base.join(r"Google\Chrome\User Data\DevToolsActivePort")));
            out.push(("Edge", base.join(r"Microsoft\Edge\User Data\DevToolsActivePort")));
            out.push(("Brave", base.join(r"BraveSoftware\Brave-Browser\User Data\DevToolsActivePort")));
            out.push(("Vivaldi", base.join(r"Vivaldi\User Data\DevToolsActivePort")));
            out.push(("Edge Beta", base.join(r"Microsoft\Edge Beta\User Data\DevToolsActivePort")));
            out.push(("Chrome Beta", base.join(r"Google\Chrome Beta\User Data\DevToolsActivePort")));
            out.push(("Chrome Canary", base.join(r"Google\Chrome SxS\User Data\DevToolsActivePort")));
            out.push(("Chromium", base.join(r"Chromium\User Data\DevToolsActivePort")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let sup = home.join("Library/Application Support");
            out.push(("Chrome", sup.join("Google/Chrome/DevToolsActivePort")));
            out.push(("Edge", sup.join("Microsoft Edge/DevToolsActivePort")));
            out.push(("Brave", sup.join("BraveSoftware/Brave-Browser/DevToolsActivePort")));
            out.push(("Chromium", sup.join("Chromium/DevToolsActivePort")));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = dirs::home_dir() {
            let cfg = home.join(".config");
            out.push(("Chrome", cfg.join("google-chrome/DevToolsActivePort")));
            out.push(("Edge", cfg.join("microsoft-edge/DevToolsActivePort")));
            out.push(("Brave", cfg.join("BraveSoftware/Brave-Browser/DevToolsActivePort")));
            out.push(("Chromium", cfg.join("chromium/DevToolsActivePort")));
        }
    }
    for (label, folder) in [
        ("AI Studio Window", "aistudio-browser"),
        ("Brave (AI Studio)", "aistudio-browser-brave"),
        ("Edge (AI Studio)", "aistudio-browser-edge"),
        ("Vivaldi (AI Studio)", "aistudio-browser-vivaldi"),
        ("Chromium (AI Studio)", "aistudio-browser-chromium"),
    ] {
        out.push((label, easy_mcp_home().join(folder).join("DevToolsActivePort")));
    }
    out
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

pub(super) async fn probe_http_cdp_port(client: &reqwest::Client, port: u16, label: &str) -> Option<CdpEndpoint> {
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
    let browser = val
        .get("Browser")
        .and_then(|v| v.as_str())
        .map(|s| s.split('/').next().unwrap_or(label).to_string())
        .unwrap_or_else(|| label.to_string());
    let resolved_port = parsed.port().unwrap_or(port);
    Some(CdpEndpoint {
        browser,
        port: resolved_port,
        ws_path: parsed.path().to_string(),
        source: format!("http:{port}"),
        pid: listening_pid(resolved_port),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    })
}

pub async fn discover_cdp_endpoints(preferred_port: Option<u16>) -> Vec<CdpEndpoint> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(350))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // Probe preferred port, DevToolsActivePort entries, and fallback HTTP ports concurrently.
    let mut join_set: tokio::task::JoinSet<(usize, Option<CdpEndpoint>)> = tokio::task::JoinSet::new();
    let mut priority: usize = 0;

    if let Some(p) = preferred_port.filter(|&p| p > 0) {
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, p, "Custom").await) });
    }

    for (browser, file_path) in candidate_devtools_active_port_files() {
        if let Ok(raw) = fs::read_to_string(&file_path) {
            if let Some((port, ws_path)) = parse_devtools_active_port(&raw) {
                let idx = priority;
                priority += 1;
                let c = client.clone();
                let browser_name = browser.to_string();
                join_set.spawn(async move {
                    if !tcp_port_open(port).await {
                        return (idx, None);
                    }
                    // If an HTTP CDP /json/version endpoint responds on this port with a different
                    // ws_path, the DevToolsActivePort file is stale (another app now owns the port).
                    // Note: chrome://inspect/#remote-debugging does not serve /json/version -> None -> valid.
                    if let Some(live_ws_path) = probe_http_ws_path(&c, port).await {
                        if live_ws_path != ws_path {
                            return (idx, None);
                        }
                    }
                    (
                        idx,
                        Some(CdpEndpoint {
                            browser: browser_name,
                            port,
                            ws_path,
                            source: "DevToolsActivePort".to_string(),
                            pid: listening_pid(port),
                            profiles: Vec::new(),
                            window_titles: Vec::new(),
                        }),
                    )
                });
            }
        }
    }

    for port in [9222u16, DEFAULT_LAUNCH_CDP_PORT, 9223] {
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, port, "Chromium").await) });
    }

    let mut ranked: Vec<(usize, CdpEndpoint)> = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, Some(ep))) = res {
            ranked.push((idx, ep));
        }
    }
    ranked.sort_by_key(|(idx, _)| *idx);

    deduplicate_cdp_endpoints(ranked.into_iter().map(|(_, ep)| ep).collect())
}
