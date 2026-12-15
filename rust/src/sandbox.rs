//! Sandbox controller (Docker, Podman, nerdctl, custom OCI CLI, native Linux bubblewrap,
//! WSL2+bubblewrap, Auto detection, or Direct mode without Docker):
//! Drive sync, project tools, engine check, isolation proof, rebound-mcp + Tunnel;
//! stop undoes everything and verifies. Progress goes to stdout and the supervisor log.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::config::{
    expand_env_vars, find_repo_root, load_or_create_token, sandbox_config_file,
    sandbox_state_file, user_home, write_atomic,
};
use crate::jobs::{build_linux_bwrap_args, build_wsl_bwrap_args, bwrap_bin, wsl_bin};
use crate::platform::{copy_to_clipboard, kill_process_tree, listening_pid};
use crate::project_tools::prepare_project_tools;
use crate::supervisor::{append_supervisor_log, read_box_state};
use crate::tunnel::tailscale_bin;

const GUARD_IMAGE: &str = "easy-mcp-garde";
const EMBEDDED_GUARD_DOCKERFILE: &str = include_str!("../../bac-a-sable/garde/Dockerfile");
const EMBEDDED_GUARD_REGLES: &str = include_str!("../../bac-a-sable/garde/regles.sh");

#[derive(Debug, Clone, Deserialize)]
pub struct SandboxConfig {
    #[serde(default = "default_engine")]
    pub moteur: String,
    #[serde(rename = "binaireConteneur", default)]
    pub custom_cli: String,
    #[serde(rename = "wslDistro", default = "default_wsl_distro")]
    pub wsl_distro: String,
    #[serde(rename = "wslReseau", default = "default_wsl_net")]
    pub wsl_net: String,
    #[serde(rename = "dossierTravail", default)]
    pub work_dir: String,
    #[serde(default = "default_image")]
    pub image: String,
    #[serde(default = "default_cpus")]
    pub cpus: u32,
    #[serde(rename = "memoire", default = "default_memory")]
    pub memory: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(rename = "conteneurTravail", default = "default_work_container")]
    pub work_container: String,
    #[serde(rename = "conteneurGarde", default = "default_guard_container")]
    pub guard_container: String,
    #[serde(rename = "volumeCaches", default = "default_caches_volume")]
    pub caches_volume: String,
    #[serde(default)]
    pub outils: String,
    #[serde(rename = "autoriserReseauLocal", default)]
    pub allow_local_network: bool,
    #[serde(rename = "worktreeParSeance", default)]
    pub worktree_per_session: bool,
    #[serde(default)]
    pub drive: DriveConfig,
}

pub const VALID_SANDBOX_ENGINES: &[&str] = &[
    "auto",
    "none",
    "docker",
    "podman",
    "nerdctl",
    "wsl-bwrap",
    "bwrap",
    "custom",
];

pub fn normalize_sandbox_engine(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => "auto",
        "none" | "direct" | "off" => "none",
        "podman" => "podman",
        "nerdctl" => "nerdctl",
        "wsl-bwrap" => "wsl-bwrap",
        "bwrap" => "bwrap",
        "custom" => "custom",
        _ => "docker",
    }
}

impl SandboxConfig {
    pub fn normalized_engine(&self) -> &'static str {
        normalize_sandbox_engine(&self.moteur)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_wsl_bwrap(&self) -> bool {
        self.normalized_engine() == "wsl-bwrap"
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_linux_bwrap(&self) -> bool {
        self.normalized_engine() == "bwrap"
    }

    /// Effective network mode for bubblewrap (`"none"` = `--unshare-net`, `"shared"` = host/WSL network).
    pub fn effective_wsl_net(&self) -> &'static str {
        if self.allow_local_network || self.wsl_net.trim().eq_ignore_ascii_case("shared") {
            "shared"
        } else {
            "none"
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DriveConfig {
    #[serde(default)]
    pub distant: String,
    #[serde(default)]
    pub sauvegardes: String,
    #[serde(rename = "maxSuppressions", default = "default_max_deletes")]
    pub max_deletes: u32,
}

fn default_engine() -> String {
    "docker".to_string()
}
fn default_wsl_distro() -> String {
    "rebound-sandbox".to_string()
}
fn default_wsl_net() -> String {
    "none".to_string()
}

fn default_image() -> String {
    "node:22-bookworm".to_string()
}
fn default_cpus() -> u32 {
    4
}
fn default_memory() -> String {
    "6g".to_string()
}
fn default_port() -> u16 {
    9494
}
fn default_work_container() -> String {
    "bas-travail".to_string()
}
fn default_guard_container() -> String {
    "bas-garde".to_string()
}
fn default_caches_volume() -> String {
    "bas-caches".to_string()
}
fn default_max_deletes() -> u32 {
    50
}

pub const PER_PROJECT_SANDBOX_KEYS: &[&str] = &[
    "moteur",
    "binaireConteneur",
    "wslDistro",
    "wslReseau",
    "image",
    "cpus",
    "memoire",
    "outils",
    "autoriserReseauLocal",
    "worktreeParSeance",
];

pub fn apply_sandbox_overrides(
    base: &mut serde_json::Map<String, Value>,
    overrides: &serde_json::Map<String, Value>,
) -> Vec<String> {
    let mut applied = Vec::new();
    for (k, v) in overrides {
        if PER_PROJECT_SANDBOX_KEYS.contains(&k.as_str()) {
            base.insert(k.clone(), v.clone());
            applied.push(k.clone());
        }
    }
    applied.sort();
    applied
}

pub fn load_sandbox_config_for_project(project_root: Option<&Path>) -> Result<(SandboxConfig, Vec<String>)> {
    let path = sandbox_config_file();
    let mut obj: serde_json::Map<String, Value> = if path.is_file() {
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("Cannot read sandbox config: {}", path.display()))?;
        serde_json::from_str(raw.trim_start_matches('\u{feff}'))?
    } else {
        serde_json::Map::new()
    };
    let applied = if let Some(proj) = project_root {
        let ov = crate::config::load_sandbox_overrides_for_project(proj);
        apply_sandbox_overrides(&mut obj, &ov)
    } else {
        Vec::new()
    };
    let mut cfg: SandboxConfig = serde_json::from_value(Value::Object(obj))?;
    if cfg.work_dir.trim().is_empty() {
        cfg.work_dir = user_home()
            .join("rebound-sandbox")
            .join("work")
            .to_string_lossy()
            .into_owned();
    }
    cfg.work_dir = expand_env_vars(&cfg.work_dir);
    cfg.drive.sauvegardes = expand_env_vars(&cfg.drive.sauvegardes);
    // Linux project tools, mounted read-only at /outils; default: next to dossierTravail.
    if cfg.outils.trim().is_empty() {
        let base_dir = project_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(&cfg.work_dir));
        let parent = base_dir.parent().unwrap_or(Path::new("."));
        cfg.outils = parent.join("outils").to_string_lossy().into_owned();
    }
    cfg.outils = expand_env_vars(&cfg.outils);
    Ok((cfg, applied))
}

pub fn load_sandbox_config() -> Result<SandboxConfig> {
    load_sandbox_config_for_project(None).map(|(cfg, _)| cfg)
}

fn step(msg: &str) {
    println!("{msg}");
    append_supervisor_log(&format!("sandbox: {msg}"));
}

pub fn docker_bin_detected() -> Option<String> {
    if let Ok(env_d) = std::env::var("EASY_MCP_DOCKER") {
        if !env_d.trim().is_empty() {
            return Some(env_d);
        }
    }
    #[cfg(target_os = "windows")]
    let extra: &[&str] = &[r"C:\Program Files\Docker\Docker\resources\bin\docker.exe"];
    #[cfg(target_os = "macos")]
    let extra: &[&str] = &[
        "/usr/local/bin/docker",
        "/opt/homebrew/bin/docker",
        "/Applications/Docker.app/Contents/Resources/bin/docker",
        "/Applications/OrbStack.app/Contents/MacOS/xbin/docker",
    ];
    #[cfg(target_os = "linux")]
    let extra: &[&str] = &["/usr/bin/docker", "/usr/local/bin/docker", "/snap/bin/docker"];
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let extra: &[&str] = &[];

    for p in extra {
        if Path::new(p).is_file() {
            return Some((*p).to_string());
        }
    }
    crate::platform::resolve_command("docker", extra)
}

pub fn docker_bin() -> String {
    docker_bin_detected().unwrap_or_else(|| "docker".to_string())
}

pub fn podman_bin_detected() -> Option<String> {
    if let Ok(env_p) = std::env::var("EASY_MCP_PODMAN") {
        if !env_p.trim().is_empty() {
            return Some(env_p);
        }
    }
    #[cfg(target_os = "windows")]
    let extra: &[&str] = &[
        r"C:\Program Files\RedHat\Podman\podman.exe",
        r"C:\Program Files\Podman\podman.exe",
    ];
    #[cfg(target_os = "macos")]
    let extra: &[&str] = &[
        "/opt/podman/bin/podman",
        "/opt/homebrew/bin/podman",
        "/usr/local/bin/podman",
    ];
    #[cfg(target_os = "linux")]
    let extra: &[&str] = &["/usr/bin/podman", "/usr/local/bin/podman"];
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let extra: &[&str] = &[];

    crate::platform::resolve_command("podman", extra)
}

pub fn nerdctl_bin_detected() -> Option<String> {
    if let Ok(env_n) = std::env::var("EASY_MCP_NERDCTL") {
        if !env_n.trim().is_empty() {
            return Some(env_n);
        }
    }
    let mut owned: Vec<String> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            owned.push(format!(
                r"{local}\Programs\Rancher Desktop\resources\resources\win32\bin\nerdctl.exe"
            ));
        }
        owned.push(r"C:\Program Files\Rancher Desktop\resources\resources\win32\bin\nerdctl.exe".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        owned.push("/Applications/Rancher Desktop.app/Contents/Resources/resources/darwin/bin/nerdctl".to_string());
        owned.push("/opt/homebrew/bin/nerdctl".to_string());
        owned.push("/usr/local/bin/nerdctl".to_string());
    }
    #[cfg(target_os = "linux")]
    {
        owned.push("/usr/local/bin/nerdctl".to_string());
        owned.push("/usr/bin/nerdctl".to_string());
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    crate::platform::resolve_command("nerdctl", &refs)
}

pub fn resolve_container_cli(engine: &str, custom_cli: &str) -> Result<String> {
    match normalize_sandbox_engine(engine) {
        "docker" => Ok(docker_bin()),
        "podman" => podman_bin_detected().ok_or_else(|| {
            anyhow::anyhow!("Podman CLI not found: install Podman (https://podman.io) or switch engine.")
        }),
        "nerdctl" => nerdctl_bin_detected().ok_or_else(|| {
            anyhow::anyhow!("nerdctl CLI not found: install Rancher Desktop / containerd or switch engine.")
        }),
        "custom" => {
            let trimmed = if !custom_cli.trim().is_empty() {
                custom_cli.trim().to_string()
            } else {
                std::env::var("EASY_MCP_CONTAINER_CLI").unwrap_or_default().trim().to_string()
            };
            if trimmed.is_empty() {
                bail!("Custom container engine selected, but 'Custom container CLI' (binaireConteneur) is empty.");
            }
            let expanded = expand_env_vars(&trimmed);
            Ok(crate::platform::resolve_command(&expanded, &[]).unwrap_or(expanded))
        }
        other => bail!("Engine '{other}' is not a container CLI engine."),
    }
}

/// Qualifies short image names (e.g. `node:22-bookworm` -> `docker.io/library/node:22-bookworm`)
/// for Podman / nerdctl so unqualified short-name resolution never fails.
pub fn qualify_image_for_engine(engine: &str, image: &str) -> String {
    let trimmed = image.trim();
    if trimmed.is_empty() {
        return trimmed.to_string();
    }
    let eng = normalize_sandbox_engine(engine);
    if eng != "podman" && eng != "nerdctl" {
        return trimmed.to_string();
    }
    match trimmed.split_once('/') {
        None => format!("docker.io/library/{trimmed}"),
        Some((first, _)) => {
            if first.contains('.') || first.contains(':') || first == "localhost" {
                trimmed.to_string()
            } else {
                format!("docker.io/{trimmed}")
            }
        }
    }
}

async fn run_cli_with_timeout(bin: &str, args: &[&str], timeout: Duration) -> Option<std::process::Output> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    tokio::time::timeout(timeout, cmd.output()).await.ok().and_then(Result::ok)
}

