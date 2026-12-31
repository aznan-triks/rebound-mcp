use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Result};
use chrono::Utc;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::platform::kill_process_tree;

const MAX_LOG_CHARS: usize = 64 * 1024;
const MAX_JOBS_HISTORY: usize = 200;

/// Active sandbox execution backend for shell commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxSpec {
    /// OCI container CLI backend (`docker`, `podman`, `nerdctl`, or custom Docker-compatible CLI).
    Container {
        engine: String,
        container: String,
        cli_bin: String,
    },
    /// Native Linux bubblewrap backend without Docker or WSL (Linux only, lightweight namespaces).
    LinuxBwrap {
        bwrap_bin: String,
        unshare_net: bool,
        tools_dir: Option<PathBuf>,
    },
    /// Lightweight WSL2 + bubblewrap backend without Docker Desktop (D-0002 = A, Windows).
    WslBwrap {
        distro: String,
        wsl_bin: String,
        unshare_net: bool,
        tools_dir: Option<PathBuf>,
    },
}

impl SandboxSpec {
    pub fn engine_name(&self) -> &str {
        match self {
            SandboxSpec::Container { engine, .. } => engine.as_str(),
            SandboxSpec::LinuxBwrap { .. } => "bwrap",
            SandboxSpec::WslBwrap { .. } => "wsl-bwrap",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            SandboxSpec::Container {
                engine, container, ..
            } => format!("{engine}:{container}"),
            SandboxSpec::LinuxBwrap { unshare_net, .. } => format!(
                "bwrap:linux (net={})",
                if *unshare_net { "none" } else { "shared" }
            ),
            SandboxSpec::WslBwrap {
                distro,
                unshare_net,
                ..
            } => format!(
                "wsl-bwrap:{distro} (net={})",
                if *unshare_net { "none" } else { "shared" }
            ),
        }
    }
}

pub fn bwrap_bin() -> String {
    if let Ok(env_b) = std::env::var("EASY_MCP_BWRAP") {
        if !env_b.trim().is_empty() {
            return env_b;
        }
    }
    crate::platform::resolve_command("bwrap", &["/usr/bin/bwrap", "/usr/local/bin/bwrap"])
        .unwrap_or_else(|| "bwrap".to_string())
}

pub fn wsl_bin() -> String {
    if let Ok(env_w) = std::env::var("EASY_MCP_WSL") {
        if !env_w.trim().is_empty() {
            return env_w;
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(sr) = std::env::var("SystemRoot") {
            let p = Path::new(&sr).join("System32").join("wsl.exe");
            if p.is_file() {
                return p.to_string_lossy().into_owned();
            }
        }
    }
    "wsl.exe".to_string()
}

/// Converts a Windows path (e.g. `\\?\X:\work\proj` or `C:\work`) into a WSL `/mnt/<drive>/...` path.
/// Already-POSIX paths (`/work/...`) are returned unchanged.
pub fn windows_to_wsl_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = stripped[2..].replace('\\', "/");
        let clean = rest.trim_start_matches('/');
        if clean.is_empty() {
            return format!("/mnt/{drive}");
        }
        return format!("/mnt/{drive}/{clean}");
    }
    stripped.replace('\\', "/")
}

/// POSIX sh launcher executed inside WSL2 that builds the bubblewrap sandbox dynamically
/// (only binds `/lib64` or `/outils` when present, strips host env, hides `/mnt/*`, and
/// passes the user command via positional `$5` to avoid quoting/injection issues).
pub const BWRAP_LAUNCHER_SCRIPT: &str = concat!(
    "set -eu; ",
    "WORKDIR=\"$1\"; CWD=\"$2\"; TOOLS=\"$3\"; UNSHARE_NET=\"$4\"; CMD=\"$5\"; ",
    "set -- --die-with-parent --new-session --unshare-pid --unshare-ipc --unshare-uts --unshare-cgroup-try; ",
    "if [ \"$UNSHARE_NET\" = \"1\" ]; then set -- \"$@\" --unshare-net; fi; ",
    "for d in /usr /bin /sbin /lib /lib64 /etc; do ",
    "  if [ -L \"$d\" ]; then set -- \"$@\" --symlink \"$(readlink \"$d\")\" \"$d\"; ",
    "  elif [ -d \"$d\" ]; then set -- \"$@\" --ro-bind \"$d\" \"$d\"; fi; ",
    "done; ",
    "set -- \"$@\" --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /home/sandbox ",
    "--dir /travail --bind \"$WORKDIR\" /travail; ",
    "if [ -n \"$TOOLS\" ] && [ -d \"$TOOLS\" ]; then set -- \"$@\" --dir /outils --ro-bind \"$TOOLS\" /outils; fi; ",
    "exec bwrap \"$@\" --clearenv ",
    "--setenv PATH /outils/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin ",
    "--setenv HOME /home/sandbox --setenv TMPDIR /tmp --setenv TERM xterm-256color ",
    "--setenv DEBIAN_FRONTEND noninteractive ",
    "--chdir \"$CWD\" -- sh -c \"$CMD\""
);

