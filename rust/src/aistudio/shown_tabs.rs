use super::*;

// ---- The browser tabs the user chose to see and use in rebound-mcp ----
//
// A tab is known by the identifier its browser gives it: it stays the same when the page changes, and is never
// reused. Kept in a file, so that the choice outlives a restart of rebound-mcp.

const KEPT: usize = 100;
static WRITING: Mutex<()> = Mutex::new(());

fn shown_tabs_path() -> PathBuf {
    easy_mcp_home().join("shown-tabs.json")
}

fn read_shown(path: &Path) -> Vec<String> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_shown(path: &Path, tab: &str, on: bool) -> Result<()> {
    let _one_at_a_time = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut tabs = read_shown(path);
    if tabs.iter().any(|t| t == tab) == on {
        return Ok(());
    }
    tabs.retain(|t| t != tab);
    if on {
        tabs.push(tab.to_string());
    }
    let extra = tabs.len().saturating_sub(KEPT);
    tabs.drain(..extra);
    crate::config::write_atomic(path, &serde_json::to_vec(&tabs)?, true)
}

/// The chosen tabs, the last one chosen at the end.
pub(crate) fn shown_tabs() -> Vec<String> {
    read_shown(&shown_tabs_path())
}

pub(crate) fn is_tab_shown(tab: &str) -> bool {
    !tab.is_empty() && shown_tabs().iter().any(|t| t == tab)
}

pub(crate) fn set_tab_shown(tab: &str, on: bool) -> Result<()> {
    anyhow::ensure!(!tab.is_empty(), "No tab given.");
    write_shown(&shown_tabs_path(), tab, on)
}

/// Answers a page or the extension: `on` changes the choice, without it the choice is only read.
pub(crate) fn answer_show_in_rebound(tab: &str, on: Option<bool>) -> Value {
    if let Some(on) = on
        && let Err(e) = set_tab_shown(tab, on)
    {
        return json!({ "ok": false, "error": e.to_string() });
    }
    json!({ "ok": true, "shown": is_tab_shown(tab) })
}

/// The one tab at this address; the title, then the browser, tell two tabs at the same address apart.
fn same_tab(found: &[(String, Value)], url: &str, title: &str, browser: &str) -> Option<String> {
    let mut left: Vec<_> = found.iter().filter(|(_, t)| t["type"] == "page" && t["url"] == url).collect();
    if left.len() > 1 {
        left.retain(|(_, t)| t["title"] == title);
    }
    if left.len() > 1 {
        left.retain(|(family, _)| family.eq_ignore_ascii_case(browser));
    }
    match left.as_slice() {
        [(_, t)] => t["targetId"].as_str().map(str::to_string),
        _ => None,
    }
}

/// A tab where the script of rebound-mcp runs.
#[derive(Debug, Clone)]
pub(crate) struct InjectedTab {
    pub tab: String,
    /// Protocol session of the script, already open.
    pub session: String,
    /// MCP session the page calls its tools with, empty when it called none.
    pub agent: String,
}

impl AiStudioManager {
    /// The tabs of a browser where rebound-mcp really is, whatever else is open.
    pub(crate) fn injected_tabs(&self, port: u16) -> Vec<InjectedTab> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        for slot in map.values() {
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            if st.connected && port == if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port } {
                out.extend(st.injected.iter().map(|(tab, sid)| InjectedTab {
                    tab: tab.clone(),
                    session: sid.clone(),
                    agent: st.page_agents.get(sid).cloned().unwrap_or_default(),
                }));
            }
        }
        out
    }

    /// Chosen by the user, and rebound-mcp is still in it.
    pub(crate) fn may_use_tab(&self, port: u16, tab: &str) -> bool {
        is_tab_shown(tab) && self.injected_tabs(port).iter().any(|t| t.tab == tab)
    }

    /// The extension does not know the browser's identifier of a tab: it is found by its address.
    pub(super) async fn show_extension_tab(&self, msg: &Value) -> Value {
        let text = |k: &str| msg[k].as_str().unwrap_or("").to_string();
        let mut found = Vec::new();
        for b in self.list_connected_cdp_browsers() {
            let Some(port) = b["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { continue };
            let ask = self.send_raw_cdp_command(Some(port), None, "Target.getTargets".into(), json!({}), None, Duration::from_secs(5));
            if let Ok(r) = ask.await {
                let family = b["family"].as_str().unwrap_or("").to_string();
                let injected = self.injected_tabs(port);
                let ours = r["targetInfos"].as_array().into_iter().flatten().filter(|t| injected.iter().any(|i| t["targetId"] == i.tab.as_str()));
                found.extend(ours.map(|t| (family.clone(), t.clone())));
            }
        }
        if self.list_connected_cdp_browsers().is_empty() {
            return json!({ "ok": false, "error": "Link this browser in rebound-mcp first (Integrate > Browser bridge)." });
        }
        match same_tab(&found, &text("url"), &text("title"), &text("browser")) {
            Some(tab) => answer_show_in_rebound(&tab, msg["on"].as_bool()),
            None => json!({ "ok": false, "error": "rebound-mcp is not in this tab, or several tabs look the same: choose it in rebound-mcp, in the Browser tab." }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_is_shown_only_once_chosen_and_the_choice_is_kept() {
        let dir = std::env::temp_dir().join(format!("rebound-shown-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shown-tabs.json");
        assert!(read_shown(&path).is_empty());
        for (tab, on) in [("A", true), ("B", true), ("A", true), ("C", true), ("B", false)] {
            write_shown(&path, tab, on).unwrap();
        }
        assert_eq!(read_shown(&path), ["A", "C"]);
        for i in 0..KEPT {
            write_shown(&path, &format!("T{i}"), true).unwrap();
        }
        assert_eq!(read_shown(&path).len(), KEPT);
        assert!(!read_shown(&path).contains(&"A".to_string()), "the oldest choice goes first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_tabs_at_the_same_address_are_never_mixed_up() {
        let tab = |f: &str, id: &str, title: &str| (f.to_string(), json!({ "type": "page", "targetId": id, "url": "https://a.test/", "title": title }));
        let found = [tab("chrome", "1", "One"), tab("chrome", "2", "Two"), tab("edge", "3", "Two")];
        assert_eq!(same_tab(&found, "https://a.test/", "One", "Chrome").as_deref(), Some("1"));
        assert_eq!(same_tab(&found, "https://a.test/", "Two", "Edge").as_deref(), Some("3"));
        assert_eq!(same_tab(&found, "https://a.test/", "Three", "Chrome"), None);
        assert_eq!(same_tab(&found, "https://b.test/", "One", "Chrome"), None);
    }
}
