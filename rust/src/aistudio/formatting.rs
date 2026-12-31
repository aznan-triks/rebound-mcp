use super::*;

pub(super) fn compact_or_cap_results_text(results: &mut [Value], compact_results: bool) {
    for r in results.iter_mut() {
        if let Some(obj) = r.as_object_mut() {
            if compact_results {
                obj.insert("text".to_string(), Value::String(String::new()));
            } else if let Some(txt) = obj.get("text").and_then(|v| v.as_str()) {
                if txt.chars().count() > 200_000 {
                    let trimmed = truncate_batch_sections(txt, 200_000);
                    obj.insert("text".to_string(), Value::String(trimmed));
                }
            }
        }
    }
}

pub(super) fn parse_sse_or_json(text: &str) -> Result<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    if trimmed.starts_with("event:") || trimmed.starts_with("data:") {
        let mut last = Value::Null;
        for line in trimmed.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                let p = rest.trim();
                if p.is_empty() || p == "[DONE]" {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(p) {
                    last = v;
                }
            }
        }
        return Ok(last);
    }
    Ok(serde_json::from_str(trimmed)?)
}

pub(super) fn extract_mcp_text(result_obj: &Value) -> String {
    if let Some(arr) = result_obj.get("content").and_then(|v| v.as_array()) {
        let mut parts = Vec::with_capacity(arr.len());
        for block in arr {
            if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                parts.push(t.to_string());
            } else if block.get("type").and_then(|v| v.as_str()) == Some("image") {
                let mime = block.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                parts.push(format!("[image: {mime}, attached to this message]"));
            } else if block.get("type").and_then(|v| v.as_str()) == Some("audio") {
                let mime = block.get("mimeType").and_then(|v| v.as_str()).unwrap_or("audio/mpeg");
                parts.push(format!("[audio: {mime}, attached to this message]"));
            } else if block.get("type").and_then(|v| v.as_str()) == Some("resource")
                && block.get("resource").and_then(|r| r.get("blob")).and_then(|v| v.as_str()).is_some()
            {
                let mime = block["resource"]["mimeType"]
                    .as_str()
                    .unwrap_or("application/octet-stream");
                parts.push(format!("[media: {mime}, attached to this message]"));
            } else {
                parts.push(block.to_string());
            }
        }
        return parts.join("\n");
    }
    serde_json::to_string_pretty(result_obj).unwrap_or_default()
}

/// Extracts all multimodal media blocks (images, audio, and binary video/PDF resources)
/// of an MCP result as `{mimeType, data, kind?, filename?}` for the page to attach.
pub(super) fn extract_mcp_images(result_obj: &Value) -> Vec<Value> {
    result_obj
        .get("content")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let mut out = Vec::new();
            for b in arr {
                let btype = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if btype == "image" {
                    if let Some(data) = b.get("data").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                        let mime = b.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                        out.push(json!({ "mimeType": mime, "data": data }));
                    }
                } else if btype == "audio" {
                    if let Some(data) = b.get("data").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                        let mime = b.get("mimeType").and_then(|v| v.as_str()).unwrap_or("audio/mpeg");
                        out.push(json!({ "kind": "audio", "mimeType": mime, "data": data }));
                    }
                } else if btype == "resource" {
                    if let Some(res) = b.get("resource") {
                        if let Some(blob) = res.get("blob").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                            let mime = res.get("mimeType").and_then(|v| v.as_str()).unwrap_or("application/octet-stream");
                            let uri = res.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                            let fname = uri.rsplit('/').next().unwrap_or("");
                            let kind = if mime.starts_with("video/") {
                                "video"
                            } else if mime.starts_with("audio/") {
                                "audio"
                            } else if mime == "application/pdf" {
                                "pdf"
                            } else {
                                "file"
                            };
                            out.push(json!({
                                "kind": kind,
                                "mimeType": mime,
                                "data": blob,
                                "filename": fname,
                            }));
                        }
                    }
                }
            }
            out
        })
        .unwrap_or_default()
}