fn strip_easy_mcp_env(cmd: &mut Command) {
    for (k, _) in std::env::vars() {
        let up = k.to_ascii_uppercase();
        if up.starts_with("EASY_MCP_") || up.starts_with("REBOUND_MCP_") {
            cmd.env_remove(&k);
        }
    }
}

#[derive(Debug)]
enum StdinMsg {
    Data(Vec<u8>),
    Close,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobSnapshot {
    pub id: String,
    pub command: String,
    pub status: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "exitCode")]
    pub exit_code: Option<i32>,
    pub log: String,
    #[serde(rename = "sessionId", skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

#[derive(Debug)]
pub struct JobEntry {
    pub id: String,
    pub command: String,
    pub pid: Option<u32>,
    pub started_at: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub log: String,
    pub total_log_bytes: usize,
    pub session_id: String,
    stdin_tx: Option<mpsc::UnboundedSender<StdinMsg>>,
}

#[derive(Debug, Default)]
pub struct JobManager {
    pub seq: u64,
    pub jobs: HashMap<String, Arc<Mutex<JobEntry>>>,
}

impl JobManager {
    pub fn running_count(&self) -> usize {
        self.jobs
            .values()
            .filter(|j| j.lock().unwrap().status == "running")
            .count()
    }

    pub fn list_snapshots(&self) -> Vec<JobSnapshot> {
        let mut out: Vec<JobSnapshot> = self
            .jobs
            .values()
            .map(|j| {
                let g = j.lock().unwrap();
                JobSnapshot {
                    id: g.id.clone(),
                    command: g.command.clone(),
                    status: g.status.clone(),
                    started_at: g.started_at.clone(),
                    exit_code: g.exit_code,
                    log: g.log.clone(),
                    session_id: g.session_id.clone(),
                }
            })
            .collect();
        out.sort_by_key(|j| {
            let num = j
                .id
                .strip_prefix("job-")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(u64::MAX);
            (num, j.id.clone())
        });
        out
    }

    fn prune_finished(&mut self) {
        if self.jobs.len() <= MAX_JOBS_HISTORY {
            return;
        }
        let mut finished: Vec<(u64, String)> = self
            .jobs
            .iter()
            .filter(|(_, j)| j.lock().unwrap().status != "running")
            .map(|(id, _)| {
                let num = id
                    .strip_prefix("job-")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                (num, id.clone())
            })
            .collect();
        finished.sort_by_key(|(n, _)| *n);
        let to_drop = self.jobs.len().saturating_sub(MAX_JOBS_HISTORY);
        for (_, id) in finished.into_iter().take(to_drop) {
            self.jobs.remove(&id);
        }
    }

    pub fn stop_job(&self, id: &str) -> bool {
        let Some(entry) = self.jobs.get(id) else {
            return false;
        };
        let mut g = entry.lock().unwrap();
        // A finished job keeps its result, and its process number may belong to another program by now.
        if g.status != "running" {
            return true;
        }
        g.stdin_tx = None;
        if let Some(pid) = g.pid {
            kill_process_tree(pid);
        }
        g.status = "stopped".to_string();
        true
    }

    pub fn kill_all(&self) {
        for id in self.jobs.keys() {
            self.stop_job(id);
        }
    }
}

pub fn build_wsl_bwrap_args(
    distro: &str,
    base_root: &Path,
    sandbox_dir: &str,
    tools_dir: Option<&Path>,
    unshare_net: bool,
    command: &str,
) -> Vec<String> {
    let wsl_work = windows_to_wsl_path(base_root);
    let wsl_tools = tools_dir.map(windows_to_wsl_path).unwrap_or_default();
    let net_flag = if unshare_net { "1" } else { "0" };
    vec![
        "-d".to_string(),
        distro.to_string(),
        "--".to_string(),
        "sh".to_string(),
        "-c".to_string(),
        BWRAP_LAUNCHER_SCRIPT.to_string(),
        "sh".to_string(),
        wsl_work,
        sandbox_dir.to_string(),
        wsl_tools,
        net_flag.to_string(),
        command.to_string(),
    ]
}

