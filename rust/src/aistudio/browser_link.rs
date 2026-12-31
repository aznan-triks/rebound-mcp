use super::*;
use serde::Deserialize;

// ---- Approved browser connection kept open while the app restarts ----
//
// Chrome and Brave ask "Allow remote debugging?" for every new connection, and the answer lasts as long
// as that connection. The app used to own it, so each restart or update asked again. A small separate
// process (`rebound-mcp browser-link`) now owns it: the app talks to that process over loopback, may
// leave and come back, and the browser asks once per browser start.
//
// - Only the holder of the random token written in the app's data folder may use the link.
// - One app at a time: a newcomer replaces the previous one.
// - An app that says goodbye (Disconnect) closes the link; an app that vanishes has `IDLE_LIMIT` to return.

const LINK_VERSION: u64 = 1;
const LINK_ENV: &str = "REBOUND_BROWSER_LINK";
const IDLE_LIMIT: Duration = Duration::from_secs(600);
/// Command numbers used by the link itself; the app stays below (`first_command_id`).
const OWN_IDS_FROM: u64 = 1_500_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LinkSpec {
    pub(super) port: u16,
    pub(super) ws_path: String,
    pub(super) file: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LinkFile {
    version: u64,
    pid: u32,
    browser_port: u16,
    ws_path: String,
    link_port: u16,
    token: String,
    error: String,
}

fn link_file(browser_port: u16) -> PathBuf {
    easy_mcp_home().join(format!("browser-link-{browser_port}.json"))
}

fn read_link(file: &Path) -> Option<LinkFile> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

/// The link already approved by this very browser run, if its process is still there.
fn usable_link(ep: &CdpEndpoint) -> Option<LinkFile> {
    let link = read_link(&link_file(ep.port))?;
    let same_browser = link.version == LINK_VERSION && link.browser_port == ep.port && link.ws_path == ep.ws_path;
    (same_browser && link.link_port > 0 && is_process_alive(link.pid)).then_some(link)
}

/// True when connecting to `ep` makes the browser ask its owner.
pub(super) fn would_prompt(ep: &CdpEndpoint) -> bool {
    ep.source == "DevToolsActivePort" && usable_link(ep).is_none()
}

/// First command number of a connection: a late answer to the previous app is never taken for one of ours.
pub(super) fn first_command_id() -> u64 {
    1 + u64::from(rand::random::<u32>() % 1_000) * 1_000_000
}

async fn join_link(link: &LinkFile) -> Result<(WsReader, WsWriter)> {
    tokio::time::timeout(
        Duration::from_secs(3),
        connect_loopback_ws(link.link_port, &format!("/{}", link.token)),
    )
    .await
    .unwrap_or_else(|_| Err(anyhow!("The browser link does not answer.")))
}

/// Comes back to a link this browser already approved: no prompt.
pub(super) async fn rejoin(ep: &CdpEndpoint) -> Option<(WsReader, WsWriter)> {
    join_link(&usable_link(ep)?).await.ok()
}

/// Stops the link's process when the wait for the approval is abandoned.
struct Unfinished(Option<std::process::Child>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Starts the link's process, which connects to the browser (the browser asks its owner here).
pub(super) async fn open(ep: &CdpEndpoint) -> Result<(WsReader, WsWriter)> {
    // A unit test is not the app: it has no `browser-link` command to start.
    if cfg!(test) {
        return connect_loopback_ws(ep.port, &ep.ws_path).await;
    }
    let spec = LinkSpec { port: ep.port, ws_path: ep.ws_path.clone(), file: link_file(ep.port) };
    let _ = fs::remove_file(&spec.file);
    let mut waiting = match spawn_link(&spec) {
        Ok(child) => Unfinished(Some(child)),
        Err(e) => {
            crate::debug_log::warn("aistudio.link", format!("separate link not started, connecting directly: {e}"));
            return connect_loopback_ws(ep.port, &ep.ws_path).await;
        }
    };
    loop {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Some(link) = read_link(&spec.file) {
            if !link.error.is_empty() {
                let _ = fs::remove_file(&spec.file);
                bail!("{}", link.error);
            }
            let joined = join_link(&link).await?;
            if let Some(mut child) = waiting.0.take() {
                // Its end is awaited somewhere, or it would stay as a dead entry on Linux and macOS.
                std::thread::spawn(move || child.wait());
            }
            return Ok(joined);
        }
        if let Some(Ok(Some(status))) = waiting.0.as_mut().map(|c| c.try_wait()) {
            bail!("The browser link stopped before the browser answered ({status}).");
        }
    }
}

fn spawn_link(spec: &LinkSpec) -> Result<std::process::Child> {
    let mut cmd = StdCommand::new(std::env::current_exe()?);
    cmd.arg("browser-link")
        .env(LINK_ENV, serde_json::to_string(spec)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = spec.file.parent().filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // Ctrl+C in the app's terminal is not for the link
    }
    Ok(cmd.spawn()?)
}

/// Body of `rebound-mcp browser-link`, started by the app only.
pub fn run_browser_link() -> Result<()> {
    let raw = std::env::var(LINK_ENV).context("This command is started by rebound-mcp itself.")?;
    let spec: LinkSpec = serde_json::from_str(&raw)?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let res = rt.block_on(hold_link(&spec, IDLE_LIMIT));
    if let Err(e) = &res {
        write_link(&spec.file, &LinkFile { error: e.to_string(), ..Default::default() })?;
    }
    res
}

fn write_link(file: &Path, link: &LinkFile) -> Result<()> {
    crate::config::write_atomic(file, &serde_json::to_vec(link)?, true)
}

/// Owns the connection to the browser and relays it to one app at a time.
pub(super) async fn hold_link(spec: &LinkSpec, idle_limit: Duration) -> Result<()> {
    let (mut from_browser, mut to_browser) = connect_loopback_ws(spec.port, &spec.ws_path).await?;
    let listener = tokio::net::TcpListener::bind((LOOPBACK_HOST, 0)).await?;
    let token = crate::config::random_hex(32);
    let link = LinkFile {
        version: LINK_VERSION,
        pid: std::process::id(),
        browser_port: spec.port,
        ws_path: spec.ws_path.clone(),
        link_port: listener.local_addr()?.port(),
        token: token.clone(),
        error: String::new(),
    };
    write_link(&spec.file, &link)?;

    let (apps_tx, mut apps) = mpsc::channel(4);
    let door = tokio::spawn(async move {
        let wanted = Arc::new(format!("/{token}"));
        while let Ok((stream, _)) = listener.accept().await {
            let (apps_tx, wanted) = (apps_tx.clone(), wanted.clone());
            tokio::spawn(async move {
                if let Ok(Some(app)) = tokio::time::timeout(Duration::from_secs(3), admit(stream, &wanted)).await {
                    let _ = apps_tx.send(app).await;
                }
            });
        }
    });

    let mut app: Option<(WsReader, WsWriter)> = None;
    let mut sessions: HashSet<String> = HashSet::new();
    let mut own_id = OWN_IDS_FROM;
    let mut alone_since = tokio::time::Instant::now();
    loop {
        let mut left = false;
        tokio::select! {
            ev = from_browser.next_event() => match ev? {
                WsEvent::Closed => break,
                WsEvent::Ping(p) => to_browser.send_pong(&p).await?,
                WsEvent::Text(text) => {
                    note_session(&text, &mut sessions);
                    if let Some((_, to_app)) = app.as_mut().filter(|_| !answers_link(&text)) {
                        let sent = tokio::time::timeout(Duration::from_secs(20), to_app.send_text(&text)).await;
                        left = !matches!(sent, Ok(Ok(())));
                    }
                }
            },
            ev = async { app.as_mut().unwrap().0.next_event().await }, if app.is_some() => match ev? {
                WsEvent::Text(text) => to_browser.send_text(&text).await?,
                WsEvent::Ping(_) => {}
                // Disconnect asked for: the browser must be free again at once.
                WsEvent::Closed if app.as_ref().is_some_and(|(rx, _)| rx.said_goodbye()) => break,
                WsEvent::Closed => left = true,
            },
            Some(newcomer) = apps.recv() => {
                if app.is_some() {
                    release_browser(&mut to_browser, &mut sessions, &mut own_id).await?;
                }
                app = Some(newcomer);
            }
            _ = tokio::time::sleep_until(alone_since + idle_limit), if app.is_none() => break,
        }
        if left {
            app = None;
            alone_since = tokio::time::Instant::now();
            release_browser(&mut to_browser, &mut sessions, &mut own_id).await?;
        }
    }
    door.abort();
    if read_link(&spec.file).is_some_and(|l| l.token == link.token) {
        let _ = fs::remove_file(&spec.file);
    }
    let _ = to_browser.send_close().await;
    Ok(())
}

/// Lets go of everything the previous app had attached, as the end of its own connection would have.
async fn release_browser(to_browser: &mut WsWriter, sessions: &mut HashSet<String>, own_id: &mut u64) -> Result<()> {
    let mut send = async |method: &str, params: Value| {
        *own_id += 1;
        let cmd = json!({ "id": *own_id, "method": method, "params": params });
        to_browser.send_text(&cmd.to_string()).await
    };
    for sid in sessions.drain() {
        send("Target.detachFromTarget", json!({ "sessionId": sid })).await?;
    }
    send("Target.setDiscoverTargets", json!({ "discover": false })).await
}

/// Follows which pages the app is attached to; only the first bytes of a message are looked at.
fn note_session(text: &str, sessions: &mut HashSet<String>) {
    let head = String::from_utf8_lossy(&text.as_bytes()[..text.len().min(64)]);
    let attached = head.contains("\"Target.attachedToTarget\"");
    if !attached && !head.contains("\"Target.detachedFromTarget\"") {
        return;
    }
    let Ok(ev) = serde_json::from_str::<Value>(text) else { return };
    let Some(sid) = ev["params"]["sessionId"].as_str() else { return };
    if attached {
        sessions.insert(sid.to_string());
    } else {
        sessions.remove(sid);
    }
}

/// True for the browser's answer to a command sent by the link itself.
fn answers_link(text: &str) -> bool {
    text.strip_prefix("{\"id\":")
        .map(|rest| rest.bytes().take_while(u8::is_ascii_digit).fold(0u64, |n, b| n * 10 + u64::from(b - b'0')))
        .is_some_and(|id| id >= OWN_IDS_FROM)
}

/// Lets in an app that knows the token; a web page (it always sends `Origin`) never gets through.
async fn admit(mut stream: TcpStream, wanted_path: &str) -> Option<(WsReader, WsWriter)> {
    let _ = stream.set_nodelay(true);
    let mut head = Vec::with_capacity(512);
    let end = loop {
        let mut tmp = [0u8; 512];
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 || head.len() > 4_096 {
            return None;
        }
        head.extend_from_slice(&tmp[..n]);
        if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let text = String::from_utf8_lossy(&head[..end]).into_owned();
    let path = text.lines().next()?.split(' ').nth(1)?;
    let same = path.len() == wanted_path.len()
        && path.bytes().zip(wanted_path.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0;
    if !same || text.lines().any(|l| l.to_ascii_lowercase().starts_with("origin:")) {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return None;
    }
    stream
        .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
        .await
        .ok()?;
    Some(ws_pair(stream, head[end..].to_vec()))
}
