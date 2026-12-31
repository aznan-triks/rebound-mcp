//! Agents' tabs in the browser profile the user chose, instead of the one of the calling chat.
//! The name comes from the settings (`agentTabsProfile`) or from the call (`profile`), never from here.
use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};

use super::*;
use crate::aistudio::{browser_data_dir_of, browser_data_dirs, discover_installed_browsers, endpoint_matches_browser};
use crate::focus_guard::{guard_for, Whose};

const SETTING: &str = "agentTabsProfile";
/// A profile that was closed opens a whole window first.
const OPENING: Duration = Duration::from_secs(15);

/// A profile of a connected browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Profile {
    pub browser: usize,
    pub folder: String,
    pub name: String,
}

/// These chats work through a connector set up in one account: their workers stay with it.
fn needs_connector(site: WebSurfaceKind) -> bool {
    matches!(site, WebSurfaceKind::GeminiWeb | WebSurfaceKind::ClaudeWeb | WebSurfaceKind::ChatGpt)
}

fn choose(asked: Option<&str>, setting: Option<&str>, child: WebSurfaceKind) -> Option<String> {
    let named = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    named(asked).or_else(|| named(setting).filter(|_| !needs_connector(child)))
}

/// Profile wanted for this child, `None` = beside the calling chat.
pub(super) fn wanted(args: &Value, child: WebSurfaceKind) -> Option<String> {
    let cfg = crate::config::load_config();
    choose(args["profile"].as_str(), cfg.get(SETTING).and_then(Value::as_str), child)
}

/// Whether this call may open somewhere else than beside the chat.
pub(super) fn may_choose(args: &Value) -> bool {
    wanted(args, WebSurfaceKind::AiStudio).is_some()
}

/// `(folder, name)` of each profile of a browser, from its `Local State` file.
fn read_profiles(local_state: &str) -> Vec<(String, String)> {
    let state: Value = serde_json::from_str(local_state).unwrap_or_default();
    let Some(known) = state["profile"]["info_cache"].as_object() else { return Vec::new() };
    known.iter().map(|(folder, p)| (folder.clone(), p["name"].as_str().unwrap_or(folder).trim().to_string())).collect()
}

fn profiles_in(data_dir: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(data_dir.join("Local State")).map(|s| read_profiles(&s)).unwrap_or_default()
}

/// Names the user can choose from in the settings.
pub fn profile_names() -> Vec<String> {
    let names: BTreeSet<String> =
        browser_data_dirs().iter().flat_map(|d| profiles_in(d)).map(|(_, name)| name).filter(|n| !n.is_empty()).collect();
    names.into_iter().collect()
}

/// The profile named `wanted` (its name, or its folder). `parent`: browser of the calling chat, which wins.
pub(super) fn find(eps: &[CdpEndpoint], wanted: &str, parent: Option<usize>) -> Result<Profile> {
    let known: Vec<_> = eps.iter().map(|ep| browser_data_dir_of(ep).map(|d| profiles_in(&d)).unwrap_or_default()).collect();
    pick(&known, wanted, parent)
}