/// Builds `sh` arguments for executing `command` inside a native Linux bubblewrap sandbox.
pub fn build_linux_bwrap_args(
    base_root: &Path,
    sandbox_dir: &str,
    tools_dir: Option<&Path>,
    unshare_net: bool,
    bwrap_bin: &str,
    command: &str,
) -> Vec<String> {
    let work = crate::config::display_path(base_root);
    let tools = tools_dir
        .map(crate::config::display_path)
        .unwrap_or_default();
    let net_flag = if unshare_net { "1" } else { "0" };
    let script = BWRAP_LAUNCHER_SCRIPT.replace("exec bwrap ", "exec \"${6:-bwrap}\" ");
    vec![
        "-c".to_string(),
        script,
        "sh".to_string(),
        work,
        sandbox_dir.to_string(),
        tools,
        net_flag.to_string(),
        command.to_string(),
        bwrap_bin.to_string(),
    ]
}

pub fn build_shell_command(
    command: &str,
    cwd: &Path,
    base_root: &Path,
    sandbox: Option<&SandboxSpec>,
    sandbox_dir: &str,
) -> Command {
    if let Some(spec) = sandbox {
        match spec {
            SandboxSpec::Container {
                container, cli_bin, ..
            } => {
                let mut cmd = Command::new(cli_bin);
                cmd.args(["exec", "-i", "-w", sandbox_dir, container, "sh", "-c", command]);
                #[cfg(target_os = "windows")]
                {
                    cmd.creation_flags(0x0800_0000);
                }
                strip_easy_mcp_env(&mut cmd);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                return cmd;
            }
            SandboxSpec::LinuxBwrap {
                bwrap_bin,
                unshare_net,
                tools_dir,
            } => {
                let args = build_linux_bwrap_args(
                    base_root,
                    sandbox_dir,
                    tools_dir.as_deref(),
                    *unshare_net,
                    bwrap_bin,
                    command,
                );
                let mut cmd = Command::new("sh");
                cmd.args(&args);
                strip_easy_mcp_env(&mut cmd);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                return cmd;
            }
            SandboxSpec::WslBwrap {
                distro,
                wsl_bin,
                unshare_net,
                tools_dir,
            } => {
                let args = build_wsl_bwrap_args(
                    distro,
                    base_root,
                    sandbox_dir,
                    tools_dir.as_deref(),
                    *unshare_net,
                    command,
                );
                let mut cmd = Command::new(wsl_bin);
                cmd.args(&args);
                #[cfg(target_os = "windows")]
                {
                    cmd.creation_flags(0x0800_0000);
                }
                strip_easy_mcp_env(&mut cmd);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                return cmd;
            }
        }
    }

    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut sc = std::process::Command::new("cmd");
        sc.creation_flags(0x08000000);
        sc.raw_arg(format!("/d /s /c \"{command}\""));
        Command::from(sc)
    };

    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };

    strip_easy_mcp_env(&mut cmd);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Decodes shell stdout/stderr bytes. Valid UTF-8 passes through unchanged; on Windows,
