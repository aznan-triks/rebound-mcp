use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::aistudio::normalize_browser_family;
use crate::aistudio::ws::{
    base64_encode, probe_ui_ext_clients, send_ui_ext_command, CdpSessionClient as CdpClient,
};
use crate::aistudio::{discover_cdp_endpoints, probe_http_cdp_port, CdpEndpoint};
use crate::config::RulesConfig;
use crate::security::resolve_browser_upload_paths;

#[derive(Debug, Clone)]
pub struct BrowserUploadOptions {
    pub action: String, // "upload" | "list_tabs"
    pub paths: Vec<String>,
    pub target_id: Option<String>,
    pub browser: Option<String>,
    pub browser_context_id: Option<String>,
    pub account_prefix: Option<String>,
    pub url_contains: Option<String>,
    pub title: Option<String>,
    pub selector: Option<String>,
    pub trigger_selector: Option<String>,
    pub trigger_text: Option<String>,
    pub cdp_port: Option<u16>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub struct BrowserUploadResult {
    pub tab_title: String,
    pub tab_url: String,
    pub target_id: String,
    pub browser_context_id: String,
    pub browser: String,
    pub mode: String,
    pub uploaded_rel_paths: Vec<String>,
    pub cdp_port: u16,
}

#[derive(Debug, Clone)]
pub struct CdpTabInfo {
    pub target_id: String,
    pub browser_context_id: String,
    pub browser: String,
    pub cdp_port: u16,
    pub title: String,
    pub url: String,
    pub account_prefix: String,
    pub account_label: String,
    pub visible: Option<bool>,
    pub has_focus: Option<bool>,
}

pub fn is_read_only_browser_upload_action(action: &str) -> bool {
    matches!(
        action.trim().to_ascii_lowercase().as_str(),
        "list_tabs" | "list"
    )
}

pub fn normalize_account_prefix_filter(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("/u/") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(format!("/u/{digits}"));
        }
    } else if let Some(rest) = s.strip_prefix("u/") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(format!("/u/{digits}"));
        }
    } else if s.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("/u/{s}"));
    }
    None
}

use crate::web_agent_sessions::extract_google_account_prefix as extract_url_account_prefix;

fn browser_matches_filter(tab_browser: &str, filter: &str) -> bool {
    let fq = filter.trim().to_ascii_lowercase();
    if fq.is_empty() || fq == "auto" {
        return true;
    }
    let tb = tab_browser.trim().to_ascii_lowercase();
    if tb.contains(&fq) {
        return true;
    }
    let fam_f = normalize_browser_family(&fq);
    let fam_t = normalize_browser_family(&tb);
    !fam_f.is_empty() && fam_f != "auto" && fam_f == fam_t
}

fn account_prefix_matches(tab_url: &str, tab_acct: &str, filter: &str) -> bool {
    let want = match normalize_account_prefix_filter(filter) {
        Some(w) => w,
        None => return tab_url.to_ascii_lowercase().contains(&filter.to_ascii_lowercase()),
    };
    let actual = if !tab_acct.is_empty() {
        tab_acct.to_ascii_lowercase()
    } else {
        extract_url_account_prefix(tab_url)
    };
    if want == "/u/0" {
        // A site without account numbers says nothing about the account.
        actual == "/u/0"
            || (actual.is_empty()
                && url::Url::parse(tab_url)
                    .ok()
                    .and_then(|u| u.host_str().map(|h| h == "google.com" || h.ends_with(".google.com")))
                    .unwrap_or(false))
    } else {
        actual == want
    }
}

pub fn parse_browser_upload_options(args: &Value) -> Result<BrowserUploadOptions> {
    let raw_action = args
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("upload")
        .to_ascii_lowercase();
    let action = match raw_action.as_str() {
        "upload" => "upload".to_string(),
        "list_tabs" | "list" => "list_tabs".to_string(),
        other => bail!("Invalid browser_upload action '{other}' (expected: upload, list_tabs)"),
    };

    let mut paths: Vec<String> = Vec::new();
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    paths.push(t.to_string());
                }
            }
        }
    } else if let Some(single) = args.get("path").and_then(|v| v.as_str()) {
        let t = single.trim();
        if !t.is_empty() {
            paths.push(t.to_string());
        }
    }
    if action == "upload" && paths.is_empty() {
        bail!("Missing 'paths': provide at least one project-relative file path to upload (or pass action='list_tabs' to inspect open tabs first)");
    }

    let opt_str = |k: &str| -> Option<String> {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };

    let cdp_port = args
        .get("cdp_port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p > 0);

    let timeout_ms = args
        .get("timeout_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(5000)
        .clamp(500, 12_000);

    Ok(BrowserUploadOptions {
        action,
        paths,
        target_id: opt_str("target_id"),
        browser: opt_str("browser"),
        browser_context_id: opt_str("browser_context_id"),
        account_prefix: opt_str("account_prefix"),
        url_contains: opt_str("url_contains"),
        title: opt_str("title"),
        selector: opt_str("selector"),
        trigger_selector: opt_str("trigger_selector"),
        trigger_text: opt_str("trigger_text"),
        cdp_port,
        timeout_ms,
    })
}

fn is_internal_browser_url(u: &str) -> bool {
    let low = u.to_ascii_lowercase();
    low.starts_with("devtools://")
        || low.starts_with("chrome-extension://")
        || low.starts_with("chrome://")
        || low.starts_with("edge://")
        || low.starts_with("brave://")
        || low == "about:blank"
}

fn format_tab_summary_line(t: &CdpTabInfo) -> String {
    let mut meta = Vec::new();
    if !t.browser.is_empty() {
        meta.push(format!("browser={}", t.browser));
    }
    if t.cdp_port > 0 {
        meta.push(format!("cdp_port={}", t.cdp_port));
    }
    if !t.browser_context_id.is_empty() {
        meta.push(format!("browser_context_id={}", t.browser_context_id));
    }
    if !t.account_prefix.is_empty() {
        meta.push(format!("account={}", t.account_prefix));
    }
    if !t.account_label.is_empty() {
        meta.push(format!("profile=\"{}\"", t.account_label));
    }
    if t.has_focus == Some(true) {
        meta.push("FOCUSED".to_string());
    } else if t.visible == Some(true) {
        meta.push("visible".to_string());
    }
    meta.push(format!("target_id={}", t.target_id));
    format!("  - \"{}\" ({}) [{}]", t.title, t.url, meta.join(", "))
}

/// Filters tabs across all discovered browsers/profiles using every supplied criterion.
pub fn filter_matching_tabs<'a>(
    tabs: &'a [CdpTabInfo],
    opts: &BrowserUploadOptions,
) -> Vec<&'a CdpTabInfo> {
    let url_q = opts.url_contains.as_deref().map(|s| s.to_ascii_lowercase());
    let title_q = opts.title.as_deref().map(|s| s.to_ascii_lowercase());
    let has_any_filter = opts.target_id.is_some()
        || opts.browser.is_some()
        || opts.browser_context_id.is_some()
        || opts.account_prefix.is_some()
        || url_q.is_some()
        || title_q.is_some();

    tabs.iter()
        .filter(|t| {
            if !has_any_filter && is_internal_browser_url(&t.url) {
                return false;
            }
            if let Some(tid) = opts.target_id.as_deref() {
                if t.target_id != tid {
                    return false;
                }
            }
            if let Some(port) = opts.cdp_port {
                if t.cdp_port > 0 && t.cdp_port != port {
                    return false;
                }
            }
            if let Some(ref b) = opts.browser {
                if !browser_matches_filter(&t.browser, b) {
                    return false;
                }
            }
            if let Some(ref ctx) = opts.browser_context_id {
                if t.browser_context_id != *ctx {
                    return false;
                }
            }
            if let Some(ref acct) = opts.account_prefix {
                if !account_prefix_matches(&t.url, &t.account_prefix, acct) {
                    return false;
                }
            }
            if let Some(ref uq) = url_q {
                if !t.url.to_ascii_lowercase().contains(uq) {
                    return false;
                }
            }
            if let Some(ref tq) = title_q {
                if !t.title.to_ascii_lowercase().contains(tq) {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// Strictly selects a SINGLE matching tab. Fails closed whenever 0 or >1 tabs match
/// (even when `url_contains` or `title` was provided!) so files are NEVER uploaded into
/// the wrong browser, wrong Chrome profile, or the user's currently active tab on the same site.
pub fn select_matching_tab_strict<'a>(
    tabs: &'a [CdpTabInfo],
    opts: &BrowserUploadOptions,
) -> Result<&'a CdpTabInfo> {
    let matches = filter_matching_tabs(tabs, opts);

    if matches.is_empty() {
        let listed: Vec<String> = tabs
            .iter()
            .filter(|t| !is_internal_browser_url(&t.url))
            .take(15)
            .map(format_tab_summary_line)
            .collect();
        let avail = if listed.is_empty() {
            "  (no open page tabs)".to_string()
        } else {
            listed.join("\n")
        };
        bail!(
            "No browser tab matched filters (target_id={:?}, browser={:?}, browser_context_id={:?}, account_prefix={:?}, url_contains={:?}, title={:?}). Call browser_upload(action='list_tabs') to inspect open tabs. Open tabs:\n{avail}",
            opts.target_id.as_deref().unwrap_or(""),
            opts.browser.as_deref().unwrap_or(""),
            opts.browser_context_id.as_deref().unwrap_or(""),
            opts.account_prefix.as_deref().unwrap_or(""),
            opts.url_contains.as_deref().unwrap_or(""),
            opts.title.as_deref().unwrap_or("")
        );
    }

    if matches.len() > 1 {
        let listed: Vec<String> = matches
            .iter()
            .take(15)
            .map(|t| format_tab_summary_line(t))
            .collect();
        bail!(
            "Refused ambiguous browser_upload: {} tabs matched your filters across active browsers/profiles. To prevent uploading into the wrong browser/profile or the user's active tab, re-call browser_upload with the exact 'target_id' (or narrow with 'browser', 'cdp_port', 'browser_context_id', 'account_prefix', or 'title'):\n{}",
            matches.len(),
            listed.join("\n")
        );
    }

    Ok(matches[0])
}

/// Backward-compatible wrapper used by unit tests. Enforces the same strict fail-closed rule.
#[cfg(test)]
pub fn select_matching_tab<'a>(
    tabs: &'a [CdpTabInfo],
    url_contains: Option<&str>,
    title: Option<&str>,
) -> Result<&'a CdpTabInfo> {
    let opts = BrowserUploadOptions {
        action: "upload".into(),
        paths: Vec::new(),
        target_id: None,
        browser: None,
        browser_context_id: None,
        account_prefix: None,
        url_contains: url_contains.map(String::from),
        title: title.map(String::from),
        selector: None,
        trigger_selector: None,
        trigger_text: None,
        cdp_port: None,
        timeout_ms: 5000,
    };
    select_matching_tab_strict(tabs, &opts)
}