async fn run_container_cli(bin: &str, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .await
        .with_context(|| format!("failed to run `{bin} {}`", args.join(" ")))?;
    if !out.status.success() {
        bail!(
            "{bin} {} failed: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn container_cli_ok(bin: &str) -> bool {
    run_cli_with_timeout(bin, &["info", "--format", "{{.ServerVersion}}"], Duration::from_secs(3))
        .await
        .is_some_and(|o| o.status.success())
        || run_cli_with_timeout(bin, &["info"], Duration::from_secs(3))
            .await
            .is_some_and(|o| o.status.success())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvDetection {
    pub os: String,
    pub docker_installed: bool,
    pub docker_running: bool,
    pub docker_variant: String,
    pub podman_installed: bool,
    pub podman_running: bool,
    pub nerdctl_installed: bool,
    pub nerdctl_running: bool,
    pub wsl_available: bool,
    pub wsl_distro_ready: bool,
    pub wsl_distro_name: String,
    pub wsl_distros: Vec<String>,
    pub bwrap_installed: bool,
    pub bwrap_ready: bool,
    pub tailscale_installed: bool,
    pub tailscale_signed_in: bool,
    pub tailscale_funnel_enabled: bool,
    pub tailscale_host: String,
    pub cloudflared_installed: bool,
    pub has_ffmpeg: bool,
    pub ocr_engine: String,
    pub interactive_desktop: bool,
    pub shortcut_exists: bool,
    pub recommended_engine: String,
    pub recommended_tunnel: String,
    pub any_sandbox_ready: bool,
}

pub fn pick_auto_engine(env: &EnvDetection) -> &'static str {
    if env.os == "linux" {
        if env.bwrap_ready {
            return "bwrap";
        }
        if env.docker_running {
            return "docker";
        }
        if env.podman_running || env.podman_installed {
            return "podman";
        }
        if env.nerdctl_running || env.nerdctl_installed {
            return "nerdctl";
        }
        if env.docker_installed {
            return "docker";
        }
        return "none";
    }
    if env.docker_running {
        return "docker";
    }
    if env.podman_running {
        return "podman";
    }
    if env.nerdctl_running {
        return "nerdctl";
    }
    if env.os == "windows" && env.wsl_distro_ready {
        return "wsl-bwrap";
    }
    if env.docker_installed {
        return "docker";
    }
    if env.podman_installed {
        return "podman";
    }
    if env.nerdctl_installed {
        return "nerdctl";
    }
    "none"
}

/// Fast parallel probe of container runtimes, bubblewrap/WSL2, and tunnels on this machine.
/// Never auto-starts Docker Desktop or Podman machines.
pub async fn detect_environment() -> EnvDetection {
    let os = std::env::consts::OS.to_string();
    let cfg = load_sandbox_config().unwrap_or_else(|_| serde_json::from_str("{}").unwrap());
    let target_wsl_distro = cfg.wsl_distro.clone();

    let has_ffmpeg =
        crate::platform::command_exists("ffmpeg") && crate::platform::command_exists("ffprobe");
    let ocr_engine = crate::mcp_hub::local_ocr_engine_name().to_string();
    let interactive_desktop = crate::platform::has_interactive_desktop();
    let shortcut_exists = crate::platform::desktop_shortcut_exists();

    if std::env::var("EASY_MCP_SKIP_ENV_PROBES").ok().as_deref() == Some("1") {
        let mut env = EnvDetection {
            os,
            docker_installed: false,
            docker_running: false,
            docker_variant: String::new(),
            podman_installed: false,
            podman_running: false,
            nerdctl_installed: false,
            nerdctl_running: false,
            wsl_available: false,
            wsl_distro_ready: false,
            wsl_distro_name: target_wsl_distro,
            wsl_distros: Vec::new(),
            bwrap_installed: false,
            bwrap_ready: false,
            tailscale_installed: false,
            tailscale_signed_in: false,
            tailscale_funnel_enabled: false,
            tailscale_host: String::new(),
            cloudflared_installed: crate::tunnel::cloudflared_path().is_file(),
            has_ffmpeg,
            ocr_engine,
            interactive_desktop,
            shortcut_exists,
            recommended_engine: "none".to_string(),
            recommended_tunnel: "cloudflare".to_string(),
            any_sandbox_ready: false,
        };
        env.recommended_engine = pick_auto_engine(&env).to_string();
        return env;
    }

    let docker_path = docker_bin_detected();
    let podman_path = podman_bin_detected();
    let nerdctl_path = nerdctl_bin_detected();
    let ts_path = {
        let b = tailscale_bin();
        if Path::new(&b).is_file() || crate::platform::command_exists(&b) {
            Some(b)
        } else {
            None
        }
    };
    let cloudflared_installed = crate::tunnel::cloudflared_path().is_file()
        || crate::platform::command_exists("cloudflared");

    let docker_fut = async {
        let Some(ref bin) = docker_path else {
            return (false, false, String::new());
        };
        let out = run_cli_with_timeout(
            bin,
            &["info", "--format", "{{.OperatingSystem}}|{{.Name}}"],
            Duration::from_millis(2200),
        )
        .await;
        let Some(o) = out else {
            return (true, false, String::new());
        };
        if !o.status.success() {
            return (true, false, String::new());
        }
        let txt = String::from_utf8_lossy(&o.stdout).to_lowercase();
        let variant = if txt.contains("orbstack") {
            "OrbStack"
        } else if txt.contains("colima") {
            "Colima"
        } else if txt.contains("rancher") {
            "Rancher Desktop"
        } else if txt.contains("docker desktop") {
            "Docker Desktop"
        } else {
            "Docker"
        };
        (true, true, variant.to_string())
    };

    let podman_fut = async {
        let Some(ref bin) = podman_path else {
            return (false, false);
        };
        let ok = run_cli_with_timeout(bin, &["info", "--format", "{{.Host.Arch}}"], Duration::from_millis(2200))
            .await
            .is_some_and(|o| o.status.success());
        (true, ok)
    };

    let nerdctl_fut = async {
        let Some(ref bin) = nerdctl_path else {
            return (false, false);
        };
        let ok = run_cli_with_timeout(bin, &["info"], Duration::from_millis(2200))
            .await
            .is_some_and(|o| o.status.success());
        (true, ok)
    };

    let wsl_fut = async {
        if !cfg!(target_os = "windows") && std::env::var("EASY_MCP_WSL").is_err() {
            return (false, false, Vec::new());
        }
        let Ok(Ok(distros)) = tokio::time::timeout(Duration::from_millis(2200), list_wsl_distros()).await else {
            return (false, false, Vec::new());
        };
        let names: Vec<String> = distros.iter().map(|d| d.name.clone()).collect();
        let ready = if distros.iter().any(|d| d.name.eq_ignore_ascii_case(&target_wsl_distro)) {
            tokio::time::timeout(Duration::from_millis(2500), check_wsl_sandbox(&target_wsl_distro))
                .await
                .ok()
                .and_then(Result::ok)
                .is_some_and(|r| r.ready)
        } else {
            false
        };
        (true, ready, names)
    };

    let bwrap_fut = async {
        if !cfg!(target_os = "linux") && std::env::var("EASY_MCP_BWRAP").is_err() {
            return (false, false);
        }
        match tokio::time::timeout(Duration::from_millis(2000), check_linux_bwrap_sandbox()).await {
            Ok(Ok(r)) => (r.bwrap_installed, r.ready),
            _ => (false, false),
        }
    };

    let ts_fut = async {
        if ts_path.is_none() {
            return (false, false, false, String::new());
        }
        let h = crate::tunnel::check_tailscale_funnel_health().await;
        (h.installed, h.signed_in, h.funnel_enabled, h.host)
    };

    let (
        (docker_installed, docker_running, docker_variant),
        (podman_installed, podman_running),
        (nerdctl_installed, nerdctl_running),
        (wsl_available, wsl_distro_ready, wsl_distros),
        (bwrap_installed, bwrap_ready),
        (tailscale_installed, tailscale_signed_in, tailscale_funnel_enabled, tailscale_host),
    ) = tokio::join!(docker_fut, podman_fut, nerdctl_fut, wsl_fut, bwrap_fut, ts_fut);

    let any_sandbox_ready =
        docker_running || podman_running || nerdctl_running || wsl_distro_ready || bwrap_ready
        || docker_installed || podman_installed || nerdctl_installed;
    let recommended_tunnel = if tailscale_signed_in && tailscale_funnel_enabled {
        "funnel".to_string()
    } else {
        "cloudflare".to_string()
    };

    let mut env = EnvDetection {
        os,
        docker_installed,
        docker_running,
        docker_variant,
        podman_installed,
        podman_running,
        nerdctl_installed,
        nerdctl_running,
        wsl_available,
        wsl_distro_ready,
        wsl_distro_name: target_wsl_distro,
        wsl_distros,
        bwrap_installed,
        bwrap_ready,
        tailscale_installed,
        tailscale_signed_in,
        tailscale_funnel_enabled,
        tailscale_host,
        cloudflared_installed,
        has_ffmpeg,
        ocr_engine,
        interactive_desktop,
        shortcut_exists,
        recommended_engine: String::new(),
        recommended_tunnel,
        any_sandbox_ready,
    };
    env.recommended_engine = pick_auto_engine(&env).to_string();
    env
}

/// Complete machine + config diagnostic for humans (`rebound-mcp doctor`) and AI agents (`rebound-mcp doctor --json`).
pub async fn build_doctor_report() -> Value {
    let env = detect_environment().await;
    let easy_cfg = crate::config::load_config();
    let sb_cfg = load_sandbox_config().ok();
    let perms = crate::config::load_permanent_instances();
    let running = crate::supervisor::list_running_instances();
    let exe_path = std::env::current_exe()
        .map(|p| crate::config::display_path(&p))
        .unwrap_or_default();

    let configured_tunnel = easy_cfg
        .get("tunnel")
        .and_then(|v| v.as_str())
        .unwrap_or("cloudflare")
        .to_string();
    let configured_trust = easy_cfg
        .get("trustMode")
        .and_then(|v| v.as_str())
        .unwrap_or("standard")
        .to_string();
    let configured_engine = sb_cfg
        .as_ref()
        .map(|c| c.normalized_engine().to_string())
        .unwrap_or_else(|| "docker".to_string());

    let mut next_steps: Vec<String> = Vec::new();
    if configured_trust == "standard" {
        next_steps.push("Tip: set trustMode=undoable (`rebound-mcp init --trust undoable`) for sticky \"Always allow\" in Claude, Grok, ChatGPT, Gemini, and other web MCP clients while keeping all server guards active.".into());
    }
    if !env.shortcut_exists {
        next_steps.push("Create a Desktop launcher with `rebound-mcp init --shortcut` (or in the built-in Guide).".into());
    }
    if configured_tunnel == "funnel" && !env.tailscale_funnel_enabled {
        next_steps.push("Tailscale Funnel is configured but not active: sign in to Tailscale and enable Funnel, or switch to Cloudflare (`rebound-mcp init --tunnel cloudflare`).".into());
    }
    if perms.is_empty() {
        next_steps.push("Add your first project folder with `rebound-mcp init --add-project <path>` or open `rebound-mcp` and follow the 4-step Guide.".into());
    }

    let skip_public_probe = std::env::var("EASY_MCP_SKIP_ENV_PROBES").ok().as_deref() == Some("1")
        || std::env::var("EASY_MCP_NO_TS_BOUNCE").is_ok()
        || !env.tailscale_funnel_enabled
        || env.tailscale_host.trim().is_empty();

    let public_funnel_check = if skip_public_probe {
        json!({
            "checked": false,
            "skipped": true,
            "host": env.tailscale_host,
            "publicIp": Value::Null,
            "wellKnownOk": Value::Null,
            "rootProxyTarget": Value::Null,
            "rootRouteBlocked": false,
            "routes": [],
        })
    } else {
        let host = env.tailscale_host.trim().trim_end_matches('.').to_string();
        let pub_ip = crate::tunnel::resolve_public_funnel_ip(&host).await;
        let client = crate::tunnel::probe_http_client_for_host(&host, pub_ip);
        let (root_target, wk_status) = tokio::join!(
            crate::tunnel::query_root_funnel_proxy(),
            crate::tunnel::probe_root_well_known_status(&client, &host)
        );
        let mut known_ports: std::collections::HashSet<u16> =
            running.iter().map(|r| r.port).collect();
        for p in &perms {
            known_ports.insert(p.port);
        }

        let active_funnel_perms: Vec<&crate::config::PermanentInstance> = perms
            .iter()
            .filter(|p| {
                running.iter().any(|r| r.port == p.port)
                    && crate::config::effective_tunnel_mode_for_folder(&p.folder) == "funnel"
            })
            .collect();
        let route_futs = active_funnel_perms.iter().map(|p| {
            let client = &client;
            let host = &host;
            async move {
                let reachable =
                    crate::tunnel::probe_public_funnel_route(client, host, &p.slug).await;
                json!({
                    "slug": p.slug,
                    "port": p.port,
                    "reachable": reachable,
                })
            }
        });
        let routes_json: Vec<Value> = futures_util::future::join_all(route_futs).await;
        let has_active_routes = !routes_json.is_empty();
        let any_route_ok = routes_json
            .iter()
            .any(|r| r["reachable"].as_bool() == Some(true));
        let well_known_ok = matches!(wk_status, crate::tunnel::RootWellKnownProbe::Ok);
        let root_blocked = root_target
            .as_deref()
            .is_some_and(|t| !crate::tunnel::is_local_target_in_ports(t, &known_ports))
            && (matches!(wk_status, crate::tunnel::RootWellKnownProbe::ServerError(_))
                || (matches!(wk_status, crate::tunnel::RootWellKnownProbe::TransportFailed)
                    && (!has_active_routes || any_route_ok)));
        if root_blocked {
            next_steps.push(format!(
                "Dead Tailscale root Funnel route / -> {} is blocking /.well-known/* for Gemini/Claude. Remove it with `tailscale funnel --https=443 --set-path=/ off` or the 1-click button in the dashboard.",
                root_target.as_deref().unwrap_or("/")
            ));
        }

        let dead_slugs: Vec<String> = routes_json
            .iter()
            .filter(|r| r["reachable"].as_bool() == Some(false))
            .filter_map(|r| r["slug"].as_str().map(|s| format!("/{s}")))
            .collect();
        if !dead_slugs.is_empty() {
            next_steps.push(format!(
                "Unreachable public Funnel route(s): {} -- click Repair Tailscale in the dashboard or restart the project.",
                dead_slugs.join(", ")
            ));
        }
        json!({
            "checked": true,
            "skipped": false,
            "host": host,
            "publicIp": pub_ip.map(|ip| Value::String(ip.to_string())).unwrap_or(Value::Null),
            "wellKnownOk": well_known_ok,
            "rootProxyTarget": root_target.map(Value::String).unwrap_or(Value::Null),
            "rootRouteBlocked": root_blocked,
            "routes": routes_json,
        })
    };

    let permanent_projects: Vec<Value> = perms
        .iter()
        .map(|p| {
            json!({
                "slug": p.slug,
                "folder": p.folder,
                "port": p.port,
                "autostart": p.autostart,
                "running": running.iter().any(|r| r.port == p.port),
            })
        })
        .collect();

    json!({
        "version": crate::config::APP_VERSION,
        "executable": exe_path,
        "configPath": crate::config::display_path(&crate::config::config_file()),
        "sandboxConfigPath": crate::config::display_path(&crate::config::sandbox_config_file()),
        "shortcutPath": crate::config::display_path(&crate::platform::desktop_shortcut_path()),
        "configured": {
            "engine": configured_engine,
            "tunnel": configured_tunnel,
            "trustMode": configured_trust,
            "trayIcon": easy_cfg.get("ui").and_then(|u| u.get("trayIcon")).and_then(|v| v.as_bool()).unwrap_or(true),
            "readOnly": easy_cfg.get("readOnly").and_then(|v| v.as_bool()).unwrap_or(false),
            "disableShell": easy_cfg.get("disableShell").and_then(|v| v.as_bool()).unwrap_or(true),
            "autoCleanDeadRootFunnel": easy_cfg.get("autoCleanDeadRootFunnel").and_then(|v| v.as_bool()).unwrap_or(false),
        },
        "environment": env,
        "publicFunnelCheck": public_funnel_check,
        "runningInstances": running.len(),
        "permanentProjects": permanent_projects,
        "nextSteps": next_steps,
    })
}

#[derive(Debug, Clone, Default)]
pub struct InitOptions {
    pub engine: Option<String>,
    pub custom_cli: Option<String>,
    pub tunnel: Option<String>,
    pub trust_mode: Option<String>,
    pub lang: Option<String>,
    pub tray_icon: Option<bool>,
    pub add_projects: Vec<String>,
    pub slug: Option<String>,
    pub read_only_folders: Vec<String>,
    pub shortcut: bool,
    pub autostart: Option<bool>,
    pub mark_onboarded: bool,
}

/// One-shot reproducible setup for humans and AI agents (`rebound-mcp init ...`).
/// Never writes secrets to stdout; idempotent when re-run with the same options.
pub fn run_init(opts: InitOptions) -> Result<Value> {
    let mut actions: Vec<String> = Vec::new();
    let mut easy = crate::config::load_config();
    let mut touched_easy = false;

    if let Some(ref tun) = opts.tunnel {
        let low = tun.trim().to_ascii_lowercase();
        if !matches!(low.as_str(), "cloudflare" | "funnel" | "none") {
            bail!("Invalid --tunnel '{tun}' (expected: cloudflare, funnel, or none)");
        }
        easy.insert("tunnel".to_string(), Value::String(low.clone()));
        touched_easy = true;
        actions.push(format!("tunnel={low}"));
    }
    if let Some(ref tm) = opts.trust_mode {
        let low = tm.trim().to_ascii_lowercase();
        if !matches!(low.as_str(), "standard" | "undoable" | "full") {
            bail!("Invalid --trust '{tm}' (expected: standard, undoable, or full)");
        }
        easy.insert("trustMode".to_string(), Value::String(low.clone()));
        touched_easy = true;
        actions.push(format!("trustMode={low}"));
    }
    if let Some(tray) = opts.tray_icon {
        crate::config::set_nested_value(&mut easy, "ui.trayIcon", Value::Bool(tray));
        touched_easy = true;
        actions.push(format!("ui.trayIcon={tray}"));
    }
    for entry in &opts.read_only_folders {
        let Some((raw_alias, raw_path)) = entry.split_once('=') else {
            bail!("Invalid --read-only-folder '{entry}' (expected format: alias=/path/to/dir)");
        };
        let alias = raw_alias.trim();
        let valid_alias = !alias.is_empty()
            && alias.len() <= 40
            && alias.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid_alias {
            bail!("Invalid read-only folder alias '{alias}'");
        }
        let expanded = expand_env_vars(raw_path.trim());
        if !Path::new(&expanded).is_dir() {
            bail!("Read-only folder does not exist: {expanded}");
        }
        let canon = fs::canonicalize(&expanded)
            .map(|p| crate::config::display_path(&p))
            .unwrap_or(expanded);
        crate::config::set_nested_value(
            &mut easy,
            &format!("lecture.{alias}"),
            Value::String(canon.clone()),
        );
        touched_easy = true;
        actions.push(format!("lecture.@{alias}={canon}"));
    }
    if touched_easy {
        let cfg_p = crate::config::config_file();
        if cfg_p.is_file() {
            let _ = fs::copy(&cfg_p, cfg_p.with_extension("json.bak"));
        }
        let json_txt = serde_json::to_string_pretty(&Value::Object(easy))? + "\n";
        write_atomic(&cfg_p, json_txt.as_bytes(), false)?;
        crate::config::invalidate_config_caches();
    }

    if opts.engine.is_some() || opts.custom_cli.is_some() || opts.autostart.is_some() {
        let sb_path = sandbox_config_file();
        let mut sb = crate::config::load_json_object(&sb_path);
        if let Some(ref eng) = opts.engine {
            let low = eng.trim().to_ascii_lowercase();
            if !VALID_SANDBOX_ENGINES.contains(&low.as_str()) {
                bail!(
                    "Invalid --engine '{eng}' (expected: {})",
                    VALID_SANDBOX_ENGINES.join(", ")
                );
            }
            sb.insert("moteur".to_string(), Value::String(low.clone()));
            actions.push(format!("engine={low}"));
        }
        if let Some(ref cli) = opts.custom_cli {
            sb.insert("binaireConteneur".to_string(), Value::String(cli.trim().to_string()));
            actions.push(format!("customCli={}", cli.trim()));
        }
        if let Some(auto) = opts.autostart {
            crate::config::set_nested_value(&mut sb, "superviseur.demarrageWindows", Value::Bool(auto));
            let st = crate::supervisor::ensure_startup_entry(auto);
            actions.push(format!("autostart={auto} ({st})"));
        }
        if sb_path.is_file() {
            let _ = fs::copy(&sb_path, sb_path.with_extension("json.bak"));
        }
        let json_txt = serde_json::to_string_pretty(&Value::Object(sb))? + "\n";
        write_atomic(&sb_path, json_txt.as_bytes(), false)?;
    }

    if opts.lang.is_some() || opts.mark_onboarded {
        let ui_prefs_path = crate::config::easy_mcp_home().join("interface.json");
        let mut prefs = crate::config::load_json_object(&ui_prefs_path);
        if let Some(ref l) = opts.lang {
            let low = l.trim().to_ascii_lowercase();
            if low != "fr" && low != "en" {
                bail!("Invalid --lang '{l}' (expected: fr or en)");
            }
            prefs.insert("langue".to_string(), Value::String(low.clone()));
            actions.push(format!("lang={low}"));
        }
        if opts.mark_onboarded {
            prefs.insert("onboardingDone".to_string(), Value::Bool(true));
            actions.push("onboardingDone=true".to_string());
        }
        let json_txt = serde_json::to_string_pretty(&Value::Object(prefs))? + "\n";
        write_atomic(&ui_prefs_path, json_txt.as_bytes(), false)?;
    }

    let mut added_projects: Vec<Value> = Vec::new();
    if !opts.add_projects.is_empty() {
        let mut list = crate::config::load_permanent_instances();
        for (idx, raw_dir) in opts.add_projects.iter().enumerate() {
            let expanded = expand_env_vars(raw_dir.trim());
            if expanded.is_empty() || !Path::new(&expanded).is_dir() {
                bail!("Project folder not found: {expanded}");
            }
            let canon = fs::canonicalize(&expanded)
                .map(|p| crate::config::display_path(&p))
                .unwrap_or(expanded);
            if let Some(existing) = list.iter().find(|i| i.folder.eq_ignore_ascii_case(&canon)) {
                added_projects.push(json!({
                    "slug": existing.slug,
                    "folder": existing.folder,
                    "port": existing.port,
                    "created": false,
                }));
                continue;
            }
            let desired_slug = if idx == 0 {
                opts.slug.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&canon)
            } else {
                &canon
            };
            let slug = crate::config::unique_slug(desired_slug, &list);
            let port = crate::config::next_permanent_port(&list);
            let inst = crate::config::PermanentInstance {
                id: crate::config::random_hex(8),
                slug: slug.clone(),
                folder: canon.clone(),
                port,
                token: crate::config::random_hex(24),
                autostart: true,
            };
            list.push(inst);
            crate::config::add_recent_project(&canon);
            added_projects.push(json!({
                "slug": slug,
                "folder": canon,
                "port": port,
                "created": true,
            }));
            actions.push(format!("project=/{slug} ({canon})"));
        }
        crate::config::save_permanent_instances(&list)?;
    }

    let mut shortcut_path_str = String::new();
    if opts.shortcut {
        let p = crate::platform::create_desktop_shortcut()?;
        shortcut_path_str = crate::config::display_path(&p);
        actions.push(format!("shortcut={shortcut_path_str}"));
    }

    Ok(json!({
        "ok": true,
        "actions": actions,
        "projects": added_projects,
        "shortcutPath": shortcut_path_str,
        "configPath": crate::config::display_path(&crate::config::config_file()),
        "sandboxConfigPath": crate::config::display_path(&sandbox_config_file()),
    }))
}

fn port_listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_ok()
}