/// invalid UTF-8 (typically CP850 OEM output from cmd.exe) is mapped cleanly to Unicode.
pub fn decode_shell_bytes(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    #[cfg(target_os = "windows")]
    {
        // Standard IBM CP850 high-byte table (0x80..=0xFF) encoded with pure ASCII escapes.
        const CP850: [char; 128] = [
            '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}', '\u{00E4}', '\u{00E0}', '\u{00E5}', '\u{00E7}',
            '\u{00EA}', '\u{00EB}', '\u{00E8}', '\u{00EF}', '\u{00EE}', '\u{00EC}', '\u{00C4}', '\u{00C5}',
            '\u{00C9}', '\u{00E6}', '\u{00C6}', '\u{00F4}', '\u{00F6}', '\u{00F2}', '\u{00FB}', '\u{00F9}',
            '\u{00FF}', '\u{00D6}', '\u{00DC}', '\u{00F8}', '\u{00A3}', '\u{00D8}', '\u{00D7}', '\u{0192}',
            '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}', '\u{00F1}', '\u{00D1}', '\u{00AA}', '\u{00BA}',
            '\u{00BF}', '\u{00AE}', '\u{00AC}', '\u{00BD}', '\u{00BC}', '\u{00A1}', '\u{00AB}', '\u{00BB}',
            '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{00C1}', '\u{00C2}', '\u{00C0}',
            '\u{00A9}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255D}', '\u{00A2}', '\u{00A5}', '\u{2510}',
            '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}', '\u{2500}', '\u{253C}', '\u{00E3}', '\u{00C3}',
            '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256C}', '\u{00A4}',
            '\u{00F0}', '\u{00D0}', '\u{00CA}', '\u{00CB}', '\u{00C8}', '\u{0131}', '\u{00CD}', '\u{00CE}',
            '\u{00CF}', '\u{2518}', '\u{250C}', '\u{2588}', '\u{2584}', '\u{00A6}', '\u{00CC}', '\u{2580}',
            '\u{00D3}', '\u{00DF}', '\u{00D4}', '\u{00D2}', '\u{00F5}', '\u{00D5}', '\u{00B5}', '\u{00FE}',
            '\u{00DE}', '\u{00DA}', '\u{00DB}', '\u{00D9}', '\u{00FD}', '\u{00DD}', '\u{00AF}', '\u{00B4}',
            '\u{00AD}', '\u{00B1}', '\u{2017}', '\u{00BE}', '\u{00B6}', '\u{00A7}', '\u{00F7}', '\u{00B8}',
            '\u{00B0}', '\u{00A8}', '\u{00B7}', '\u{00B9}', '\u{00B3}', '\u{00B2}', '\u{25A0}', '\u{00A0}',
        ];
        let mut out = String::with_capacity(bytes.len() + 16);
        for &b in bytes {
            if b < 0x80 {
                out.push(b as char);
            } else {
                out.push(CP850[(b - 0x80) as usize]);
            }
        }
        return out;
    }
    #[cfg(not(target_os = "windows"))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn append_log(entry: &Arc<Mutex<JobEntry>>, chunk: &str) {
    let mut g = entry.lock().unwrap();
    g.log.push_str(chunk);
    g.total_log_bytes = g.total_log_bytes.saturating_add(chunk.len());
    if g.log.len() > MAX_LOG_CHARS {
        let drain_to = g.log.len() - MAX_LOG_CHARS;
        let boundary = g.log.ceil_char_boundary(drain_to);
        g.log.drain(0..boundary);
    }
}

fn attach_child_to_manager(
    manager: &Arc<Mutex<JobManager>>,
    label: &str,
    mut child: tokio::process::Child,
    session_id: &str,
) -> Arc<Mutex<JobEntry>> {
    let pid = child.id();

    let id = {
        let mut m = manager.lock().unwrap();
        m.seq += 1;
        format!("job-{}", m.seq)
    };

    let stdin_tx = child.stdin.take().map(|mut stdin| {
        let (tx, mut rx) = mpsc::unbounded_channel::<StdinMsg>();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    StdinMsg::Data(bytes) => {
                        if stdin.write_all(&bytes).await.is_err() {
                            break;
                        }
                        let _ = stdin.flush().await;
                    }
                    StdinMsg::Close => {
                        let _ = stdin.shutdown().await;
                        break;
                    }
                }
            }
        });
        tx
    });

    let entry = Arc::new(Mutex::new(JobEntry {
        id: id.clone(),
        command: label.to_string(),
        pid,
        started_at: Utc::now().to_rfc3339(),
        status: "running".to_string(),
        exit_code: None,
        log: String::new(),
        total_log_bytes: 0,
        session_id: session_id.trim().to_string(),
        stdin_tx,
    }));

    {
        let mut m = manager.lock().unwrap();
        m.jobs.insert(id, entry.clone());
        m.prune_finished();
    }

    let stdout_task = child.stdout.take().map(|out| {
        let e = entry.clone();
        tokio::spawn(async move {
            pump_output(out, &e).await
        })
    });
    let stderr_task = child.stderr.take().map(|err| {
        let e = entry.clone();
        tokio::spawn(async move {
            pump_output(err, &e).await
        })
    });

    let e_wait = entry.clone();
    tokio::spawn(async move {
        let wait_res = child.wait().await;
        // Bound pipe drain after child exit so a Windows grandchild inheriting stdout/stderr
        // handles cannot keep the job stuck in "running" forever.
        if let Some(t) = stdout_task {
            let _ = tokio::time::timeout(Duration::from_secs(2), t).await;
        }
        if let Some(t) = stderr_task {
            let _ = tokio::time::timeout(Duration::from_secs(2), t).await;
        }
        match wait_res {
            Ok(status) => {
                let mut g = e_wait.lock().unwrap();
                if g.status == "running" {
                    g.status = "exited".to_string();
                }
                g.exit_code = status.code();
                g.stdin_tx = None;
            }
            Err(err) => {
                let mut g = e_wait.lock().unwrap();
                g.status = "error".to_string();
                g.log.push_str(&format!("\n[process error: {err}]\n"));
                g.stdin_tx = None;
            }
        }
    });

    entry
}

