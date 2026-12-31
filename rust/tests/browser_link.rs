//! Chrome asks "Allow remote debugging?" for every new connection. The app may stop, restart or update as
//! often as it likes: the browser is asked once. Real program, fake browser (this very file, run as `chromium`).

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use common::{free_port, TempDir};

/// Stops the program without letting it say goodbye, like a crash, an update or a computer that is shut down.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < until, "not seen in {secs} s: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn user_data_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        home.join(r"Chromium\User Data")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Chromium")
    } else {
        home.join(".config/chromium")
    }
}

fn start_app(home: &Path) -> Killed {
    let mut child = Command::new(env!("CARGO_BIN_EXE_easy-mcp"))
        .args(["aistudio", "--browser", "chromium"])
        .env_remove("REBOUND_MCP_HOME")
        .env("EASY_MCP_HOME", home.join("data"))
        .env("LOCALAPPDATA", home)
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = BufReader::new(child.stdout.take().unwrap());
    let app = Killed(child);
    let connected = Arc::new(Mutex::new(false));
    let seen = connected.clone();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if line.starts_with("Connected:") {
                *seen.lock().unwrap() = true;
            }
        }
    });
    wait_until("the app is connected to the browser", 30, || *connected.lock().unwrap());
    app
}

#[test]
fn the_browser_is_asked_once_however_often_the_app_restarts() {
    let dir = TempDir::new("rebound-link");
    let home = &dir.path;
    let log = home.join("browser.log");
    let exe = home.join(if cfg!(target_os = "windows") { "chromium.exe" } else { "chromium" });
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let port = free_port();
    let browser = Killed(
        Command::new(&exe)
            .args(["--exact", "fake_browser", "--ignored", "--nocapture"])
            .env("FAKE_BROWSER_PORT", port.to_string())
            .env("FAKE_BROWSER_LOG", &log)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_until("the fake browser listens", 20, || TcpStream::connect(("127.0.0.1", port)).is_ok());
    let user_data = user_data_dir(home);
    fs::create_dir_all(&user_data).unwrap();
    fs::write(user_data.join("DevToolsActivePort"), format!("{port}\n/devtools/browser/fake")).unwrap();

    let seen = |what: &str| fs::read_to_string(&log).unwrap_or_default().lines().filter(|l| *l == what).count();
    for round in 1..=3 {
        let app = start_app(home);
        assert_eq!(seen("ASKED"), 1, "asked again at start number {round}");
        wait_until("the page is attached", 10, || seen("Target.attachToTarget") >= round);
        drop(app);
    }
    // Nothing of the apps that left stays attached to the pages.
    wait_until("the pages are released", 10, || seen("Target.detachFromTarget") >= 3);

    // The browser closes: the link goes with it.
    let link = home.join("data").join(format!("browser-link-{port}.json"));
    assert!(link.exists());
    drop(browser);
    wait_until("the link ends with the browser", 10, || !link.exists());
}

// ---- Fake browser ----

#[test]
#[ignore = "started by the test above, under the name of a browser"]
fn fake_browser() {
    let port: u16 = std::env::var("FAKE_BROWSER_PORT").unwrap().parse().unwrap();
    let log = PathBuf::from(std::env::var("FAKE_BROWSER_LOG").unwrap());
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    for stream in listener.incoming().map_while(Result::ok) {
        let log = log.clone();
        std::thread::spawn(move || serve(stream, &log));
    }
}

fn note(log: &Path, line: &str) {
    let mut f = fs::OpenOptions::new().create(true).append(true).open(log).unwrap();
    f.write_all(format!("{line}\n").as_bytes()).unwrap();
}

fn serve(mut stream: TcpStream, log: &Path) -> Option<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).ok()?;
        head.push(b[0]);
    }
    if !head.starts_with(b"GET /devtools/browser/fake ") {
        // chrome://inspect/#remote-debugging serves no /json/version.
        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok()?;
        return None;
    }
    note(log, "ASKED");
    stream
        .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n")
        .ok()?;
    loop {
        let cmd: Value = serde_json::from_str(&read_text(&mut stream)?).ok()?;
        let method = cmd["method"].as_str().unwrap_or("");
        note(log, method);
        let result = match method {
            "Target.getTargets" => json!({ "targetInfos": [{
                "targetId": "T", "type": "page", "title": "T", "url": "https://aistudio.google.com/prompts/1"
            }] }),
            "Target.attachToTarget" => {
                let ev = json!({ "method": "Target.attachedToTarget", "params": { "sessionId": "S" } });
                send_text(&mut stream, &ev.to_string())?;
                json!({ "sessionId": "S" })
            }
            "Runtime.evaluate" => json!({ "result": { "type": "boolean", "value": true } }),
            _ => json!({}),
        };
        send_text(&mut stream, &json!({ "id": cmd["id"], "result": result }).to_string())?;
    }
}

fn read_text(stream: &mut TcpStream) -> Option<String> {
    let mut h = [0u8; 2];
    stream.read_exact(&mut h).ok()?;
    let len = match h[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).ok()?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).ok()?;
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    let mut mask = [0u8; 4];
    stream.read_exact(&mut mask).ok()?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    (h[0] & 0x0f == 1).then(|| String::from_utf8_lossy(&payload).into_owned())
}

fn send_text(stream: &mut TcpStream, text: &str) -> Option<()> {
    let bytes = text.as_bytes();
    let mut frame = vec![0x81];
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    stream.write_all(&frame).ok()
}