fn build_deep_query_helper_js() -> &'static str {
    r#"
function __reboundDeepQueryAll(selector) {
  const out = [];
  function searchRoot(root) {
    if (!root) return;
    try {
      const hits = root.querySelectorAll(selector);
      for (const h of hits) out.push(h);
    } catch (e) {}
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of all) {
      if (el.shadowRoot) searchRoot(el.shadowRoot);
      if (el.tagName === 'IFRAME') {
        try {
          if (el.contentDocument) searchRoot(el.contentDocument);
        } catch (e) {}
      }
    }
  }
  searchRoot(document);
  return out;
}
function __reboundDeepQuery(selector, preferFileInput) {
  if (preferFileInput) {
    const all = __reboundDeepQueryAll(selector).filter(el => {
      if (!el || !el.tagName) return false;
      if (el.tagName.toLowerCase() === 'input' && (el.getAttribute('type') || '').toLowerCase() === 'file') {
        return !el.hasAttribute('webkitdirectory') && !el.hasAttribute('capture');
      }
      return true;
    });
    if (all.length) {
      all.sort((a, b) => {
        const sa = (a.multiple ? 10 : 0) + (!a.accept || a.accept === '*' || a.accept.includes('*/*') ? 5 : 0);
        const sb = (b.multiple ? 10 : 0) + (!b.accept || b.accept === '*' || b.accept.includes('*/*') ? 5 : 0);
        return sb - sa;
      });
      return all[0];
    }
  }
  function searchRoot(root) {
    if (!root) return null;
    try {
      const direct = root.querySelector(selector);
      if (direct) return direct;
    } catch (e) {}
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of all) {
      if (el.shadowRoot) {
        const hit = searchRoot(el.shadowRoot);
        if (hit) return hit;
      }
      if (el.tagName === 'IFRAME') {
        try {
          if (el.contentDocument) {
            const hit = searchRoot(el.contentDocument);
            if (hit) return hit;
          }
        } catch (e) {}
      }
    }
    return null;
  }
  return searchRoot(document);
}
function __reboundDeepFindByText(needle) {
  const q = String(needle || '').trim().toLowerCase();
  if (!q) return null;
  function searchRoot(root) {
    if (!root) return null;
    const candidates = root.querySelectorAll
      ? root.querySelectorAll('button, [role="button"], label, a, input[type="button"], input[type="submit"], [tabindex]')
      : [];
    for (const el of candidates) {
      const txt = (el.innerText || el.textContent || '').trim().toLowerCase();
      const aria = (el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('title') || '') || '').trim().toLowerCase();
      if ((txt && txt.includes(q)) || (aria && aria.includes(q))) {
        return el;
      }
    }
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of all) {
      if (el.shadowRoot) {
        const hit = searchRoot(el.shadowRoot);
        if (hit) return hit;
      }
      if (el.tagName === 'IFRAME') {
        try {
          if (el.contentDocument) {
            const hit = searchRoot(el.contentDocument);
            if (hit) return hit;
          }
        } catch (e) {}
      }
    }
    return null;
  }
  return searchRoot(document);
}
"#
}

fn js_tab_identity_probe() -> &'static str {
    r#"(function() {
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  let accountLabel = '';
  const acctNodes = Array.from(document.querySelectorAll(
    'a[aria-label*="Google" i], button[aria-label*="Google" i], button[aria-label*="Account" i], button[aria-label*="Compte" i], [data-testid="user-menu-button"]'
  ));
  for (const el of acctNodes) {
    const lbl = norm(el.getAttribute('aria-label') || el.innerText);
    if (/@/.test(lbl)) { accountLabel = lbl.slice(0, 120); break; }
  }
  return {
    accountLabel,
    visible: document.visibilityState === 'visible',
    hasFocus: typeof document.hasFocus === 'function' ? document.hasFocus() : false
  };
})()"#
}

async fn resolve_cdp_endpoints(explicit_port: Option<u16>) -> Result<Vec<CdpEndpoint>> {
    if let Some(port) = explicit_port {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(800))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        if let Some(ep) = probe_http_cdp_port(&client, port, "Explicit CDP").await {
            return Ok(vec![ep]);
        }
        // Fallback: check if DevToolsActivePort matches this explicit port.
        let eps: Vec<CdpEndpoint> = discover_cdp_endpoints(Some(port))
            .await
            .into_iter()
            .filter(|e| e.port == port)
            .collect();
        if !eps.is_empty() {
            return Ok(eps);
        }
        bail!("No Chromium CDP endpoint responded on 127.0.0.1:{port}");
    }

    let eps = discover_cdp_endpoints(None).await;
    if eps.is_empty() {
        bail!(
            "No Chromium CDP endpoint found. Enable chrome://inspect/#remote-debugging (or launch Chromium with --remote-debugging-port=9222) and retry."
        );
    }
    Ok(eps)
}

