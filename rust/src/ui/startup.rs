//! The start: the page is sent in the saved theme, language and tab (nothing changes under the eyes afterwards),
//! and the start screen shows what is really being connected.

use super::*;
use regex::{Captures, Regex};

/// What the start has done so far, written by the task that starts the projects.
#[derive(Debug, Clone, Default)]
pub(super) struct Startup {
    pub total: usize,
    pub ready: usize,
    pub failed: usize,
    /// Folder being started.
    pub current: String,
    /// "waiting", "ready", "failed", or "off" when no project uses one.
    pub tunnel: &'static str,
    pub done: bool,
    pub begun: Option<Instant>,
}

impl UiState {
    pub(super) fn note_startup(&self, change: impl FnOnce(&mut Startup)) {
        change(&mut self.startup.write().unwrap());
    }

    pub(super) fn current_theme(&self) -> String {
        let known = |id: &str| self.themes.iter().any(|t| t["id"].as_str() == Some(id));
        let prefs = self.prefs.read().unwrap();
        let saved = prefs.get("theme").and_then(|v| v.as_str()).filter(|id| known(id));
        saved.or_else(|| self.themes.first()?["id"].as_str()).unwrap_or("neon-planetaire").to_string()
    }
}

pub(super) async fn handle_ui_startup(state: &UiState) -> Response {
    let ais = state.aistudio.status_json().await;
    let browsers: Vec<&str> = ais["connectedBrowsers"]
        .as_array()
        .map(|list| list.iter().filter(|b| b["connected"] == true).filter_map(|b| b["browser"].as_str()).collect())
        .unwrap_or_default();
    let start = state.startup.read().unwrap().clone();
    let tunnel = if state.network_online.load(Ordering::Relaxed) { start.tunnel } else { "offline" };
    Json(json!({
        "projects": { "total": start.total, "ready": start.ready, "failed": start.failed, "current": start.current },
        "tunnel": tunnel,
        "browsers": browsers,
        "done": start.done,
        "ageMs": start.begun.map_or(0, |t| t.elapsed().as_millis() as u64),
    }))
    .into_response()
}

/// The page, already in the theme, language and tab it will have.
pub(super) fn first_page(state: &UiState, html: &[u8], query: &HashMap<String, String>) -> Bytes {
    let asked = |key: &str| query.get(key).map(String::as_str);
    let lang = asked("lang").filter(|l| matches!(*l, "fr" | "en")).map(str::to_string).unwrap_or_else(|| state.current_lang());
    let theme = asked("theme")
        .filter(|id| state.themes.iter().any(|t| t["id"].as_str() == Some(*id)))
        .map(str::to_string)
        .unwrap_or_else(|| state.current_theme());
    let tab = state.prefs.read().unwrap().get("activeTab").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tab = if tab.chars().all(|c| c.is_ascii_lowercase()) { tab } else { String::new() };
    let mode = state.themes.iter().find(|t| t["id"] == theme.as_str()).and_then(|t| t["mode"].as_str()).unwrap_or("sombre");
    fill_page(&String::from_utf8_lossy(html), &lang, (&theme, mode), &tab, &state.textes).into()
}

fn fill_page(html: &str, lang: &str, (theme, mode): (&str, &str), tab: &str, texts: &Value) -> String {
    static PLACE: OnceLock<Regex> = OnceLock::new();
    let place = PLACE.get_or_init(|| Regex::new(r"\{\{(ui\.boot\.[a-z_]+)\}\}").unwrap());
    let page = html
        .replacen(
            r#"<html lang="en" data-theme="neon-planetaire">"#,
            &format!(r#"<html lang="{lang}" data-theme="{theme}" data-mode="{mode}" data-tab="{tab}">"#),
            1,
        )
        .replacen(r#"<body data-theme="neon-planetaire""#, &format!(r#"<body data-theme="{theme}" data-mode="{mode}""#), 1);
    place
        .replace_all(&page, |c: &Captures| {
            let text = texts[lang][&c[1]].as_str().or_else(|| texts["en"][&c[1]].as_str()).unwrap_or("");
            text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
        })
        .into_owned()
}

/// Background of a theme as written in themes.css, for the window itself: no white or black flash before the page.
pub(crate) fn saved_theme_background() -> (u8, u8, u8) {
    let root = find_repo_root();
    let css = fs::read_to_string(root.join("interface").join("themes.css"))
        .unwrap_or_else(|_| String::from_utf8_lossy(EMBED_THEMES_CSS).into_owned());
    let prefs = load_json_object(&UiState::ui_prefs_path());
    let theme = prefs.get("theme").and_then(|v| v.as_str()).unwrap_or("neon-planetaire");
    theme_background(&css, theme).unwrap_or((3, 7, 18))
}

fn theme_background(css: &str, theme: &str) -> Option<(u8, u8, u8)> {
    let block = css.split(&format!("[data-theme=\"{theme}\"] {{")).nth(1)?.split('}').next()?;
    let hex = block.split("--fond:").nth(1)?.split(';').next()?.trim().strip_prefix('#')?;
    let digit = |i: usize| hex.get(i..i + 1).and_then(|d| u8::from_str_radix(d, 16).ok());
    match hex.len() {
        3 => Some((digit(0)? * 17, digit(1)? * 17, digit(2)? * 17)),
        6 => {
            let n = u32::from_str_radix(hex, 16).ok()?;
            Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Value {
        serde_json::from_slice(EMBED_TEXTES_JSON).unwrap()
    }

    #[test]
    fn the_first_page_is_already_in_the_saved_theme_language_and_tab() {
        let html = String::from_utf8_lossy(EMBED_INDEX_HTML);
        for lang in ["fr", "en"] {
            let page = fill_page(&html, lang, ("bankdash", "clair"), "studio", &texts());
            assert!(page.contains(&format!(r#"<html lang="{lang}" data-theme="bankdash" data-mode="clair" data-tab="studio">"#)));
            assert!(page.contains(r#"<body data-theme="bankdash" data-mode="clair""#));
            assert!(!page.contains("{{ui."), "a text of the start screen is not filled in");
            let server = texts()[lang]["ui.boot.server"].as_str().unwrap().to_string();
            assert!(page.contains(&server), "{server}");
        }
    }

    #[test]
    fn every_theme_gives_the_window_its_background() {
        let css = String::from_utf8_lossy(EMBED_THEMES_CSS);
        let list: Value = serde_json::from_slice(EMBED_THEMES_JSON).unwrap();
        for t in list["themes"].as_array().unwrap() {
            let id = t["id"].as_str().unwrap();
            assert!(theme_background(&css, id).is_some(), "{id}: no plain --fond colour in themes.css");
        }
        assert_eq!(theme_background(&css, "bankdash"), Some((0xf5, 0xf7, 0xfa)));
        assert_eq!(theme_background(&css, "serendale"), Some((0, 0, 0)));
    }
}
