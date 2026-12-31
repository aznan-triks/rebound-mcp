//! Static repository guard tests migrated from `test-couches.js` and `test-langue.js`.
//!
//! Enforces:
//! 1. Architecture layer isolation (MCP server modules never import UI or supervisor).
//! 2. Version parity across `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`,
//!    and (when present) `publish.json`.
//! 3. English-only policy for published files (except `interface/textes.json` and `LISEZ-MOI.txt`).
//! 4. Strict `fr`/`en` key and placeholder parity in `interface/textes.json`.
//! 5. Every i18n key referenced in published HTML/JS/PS1 code exists in `interface/textes.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use walkdir::WalkDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("rust/Cargo.toml must live directly under repo root")
        .to_path_buf()
}

fn find_violations(content: &str, pattern: &Regex) -> Vec<(usize, String)> {
    let comment_re = Regex::new(r"^\s*(//|\*|#)").unwrap();
    content
        .lines()
        .enumerate()
        .filter(|(_, line)| !comment_re.is_match(line) && pattern.is_match(line))
        .map(|(idx, line)| (idx + 1, line.trim().to_string()))
        .collect()
}

fn published_files(root: &Path) -> Vec<String> {
    let publish_path = root.join("publish.json");
    if publish_path.exists() {
        let raw = fs::read_to_string(&publish_path).expect("failed to read publish.json");
        let parsed: Value = serde_json::from_str(&raw).expect("invalid JSON in publish.json");
        return parsed["include"]
            .as_array()
            .expect("publish.json must contain an `include` array")
            .iter()
            .map(|v| v.as_str().expect("include entries must be strings").to_string())
            .collect();
    }

    let mut files = Vec::new();
    for entry in WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            name != ".git" && name != "node_modules" && name != "target"
        })
        .flatten()
    {
        if entry.file_type().is_file() {
            if let Ok(rel) = entry.path().strip_prefix(root) {
                files.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files.sort();
    files
}

fn load_textes(root: &Path) -> (BTreeMap<String, Value>, BTreeMap<String, Value>, Vec<String>) {
    let path = root.join("interface/textes.json");
    let raw = fs::read_to_string(&path).expect("failed to read interface/textes.json");
    let lines: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    let parsed: Value = serde_json::from_str(&raw).expect("invalid JSON in interface/textes.json");
    let fr = parsed["fr"]
        .as_object()
        .expect("interface/textes.json must contain a `fr` object")
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let en = parsed["en"]
        .as_object()
        .expect("interface/textes.json must contain an `en` object")
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (fr, en, lines)
}

fn find_key_line(lines: &[String], key: &str) -> usize {
    let needle = format!("\"{key}\"");
    lines
        .iter()
        .position(|l| l.contains(&needle))
        .map(|i| i + 1)
        .unwrap_or(1)
}

fn sorted_placeholders(text: &str, placeholder_re: &Regex) -> Vec<String> {
    let mut vars: Vec<String> = placeholder_re
        .captures_iter(text)
        .map(|cap| cap[1].to_string())
        .collect();
    vars.sort();
    vars
}

#[test]
fn layer_isolation_server_modules_do_not_import_ui_or_supervisor() {
    let root = repo_root();
    let rust_non_server_top: BTreeSet<&str> = [
        "ui.rs",
        "ui",
        "native_ui.rs",
        "supervisor.rs",
        "sandbox.rs",
        "main.rs",
    ]
    .into_iter()
    .collect();

    let forbidden_rust =
        Regex::new(r"crate::(ui|supervisor)\b|include_(bytes|str)!\([^)]*(interface|superviseur)/")
            .unwrap();

    // Self-checks: pattern catches real violations and ignores comments.
    assert_eq!(
        find_violations("use crate::supervisor::read_box_state;", &forbidden_rust).len(),
        1
    );
    assert_eq!(
        find_violations("// see crate::ui::run_ui_server", &forbidden_rust).len(),
        0
    );

    let mut failures = Vec::new();

    // Check all Rust server modules (including nested submodules).
    let rust_src = root.join("rust/src");
    let mut checked_rust = 0usize;
    for entry in WalkDir::new(&rust_src).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&rust_src) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !rel_str.ends_with(".rs") {
            continue;
        }
        let top = rel_str.split('/').next().unwrap_or("");
        if rust_non_server_top.contains(top) {
            continue;
        }
        checked_rust += 1;
        let content = fs::read_to_string(entry.path()).expect("failed to read rust source");
        for (line_no, line) in find_violations(&content, &forbidden_rust) {
            failures.push(format!("rust/src/{rel_str}:{line_no}: {line}"));
        }
    }

    assert!(checked_rust > 0, "expected at least one Rust server module");
    assert!(
        failures.is_empty(),
        "Layer violation(s) detected:\n{}",
        failures.join("\n")
    );
}