pub(super) fn strip_ansi_codes(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                // CSI sequence: ESC [ ... final byte 0x40..=0x7E
                i += 2;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            } else if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                // OSC sequence: ESC ] ... BEL or ST (ESC \)
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            } else {
                // The escape and the character after it, whatever its length.
                i += 1;
                i += s[i..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(super) fn detect_batch_sub_errors(text: &str) -> (usize, usize) {
    let mut starts: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if line.starts_with("===== [") && line.trim_end().ends_with("=====") {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.is_empty() {
        return (0, 0);
    }
    let mut errors = 0usize;
    for i in 0..starts.len() {
        let end = if i + 1 < starts.len() { starts[i + 1] } else { text.len() };
        let sec = &text[starts[i]..end];
        let body = sec.split_once('\n').map(|(_, b)| b).unwrap_or("");
        let has_err = body.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with("ERROR:")
                || t.starts_with("[error]")
                || (t.starts_with("Exit code:") && {
                    let code = t.trim_start_matches("Exit code:").trim();
                    !code.is_empty() && code != "0" && code.chars().all(|c| c.is_ascii_digit() || c == '-')
                })
        });
        if has_err {
            errors += 1;
        }
    }
    (errors, starts.len())
}

pub(super) fn extract_numbered_line(line: &str) -> Option<u64> {
    let (left, _) = line.split_once('|')?;
    let trimmed = left.trim();
    if trimmed.is_empty() || trimmed.len() > 8 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

pub(super) fn truncate_smart(s: &str, max_chars: usize) -> String {
    let total_chars = s.chars().count();
    if total_chars <= max_chars {
        return s.to_string();
    }
    let head_chars = (max_chars as f64 * 0.72) as usize;
    let tail_chars = max_chars.saturating_sub(head_chars + 160).max(200);
    let tail_start_char = total_chars.saturating_sub(tail_chars);
    let mut head_byte = s.len();
    let mut tail_byte = s.len();
    for (ci, (bi, _)) in s.char_indices().enumerate() {
        if ci == head_chars {
            head_byte = bi;
        }
        if ci == tail_start_char {
            tail_byte = bi;
            break;
        }
    }
    // Snap head & tail cuts to clean line boundaries when close so we never bisect a code line.
    if let Some(nl) = s[..head_byte].rfind('\n') {
        if nl > head_byte / 2 {
            head_byte = nl;
        }
    }
    if let Some(rel_nl) = s[tail_byte..].find('\n') {
        let candidate = tail_byte + rel_nl + 1;
        if candidate < s.len() && (s.len() - candidate) >= 80 {
            tail_byte = candidate;
        }
    }
    let head = &s[..head_byte];
    let tail = &s[tail_byte..];
    let omitted = total_chars.saturating_sub(head.chars().count() + tail.chars().count());

    let last_head_ln = head.lines().rev().find_map(extract_numbered_line);
    let first_tail_ln = tail.lines().find_map(extract_numbered_line);
    let marker = match (last_head_ln, first_tail_ln) {
        (Some(hl), Some(tl)) if tl > hl + 1 => {
            let from = hl + 1;
            let to = tl - 1;
            let count = to - from + 1;
            format!(
                "... [truncated {omitted} chars (~lines {from}-{to} omitted) — re-read with read_file(offset={from}, limit={count})] ..."
            )
        }
        _ => format!("... [truncated {omitted} chars by rebound-mcp bridge] ..."),
    };
    format!("{head}\n\n{marker}\n\n{tail}")
}

/// Water-fill truncation for batch_read / batch outputs split by "===== [N] ... =====" headers,
/// keeping small sub-results intact so middle files never vanish completely.
pub(super) fn truncate_batch_sections(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut starts: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for line in s.split_inclusive('\n') {
        if line.starts_with("===== [") && line.trim_end().ends_with("=====") {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.len() < 2 {
        return truncate_smart(s, max_chars);
    }
    let prefix = if starts[0] > 0 { &s[..starts[0]] } else { "" };
    let mut sections: Vec<&str> = Vec::with_capacity(starts.len());
    for i in 0..starts.len() {
        let end = if i + 1 < starts.len() { starts[i + 1] } else { s.len() };
        sections.push(s[starts[i]..end].trim_end());
    }
    let sec_lens: Vec<usize> = sections.iter().map(|sec| sec.chars().count()).collect();
    let overhead = prefix.chars().count() + sections.len() * 2;
    let mut remaining_budget = max_chars.saturating_sub(overhead).max(sections.len() * 300);
    let mut caps = vec![0usize; sections.len()];
    let mut pending: Vec<usize> = (0..sections.len()).collect();

    while !pending.is_empty() {
        let share = (remaining_budget / pending.len()).max(300);
        let mut settled_any = false;
        let mut next_pending = Vec::with_capacity(pending.len());
        for idx in pending {
            if sec_lens[idx] <= share {
                caps[idx] = sec_lens[idx];
                remaining_budget = remaining_budget.saturating_sub(sec_lens[idx]);
                settled_any = true;
            } else {
                next_pending.push(idx);
            }
        }
        pending = next_pending;
        if !settled_any {
            if !pending.is_empty() {
                let final_share = (remaining_budget / pending.len()).max(300);
                for idx in pending {
                    caps[idx] = final_share;
                }
            }
            break;
        }
    }

    let mut out = String::with_capacity(max_chars.min(s.len()) + 256);
    out.push_str(prefix);
    for (i, sec) in sections.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        if sec_lens[i] <= caps[i] {
            out.push_str(sec);
        } else {
            out.push_str(&truncate_smart(sec, caps[i]));
        }
    }
    out
}

#[allow(dead_code)]
pub(super) fn format_tool_results_xml(results: &[Value]) -> String {
    format_tool_results_xml_with_budget(results, 220_000)
}

pub(super) fn format_tool_results_xml_with_budget(results: &[Value], max_budget: usize) -> String {
    let mut parts = vec!["<rebound_results>".to_string()];
    let mut budget: usize = max_budget.clamp(4_000, 800_000);
    let total = results.len();
    for (i, r) in results.iter().enumerate() {
        let remaining = total.saturating_sub(i).max(1);
        let ok = r["ok"].as_bool().unwrap_or(false);
        let tool = r["tool"].as_str().unwrap_or("unknown").replace('"', "'");
        let proj = r["project"].as_str().unwrap_or("").replace('"', "'");
        let ms = r["ms"].as_u64();
        let proj_attr = if proj.is_empty() { String::new() } else { format!(" project=\"{proj}\"") };
        let ms_attr = ms.map(|m| format!(" ms=\"{m}\"")).unwrap_or_default();
        let raw_body = if ok {
            r["text"].as_str().unwrap_or("")
        } else {
            r["error"].as_str().unwrap_or("")
        };
        let clean_body = strip_ansi_codes(raw_body);
        let (sub_errors, sub_total) = if ok && (tool == "batch" || tool == "batch_read") {
            let se = r.get("subErrors").and_then(|v| v.as_u64()).map(|n| n as usize);
            let st = r.get("subTotal").and_then(|v| v.as_u64()).map(|n| n as usize);
            match (se, st) {
                (Some(e), Some(t)) if t > 0 => (e, t),
                _ => detect_batch_sub_errors(&clean_body),
            }
        } else {
            (0, 0)
        };
        let status = if !ok {
            "error"
        } else if sub_errors > 0 {
            "partial_error"
        } else {
            "ok"
        };
        let err_attr = if sub_errors > 0 && sub_total > 0 {
            format!(" errors=\"{sub_errors}/{sub_total}\"")
        } else {
            String::new()
        };
        let dynamic_cap = if remaining == 1 {
            budget.min(200_000)
        } else {
            let share = budget / remaining;
            if budget >= 96_000 {
                share.max(48_000).min(110_000)
            } else {
                share.max(800).min(110_000)
            }
        };
        let allowed = budget.min(dynamic_cap).max(400);
        let body = if clean_body.chars().count() > allowed {
            truncate_batch_sections(&clean_body, allowed)
        } else {
            clean_body
        };
        budget = budget.saturating_sub(body.chars().count() + 100);
        parts.push(format!("<result tool=\"{tool}\"{proj_attr} status=\"{status}\"{err_attr}{ms_attr}>"));
        parts.push(body);
        parts.push("</result>".to_string());
    }
    parts.push("</rebound_results>".to_string());
    parts.join("\n")
}
