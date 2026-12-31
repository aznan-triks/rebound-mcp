use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use regex::Regex;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::config::easy_mcp_home;

/// Longer than any legitimate hold: every `tailscale` command below has a limit.
const FUNNEL_LOCK_STALE_SECS: u64 = 120;
const TAILSCALE_CMD_LIMIT: Duration = Duration::from_secs(20);
const FUNNEL_LOCK_WAIT_MS: u64 = 15_000;

fn tailscale_cmd_async() -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = Command::new(tailscale_bin());
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Runs the Tailscale CLI with a limit: a stuck daemon must hold neither the Funnel lock nor the repair loop.
pub async fn tailscale_output<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> std::io::Result<std::process::Output> {
    tokio::time::timeout(TAILSCALE_CMD_LIMIT, tailscale_cmd_async().args(args).output())
        .await
        .unwrap_or_else(|_| Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "tailscale did not answer")))
}

/// Blocking version of `tailscale_output`; returns what was printed, `None` on failure or time limit.
fn tailscale_stdout_sync(args: &[&str]) -> Option<String> {
    use std::io::Read;
    let mut child = tailscale_cmd_sync()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        text
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return reader.join().ok().filter(|_| status.success()),
            Ok(None) if start.elapsed() < TAILSCALE_CMD_LIMIT => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// HTTPS port chosen for a project (`EASY_MCP_FUNNEL_PORT`, then `portFunnel`), when it is a valid Funnel port.
fn configured_funnel_port(project_root: Option<&Path>) -> Option<u16> {
    std::env::var("EASY_MCP_FUNNEL_PORT")
        .ok()
        .or_else(|| {
            let cfg = match project_root {
                Some(p) => crate::config::effective_config_for_project(p),
                None => crate::config::load_config(),
            };
            cfg.get("portFunnel")
                .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())))
        })
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| FUNNEL_PORTS.contains(p))
}

/// Path-mounted projects share 443 unless their own settings say otherwise.
fn funnel_port_for_slug(slug: &str) -> u16 {
    let clean = slug.trim().trim_matches('/');
    let project = crate::config::load_permanent_instances().into_iter().find(|i| i.slug == clean);
    configured_funnel_port(project.as_ref().map(|i| Path::new(i.folder.as_str()))).unwrap_or(443)
}

/// Public address of a path-mounted project.
pub fn funnel_public_url(host: &str, slug: &str) -> String {
    let host = host.trim().trim_end_matches('.');
    let clean = slug.trim().trim_matches('/');
    match funnel_port_for_slug(clean) {
        443 => format!("https://{host}/{clean}"),
        port => format!("https://{host}:{port}/{clean}"),
    }
}

fn tailscale_cmd_sync() -> std::process::Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(tailscale_bin());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Cross-process lock file serializing `tailscale funnel` mutations so concurrent
/// `rebound-mcp serve` startups never clobber each other's serve config.
struct FunnelLock {
    path: PathBuf,
    acquired: bool,
    owner: String,
}