/// Logs a program's output to its end. A character cut between two reads waits for its other half.
async fn pump_output(mut from: impl tokio::io::AsyncRead + Unpin, entry: &Arc<Mutex<JobEntry>>) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        let whole = match std::str::from_utf8(&pending) {
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => pending.len(),
        };
        if whole > 0 {
            append_log(entry, &decode_shell_bytes(&pending[..whole]));
            pending.drain(..whole);
        }
    }
    if !pending.is_empty() {
        append_log(entry, &decode_shell_bytes(&pending));
    }
}

/// Builds a shell-free program Command, transparently routing Windows `.cmd`/`.bat` shims
/// (such as `npm`, `npx`, `pnpm`) through `cmd.exe /D /C` with `CREATE_NO_WINDOW`.
pub fn build_program_command(program: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    let cmd = {
        let lower = program.to_ascii_lowercase();
        let is_script = lower.ends_with(".cmd") || lower.ends_with(".bat");
        let mut use_cmd_shim = is_script;
        let mut installed = false;
        if !program.contains(['\\', '/']) && !lower.ends_with(".exe") {
            if let Some(path_os) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&path_os) {
                    if is_script {
                        installed |= dir.join(program).is_file();
                        continue;
                    }
                    if dir.join(format!("{program}.exe")).is_file() {
                        break;
                    }
                    if dir.join(format!("{program}.cmd")).is_file()
                        || dir.join(format!("{program}.bat")).is_file()
                    {
                        use_cmd_shim = true;
                        installed = true;
                        break;
                    }
                }
            }
        }
        let mut c = if use_cmd_shim {
            let mut sh = Command::new("cmd.exe");
            sh.arg("/D").arg("/C").arg(program).args(args);
            if installed {
                // cmd.exe looks in the project folder first: an `npm.cmd` planted there would run instead.
                sh.env("NoDefaultCurrentDirectoryInExePath", "1");
            } else {
                // A script of the project itself, named without a path: it must be found there.
                sh.env_remove("NoDefaultCurrentDirectoryInExePath");
            }
            sh
        } else {
            let mut direct = Command::new(program);
            direct.args(args);
            direct
        };
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let cmd = {
        let mut c = Command::new(program);
        c.args(args);
        c
    };
    cmd
}

fn format_sandbox_spawn_error(sandbox: Option<&SandboxSpec>, err: std::io::Error) -> anyhow::Error {
    let Some(spec) = sandbox else {
        return err.into();
    };
    let not_found = err.kind() == std::io::ErrorKind::NotFound;
    match spec {
        SandboxSpec::Container {
            engine,
            container,
            cli_bin,
        } => {
            if not_found {
                anyhow::anyhow!(
                    "Sandbox unavailable: {engine} container CLI '{cli_bin}' not found (target container '{container}'). Install {engine} or start the sandbox before running commands ({err})"
                )
            } else {
                anyhow::anyhow!(
                    "Sandbox {engine} container CLI '{cli_bin}' failed to start for container '{container}': {err}"
                )
            }
        }
        SandboxSpec::WslBwrap {
            distro, wsl_bin, ..
        } => {
            if not_found {
                anyhow::anyhow!(
                    "Sandbox unavailable: WSL binary '{wsl_bin}' not found (target distro '{distro}'): {err}"
                )
            } else {
                anyhow::anyhow!(
                    "Sandbox WSL binary '{wsl_bin}' failed to start for distro '{distro}': {err}"
                )
            }
        }
        SandboxSpec::LinuxBwrap { bwrap_bin, .. } => {
            if not_found {
                anyhow::anyhow!(
                    "Sandbox unavailable: bubblewrap launcher failed (bwrap '{bwrap_bin}'): {err}"
                )
            } else {
                anyhow::anyhow!(
                    "Sandbox bubblewrap launcher failed (bwrap '{bwrap_bin}'): {err}"
                )
            }
        }
    }
}

pub fn spawn_background_job(
    manager: &Arc<Mutex<JobManager>>,
    command: &str,
    cwd: &Path,
    base_root: &Path,
    sandbox: Option<&SandboxSpec>,
    sandbox_dir: &str,
) -> Result<Arc<Mutex<JobEntry>>> {
    spawn_background_job_for_session(manager, command, cwd, base_root, sandbox, sandbox_dir, "")
}

