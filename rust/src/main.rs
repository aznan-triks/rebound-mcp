mod aistudio;
mod browser_upload;
mod config;
mod debug_log;
mod focus_guard;
mod harness;
mod harness_setup;
mod history;
mod hooks;
mod icon;
mod jobs;
mod lsp;
mod mcp;
mod mcp_hub;
mod native_ui;
mod platform;
mod preview;
mod project_tools;
mod sandbox;
mod scene;
mod security;
mod server;
mod sessions_archive;
mod skills;
mod supervisor;
mod tools;
mod tunnel;
mod ui;
mod updater;
mod virtual_mouse;
mod web_agent_sessions;
mod worktree;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::config::load_or_create_token;
use crate::server::{run_mcp_server, ServerOptions};

#[derive(Parser)]
#[command(
    name = "rebound-mcp",
    version,
    about = "Cross-platform rebound-mcp server, Studio UI, supervisor, and Docker sandbox controller"
)]
struct Cli {
    /// Enable verbose debug tracing to <data-dir>/debug.log
    #[arg(long, global = true)]
    debug: bool,
    /// Override the config/data directory for this process (default: ~/.easy-mcp or configured data-dir)
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    /// Internal: wait for a previous rebound-mcp PID to exit cleanly after self-update
    #[arg(long, global = true, hide = true)]
    wait_pid: Option<u32>,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Keeps the approved browser connection open while the app restarts (started by the app itself)
    #[command(hide = true)]
    BrowserLink,
    /// Start the MCP server for a project folder
    Serve {
        /// Project folder to share with the AI
        project: PathBuf,
        #[arg(long, default_value_t = 9494)]
        port: u16,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        rotate_token: bool,
        #[arg(long)]
        funnel: bool,
        #[arg(long)]
        cloudflare: bool,
        #[arg(long)]
        no_tunnel: bool,
        #[arg(long)]
        no_open: bool,
        /// Optional URL path segment (folder slug) for unlimited path-based Funnel/Cloudflare links
        #[arg(long)]
        path_slug: Option<String>,
        #[arg(long)]
        read_only: bool,
        #[arg(long)]
        enable_shell: bool,
        #[arg(long)]
        dangerously_skip_jail: bool,
        #[arg(long)]
        allow_private_net: bool,
        /// Isolate each MCP session in its own Git worktree under .rebound-worktrees/
        #[arg(long)]
        worktree_isolation: bool,
        /// Run shell commands inside a native Linux bubblewrap sandbox (no Docker or WSL)
        #[arg(long)]
        sandbox_bwrap: bool,
        /// Run shell commands inside a lightweight WSL2 + bubblewrap sandbox distro (Windows, no Docker Desktop)
        #[arg(long)]
        sandbox_wsl: Option<String>,
        /// Network mode for --sandbox-bwrap / --sandbox-wsl (none = --unshare-net [default], shared = host/WSL network)
        #[arg(long, alias = "sandbox-net")]
        sandbox_wsl_net: Option<String>,
        /// Tool annotation trust mode (standard | undoable | full)
        #[arg(long)]
        trust_mode: Option<String>,
    },
    /// Launch the native rebound-mcp Studio desktop window (default when run with no arguments)
    Ui {
        /// Do not open any window; print the local API URL instead
        #[arg(long)]
        no_browser: bool,
        /// Use legacy browser web UI instead of native WebView window
        #[arg(long)]
        web: bool,
        /// Fixed TCP port for the UI/widget server (0 = auto; overrides ui.port in config.json)
        #[arg(long)]
        port: Option<u16>,
        /// Bind address for the UI/widget server (default 127.0.0.1; e.g. 0.0.0.0 for LAN/reverse proxy)
        #[arg(long)]
        host: Option<String>,
        /// Comma/space-separated Host header allowlist for reverse proxies / custom domains
        #[arg(long)]
        allowed_hosts: Option<String>,
        /// Comma/space-separated iframe parent origins for CSP frame-ancestors
        #[arg(long)]
        embed_origins: Option<String>,
        /// Comma/space-separated CORS origins for /api/widgets/summary and /api/events
        #[arg(long)]
        cors_origins: Option<String>,
    },
    /// Run the background sandbox idle supervisor
    Supervisor,
    /// Manage the isolated sandbox (Docker, Podman, nerdctl, custom CLI, or bubblewrap)
    Sandbox {
        #[command(subcommand)]
        action: SandboxAction,
    },
    /// Inspect machine runtimes, tunnels, shortcuts, and configuration (human-readable or --json for AI agents)
    Doctor {
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// One-shot idempotent configuration for humans and AI agents (engine, tunnel, trust, projects, desktop shortcut)
    Init {
        /// Sandbox engine (auto | none | docker | podman | nerdctl | wsl-bwrap | bwrap | custom)
        #[arg(long)]
        engine: Option<String>,
        /// Custom Docker-compatible CLI path/name when --engine custom
        #[arg(long)]
        custom_cli: Option<String>,
        /// Internet tunnel (cloudflare | funnel | none)
        #[arg(long)]
        tunnel: Option<String>,
        /// Confirmation comfort mode (standard | undoable | full)
        #[arg(long)]
        trust: Option<String>,
        /// UI language (en | fr)
        #[arg(long)]
        lang: Option<String>,
        /// Enable or disable system tray icon (true | false)
        #[arg(long)]
        tray: Option<bool>,
        /// Add one or more permanent project folders (can be passed multiple times)
        #[arg(long = "add-project")]
        add_projects: Vec<String>,
        /// Optional custom URL slug for the first --add-project folder
        #[arg(long)]
        slug: Option<String>,
        /// Add a read-only external folder in alias=path form (can be passed multiple times)
        #[arg(long = "read-only-folder")]
        read_only_folders: Vec<String>,
        /// Create a Desktop / application launcher shortcut pointing to rebound-mcp
        #[arg(long)]
        shortcut: bool,
        /// Enable or disable background supervisor startup at login (true | false)
        #[arg(long)]
        autostart: Option<bool>,
        /// Mark the 4-step in-app Setup Guide as already completed
        #[arg(long)]
        mark_onboarded: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Connect Google AI Studio directly via Chrome/Edge/Brave CDP (zero extension, zero API key, full auto)
    Aistudio {
        /// Optional remote debugging port (auto-detected if omitted)
        #[arg(long)]
        cdp_port: Option<u16>,
        /// Target browser (auto | chrome | brave | edge | vivaldi | chromium | port:NNNN)
        #[arg(long)]
        browser: Option<String>,
        /// Launch a dedicated browser window with persistent profile instead of attaching to an existing browser
        #[arg(long)]
        launch: bool,
        /// Auto-click the browser "Allow remote debugging?" dialog (opt-in; Windows UI Automation)
        #[arg(long)]
        auto_approve_prompt: bool,
    },
    /// Multiplex raw CDP commands through rebound-mcp UI's single already-approved bridge (zero remote-debugging approval popups)
    Cdp {
        /// Target connected browser family (chrome | brave | edge | vivaldi | chromium)
        #[arg(long)]
        browser: Option<String>,
        /// Optional explicit connected CDP port
        #[arg(long)]
        cdp_port: Option<u16>,
        /// List browsers currently connected through rebound-mcp UI's shared CDP bridge
        #[arg(long)]
        list_browsers: bool,
        /// List open page/worker targets in the connected browser (Target.getTargets)
        #[arg(long)]
        list_targets: bool,
        /// Target page targetId (auto-attaches/detaches for --eval or --method)
        #[arg(long)]
        target_id: Option<String>,
        /// JavaScript expression to evaluate on --target-id (returnByValue + awaitPromise)
        #[arg(long)]
        eval: Option<String>,
        /// Raw CDP protocol method (e.g. Target.createTarget, Page.navigate, DOM.getDocument)
        #[arg(long)]
        method: Option<String>,
        /// JSON params object for --method
        #[arg(long)]
        params: Option<String>,
        /// Optional pre-attached CDP sessionId
        #[arg(long)]
        session_id: Option<String>,
        /// Command timeout in milliseconds (500..30000, default 15000)
        #[arg(long, default_value_t = 15000)]
        timeout_ms: u64,
    },
    /// Check, download/verify, install, or roll back rebound-mcp releases from GitHub
    Update {
        /// Download, verify (SHA-256 + smoke test), and install the latest release
        #[arg(long)]
        install: bool,
        /// Roll back to the previous snapshotted version
        #[arg(long)]
        rollback: bool,
        /// Include pre-release (beta/rc) builds when checking
        #[arg(long)]
        prerelease: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SandboxAction {
    /// Start the sandbox (Docker or WSL2+bwrap per bac-a-sable/config.json) and MCP server
    Start {
        #[arg(long)]
        folder: Option<String>,
    },
    /// Stop the sandbox and MCP server
    Stop {
        #[arg(long)]
        keep_docker: bool,
    },
    /// Rotate the persistent MCP token
    RotateKey,
    /// Check native Linux bubblewrap prerequisites (bwrap installed + unprivileged user namespaces)
    CheckBwrap,
    /// Check WSL2 + bubblewrap prerequisites (distro, WSL 2, interop disabled, bwrap)
    CheckWsl {
        #[arg(long)]
        distro: Option<String>,
    },
    /// Install/harden a WSL2 distro with bubblewrap and [interop] enabled=false
    SetupWsl {
        #[arg(long)]
        distro: Option<String>,
        #[arg(long)]
        base: Option<String>,
    },
}

fn main() -> Result<()> {
    let mut cli = Cli::parse();
    if let Some(Commands::Serve { token, .. }) = &mut cli.command {
        if let Ok(t) = std::env::var("EASY_MCP_TOKEN") {
            if token.is_none() && !t.trim().is_empty() {
                *token = Some(t);
            }
            // Commands started by the server must not inherit the token.
            // SAFETY: first statement of `main`, no other thread exists yet.
            unsafe { std::env::remove_var("EASY_MCP_TOKEN") };
        }
    }
    if matches!(cli.command, Some(Commands::BrowserLink)) {
        return aistudio::run_browser_link();
    }
    if let Some(prev_pid) = cli.wait_pid {
        updater::wait_for_pid_exit(prev_pid, std::time::Duration::from_secs(12));
    }
    updater::cleanup_old_binary();
    if let Some(ref cfg_dir) = cli.config_dir {
        config::set_process_data_dir_override(&cfg_dir.to_string_lossy())?;
    }
    if cli.debug {
        debug_log::set_debug_runtime_enabled(true);
    }
    debug_log::info(
        "main",
        format!(
            "starting rebound-mcp v{} (dataDir={}, debug={})",
            config::APP_VERSION,
            config::easy_mcp_home().display(),
            debug_log::is_debug_enabled()
        ),
    );
    // Bounded Tokio runtime: keeps memory & thread footprint minimal on high-core machines.
    let workers = match &cli.command {
        None
        | Some(Commands::Ui { .. })
        | Some(Commands::Supervisor)
        | Some(Commands::Doctor { .. })
        | Some(Commands::Init { .. })
        | Some(Commands::Aistudio { .. })
        | Some(Commands::Cdp { .. })
        | Some(Commands::BrowserLink)
        | Some(Commands::Update { .. }) => 2,
        Some(Commands::Serve { .. }) | Some(Commands::Sandbox { .. }) => 4,
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .thread_name("easy-mcp")
        .enable_all()
        .build()?;

    // Native WebView window runs on the main OS thread (tao requirement), backed by Tokio in background.
    // On headless Linux (no DISPLAY / WAYLAND_DISPLAY), fall back cleanly to headless HTTP UI mode.
    let wants_native = match &cli.command {
        None => true,
        Some(Commands::Ui { no_browser, web, .. }) => !*no_browser && !*web,
        _ => false,
    };
    let ui_opts = match &cli.command {
        Some(Commands::Ui {
            no_browser,
            port,
            host,
            allowed_hosts,
            embed_origins,
            cors_origins,
            ..
        }) => ui::UiServerOptions {
            no_browser: *no_browser,
            port: *port,
            host: host.clone(),
            allowed_hosts: allowed_hosts.clone(),
            embed_origins: embed_origins.clone(),
            cors_origins: cors_origins.clone(),
        },
        _ => ui::UiServerOptions::default(),
    };
    let run_native = wants_native && platform::has_gui_display();
    if wants_native && !run_native {
        eprintln!("rebound-mcp: no graphical display detected (DISPLAY/WAYLAND_DISPLAY unset); starting headless Studio UI server.");
    }
    if run_native {
        platform::hide_own_console();
        return match rt.block_on(ui::start_ui_backend_bg_with_options(ui_opts))? {
            ui::UiBackendStart::AlreadyRunning => Ok(()),
            ui::UiBackendStart::Started { port, token } => {
                native_ui::run_native_window(rt.handle().clone(), port, token)
            }
        };
    }

    rt.block_on(async move {
        match cli.command {
            Some(Commands::BrowserLink) => unreachable!("handled before the runtime starts"),
            None => ui::run_ui_server(true).await,
            Some(Commands::Ui { no_browser, .. }) => {
                let headless = no_browser || !platform::has_gui_display();
                if !headless {
                    platform::hide_own_console();
                }
                let mut opts = ui_opts;
                opts.no_browser = headless;
                ui::run_ui_server_with_options(opts).await
            }
            Some(Commands::Supervisor) => {
                tokio::spawn(async {
                    // Startup .cmd (`start /B`) exits after us: hide once its console is ours alone.
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    platform::hide_own_console();
                });
                supervisor::run_supervisor_loop().await
            }
            Some(Commands::Doctor { json: as_json }) => {
                let report = sandbox::build_doctor_report().await;
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    let env = &report["environment"];
                    let cfg = &report["configured"];
                    println!("rebound-mcp {} — Doctor Report", report["version"].as_str().unwrap_or(""));
                    println!("  Executable : {}", report["executable"].as_str().unwrap_or(""));
                    println!("  Config     : {}", report["configPath"].as_str().unwrap_or(""));
                    println!("  Sandbox cfg: {}", report["sandboxConfigPath"].as_str().unwrap_or(""));
                    println!(
                        "  Configured : engine={}, tunnel={}, trustMode={}, tray={}",
                        cfg["engine"].as_str().unwrap_or("?"),
                        cfg["tunnel"].as_str().unwrap_or("?"),
                        cfg["trustMode"].as_str().unwrap_or("?"),
                        cfg["trayIcon"].as_bool().unwrap_or(true)
                    );
                    println!("  Runtimes   :");
                    println!(
                        "    - Docker     : installed={}, running={} {}",
                        env["dockerInstalled"].as_bool().unwrap_or(false),
                        env["dockerRunning"].as_bool().unwrap_or(false),
                        env["dockerVariant"].as_str().unwrap_or("")
                    );
                    println!(
                        "    - Podman     : installed={}, running={}",
                        env["podmanInstalled"].as_bool().unwrap_or(false),
                        env["podmanRunning"].as_bool().unwrap_or(false)
                    );
                    println!(
                        "    - nerdctl    : installed={}, running={}",
                        env["nerdctlInstalled"].as_bool().unwrap_or(false),
                        env["nerdctlRunning"].as_bool().unwrap_or(false)
                    );
                    println!(
                        "    - WSL2+bwrap : wsl={}, ready={} ({})",
                        env["wslAvailable"].as_bool().unwrap_or(false),
                        env["wslDistroReady"].as_bool().unwrap_or(false),
                        env["wslDistroName"].as_str().unwrap_or("")
                    );
                    println!(
                        "    - Linux bwrap: installed={}, ready={}",
                        env["bwrapInstalled"].as_bool().unwrap_or(false),
                        env["bwrapReady"].as_bool().unwrap_or(false)
                    );
                    println!(
                        "  Tunnels    : Tailscale(installed={}, signedIn={}, funnel={}, host={}) | Cloudflare(ready={})",
                        env["tailscaleInstalled"].as_bool().unwrap_or(false),
                        env["tailscaleSignedIn"].as_bool().unwrap_or(false),
                        env["tailscaleFunnelEnabled"].as_bool().unwrap_or(false),
                        env["tailscaleHost"].as_str().unwrap_or("-"),
                        env["cloudflaredInstalled"].as_bool().unwrap_or(false)
                    );
                    if report["publicFunnelCheck"]["checked"].as_bool() == Some(true) {
                        let pfc = &report["publicFunnelCheck"];
                        let routes = pfc["routes"].as_array().map(|a| a.len()).unwrap_or(0);
                        let ok_routes = pfc["routes"]
                            .as_array()
                            .map(|a| a.iter().filter(|r| r["reachable"].as_bool() == Some(true)).count())
                            .unwrap_or(0);
                        println!(
                            "  Public URL : host={} (publicIp={}), /.well-known={}, rootBlocked={}, routes={}/{}",
                            pfc["host"].as_str().unwrap_or("-"),
                            pfc["publicIp"].as_str().unwrap_or("dns-fallback"),
                            if pfc["wellKnownOk"].as_bool() == Some(true) { "OK" } else { "FAILED" },
                            pfc["rootRouteBlocked"].as_bool().unwrap_or(false),
                            ok_routes,
                            routes
                        );
                    }
                    println!(
                        "  Desktop    : interactive={}, shortcut={}, ocr={}, ffmpeg={}",
                        env["interactiveDesktop"].as_bool().unwrap_or(false),
                        env["shortcutExists"].as_bool().unwrap_or(false),
                        env["ocrEngine"].as_str().unwrap_or("none"),
                        env["hasFfmpeg"].as_bool().unwrap_or(false)
                    );
                    println!(
                        "  Recommended: engine={}, tunnel={}",
                        env["recommendedEngine"].as_str().unwrap_or("none"),
                        env["recommendedTunnel"].as_str().unwrap_or("cloudflare")
                    );
                    if let Some(steps) = report["nextSteps"].as_array() {
                        if !steps.is_empty() {
                            println!("  Next steps :");
                            for s in steps {
                                if let Some(line) = s.as_str() {
                                    println!("    * {line}");
                                }
                            }
                        }
                    }
                }
                Ok(())
            }
            Some(Commands::Init {
                engine,
                custom_cli,
                tunnel,
                trust,
                lang,
                tray,
                add_projects,
                slug,
                read_only_folders,
                shortcut,
                autostart,
                mark_onboarded,
                json: as_json,
            }) => {
                let res = sandbox::run_init(sandbox::InitOptions {
                    engine,
                    custom_cli,
                    tunnel,
                    trust_mode: trust,
                    lang,
                    tray_icon: tray,
                    add_projects,
                    slug,
                    read_only_folders,
                    shortcut,
                    autostart,
                    mark_onboarded,
                })?;
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!("rebound-mcp init complete:");
                    if let Some(acts) = res["actions"].as_array() {
                        for a in acts {
                            if let Some(s) = a.as_str() {
                                println!("  - {s}");
                            }
                        }
                    }
                }
                Ok(())
            }
            Some(Commands::Sandbox { action }) => match action {
                SandboxAction::Start { folder } => {
                    platform::stop_std_handle_inheritance();
                    let link = sandbox::start_sandbox(folder.as_deref()).await?;
                    println!("Sandbox started: {link}");
                    Ok(())
                }
                SandboxAction::Stop { keep_docker } => {
                    sandbox::stop_sandbox(keep_docker).await?;
                    println!("Sandbox stopped.");
                    Ok(())
                }
                SandboxAction::RotateKey => {
                    let tok = load_or_create_token(None, true);
                    println!("New MCP token generated ({} chars).", tok.len());
                    Ok(())
                }
                SandboxAction::CheckBwrap => {
                    let report = sandbox::check_linux_bwrap_sandbox().await?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    if !report.ready {
                        std::process::exit(1);
                    }
                    Ok(())
                }
                SandboxAction::CheckWsl { distro } => {
                    let target = distro
                        .or_else(|| sandbox::load_sandbox_config().ok().map(|c| c.wsl_distro))
                        .unwrap_or_else(|| "rebound-sandbox".to_string());
                    let report = sandbox::check_wsl_sandbox(&target).await?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    if !report.ready {
                        std::process::exit(1);
                    }
                    Ok(())
                }
                SandboxAction::SetupWsl { distro, base } => {
                    let target = distro
                        .or_else(|| sandbox::load_sandbox_config().ok().map(|c| c.wsl_distro))
                        .unwrap_or_else(|| "rebound-sandbox".to_string());
                    let report = sandbox::setup_wsl_sandbox(&target, base.as_deref()).await?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    Ok(())
                }
            },
            Some(Commands::Aistudio {
                cdp_port,
                browser,
                launch,
                auto_approve_prompt,
            }) => {
                let opt_aa = if auto_approve_prompt { Some(true) } else { None };
                aistudio::run_cli(cdp_port, browser, launch, opt_aa).await
            }
            Some(Commands::Cdp {
                browser,
                cdp_port,
                list_browsers,
                list_targets,
                target_id,
                eval,
                method,
                params,
                session_id,
                timeout_ms,
            }) => {
                aistudio::run_cdp_cli(
                    browser,
                    cdp_port,
                    list_browsers,
                    list_targets,
                    target_id,
                    eval,
                    method,
                    params,
                    session_id,
                    timeout_ms,
                )
                .await
            }
            Some(Commands::Update {
                install,
                rollback,
                prerelease,
                json,
            }) => updater::run_cli_update(install, rollback, prerelease, json).await,
            Some(Commands::Serve {
                project,
                port,
                token,
                rotate_token,
                funnel,
                cloudflare,
                no_tunnel,
                no_open: _,
                path_slug,
                read_only,
                enable_shell,
                dangerously_skip_jail,
                allow_private_net,
                worktree_isolation,
                sandbox_bwrap,
                sandbox_wsl,
                sandbox_wsl_net,
                trust_mode,
            }) => {
                let tunnel_mode = if no_tunnel {
                    Some("none".to_string())
                } else if funnel {
                    Some("funnel".to_string())
                } else if cloudflare {
                    Some("cloudflare".to_string())
                } else {
                    None
                };
                run_mcp_server(ServerOptions {
                    project,
                    port,
                    token,
                    rotate_token,
                    tunnel_mode,
                    path_slug,
                    read_only,
                    enable_shell,
                    skip_jail: dangerously_skip_jail,
                    allow_private_network: allow_private_net,
                    worktree_isolation,
                    sandbox_bwrap,
                    sandbox_wsl,
                    sandbox_wsl_net,
                    trust_mode,
                })
                .await
            }
        }
    })
}