fn pick(known: &[Vec<(String, String)>], wanted: &str, parent: Option<usize>) -> Result<Profile> {
    let same = |a: &str| a.to_lowercase() == wanted.to_lowercase();
    let all = |by_folder: bool| -> Vec<Profile> {
        let each = known.iter().enumerate().flat_map(|(browser, list)| list.iter().map(move |p| (browser, p)));
        each.filter(|(_, (folder, name))| same(if by_folder { folder } else { name }))
            .map(|(browser, (folder, name))| Profile { browser, folder: folder.clone(), name: name.clone() })
            .collect()
    };
    let mut hits = all(false);
    if hits.is_empty() {
        hits = all(true);
    }
    if hits.iter().any(|p| Some(p.browser) == parent) {
        hits.retain(|p| Some(p.browser) == parent);
    }
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => {
            let names: BTreeSet<&str> = known.iter().flatten().map(|(_, n)| n.as_str()).collect();
            bail!(
                "No connected browser has a profile named '{wanted}' (profiles found: {}). Nothing was opened. Do not open the tab in another profile: tell the user.",
                if names.is_empty() { "none".to_string() } else { names.into_iter().collect::<Vec<_>>().join(", ") }
            )
        }
        n => bail!(
            "{n} profiles are named '{wanted}'. Nothing was opened. Pass browser=, or the folder of the profile ({}).",
            hits.iter().map(|p| p.folder.as_str()).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// Only the extension is connected: it opens tabs in its own profile, never in another.
pub(super) fn refuse_extension_only(profile: &str) -> anyhow::Error {
    anyhow!(
        "The tab was asked for in the browser profile '{profile}'. Only the browser extension is connected, and it opens tabs in its own profile alone: nothing was opened. Ask the user to link the browser in rebound-mcp (Integrate > Browser bridge), do not open the tab in another profile."
    )
}

/// Profile -> `browserContextId`, for one run of a browser (its socket address changes with each start).
fn contexts() -> &'static Mutex<HashMap<String, String>> {
    static SEEN: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}

fn context_key(ep: &CdpEndpoint, folder: &str) -> String {
    format!("{}{}|{}", ep.port, ep.ws_path, folder.to_lowercase())
}

pub(super) fn known_context(ep: &CdpEndpoint, folder: &str) -> Option<String> {
    contexts().lock().unwrap().get(&context_key(ep, folder)).cloned()
}

/// Opens `url` in the profile: behind one of its open pages when there is one, else by asking the
/// running browser (`ask`) for a page of ours that no other tab can be mistaken for.
pub(super) async fn open(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    folder: &str,
    url: &str,
    step_timeout: Duration,
    ask: impl FnOnce(&str) -> Result<()>,
) -> Result<(String, String, String)> {
    let tabs = list_page_tabs(cdp, ep, step_timeout).await?;
    let before: HashSet<String> = tabs.iter().map(|t| t.target_id.clone()).collect();
    if let Some(ctx) = known_context(ep, folder) {
        let here = tabs.iter().filter(|t| t.browser_context_id == ctx && t.url.starts_with("http"));
        if let Some(page) = here.max_by_key(|t| t.surface.is_some()) {
            if let Some(child) = open_behind_page(cdp, ep, page, &before, url, step_timeout).await {
                return Ok((child.target_id, child.browser_context_id, "profile_anchor_background".into()));
            }
        }
    }

    let mark = format!("rebound-{:016x}", rand::random::<u64>());
    ask(&format!("data:text/html,{mark}"))?;
    let started = Instant::now();
    let tab = loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let now = list_page_tabs(cdp, ep, step_timeout).await?;
        if let Some(t) = now.into_iter().find(|t| !before.contains(&t.target_id) && t.url.contains(&mark)) {
            break t;
        }
        if started.elapsed() > OPENING {
            bail!("The browser did not open the profile '{folder}' within {} s.", OPENING.as_secs());
        }
    };
    if !tab.browser_context_id.is_empty() {
        contexts().lock().unwrap().insert(context_key(ep, folder), tab.browser_context_id.clone());
    }
    let sent = async {
        let sid = attach_tab(cdp, &tab.target_id, step_timeout, false).await?;
        let gone = replace_our_page(cdp, &sid, &mark, url, step_timeout).await;
        detach_tab(cdp, &sid).await;
        gone
    }
    .await;
    if let Err(e) = sent {
        let _ = cdp.send_cmd(None, "Target.closeTarget", json!({ "targetId": tab.target_id }), Duration::from_secs(2)).await;
        return Err(e.context(format!("The tab opened in the profile '{folder}' could not load {url}")));
    }
    Ok((tab.target_id, tab.browser_context_id, "profile_launch".into()))
}