async fn list_page_tabs(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    timeout: Duration,
) -> Result<Vec<CdpTabInfo>> {
    let res = cdp.send_cmd(None, "Target.getTargets", json!({}), timeout).await?;
    let mut tabs = Vec::new();
    if let Some(arr) = res.get("targetInfos").and_then(|v| v.as_array()) {
        for t in arr {
            if t.get("type").and_then(|v| v.as_str()) != Some("page") {
                continue;
            }
            let target_id = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if target_id.is_empty() {
                continue;
            }
            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let account_prefix = extract_url_account_prefix(&url);
            tabs.push(CdpTabInfo {
                target_id,
                browser_context_id: t
                    .get("browserContextId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                browser: ep.browser.clone(),
                cdp_port: ep.port,
                title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                url,
                account_prefix,
                account_label: String::new(),
                visible: None,
                has_focus: None,
            });
        }
    }
    Ok(tabs)
}

async fn probe_tab_identity(
    cdp: &mut CdpClient,
    tab: &mut CdpTabInfo,
    timeout: Duration,
) {
    let step_to = timeout.min(Duration::from_millis(1200));
    let Ok(attach) = cdp
        .send_cmd(
            None,
            "Target.attachToTarget",
            json!({ "targetId": tab.target_id, "flatten": true }),
            step_to,
        )
        .await
    else {
        return;
    };
    let Some(sid) = attach
        .get("sessionId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    if let Ok(val) = cdp.eval_json(sid, js_tab_identity_probe(), step_to).await {
        if let Some(lbl) = val.get("accountLabel").and_then(|v| v.as_str()) {
            tab.account_label = lbl.to_string();
        }
        tab.visible = val.get("visible").and_then(|v| v.as_bool());
        tab.has_focus = val.get("hasFocus").and_then(|v| v.as_bool());
    }
    let _ = cdp
        .send_cmd(
            None,
            "Target.detachFromTarget",
            json!({ "sessionId": sid }),
            Duration::from_millis(800),
        )
        .await;
}

async fn upload_via_file_chooser(
    cdp: &mut CdpClient,
    session_id: &str,
    trigger_selector: Option<&str>,
    trigger_text: Option<&str>,
    abs_files: &[String],
    timeout: Duration,
) -> Result<String> {
    let cmd_timeout = Duration::from_secs(4);
    cdp.send_cmd(
        Some(session_id),
        "Page.setInterceptFileChooserDialog",
        json!({ "enabled": true }),
        cmd_timeout,
    )
    .await
    .context("Failed to enable CDP Page.setInterceptFileChooserDialog")?;

    let helper = build_deep_query_helper_js();
    let click_expr = if let Some(sel) = trigger_selector {
        let sel_js = serde_json::to_string(sel)?;
        format!(
            "(() => {{ {helper} const el = __reboundDeepQuery({sel_js}, false); if (!el) return {{ found: false }}; el.click(); return {{ found: true, tag: el.tagName || '' }}; }})()"
        )
    } else if let Some(txt) = trigger_text {
        let txt_js = serde_json::to_string(txt)?;
        format!(
            "(() => {{ {helper} const el = __reboundDeepFindByText({txt_js}); if (!el) return {{ found: false }}; el.click(); return {{ found: true, tag: el.tagName || '' }}; }})()"
        )
    } else {
        let _ = cdp
            .send_cmd(
                Some(session_id),
                "Page.setInterceptFileChooserDialog",
                json!({ "enabled": false }),
                Duration::from_secs(2),
            )
            .await;
        bail!("Dynamic file chooser upload requires 'trigger_selector', 'trigger_text', or a clickable 'selector'");
    };

    let eval_and_ev = cdp
        .send_cmd_and_wait_event(
            Some(session_id),
            "Runtime.evaluate",
            json!({
                "expression": click_expr,
                "userGesture": true,
                "returnByValue": true,
                "awaitPromise": false,
            }),
            session_id,
            "Page.fileChooserOpened",
            cmd_timeout,
            timeout,
        )
        .await;

    let mut outcome: Result<String> = (|| async {
        let (eval_val, chooser_ev) = eval_and_ev?;
        if let Some(exc) = eval_val.get("exceptionDetails") {
            bail!("Trigger click JS threw exception: {exc}");
        }
        let found = eval_val
            .pointer("/result/value/found")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !found {
            bail!(
                "Trigger element not found on page (trigger_selector={:?}, trigger_text={:?})",
                trigger_selector.unwrap_or(""),
                trigger_text.unwrap_or("")
            );
        }

        let backend_node_id = chooser_ev
            .pointer("/params/backendNodeId")
            .and_then(|v| v.as_i64())
            .filter(|&id| id > 0)
            .context("CDP Page.fileChooserOpened did not include a valid backendNodeId")?;
        let chooser_mode = chooser_ev
            .pointer("/params/mode")
            .and_then(|v| v.as_str())
            .unwrap_or("selectSingle");
        if chooser_mode == "selectSingle" && abs_files.len() > 1 {
            bail!(
                "Target file chooser only accepts a single file (mode=selectSingle), but {} files were provided",
                abs_files.len()
            );
        }

        cdp.send_cmd(
            Some(session_id),
            "DOM.setFileInputFiles",
            json!({
                "backendNodeId": backend_node_id,
                "files": abs_files,
            }),
            cmd_timeout,
        )
        .await?;

        Ok(format!("dynamic-file-chooser ({chooser_mode})"))
    })()
    .await;

    // Always restore normal file chooser behavior before leaving the tab.
    let _ = cdp
        .send_cmd(
            Some(session_id),
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": false }),
            Duration::from_secs(2),
        )
        .await;

    if let Err(e) = &mut outcome {
        // Preserve original error without masking it.
        let _ = e;
    }
    outcome
}

async fn upload_static_input(
    cdp: &mut CdpClient,
    session_id: &str,
    object_id: &str,
    abs_files: &[String],
) -> Result<String> {
    let cmd_timeout = Duration::from_secs(4);
    let desc = cdp
        .send_cmd(
            Some(session_id),
            "DOM.describeNode",
            json!({ "objectId": object_id }),
            cmd_timeout,
        )
        .await?;
    let backend_node_id = desc
        .pointer("/node/backendNodeId")
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0)
        .context("CDP DOM.describeNode returned no backendNodeId for <input type=file>")?;

    cdp.send_cmd(
        Some(session_id),
        "DOM.setFileInputFiles",
        json!({
            "backendNodeId": backend_node_id,
            "files": abs_files,
        }),
        cmd_timeout,
    )
    .await?;

    Ok("static-input".to_string())
}

