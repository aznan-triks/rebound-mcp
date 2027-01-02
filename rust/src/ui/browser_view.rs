//! The "Browser" tab: the pages of the user's own, already open browsers, seen and used from rebound-mcp.
//!
//! - The picture comes from the one connection the browser already approved (`AiStudioManager`): no second
//!   browser, no second "Allow remote debugging?".
//! - Only the tabs the user chose are shown and used (`shown_tabs.rs`); any other one is refused.
//! - Each view has its own protocol session, so nothing it turns on outlives it or touches the agents' sessions.
//! - A browser linked by the extension only gives its list of tabs: the extension may not film a page.

use super::*;
use std::collections::HashSet;
use tokio::sync::mpsc;

const CMD_LIMIT: Duration = Duration::from_secs(8);
/// A page that sends no picture by itself (minimized window) is photographed at this pace.
const STILL_EVERY: Duration = Duration::from_millis(1000);
const FIRST_FRAME_LIMIT: Duration = Duration::from_millis(1500);
/// How soon a page zoomed by its owner (Ctrl +) is clicked at the right place again.
const ZOOM_EVERY: Duration = Duration::from_millis(1000);
const MAX_INPUTS_PER_CALL: usize = 64;
const NOT_CHOSEN: &str = "This tab is not shown in rebound-mcp.";

fn failed(e: impl std::fmt::Display) -> Response {
    Json(json!({ "ok": false, "error": e.to_string() })).into_response()
}

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// `cdp:<port>`: a browser whose pages can be shown.
fn live_port(browser: &str) -> Option<u16> {
    browser.strip_prefix("cdp:")?.parse().ok().filter(|p| *p > 0)
}

async fn ask(state: &UiState, port: u16, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
    state
        .aistudio
        .send_raw_cdp_command(Some(port), session.map(str::to_string), method.to_string(), params, None, CMD_LIMIT)
        .await
}

/// A page a person can look at, not a part of the browser itself.
fn is_viewable(url: &str) -> bool {
    !["devtools://", "chrome-extension://", "chrome-untrusted://"].iter().any(|p| url.starts_with(p))
}

async fn live_tabs(state: &UiState, port: u16) -> Result<Vec<Value>> {
    let found = ask(state, port, None, "Target.getTargets", json!({})).await?;
    let infos = found["targetInfos"].as_array().cloned().unwrap_or_default();
    let shown = crate::aistudio::shown_tabs();
    Ok(infos
        .iter()
        .filter(|i| i["type"] == "page" && is_viewable(i["url"].as_str().unwrap_or("")))
        .map(|i| {
            let url = i["url"].as_str().unwrap_or("");
            json!({
                "id": i["targetId"],
                "title": i["title"],
                "url": url,
                // Rank of the choice, the last one being the highest; 0 when the tab was not chosen.
                "shown": shown.iter().position(|t| i["targetId"] == t.as_str()).map_or(0, |n| n + 1),
                "controlled": crate::aistudio::is_bridged_page(url),
            })
        })
        .collect())
}

async fn extension_tabs(state: &UiState, client: &str) -> Result<Vec<Value>> {
    let cmd = json!({ "type": "EXT_LIST_TABS" });
    let found = state.aistudio.send_extension_command(Some(client), cmd, Duration::from_millis(2500)).await?;
    Ok(found["tabs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|t| {
            let url = t["url"].as_str().unwrap_or("");
            json!({
                "id": t["targetId"],
                "title": t["title"],
                "url": url,
                "controlled": crate::aistudio::is_bridged_page(url),
            })
        })
        .collect())
}

