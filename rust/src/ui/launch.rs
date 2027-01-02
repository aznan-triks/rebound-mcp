//! Starting Rebound while another one is there: show its window, or wait for the one that is closing.
//! A native start never opens a web browser: it used to, on a server about to stop, which left a dead page
//! with a browser icon in the taskbar.

use super::*;
use std::sync::atomic::AtomicU8;

/// Where the window of this process stands, told to another Rebound that starts meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum WindowStage {
    /// Server alone (`--no-browser`, `--web`).
    None = 0,
    Starting = 1,
    Open = 2,
    Closing = 3,
}

static STAGE: AtomicU8 = AtomicU8::new(WindowStage::None as u8);

pub(crate) fn set_window_stage(stage: WindowStage) {
    STAGE.store(stage as u8, Ordering::Relaxed);
}

pub(super) fn window_stage_name() -> &'static str {
    match STAGE.load(Ordering::Relaxed) {
        1 => "starting",
        2 => "open",
        3 => "closing",
        _ => "none",
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Running {
    /// Nothing usable: start a server.
    No,
    /// Its window is in front, or about to be.
    Shown { port: u16, token: String },
    /// A server without any window.
    WithoutWindow { port: u16, token: String },
}

pub(super) struct Patience {
    pub starting: Duration,
    pub closing: Duration,
    /// A server that does not answer, or one too old to say where its window stands.
    pub silent: Duration,
}

pub(super) const PATIENCE: Patience = Patience {
    starting: Duration::from_secs(30),
    closing: Duration::from_secs(60),
    silent: Duration::from_secs(6),
};

const RETRY: Duration = Duration::from_millis(150);

fn read_server_file(file: &Path) -> Option<(u32, u16, String)> {
    let v: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    let pid = v.get("pid")?.as_u64()? as u32;
    let port = v.get("port")?.as_u64()? as u16;
    let token = v.get("token")?.as_str()?.to_string();
    (port > 0 && !token.is_empty() && is_process_alive(pid)).then_some((pid, port, token))
}

/// Looks for a Rebound already there. `patience` is given by a start that wants a window: it waits for the other
/// one to finish opening or closing. `on_closing` runs once, when the wait becomes noticeable.
pub(super) async fn find_running(file: &Path, patience: Option<&Patience>, on_closing: impl Fn()) -> Running {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(1500))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let begun = Instant::now();
    let mut told = false;
    while let Some((_, port, token)) = read_server_file(file) {
        let answer = match client
            .post(format!("http://127.0.0.1:{port}/api/show-window"))
            .header("X-Token", &token)
            .json(&json!({}))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
            _ => None,
        };
        let waited = begun.elapsed();
        let native = answer.as_ref().and_then(|a| a["native"].as_bool()).unwrap_or(false);
        let window = answer.as_ref().and_then(|a| a["window"].as_str()).unwrap_or("").to_string();
        let Some(p) = patience else {
            return match answer {
                Some(_) if native => Running::Shown { port, token },
                Some(_) => Running::WithoutWindow { port, token },
                None => Running::No,
            };
        };
        if native {
            return Running::Shown { port, token };
        }
        match (answer.is_some(), window.as_str()) {
            (true, "none") => return Running::WithoutWindow { port, token },
            (true, "starting") if waited > p.starting => return Running::Shown { port, token },
            (true, "closing") if waited > p.closing => return Running::No,
            (true, "") if waited > p.silent => return Running::WithoutWindow { port, token },
            (false, _) if waited > p.silent => return Running::No,
            _ => {}
        }
        if window == "closing" && !told && waited > Duration::from_secs(1) {
            told = true;
            on_closing();
        }
        tokio::time::sleep(RETRY).await;
    }
    Running::No
}

/// Kept from the check to the moment the new server is written down: two starts at the same time make one Rebound.
pub(super) async fn launch_lock() -> Option<fs::File> {
    tokio::task::spawn_blocking(|| {
        let f = fs::File::create(ui_server_file().with_extension("lock")).ok()?;
        f.lock().ok()?;
        Some(f)
    })
    .await
    .ok()
    .flatten()
}

/// Forgets the server only when it is this process: a Rebound started meanwhile has written its own.
pub fn forget_own_server() {
    let file = ui_server_file();
    let own = fs::read_to_string(&file)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .is_some_and(|v| v["pid"].as_u64() == Some(std::process::id() as u64));
    if own {
        let _ = fs::remove_file(&file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn scratch_file() -> PathBuf {
        std::env::temp_dir().join(format!("rebound-launch-{}.json", random_hex(6)))
    }

    /// A Rebound that gives these answers one after the other, then keeps giving the last one.
    async fn rebound(answers: Vec<Value>) -> PathBuf {
        let n = Arc::new(AtomicUsize::new(0));
        let app = Router::new().fallback(any(move || {
            let (n, answers) = (n.clone(), answers.clone());
            async move { Json(answers[n.fetch_add(1, Ordering::SeqCst).min(answers.len() - 1)].clone()) }
        }));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let file = scratch_file();
        fs::write(&file, json!({ "pid": std::process::id(), "port": port, "token": "t" }).to_string()).unwrap();
        file
    }

    fn short() -> Patience {
        Patience {
            starting: Duration::from_secs(5),
            closing: Duration::from_secs(5),
            silent: Duration::from_millis(400),
        }
    }

    #[tokio::test]
    async fn a_start_during_another_start_waits_for_its_window() {
        let starting = json!({ "ok": true, "native": false, "window": "starting" });
        let file = rebound(vec![starting.clone(), starting, json!({ "ok": true, "native": true, "window": "open" })]).await;
        assert!(matches!(find_running(&file, Some(&short()), || {}).await, Running::Shown { .. }));
    }

    #[tokio::test]
    async fn a_start_during_a_close_waits_then_starts_afresh() {
        let file = rebound(vec![json!({ "ok": true, "native": false, "window": "closing" })]).await;
        let (f2, told) = (file.clone(), Arc::new(AtomicUsize::new(0)));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1600)).await;
            fs::remove_file(f2).unwrap();
        });
        let t = told.clone();
        let begun = Instant::now();
        let got = find_running(&file, Some(&short()), move || { t.fetch_add(1, Ordering::SeqCst); }).await;
        assert_eq!(got, Running::No);
        assert!(begun.elapsed() >= Duration::from_millis(1500), "it did not wait for the other one");
        assert_eq!(told.load(Ordering::SeqCst), 1, "the wait is said once");
    }

    #[tokio::test]
    async fn a_server_without_window_gets_one() {
        for window in ["none", ""] {
            let file = rebound(vec![json!({ "ok": true, "native": false, "window": window })]).await;
            let got = find_running(&file, Some(&short()), || {}).await;
            assert!(matches!(got, Running::WithoutWindow { .. }), "{window:?}: {got:?}");
        }
    }

    #[tokio::test]
    async fn a_dead_or_silent_server_is_replaced() {
        let file = scratch_file();
        assert_eq!(find_running(&file, Some(&short()), || {}).await, Running::No);
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        fs::write(&file, json!({ "pid": std::process::id(), "port": free, "token": "t" }).to_string()).unwrap();
        assert_eq!(find_running(&file, Some(&short()), || {}).await, Running::No);
    }

    #[test]
    fn the_native_start_has_no_way_to_open_a_browser() {
        let src = include_str!("../ui.rs");
        let native = src.split("// Native start:").nth(1).unwrap().split("// Browser start:").next().unwrap();
        assert!(!native.contains("open_app_window"), "a native start opens a browser again");
    }
}