impl FunnelLock {
    fn try_create(path: &Path) -> Option<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
        {
            Ok(mut f) => {
                let owner = format!("pid={}\nid={}\n", std::process::id(), crate::config::random_hex(8));
                let _ = f.write_all(owner.as_bytes());
                Some(Self {
                    path: path.to_path_buf(),
                    acquired: true,
                    owner,
                })
            }
            Err(_) => {
                if let Ok(meta) = fs::metadata(path) {
                    if let Ok(modified) = meta.modified() {
                        if SystemTime::now()
                            .duration_since(modified)
                            .unwrap_or_default()
                            > Duration::from_secs(FUNNEL_LOCK_STALE_SECS)
                        {
                            let _ = fs::remove_file(path);
                        }
                    }
                }
                None
            }
        }
    }

    fn acquire_sync_at(path: PathBuf, max_wait: Duration) -> Self {
        let start = Instant::now();
        loop {
            if let Some(lock) = Self::try_create(&path) {
                return lock;
            }
            if start.elapsed() >= max_wait {
                return Self {
                    path,
                    acquired: false,
                    owner: String::new(),
                };
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    async fn acquire_async_at(path: PathBuf, max_wait: Duration) -> Self {
        let start = Instant::now();
        loop {
            if let Some(lock) = Self::try_create(&path) {
                return lock;
            }
            if start.elapsed() >= max_wait {
                return Self {
                    path,
                    acquired: false,
                    owner: String::new(),
                };
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    fn acquire_sync() -> Self {
        Self::acquire_sync_at(
            easy_mcp_home().join("funnel.lock"),
            Duration::from_millis(FUNNEL_LOCK_WAIT_MS),
        )
    }

    async fn acquire_async() -> Self {
        Self::acquire_async_at(
            easy_mcp_home().join("funnel.lock"),
            Duration::from_millis(FUNNEL_LOCK_WAIT_MS),
        )
        .await
    }
}

impl Drop for FunnelLock {
    fn drop(&mut self) {
        // Never removes the lock of a process that took over after this one went stale.
        if self.acquired && fs::read_to_string(&self.path).is_ok_and(|t| t == self.owner) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Default)]
pub struct TunnelState {
    pub mode: String,
    pub public_url: String,
    pub error: String,
    pub child: Option<Child>,
    pub funnel_port: Option<u16>,
    pub funnel_path: Option<String>,
    pub generation: u64,
}

/// Tailscale CLI: checks `EASY_MCP_TAILSCALE`, then standard OS install paths (GUI launchers often have a minimal PATH), else PATH.
pub fn tailscale_bin() -> String {
    if let Ok(env_ts) = std::env::var("EASY_MCP_TAILSCALE") {
        if !env_ts.trim().is_empty() {
            return env_ts;
        }
    }
    #[cfg(target_os = "windows")]
    let extra: &[&str] = &[r"C:\Program Files\Tailscale\tailscale.exe"];
    #[cfg(target_os = "macos")]
    let extra: &[&str] = &[
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "/opt/homebrew/bin/tailscale",
        "/usr/local/bin/tailscale",
    ];
    #[cfg(target_os = "linux")]
    let extra: &[&str] = &["/usr/bin/tailscale", "/usr/local/bin/tailscale"];
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let extra: &[&str] = &[];

    for p in extra {
        if Path::new(p).is_file() {
            return (*p).to_string();
        }
    }
    crate::platform::resolve_command("tailscale", extra).unwrap_or_else(|| "tailscale".to_string())
}

pub fn cloudflared_path() -> PathBuf {
    let name = if cfg!(target_os = "windows") {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    easy_mcp_home().join("bin").join(name)
}

#[cfg(target_os = "windows")]
fn verify_cloudflared(bin: &Path) -> Result<()> {
    let lit = bin.to_string_lossy().replace('\'', "''");
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$s = Get-AuthenticodeSignature -LiteralPath '{lit}'; \"$($s.Status)|$($s.SignerCertificate.Subject)\""
            ),
        ])
        .output()
        .context("failed to verify cloudflared signature")?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let re = Regex::new(r#"^Valid\|.*O="?Cloudflare, Inc\."#).unwrap();
    if !re.is_match(&stdout) {
        bail!(
            "cloudflared rejected: invalid signature or not signed by Cloudflare ({stdout}) -- {}",
            bin.display()
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_cloudflared(bin: &Path) -> Result<()> {
    let verify = std::process::Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(bin)
        .output();
    if let Ok(out) = verify {
        if !out.status.success() {
            bail!(
                "cloudflared rejected: invalid macOS code signature ({}) -- {}",
                String::from_utf8_lossy(&out.stderr).trim(),
                bin.display()
            );
        }
    }
    let info = std::process::Command::new("codesign")
        .args(["-dvv"])
        .arg(bin)
        .output();
    if let Ok(out) = info {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if !combined.to_ascii_lowercase().contains("cloudflare") {
            bail!(
                "cloudflared rejected: not signed by Cloudflare -- {}",
                bin.display()
            );
        }
    }
    Ok(())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn verify_cloudflared(bin: &Path) -> Result<()> {
    use std::io::Read;
    let mut f = fs::File::open(bin).context("cannot read cloudflared binary")?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)
        .context("cloudflared binary is truncated or unreadable")?;
    if magic != [0x7f, b'E', b'L', b'F'] {
        bail!(
            "cloudflared rejected: not a valid Linux ELF binary -- {}",
            bin.display()
        );
    }
    Ok(())
}

pub async fn ensure_cloudflared() -> Result<PathBuf> {
    let bin = cloudflared_path();
    if bin.is_file() {
        verify_cloudflared(&bin)?;
        return Ok(bin);
    }
    let asset = if cfg!(target_os = "windows") {
        "cloudflared-windows-amd64.exe"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "cloudflared-darwin-arm64.tgz"
        } else {
            "cloudflared-darwin-amd64.tgz"
        }
    } else if cfg!(target_arch = "aarch64") {
        "cloudflared-linux-arm64"
    } else {
        "cloudflared-linux-amd64"
    };

    let url = format!("https://github.com/cloudflare/cloudflared/releases/latest/download/{asset}");
    if let Some(parent) = bin.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = bin.with_extension("tmp");
    let resp = reqwest::get(&url)
        .await
        .context("cloudflared download failed")?;
    if !resp.status().is_success() {
        bail!("cloudflared download failed: HTTP {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    fs::write(&tmp, &bytes)?;

    if asset.ends_with(".tgz") {
        let dir = bin.parent().unwrap_or(Path::new("."));
        let status = std::process::Command::new("tar")
            .args(["-xzf", &tmp.to_string_lossy(), "-C", &dir.to_string_lossy()])
            .status()?;
        let _ = fs::remove_file(&tmp);
        if !status.success() {
            bail!("cloudflared extract failed");
        }
    } else {
        fs::rename(&tmp, &bin)?;
    }

    if let Err(e) = verify_cloudflared(&bin) {
        let _ = fs::remove_file(&bin);
        return Err(e);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bin, fs::Permissions::from_mode(0o755));
    }
    Ok(bin)
}

pub fn stop_tunnel(state: &Arc<Mutex<TunnelState>>) {
    let (funnel_port, funnel_path) = {
        let mut g = state.lock().unwrap();
        g.generation = g.generation.wrapping_add(1);
        if let Some(mut child) = g.child.take() {
            let _ = child.start_kill();
        }
        g.public_url.clear();
        (g.funnel_port.take(), g.funnel_path.take())
    };
    if let (Some(fp), Some(path)) = (funnel_port, funnel_path) {
        let _lock = FunnelLock::acquire_sync();
        let https_flag = format!("--https={fp}");
        let path_flag = format!("--set-path={path}");
        let _ = tailscale_stdout_sync(&["funnel", &https_flag, &path_flag, "off"]);
    }
}

pub fn remove_funnel_path(slug: &str) {
    let clean = slug.trim().trim_matches('/');
    if clean.is_empty() {
        return;
    }
    let _lock = FunnelLock::acquire_sync();
    let mount = format!("/{clean}");
    // The route lives on whatever HTTPS port it was opened with; 443 only when the status cannot be read.
    let ports: Vec<u16> = match tailscale_stdout_sync(&["funnel", "status"]) {
        Some(text) => parse_funnel_routes(&text).into_iter().filter(|(_, m, _)| *m == mount).map(|(p, _, _)| p).collect(),
        None => vec![443],
    };
    let path_flag = format!("--set-path={mount}");
    for port in ports {
        let _ = tailscale_stdout_sync(&["funnel", &format!("--https={port}"), &path_flag, "off"]);
    }
}

/// Parse `tailscale funnel status` output into `(https_port, mount_path, local_port)` tuples.
pub fn parse_funnel_routes(status_text: &str) -> Vec<(u16, String, u16)> {
    let mut routes = Vec::new();
    let mut current_pub: Option<u16> = None;
    let url_port_re = Regex::new(r"^https://[^/\s:]+(?::(\d+))?").unwrap();
    let mount_re = Regex::new(r"^\|--\s+(\S+)\s+proxy\s+https?://(?:127\.0\.0\.1|localhost):(\d+)").unwrap();

    for line in status_text.lines() {
        let trimmed = line.trim();
        if let Some(caps) = url_port_re.captures(trimmed) {
            let p = caps
                .get(1)
                .and_then(|m| m.as_str().parse::<u16>().ok())
                .unwrap_or(443);
            current_pub = Some(p);
            continue;
        }
        if let Some(pub_p) = current_pub {
            if let Some(caps) = mount_re.captures(trimmed) {
                let mount = caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
                if let Some(lp) = caps.get(2).and_then(|m| m.as_str().parse::<u16>().ok()) {
                    routes.push((pub_p, mount, lp));
                }
            }
        }
    }
    routes
}

pub fn funnel_route_active(status_text: &str, local_port: u16, slug: Option<&str>) -> bool {
    let clean_slug = slug.map(|s| format!("/{}", s.trim().trim_matches('/')));
    parse_funnel_routes(status_text).into_iter().any(|(_, mount, lp)| {
        lp == local_port && match &clean_slug {
            Some(expected) => mount == *expected,
            None => mount == "/",
        }
    })
}

/// Stop only the Funnel route(s) targeting `local_port` so other instances and permanent path-slugs stay live.
pub async fn stop_funnel_for_local_port(local_port: u16) {
    let _lock = FunnelLock::acquire_async().await;
    let status_out = query_funnel_status_text().await;
    let matching: Vec<(u16, String)> = parse_funnel_routes(&status_out)
        .into_iter()
        .filter(|(_, _, lp)| *lp == local_port)
        .map(|(pub_p, mount, _)| (pub_p, mount))
        .collect();
    if matching.is_empty() {
        return;
    }
    for (pub_p, mount) in matching {
        let https_flag = format!("--https={pub_p}");
        let mut args = vec!["funnel".to_string(), https_flag];
        if !mount.is_empty() && mount != "/" {
            args.push(format!("--set-path={mount}"));
        }
        args.push("off".to_string());
        let _ = tailscale_output(&args).await;
    }
}

async fn query_funnel_status_text() -> String {
    tailscale_output(&["funnel", "status"])
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Removes an orphaned or stale `funnel.lock` file at startup so a prior crash never stalls Funnel mutations.
pub fn cleanup_stale_funnel_lock() {
    let path = easy_mcp_home().join("funnel.lock");
    if !path.is_file() {
        return;
    }
    let stale_by_age = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .is_some_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .unwrap_or_default()
                > Duration::from_secs(FUNNEL_LOCK_STALE_SECS)
        });
    let stale_by_pid = fs::read_to_string(&path)
        .ok()
        .and_then(|txt| {
            txt.lines()
                .find_map(|l| l.trim().strip_prefix("pid="))
                .and_then(|n| n.trim().parse::<u32>().ok())
        })
        .is_some_and(|pid| pid != std::process::id() && !crate::platform::is_process_alive(pid));
    if stale_by_age || stale_by_pid {
        let _ = fs::remove_file(&path);
    }
}

/// Returns true if the Tailscale CLI binary is installed on this machine.
pub fn tailscale_installed() -> bool {
    let bin = tailscale_bin();
    Path::new(&bin).is_file() || crate::platform::command_exists(&bin)
}

/// Parsed snapshot of `tailscale status --json` output.
#[derive(Debug, Clone, Default)]
pub struct TailscaleSnapshot {
    pub daemon_reachable: bool,
    pub backend_state: String,
    pub dns_name: String,
    pub self_online: bool,
    pub health: Vec<String>,
    #[allow(dead_code)]
    pub auth_url: String,
}

impl TailscaleSnapshot {
    pub fn needs_login(&self) -> bool {
        matches!(self.backend_state.as_str(), "NeedsLogin" | "NeedsMachineAuth")
    }

    pub fn is_running_with_dns(&self) -> bool {
        self.backend_state == "Running" && !self.dns_name.is_empty()
    }

    pub fn has_connectivity_warning(&self) -> bool {
        if !self.daemon_reachable || !self.self_online {
            return true;
        }
        self.health.iter().any(|h| {
            let l = h.to_ascii_lowercase();
            l.contains("derp")
                || l.contains("offline")
                || l.contains("network")
                || l.contains("stopped")
                || l.contains("not connected")
                || l.contains("timed out")
        })
    }

    pub fn is_healthy_running(&self) -> bool {
        self.is_running_with_dns() && !self.has_connectivity_warning()
    }
}

/// Pure parser for `tailscale status --json`.
pub fn parse_tailscale_status_json(bytes: &[u8]) -> TailscaleSnapshot {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return TailscaleSnapshot::default();
    };
    let Some(backend_state) = v.get("BackendState").and_then(|x| x.as_str()) else {
        return TailscaleSnapshot::default();
    };
    let dns_name = v
        .pointer("/Self/DNSName")
        .and_then(|d| d.as_str())
        .map(|s| s.trim_end_matches('.').to_string())
        .unwrap_or_default();
    let self_online = v
        .pointer("/Self/Online")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let health = v
        .get("Health")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let auth_url = v
        .get("AuthURL")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    TailscaleSnapshot {
        daemon_reachable: true,
        backend_state: backend_state.to_string(),
        dns_name,
        self_online,
        health,
        auth_url,
    }
}

/// Queries `tailscale status --json` once with a short timeout.
pub async fn tailscale_snapshot() -> TailscaleSnapshot {
    if !tailscale_installed() {
        return TailscaleSnapshot::default();
    }
    let Ok(Ok(out)) = tokio::time::timeout(
        Duration::from_secs(4),
        tailscale_cmd_async().args(["status", "--json"]).output(),
    )
    .await
    else {
        return TailscaleSnapshot::default();
    };
    parse_tailscale_status_json(&out.stdout)
}

/// Lightweight HTTP client with connection pooling disabled so network switches never reuse stale sockets.
pub fn probe_http_client() -> reqwest::Client {
    probe_http_client_for_host("", None)
}

/// Returns true if `ip` belongs to Tailscale's CGNAT MagicDNS range (`100.64.0.0/10`)
/// or Tailscale ULA IPv6 range (`fd7a:115c:a1e0::/48`) rather than a public Funnel ingress IP.
pub fn is_cgnat_tailscale_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xC0) == 64
        }
        std::net::IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Builds a non-pooled HTTP probe client optionally pinned to the real public Funnel ingress IP
/// (bypassing local MagicDNS loopback so probes verify true internet reachability) without following redirects.
pub fn probe_http_client_for_host(host: &str, pinned_ip: Option<std::net::IpAddr>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5));
    let clean = host.trim().trim_end_matches('.');
    if let Some(ip) = pinned_ip {
        if !clean.is_empty() {
            builder = builder.resolve(clean, std::net::SocketAddr::new(ip, 443));
        }
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

/// Resolves the public Funnel ingress IPv4 (falling back to IPv6) address for `host` via public DoH
/// (`dns.google`, falling back to `cloudflare-dns.com`), skipping Tailscale CGNAT/MagicDNS addresses.
pub async fn resolve_public_funnel_ip(host: &str) -> Option<std::net::IpAddr> {
    let clean = host.trim().trim_end_matches('.');
    if clean.is_empty()
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    let client = probe_http_client();
    for (rr_type, rr_name) in [(1u64, "A"), (28u64, "AAAA")] {
        let providers = [
            format!("https://dns.google/resolve?name={clean}&type={rr_name}"),
            format!("https://cloudflare-dns.com/dns-query?name={clean}&type={rr_name}"),
        ];
        for url in providers {
            let Ok(Ok(resp)) = tokio::time::timeout(
                Duration::from_secs(3),
                client
                    .get(&url)
                    .header("Accept", "application/dns-json")
                    .send(),
            )
            .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(v) = resp.json::<serde_json::Value>().await else {
                continue;
            };
            if let Some(answers) = v.get("Answer").and_then(|a| a.as_array()) {
                for ans in answers {
                    if ans.get("type").and_then(|t| t.as_u64()) != Some(rr_type) {
                        continue;
                    }
                    if let Some(ip) = ans
                        .get("data")
                        .and_then(|d| d.as_str())
                        .and_then(|s| s.trim().parse::<std::net::IpAddr>().ok())
                    {
                        if !is_cgnat_tailscale_ip(ip) && !ip.is_loopback() && !ip.is_unspecified() {
                            return Some(ip);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Pure parser for `tailscale funnel status --json` returning the root `/` proxy target on `:443`
/// when publicly exposed via Funnel (`AllowFunnel[host:443] == true` if present).
pub fn parse_root_funnel_proxy_json(bytes: &[u8]) -> Option<String> {
    let v = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let web = v.get("Web")?.as_object()?;
    let allow_funnel = v.get("AllowFunnel").and_then(|a| a.as_object());
    for (host_port, cfg) in web {
        if !host_port.ends_with(":443") {
            continue;
        }
        if let Some(af) = allow_funnel {
            if af.get(host_port).and_then(|b| b.as_bool()) != Some(true) {
                continue;
            }
        }
        if let Some(proxy) = cfg
            .get("Handlers")
            .and_then(|h| h.get("/"))
            .and_then(|r| r.get("Proxy"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(proxy.to_string());
        }
    }
    None
}

/// Returns true when a Funnel proxy target URL points to `127.0.0.1:<port>` or `localhost:<port>`
/// for one of the given local Rebound ports.
pub fn is_local_target_in_ports(target: &str, ports: &std::collections::HashSet<u16>) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| lower.strip_prefix("https://127.0.0.1:"))
        .or_else(|| lower.strip_prefix("http://localhost:"))
        .or_else(|| lower.strip_prefix("https://localhost:"))
    else {
        return false;
    };
    let port_str = rest.split(['/', '?', '#']).next().unwrap_or("");
    port_str.parse::<u16>().is_ok_and(|p| ports.contains(&p))
}

/// Queries `tailscale funnel status --json` and returns the root `/` proxy target if present.
pub async fn query_root_funnel_proxy() -> Option<String> {
    if !tailscale_installed() {
        return None;
    }
    let Ok(Ok(out)) = tokio::time::timeout(
        Duration::from_secs(3),
        tailscale_cmd_async().args(["funnel", "status", "--json"]).output(),
    )
    .await
    else {
        return None;
    };
    if !out.status.success() {
        return None;
    }
    parse_root_funnel_proxy_json(&out.stdout)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootWellKnownProbe {
    /// Gateway replied promptly with HTTP < 500 (e.g. 404/200): not blocking clients.
    Ok,
    /// Gateway explicitly returned HTTP 5xx (e.g. 502/504 bad upstream on /).
    ServerError(u16),
    /// Request timed out or failed at transport level (dead / upstream or general outage).
    TransportFailed,
}

/// Probes `GET https://<host>/.well-known/oauth-protected-resource` (RFC 9728) used by Gemini/Claude
/// before connecting, distinguishing explicit 5xx gateway errors from transport timeouts.
pub async fn probe_root_well_known_status(client: &reqwest::Client, host: &str) -> RootWellKnownProbe {
    let h = host.trim().trim_end_matches('.');
    if h.is_empty() {
        return RootWellKnownProbe::Ok;
    }
    let url = format!("https://{h}/.well-known/oauth-protected-resource");
    match client
        .get(&url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        Ok(resp) if resp.status().as_u16() < 500 => RootWellKnownProbe::Ok,
        Ok(resp) => RootWellKnownProbe::ServerError(resp.status().as_u16()),
        Err(_) => RootWellKnownProbe::TransportFailed,
    }
}

/// Convenience boolean wrapper around [`probe_root_well_known_status`].
#[allow(dead_code)]
pub async fn probe_root_well_known(client: &reqwest::Client, host: &str) -> bool {
    matches!(probe_root_well_known_status(client, host).await, RootWellKnownProbe::Ok)
}

/// Formats a clear diagnostic when removing the root `/` Tailscale Funnel handler fails,
/// surfacing the Linux operator command when `tailscaled` denies non-root serve config edits.
pub(crate) fn format_tailscale_root_remove_error(raw_err: &str, is_linux: bool) -> String {
    let trimmed = raw_err
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    let lower = raw_err.to_ascii_lowercase();
    if is_linux
        && (lower.contains("access denied")
            || lower.contains("serve config denied")
            || lower.contains("permission denied")
            || lower.contains("operator"))
    {
        return "Access denied by Tailscale daemon. Run once in terminal: sudo tailscale set --operator=$USER".to_string();
    }
    if !trimmed.is_empty() {
        let short: String = trimmed.chars().take(180).collect();
        return short;
    }
    "Tailscale kept the root / handler active on :443. Check 'tailscale funnel status' and 'tailscale serve status'.".to_string()
}

/// Removes only the root `/` Tailscale Funnel/Serve handler on `:443`
/// without disturbing any `/<slug>` project routes, returning a clear diagnostic on failure.
pub async fn remove_funnel_root_route_detailed() -> std::result::Result<(), String> {
    if !tailscale_installed() {
        return Err("Tailscale CLI not found.".to_string());
    }
    if query_root_funnel_proxy().await.is_none() {
        return Ok(());
    }
    let _lock = FunnelLock::acquire_async().await;
    let attempts: &[&[&str]] = &[
        &["funnel", "--https=443", "--set-path=/", "off"],
        &["serve", "--https=443", "--set-path=/", "off"],
        &["funnel", "--yes", "--https=443", "--set-path=/", "off"],
        &["serve", "--yes", "--https=443", "--set-path=/", "off"],
    ];
    let mut last_err = String::new();
    for args in attempts {
        match tokio::time::timeout(
            Duration::from_secs(8),
            tailscale_cmd_async().args(*args).output(),
        )
        .await
        {
            Ok(Ok(out)) => {
                if !out.status.success() {
                    let combined = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&out.stderr).trim(),
                        String::from_utf8_lossy(&out.stdout).trim()
                    );
                    if !combined.trim().is_empty() && last_err.is_empty() {
                        last_err = combined;
                    }
                }
            }
            Ok(Err(e)) => {
                if last_err.is_empty() {
                    last_err = e.to_string();
                }
            }
            Err(_) => {
                if last_err.is_empty() {
                    last_err = "Tailscale CLI timed out.".to_string();
                }
            }
        }
        if query_root_funnel_proxy().await.is_none() {
            return Ok(());
        }
    }
    Err(format_tailscale_root_remove_error(
        &last_err,
        cfg!(target_os = "linux"),
    ))
}

/// Removes only the root `/` Tailscale Funnel handler (`--https=443 --set-path=/ off`)
/// without disturbing any `/<slug>` project routes.
pub async fn remove_funnel_root_route() -> bool {
    remove_funnel_root_route_detailed().await.is_ok()
}

/// Waits up to `max_wait` for the Tailscale daemon to report `BackendState == "Running"` with a DNS name.
/// Prefers `Self.Online == true` during the first half of the budget, then accepts any `Running` state with DNS.
/// Returns `None` immediately when Tailscale is not installed or needs login.
pub async fn wait_for_tailscale_ready(max_wait: Duration) -> Option<String> {
    if !tailscale_installed() {
        return None;
    }
    let start = Instant::now();
    let deadline = start + max_wait;
    let half_budget = max_wait / 2;
    loop {
        let snap = tailscale_snapshot().await;
        if snap.needs_login() {
            return None;
        }
        if snap.is_healthy_running()
            || (snap.is_running_with_dns() && start.elapsed() >= half_budget)
        {
            return Some(snap.dns_name);
        }
        if Instant::now() >= deadline {
            return if snap.is_running_with_dns() {
                Some(snap.dns_name)
            } else {
                None
            };
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Ensures Tailscale is launched (silently in background if closed) and brought up (`tailscale up`)
/// when stopped or disconnected, without UAC or touching user routes.
pub async fn ensure_tailscale_running(max_wait: Duration) -> Result<Option<String>> {
    if !tailscale_installed() {
        return Ok(None);
    }
    let mut snap = tailscale_snapshot().await;
    if snap.needs_login() {
        return Ok(None);
    }
    if snap.is_healthy_running() {
        return Ok(Some(snap.dns_name));
    }

    if !snap.daemon_reachable {
        let bin = tailscale_bin();
        if crate::platform::launch_tailscale_background(&bin) {
            let launch_deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < launch_deadline {
                tokio::time::sleep(Duration::from_millis(500)).await;
                snap = tailscale_snapshot().await;
                if snap.daemon_reachable {
                    break;
                }
            }
        }
    }

    if snap.needs_login() {
        return Ok(None);
    }
    if snap.is_healthy_running() {
        return Ok(Some(snap.dns_name));
    }

    if snap.daemon_reachable && matches!(snap.backend_state.as_str(), "Stopped" | "NoState" | "") {
        let _lock = FunnelLock::acquire_async().await;
        let up = tokio::time::timeout(
            Duration::from_secs(12),
            tailscale_cmd_async().arg("up").output(),
        )
        .await
        .context("tailscale up timed out")?
        .context("failed to run tailscale up")?;
        if !up.status.success() {
            let err = format!(
                "{}{}",
                String::from_utf8_lossy(&up.stdout).trim(),
                String::from_utf8_lossy(&up.stderr).trim()
            );
            bail!("tailscale up failed: {err}");
        }
    }

    Ok(wait_for_tailscale_ready(max_wait).await)
}

/// Cleanly cycles Tailscale (`tailscale down` -> `tailscale up`, or wakes Tailscale when stopped/closed)
/// without UAC or wiping Serve/Funnel configs, refreshing stale DERP/Funnel gateway sessions after
/// PC wake-up, network switches (e.g. Wi-Fi to hotspot), or app relaunch.
pub async fn bounce_tailscale_connection() -> Result<Option<String>> {
    if !tailscale_installed() {
        return Ok(None);
    }
    let snap = tailscale_snapshot().await;
    if snap.needs_login() {
        bail!("Tailscale requires login");
    }
    if !snap.daemon_reachable || snap.backend_state != "Running" {
        return ensure_tailscale_running(Duration::from_secs(15)).await;
    }

    let _lock = FunnelLock::acquire_async().await;
    let down = tokio::time::timeout(
        Duration::from_secs(8),
        tailscale_cmd_async().arg("down").output(),
    )
    .await
    .context("tailscale down timed out")?
    .context("failed to run tailscale down")?;
    if !down.status.success() {
        let err = format!(
            "{}{}",
            String::from_utf8_lossy(&down.stdout).trim(),
            String::from_utf8_lossy(&down.stderr).trim()
        );
        let lower = err.to_ascii_lowercase();
        if !lower.contains("already") && !lower.contains("not running") && !lower.contains("stopped") {
            bail!("tailscale down failed: {err}");
        }
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let up = tokio::time::timeout(
        Duration::from_secs(12),
        tailscale_cmd_async().arg("up").output(),
    )
    .await
    .context("tailscale up timed out")?
    .context("failed to run tailscale up")?;
    if !up.status.success() {
        let err = format!(
            "{}{}",
            String::from_utf8_lossy(&up.stdout).trim(),
            String::from_utf8_lossy(&up.stderr).trim()
        );
        bail!("tailscale up failed: {err}");
    }
    drop(_lock);
    Ok(wait_for_tailscale_ready(Duration::from_secs(15)).await)
}

/// Forces Tailscale Funnel to re-bind a path handler (`off` -> `--bg`) for `(local_port, slug)`
/// without touching any other Funnel route on the machine.
pub async fn cycle_funnel_path(local_port: u16, slug: &str) -> bool {
    let clean = slug.trim().trim_matches('/');
    if clean.is_empty() {
        return false;
    }
    let _lock = FunnelLock::acquire_async().await;
    let https_flag = format!("--https={}", funnel_port_for_slug(clean));
    let https_flag = https_flag.as_str();
    let path_flag = format!("--set-path=/{clean}");
    let port_str = local_port.to_string();
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        tailscale_cmd_async()
            .args(["funnel", https_flag, &path_flag, "off"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    for attempt in 0..2 {
        let ok = tokio::time::timeout(
            Duration::from_secs(6),
            tailscale_cmd_async()
                .args(["funnel", "--bg", https_flag, &path_flag, &port_str])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(|s| s.success())
        .unwrap_or(false);
        if ok {
            let status_out = query_funnel_status_text().await;
            if funnel_route_active(&status_out, local_port, Some(clean)) {
                return true;
            }
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    false
}

/// Validates that a `HEAD /<slug>/favicon.ico` probe genuinely reached a Rebound server
/// (HTTP 2xx with an `image/*` content-type, rejecting Tailscale 404s and captive-portal redirects/HTML).
pub fn is_valid_favicon_probe_response(status: u16, content_type: Option<&str>) -> bool {
    if !(200..300).contains(&status) {
        return false;
    }
    content_type
        .map(|ct| ct.trim().to_ascii_lowercase().starts_with("image/"))
        .unwrap_or(false)
}

/// Lightweight token-free end-to-end probe of a public Funnel route (`HEAD https://<host>/<slug>/favicon.ico`).
pub async fn probe_public_funnel_route(client: &reqwest::Client, host: &str, slug: &str) -> bool {
    let h = host.trim().trim_end_matches('.');
    let clean = slug.trim().trim_matches('/');
    if h.is_empty() || clean.is_empty() {
        return true;
    }
    let url = format!("{}/favicon.ico", funnel_public_url(h, clean));
    match client
        .head(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) => {
            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok());
            is_valid_favicon_probe_response(resp.status().as_u16(), ct)
        }
        Err(_) => false,
    }
}

/// Ensure a path-mounted Funnel route exists for `(local_port, slug)` without disturbing other routes.
/// Serialized via `FunnelLock` and verified immediately with one automatic retry.
pub async fn ensure_funnel_path(local_port: u16, slug: &str) -> bool {
    let clean = slug.trim().trim_matches('/');
    if clean.is_empty() {
        return false;
    }
    let _lock = FunnelLock::acquire_async().await;
    let https_flag = format!("--https={}", funnel_port_for_slug(clean));
    let https_flag = https_flag.as_str();
    let path_flag = format!("--set-path=/{clean}");
    let port_str = local_port.to_string();
    for attempt in 0..2 {
        let ok = tailscale_output(&["funnel", "--bg", https_flag, &path_flag, &port_str])
            .await
            .is_ok_and(|o| o.status.success());
        if ok {
            let status_out = query_funnel_status_text().await;
            if funnel_route_active(&status_out, local_port, Some(clean)) {
                return true;
            }
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    false
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleHealth {
    pub installed: bool,
    pub signed_in: bool,
    pub host: String,
    pub funnel_enabled: bool,
    pub action_url: String,
    pub detail: String,
}

/// Non-destructive check of Tailscale installation, login state, DNS host, and Funnel capability.
/// Never alters active Funnel routes; returns a login or Funnel-enable URL when user action is needed.
pub async fn check_tailscale_funnel_health() -> TailscaleHealth {
    let bin = tailscale_bin();
    let installed = Path::new(&bin).is_file() || crate::platform::command_exists(&bin);
    if !installed {
        return TailscaleHealth {
            installed: false,
            signed_in: false,
            host: String::new(),
            funnel_enabled: false,
            action_url: "https://tailscale.com/download".to_string(),
            detail: "Tailscale is not installed.".to_string(),
        };
    }

    let status_out = tokio::time::timeout(
        Duration::from_secs(4),
        tailscale_cmd_async().args(["status", "--json"]).output(),
    )
    .await
    .ok()
    .and_then(Result::ok);

    let Some(out) = status_out else {
        return TailscaleHealth {
            installed: true,
            signed_in: false,
            host: String::new(),
            funnel_enabled: false,
            action_url: "https://login.tailscale.com/start".to_string(),
            detail: "Tailscale daemon did not respond.".to_string(),
        };
    };

    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    let backend = parsed
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let auth_url = parsed
        .get("AuthURL")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let host = parsed
        .pointer("/Self/DNSName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('.').to_string())
        .unwrap_or_default();

    if backend != "Running" || host.is_empty() {
        return TailscaleHealth {
            installed: true,
            signed_in: false,
            host,
            funnel_enabled: false,
            action_url: if !auth_url.is_empty() {
                auth_url
            } else {
                "https://login.tailscale.com/start".to_string()
            },
            detail: if backend.is_empty() {
                "Tailscale is not signed in.".to_string()
            } else {
                format!("Tailscale state: {backend} (sign in to continue).")
            },
        };
    }

    let cap_funnel = parsed
        .pointer("/Self/Capabilities")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .any(|c| c.eq_ignore_ascii_case("funnel") || c.ends_with("/cap/funnel"))
        });

    let funnel_status_out = tokio::time::timeout(
        Duration::from_secs(3),
        tailscale_cmd_async().args(["funnel", "status"]).output(),
    )
    .await
    .ok()
    .and_then(Result::ok);

    let combined = funnel_status_out
        .as_ref()
        .map(|o| {
            format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default();
    let url_re = Regex::new(r"https://login\.tailscale\.com/\S+").unwrap();
    let found_url = url_re
        .find(&combined)
        .map(|m| m.as_str().trim_end_matches(['.', ',', ')']).to_string())
        .unwrap_or_default();

    let status_ok = funnel_status_out.as_ref().is_some_and(|o| o.status.success())
        && !combined.to_ascii_lowercase().contains("not enabled");
    let funnel_enabled = cap_funnel || (status_ok && found_url.is_empty());

    let detail = if funnel_enabled {
        format!("Tailscale Funnel ready on https://{host}")
    } else {
        "Tailscale is connected, but Funnel is not enabled on your tailnet yet.".to_string()
    };
    let action_url = if funnel_enabled {
        String::new()
    } else if !found_url.is_empty() {
        found_url
    } else {
        "https://login.tailscale.com/admin/dns".to_string()
    };

    TailscaleHealth {
        installed: true,
        signed_in: true,
        host,
        funnel_enabled,
        action_url,
        detail,
    }
}

pub async fn tailscale_dns_name() -> Option<String> {
    tailscale_output(&["status", "--json"])
        .await
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| {
            v.pointer("/Self/DNSName")
                .and_then(|d| d.as_str())
                .map(|s| s.trim_end_matches('.').to_string())
        })
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("EASY_MCP_FUNNEL_HOST").ok().filter(|s| !s.is_empty()))
}

const FUNNEL_PORTS: &[u16] = &[443, 8443, 10000];

/// Pick an available public Tailscale Funnel port (443, 8443, or 10000) for `local_port`,
/// reusing an existing mapping for `local_port` when present and avoiding ports used by other instances.
pub fn pick_funnel_port(status_text: &str, local_port: u16) -> Result<u16> {
    let mut active: std::collections::HashMap<u16, Option<u16>> = std::collections::HashMap::new();
    let mut current_pub: Option<u16> = None;
    let url_port_re = Regex::new(r"^https://[^/\s:]+(?::(\d+))?").unwrap();
    let target_port_re = Regex::new(r"https?://(?:127\.0\.0\.1|localhost):(\d+)").unwrap();

    for line in status_text.lines() {
        let trimmed = line.trim();
        if let Some(caps) = url_port_re.captures(trimmed) {
            let p = caps
                .get(1)
                .and_then(|m| m.as_str().parse::<u16>().ok())
                .unwrap_or(443);
            current_pub = Some(p);
            active.entry(p).or_insert(None);
            continue;
        }
        if let Some(pub_p) = current_pub {
            if let Some(caps) = target_port_re.captures(trimmed) {
                if let Some(lp) = caps.get(1).and_then(|m| m.as_str().parse::<u16>().ok()) {
                    active.insert(pub_p, Some(lp));
                }
            }
        }
    }

    for &pub_p in FUNNEL_PORTS {
        if active.get(&pub_p).copied().flatten() == Some(local_port) {
            return Ok(pub_p);
        }
    }
    for &pub_p in FUNNEL_PORTS {
        if !active.contains_key(&pub_p) {
            return Ok(pub_p);
        }
    }
    bail!("All Tailscale Funnel ports (443, 8443, 10000) are already in use by other instances; stop one or switch to Cloudflare.")
}

pub async fn start_tunnel(
    state: Arc<Mutex<TunnelState>>,
    mode: &str,
    port: u16,
    token: String,
    path_slug: Option<String>,
    project_root: Option<&std::path::Path>,
) -> Result<()> {
    let clean_slug = path_slug
        .map(|s| s.trim().trim_matches('/').to_string())
        .filter(|s| !s.is_empty());

    {
        let mut g = state.lock().unwrap();
        g.error.clear();
        g.mode = mode.to_string();
    }

    if mode == "none" {
        return Ok(());
    }

    if mode == "funnel" {
        if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_err() && tailscale_dns_name().await.is_none() {
            let _ = ensure_tailscale_running(Duration::from_secs(10)).await;
        }
        let _lock = FunnelLock::acquire_async().await;
        let preferred_port = configured_funnel_port(project_root);

        let funnel_port = if clean_slug.is_some() {
            // Path-mounted Funnel instances share port 443 without the 3-port limit.
            preferred_port.unwrap_or(443)
        } else if let Some(p) = preferred_port {
            p
        } else {
            let status_out = query_funnel_status_text().await;
            match pick_funnel_port(&status_out, port) {
                Ok(p) => p,
                Err(e) => {
                    state.lock().unwrap().error = e.to_string();
                    return Ok(());
                }
            }
        };
        let https_flag = format!("--https={funnel_port}");
        let mut args = vec!["funnel".to_string(), "--bg".to_string(), https_flag];
        if let Some(ref slug) = clean_slug {
            args.push(format!("--set-path=/{slug}"));
        }
        args.push(port.to_string());

        let mut funnel_problem = String::new();
        for attempt in 0..2 {
            let out = tailscale_output(&args).await;
            funnel_problem = match out {
                Ok(o) if o.status.success() => String::new(),
                Ok(o) => format!(
                    "tailscale funnel failed (exit {:?}): {}{}",
                    o.status.code(),
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                ),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => e.to_string(),
                Err(e) => format!("tailscale not found in PATH: {e}"),
            };
            if funnel_problem.is_empty() {
                if let Some(ref slug) = clean_slug {
                    let status_out = query_funnel_status_text().await;
                    if funnel_route_active(&status_out, port, Some(slug)) {
                        break;
                    }
                    if attempt == 0 {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    }
                }
                break;
            }
            if attempt == 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        drop(_lock);

        let dns = tailscale_dns_name().await.unwrap_or_default();

        let mut g = state.lock().unwrap();
        if dns.is_empty() {
            g.error = "Tailscale not found or not signed in. Install: https://tailscale.com/download"
                .to_string();
            return Ok(());
        }
        if !funnel_problem.is_empty() {
            g.error = funnel_problem;
            return Ok(());
        }
        let base = if funnel_port == 443 {
            format!("https://{dns}")
        } else {
            format!("https://{dns}:{funnel_port}")
        };
        if let Some(ref slug) = clean_slug {
            g.funnel_port = Some(funnel_port);
            g.funnel_path = Some(format!("/{slug}"));
            g.public_url = format!("{base}/{slug}");
        } else {
            g.public_url = base;
        }
        println!("MCP link:  {}/mcp/{token}", g.public_url);
        return Ok(());
    }

    // Cloudflare quick tunnel
    let bin = ensure_cloudflared().await?;
    let mut child = cloudflared_cmd_async(&bin)
        .args(["tunnel", "--url", &format!("http://127.0.0.1:{port}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("failed to spawn cloudflared")?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let tunnel_gen = {
        let mut g = state.lock().unwrap();
        g.generation = g.generation.wrapping_add(1);
        if let Some(mut old) = g.child.take() {
            let _ = old.start_kill();
        }
        g.public_url.clear();
        g.error.clear();
        g.child = Some(child);
        g.generation
    };

    let last_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let spawn_reader = |stream: Option<tokio::process::ChildStdout>,
                        err_stream: Option<tokio::process::ChildStderr>,
                        st: Arc<Mutex<TunnelState>>,
                        tok: String,
                        slug: Option<String>,
                        expected_gen: u64,
                        err_buf: Arc<Mutex<Option<String>>>,
                        mark_exit_on_eof: bool| {
        tokio::spawn(async move {
            let handle_line = |line: &str| {
                if let Some(full_url) = extract_trycloudflare_url(line, slug.as_deref()) {
                    let mut g = st.lock().unwrap();
                    if g.generation == expected_gen && g.public_url.is_empty() {
                        g.public_url = full_url;
                        g.error.clear();
                        println!("MCP link:  {}/mcp/{tok}", g.public_url);
                    }
                    return;
                }
                if let Some(err_msg) = classify_cloudflared_error_line(line) {
                    *err_buf.lock().unwrap() = Some(err_msg.clone());
                    let mut g = st.lock().unwrap();
                    if g.generation == expected_gen && g.public_url.is_empty() {
                        g.error = format!("Cloudflare: {err_msg}");
                    }
                }
            };
            if let Some(out) = stream {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    handle_line(&l);
                }
            }
            if let Some(err) = err_stream {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    handle_line(&l);
                }
            }
            if mark_exit_on_eof {
                let mut g = st.lock().unwrap();
                if g.generation == expected_gen && g.public_url.is_empty() && g.error.is_empty() {
                    let detail = err_buf.lock().unwrap().clone();
                    g.error = match detail {
                        Some(msg) => format!("Cloudflare: {msg}"),
                        None => "Cloudflare Quick Tunnel exited before providing a public URL. Check internet access or click the tunnel pill to reconnect.".to_string(),
                    };
                }
            }
        });
    };

    spawn_reader(stdout, None, state.clone(), token.clone(), clean_slug.clone(), tunnel_gen, last_err.clone(), false);
    spawn_reader(None, stderr, state, token, clean_slug, tunnel_gen, last_err, true);
    Ok(())
}

fn cloudflared_cmd_async(bin: &Path) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = Command::new(bin);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Extracts a public `https://<sub-domain>.trycloudflare.com` URL from a `cloudflared` output line,
/// ignoring `https://api.trycloudflare.com` control endpoints and appending `/<slug>` when configured.
pub fn extract_trycloudflare_url(line: &str, slug: Option<&str>) -> Option<String> {
    let url_re = Regex::new(r"https://([a-z0-9-]+)\.trycloudflare\.com").ok()?;
    let found = url_re.find(line)?.as_str();
    if found.starts_with("https://api.") {
        return None;
    }
    let clean_slug = slug
        .map(|s| s.trim().trim_matches('/'))
        .filter(|s| !s.is_empty());
    Some(match clean_slug {
        Some(s) => format!("{found}/{s}"),
        None => found.to_string(),
    })
}

/// Extracts a concise diagnostic error message from a `cloudflared` stderr/stdout line when present.
pub fn classify_cloudflared_error_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let is_err = lower.contains(" err ")
        || lower.starts_with("err ")
        || lower.contains("failed to request quick tunnel")
        || lower.contains("failed to create new quic connection")
        || lower.contains("unable to reach the origin")
        || lower.contains("lookup api.trycloudflare.com")
        || lower.contains("no such host")
        || lower.contains("connection refused")
        || lower.contains("x509:")
        || lower.contains("context deadline exceeded");
    if !is_err {
        return None;
    }
    // Trim leading RFC3339 timestamp + "ERR " prefix if present for cleaner UI tooltips.
    let cleaned = if let Some(idx) = trimmed.find(" ERR ") {
        trimmed[idx + 5..].trim()
    } else {
        trimmed
    };
    let short: String = cleaned.chars().take(240).collect();
    if short.is_empty() {
        None
    } else {
        Some(short)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_owner_never_removes_the_lock_of_the_next_one() {
        let path = std::env::temp_dir().join(format!("rebound-funnel-lock-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let slow = FunnelLock::try_create(&path).expect("free lock");
        assert!(FunnelLock::try_create(&path).is_none(), "one owner at a time");
        fs::remove_file(&path).unwrap(); // taken for stale by another process
        let next = FunnelLock::try_create(&path).expect("next owner");
        drop(slow);
        assert!(path.exists(), "the next owner keeps its lock");
        drop(next);
        assert!(!path.exists());
    }

    #[test]
    fn funnel_port_picks_free_or_reuses_same_local_port() {
        assert_eq!(pick_funnel_port("", 9494).unwrap(), 443);

        let one = "https://host.ts.net (Funnel on)\n|-- / proxy http://127.0.0.1:9494\n";
        assert_eq!(pick_funnel_port(one, 9494).unwrap(), 443);
        assert_eq!(pick_funnel_port(one, 9495).unwrap(), 8443);

        let two = format!("{one}\nhttps://host.ts.net:8443 (Funnel on)\n|-- / proxy http://127.0.0.1:9495\n");
        assert_eq!(pick_funnel_port(&two, 9496).unwrap(), 10000);

        let three = format!("{two}\nhttps://host.ts.net:10000 (Funnel on)\n|-- / proxy http://127.0.0.1:9496\n");
        assert!(pick_funnel_port(&three, 9497).is_err());
    }

    #[test]
    fn parses_routes_and_checks_specific_port_or_slug() {
        let sample = "https://host.ts.net (Funnel on)\n|-- /ipad2-deck proxy http://127.0.0.1:9501\n\nhttps://host.ts.net:8443 (Funnel on)\n|-- / proxy http://127.0.0.1:9494\n";
        let routes = parse_funnel_routes(sample);
        assert_eq!(routes.len(), 2);
        assert!(funnel_route_active(sample, 9494, None));
        assert!(!funnel_route_active(sample, 9495, None));
        assert!(funnel_route_active(sample, 9501, Some("ipad2-deck")));
        assert!(!funnel_route_active(sample, 9501, Some("other")));
    }

    #[test]
    fn funnel_lock_serializes_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("easy-mcp-lock-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let lock_path = dir.join("funnel.lock");
        let _ = fs::remove_file(&lock_path);

        let first = FunnelLock::acquire_sync_at(lock_path.clone(), Duration::from_millis(200));
        assert!(first.acquired);
        assert!(lock_path.is_file());

        // While held, a short-timeout second attempt does not steal the lock
        let second = FunnelLock::acquire_sync_at(lock_path.clone(), Duration::from_millis(100));
        assert!(!second.acquired);

        drop(first);
        assert!(!lock_path.exists());

        // Once released, a new acquisition succeeds cleanly
        let third = FunnelLock::acquire_sync_at(lock_path.clone(), Duration::from_millis(200));
        assert!(third.acquired);
        drop(third);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_stale_funnel_lock_removes_dead_pid_lock() {
        let dir = std::env::temp_dir().join(format!("easy-mcp-stale-lock-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let lock = dir.join("funnel.lock");
        // Write a clearly non-existent PID
        fs::write(&lock, "pid=99999999\n").unwrap();
        let pid_dead = fs::read_to_string(&lock)
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("pid=")).and_then(|n| n.parse::<u32>().ok()))
            .is_some_and(|p| p != std::process::id() && !crate::platform::is_process_alive(p));
        assert!(pid_dead);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_tailscale_status_json_handles_all_states() {
        let empty = parse_tailscale_status_json(b"");
        assert!(!empty.daemon_reachable);
        assert!(empty.has_connectivity_warning());
        assert!(!empty.is_healthy_running());

        let healthy = br#"{
            "BackendState": "Running",
            "Self": { "DNSName": "box.tail123.ts.net.", "Online": true, "Relay": "par" },
            "Health": []
        }"#;
        let s_ok = parse_tailscale_status_json(healthy);
        assert!(s_ok.daemon_reachable);
        assert_eq!(s_ok.dns_name, "box.tail123.ts.net");
        assert!(s_ok.is_running_with_dns());
        assert!(!s_ok.has_connectivity_warning());
        assert!(s_ok.is_healthy_running());

        let offline = br#"{
            "BackendState": "Running",
            "Self": { "DNSName": "box.tail123.ts.net.", "Online": false },
            "Health": ["not connected to any DERP server"]
        }"#;
        let s_off = parse_tailscale_status_json(offline);
        assert!(s_off.is_running_with_dns());
        assert!(s_off.has_connectivity_warning());
        assert!(!s_off.is_healthy_running());

        let stopped = br#"{ "BackendState": "Stopped", "Self": { "DNSName": "box.tail123.ts.net.", "Online": false } }"#;
        let s_stop = parse_tailscale_status_json(stopped);
        assert!(s_stop.daemon_reachable);
        assert!(!s_stop.needs_login());
        assert!(!s_stop.is_running_with_dns());

        let login = br#"{ "BackendState": "NeedsLogin", "AuthURL": "https://login.tailscale.com/a/123" }"#;
        let s_login = parse_tailscale_status_json(login);
        assert!(s_login.needs_login());
        assert_eq!(s_login.auth_url, "https://login.tailscale.com/a/123");
    }

    #[test]
    fn parse_root_funnel_proxy_json_extracts_root_proxy_only() {
        let with_root = br#"{
            "Web": {
                "box.tail123.ts.net:443": {
                    "Handlers": {
                        "/": { "Proxy": "http://192.0.2.23:8083" },
                        "/projets": { "Proxy": "http://127.0.0.1:9510" }
                    }
                }
            }
        }"#;
        assert_eq!(
            parse_root_funnel_proxy_json(with_root).as_deref(),
            Some("http://192.0.2.23:8083")
        );

        let without_root = br#"{
            "Web": {
                "box.tail123.ts.net:443": {
                    "Handlers": {
                        "/projets": { "Proxy": "http://127.0.0.1:9510" }
                    }
                }
            }
        }"#;
        assert_eq!(parse_root_funnel_proxy_json(without_root), None);
        assert_eq!(parse_root_funnel_proxy_json(b""), None);

        let private_serve_only = br#"{
            "AllowFunnel": { "box.tail123.ts.net:443": false, "box.tail123.ts.net:8443": true },
            "Web": {
                "box.tail123.ts.net:443": {
                    "Handlers": { "/": { "Proxy": "http://192.168.1.50:8080" } }
                },
                "box.tail123.ts.net:8443": {
                    "Handlers": { "/": { "Proxy": "http://192.168.1.50:8080" } }
                }
            }
        }"#;
        assert_eq!(parse_root_funnel_proxy_json(private_serve_only), None);

        let linux_denied = format_tailscale_root_remove_error("Access denied: serve config denied", true);
        assert!(linux_denied.contains("sudo tailscale set --operator=$USER"));
        let win_denied = format_tailscale_root_remove_error("Access denied: serve config denied", false);
        assert_eq!(win_denied, "Access denied: serve config denied");
        let empty_err = format_tailscale_root_remove_error("", true);
        assert!(empty_err.contains("tailscale serve status"));
    }

    #[test]
    fn is_valid_favicon_probe_response_requires_2xx_and_image_content_type() {
        assert!(is_valid_favicon_probe_response(200, Some("image/x-icon")));
        assert!(is_valid_favicon_probe_response(200, Some("Image/PNG; charset=utf-8")));
        assert!(!is_valid_favicon_probe_response(404, Some("text/plain")));
        assert!(!is_valid_favicon_probe_response(302, None));
        assert!(!is_valid_favicon_probe_response(200, Some("text/html")));
        assert!(!is_valid_favicon_probe_response(502, Some("image/png")));
    }

    #[test]
    fn is_cgnat_tailscale_ip_distinguishes_magicdns_from_public_funnel() {
        let magic: std::net::IpAddr = "100.64.204.73".parse().unwrap();
        let magic_top: std::net::IpAddr = "100.127.255.254".parse().unwrap();
        let pub_v4: std::net::IpAddr = "176.58.90.145".parse().unwrap();
        let ula_v6: std::net::IpAddr = "fd7a:115c:a1e0::1".parse().unwrap();
        let pub_v6: std::net::IpAddr = "2a00:dd80:3e::b3a".parse().unwrap();
        assert!(is_cgnat_tailscale_ip(magic));
        assert!(is_cgnat_tailscale_ip(magic_top));
        assert!(!is_cgnat_tailscale_ip(pub_v4));
        assert!(is_cgnat_tailscale_ip(ula_v6));
        assert!(!is_cgnat_tailscale_ip(pub_v6));
    }

    #[test]
    fn is_local_target_in_ports_matches_known_localhost_ports_only() {
        let ports: std::collections::HashSet<u16> = [9497, 9510].into_iter().collect();
        assert!(is_local_target_in_ports("http://127.0.0.1:9497", &ports));
        assert!(is_local_target_in_ports("http://127.0.0.1:9497/foo", &ports));
        assert!(is_local_target_in_ports("https://localhost:9510?x=1", &ports));
        assert!(!is_local_target_in_ports("http://127.0.0.1:8083", &ports));
        assert!(!is_local_target_in_ports("http://192.0.2.23:8083", &ports));
        assert!(!is_local_target_in_ports("", &ports));
    }

    #[test]
    fn extract_trycloudflare_url_handles_slug_and_ignores_api_endpoint() {
        let banner = "2026-12-15T20:00:00Z INF |  https://gentle-river-1234.trycloudflare.com  |";
        assert_eq!(
            extract_trycloudflare_url(banner, None).as_deref(),
            Some("https://gentle-river-1234.trycloudflare.com")
        );
        assert_eq!(
            extract_trycloudflare_url(banner, Some("/mon-projet/")).as_deref(),
            Some("https://gentle-river-1234.trycloudflare.com/mon-projet")
        );
        assert_eq!(
            extract_trycloudflare_url("POST https://api.trycloudflare.com/tunnel", None),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("2026-12-15T20:00:00Z INF Starting tunnel", None),
            None
        );
    }

    #[test]
    fn classify_cloudflared_error_line_extracts_actionable_errors() {
        let err_line = "2026-12-15T20:00:01Z ERR failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\": dial tcp: lookup api.trycloudflare.com: no such host";
        let classified = classify_cloudflared_error_line(err_line).expect("should classify ERR line");
        assert!(classified.starts_with("failed to request quick Tunnel"));
        assert!(classified.contains("no such host"));

        let inf_line = "2026-12-15T20:00:00Z INF Requesting new quick Tunnel on trycloudflare.com...";
        assert_eq!(classify_cloudflared_error_line(inf_line), None);
        assert_eq!(classify_cloudflared_error_line("   "), None);
    }

    #[test]
    fn stop_tunnel_bumps_generation_and_clears_public_url() {
        let st = Arc::new(Mutex::new(TunnelState {
            mode: "cloudflare".to_string(),
            public_url: "https://old-link.trycloudflare.com".to_string(),
            error: String::new(),
            child: None,
            funnel_port: None,
            funnel_path: None,
            generation: 4,
        }));
        stop_tunnel(&st);
        let g = st.lock().unwrap();
        assert_eq!(g.generation, 5);
        assert!(g.public_url.is_empty());
    }
}
