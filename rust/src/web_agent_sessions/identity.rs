//! Tells the calling agent who it is, where it works, and where the tabs it opens go. Everything is read
//! from the session, the browser and the settings: an agent left to guess opens tabs in the wrong profile.
use super::*;

/// Site of the chat the agent lives in; `None` for a program of its own (editor, terminal, desktop app).
pub(super) fn site_of(client: &str) -> Option<WebSurfaceKind> {
    let program = |word: &str| matches!(word, "code" | "codex" | "desktop" | "cli");
    let low = client.to_ascii_lowercase();
    WebSurfaceKind::from_client_name(client).filter(|_| !low.split(|c: char| !c.is_ascii_alphanumeric()).any(program))
}

/// The two rules an agent must tell apart, with the profile set by the user.
pub fn where_tabs_open() -> String {
    describe_rule(profiles::agent_profile().as_deref())
}

fn describe_rule(profile: Option<&str>) -> String {
    let own = "Another agent like you (same site as your chat) is invoked beside you, in the browser profile you are in.";
    match profile {
        Some(p) => format!("{own} Every other site you open or drive in a browser goes to the profile '{p}', set by the user for that."),
        None => format!("{own} Every other site you open does too, because the user set no profile for them; when their rules name one, pass it as profile."),
    }
}

/// Who and where the agent is. `tab`: the tab found for it, with the profile it belongs to.
pub(super) fn you(ctx: &WebSessionContext, tab: Option<(&CdpTab, Option<profiles::Profile>)>) -> Value {
    let site = site_of(&ctx.client_name);
    let mut out = json!({
        "agent": crate::mcp::readable_client_name(&ctx.client_name),
        "conversation": ctx.session_title,
        "project": ctx.project_name,
        "whereTabsOpen": where_tabs_open(),
    });
    // A tab of another site is not where this agent lives.
    match tab.filter(|(t, _)| site.is_some() && t.surface == site) {
        Some((t, profile)) => {
            out["tab"] = json!(t.target_id);
            out["site"] = json!(t.surface.map(|s| s.as_str()));
            out["browser"] = json!(t.browser);
            out["account"] = json!(t.account_label);
            match profile {
                Some(p) => out["profile"] = json!({ "name": p.name, "folder": p.folder }),
                None => out["note"] = json!("The name of the browser profile of your tab could not be read: say so rather than guess it."),
            }
        }
        None if site.is_some() => {
            out["tab"] = Value::Null;
            out["note"] = json!("Your own tab was not told apart from the others: find it in openWebAiTabs by its title, and pass it as parent_target_id.");
        }
        None => {
            out["tab"] = Value::Null;
            out["note"] = json!("You do not live in a browser tab: any tab you open is a site you open, not an agent beside you.");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(client: &str) -> WebSessionContext {
        WebSessionContext { client_name: client.into(), session_title: "Fix the map".into(), project_name: "demo".into(), ..Default::default() }
    }

    #[test]
    fn an_agent_of_a_program_has_no_tab_of_its_own() {
        for client in ["claude-code", "Claude Desktop", "codex-cli", "gemini-cli", "Cursor", ""] {
            assert_eq!(site_of(client), None, "{client}");
        }
        assert_eq!(site_of("Gemini Web"), Some(WebSurfaceKind::GeminiWeb));
        assert_eq!(site_of("claude-ai"), Some(WebSurfaceKind::ClaudeWeb));
        assert_eq!(site_of("rebound-aistudio-bridge"), Some(WebSurfaceKind::AiStudio));
        let tab = CdpTab { surface: Some(WebSurfaceKind::ClaudeWeb), ..Default::default() };
        let me = you(&ctx("claude-code"), Some((&tab, None)));
        assert!(me["tab"].is_null() && me["note"].as_str().unwrap().contains("do not live in a browser"), "{me}");
    }

    #[test]
    fn a_chat_is_told_its_tab_its_profile_and_its_project() {
        let tab = CdpTab { target_id: "T1".into(), browser: "Chrome".into(), surface: Some(WebSurfaceKind::GeminiWeb), ..Default::default() };
        let profile = profiles::Profile { browser: 0, folder: "Profile 6".into(), name: "Work".into() };
        let me = you(&ctx("Gemini Web"), Some((&tab, Some(profile))));
        assert_eq!((me["agent"].as_str(), me["conversation"].as_str(), me["project"].as_str()), (Some("Gemini"), Some("Fix the map"), Some("demo")));
        assert_eq!((me["tab"].as_str(), me["profile"]["name"].as_str(), me["site"].as_str()), (Some("T1"), Some("Work"), Some("gemini_web")));
        let unnamed = you(&ctx("Gemini Web"), Some((&tab, None)));
        assert!(unnamed["profile"].is_null() && unnamed["note"].as_str().unwrap().contains("could not be read"), "{unnamed}");
        let elsewhere = you(&ctx("AI Studio"), Some((&tab, None)));
        assert!(elsewhere["tab"].is_null() && elsewhere["note"].as_str().unwrap().contains("parent_target_id"), "{elsewhere}");
    }

    #[test]
    fn the_rule_names_the_profile_of_the_user_and_no_other() {
        assert!(describe_rule(Some("Robots")).contains("'Robots'"));
        let none = describe_rule(None);
        assert!(none.contains("set no profile") && !none.contains('\''), "{none}");
    }
}