async fn execute_upload_on_tab(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    tab: &CdpTabInfo,
    opts: &BrowserUploadOptions,
    resolved: &[(String, String)],
    remaining: Duration,
) -> Result<BrowserUploadResult> {
    let cmd_timeout = remaining.min(Duration::from_secs(4));
    let attach = cdp
        .send_cmd(
            None,
            "Target.attachToTarget",
            json!({ "targetId": tab.target_id, "flatten": true }),
            cmd_timeout,
        )
        .await?;
    let session_id = attach
        .get("sessionId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .context("CDP Target.attachToTarget returned no sessionId")?
        .to_string();

    let abs_files: Vec<String> = resolved.iter().map(|(_, abs)| abs.clone()).collect();
    let rel_files: Vec<String> = resolved.iter().map(|(rel, _)| rel.clone()).collect();

    let upload_res: Result<String> = async {
        cdp.send_cmd(Some(&session_id), "DOM.enable", json!({}), cmd_timeout)
            .await?;
        cdp.send_cmd(Some(&session_id), "Page.enable", json!({}), cmd_timeout)
            .await?;

        let wait_timeout = Duration::from_millis(opts.timeout_ms).min(remaining);

        // Explicit dynamic trigger mode (e.g. Google Colab, Google Drive, React/Angular dropzones)
        if opts.trigger_selector.is_some() || opts.trigger_text.is_some() {
            return upload_via_file_chooser(
                cdp,
                &session_id,
                opts.trigger_selector.as_deref(),
                opts.trigger_text.as_deref(),
                &abs_files,
                wait_timeout,
            )
            .await;
        }

        // Inspect target element (either explicit `selector` or default `input[type="file"]`)
        let is_default_selector = opts.selector.is_none();
        let target_selector = opts.selector.as_deref().unwrap_or("input[type=\"file\"]");
        let sel_js = serde_json::to_string(target_selector)?;
        let helper = build_deep_query_helper_js();
        let prefer_file = if is_default_selector { "true" } else { "false" };

        let inspect_expr = format!(
            "(() => {{ {helper} const el = __reboundDeepQuery({sel_js}, {prefer_file}); if (!el) return {{ found: false }}; const tag = (el.tagName || '').toLowerCase(); const typ = (el.getAttribute && el.getAttribute('type') || '').toLowerCase(); return {{ found: true, isFileInput: tag === 'input' && typ === 'file', tag, typ }}; }})()"
        );
        let inspect = cdp
            .send_cmd(
                Some(&session_id),
                "Runtime.evaluate",
                json!({ "expression": inspect_expr, "returnByValue": true }),
                cmd_timeout,
            )
            .await?;

        let found = inspect
            .pointer("/result/value/found")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_file_input = inspect
            .pointer("/result/value/isFileInput")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if !found {
            if opts.selector.is_some() {
                bail!("No element matched selector '{target_selector}' on tab \"{}\"", tab.title);
            }
            bail!(
                "No static <input type=\"file\"> found on tab \"{}\" ({}). For dynamic upload buttons (like Google Colab or Drive), pass 'trigger_selector' or 'trigger_text' to intercept the file chooser in the background.",
                tab.title,
                tab.url
            );
        }

        if !is_file_input {
            // Caller passed a clickable element in `selector`: seamlessly use dynamic file chooser interception.
            return upload_via_file_chooser(
                cdp,
                &session_id,
                Some(target_selector),
                None,
                &abs_files,
                wait_timeout,
            )
            .await;
        }

        // Static <input type="file"> -> resolve RemoteObject -> backendNodeId -> DOM.setFileInputFiles
        let find_obj_expr = format!("(() => {{ {helper} return __reboundDeepQuery({sel_js}, {prefer_file}); }})()");
        let obj_res = cdp
            .send_cmd(
                Some(&session_id),
                "Runtime.evaluate",
                json!({ "expression": find_obj_expr, "returnByValue": false }),
                cmd_timeout,
            )
            .await?;
        let object_id = obj_res
            .pointer("/result/objectId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .context("Failed to obtain CDP objectId for <input type=file>")?;

        upload_static_input(cdp, &session_id, object_id, &abs_files).await
    }
    .await;

    let _ = cdp
        .send_cmd(
            None,
            "Target.detachFromTarget",
            json!({ "sessionId": session_id }),
            Duration::from_secs(2),
        )
        .await;

    let mode = upload_res?;
    Ok(BrowserUploadResult {
        tab_title: tab.title.clone(),
        tab_url: tab.url.clone(),
        target_id: tab.target_id.clone(),
        browser_context_id: tab.browser_context_id.clone(),
        browser: ep.browser.clone(),
        mode,
        uploaded_rel_paths: rel_files,
        cdp_port: ep.port,
    })
}

#[cfg(test)]
pub async fn execute_browser_upload_on_endpoint(
    ep: &CdpEndpoint,
    opts: &BrowserUploadOptions,
    resolved: &[(String, String)],
    remaining: Duration,
) -> Result<BrowserUploadResult> {
    let cmd_timeout = remaining.min(Duration::from_secs(4));
    let mut cdp = CdpClient::connect_for_endpoint(ep).await?;

    let tabs = list_page_tabs(&mut cdp, ep, cmd_timeout).await?;
    let tab = match select_matching_tab_strict(&tabs, opts) {
        Ok(t) => t.clone(),
        Err(e) => {
            cdp.close().await;
            return Err(e);
        }
    };
    let res = execute_upload_on_tab(&mut cdp, ep, &tab, opts, resolved, remaining).await;
    cdp.close().await;
    res
}

struct ConnectedUploadBrowser {
    ep: CdpEndpoint,
    cdp: CdpClient,
    tabs: Vec<CdpTabInfo>,
}

async fn connect_all_upload_endpoints(
    endpoints: &[CdpEndpoint],
    step_timeout: Duration,
) -> Result<Vec<ConnectedUploadBrowser>> {
    let mut connected = Vec::new();
    let mut last_err: Option<anyhow::Error> = None;
    for ep in endpoints {
        match CdpClient::connect_for_endpoint(ep).await {
            Ok(mut c) => match list_page_tabs(&mut c, ep, step_timeout).await {
                Ok(tabs) => connected.push(ConnectedUploadBrowser {
                    ep: ep.clone(),
                    cdp: c,
                    tabs,
                }),
                Err(e) => {
                    c.close().await;
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    if connected.is_empty() {
        return Err(last_err
            .unwrap_or_else(|| anyhow!("Failed to connect to any Chromium CDP endpoint.")));
    }
    Ok(connected)
}

async fn close_all_upload_browsers(mut browsers: Vec<ConnectedUploadBrowser>) {
    for b in browsers.drain(..) {
        b.cdp.close().await;
    }
}

fn mime_for_upload_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

fn ext_client_id_from_target(target_id: &str) -> Option<String> {
    let rest = target_id.strip_prefix("ext:")?;
    let (cid, _) = rest.split_once(':')?;
    if cid.is_empty() { None } else { Some(cid.to_string()) }
}

fn not_reached(endpoints: &[CdpEndpoint], browsers: &[ConnectedUploadBrowser]) -> Vec<String> {
    endpoints
        .iter()
        .filter(|ep| !browsers.iter().any(|b| b.ep.port == ep.port))
        .map(|ep| format!("{} (port {})", ep.browser, ep.port))
        .collect()
}

fn refuse_if_unseen(unseen: &[String]) -> Result<()> {
    if !unseen.is_empty() {
        bail!(
            "Cannot tell whether the same page is also open in {}: nothing was sent. Call browser_upload(action='list_tabs') and pass the exact target_id.",
            unseen.join(", ")
        );
    }
    Ok(())
}

fn upload_dedup_key(t: &CdpTabInfo) -> (String, String) {
    (
        normalize_browser_family(&t.browser),
        t.url.trim().split('#').next().unwrap_or("").trim_end_matches('/').to_ascii_lowercase(),
    )
}

/// Matching tabs the extension did not list, and the browsers that could not be asked (one that
/// has the extension is already covered by it).
async fn tabs_outside_extension(
    ext_tabs: &[CdpTabInfo],
    ext_families: &std::collections::HashSet<String>,
    opts: &BrowserUploadOptions,
    step_timeout: Duration,
) -> (Vec<CdpTabInfo>, Vec<String>) {
    let mut endpoints = resolve_cdp_endpoints(None).await.unwrap_or_default();
    if let Some(bf) = opts.browser.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")) {
        endpoints.retain(|ep| browser_matches_filter(&ep.browser, bf));
    }
    if endpoints.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let browsers = connect_all_upload_endpoints(&endpoints, step_timeout).await.unwrap_or_default();
    endpoints.retain(|ep| !ext_families.contains(&normalize_browser_family(&ep.browser)));
    let unreachable = not_reached(&endpoints, &browsers);
    let mut ext_keys: Vec<(String, String)> = ext_tabs.iter().map(upload_dedup_key).collect();
    let mut tabs = Vec::new();
    for b in &browsers {
        tabs.extend(filter_matching_tabs(&b.tabs, opts).into_iter().filter(|t| !already_listed(&mut ext_keys, t)).cloned());
    }
    close_all_upload_browsers(browsers).await;
    (tabs, unreachable)
    }

/// Each extension tab hides one CDP tab, not every tab of the same address (another profile).
fn already_listed(ext_keys: &mut Vec<(String, String)>, tab: &CdpTabInfo) -> bool {
    let key = upload_dedup_key(tab);
    let found = ext_keys.iter().position(|k| *k == key);
    if let Some(i) = found {
        ext_keys.swap_remove(i);
    }
    found.is_some()
}

async fn try_execute_browser_upload_via_extension(
    opts: &BrowserUploadOptions,
    resolved: &[(String, String)],
    remaining: Duration,
) -> Option<Result<String>> {
    // Explicit CDP port or dynamic file-chooser trigger clicks stay on CDP when needed.
    if opts.cdp_port.is_some() || opts.trigger_selector.is_some() || opts.trigger_text.is_some() {
        return None;
    }
    let explicit_ext_tid = opts
        .target_id
        .as_deref()
        .is_some_and(|t| t.starts_with("ext:"));
    if opts.target_id.is_some() && !explicit_ext_tid {
        return None;
    }
    let live_clients = probe_ui_ext_clients().await?;
    let target_cid_filter = opts
        .target_id
        .as_deref()
        .and_then(ext_client_id_from_target);
    let step_timeout = remaining.min(Duration::from_secs(5)).max(Duration::from_secs(1));

    let mut matched_clients: Vec<(String, String)> = Vec::new();
    for c in &live_clients {
        let cid = c.get("clientId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let browser = c.get("browser").and_then(|v| v.as_str()).unwrap_or("Chrome").to_string();
        if cid.is_empty() {
            continue;
        }
        if let Some(ref want_cid) = target_cid_filter {
            if cid != *want_cid {
                continue;
            }
        }
        if let Some(ref bf) = opts.browser {
            if !browser_matches_filter(&browser, bf) {
                continue;
            }
        }
        matched_clients.push((cid, browser));
    }
    if matched_clients.is_empty() {
        return if explicit_ext_tid {
            Some(Err(anyhow!("Target extension client is no longer connected.")))
        } else {
            None
        };
    }

    let mut flat_tabs: Vec<CdpTabInfo> = Vec::new();
    let mut tab_client: Vec<String> = Vec::new();
    let mut silent_clients: Vec<String> = Vec::new();
    let mut scanned: Vec<Value> = Vec::new();
    for (cid, browser) in &matched_clients {
        let list_res = match send_ui_ext_command(
            Some(cid),
            json!({ "type": "EXT_LIST_TABS", "supportedOnly": false }),
            step_timeout,
        )
        .await
        {
            Ok(v) => v,
            Err(_) => {
                silent_clients.push(browser.clone());
                continue;
            }
        };
        let tabs_arr = list_res
            .get("tabs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        scanned.push(json!({
            "browser": browser,
            "clientId": cid,
            "transport": "extension",
            "pageCount": tabs_arr.len(),
        }));
        for t in tabs_arr {
            let tid = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if tid.is_empty() || url.is_empty() {
                continue;
            }
            let account_prefix = extract_url_account_prefix(&url);
            flat_tabs.push(CdpTabInfo {
                target_id: tid,
                browser_context_id: t
                    .get("browserContextId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                browser: t
                    .get("browser")
                    .and_then(|v| v.as_str())
                    .unwrap_or(browser.as_str())
                    .to_string(),
                cdp_port: 0,
                title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                url,
                account_prefix,
                account_label: String::new(),
                visible: None,
                has_focus: t.get("active").and_then(|v| v.as_bool()),
            });
            tab_client.push(cid.clone());
        }
    }
    if scanned.is_empty() {
        return None;
    }

    if opts.action == "list_tabs" {
        let matched_indices: Vec<usize> = flat_tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                if opts.target_id.is_none()
                    && opts.url_contains.is_none()
                    && opts.title.is_none()
                    && is_internal_browser_url(&t.url)
                {
                    return false;
                }
                if let Some(ref tid) = opts.target_id {
                    if t.target_id != *tid {
                        return false;
                    }
                }
                if let Some(ref b) = opts.browser {
                    if !browser_matches_filter(&t.browser, b) {
                        return false;
                    }
                }
                if let Some(ref ctx) = opts.browser_context_id {
                    if t.browser_context_id != *ctx {
                        return false;
                    }
                }
                if let Some(ref acct) = opts.account_prefix {
                    if !account_prefix_matches(&t.url, &t.account_prefix, acct) {
                        return false;
                    }
                }
                if let Some(ref uq) = opts.url_contains {
                    if !t.url.to_ascii_lowercase().contains(&uq.to_ascii_lowercase()) {
                        return false;
                    }
                }
                if let Some(ref tq) = opts.title {
                    if !t.title.to_ascii_lowercase().contains(&tq.to_ascii_lowercase()) {
                        return false;
                    }
                }
                true
            })
            .map(|(i, _)| i)
            .collect();

        for &idx in matched_indices.iter().take(12) {
            let cid = &tab_client[idx];
            let tid = flat_tabs[idx].target_id.clone();
            if let Ok(info) = send_ui_ext_command(
                Some(cid),
                json!({ "type": "EXT_PROBE_TAB", "targetId": tid, "needles": [] }),
                step_timeout.min(Duration::from_millis(1500)),
            )
            .await
            {
                if let Some(lbl) = info.get("accountLabel").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    flat_tabs[idx].account_label = lbl.to_string();
                }
                if let Some(v) = info.get("visible").and_then(|v| v.as_bool()) {
                    flat_tabs[idx].visible = Some(v);
                }
                if let Some(f) = info.get("hasFocus").and_then(|v| v.as_bool()) {
                    flat_tabs[idx].has_focus = Some(f);
                }
            }
        }

        let mut tabs_json: Vec<Value> = matched_indices
            .iter()
            .map(|&idx| {
                let t = &flat_tabs[idx];
                json!({
                    "targetId": t.target_id,
                    "browser": t.browser,
                    "cdpPort": 0,
                    "transport": "extension",
                    "browserContextId": t.browser_context_id,
                    "accountPrefix": t.account_prefix,
                    "accountLabel": t.account_label,
                    "visible": t.visible,
                    "hasFocus": t.has_focus,
                    "title": t.title,
                    "url": t.url,
                })
            })
            .collect();
        let mut combined_scanned = scanned;
        let mut transport_label = "extension";
        if !explicit_ext_tid {
            if let Ok(mut cdp_eps) = resolve_cdp_endpoints(None).await {
                if let Some(bf) = opts
                    .browser
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
                {
                    cdp_eps.retain(|ep| browser_matches_filter(&ep.browser, bf));
                }
                if !cdp_eps.is_empty() {
                    if let Ok(mut cdp_browsers) = connect_all_upload_endpoints(&cdp_eps, step_timeout).await {
                        let mut ext_keys: Vec<(String, String)> = flat_tabs.iter().map(upload_dedup_key).collect();
                        let mut cdp_added = false;
                        for b in cdp_browsers.iter_mut() {
                            combined_scanned.push(json!({
                                "browser": b.ep.browser,
                                "cdpPort": b.ep.port,
                                "transport": "cdp",
                                "pageCount": b.tabs.len(),
                            }));
                            for t in b.tabs.iter_mut() {
                                if opts.target_id.is_none()
                                    && opts.url_contains.is_none()
                                    && opts.title.is_none()
                                    && is_internal_browser_url(&t.url)
                                {
                                    continue;
                                }
                                if let Some(ref b_f) = opts.browser {
                                    if !browser_matches_filter(&t.browser, b_f) {
                                        continue;
                                    }
                                }
                                if let Some(ref ctx) = opts.browser_context_id {
                                    if t.browser_context_id != *ctx {
                                        continue;
                                    }
                                }
                                if let Some(ref acct) = opts.account_prefix {
                                    if !account_prefix_matches(&t.url, &t.account_prefix, acct) {
                                        continue;
                                    }
                                }
                                if let Some(ref uq) = opts.url_contains {
                                    if !t.url.to_ascii_lowercase().contains(&uq.to_ascii_lowercase()) {
                                        continue;
                                    }
                                }
                                if let Some(ref tq) = opts.title {
                                    if !t.title.to_ascii_lowercase().contains(&tq.to_ascii_lowercase()) {
                                        continue;
                                    }
                                }
                                if already_listed(&mut ext_keys, t) {
                                                                    continue;
                                                                }
                                cdp_added = true;
                                tabs_json.push(json!({
                                    "targetId": t.target_id,
                                    "browser": t.browser,
                                    "cdpPort": t.cdp_port,
                                    "transport": "cdp",
                                    "browserContextId": t.browser_context_id,
                                    "accountPrefix": t.account_prefix,
                                    "accountLabel": t.account_label,
                                    "visible": t.visible,
                                    "hasFocus": t.has_focus,
                                    "title": t.title,
                                    "url": t.url,
                                }));
                            }
                        }
                        if cdp_added {
                            transport_label = "hybrid";
                        }
                        for b in cdp_browsers {
                            b.cdp.close().await;
                        }
                    }
                }
            }
        }
        return Some(Ok(serde_json::to_string_pretty(&json!({
            "ok": true,
            "action": "list_tabs",
            "transport": transport_label,
            "browsersScanned": combined_scanned,
            "count": tabs_json.len(),
            "tabs": tabs_json,
            "hint": "Pass the exact target_id when calling browser_upload so files are never sent to the wrong browser or profile."
        })).unwrap_or_default()));
    }

    // The app takes messages of 16 MiB at most and base64 adds a third (larger files go through CDP).
    const MAX_EXT_UPLOAD_BYTES: u64 = 11 * 1024 * 1024;
    let mut total_bytes: u64 = 0;
    let mut payload_files: Vec<Value> = Vec::with_capacity(resolved.len());
    let mut rel_paths: Vec<String> = Vec::with_capacity(resolved.len());
    for (rel, abs) in resolved {
        let Ok(meta) = std::fs::metadata(abs) else {
            return Some(Err(anyhow!("File not found for upload: {rel}")));
        };
        total_bytes += meta.len();
        if total_bytes > MAX_EXT_UPLOAD_BYTES {
            return if explicit_ext_tid {
                Some(Err(anyhow!("The files exceed the 11 MB limit of an upload through the extension (at '{rel}'): nothing was sent.")))
            } else {
                None
            };
        }
        let Ok(bytes) = std::fs::read(abs) else {
            return Some(Err(anyhow!("Failed to read file for upload: {rel}")));
        };
        let fname = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file.bin")
            .to_string();
        payload_files.push(json!({
            "filename": fname,
            "mimeType": mime_for_upload_path(rel),
            "dataBase64": base64_encode(&bytes),
        }));
        rel_paths.push(rel.clone());
    }

    if !explicit_ext_tid {
        if filter_matching_tabs(&flat_tabs, opts).is_empty() {
            return None;
        }
        // The same page may be open in a browser the extension does not see: count its tabs too.
        let known: std::collections::HashSet<String> =
            matched_clients.iter().map(|(_, b)| normalize_browser_family(b)).collect();
        let mut unseen: Vec<String> =
            silent_clients.iter().map(|b| format!("{b} (extension not answering)")).collect();
        let (tabs, unreachable) = tabs_outside_extension(&flat_tabs, &known, opts, step_timeout).await;
        flat_tabs.extend(tabs);
        unseen.extend(unreachable);
        if let Err(e) = refuse_if_unseen(&unseen) {
            return Some(Err(e));
        }
    }
    let picked_tab = match select_matching_tab_strict(&flat_tabs, opts) {
        Ok(t) => t.clone(),
        Err(e) => return Some(Err(e)),
    };
    let Some(picked_idx) = flat_tabs.iter().position(|t| t.target_id == picked_tab.target_id) else {
        return Some(Err(anyhow!("Matched extension tab disappeared before upload")));
    };
    let cid = &tab_client[picked_idx];
    let upload_res = send_ui_ext_command(
        Some(cid),
        json!({
            "type": "EXT_UPLOAD_FILES",
            "targetId": picked_tab.target_id,
            "selector": opts.selector.as_deref().unwrap_or(""),
            "files": payload_files,
        }),
        remaining.min(Duration::from_secs(15)).max(Duration::from_secs(2)),
    )
    .await;
    match upload_res {
        Ok(val) => {
            let mode = val
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("extension_file_input");
            Some(Ok(format!(
                "Uploaded {} file(s) in background via browser extension ({mode}, browser {}, target_id={}, browser_context_id={}) — zero CDP, zero approval modal, user mouse & focus untouched.\nTab: \"{}\" ({})\nFiles: {}",
                rel_paths.len(),
                picked_tab.browser,
                picked_tab.target_id,
                picked_tab.browser_context_id,
                picked_tab.title,
                picked_tab.url,
                rel_paths.join(", ")
            )))
        }
        // Perhaps already attached: another way could attach the files twice.
        Err(e) if explicit_ext_tid || crate::aistudio::is_unknown_outcome(&e) => Some(Err(e)),
        Err(_) => None,
    }
}

pub async fn execute_browser_upload(
    args: &Value,
    project_root: &Path,
    rules: &RulesConfig,
    skip_jail: bool,
    remaining: Duration,
) -> Result<String> {
    let opts = parse_browser_upload_options(args)?;

    // Security check BEFORE touching any browser or CDP socket (for uploads).
    let resolved = if opts.action == "upload" {
        resolve_browser_upload_paths(project_root, rules, &opts.paths, skip_jail)?
    } else {
        Vec::new()
    };

    // Extension-first real-time transport (zero DevToolsActivePort, zero approval prompts).
    if let Some(ext_outcome) = try_execute_browser_upload_via_extension(&opts, &resolved, remaining).await {
        return ext_outcome;
    }

    let step_timeout = remaining.min(Duration::from_secs(4)).max(Duration::from_secs(1));
    let mut endpoints = resolve_cdp_endpoints(opts.cdp_port).await?;
    if let Some(bf) = opts
        .browser
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        let filtered: Vec<CdpEndpoint> = endpoints
            .iter()
            .filter(|ep| browser_matches_filter(&ep.browser, bf))
            .cloned()
            .collect();
        if filtered.is_empty() {
            let avail: Vec<String> = endpoints
                .iter()
                .map(|ep| format!("{} (port {})", ep.browser, ep.port))
                .collect();
            bail!(
                "No running CDP browser matched browser='{bf}' (available: {}). Refusing to fall back to another browser.",
                if avail.is_empty() { "none".to_string() } else { avail.join(", ") }
            );
        }
        endpoints = filtered;
    }
    let mut browsers = connect_all_upload_endpoints(&endpoints, step_timeout).await?;
    if opts.action != "list_tabs" && opts.target_id.is_none() && opts.cdp_port.is_none() {
        if let Err(e) = refuse_if_unseen(&not_reached(&endpoints, &browsers)) {
            close_all_upload_browsers(browsers).await;
            return Err(e);
        }
    }

    let result: Result<String> = async {
        // Flatten tabs across ALL open Chromium browsers & profiles so cross-browser ambiguity is ALWAYS caught.
        let mut flat_tabs: Vec<CdpTabInfo> = Vec::new();
        let mut tab_owner: Vec<(usize, usize)> = Vec::new(); // (browser_idx, tab_idx)
        for (b_idx, b) in browsers.iter().enumerate() {
            for (t_idx, t) in b.tabs.iter().enumerate() {
                flat_tabs.push(t.clone());
                tab_owner.push((b_idx, t_idx));
            }
        }

        if opts.action == "list_tabs" {
            let matched_indices: Vec<usize> = flat_tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    if opts.target_id.is_none()
                        && opts.url_contains.is_none()
                        && opts.title.is_none()
                        && is_internal_browser_url(&t.url)
                    {
                        return false;
                    }
                    if let Some(ref tid) = opts.target_id {
                        if t.target_id != *tid {
                            return false;
                        }
                    }
                    if let Some(port) = opts.cdp_port {
                        if t.cdp_port > 0 && t.cdp_port != port {
                            return false;
                        }
                    }
                    if let Some(ref b) = opts.browser {
                        if !browser_matches_filter(&t.browser, b) {
                            return false;
                        }
                    }
                    if let Some(ref ctx) = opts.browser_context_id {
                        if t.browser_context_id != *ctx {
                            return false;
                        }
                    }
                    if let Some(ref acct) = opts.account_prefix {
                        if !account_prefix_matches(&t.url, &t.account_prefix, acct) {
                            return false;
                        }
                    }
                    if let Some(ref uq) = opts.url_contains {
                        if !t.url.to_ascii_lowercase().contains(&uq.to_ascii_lowercase()) {
                            return false;
                        }
                    }
                    if let Some(ref tq) = opts.title {
                        if !t.title.to_ascii_lowercase().contains(&tq.to_ascii_lowercase()) {
                            return false;
                        }
                    }
                    true
                })
                .map(|(i, _)| i)
                .collect();

            // Enrich up to 12 matched tabs with profile/account email & focus state for clear disambiguation.
            for &idx in matched_indices.iter().take(12) {
                let (b_idx, _) = tab_owner[idx];
                probe_tab_identity(&mut browsers[b_idx].cdp, &mut flat_tabs[idx], step_timeout).await;
            }

            let tabs_json: Vec<Value> = matched_indices
                .iter()
                .map(|&idx| {
                    let t = &flat_tabs[idx];
                    json!({
                        "targetId": t.target_id,
                        "browser": t.browser,
                        "cdpPort": t.cdp_port,
                        "browserContextId": t.browser_context_id,
                        "accountPrefix": t.account_prefix,
                        "accountLabel": t.account_label,
                        "visible": t.visible,
                        "hasFocus": t.has_focus,
                        "title": t.title,
                        "url": t.url,
                    })
                })
                .collect();
            let scanned: Vec<Value> = browsers
                .iter()
                .map(|b| {
                    json!({
                        "browser": b.ep.browser,
                        "cdpPort": b.ep.port,
                        "pageCount": b.tabs.len(),
                    })
                })
                .collect();
            return Ok(serde_json::to_string_pretty(&json!({
                "ok": true,
                "action": "list_tabs",
                "browsersScanned": scanned,
                "count": tabs_json.len(),
                "tabs": tabs_json,
                "hint": "Pass the exact target_id (plus optional browser/cdp_port/browser_context_id) when calling browser_upload so files are never sent to the wrong browser or profile."
            }))?);
        }

        // Upload mode: check matches across ALL browsers/profiles first.
        let match_indices: Vec<usize> = flat_tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| !filter_matching_tabs(std::slice::from_ref(t), &opts).is_empty())
            .map(|(i, _)| i)
            .collect();

        if match_indices.len() > 1 {
            // Enrich ambiguous candidates with account/profile email & focus state before refusing.
            for &idx in match_indices.iter().take(10) {
                let (b_idx, _) = tab_owner[idx];
                probe_tab_identity(&mut browsers[b_idx].cdp, &mut flat_tabs[idx], step_timeout).await;
            }
        }

        let picked_tab = select_matching_tab_strict(&flat_tabs, &opts)?.clone();
        let picked_flat_idx = flat_tabs
            .iter()
            .position(|t| t.target_id == picked_tab.target_id && t.cdp_port == picked_tab.cdp_port)
            .ok_or_else(|| anyhow!("Matched tab disappeared before upload"))?;
        let (b_idx, _) = tab_owner[picked_flat_idx];
        let ep_clone = browsers[b_idx].ep.clone();

        let res = execute_upload_on_tab(
            &mut browsers[b_idx].cdp,
            &ep_clone,
            &picked_tab,
            &opts,
            &resolved,
            remaining,
        )
        .await?;

        Ok(format!(
            "Uploaded {} file(s) in background via CDP ({}, browser {}, port {}, target_id={}, browser_context_id={}) — no OS file dialog opened, user mouse & focus untouched.\nTab: \"{}\" ({})\nFiles: {}",
            res.uploaded_rel_paths.len(),
            res.mode,
            res.browser,
            res.cdp_port,
            res.target_id,
            res.browser_context_id,
            res.tab_title,
            res.tab_url,
            res.uploaded_rel_paths.join(", ")
        ))
    }
    .await;

    close_all_upload_browsers(browsers).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_read_from_the_whole_address() {
        let ok = |url: &str, want: &str| account_prefix_matches(url, "", want);
        assert!(ok("https://colab.research.google.com/drive/1?authuser=2", "/u/2"));
        assert!(!ok("https://colab.research.google.com/drive/1?authuser=2", "/u/0"));
        assert!(ok("https://colab.research.google.com/drive/1", "/u/0"));
        assert!(!ok("https://example.com/upload", "/u/0"), "this site has no such account");
        assert!(!ok("https://notgoogle.com/", "/u/0"));
        }

        #[test]
        fn a_browser_that_cannot_be_asked_blocks_the_choice() {
            let ep = CdpEndpoint {
                browser: "Brave".into(),
                port: 9333,
                ws_path: String::new(),
                source: "test".into(),
                pid: None,
                profiles: Vec::new(),
                window_titles: Vec::new(),
            };
            let err = refuse_if_unseen(&not_reached(&[ep], &[])).unwrap_err().to_string();
            assert!(err.contains("Brave (port 9333)") && err.contains("nothing was sent"), "{err}");
            assert!(refuse_if_unseen(&[]).is_ok());
        }

        #[test]
        fn the_same_page_in_two_profiles_is_two_tabs() {
        let tab = |id: &str| CdpTabInfo {
            target_id: id.into(),
            browser_context_id: id.into(),
            browser: "Chrome".into(),
            cdp_port: 0,
            title: "Gemini".into(),
            url: "https://gemini.google.com/app".into(),
            account_prefix: String::new(),
            account_label: String::new(),
            visible: None,
            has_focus: None,
        };
        let mut ext_keys = vec![upload_dedup_key(&tab("ext:c:1"))];
        assert!(already_listed(&mut ext_keys, &tab("A")), "the tab the extension already gave");
        assert!(!already_listed(&mut ext_keys, &tab("B")), "the one of the other profile");
        }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sha1_ws_accept(key: &str) -> String {
        let _ = key;
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".to_string()
    }

    fn encode_server_text_frame(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let len = payload.len();
        let mut frame = Vec::with_capacity(10 + len);
        frame.push(0x81);
        if len < 126 {
            frame.push(len as u8);
        } else if len <= 65535 {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    async fn read_client_frame(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).await.ok()?;
        let opcode = h[0] & 0x0f;
        if opcode == 0x8 {
            return None;
        }
        let masked = (h[1] & 0x80) != 0;
        let len_code = h[1] & 0x7f;
        let len = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).await.ok()?;
            u16::from_be_bytes(b) as usize
        } else {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).await.ok()?;
            u64::from_be_bytes(b) as usize
        };
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).await.ok()?;
            Some(m)
        } else {
            None
        };
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).await.ok()?;
        if let Some(m) = mask {
            for (i, b) in buf.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn accept_ws(listener: &TcpListener) -> tokio::net::TcpStream {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = s.read(&mut buf).await.unwrap();
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            sha1_ws_accept("test")
        );
        s.write_all(resp.as_bytes()).await.unwrap();
        s
    }

    fn mk_tab(
        target_id: &str,
        browser: &str,
        cdp_port: u16,
        browser_context_id: &str,
        title: &str,
        url: &str,
    ) -> CdpTabInfo {
        CdpTabInfo {
            target_id: target_id.into(),
            browser_context_id: browser_context_id.into(),
            browser: browser.into(),
            cdp_port,
            title: title.into(),
            url: url.into(),
            account_prefix: extract_url_account_prefix(url),
            account_label: String::new(),
            visible: None,
            has_focus: None,
        }
    }

    #[test]
    fn select_matching_tab_filters_by_url_and_title_and_rejects_ambiguous() {
        let tabs = vec![
            mk_tab(
                "t1",
                "Chrome",
                9222,
                "CTX_1",
                "Colab Notebook",
                "https://colab.research.google.com/drive/abc",
            ),
            mk_tab(
                "t2",
                "Chrome",
                9222,
                "CTX_1",
                "Google Drive",
                "https://drive.google.com/drive/my-drive",
            ),
        ];
        assert!(select_matching_tab(&tabs, None, None).is_err());
        let m1 = select_matching_tab(&tabs, Some("colab.research"), None).unwrap();
        assert_eq!(m1.target_id, "t1");
        let m2 = select_matching_tab(&tabs, None, Some("google drive")).unwrap();
        assert_eq!(m2.target_id, "t2");
        assert!(select_matching_tab(&tabs, Some("nonexistent"), None).is_err());
    }

    #[test]
    fn select_matching_tab_strict_refuses_duplicate_same_site_across_profiles_and_browsers() {
        let tabs = vec![
            mk_tab(
                "T_AI_CHROME_P1",
                "Chrome",
                9224,
                "CTX_PROF_1",
                "Google AI Studio",
                "https://aistudio.google.com/u/0/prompts/new_chat",
            ),
            mk_tab(
                "T_AI_CHROME_P2",
                "Chrome",
                9224,
                "CTX_PROF_2",
                "Google AI Studio",
                "https://aistudio.google.com/u/2/prompts/new_chat",
            ),
            mk_tab(
                "T_AI_BRAVE",
                "Brave",
                9225,
                "CTX_BRAVE",
                "Google AI Studio",
                "https://aistudio.google.com/prompts/new_chat",
            ),
        ];

        // Ambiguous URL match (two+ tabs on aistudio.google.com) MUST refuse instead of picking matches[0]!
        let err = select_matching_tab(&tabs, Some("aistudio.google.com"), None)
            .expect_err("duplicate AI Studio tabs across profiles/browsers must be rejected");
        let msg = err.to_string();
        assert!(msg.contains("Refused ambiguous browser_upload"));
        assert!(msg.contains("T_AI_CHROME_P1"));
        assert!(msg.contains("T_AI_CHROME_P2"));
        assert!(msg.contains("T_AI_BRAVE"));

        // Narrowing by browser alone is still ambiguous for Chrome (2 profiles) -> refused!
        let opts_chrome = parse_browser_upload_options(&json!({
            "paths": ["a.png"],
            "url_contains": "aistudio.google.com",
            "browser": "chrome"
        }))
        .unwrap();
        assert!(select_matching_tab_strict(&tabs, &opts_chrome).is_err());

        // Narrowing by browser + browser_context_id OR account_prefix OR exact target_id succeeds unambiguously!
        let opts_ctx = parse_browser_upload_options(&json!({
            "paths": ["a.png"],
            "url_contains": "aistudio.google.com",
            "browser": "chrome",
            "browser_context_id": "CTX_PROF_2"
        }))
        .unwrap();
        assert_eq!(
            select_matching_tab_strict(&tabs, &opts_ctx).unwrap().target_id,
            "T_AI_CHROME_P2"
        );

        let opts_acct = parse_browser_upload_options(&json!({
            "paths": ["a.png"],
            "url_contains": "aistudio.google.com",
            "account_prefix": "/u/2"
        }))
        .unwrap();
        assert_eq!(
            select_matching_tab_strict(&tabs, &opts_acct).unwrap().target_id,
            "T_AI_CHROME_P2"
        );

        let opts_brave = parse_browser_upload_options(&json!({
            "paths": ["a.png"],
            "url_contains": "aistudio.google.com",
            "browser": "brave"
        }))
        .unwrap();
        assert_eq!(
            select_matching_tab_strict(&tabs, &opts_brave).unwrap().target_id,
            "T_AI_BRAVE"
        );

        let opts_tid = parse_browser_upload_options(&json!({
            "paths": ["a.png"],
            "target_id": "T_AI_CHROME_P1"
        }))
        .unwrap();
        assert_eq!(
            select_matching_tab_strict(&tabs, &opts_tid).unwrap().target_id,
            "T_AI_CHROME_P1"
        );

        // list_tabs action does not require paths and is read-only.
        let opts_list = parse_browser_upload_options(&json!({
            "action": "list_tabs",
            "url_contains": "aistudio"
        }))
        .unwrap();
        assert_eq!(opts_list.action, "list_tabs");
        assert!(is_read_only_browser_upload_action(&opts_list.action));
        assert!(!is_read_only_browser_upload_action("upload"));
    }

    #[tokio::test]
    async fn mock_cdp_static_and_dynamic_file_chooser_upload_flow() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // Spawn mock CDP server handling a dynamic file chooser upload (emitting Page.fileChooserOpened BEFORE Runtime.evaluate reply!)
        let server = tokio::spawn(async move {
            let mut s = accept_ws(&listener).await;
            let mut saw_intercept_on = false;
            let mut saw_intercept_off = false;
            let mut uploaded_files: Vec<String> = Vec::new();
            while let Some(txt) = read_client_frame(&mut s).await {
                let v: Value = serde_json::from_str(&txt).unwrap();
                let id = v["id"].as_u64().unwrap();
                let method = v["method"].as_str().unwrap();
                let sid = v.get("sessionId").and_then(|x| x.as_str()).unwrap_or("");
                let reply = match method {
                    "Target.getTargets" => json!({
                        "id": id,
                        "result": {
                            "targetInfos": [{
                                "targetId": "tab-colab",
                                "browserContextId": "CTX_COLAB",
                                "type": "page",
                                "title": "My Colab",
                                "url": "https://colab.research.google.com/drive/123"
                            }]
                        }
                    }),
                    "Target.attachToTarget" => json!({ "id": id, "result": { "sessionId": "S-1" } }),
                    "DOM.enable" | "Page.enable" | "Target.detachFromTarget" => {
                        json!({ "id": id, "result": {} })
                    }
                    "Page.setInterceptFileChooserDialog" => {
                        if v["params"]["enabled"].as_bool() == Some(true) {
                            saw_intercept_on = true;
                        } else {
                            saw_intercept_off = true;
                        }
                        json!({ "id": id, "result": {} })
                    }
                    "Runtime.evaluate" => {
                        // Emit Page.fileChooserOpened BEFORE replying to Runtime.evaluate to test event buffering!
                        let ev = json!({
                            "sessionId": sid,
                            "method": "Page.fileChooserOpened",
                            "params": {
                                "frameId": "F-1",
                                "mode": "selectSingle",
                                "backendNodeId": 777
                            }
                        });
                        s.write_all(&encode_server_text_frame(&ev.to_string())).await.unwrap();
                        json!({
                            "id": id,
                            "result": { "result": { "type": "object", "value": { "found": true, "tag": "BUTTON" } } }
                        })
                    }
                    "DOM.setFileInputFiles" => {
                        assert_eq!(v["params"]["backendNodeId"].as_i64(), Some(777));
                        uploaded_files = v["params"]["files"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|x| x.as_str().unwrap().to_string())
                            .collect();
                        json!({ "id": id, "result": {} })
                    }
                    other => panic!("unexpected CDP method: {other}"),
                };
                s.write_all(&encode_server_text_frame(&reply.to_string())).await.unwrap();
            }
            (saw_intercept_on, saw_intercept_off, uploaded_files)
        });

        let ep = CdpEndpoint {
            browser: "MockChrome".into(),
            port,
            ws_path: "/devtools/browser/mock".into(),
            source: "test".into(),
            pid: None,
            profiles: vec![],
            window_titles: vec![],
        };
        let opts = BrowserUploadOptions {
            action: "upload".into(),
            paths: vec!["data/sample.csv".into()],
            target_id: None,
            browser: None,
            browser_context_id: None,
            account_prefix: None,
            url_contains: Some("colab.research".into()),
            title: None,
            selector: None,
            trigger_selector: Some("#upload-btn".into()),
            trigger_text: None,
            cdp_port: Some(port),
            timeout_ms: 3000,
        };
        let resolved = vec![("data/sample.csv".into(), "D:/proj/data/sample.csv".into())];
        let res = execute_browser_upload_on_endpoint(&ep, &opts, &resolved, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(res.tab_title, "My Colab");
        assert_eq!(res.target_id, "tab-colab");
        assert_eq!(res.browser_context_id, "CTX_COLAB");
        assert!(res.mode.contains("dynamic-file-chooser"));
        assert_eq!(res.uploaded_rel_paths, vec!["data/sample.csv"]);

        let (on, off, files) = server.await.unwrap();
        assert!(on && off, "file chooser interception must be enabled then disabled");
        assert_eq!(files, vec!["D:/proj/data/sample.csv"]);
    }
}