/// Same folder after resolving links, `\\?\` prefixes, trailing separators and (on Windows) case.
fn same_dir(a: &str, b: &str) -> bool {
    fn norm(p: &str) -> String {
        let raw = fs::canonicalize(p).map(|c| c.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string());
        let s = raw.strip_prefix(r"\\?\").unwrap_or(&raw).trim_end_matches(['\\', '/']).to_string();
        if cfg!(target_os = "windows") { s.to_lowercase() } else { s }
    }
    norm(a) == norm(b)
}

async fn ensure_container_engine(engine: &str, bin: &str) -> Result<()> {
    if container_cli_ok(bin).await {
        return Ok(());
    }
    match normalize_sandbox_engine(engine) {
        "podman" => {
            step("Starting Podman machine...");
            let started = Command::new(bin)
                .args(["machine", "start"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success());
            if started {
                for _ in 0..30 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if container_cli_ok(bin).await {
                        return Ok(());
                    }
                }
            }
            bail!("Podman engine is not responding. Run `podman machine init && podman machine start` (or switch to Direct mode / another engine in Settings).");
        }
        "nerdctl" => {
            bail!("nerdctl / containerd engine is not responding. Start Rancher Desktop, Lima, or containerd first (or switch to Direct mode / another engine in Settings).");
        }
        "custom" => {
            bail!("Custom container engine `{bin}` is not responding (`{bin} info` failed). Start its daemon/VM first or switch engine in Settings.");
        }
        _ => {
            // Docker (Docker Desktop / OrbStack / Colima / Linux dockerd)
            #[cfg(target_os = "windows")]
            {
                // Headless launch: disable the Docker dashboard on startup.
                if let Ok(appdata) = std::env::var("APPDATA") {
                    let st = Path::new(&appdata).join("Docker").join("settings-store.json");
                    if let Some(mut j) = fs::read_to_string(&st).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                        if let Some(o) = j.as_object_mut() {
                            o.insert("OpenUIOnStartupDisabled".into(), Value::Bool(true));
                            fs::write(&st, serde_json::to_string_pretty(&j)?)?;
                        }
                    }
                }
            }
            let started = Command::new(bin)
                .args(["desktop", "start", "--detach"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success());
            if !started {
                #[cfg(target_os = "windows")]
                {
                    let exe = r"C:\Program Files\Docker\Docker\Docker Desktop.exe";
                    if !Path::new(exe).is_file() {
                        bail!("Docker Desktop not found. You can run rebound-mcp without Docker using Direct mode, Podman, nerdctl, or WSL2 + bubblewrap (see Settings or the Setup Guide).");
                    }
                    std::process::Command::new(exe).spawn().context("cannot start Docker Desktop")?;
                }
                #[cfg(target_os = "macos")]
                {
                    if Path::new("/Applications/Docker.app").exists() {
                        std::process::Command::new("open")
                            .args(["-a", "Docker"])
                            .spawn()
                            .context("cannot start Docker Desktop")?;
                    } else if Path::new("/Applications/OrbStack.app").exists() {
                        std::process::Command::new("open")
                            .args(["-a", "OrbStack"])
                            .spawn()
                            .context("cannot start OrbStack")?;
                    } else {
                        bail!("Docker is not running. Start Docker Desktop / OrbStack / Colima, or switch to Podman, nerdctl, or Direct mode (no Docker) in Settings.");
                    }
                }
                #[cfg(target_os = "linux")]
                bail!("Docker daemon is not running: start it (`sudo systemctl start docker`), or switch engine to native `bwrap`, `podman`, or Direct mode (`none`).");
                #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
                bail!("Docker is not running: start the Docker engine or switch engine in Settings.");
            }
            step("Starting Docker engine (up to 2 minutes; if it asks for an update, respond to it)...");
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if container_cli_ok(bin).await {
                    return Ok(());
                }
            }
            bail!("Docker engine did not respond after 2 minutes.")
        }
    }
}