/// Loads `url` in place of our page, once ours is really there: asked sooner, the browser may drop it
/// and leave the tab empty.
async fn replace_our_page(cdp: &mut CdpClient, sid: &str, mark: &str, url: &str, step_timeout: Duration) -> Result<()> {
    let ours = json!({ "expression": "location.href + ' ' + document.readyState", "returnByValue": true });
    let started = Instant::now();
    loop {
        let seen = cdp.send_cmd(Some(sid), "Runtime.evaluate", ours.clone(), step_timeout).await?;
        if seen["result"]["value"].as_str().is_some_and(|s| s.contains(mark) && s.ends_with("complete")) {
            break;
        }
        if started.elapsed() > OPENING {
            bail!("the new tab did not become ready");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let went = cdp.send_cmd(Some(sid), "Page.navigate", json!({ "url": url }), step_timeout.max(OPENING)).await?;
    match went["errorText"].as_str() {
        Some(why) if !why.is_empty() => bail!("{why}"),
        _ => Ok(()),
    }
}

/// Asks the browser that is already running to show `page` in one of its profiles. The user's
/// window stays in front.
pub(super) fn ask_browser(ep: &CdpEndpoint, folder: &str, page: &str) -> Result<()> {
    let running = ep.pid.and_then(crate::platform::process_exe_for_pid);
    let installed = || discover_installed_browsers().into_iter().find(|b| endpoint_matches_browser(ep, &b.id)).map(|b| b.path.into());
    let exe: PathBuf = running.or_else(installed).with_context(|| format!("The program of {} was not found", ep.browser))?;
    let mut cmd = Command::new(&exe);
    // The browser recognises its running copy by this folder, written the way it was started with.
    if let Some(dir) = browser_data_dir_of(ep) {
        if crate::platform::discover_chromium_custom_user_data_dirs().iter().any(|(_, d)| *d == dir) {
            cmd.arg(format!("--user-data-dir={}", dir.display()));
        }
    }
    guard_for(ep.pid.filter(|p| *p > 0).map_or(Whose::AnyBrowser, Whose::Pid), Duration::from_secs(8));
    let mut asked = cmd
        .arg(format!("--profile-directory={folder}"))
        .arg(page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Failed to start {}", exe.display()))?;
    std::thread::spawn(move || asked.wait()); // it hands over to the running browser and ends
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: &str = r#"{"profile":{"info_cache":{"Default":{"name":"Home"},"Profile 6":{"name":"Work"},"Profile 29":{"name":" Agents "}}}}"#;

    #[test]
    fn the_setting_moves_agents_but_not_the_workers_of_a_connector() {
        let site = WebSurfaceKind::AiStudio;
        assert_eq!(choose(None, None, site), None);
        assert_eq!(choose(None, Some("  "), site), None);
        assert_eq!(choose(None, Some("Agents"), site).as_deref(), Some("Agents"));
        assert_eq!(choose(Some("Work"), Some("Agents"), site).as_deref(), Some("Work"));
        for chat in [WebSurfaceKind::GeminiWeb, WebSurfaceKind::ClaudeWeb, WebSurfaceKind::ChatGpt] {
            assert_eq!(choose(None, Some("Agents"), chat), None);
            assert_eq!(choose(Some("Agents"), None, chat).as_deref(), Some("Agents"), "asked for by name");
        }
    }

    #[test]
    fn a_profile_is_found_by_its_name_or_its_folder() {
        let known = [read_profiles(STATE)];
        let got = pick(&known, "agents", None).unwrap();
        assert_eq!((got.folder.as_str(), got.name.as_str(), got.browser), ("Profile 29", "Agents", 0));
        assert_eq!(pick(&known, "Profile 6", None).unwrap().name, "Work");
        let err = pick(&known, "Agent", None).unwrap_err().to_string();
        assert!(err.contains("Nothing was opened") && err.contains("Agents, Home, Work"), "{err}");
        assert!(read_profiles("not json").is_empty());
    }

    #[test]
    fn two_profiles_of_the_same_name_are_never_guessed() {
        let known = [read_profiles(STATE), read_profiles(STATE)];
        assert!(pick(&known, "Agents", None).unwrap_err().to_string().contains("2 profiles"));
        assert_eq!(pick(&known, "Agents", Some(1)).unwrap().browser, 1, "the browser of the chat wins");
    }
}
