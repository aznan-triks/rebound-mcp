//! Who is who in the browser: the tabs where rebound-mcp is injected, and no other, each with its site, its
//! browser profile, the account it is signed in with, and the agent and project that work from it.

use super::*;
use std::collections::HashSet;

const PAGE_LIMIT: Duration = Duration::from_secs(2);
const PROJECT_LIMIT: Duration = Duration::from_millis(1200);
const EXTENSION_LIMIT: Duration = Duration::from_millis(2500);
/// How long an account read in a page is kept; one not found yet is looked for again each time.
const ACCOUNT_KEPT: Duration = Duration::from_secs(60);

/// The address in "Google Account: Jo (jo@mail.test)", or the whole label.
fn account_of(label: &str) -> String {
    let mail = label.split(|c: char| c.is_whitespace() || "()<>,;:".contains(c)).find(|w| w.contains('@'));
    mail.unwrap_or(label).trim().to_string()
}

/// Account of a page, asked to the page itself through the session of its script.
async fn account_of_page(state: &UiState, port: u16, tab: &str, session: &str, url: &str) -> String {
    static KNOWN: std::sync::OnceLock<Mutex<HashMap<String, (String, Instant, String)>>> = std::sync::OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    {
        let mut known = known.lock().unwrap();
        known.retain(|_, (_, at, _)| at.elapsed() < ACCOUNT_KEPT);
        if let Some((_, _, account)) = known.get(tab).filter(|(at_url, _, _)| at_url == url) {
            return account.clone();
        }
    }
    let params = json!({ "expression": crate::web_agent_sessions::ACCOUNT_LABEL_JS, "returnByValue": true, "silent": true });
    let asked = tokio::time::timeout(PAGE_LIMIT, ask(state, port, Some(session), "Runtime.evaluate", params)).await;
    let account = match asked {
        Ok(Ok(v)) => account_of(v["result"]["value"].as_str().unwrap_or("")),
        _ => String::new(),
    };
    if !account.is_empty() {
        known.lock().unwrap().insert(tab.to_string(), (url.to_string(), Instant::now(), account.clone()));
    }
    account
}

async fn live_tabs(state: &UiState, port: u16, family: &str, pid: Option<u32>) -> Result<Vec<Value>> {
    let found = ask(state, port, None, "Target.getTargets", json!({})).await?;
    let pages: Vec<Value> = found["targetInfos"].as_array().into_iter().flatten().filter(|i| i["type"] == "page").cloned().collect();
    let injected = state.aistudio.injected_tabs(port);
    // Every open page helps to tell the profiles apart; only the injected ones are given.
    let titles: Vec<(String, String)> =
        pages.iter().map(|p| (text_of(p, "browserContextId").to_string(), text_of(p, "title").to_string())).collect();
    let family = family.to_string();
    let profiles = tokio::task::spawn_blocking(move || crate::web_agent_sessions::page_profiles(port, &family, pid, &titles))
        .await
        .unwrap_or_default();
    let shown = crate::aistudio::shown_tabs();
    let tabs = pages.iter().filter_map(|p| {
        let (id, url) = (text_of(p, "targetId"), text_of(p, "url"));
        let page = injected.iter().find(|t| t.tab == id)?;
        let site = crate::aistudio::bridged_site(url)?;
        let profile = profiles.get(text_of(p, "browserContextId"));
        // Rank of the choice, the last one being the highest; 0 when the tab was not chosen.
        let rank = shown.iter().position(|t| t == id).map_or(0, |n| n + 1);
        Some(async move {
            json!({
                "id": id, "title": p["title"], "url": url, "site": site,
                "context": p["browserContextId"], "profile": profile,
                "account": account_of_page(state, port, id, &page.session, url).await,
                "session": page.agent,
                "shown": rank,
            })
        })
    });
    Ok(futures_util::future::join_all(tabs).await)
}

pub(super) async fn extension_tabs(state: &UiState, client: &str) -> Result<Vec<Value>> {
    let cmd = json!({ "type": "EXT_LIST_TABS", "supportedOnly": true, "injectedOnly": true });
    let found = state.aistudio.send_extension_command(Some(client), cmd, EXTENSION_LIMIT).await?;
    let tabs = found["tabs"].as_array().into_iter().flatten();
    Ok(tabs
        .filter_map(|t| {
            let url = text_of(t, "url");
            let site = crate::aistudio::bridged_site(url)?;
            Some(json!({ "id": t["targetId"], "title": t["title"], "url": url, "site": site, "account": account_of(text_of(t, "account")) }))
        })
        .collect())
}

/// The agents of every running project, as their own server describes them.
async fn agents(state: &UiState) -> Vec<Value> {
    let ask_project = |rec: AdminRecord| async move {
        let asked = tokio::time::timeout(PROJECT_LIMIT, state.call_mcp_admin("dashboard", None, rec.port)).await;
        let Ok(Ok(Some(told))) = asked else { return Vec::new() };
        let project = Path::new(&rec.project).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let sessions = told["sessions"].as_array().into_iter().flatten();
        let mine = sessions.filter(|s| s["calls"].as_u64() > Some(0) || s["active"].as_u64() > Some(0)).map(|s| {
            json!({
                "id": s["id"], "ids": s["ids"], "tabId": s["tabId"], "title": s["title"], "client": s["label"],
                "active": s["active"], "idleSec": s["idleSec"], "project": project, "port": rec.port,
            })
        });
        mine.collect::<Vec<_>>()
    };
    futures_util::future::join_all(state.list_instances().into_iter().map(ask_project)).await.concat()
}

/// `GET /api/browser/tabs`
pub(super) async fn handle_ui_browser_tabs(state: &UiState) -> Response {
    let (browsers, agents) = tokio::join!(browsers(state), agents(state));
    let sites: Vec<Value> = crate::aistudio::BRIDGED_SITES.iter().map(|(name, url)| json!({ "name": name, "url": url })).collect();
    Json(json!({ "ok": true, "browsers": browsers, "agents": agents, "sites": sites })).into_response()
}

async fn browsers(state: &UiState) -> Vec<Value> {
    let mut browsers = Vec::new();
    for b in state.aistudio.list_connected_cdp_browsers() {
        let Some(port) = b["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { continue };
        let pid = b["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
        let (tabs, error) = match live_tabs(state, port, text_of(&b, "family"), pid).await {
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
    browsers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_read_in_the_label_of_the_page() {
        for (label, account) in [
            ("Google Account: Jo Doe (jo@mail.test)", "jo@mail.test"),
            ("Compte Google\u{a0}: Jo Doe (jo@mail.test)", "jo@mail.test"),
            ("jo@mail.test", "jo@mail.test"),
            ("", ""),
        ] {
            assert_eq!(account_of(label), account, "{label}");
        }
    }
}