async fn remove_containers(cfg: &SandboxConfig, bin: &str) {
    let _ = run_container_cli(bin, &["rm", "-f", &cfg.work_container, &cfg.guard_container]).await;
}

async fn start_containers(cfg: &SandboxConfig, engine: &str, bin: &str) -> Result<()> {
    remove_containers(cfg, bin).await;
    fs::create_dir_all(&cfg.work_dir)?;
    fs::create_dir_all(Path::new(&cfg.outils).join("bin"))?;

    let cpus = cfg.cpus.to_string();
    let m_work = format!("{}:/travail", cfg.work_dir);
    let m_caches = format!("{}:/caches", cfg.caches_volume);
    let m_tools = format!("{}:/outils:ro", cfg.outils);
    let work_image = qualify_image_for_engine(engine, &cfg.image);

    if cfg.allow_local_network {
        step("  Local network mode ON (autoriserReseauLocal): skipping network guard container.");
        let mut args = vec![
            "run", "-d", "--name", &cfg.work_container, "--init",
            "--cap-drop", "ALL", "--cap-add", "CHOWN", "--cap-add", "DAC_OVERRIDE", "--cap-add", "FOWNER",
            "--cap-add", "FSETID", "--cap-add", "SETUID", "--cap-add", "SETGID", "--cap-add", "KILL",
            "--security-opt", "no-new-privileges", "--cpus", &cpus, "--memory", &cfg.memory,
            "--memory-swap", &cfg.memory, "--pids-limit", "2048",
            "-v", &m_work, "-v", &m_caches, "-v", &m_tools, "-w", "/travail",
            "-e", "NPM_CONFIG_CACHE=/caches/npm", "-e", "PIP_CACHE_DIR=/caches/pip",
            "-e", "DEBIAN_FRONTEND=noninteractive",
            "-e", "PATH=/outils/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "-e", "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1",
        ];
        if normalize_sandbox_engine(engine) == "docker" {
            args.push("--add-host=host.docker.internal:host-gateway");
        }
        args.extend([work_image.as_str(), "sleep", "infinity"]);
        run_container_cli(bin, &args).await?;
        return Ok(());
    }

    // Built every time: build cache makes it instant, and a changed regles.sh is never left stale.
    // For Podman/nerdctl, qualify `FROM alpine:3.20` to `docker.io/library/alpine:3.20` so short-name policy never blocks build.
    let repo_guard_dir = find_repo_root().join("bac-a-sable").join("garde");
    let needs_qualified_base = matches!(normalize_sandbox_engine(engine), "podman" | "nerdctl");
    let guard_dir = if !needs_qualified_base
        && repo_guard_dir.join("Dockerfile").is_file()
        && repo_guard_dir.join("regles.sh").is_file()
    {
        repo_guard_dir
    } else {
        let embedded_dir = crate::config::easy_mcp_home().join("guard-build");
        fs::create_dir_all(&embedded_dir)?;
        let dockerfile = if needs_qualified_base {
            EMBEDDED_GUARD_DOCKERFILE.replace("FROM alpine:", "FROM docker.io/library/alpine:")
        } else {
            EMBEDDED_GUARD_DOCKERFILE.to_string()
        };
        fs::write(embedded_dir.join("Dockerfile"), dockerfile)?;
        fs::write(embedded_dir.join("regles.sh"), EMBEDDED_GUARD_REGLES)?;
        embedded_dir
    };
    run_container_cli(bin, &["build", "-q", "-t", GUARD_IMAGE, &guard_dir.to_string_lossy()])
        .await
        .context("network guard image build failed")?;
    run_container_cli(bin, &[
        "run", "-d", "--name", &cfg.guard_container,
        "--cap-drop", "ALL", "--cap-add", "NET_ADMIN", "--cap-add", "NET_RAW",
        GUARD_IMAGE,
    ])
    .await?;
    let mut ready = false;
    for _ in 0..20 {
        if run_container_cli(bin, &["exec", &cfg.guard_container, "test", "-f", "/tmp/pret"]).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if !ready {
        let logs = Command::new(bin).args(["logs", &cfg.guard_container]).output().await;
        let logs = logs
            .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
            .unwrap_or_default();
        bail!("network guard failed to apply firewall rules: {}", logs.trim());
    }

    let net = format!("container:{}", cfg.guard_container);
    // Capabilities: only what apt/npm need as root; never docker.sock; --init reaps finished processes.
    run_container_cli(bin, &[
        "run", "-d", "--name", &cfg.work_container, "--init", "--network", &net,
        "--cap-drop", "ALL", "--cap-add", "CHOWN", "--cap-add", "DAC_OVERRIDE", "--cap-add", "FOWNER",
        "--cap-add", "FSETID", "--cap-add", "SETUID", "--cap-add", "SETGID", "--cap-add", "KILL",
        "--security-opt", "no-new-privileges", "--cpus", &cpus, "--memory", &cfg.memory,
        "--memory-swap", &cfg.memory, "--pids-limit", "2048",
        "-v", &m_work, "-v", &m_caches, "-v", &m_tools, "-w", "/travail",
        "-e", "NPM_CONFIG_CACHE=/caches/npm", "-e", "PIP_CACHE_DIR=/caches/pip",
        "-e", "DEBIAN_FRONTEND=noninteractive",
        "-e", "PATH=/outils/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        "-e", "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1",
        &work_image, "sleep", "infinity",
    ])
    .await?;
    Ok(())
}

async fn cmd_stdout(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Targets the box must NEVER reach: PC gateway and DNS, Tailscale peers, the host itself.
async fn forbidden_targets(port: u16) -> Vec<String> {
    let ip = r"(\d{1,3}(?:\.\d{1,3}){3})";
    let private = regex::Regex::new(r"^(10|172|192\.168|100)\.").unwrap();
    let mut out: Vec<String> = Vec::new();

    #[cfg(target_os = "windows")]
    let (routes, dns) = {
        let r = cmd_stdout("route", &["print", "-4", "0.0.0.0"]).await;
        let re = regex::Regex::new(&format!(r"(?m)^\s*0\.0\.0\.0\s+0\.0\.0\.0\s+{ip}\s")).unwrap();
        let gws: Vec<String> = re.captures_iter(&r).map(|c| c[1].to_string()).collect();
        let d = cmd_stdout("netsh", &["interface", "ipv4", "show", "dnsservers"]).await;
        (gws, d)
    };
    #[cfg(not(target_os = "windows"))]
    let (routes, dns) = {
        let r = format!(
            "{}{}",
            cmd_stdout("ip", &["-4", "route", "show", "default"]).await,
            cmd_stdout("route", &["-n", "get", "default"]).await
        );
        let re = regex::Regex::new(&format!(r"(?:via|gateway:)\s+{ip}")).unwrap();
        let gws: Vec<String> = re.captures_iter(&r).map(|c| c[1].to_string()).collect();
        let d = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        (gws, d)
    };
    for g in routes.into_iter().filter(|g| g != "0.0.0.0") {
        out.push(format!("{g}:53"));
        out.push(format!("{g}:80"));
    }
    let ip_re = regex::Regex::new(ip).unwrap();
    for m in ip_re.find_iter(&dns).map(|m| m.as_str()).filter(|a| private.is_match(a)) {
        out.push(format!("{m}:53"));
    }

    // IPv4 only: TailscaleIPs order varies (IPv6 can come first) and the guard drops all IPv6 anyway.
    let ipv4 = |n: &Value| -> Vec<String> {
        n["TailscaleIPs"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| x.contains('.')).map(String::from).collect())
            .unwrap_or_default()
    };
    let ts = cmd_stdout(&tailscale_bin(), &["status", "--json"]).await;
    if let Ok(v) = serde_json::from_str::<Value>(&ts) {
        for me in ipv4(&v["Self"]) {
            out.push(format!("{me}:{port}"));
        }
        if let Some(peers) = v.get("Peer").and_then(|p| p.as_object()) {
            for p in peers.values().filter(|p| p["Online"].as_bool() == Some(true)) {
                for a in ipv4(p) {
                    out.push(format!("{a}:22"));
                }
            }
        }
    }
    out.push(format!("host.docker.internal:{port}"));
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.clone()));
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WslDistroInfo {
    pub name: String,
    pub state: String,
    pub version: u32,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WslCheckReport {
    pub distro: String,
    pub wsl_available: bool,
    pub distro_found: bool,
    pub wsl_version: Option<u32>,
    pub interop_disabled_in_conf: bool,
    pub interop_runtime_blocked: bool,
    pub bwrap_installed: bool,
    pub ready: bool,
    pub issues: Vec<String>,
}

/// Decodes `wsl.exe` output (UTF-16LE on Windows, UTF-8 elsewhere).
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let has_utf16_bom = bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE;
    let looks_utf16 = has_utf16_bom
        || (bytes.len() >= 4
            && bytes.len() % 2 == 0
            && bytes.iter().skip(1).step_by(2).take(16).filter(|&&b| b == 0).count() >= 4);
    if looks_utf16 {
        let slice = if has_utf16_bom { &bytes[2..] } else { bytes };
        let u16s: Vec<u16> = slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Parses `wsl -l -v` output into structured distro entries.
pub fn parse_wsl_list_verbose(raw: &[u8]) -> Vec<WslDistroInfo> {
    let text = decode_wsl_output(raw);
    let mut out = Vec::new();
    for line in text.lines() {
        let cleaned = line.replace('\0', "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_default = trimmed.starts_with('*');
        let body = trimmed.trim_start_matches('*').trim();
        let cols: Vec<&str> = body.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let Ok(version) = cols[cols.len() - 1].parse::<u32>() else {
            continue;
        };
        let state = cols[cols.len() - 2].to_string();
        let name = cols[..cols.len() - 2].join(" ");
        if !name.is_empty() {
            out.push(WslDistroInfo {
                name,
                state,
                version,
                is_default,
            });
        }
    }
    out
}

/// Returns true iff `/etc/wsl.conf` sets `enabled = false` under `[interop]`.
pub fn wsl_conf_disables_interop(content: &str) -> bool {
    let mut in_interop = false;
    let mut disabled = false;
    for raw_line in content.lines() {
        let line = raw_line
            .split('#')
            .next()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_interop = section.eq_ignore_ascii_case("interop");
            continue;
        }
        if in_interop {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("enabled") {
                    let val = v.trim();
                    disabled = val.eq_ignore_ascii_case("false") || val == "0";
                }
            }
        }
    }
    disabled
}

async fn run_wsl(args: &[&str]) -> Result<std::process::Output> {
    let bin = wsl_bin();
    let mut cmd = Command::new(&bin);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output()
        .await
        .with_context(|| format!("failed to run `{bin} {}`", args.join(" ")))
}

pub async fn list_wsl_distros() -> Result<Vec<WslDistroInfo>> {
    let out = run_wsl(&["-l", "-v"]).await?;
    if !out.status.success() {
        bail!(
            "wsl -l -v failed: {}{}",
            decode_wsl_output(&out.stdout).trim(),
            decode_wsl_output(&out.stderr).trim()
        );
    }
    Ok(parse_wsl_list_verbose(&out.stdout))
}

/// Checks whether a WSL2 distro is installed, hardened (`[interop] enabled=false`), and has `bwrap`.
pub async fn check_wsl_sandbox(distro: &str) -> Result<WslCheckReport> {
    let mut issues = Vec::new();
    let distros = match list_wsl_distros().await {
        Ok(d) => d,
        Err(e) => {
            issues.push(format!("WSL2 unavailable: {e}"));
            return Ok(WslCheckReport {
                distro: distro.to_string(),
                wsl_available: false,
                distro_found: false,
                wsl_version: None,
                interop_disabled_in_conf: false,
                interop_runtime_blocked: false,
                bwrap_installed: false,
                ready: false,
                issues,
            });
        }
    };

    let found = distros
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(distro));
    let Some(info) = found else {
        let existing: Vec<&str> = distros.iter().map(|d| d.name.as_str()).collect();
        issues.push(format!(
            "WSL distro '{}' not found (available: {}). Run `rebound-mcp sandbox setup-wsl --distro {}` or `bac-a-sable/installer-wsl.ps1`.",
            distro,
            if existing.is_empty() { "none".to_string() } else { existing.join(", ") },
            distro
        ));
        return Ok(WslCheckReport {
            distro: distro.to_string(),
            wsl_available: true,
            distro_found: false,
            wsl_version: None,
            interop_disabled_in_conf: false,
            interop_runtime_blocked: false,
            bwrap_installed: false,
            ready: false,
            issues,
        });
    };

    if info.version != 2 {
        issues.push(format!(
            "WSL distro '{}' is WSL version {} (WSL 2 required: run `wsl --set-version {} 2`).",
            info.name, info.version, info.name
        ));
    }

    let conf_out = run_wsl(&["-d", &info.name, "--", "sh", "-c", "cat /etc/wsl.conf 2>/dev/null || true"]).await?;
    let conf_txt = String::from_utf8_lossy(&conf_out.stdout).into_owned();
    let interop_disabled_in_conf = wsl_conf_disables_interop(&conf_txt);
    if !interop_disabled_in_conf {
        issues.push(format!(
            "/etc/wsl.conf in '{}' does not disable Windows interop ([interop] enabled=false). Run `rebound-mcp sandbox setup-wsl --distro {}`.",
            info.name, info.name
        ));
    }

    let probe_out = run_wsl(&[
        "-d",
        &info.name,
        "--",
        "sh",
        "-c",
        "if [ -e /proc/sys/fs/binfmt_misc/WSLInterop ] || [ -e /proc/sys/fs/binfmt_misc/WSLInterop-late ]; then echo INTEROP_ACTIVE; else echo INTEROP_OFF; fi; command -v bwrap >/dev/null 2>&1 && echo BWRAP_OK || echo BWRAP_MISSING",
    ])
    .await?;
    let probe_txt = String::from_utf8_lossy(&probe_out.stdout);
    let interop_runtime_blocked = probe_txt.lines().any(|l| l.trim() == "INTEROP_OFF");
    let bwrap_installed = probe_txt.lines().any(|l| l.trim() == "BWRAP_OK");
    if !interop_runtime_blocked {
        issues.push(format!(
            "Windows interop is still active in running distro '{}' (restart it with `wsl --terminate {}`).",
            info.name, info.name
        ));
    }
    if !bwrap_installed {
        issues.push(format!(
            "bubblewrap (bwrap) is not installed in '{}' (install with `apt-get install -y bubblewrap` or `rebound-mcp sandbox setup-wsl --distro {}`).",
            info.name, info.name
        ));
    }

    let ready = info.version == 2
        && interop_disabled_in_conf
        && interop_runtime_blocked
        && bwrap_installed;
    Ok(WslCheckReport {
        distro: info.name.clone(),
        wsl_available: true,
        distro_found: true,
        wsl_version: Some(info.version),
        interop_disabled_in_conf,
        interop_runtime_blocked,
        bwrap_installed,
        ready,
        issues,
    })
}

