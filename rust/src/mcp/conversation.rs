//! Which conversation a tool call belongs to.
//!
//! A web chat opens a new MCP session for almost every call (measured: 185 of 234 sessions made
//! one call), so a session is a pipe, not an agent. Each call names its conversation instead, and
//! that name is the agent's identity everywhere: files, cursor, terminal, changes, worktree.

use serde_json::{json, Value};

use super::{readable_client_name, sanitize_session_title, SessionHub};

const FIELD: &str = "conversation";
const PREFIX: &str = "conv-";

/// Asks for the name in the schema of a tool. A call without it is still accepted.
pub fn ask_for_conversation(tool: &mut Value) {
    let Some(schema) = tool.get_mut("inputSchema").and_then(|s| s.as_object_mut()) else {
        return;
    };
    if let Some(props) = schema.entry("properties").or_insert_with(|| json!({})).as_object_mut() {
        props.insert(
            FIELD.to_string(),
            json!({ "type": "string", "description": "Title of this chat, 2-6 words, always the same" }),
        );
    }
    if let Some(req) = schema.entry("required").or_insert_with(|| json!([])).as_array_mut() {
        req.push(json!(FIELD));
    }
}

/// Takes the name out of the arguments, so no tool, hook or log ever sees it as one of its own.
pub fn take_conversation(args: &mut Value) -> String {
    let named = args.as_object_mut().and_then(|a| a.remove(FIELD));
    sanitize_session_title(named.as_ref().and_then(|v| v.as_str()).unwrap_or(""))
}

/// The name without case, punctuation or spacing: the same words are the same conversation.
/// Nothing looser: two agents shown apart by mistake is better than two agents mixed.
pub fn conversation_key(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_named_agent(id: &str) -> bool {
    id.starts_with(PREFIX)
}

impl SessionHub {
    /// The agent behind a call: its named conversation, or its session when it gives no name.
    /// A session that already has a title is one conversation by itself (AI Studio bridge, one per tab).
    pub fn agent_of_call(&mut self, session_id: &str, conversation: &str) -> String {
        let key = conversation_key(conversation);
        let (client, title) = self.session_client_and_title(session_id);
        if key.is_empty() || !title.is_empty() {
            return session_id.to_string();
        }
        let hash = crate::security::sha256_hex(&format!("{}\n{key}", readable_client_name(&client)));
        let id = format!("{PREFIX}{}", &hash[..24]);
        self.touch_session(&id, Some(&client), None);
        self.set_session_title_if_empty(&id, conversation);
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(hub: &mut SessionHub, sid: &str, client: &str, conversation: &str, target: &str) -> String {
        hub.touch_session(sid, Some(client), None);
        let agent = hub.agent_of_call(sid, conversation);
        let act = hub.start_active_call("read_file", target, &agent);
        hub.finish_call(act, "read_file", true, 1, target.to_string(), &agent);
        agent
    }

    #[test]
    fn two_chats_of_one_site_stay_two_agents_whatever_their_sessions() {
        let mut hub = SessionHub::default();
        for i in 0..6 {
            let (name, file) = if i % 2 == 0 { ("Menu mobile", "menu.css") } else { ("Serveur de jeu", "server.rs") };
            call(&mut hub, &format!("pipe-{i}"), "Gemini Web", name, file);
        }
        let list = hub.list_sessions();
        let mut seen: Vec<(String, u64, String)> = list
            .iter()
            .map(|s| (s["displayName"].as_str().unwrap().to_string(), s["calls"].as_u64().unwrap(), s["lastTarget"].as_str().unwrap().to_string()))
            .collect();
        seen.sort();
        assert_eq!(
            seen,
            [
                ("Gemini · Menu mobile".to_string(), 3, "menu.css".to_string()),
                ("Gemini · Serveur de jeu".to_string(), 3, "server.rs".to_string()),
            ],
            "{list:?}"
        );
    }

    #[test]
    fn one_session_shared_by_two_chats_is_split() {
        let mut hub = SessionHub::default();
        let a = call(&mut hub, "pipe", "Gemini Web", "Menu mobile", "a");
        let b = call(&mut hub, "pipe", "Gemini Web", "Serveur de jeu", "b");
        assert_ne!(a, b);
        assert_eq!(a, call(&mut hub, "other", "Gemini Web", "  menu, MOBILE ", "a"), "same words, same agent");
        assert_ne!(a, call(&mut hub, "pipe", "Claude", "Menu mobile", "a"), "another site is another agent");
    }

    #[test]
    fn a_call_without_a_name_never_joins_a_named_agent() {
        let mut hub = SessionHub::default();
        call(&mut hub, "p1", "Gemini Web", "Menu mobile", "a");
        assert_eq!(call(&mut hub, "p2", "Gemini Web", "", "b"), "p2");
        call(&mut hub, "p3", "Gemini Web", "", "c");
        let list = hub.list_sessions();
        assert_eq!(list.len(), 2, "one named agent, one unnamed section: {list:?}");
        let unnamed = list.iter().find(|s| s["title"] == "").unwrap();
        let mut ids: Vec<&str> = unnamed["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["p2", "p3"], "the section says which sessions it holds");
    }

    #[test]
    fn a_session_already_titled_keeps_its_own_identity() {
        let mut hub = SessionHub::default();
        hub.set_session_title("bridge", "My AI Studio chat", Some("AI Studio"));
        assert_eq!(hub.agent_of_call("bridge", "anything"), "bridge");
    }

    #[test]
    fn each_named_chat_gets_the_project_context_once() {
        let mut hub = SessionHub::default();
        let a = call(&mut hub, "p1", "Gemini Web", "Menu mobile", "a");
        let b = call(&mut hub, "p2", "Gemini Web", "Serveur de jeu", "b");
        assert!(hub.claim_context_injection(&a));
        assert!(hub.claim_context_injection(&b), "the second chat never saw what the first was told");
        assert!(!hub.claim_context_injection(&a));
    }

    #[test]
    fn the_name_is_asked_then_removed_from_the_arguments() {
        let mut tool = json!({ "inputSchema": { "type": "object", "properties": { "path": {} }, "required": ["path"] } });
        ask_for_conversation(&mut tool);
        assert_eq!(tool["inputSchema"]["required"], json!(["path", "conversation"]));
        let mut args = json!({ "path": "a", "conversation": " Menu   mobile " });
        assert_eq!(take_conversation(&mut args), "Menu mobile");
        assert_eq!(args, json!({ "path": "a" }));
        assert_eq!(take_conversation(&mut json!({ "conversation": 3 })), "");
    }
}