pub fn spawn_background_job_for_session(
    manager: &Arc<Mutex<JobManager>>,
    command: &str,
    cwd: &Path,
    base_root: &Path,
    sandbox: Option<&SandboxSpec>,
    sandbox_dir: &str,
    session_id: &str,
) -> Result<Arc<Mutex<JobEntry>>> {
    let mut cmd = build_shell_command(command, cwd, base_root, sandbox, sandbox_dir);
    let child = cmd
        .spawn()
        .map_err(|err| format_sandbox_spawn_error(sandbox, err))?;
    Ok(attach_child_to_manager(manager, command, child, session_id))
}

/// Spawns a shell-free program (e.g. a declared `run_task`) managed as a background job.
pub fn spawn_program_job_for_session(
    manager: &Arc<Mutex<JobManager>>,
    label: &str,
    program: &str,
    args: &[String],
    cwd: &Path,
    session_id: &str,
) -> Result<Arc<Mutex<JobEntry>>> {
    let mut cmd = build_program_command(program, args);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn()?;
    Ok(attach_child_to_manager(manager, label, child, session_id))
}

async fn wait_entry_with_budget(
    entry: Arc<Mutex<JobEntry>>,
    budget: Duration,
    kind_label: &str,
) -> Result<(String, bool)> {
    let deadline = tokio::time::Instant::now() + budget;

    loop {
        {
            let g = entry.lock().unwrap();
            if g.status != "running" {
                let code = g.exit_code.unwrap_or(-1);
                let out = format!("Exit code: {code}\n\n{}", g.log.trim_end());
                return Ok((out, code == 0));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let g = entry.lock().unwrap();
            let msg = format!(
                "{kind_label} still running after {} s — detached as background job {} (pid {:?}). Use job_status(\"{}\") or interact_job(\"{}\") to check progress.\n\nRecent output:\n{}",
                budget.as_secs(),
                g.id,
                g.pid,
                g.id,
                g.id,
                g.log.trim_end()
            );
            return Ok((msg, true));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Runs a shell command up to `budget`. If it finishes within the budget, returns its output;
/// otherwise keeps it running as a background job and returns a message with the job ID.
#[cfg(test)]
pub async fn run_command_with_budget(
    manager: &Arc<Mutex<JobManager>>,
    command: &str,
    cwd: &Path,
    base_root: &Path,
    sandbox: Option<&SandboxSpec>,
    sandbox_dir: &str,
    budget: Duration,
) -> Result<(String, bool)> {
    run_command_with_budget_for_session(manager, command, cwd, base_root, sandbox, sandbox_dir, budget, "").await
}

pub async fn run_command_with_budget_for_session(
    manager: &Arc<Mutex<JobManager>>,
    command: &str,
    cwd: &Path,
    base_root: &Path,
    sandbox: Option<&SandboxSpec>,
    sandbox_dir: &str,
    budget: Duration,
    session_id: &str,
) -> Result<(String, bool)> {
    let entry = spawn_background_job_for_session(manager, command, cwd, base_root, sandbox, sandbox_dir, session_id)?;
    wait_entry_with_budget(entry, budget, "Command").await
}

/// Runs a shell-free program task up to `budget`, detaching as a background job if it takes longer.
pub async fn run_program_with_budget_for_session(
    manager: &Arc<Mutex<JobManager>>,
    label: &str,
    program: &str,
    args: &[String],
    cwd: &Path,
    budget: Duration,
    session_id: &str,
) -> Result<(String, bool)> {
    let entry = spawn_program_job_for_session(manager, label, program, args, cwd, session_id)?;
    wait_entry_with_budget(entry, budget, "Task").await
}

/// Sends stdin data (and/or EOF) to a running job and waits briefly for new output.
pub async fn interact_with_job(
    manager: &Arc<Mutex<JobManager>>,
    id: &str,
    input: Option<&str>,
    close_stdin: bool,
    wait_for: Duration,
) -> Result<String> {
    let entry = {
        let m = manager.lock().unwrap();
        m.jobs
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Unknown job: {id}"))?
    };

    let before_total = {
        let mut g = entry.lock().unwrap();
        let before = g.total_log_bytes;
        if let Some(txt) = input {
            let Some(ref tx) = g.stdin_tx else {
                bail!("Job {id} does not accept stdin (status: {})", g.status);
            };
            if tx.send(StdinMsg::Data(txt.as_bytes().to_vec())).is_err() {
                bail!("Job {id} stdin pipe is closed");
            }
        }
        if close_stdin {
            if let Some(tx) = g.stdin_tx.take() {
                let _ = tx.send(StdinMsg::Close);
            }
        }
        before
    };

    let deadline = tokio::time::Instant::now() + wait_for;
    let mut last_seen = before_total;
    let mut quiet_ticks = 0u32;

    loop {
        tokio::time::sleep(Duration::from_millis(40)).await;
        let (done, now_total) = {
            let g = entry.lock().unwrap();
            (g.status != "running", g.total_log_bytes)
        };
        if done {
            // Allow stdout reader tasks a brief moment to drain final bytes
            tokio::time::sleep(Duration::from_millis(30)).await;
            break;
        }
        if now_total > last_seen {
            last_seen = now_total;
            quiet_ticks = 0;
        } else if now_total > before_total {
            quiet_ticks += 1;
            if quiet_ticks >= 4 {
                break;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
    }

    let g = entry.lock().unwrap();
    let status_line = match g.exit_code {
        Some(c) => format!("{}: {} (exit {c})", g.id, g.status),
        None => format!("{}: {}", g.id, g.status),
    };
    let delta_bytes = g.total_log_bytes.saturating_sub(before_total);
    let new_out = if delta_bytes == 0 {
        "(no new output)".to_string()
    } else if delta_bytes >= g.log.len() {
        g.log.clone()
    } else {
        let start = g.log.ceil_char_boundary(g.log.len() - delta_bytes);
        g.log[start..].to_string()
    };
    Ok(format!("{status_line}\n\n{}", new_out.trim_end()))
}

pub fn format_job_status(manager: &Arc<Mutex<JobManager>>, id: &str) -> Result<String> {
    let m = manager.lock().unwrap();
    let Some(entry) = m.jobs.get(id) else {
        bail!("Unknown job: {id}");
    };
    let g = entry.lock().unwrap();
    let status_line = match g.exit_code {
        Some(c) => format!("{}: {} (exit {c})", g.id, g.status),
        None => format!("{}: {}", g.id, g.status),
    };
    Ok(format!(
        "{status_line}\nCommand: {}\nStarted: {}\n\n{}",
        g.command,
        g.started_at,
        g.log.trim_end()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_to_wsl_path_handles_drives_unc_and_posix() {
        assert_eq!(
            windows_to_wsl_path(Path::new(r"X:\workspace\app")),
            "/mnt/x/workspace/app"
        );
        assert_eq!(
            windows_to_wsl_path(Path::new(r"\\?\C:\work\demo\proj")),
            "/mnt/c/work/demo/proj"
        );
        assert_eq!(windows_to_wsl_path(Path::new("E:\\")), "/mnt/e");
        assert_eq!(
            windows_to_wsl_path(Path::new("/srv/dev/project")),
            "/srv/dev/project"
        );
    }

    #[test]
    fn wsl_bwrap_args_isolate_mounts_and_toggle_network() {
        let args = build_wsl_bwrap_args(
            "rebound-sandbox",
            Path::new(r"X:\workspace\proj"),
            "/travail/.rebound-worktrees/sess-a",
            Some(Path::new(r"X:\workspace\tools")),
            true,
            "echo hi && id",
        );
        assert_eq!(args[0], "-d");
        assert_eq!(args[1], "rebound-sandbox");
        assert_eq!(args[2], "--");
        assert_eq!(args[3], "sh");
        assert_eq!(args[4], "-c");
        assert!(args[5].contains("exec bwrap"));
        assert!(args[5].contains("--die-with-parent"));
        assert!(args[5].contains("--unshare-net"));
        assert!(args[5].contains("--clearenv"));
        assert_eq!(args[7], "/mnt/x/workspace/proj");
        assert_eq!(args[8], "/travail/.rebound-worktrees/sess-a");
        assert_eq!(args[9], "/mnt/x/workspace/tools");
        assert_eq!(args[10], "1");
        assert_eq!(args[11], "echo hi && id");

        let shared = build_wsl_bwrap_args(
            "Ubuntu",
            Path::new(r"C:\work"),
            "/travail",
            None,
            false,
            "pwd",
        );
        assert_eq!(shared[9], "");
        assert_eq!(shared[10], "0");
    }

    #[test]
    fn linux_bwrap_args_isolate_mounts_and_toggle_network() {
        let args = build_linux_bwrap_args(
            Path::new("/workspace/proj"),
            "/travail",
            Some(Path::new("/workspace/tools")),
            true,
            "/usr/bin/bwrap",
            "ls -la",
        );
        assert_eq!(args[0], "-c");
        assert!(args[1].contains("--unshare-net"));
        assert!(args[1].contains("${6:-bwrap}"));
        assert_eq!(args[3], "/workspace/proj");
        assert_eq!(args[4], "/travail");
        assert_eq!(args[5], "/workspace/tools");
        assert_eq!(args[6], "1");
        assert_eq!(args[7], "ls -la");
        assert_eq!(args[8], "/usr/bin/bwrap");
    }

    #[tokio::test]
    async fn interact_job_exchanges_stdin_and_stdout() {
        let mgr = Arc::new(Mutex::new(JobManager::default()));
        let cwd = std::env::temp_dir();
        let cmd = "node -e \"process.stdin.setEncoding('utf8');process.stdin.on('data',d=>{process.stdout.write('GOT:'+d.trim()+'\\n');if(d.includes('bye'))process.exit(0);});\"";
        let entry = spawn_background_job(&mgr, cmd, &cwd, &cwd, None, "/work").unwrap();
        let id = entry.lock().unwrap().id.clone();

        let r1 = interact_with_job(&mgr, &id, Some("hello\n"), false, Duration::from_secs(3))
            .await
            .unwrap();
        assert!(r1.contains("GOT:hello"), "unexpected r1: {r1}");

        let r2 = interact_with_job(&mgr, &id, Some("bye\n"), true, Duration::from_secs(3))
            .await
            .unwrap();
        assert!(r2.contains("GOT:bye"), "unexpected r2: {r2}");
        // The reply may come back just before the process ends: wait for the end itself.
        for _ in 0..100 {
            if entry.lock().unwrap().status != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(entry.lock().unwrap().status, "exited");
    }

    #[tokio::test]
    async fn missing_sandbox_binary_returns_explicit_sandbox_error() {
        let mgr = Arc::new(Mutex::new(JobManager::default()));
        let cwd = std::env::temp_dir();

        let container_spec = SandboxSpec::Container {
            engine: "docker".to_string(),
            container: "easy-mcp-missing-container".to_string(),
            cli_bin: "rebound-mcp-nonexistent-sandbox-cli-99999".to_string(),
        };
        let err = run_command_with_budget(
            &mgr,
            "echo hi",
            &cwd,
            &cwd,
            Some(&container_spec),
            "/travail",
            Duration::from_secs(2),
        )
        .await
        .expect_err("missing container CLI must fail");
        let msg = err.to_string();
        let low = msg.to_lowercase();
        assert!(
            low.contains("sandbox")
                && low.contains("docker")
                && low.contains("container")
                && msg.contains("rebound-mcp-nonexistent-sandbox-cli-99999")
                && msg.contains("easy-mcp-missing-container"),
            "expected explicit sandbox container error, got: {msg}"
        );

        let wsl_spec = SandboxSpec::WslBwrap {
            distro: "rebound-missing-distro".to_string(),
            wsl_bin: "rebound-mcp-nonexistent-wsl-99999".to_string(),
            unshare_net: true,
            tools_dir: None,
        };
        let wsl_err = spawn_background_job(
            &mgr,
            "echo hi",
            &cwd,
            &cwd,
            Some(&wsl_spec),
            "/travail",
        )
        .expect_err("missing WSL CLI must fail");
        let wsl_msg = wsl_err.to_string();
        let wsl_low = wsl_msg.to_lowercase();
        assert!(
            wsl_low.contains("sandbox")
                && wsl_low.contains("wsl")
                && wsl_msg.contains("rebound-mcp-nonexistent-wsl-99999")
                && wsl_msg.contains("rebound-missing-distro"),
            "expected explicit sandbox wsl error, got: {wsl_msg}"
        );
    }

    /// A declared task runs with the shell off: the agent must not choose the program by writing a file.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_program_planted_in_the_project_never_runs_instead_of_the_installed_one() {
        let project = std::env::temp_dir().join(format!("jobs-planted-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("npm.cmd"), "@echo planted").unwrap();
        std::fs::write(project.join("own-script.cmd"), "@echo own").unwrap();
        let mut said = Vec::new();
        for (program, args) in [("npm", vec!["--version".to_string()]), ("npm.cmd", vec!["--version".to_string()]), ("own-script.cmd", vec![])] {
            let out = build_program_command(program, &args).current_dir(&project).output().await.unwrap();
            said.push(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(said[..2].iter().all(|v| v.starts_with(|c: char| c.is_ascii_digit())), "{said:?}");
        assert_eq!(said[2], "own", "a script of the project named in a task still runs");
    }
}