#[test]
fn virtual_input_module_never_calls_physical_input_or_focus_apis() {
    let forbidden = Regex::new(
        r"\b(SendInput|keybd_event|mouse_event|SetCursorPos|SetKeyboardState|BlockInput|SetFocus|SetActiveWindow|SetForegroundWindow|AttachThreadInput)\b",
    )
    .unwrap();
    // Self-checks: catches a real call or import, ignores the module's own doc comments.
    assert_eq!(find_violations("let _ = SendInput(&inputs, size);", &forbidden).len(), 1);
    assert_eq!(find_violations("    SetFocus, SetForegroundWindow, WM_CHAR,", &forbidden).len(), 1);
    assert_eq!(find_violations("//! - NEVER calls `keybd_event`", &forbidden).len(), 0);
    let path = repo_root().join("rust/src/virtual_mouse.rs");
    let content = fs::read_to_string(&path).expect("failed to read virtual_mouse.rs");
    let hits = find_violations(&content, &forbidden);
    assert!(
        hits.is_empty(),
        "virtual_mouse.rs must never touch the user's physical input or focus:\n{}",
        hits.iter().map(|(n, l)| format!("{n}: {l}")).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn version_parity_across_manifests() {
    let root = repo_root();

    let cargo_toml = fs::read_to_string(root.join("rust/Cargo.toml"))
        .expect("failed to read rust/Cargo.toml");
    let cargo_ver_re = Regex::new(r#"(?m)^version\s*=\s*"([^"]+)""#).unwrap();
    let cargo_ver = cargo_ver_re
        .captures(&cargo_toml)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .expect("version missing in rust/Cargo.toml");

    let ext_manifest_path = root.join("extensions/aistudio-bridge/manifest.json");
    let ext_manifest: Value = serde_json::from_str(
        &fs::read_to_string(&ext_manifest_path).expect("failed to read extension manifest.json"),
    )
    .expect("invalid JSON in extension manifest.json");
    let ext_ver = ext_manifest["version"]
        .as_str()
        .expect("version missing in extensions/aistudio-bridge/manifest.json");
    assert_eq!(
        cargo_ver, ext_ver,
        "version mismatch: rust/Cargo.toml={cargo_ver} vs extensions/aistudio-bridge/manifest.json={ext_ver}"
    );

    let ff_manifest_path = root.join("extensions/aistudio-bridge/manifest.firefox.json");
    let ff_manifest: Value = serde_json::from_str(
        &fs::read_to_string(&ff_manifest_path)
            .expect("failed to read Firefox extension manifest.firefox.json"),
    )
    .expect("invalid JSON in Firefox manifest.firefox.json");
    let ff_ver = ff_manifest["version"]
        .as_str()
        .expect("version missing in extensions/aistudio-bridge/manifest.firefox.json");
    assert_eq!(
        cargo_ver, ff_ver,
        "version mismatch: rust/Cargo.toml={cargo_ver} vs extensions/aistudio-bridge/manifest.firefox.json={ff_ver}"
    );

    let publish_path = root.join("publish.json");
    if publish_path.exists() {
        let pub_json: Value = serde_json::from_str(
            &fs::read_to_string(&publish_path).expect("failed to read publish.json"),
        )
        .expect("invalid JSON in publish.json");
        let pub_ver = pub_json["version"]
            .as_str()
            .expect("version missing in publish.json");
        assert_eq!(
            cargo_ver, pub_ver,
            "version mismatch: rust/Cargo.toml={cargo_ver} vs publish.json={pub_ver}"
        );
    }
}

#[test]
fn published_files_contain_no_stray_french_characters() {
    let root = repo_root();
    let files = published_files(&root);
    let allowed_fr: BTreeSet<&str> = ["interface/textes.json", "LISEZ-MOI.txt"]
        .into_iter()
        .collect();
    let binary_re = Regex::new(r"(?i)\.(png|ico|gif|mp4|webm|jpg|webp)$").unwrap();
    let fr_chars = Regex::new(
        r"[\u{00e9}\u{00e8}\u{00e0}\u{00f9}\u{00e7}\u{00ea}\u{00e2}\u{00ee}\u{00f4}\u{00fb}\u{0153}\u{00ef}\u{00eb}\u{00fc}\u{00c9}\u{00c8}\u{00c0}\u{00d9}\u{00c7}\u{00ca}\u{00c2}\u{00ce}\u{00d4}\u{00db}\u{0152}\u{00cf}\u{00cb}\u{00dc}\u{00ab}\u{00bb}]",
    )
    .unwrap();

    let mut errors = Vec::new();
    for rel in &files {
        let full = root.join(rel);
        if !full.exists() {
            errors.push(format!("{rel}:1: published file missing on disk"));
            continue;
        }
        if allowed_fr.contains(rel.as_str()) || binary_re.is_match(rel) {
            continue;
        }
        let content = fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("failed to read {rel} as UTF-8: {e}"));
        for (idx, line) in content.lines().enumerate() {
            if fr_chars.is_match(line) {
                let preview: String = line.trim().chars().take(120).collect();
                errors.push(format!(
                    "{rel}:{}: French accented letter or guillemet found -> {preview}",
                    idx + 1
                ));
            }
        }
    }

    assert!(
        errors.is_empty(),
        "Language check failed ({} error(s)):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

/// A module left out of publish.json compiles here and breaks the public tests on every system.
#[test]
fn every_rust_file_is_published() {
    let root = repo_root();
    let published: BTreeSet<String> = published_files(&root).into_iter().collect();
    let missing: Vec<String> = ["rust/src", "rust/tests"]
        .iter()
        .flat_map(|dir| WalkDir::new(root.join(dir)).into_iter().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        .map(|e| e.path().strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"))
        .filter(|rel| !published.contains(rel))
        .collect();
    assert!(missing.is_empty(), "missing from publish.json: {missing:?}");
}

/// The publication refuses a file holding someone's own folder; say so here, before anything is sent.
#[test]
fn no_published_file_names_a_personal_folder() {
    let root = repo_root();
    let personal = Regex::new(r"(?i)[a-z]:[\\/]+(?:Users[\\/]+|IA[\\/]+projets)|/(?:home|Users)/[a-z0-9._-]+/").unwrap();
    let mut found = Vec::new();
    for rel in published_files(&root) {
        let Ok(text) = fs::read_to_string(root.join(&rel)) else { continue };
        for (i, line) in text.lines().enumerate().filter(|(_, l)| personal.is_match(l)) {
            found.push(format!("{rel}:{}: {}", i + 1, line.trim().chars().take(120).collect::<String>()));
        }
    }
    assert!(found.is_empty(), "personal folder in a published file (use a neutral path):\n{}", found.join("\n"));
}

#[test]
fn textes_json_has_balanced_fr_en_keys_and_placeholders() {
    let root = repo_root();
    let (fr, en, lines) = load_textes(&root);
    let placeholder_re = Regex::new(r"\{([a-zA-Z0-9_]+)\}").unwrap();
    let mut errors = Vec::new();

    for key in fr.keys() {
        if !en.contains_key(key) {
            errors.push(format!(
                "interface/textes.json:{}: key \"{key}\" missing in \"en\"",
                find_key_line(&lines, key)
            ));
        }
    }
    for key in en.keys() {
        if !fr.contains_key(key) {
            errors.push(format!(
                "interface/textes.json:{}: key \"{key}\" missing in \"fr\"",
                find_key_line(&lines, key)
            ));
        }
    }

    for (key, fr_val) in &fr {
        let Some(en_val) = en.get(key) else {
            continue;
        };
        let (Some(fr_str), Some(en_str)) = (fr_val.as_str(), en_val.as_str()) else {
            errors.push(format!(
                "interface/textes.json:{}: key \"{key}\" value must be a string in both languages",
                find_key_line(&lines, key)
            ));
            continue;
        };
        let fr_ph = sorted_placeholders(fr_str, &placeholder_re);
        let en_ph = sorted_placeholders(en_str, &placeholder_re);
        if fr_ph != en_ph {
            errors.push(format!(
                "interface/textes.json:{}: placeholder mismatch for \"{key}\" (fr: {{{}}}, en: {{{}}})",
                find_key_line(&lines, key),
                fr_ph.join(","),
                en_ph.join(",")
            ));
        }
    }

    assert!(
        errors.is_empty(),
        "textes.json parity failed ({} error(s)):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

#[test]
fn code_i18n_key_references_exist_in_textes_json() {
    let root = repo_root();
    let files = published_files(&root);
    let (fr, en, _) = load_textes(&root);

    let data_t_re = Regex::new(r#"data-t(?:-[a-z-]+)?="([^"]+)""#).unwrap();
    let js_t_re = Regex::new(r#"\bt\(\s*['"]([^'"]+)['"]"#).unwrap();
    let ps_get_re = Regex::new(r#"Get-Texte\s+['"]([^'"]+)['"]"#).unwrap();
    let ps_field_re = Regex::new(r#"\b(?:Groupe|Libelle|Aide)\s*=\s*['"]([^'"]+)['"]"#).unwrap();
    let ps_cfg_re = Regex::new(
        r#"['"](cfg\.(?:tunnel|trust_mode|funnel_port|sandbox_engine|sandbox_wsl_net)\.[a-z0-9_]+)['"]"#,
    )
    .unwrap();

    let mut errors = Vec::new();
    let mut key_refs = 0usize;

    let mut check_key = |rel: &str, line_no: usize, key: &str| {
        key_refs += 1;
        if !fr.contains_key(key) || !en.contains_key(key) {
            errors.push(format!(
                "{rel}:{line_no}: key \"{key}\" missing from interface/textes.json"
            ));
        }
    };

    for rel in &files {
        let full = root.join(rel);
        if !full.exists() {
            continue;
        }
        let is_web = rel.ends_with(".html") || rel.ends_with(".js");
        let is_ps1 = rel.ends_with(".ps1");
        if !is_web && !is_ps1 {
            continue;
        }
        let content = fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            if is_web {
                for cap in data_t_re.captures_iter(line) {
                    check_key(rel, line_no, &cap[1]);
                }
                for cap in js_t_re.captures_iter(line) {
                    check_key(rel, line_no, &cap[1]);
                }
            }
            if is_ps1 {
                for cap in ps_get_re.captures_iter(line) {
                    check_key(rel, line_no, &cap[1]);
                }
                if rel == "reglages/donnees.ps1" {
                    for cap in ps_field_re.captures_iter(line) {
                        check_key(rel, line_no, &cap[1]);
                    }
                    for cap in ps_cfg_re.captures_iter(line) {
                        check_key(rel, line_no, &cap[1]);
                    }
                }
            }
        }
    }

    assert!(key_refs > 0, "expected at least one i18n key reference");
    assert!(
        errors.is_empty(),
        "Missing i18n key references ({} error(s)):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

#[test]
fn public_changelog_contains_no_internal_decision_ids_or_harness_jargon() {
    let root = repo_root();
    let cl_path = root.join("CHANGELOG.md");
    let raw = fs::read_to_string(&cl_path).expect("failed to read CHANGELOG.md");
    let decision_re = Regex::new(r"\bD-0\d{3}\b").unwrap();
    let harness_re = Regex::new(r"\b(?:DECISIONS\.md|KANBAN\.md|hook-gardes\.py)\b").unwrap();

    let mut errors = Vec::new();
    let mut in_plain = false;
    for (idx, line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        if decision_re.is_match(line) {
            errors.push(format!(
                "CHANGELOG.md:{line_no}: internal decision ID leaked in public changelog: {trimmed}"
            ));
        }
        if trimmed.starts_with("## ") || trimmed.starts_with("### ") || trimmed.starts_with("**Technical") {
            in_plain = false;
        } else if trimmed.starts_with("**Plain") {
            in_plain = true;
        } else if in_plain && harness_re.is_match(line) {
            errors.push(format!(
                "CHANGELOG.md:{line_no}: internal harness file leaked in Plain section: {trimmed}"
            ));
        }
    }

    assert!(
        errors.is_empty(),
        "Public CHANGELOG.md contains internal jargon ({} error(s)):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

/// GitHub rejects a workflow with a duplicated key, and then runs none of its jobs.
#[test]
fn workflows_have_no_duplicated_key() {
    let key_re = Regex::new(r"^( *)(- )?([A-Za-z_-]+):(.*)$").unwrap();
    let mut errors = Vec::new();
    let dir = repo_root().join(".github/workflows");
    for entry in fs::read_dir(&dir).expect("workflows folder").flatten() {
        let text = fs::read_to_string(entry.path()).unwrap();
        let mut open: Vec<(usize, BTreeSet<String>)> = Vec::new();
        let mut block_scalar: Option<usize> = None;
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            let indent = line.len() - line.trim_start().len();
            if block_scalar.is_some_and(|at| indent > at) {
                continue;
            }
            block_scalar = None;
            let Some(caps) = key_re.captures(line) else { continue };
            let new_item = caps.get(2).is_some();
            let column = caps[1].len() + if new_item { 2 } else { 0 };
            open.retain(|(at, _)| *at < column || (*at == column && !new_item));
            if open.last().is_none_or(|(at, _)| *at != column) {
                open.push((column, BTreeSet::new()));
            }
            if !open.last_mut().unwrap().1.insert(caps[3].to_string()) {
                errors.push(format!("{}:{}: '{}' is already defined", entry.path().display(), n + 1, &caps[3]));
            }
            if matches!(caps[4].trim().chars().next(), Some('|' | '>')) {
                block_scalar = Some(caps[1].len());
            }
        }
    }
    assert!(errors.is_empty(), "duplicated workflow keys:\n{}", errors.join("\n"));
}