/// `GET /api/browser/tabs`
pub(super) async fn handle_ui_browser_tabs(state: &UiState) -> Response {
    let mut browsers = Vec::new();
    for b in state.aistudio.list_connected_cdp_browsers() {
        let Some(port) = b["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { continue };
        let (tabs, error) = match live_tabs(state, port).await {
            Ok(tabs) => (tabs, String::new()),
            Err(e) => (Vec::new(), e.to_string()),
        };
        browsers.push(json!({
            "id": format!("cdp:{port}"), "name": b["browser"], "family": b["family"],
            "live": true, "tabs": tabs, "error": error,
        }));
    }
    let linked: Vec<(String, HashSet<String>)> = browsers
        .iter()
        .map(|b| {
            let urls = b["tabs"].as_array().map(Vec::as_slice).unwrap_or_default();
            (text_of(b, "family").to_string(), urls.iter().map(|t| text_of(t, "url").to_string()).collect())
        })
        .collect();
    for c in state.aistudio.list_extension_clients() {
        if c["streamConnected"] != true {
            continue;
        }
        let client = text_of(&c, "clientId").to_string();
        let (tabs, error) = match extension_tabs(state, &client).await {
            Ok(tabs) => (tabs, String::new()),
            Err(e) => (Vec::new(), e.to_string()),
        };
        // The same browser, already listed with its picture.
        let twin = linked.iter().any(|(family, urls)| {
            c["family"] == family.as_str() && tabs.iter().all(|t| urls.contains(text_of(t, "url")))
        });
        if !twin {
            browsers.push(json!({
                "id": format!("ext:{client}"), "name": c["browser"], "family": c["family"],
                "live": false, "tabs": tabs, "error": error,
            }));
        }
    }
    Json(json!({ "ok": true, "browsers": browsers })).into_response()
}

/// One page being watched. Dropped with the connection of the window that shows it.
struct LiveView {
    state: UiState,
    port: u16,
    tab: String,
    session: String,
    events: mpsc::UnboundedReceiver<Value>,
    started: bool,
    got_frame: bool,
    ended: bool,
    next_still: tokio::time::Instant,
    zoom: f64,
    zoom_reads: (mpsc::Sender<f64>, mpsc::Receiver<f64>),
    next_zoom: tokio::time::Instant,
}

impl Drop for LiveView {
    fn drop(&mut self) {
        // The browser ends the picture and the focus emulation with the session.
        self.state.aistudio.notify_cdp(self.port, None, "Target.detachFromTarget", json!({ "sessionId": self.session }));
    }
}

fn sse(name: &str, data: Value) -> Event {
    Event::default().event(name).data(data.to_string())
}

impl LiveView {
    async fn next(&mut self) -> Option<Event> {
        if !self.started {
            self.started = true;
            return Some(sse("ready", json!({ "session": self.session })));
        }
        loop {
            if self.ended {
                return None;
            }
            tokio::select! {
                ev = self.events.recv() => {
                    let Some(ev) = ev else {
                        self.ended = true;
                        return Some(sse("gone", json!({})));
                    };
                    if let Some(out) = self.translate(&ev) {
                        return Some(out);
                    }
                }
                Some(zoom) = self.zoom_reads.1.recv() => {
                    if zoom != self.zoom {
                        self.zoom = zoom;
                        return Some(sse("zoom", json!({ "zoom": zoom })));
                    }
                }
                _ = tokio::time::sleep_until(self.next_zoom) => {
                    if !crate::aistudio::is_tab_shown(&self.tab) {
                        self.ended = true;
                        return Some(sse("gone", json!({})));
                    }
                    self.next_zoom = tokio::time::Instant::now() + ZOOM_EVERY;
                    self.read_zoom();
                }
                _ = tokio::time::sleep_until(self.next_still), if !self.got_frame => {
                    self.next_still = tokio::time::Instant::now() + STILL_EVERY;
                    if let Some(out) = self.still().await {
                        return Some(out);
                    }
                }
            }
        }
    }

    fn translate(&mut self, ev: &Value) -> Option<Event> {
        let p = &ev["params"];
        match ev["method"].as_str()? {
            "Page.screencastFrame" => {
                self.got_frame = true;
                let ack = json!({ "sessionId": p["sessionId"] });
                // Sent when the window takes the picture: a slow window slows the browser down, nothing piles up.
                self.state.aistudio.notify_cdp(self.port, Some(&self.session), "Page.screencastFrameAck", ack);
                let m = &p["metadata"];
                Some(sse("frame", json!({
                    "data": p["data"], "width": m["deviceWidth"], "height": m["deviceHeight"], "top": m["offsetTop"],
                })))
            }
            "Page.frameNavigated" if p["frame"]["parentId"].is_null() => Some(sse("page", json!({ "url": p["frame"]["url"] }))),
            "Page.navigatedWithinDocument" => Some(sse("page", json!({ "url": p["url"] }))),
            "Page.javascriptDialogOpening" => Some(sse("dialog", json!({
                "open": true, "kind": p["type"], "message": p["message"], "value": p["defaultPrompt"],
            }))),
            "Page.javascriptDialogClosed" => Some(sse("dialog", json!({ "open": false }))),
            _ => None,
        }
    }

    /// Apart from the pictures: a busy page answers late.
    fn read_zoom(&self) {
        // One reading at a time.
        let Ok(slot) = self.zoom_reads.0.clone().try_reserve_owned() else { return };
        let (state, port, session) = (self.state.clone(), self.port, self.session.clone());
        tokio::spawn(async move {
            if let Ok(m) = ask(&state, port, Some(&session), "Page.getLayoutMetrics", json!({})).await {
                slot.send(zoom_of(&m));
            }
        });
    }

    async fn still(&self) -> Option<Event> {
        let size = ask(&self.state, self.port, Some(&self.session), "Page.getLayoutMetrics", json!({})).await.ok()?;
        let params = json!({ "format": "jpeg", "quality": 70, "optimizeForSpeed": true });
        let shot = ask(&self.state, self.port, Some(&self.session), "Page.captureScreenshot", params).await.ok()?;
        let side = |k: &str| size["cssLayoutViewport"][k].as_f64().unwrap_or(0.0) * zoom_of(&size);
        Some(sse("frame", json!({ "data": shot["data"], "width": side("clientWidth"), "height": side("clientHeight"), "top": 0 })))
    }
}

/// The picture counts in screen points, a click in points of the page: this many screen points for one of the page.
fn zoom_of(metrics: &Value) -> f64 {
    metrics["cssVisualViewport"]["zoom"].as_f64().filter(|z| *z > 0.0).unwrap_or(1.0)
}

fn picture_size(width: Option<f64>, height: Option<f64>) -> Value {
    let side = |v: Option<f64>, default: f64| v.filter(|n| n.is_finite()).unwrap_or(default).clamp(200.0, 2560.0) as u32;
    json!({
        "format": "jpeg", "quality": 75, "everyNthFrame": 1,
        "maxWidth": side(width, 1280.0), "maxHeight": side(height, 800.0),
    })
}

/// `GET /api/browser/live?browser=cdp:<port>&tab=<id>&width=&height=`: the page, picture after picture.
pub(super) async fn handle_ui_browser_live(state: &UiState, query: &HashMap<String, String>) -> Response {
    let browser = query.get("browser").map(String::as_str).unwrap_or("");
    let tab = query.get("tab").map(String::as_str).unwrap_or("");
    let Some(port) = live_port(browser).filter(|_| !tab.is_empty()) else {
        return failed("This tab has no live picture.");
    };
    if !crate::aistudio::is_tab_shown(tab) {
        return failed(NOT_CHOSEN);
    }
    let attached = match ask(state, port, None, "Target.attachToTarget", json!({ "targetId": tab, "flatten": true })).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    let session = text_of(&attached, "sessionId").to_string();
    let Some(events) = state.aistudio.listen_cdp(port, &session) else {
        return failed("The browser is no longer linked.");
    };
    let view = LiveView {
        state: state.clone(),
        port,
        tab: tab.to_string(),
        session: session.clone(),
        events,
        started: false,
        got_frame: false,
        ended: false,
        next_still: tokio::time::Instant::now() + FIRST_FRAME_LIMIT,
        zoom: 1.0,
        zoom_reads: mpsc::channel(1),
        next_zoom: tokio::time::Instant::now(),
    };
    let size = |k: &str| query.get(k).and_then(|v| v.parse::<f64>().ok());
    for (method, params) in [
        ("Page.enable", json!({})),
        // Without it a tab behind another one is never drawn. The browser itself stays as it is.
        ("Emulation.setFocusEmulationEnabled", json!({ "enabled": true })),
        ("Page.startScreencast", picture_size(size("width"), size("height"))),
    ] {
        if let Err(e) = ask(state, port, Some(&session), method, params).await {
            return failed(e);
        }
    }
    let stream = futures_util::stream::unfold(view, |mut view| async move {
        let ev = view.next().await?;
        Some((Ok::<Event, std::convert::Infallible>(ev), view))
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"))
        .into_response()
}

/// What the address bar accepts: a web address, or words to look up. Never `file:`, `javascript:` or a browser page.
pub(super) fn address_to_url(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let local = |h: &str| h == "localhost" || h.starts_with("127.") || h.starts_with("192.168.") || h.starts_with("10.");
    let host = text.split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("");
    let candidate = if text.contains("://") {
        text.to_string()
    } else if !text.contains(char::is_whitespace) && (host.contains('.') || local(host)) {
        format!("{}://{text}", if local(host) { "http" } else { "https" })
    } else {
        return url::Url::parse_with_params("https://www.google.com/search", [("q", text)]).ok().map(String::from);
    };
    let url = url::Url::parse(&candidate).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then(|| url.into())
}

/// One gesture of the user, as the browser expects it. `None`: not a gesture we relay.
pub(super) fn input_command(ev: &Value) -> Option<(&'static str, Value)> {
    let num = |k: &str| ev.get(k).and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(0.0);
    let modifiers = num("modifiers") as u32 & 0xF;
    match text_of(ev, "type") {
        kind @ ("mousePressed" | "mouseReleased" | "mouseMoved" | "mouseWheel") => {
            let button = match text_of(ev, "button") {
                b @ ("left" | "middle" | "right" | "back" | "forward") => b,
                _ => "none",
            };
            let mut p = json!({
                "type": kind, "x": num("x"), "y": num("y"), "modifiers": modifiers, "button": button,
                "buttons": num("buttons") as u32 & 0x1F, "clickCount": (num("clickCount") as u32).min(3),
            });
            if kind == "mouseWheel" {
                p["deltaX"] = json!(num("deltaX"));
                p["deltaY"] = json!(num("deltaY"));
            }
            Some(("Input.dispatchMouseEvent", p))
        }
        kind @ ("keyDown" | "keyUp") => {
            let typed = ev.get("text").and_then(Value::as_str).unwrap_or("");
            let mut p = json!({
                "type": if kind == "keyDown" && typed.is_empty() { "rawKeyDown" } else { kind },
                "key": ev.get("key").and_then(Value::as_str).unwrap_or(""),
                "code": text_of(ev, "code"), "modifiers": modifiers,
                "windowsVirtualKeyCode": num("keyCode") as u32, "autoRepeat": ev["repeat"] == true,
            });
            if kind == "keyDown" && !typed.is_empty() {
                p["text"] = json!(typed);
            }
            Some(("Input.dispatchKeyEvent", p))
        }
        "text" => Some(("Input.insertText", json!({ "text": ev.get("text").and_then(Value::as_str)? }))),
        _ => None,
    }
}

async fn step_in_history(state: &UiState, port: u16, session: &str, step: i64) -> Result<Value> {
    let h = ask(state, port, Some(session), "Page.getNavigationHistory", json!({})).await?;
    let wanted = h["currentIndex"].as_i64().unwrap_or(0) + step;
    let entry = usize::try_from(wanted).ok().and_then(|i| h["entries"].get(i)).map(|e| e["id"].clone());
    match entry {
        Some(id) => ask(state, port, Some(session), "Page.navigateToHistoryEntry", json!({ "entryId": id })).await,
        None => Ok(json!({})),
    }
}

/// Opens a page beside `beside`, so that it lands in the same browser profile.
async fn open_beside(state: &UiState, port: u16, beside: &str, url: &str) -> Result<Value> {
    if beside.is_empty() {
        return ask(state, port, None, "Target.createTarget", json!({ "url": url })).await;
    }
    let info = ask(state, port, None, "Target.getTargetInfo", json!({ "targetId": beside })).await?;
    let params = json!({ "url": url, "browserContextId": info["targetInfo"]["browserContextId"] });
    if let Ok(v) = ask(state, port, None, "Target.createTarget", params).await {
        return Ok(v);
    }
    // An everyday browser refuses its own profile here; a page opened by its neighbour stays in it.
    let attached = ask(state, port, None, "Target.attachToTarget", json!({ "targetId": beside, "flatten": true })).await?;
    let session = text_of(&attached, "sessionId").to_string();
    let click = json!({
        "expression": crate::web_agent_sessions::js_open_sibling_tab_script(url, true),
        "returnByValue": true, "userGesture": true,
    });
    let done = ask(state, port, Some(&session), "Runtime.evaluate", click).await;
    state.aistudio.notify_cdp(port, None, "Target.detachFromTarget", json!({ "sessionId": session }));
    done.map(|_| json!({}))
}

async fn act_on_live(state: &UiState, port: u16, body: &Value) -> Result<Value> {
    let (tab, session) = (text_of(body, "tab"), text_of(body, "session"));
    let on_page = |method: &'static str, params: Value| ask(state, port, Some(session), method, params);
    let op = text_of(body, "op");
    anyhow::ensure!(matches!(op, "show" | "hide" | "open") || crate::aistudio::is_tab_shown(tab), NOT_CHOSEN);
    match op {
        "show" | "hide" => crate::aistudio::set_tab_shown(tab, op == "show").map(|_| json!({})),
        "input" => {
            let events = body["events"].as_array().map(Vec::as_slice).unwrap_or_default();
            // In order, without waiting: a page that shows a dialog answers a click only once it is closed.
            for (method, params) in events.iter().take(MAX_INPUTS_PER_CALL).filter_map(input_command) {
                state.aistudio.notify_cdp(port, Some(session), method, params);
            }
            Ok(json!({}))
        }
        "size" => on_page("Page.startScreencast", picture_size(body["width"].as_f64(), body["height"].as_f64())).await,
        "navigate" => {
            let url = address_to_url(text_of(body, "url")).ok_or_else(|| anyhow::anyhow!("This address cannot be opened."))?;
            let r = on_page("Page.navigate", json!({ "url": url })).await?;
            match text_of(&r, "errorText") {
                "" => Ok(json!({ "url": url })),
                e => Err(anyhow::anyhow!("{e}")),
            }
        }
        "back" => step_in_history(state, port, session, -1).await,
        "forward" => step_in_history(state, port, session, 1).await,
        "reload" => on_page("Page.reload", json!({})).await,
        "dialog" => {
            let answer = json!({ "accept": body["accept"] == true, "promptText": text_of(body, "value") });
            on_page("Page.handleJavaScriptDialog", answer).await
        }
        "open" => {
            let url = address_to_url(text_of(body, "url")).ok_or_else(|| anyhow::anyhow!("This address cannot be opened."))?;
            open_beside(state, port, tab, &url).await
        }
        "close" => ask(state, port, None, "Target.closeTarget", json!({ "targetId": tab })).await,
        "focus" => {
            // Asked for by the user: the one case where the browser may come to the front.
            state.aistudio.notify_cdp(port, None, "Target.activateTarget", json!({ "targetId": tab }));
            state.aistudio.focus_window(None, None, Some(port)).await
        }
        _ => Err(anyhow::anyhow!("Unknown browser action.")),
    }
}

async fn act_on_extension(state: &UiState, client: &str, body: &Value) -> Result<Value> {
    let tab = text_of(body, "tab");
    let cmd = match text_of(body, "op") {
        "focus" => json!({ "type": "EXT_FOCUS_TAB", "targetId": tab }),
        "close" => json!({ "type": "EXT_CLOSE_TAB", "targetId": tab }),
        "open" => {
            let url = address_to_url(text_of(body, "url")).ok_or_else(|| anyhow::anyhow!("This address cannot be opened."))?;
            json!({ "type": "EXT_OPEN_TAB", "url": url, "parentTargetId": tab, "active": false })
        }
        _ => return Err(anyhow::anyhow!("This browser is linked by the extension: no live picture.")),
    };
    state.aistudio.send_extension_command(Some(client), cmd, CMD_LIMIT).await
}

/// `POST /api/browser/act`
pub(super) async fn handle_ui_browser_act(state: &UiState, body: &[u8]) -> Response {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let browser = text_of(&body, "browser");
    let done = match (live_port(browser), browser.strip_prefix("ext:")) {
        (Some(port), _) => act_on_live(state, port, &body).await,
        (None, Some(client)) => act_on_extension(state, client, &body).await,
        (None, None) => Err(anyhow::anyhow!("Unknown browser.")),
    };
    match done {
        Ok(result) => Json(json!({ "ok": true, "result": result })).into_response(),
        Err(e) => failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_bar_opens_web_pages_only() {
        for (typed, url) in [
            ("example.com", "https://example.com/"),
            ("https://a.b/c?d=e", "https://a.b/c?d=e"),
            ("localhost:5173/app", "http://localhost:5173/app"),
            ("127.0.0.1:8080", "http://127.0.0.1:8080/"),
            ("two words", "https://www.google.com/search?q=two+words"),
            ("javascript:alert(1)", "https://www.google.com/search?q=javascript%3Aalert%281%29"),
        ] {
            assert_eq!(address_to_url(typed).as_deref(), Some(url), "{typed}");
        }
        for refused in ["", "  ", "file:///C:/Windows/win.ini", "chrome://settings", "ftp://a.b/c"] {
            assert_eq!(address_to_url(refused), None, "{refused}");
        }
    }

    #[test]
    fn only_known_gestures_are_relayed() {
        let (method, p) = input_command(&json!({ "type": "keyDown", "key": "a", "text": "a", "keyCode": 65 })).unwrap();
        assert_eq!((method, &p["type"], &p["text"]), ("Input.dispatchKeyEvent", &json!("keyDown"), &json!("a")));
        let (_, p) = input_command(&json!({ "type": "keyDown", "key": "Enter", "keyCode": 13 })).unwrap();
        assert_eq!(p["type"], "rawKeyDown");
        let (_, p) = input_command(&json!({ "type": "mousePressed", "x": 4, "y": 5, "button": "evil", "clickCount": 99 })).unwrap();
        assert_eq!((&p["button"], &p["clickCount"]), (&json!("none"), &json!(3)));
        assert!(input_command(&json!({ "type": "Runtime.evaluate" })).is_none());
        assert!(input_command(&json!({})).is_none());
    }
}