/// Hardens an existing WSL2 distro (or installs a base Debian/Ubuntu distro when missing):
/// installs `bubblewrap`, writes `[interop] enabled=false` into `/etc/wsl.conf`, restarts the distro, and verifies.
pub async fn setup_wsl_sandbox(distro: &str, base_distro: Option<&str>) -> Result<WslCheckReport> {
    let target = distro.trim();
    if target.is_empty()
        || !target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        bail!("Invalid WSL distro name: {distro}");
    }
    let distros = list_wsl_distros().await?;
    let mut actual_distro = target.to_string();
    if !distros.iter().any(|d| d.name.eq_ignore_ascii_case(target)) {
        let base = base_distro.unwrap_or("Debian");
        step(&format!(
            "WSL distro '{target}' not found; installing base distro '{base}' via wsl --install --no-launch..."
        ));
        let inst = run_wsl(&["--install", "-d", base, "--no-launch"]).await?;
        if !inst.status.success() {
            bail!(
                "Failed to install WSL distro '{base}': {}{}",
                decode_wsl_output(&inst.stdout).trim(),
                decode_wsl_output(&inst.stderr).trim()
            );
        }
        actual_distro = base.to_string();
    }

    step(&format!("Installing bubblewrap and hardening /etc/wsl.conf in '{actual_distro}'..."));
    let harden_script = concat!(
        "set -eu; ",
        "if ! command -v bwrap >/dev/null 2>&1; then ",
        "  if command -v apt-get >/dev/null 2>&1; then DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq bubblewrap; ",
        "  elif command -v apk >/dev/null 2>&1; then apk add --no-cache bubblewrap; ",
        "  elif command -v dnf >/dev/null 2>&1; then dnf install -y -q bubblewrap; ",
        "  elif command -v pacman >/dev/null 2>&1; then pacman -Sy --noconfirm bubblewrap; ",
        "  else echo 'No supported package manager to install bubblewrap' >&2; exit 1; fi; ",
        "fi; ",
        "touch /etc/wsl.conf; ",
        "if grep -qi '^\\[interop\\]' /etc/wsl.conf; then ",
        "  awk 'BEGIN{s=0;done=0} /^\\[/{if(s&&!done){print \"enabled=false\";print \"appendWindowsPath=false\";done=1} s=(tolower($0)==\"[interop]\"); print; next} s && /^[[:space:]]*(enabled|appendWindowsPath)[[:space:]]*=/{next} {print} END{if(s&&!done){print \"enabled=false\";print \"appendWindowsPath=false\"}}' /etc/wsl.conf > /tmp/wsl.conf.new && mv /tmp/wsl.conf.new /etc/wsl.conf; ",
        "else ",
        "  printf '\\n[interop]\\nenabled=false\\nappendWindowsPath=false\\n' >> /etc/wsl.conf; ",
        "fi"
    );
    let out = run_wsl(&["-d", &actual_distro, "-u", "root", "--", "sh", "-c", harden_script]).await?;
    if !out.status.success() {
        bail!(
            "Failed to harden WSL distro '{actual_distro}': {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    step(&format!("Restarting '{actual_distro}' so [interop] enabled=false takes effect..."));
    let _ = run_wsl(&["--terminate", &actual_distro]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let report = check_wsl_sandbox(&actual_distro).await?;
    if !report.ready {
        bail!("WSL sandbox setup incomplete: {}", report.issues.join("; "));
    }
    step(&format!("WSL2 + bubblewrap sandbox '{actual_distro}' is ready."));
    Ok(report)
}

async fn ensure_wsl_ready(cfg: &SandboxConfig) -> Result<()> {
    let mut report = check_wsl_sandbox(&cfg.wsl_distro).await?;
    if report.distro_found
        && report.wsl_version == Some(2)
        && report.interop_disabled_in_conf
        && !report.interop_runtime_blocked
    {
        step(&format!(
            "  Restarting WSL distro '{}' to apply [interop] enabled=false...",
            cfg.wsl_distro
        ));
        let _ = run_wsl(&["--terminate", &cfg.wsl_distro]).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        report = check_wsl_sandbox(&cfg.wsl_distro).await?;
    }
    if !report.ready {
        bail!(
            "WSL2 + bubblewrap sandbox '{}' is not ready:\n- {}",
            cfg.wsl_distro,
            report.issues.join("\n- ")
        );
    }
    step(&format!(
        "  WSL2 distro '{}' verified (WSL 2, interop disabled, bwrap installed).",
        report.distro
    ));
    Ok(())
}

/// Proof on every startup in WSL2 + bubblewrap mode:
/// /travail works, /mnt/c is hidden inside bwrap, Windows interop cannot run,
/// and network is completely disconnected when wslReseau=none.
async fn test_wsl_isolation(cfg: &SandboxConfig) -> Result<()> {
    fs::create_dir_all(&cfg.work_dir)?;
    fs::create_dir_all(Path::new(&cfg.outils).join("bin"))?;

    let unshare_net = cfg.effective_wsl_net() == "none";
    let probe_cmd = concat!(
        "test -d /travail && echo WORK_OK || echo WORK_FAIL; ",
        "test -e /mnt/c && echo MNT_LEAK || echo MNT_HIDDEN; ",
        "command -v powershell.exe >/dev/null 2>&1 && echo INTEROP_LEAK || echo INTEROP_HIDDEN; ",
        "if [ -e /proc/sys/fs/binfmt_misc/WSLInterop ] || [ -e /proc/sys/fs/binfmt_misc/WSLInterop-late ]; then echo BINFMT_LEAK; else echo BINFMT_HIDDEN; fi; ",
        "if timeout 3 sh -c 'exec 3<>/dev/tcp/1.1.1.1/443' 2>/dev/null; then echo NET_OPEN; else echo NET_CLOSED; fi"
    );
    let args = build_wsl_bwrap_args(
        &cfg.wsl_distro,
        Path::new(&cfg.work_dir),
        "/travail",
        Some(Path::new(&cfg.outils)),
        unshare_net,
        probe_cmd,
    );
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_wsl(&arg_refs).await?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for l in stdout.lines() {
        step(&format!("  {l}"));
    }
    if !out.status.success() {
        bail!(
            "bubblewrap isolation probe failed (exit {:?}): {}{}",
            out.status.code(),
            stdout.trim(),
            stderr.trim()
        );
    }
    if !stdout.lines().any(|l| l.trim() == "WORK_OK") {
        bail!("Sandbox working folder /travail is unreachable inside bubblewrap.");
    }
    if stdout.lines().any(|l| l.trim() == "MNT_LEAK") {
        bail!("Host /mnt/c is visible inside bubblewrap: aborting for safety.");
    }
    if stdout.lines().any(|l| l.trim() == "INTEROP_LEAK" || l.trim() == "BINFMT_LEAK") {
        bail!("Windows interop leaked inside bubblewrap: aborting for safety.");
    }
    if unshare_net && stdout.lines().any(|l| l.trim() == "NET_OPEN") {
        bail!("Network is reachable despite wslReseau=none (--unshare-net): aborting for safety.");
    }
    if !unshare_net {
        step("  WSL2 network mode is 'shared': outbound network enabled inside bubblewrap (no Docker bas-garde firewall).");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxBwrapCheckReport {
    pub bwrap_bin: String,
    pub bwrap_installed: bool,
    pub unprivileged_ns_ok: bool,
    pub ready: bool,
    pub issues: Vec<String>,
}

/// Checks whether native Linux bubblewrap (`bwrap`) is installed and unprivileged user namespaces work.
pub async fn check_linux_bwrap_sandbox() -> Result<LinuxBwrapCheckReport> {
    let bin = bwrap_bin();
    let mut issues = Vec::new();
    let ver_out = Command::new(&bin).arg("--version").output().await;
    let bwrap_installed = ver_out.as_ref().is_ok_and(|o| o.status.success());
    if !bwrap_installed {
        issues.push(
            "bubblewrap (bwrap) is not installed (install with `sudo apt install bubblewrap` / `sudo dnf install bubblewrap` / `sudo pacman -S bubblewrap`)."
                .to_string(),
        );
        return Ok(LinuxBwrapCheckReport {
            bwrap_bin: bin,
            bwrap_installed: false,
            unprivileged_ns_ok: false,
            ready: false,
            issues,
        });
    }
    let probe = Command::new(&bin)
        .args(["--ro-bind", "/", "/", "--unshare-pid", "--proc", "/proc", "--", "true"])
        .output()
        .await;
    let unprivileged_ns_ok = probe.as_ref().is_ok_and(|o| o.status.success());
    if !unprivileged_ns_ok {
        let err_detail = probe
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "namespace probe failed".to_string());
        issues.push(format!(
            "Unprivileged user namespaces failed in bwrap ({err_detail}). On Ubuntu 24.04+, check AppArmor profile or sysctl kernel.apparmor_restrict_unprivileged_userns."
        ));
    }
    let ready = bwrap_installed && unprivileged_ns_ok;
    Ok(LinuxBwrapCheckReport {
        bwrap_bin: bin,
        bwrap_installed,
        unprivileged_ns_ok,
        ready,
        issues,
    })
}

async fn ensure_linux_bwrap_ready() -> Result<()> {
    let report = check_linux_bwrap_sandbox().await?;
    if !report.ready {
        bail!(
            "Native Linux bubblewrap sandbox is not ready:\n- {}",
            report.issues.join("\n- ")
        );
    }
    step(&format!(
        "  Native Linux bubblewrap verified ({}).",
        report.bwrap_bin
    ));
    Ok(())
}

async fn test_linux_bwrap_isolation(cfg: &SandboxConfig) -> Result<()> {
    fs::create_dir_all(&cfg.work_dir)?;
    fs::create_dir_all(Path::new(&cfg.outils).join("bin"))?;

    let unshare_net = cfg.effective_wsl_net() == "none";
    let probe_cmd = concat!(
        "test -d /travail && echo WORK_OK || echo WORK_FAIL; ",
        "test \"$HOME\" = \"/home/sandbox\" && echo HOME_OK || echo HOME_LEAK; ",
        "if timeout 3 sh -c 'exec 3<>/dev/tcp/1.1.1.1/443' 2>/dev/null; then echo NET_OPEN; else echo NET_CLOSED; fi"
    );
    let args = build_linux_bwrap_args(
        Path::new(&cfg.work_dir),
        "/travail",
        Some(Path::new(&cfg.outils)),
        unshare_net,
        &bwrap_bin(),
        probe_cmd,
    );
    let out = Command::new("sh").args(&args).output().await?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for l in stdout.lines() {
        step(&format!("  {l}"));
    }
    if !out.status.success() {
        bail!(
            "bubblewrap isolation probe failed (exit {:?}): {}{}",
            out.status.code(),
            stdout.trim(),
            stderr.trim()
        );
    }
    if !stdout.lines().any(|l| l.trim() == "WORK_OK") {
        bail!("Sandbox working folder /travail is unreachable inside bubblewrap.");
    }
    if stdout.lines().any(|l| l.trim() == "HOME_LEAK") {
        bail!("Host HOME leaked inside bubblewrap: aborting for safety.");
    }
    if unshare_net && stdout.lines().any(|l| l.trim() == "NET_OPEN") {
        bail!("Network is reachable despite wslReseau=none (--unshare-net): aborting for safety.");
    }
    if !unshare_net {
        step("  bubblewrap network mode is 'shared': outbound network enabled inside sandbox.");
    }
    Ok(())
}

/// Proof on every startup: Internet works, no forbidden target responds (unless local network is explicitly allowed).
async fn test_isolation(cfg: &SandboxConfig, bin: &str) -> Result<()> {
    let mut script = String::from(
        r#"probe(){ timeout 5 bash -c "</dev/tcp/$1/$2" 2>/dev/null && echo "OPEN $1:$2" || echo "closed $1:$2"; }; probe google.com 443; "#,
    );
    if !cfg.allow_local_network {
        for t in forbidden_targets(cfg.port).await {
            if let Some((h, p)) = t.rsplit_once(':') {
                script.push_str(&format!("probe {h} {p}; "));
            }
        }
    }
    let res = run_container_cli(bin, &["exec", &cfg.work_container, "bash", "-c", &script]).await?;
    for l in res.lines() {
        step(&format!("  {l}"));
    }
    if !res.lines().any(|l| l.starts_with("OPEN google.com:443")) {
        bail!("Internet is unreachable from inside the sandbox.");
    }
    if cfg.allow_local_network {
        step("  Local network access allowed (autoriserReseauLocal=true): LAN/Tailscale isolation check skipped.");
        return Ok(());
    }
    let leaks: Vec<&str> = res.lines().filter(|l| l.starts_with("OPEN") && !l.contains("google.com")).collect();
    if !leaks.is_empty() {
        remove_containers(cfg, bin).await;
        bail!("the sandbox can reach the host network ({}): aborting for safety.", leaks.join(", "));
    }
    Ok(())
}

/// Drive sync via rclone bisync, only when configured; otherwise logs and skips.
async fn sync_drive(cfg: &SandboxConfig, direction: &str) -> Result<()> {
    let d = &cfg.drive;
    if d.distant.trim().is_empty() {
        step("  Drive sync not configured (config.json: drive.distant empty): skipping.");
        return Ok(());
    }
    let sv = PathBuf::from(&d.sauvegardes);
    let date = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let mut args: Vec<String> = [
        "bisync", &cfg.work_dir, &d.distant, "--resilient", "--recover", "--max-lock", "15m",
        "--max-delete", &d.max_deletes.to_string(), "--drive-skip-gdocs", "--create-empty-src-dirs",
        "--exclude", "desktop.ini", "--exclude", "~$*", "--exclude", "*.tmp", "--exclude", "node_modules/**", "--exclude", ".rebound-worktrees/**",
        "--backup-dir1", &sv.join("local").join(&date).to_string_lossy(),
        "--backup-dir2", &format!("{}-sauvegardes/{date}", d.distant), "-v",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let marker = sv.join("premiere-synchro-faite");
    let first = !marker.is_file();
    if first {
        step("  First sync: --resync (one-time, never automatic afterwards).");
        args.push("--resync".into());
    }
    let out = Command::new("rclone")
        .args(&args)
        .output()
        .await
        .context("rclone not found while Drive sync is configured.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
        let code = out.status.code().unwrap_or(-1);
        if first {
            bail!("initial Drive sync failed (exit code {code}): nothing deleted.\n{}", tail.join("\n"));
        }
        bail!(
            "Drive sync ({direction}) failed (exit code {code}). Do not re-run with --resync without reading the error: overwritten or deleted files are backed up in {}.\n{}",
            sv.display(),
            tail.join("\n")
        );
    }
    if first {
        fs::create_dir_all(&sv)?;
        fs::write(&marker, "")?;
    }
    step(&format!("  Drive sync ({direction}) done."));
    Ok(())
}

pub async fn start_sandbox(folder_override: Option<&str>) -> Result<String> {
    let res = start_inner(folder_override).await;
    if let Err(e) = &res {
        step(&format!("Startup failed: {e:#}. Click Stop to clean up."));
    }
    res
}

async fn start_inner(folder_override: Option<&str>) -> Result<String> {
    let base_cfg = load_sandbox_config()?;
    if read_box_state().is_some() && port_listening(base_cfg.port) {
        bail!("the sandbox appears to be already running (run stop first).");
    }
    let configured_dir = base_cfg.work_dir.clone();
    let effective_work_dir = if let Some(dir) = folder_override.filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(expand_env_vars(dir));
        if !p.is_dir() {
            bail!("Folder not found: {}", p.display());
        }
        let raw = fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned();
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
    } else {
        base_cfg.work_dir.clone()
    };
    let (mut cfg, applied_overrides) =
        load_sandbox_config_for_project(Some(Path::new(&effective_work_dir)))?;
    cfg.work_dir = effective_work_dir;
    if !applied_overrides.is_empty() {
        step(&format!(
            "  Applied per-project sandbox overrides: {}",
            applied_overrides.join(", ")
        ));
    }
    // Drive sync only applies to the configured working folder (mirror deletes files).
    let synchro = same_dir(&cfg.work_dir, &configured_dir);

    step("== 1/5 Sync from Drive");
    if synchro {
        sync_drive(&cfg, "pull").await?;
    } else {
        step(&format!(
            "  Selected folder ({}): skipping Drive sync (reserved for configured working folder).",
            cfg.work_dir
        ));
    }
    step("== 1b Project tools (rokit.toml, pwsh) for /outils/bin");
    // Failure is reported without blocking startup: the box works, only those tools will be missing.
    match prepare_project_tools(Path::new(&cfg.work_dir), Path::new(&cfg.outils)).await {
        Ok(lines) => lines.iter().for_each(|l| step(&format!("  {l}"))),
        Err(e) => step(&format!("  Project tools not prepared: {e:#}")),
    }
    let requested_engine = cfg.normalized_engine();
    let effective_engine = if requested_engine == "auto" {
        let env = detect_environment().await;
        let picked = pick_auto_engine(&env);
        step(&format!("  Auto-detected sandbox engine: {picked}"));
        picked
    } else {
        requested_engine
    };
    if effective_engine == "none" {
        bail!("Direct mode (no sandbox) is active, or no container/bubblewrap engine was detected on this machine. Launch your project in Direct mode (no Docker required), or choose/install an engine in Settings or the Setup Guide.");
    }

    let mut container_cli_bin = String::new();
    match effective_engine {
        "bwrap" => {
            step("== 2/5 Native Linux bubblewrap");
            ensure_linux_bwrap_ready().await?;
            step("== 3/5 Workspace & tools check");
            fs::create_dir_all(&cfg.work_dir)?;
            fs::create_dir_all(Path::new(&cfg.outils).join("bin"))?;
            step(&format!(
                "  Native Linux bubblewrap mode (no Docker, network={}).",
                cfg.effective_wsl_net()
            ));
            step("== 4/5 Isolation proof (bubblewrap)");
            test_linux_bwrap_isolation(&cfg).await?;
        }
        "wsl-bwrap" => {
            step(&format!("== 2/5 WSL2 + bubblewrap ({})", cfg.wsl_distro));
            ensure_wsl_ready(&cfg).await?;
            step("== 3/5 Workspace & tools check");
            fs::create_dir_all(&cfg.work_dir)?;
            fs::create_dir_all(Path::new(&cfg.outils).join("bin"))?;
            step(&format!(
                "  Lightweight WSL2+bwrap mode (no Docker Desktop, network={}).",
                cfg.effective_wsl_net()
            ));
            step("== 4/5 Isolation proof (bubblewrap)");
            test_wsl_isolation(&cfg).await?;
        }
        container_eng => {
            container_cli_bin = resolve_container_cli(container_eng, &cfg.custom_cli)?;
            step(&format!("== 2/5 Container engine ({container_eng})"));
            ensure_container_engine(container_eng, &container_cli_bin).await?;
            step("== 3/5 Sandbox and network guard");
            start_containers(&cfg, container_eng, &container_cli_bin).await?;
            step("== 4/5 Isolation proof");
            test_isolation(&cfg, &container_cli_bin).await?;
        }
    }

    let easy_cfg = crate::config::effective_config_for_project(Path::new(&cfg.work_dir));
    let tunnel_mode = easy_cfg
        .get("tunnel")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "funnel" | "cloudflare" | "none"))
        .unwrap_or_else(|| "funnel".to_string());
    step(&format!("== 5/5 rebound-mcp + tunnel ({tunnel_mode})"));

    let tmp = std::env::temp_dir();
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(&exe);
    let mut serve_args = vec![
        "serve".to_string(),
        cfg.work_dir.clone(),
        "--port".to_string(),
        cfg.port.to_string(),
        "--enable-shell".to_string(),
        "--no-open".to_string(),
    ];
    match tunnel_mode.as_str() {
        "none" => serve_args.push("--no-tunnel".to_string()),
        "cloudflare" => serve_args.push("--cloudflare".to_string()),
        _ => serve_args.push("--funnel".to_string()),
    }
    cmd.args(&serve_args)
        .stdin(Stdio::null())
        .stdout(fs::File::create(tmp.join("easy-mcp-bac.log"))?)
        .stderr(fs::File::create(tmp.join("easy-mcp-bac.err"))?);
    match effective_engine {
        "bwrap" => {
            cmd.env("EASY_MCP_SANDBOX_ENGINE", "bwrap")
                .env("EASY_MCP_SANDBOX_WSL_NET", cfg.effective_wsl_net())
                .env("EASY_MCP_SANDBOX_TOOLS_DIR", &cfg.outils);
        }
        "wsl-bwrap" => {
            cmd.env("EASY_MCP_SANDBOX_ENGINE", "wsl-bwrap")
                .env("EASY_MCP_SANDBOX", &cfg.wsl_distro)
                .env("EASY_MCP_SANDBOX_WSL_NET", cfg.effective_wsl_net())
                .env("EASY_MCP_SANDBOX_TOOLS_DIR", &cfg.outils);
        }
        container_eng => {
            cmd.env("EASY_MCP_SANDBOX_ENGINE", container_eng)
                .env("EASY_MCP_SANDBOX", &cfg.work_container)
                .env("EASY_MCP_CONTAINER_CLI", &container_cli_bin);
        }
    }
    if cfg.allow_local_network {
        cmd.env("EASY_MCP_ALLOW_PRIVATE_NET", "1");
    }
    if cfg.worktree_per_session {
        cmd.env("EASY_MCP_WORKTREE_ISOLATION", "1");
    }
    let child = cmd.spawn()?;

    let pid = child.id().unwrap_or(0);
    let state_json = json!({
        "easyMcpPid": pid,
        "allumeLe": Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        "dossier": cfg.work_dir,
        "synchro": synchro,
        "moteur": effective_engine,
        "binaireConteneur": container_cli_bin,
        "wslDistro": if effective_engine == "wsl-bwrap" { cfg.wsl_distro.clone() } else { String::new() },
    });
    write_atomic(
        &sandbox_state_file(),
        serde_json::to_string_pretty(&state_json)?.as_bytes(),
        false,
    )?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if port_listening(cfg.port) {
            if tunnel_mode == "none" {
                let tok = load_or_create_token(None, false);
                let link = format!("http://127.0.0.1:{}/mcp/{tok}", cfg.port);
                copy_to_clipboard(&link);
                step("Sandbox running (local only). MCP link copied to clipboard.");
                return Ok(link);
            }
            if tunnel_mode == "cloudflare" {
                if let Ok(raw) = fs::read_to_string(crate::config::admin_file(cfg.port)) {
                    if let Ok(rec) = serde_json::from_str::<crate::config::AdminRecord>(&raw) {
                        let url = format!("http://127.0.0.1:{}/api/dashboard", cfg.port);
                        if let Ok(resp) = client
                            .get(&url)
                            .header("X-Easy-Mcp-Admin", &rec.admin)
                            .send()
                            .await
                        {
                            if let Ok(v) = resp.json::<Value>().await {
                                if let Some(link) = v["mcpUrl"].as_str().filter(|s| !s.is_empty()) {
                                    copy_to_clipboard(link);
                                    step("Sandbox running (Cloudflare). MCP link copied to clipboard.");
                                    return Ok(link.to_string());
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(link) = get_funnel_mcp_link_for_port(Some(cfg.port)) {
                copy_to_clipboard(&link);
                step("Sandbox running. MCP link copied to clipboard.");
                return Ok(link);
            }
        }
    }
    bail!(
        "Tunnel ({tunnel_mode}) or rebound-mcp did not start (server log: {}).",
        tmp.join("easy-mcp-bac.err").display()
    )
}

pub async fn stop_sandbox(keep_docker: bool) -> Result<()> {
    let cfg = load_sandbox_config()?;
    step("== 1/5 Funnel");
    crate::tunnel::stop_funnel_for_local_port(cfg.port).await;

    step("== 2/5 rebound-mcp");
    let state = read_box_state();
    let mut pids: Vec<u32> = state.as_ref().and_then(|s| s.easy_mcp_pid).into_iter().collect();
    pids.extend(listening_pid(cfg.port));
    pids.dedup();
    for pid in pids {
        kill_process_tree(pid);
    }

    let running_engine = state
        .as_ref()
        .map(|s| s.moteur.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(normalize_sandbox_engine)
        .unwrap_or_else(|| cfg.normalized_engine());
    let running_linux_bwrap = running_engine == "bwrap";
    let running_wsl = running_engine == "wsl-bwrap";
    let running_docker = running_engine == "docker";
    let target_wsl_distro = state
        .as_ref()
        .map(|s| s.wsl_distro.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&cfg.wsl_distro);
    let container_cli_bin = state
        .as_ref()
        .map(|s| s.custom_cli.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| resolve_container_cli(running_engine, &cfg.custom_cli).ok())
        .unwrap_or_else(docker_bin);

    let mut engine_up = false;
    if running_linux_bwrap {
        step("== 3/5 Native Linux bubblewrap (ephemeral per-command namespaces already exited)");
    } else if running_wsl {
        step(&format!("== 3/5 Terminate WSL2 sandbox distro ({target_wsl_distro})"));
        let _ = run_wsl(&["--terminate", target_wsl_distro]).await;
    } else if running_engine == "none" {
        step("== 3/5 Direct mode (no container to remove)");
    } else {
        step(&format!("== 3/5 Sandbox and guard ({running_engine})"));
        engine_up = container_cli_ok(&container_cli_bin).await;
        if engine_up {
            remove_containers(&cfg, &container_cli_bin).await;
        }
    }

    step("== 4/5 Sync to Drive");
    match &state {
        Some(s) if !s.synchro => step(&format!(
            "  Skipping sync: shared folder ({}) is not the configured working folder.",
            s.dossier
        )),
        _ => {
            if let Err(e) = sync_drive(&cfg, "push").await {
                step(&format!("  Sync skipped: {e:#} (your files remain in the working folder)"));
            }
        }
    }

    let mut keep = keep_docker || !running_docker;
    if running_linux_bwrap {
        step("== 5/5 Native bubblewrap cleanup (Docker untouched)");
    } else if running_wsl {
        step("== 5/5 WSL2 cleanup (Docker untouched)");
        step(&format!("  WSL2 distro '{target_wsl_distro}' terminated without touching Docker Desktop."));
    } else if !running_docker {
        step(&format!("== 5/5 {running_engine} cleanup (containers removed, host daemon untouched)"));
    } else {
        step("== 5/5 Docker cleanup");
        if !keep && engine_up {
            let names = run_container_cli(&container_cli_bin, &["ps", "--format", "{{.Names}}"]).await.unwrap_or_default();
            let others: Vec<&str> = names
                .lines()
                .map(str::trim)
                .filter(|n| !n.is_empty() && *n != cfg.work_container && *n != cfg.guard_container)
                .collect();
            if !others.is_empty() {
                keep = true;
                step(&format!("  Keeping Docker running: other containers are active ({}).", others.join(", ")));
            }
        }
        if !keep {
            #[cfg(target_os = "windows")]
            {
                let _ = Command::new("taskkill")
                    .args(["/F", "/IM", "Docker Desktop.exe", "/IM", "com.docker.backend.exe", "/IM", "com.docker.build.exe", "/IM", "docker-sandbox.exe"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                let _ = Command::new("wsl.exe").arg("--shutdown").stdout(Stdio::null()).stderr(Stdio::null()).status().await;
            }
            #[cfg(target_os = "macos")]
            {
                let _ = Command::new(&container_cli_bin).args(["desktop", "stop"]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
            }
            #[cfg(target_os = "linux")]
            {
                // On Linux, dockerd is a lightweight system daemon; leave it running.
                step("  Sandbox containers removed (system dockerd left running).");
            }
        }
    }
    let _ = fs::remove_file(sandbox_state_file());

    step("== Verification");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut problems: Vec<String> = Vec::new();
    if port_listening(cfg.port) {
        problems.push(format!("port {} still open", cfg.port));
    }
    let funnel_status = cmd_stdout(&tailscale_bin(), &["funnel", "status"]).await;
    if crate::tunnel::funnel_route_active(&funnel_status, cfg.port, None) {
        problems.push("Funnel still active".into());
    }
    #[cfg(target_os = "windows")]
    if !keep {
        let mut sys = sysinfo::System::new();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        let watched = ["docker desktop", "com.docker.backend", "docker-sandbox", "vmmem", "vmmemwsl"];
        let mut left: Vec<String> = sys
            .processes()
            .values()
            .map(|p| p.name().to_string_lossy().to_lowercase().trim_end_matches(".exe").to_string())
            .filter(|n| watched.contains(&n.as_str()))
            .collect();
        left.sort();
        left.dedup();
        if !left.is_empty() {
            problems.push(format!("still running: {}", left.join(", ")));
        }
    }
    if !problems.is_empty() {
        bail!("Something is still running: {}.", problems.join("; "));
    }
    step("Everything is stopped.");
    Ok(())
}

pub fn get_funnel_mcp_link_for_port(target_port: Option<u16>) -> Option<String> {
    let out = std::process::Command::new(tailscale_bin())
        .args(["funnel", "status"])
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let host_re = regex::Regex::new(r"https://([^/\s:]+\.ts\.net)").ok()?;
    let host = host_re.captures(&txt)?.get(1)?.as_str();
    let routes = crate::tunnel::parse_funnel_routes(&txt);
    let chosen = target_port
        .and_then(|tp| routes.iter().find(|(_, _, lp)| *lp == tp))
        .or_else(|| routes.iter().find(|(_, m, _)| m == "/"))
        .or_else(|| routes.first());
    let base = match chosen {
        Some((pub_p, mount, _)) => {
            let port_part = if *pub_p == 443 {
                String::new()
            } else {
                format!(":{pub_p}")
            };
            let mount_part = if mount.is_empty() || mount == "/" {
                String::new()
            } else {
                mount.trim_end_matches('/').to_string()
            };
            format!("https://{host}{port_part}{mount_part}")
        }
        None => format!("https://{host}"),
    };
    let token = load_or_create_token(None, false);
    Some(format!("{base}/mcp/{token}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_dir_ignores_trailing_separator_and_case() {
        let d = std::env::temp_dir();
        let s = d.to_string_lossy().into_owned();
        assert!(same_dir(&s, &format!("{s}{}", std::path::MAIN_SEPARATOR)));
        if cfg!(target_os = "windows") {
            assert!(same_dir(&s.to_uppercase(), &s));
        }
        assert!(!same_dir(&s, &d.join("easy-mcp-nope").to_string_lossy()));
    }

    #[test]
    fn wsl_conf_interop_parser_handles_sections_comments_and_case() {
        assert!(!wsl_conf_disables_interop(""));
        assert!(!wsl_conf_disables_interop("[automount]\nenabled = false\n"));
        assert!(!wsl_conf_disables_interop("[interop]\n# enabled = false\nenabled = true\n"));
        assert!(wsl_conf_disables_interop("[interop]\nenabled = false\n"));
        assert!(wsl_conf_disables_interop(
            "[boot]\nsystemd=true\n[Interop]\n  Enabled = False ; block host exe\n[automount]\nenabled=true\n"
        ));
        assert!(wsl_conf_disables_interop("[interop]\nenabled=0\n"));
        assert!(!wsl_conf_disables_interop("[interop]\nenabled=false\nenabled=true\n"));
    }

    #[test]
    fn parse_wsl_list_verbose_decodes_utf16le_and_utf8() {
        let sample = "  NAME              STATE           VERSION\r\n* docker-desktop    Stopped         2\r\n  rebound-sandbox   Running         2\r\n  LegacyDistro      Stopped         1\r\n";
        let mut utf16 = vec![0xFFu8, 0xFE];
        for cu in sample.encode_utf16() {
            utf16.extend_from_slice(&cu.to_le_bytes());
        }
        let parsed = parse_wsl_list_verbose(&utf16);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].name, "docker-desktop");
        assert!(parsed[0].is_default);
        assert_eq!(parsed[0].version, 2);
        assert_eq!(parsed[1].name, "rebound-sandbox");
        assert!(!parsed[1].is_default);
        assert_eq!(parsed[1].state, "Running");
        assert_eq!(parsed[2].name, "LegacyDistro");
        assert_eq!(parsed[2].version, 1);

        let parsed_utf8 = parse_wsl_list_verbose(sample.as_bytes());
        assert_eq!(parsed_utf8, parsed);
    }

    #[test]
    fn sandbox_config_defaults_and_wsl_engine_modes() {
        let def: SandboxConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(def.moteur, "docker");
        assert!(!def.is_wsl_bwrap());
        assert_eq!(def.wsl_distro, "rebound-sandbox");
        assert_eq!(def.effective_wsl_net(), "none");

        let wsl_cfg: SandboxConfig = serde_json::from_str(
            r#"{"moteur":"wsl-bwrap","wslDistro":"Debian","wslReseau":"none"}"#,
        )
        .unwrap();
        assert!(wsl_cfg.is_wsl_bwrap());
        assert_eq!(wsl_cfg.wsl_distro, "Debian");
        assert_eq!(wsl_cfg.effective_wsl_net(), "none");

        let wsl_shared: SandboxConfig = serde_json::from_str(
            r#"{"moteur":"wsl-bwrap","wslReseau":"shared"}"#,
        )
        .unwrap();
        assert_eq!(wsl_shared.effective_wsl_net(), "shared");

        let bwrap_cfg: SandboxConfig = serde_json::from_str(
            r#"{"moteur":"bwrap","wslReseau":"none"}"#,
        )
        .unwrap();
        assert!(bwrap_cfg.is_linux_bwrap());
        assert!(!bwrap_cfg.is_wsl_bwrap());
        assert_eq!(bwrap_cfg.effective_wsl_net(), "none");
    }

    #[test]
    fn apply_sandbox_overrides_merges_allowed_keys_only() {
        let mut base: serde_json::Map<String, Value> = serde_json::from_value(json!({
            "moteur": "docker",
            "image": "node:22-bookworm",
            "cpus": 4,
            "memoire": "6g",
            "port": 9494,
            "worktreeParSeance": false
        }))
        .unwrap();
        let ov: serde_json::Map<String, Value> = serde_json::from_value(json!({
            "moteur": "wsl-bwrap",
            "wslDistro": "Debian",
            "cpus": 2,
            "worktreeParSeance": true,
            "port": 1234,
            "dossierTravail": "C:/evil"
        }))
        .unwrap();
        let applied = apply_sandbox_overrides(&mut base, &ov);
        assert_eq!(applied, vec!["cpus", "moteur", "worktreeParSeance", "wslDistro"]);
        let cfg: SandboxConfig = serde_json::from_value(Value::Object(base)).unwrap();
        assert!(cfg.is_wsl_bwrap());
        assert_eq!(cfg.wsl_distro, "Debian");
        assert_eq!(cfg.cpus, 2);
        assert!(cfg.worktree_per_session);
        assert_eq!(cfg.port, 9494);
    }

    #[test]
    fn qualify_image_and_engine_normalization_work_for_alternatives() {
        assert_eq!(normalize_sandbox_engine("PODMAN"), "podman");
        assert_eq!(normalize_sandbox_engine("nerdctl"), "nerdctl");
        assert_eq!(normalize_sandbox_engine("custom"), "custom");
        assert_eq!(normalize_sandbox_engine("none"), "none");
        assert_eq!(normalize_sandbox_engine("auto"), "auto");
        assert_eq!(normalize_sandbox_engine("unknown"), "docker");

        assert_eq!(qualify_image_for_engine("docker", "node:22-bookworm"), "node:22-bookworm");
        assert_eq!(
            qualify_image_for_engine("podman", "node:22-bookworm"),
            "docker.io/library/node:22-bookworm"
        );
        assert_eq!(
            qualify_image_for_engine("podman", "myorg/myimg:1"),
            "docker.io/myorg/myimg:1"
        );
        assert_eq!(
            qualify_image_for_engine("podman", "ghcr.io/org/img:latest"),
            "ghcr.io/org/img:latest"
        );
        assert_eq!(
            qualify_image_for_engine("nerdctl", "alpine:3.20"),
            "docker.io/library/alpine:3.20"
        );
    }

    #[test]
    fn pick_auto_engine_prefers_running_alternatives_and_falls_back_to_none() {
        let base = EnvDetection {
            os: "windows".into(),
            docker_installed: false,
            docker_running: false,
            docker_variant: String::new(),
            podman_installed: false,
            podman_running: false,
            nerdctl_installed: false,
            nerdctl_running: false,
            wsl_available: true,
            wsl_distro_ready: false,
            wsl_distro_name: "rebound-sandbox".into(),
            wsl_distros: vec![],
            bwrap_installed: false,
            bwrap_ready: false,
            tailscale_installed: false,
            tailscale_signed_in: false,
            tailscale_funnel_enabled: false,
            tailscale_host: String::new(),
            cloudflared_installed: false,
            has_ffmpeg: false,
            ocr_engine: String::new(),
            interactive_desktop: true,
            shortcut_exists: false,
            recommended_engine: String::new(),
            recommended_tunnel: "cloudflare".into(),
            any_sandbox_ready: false,
        };
        assert_eq!(pick_auto_engine(&base), "none");

        let mut with_wsl = base.clone();
        with_wsl.wsl_distro_ready = true;
        assert_eq!(pick_auto_engine(&with_wsl), "wsl-bwrap");

        let mut with_podman = with_wsl.clone();
        with_podman.podman_installed = true;
        with_podman.podman_running = true;
        assert_eq!(pick_auto_engine(&with_podman), "podman");

        let mut linux_bwrap = base.clone();
        linux_bwrap.os = "linux".into();
        linux_bwrap.bwrap_installed = true;
        linux_bwrap.bwrap_ready = true;
        linux_bwrap.docker_running = true;
        assert_eq!(pick_auto_engine(&linux_bwrap), "bwrap");
    }
}
