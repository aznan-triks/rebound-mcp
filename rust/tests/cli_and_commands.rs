//! Real CLI subcommand execution & UI action/i18n contract tests.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use regex::Regex;
use serde_json::Value;

use common::{easy_mcp_bin, TempDir};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace parent")
        .to_path_buf()
}

#[test]
fn cli_all_subcommands_help_and_version_succeed() {
    let bin = easy_mcp_bin();
    let invocations: &[&[&str]] = &[
        &["--help"],
        &["--version"],
        &["serve", "--help"],
        &["ui", "--help"],
        &["supervisor", "--help"],
        &["sandbox", "--help"],
        &["sandbox", "start", "--help"],
        &["sandbox", "stop", "--help"],
        &["sandbox", "rotate-key", "--help"],
        &["sandbox", "check-bwrap", "--help"],
        &["sandbox", "check-wsl", "--help"],
        &["sandbox", "setup-wsl", "--help"],
        &["doctor", "--help"],
        &["init", "--help"],
        &["aistudio", "--help"],
        &["cdp", "--help"],
        &["update", "--help"],
    ];

    for args in invocations {
        let out = Command::new(&bin)
            .args(*args)
            .output()
            .unwrap_or_else(|e| panic!("failed to run easy-mcp {:?}: {e}", args));
        assert!(
            out.status.success(),
            "easy-mcp {:?} failed (code {:?}): stderr={}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.trim().is_empty(),
            "easy-mcp {:?} produced empty stdout",
            args
        );
    }
}

#[test]
fn cli_init_doctor_and_rotate_key_execute_with_real_effects() {
    let bin = easy_mcp_bin();
    let cfg_dir = TempDir::new("easymcp-cli-cmd");
    let cfg_str = cfg_dir.path.to_string_lossy().to_string();

    // 1. `init` configures Cloudflare + none engine + undoable trust in isolated config dir
    let init_out = Command::new(&bin)
        .args([
            "--config-dir",
            &cfg_str,
            "init",
            "--tunnel",
            "cloudflare",
            "--engine",
            "none",
            "--trust",
            "undoable",
            "--lang",
            "fr",
            "--mark-onboarded",
            "--json",
        ])
        .env("EASY_MCP_NO_TS_BOUNCE", "1")
        .output()
        .expect("run init");
    assert!(
        init_out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    let init_json: Value = serde_json::from_slice(&init_out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON from init: {e}\n{}", String::from_utf8_lossy(&init_out.stdout)));
    assert!(init_json["actions"].is_array(), "missing actions array: {init_json}");

    let cfg_file = cfg_dir.path.join("config.json");
    assert!(cfg_file.is_file(), "init did not write config.json");
    let cfg_val: Value = serde_json::from_str(&fs::read_to_string(&cfg_file).unwrap()).unwrap();
    assert_eq!(cfg_val["tunnel"], "cloudflare");
    assert_eq!(cfg_val["trustMode"], "undoable");

    // 2. `doctor --json` reads back the configured tunnel and environment capabilities
    let doc_out = Command::new(&bin)
        .args(["--config-dir", &cfg_str, "doctor", "--json"])
        .env("EASY_MCP_NO_TS_BOUNCE", "1")
        .output()
        .expect("run doctor --json");
    assert!(
        doc_out.status.success(),
        "doctor --json failed: {}",
        String::from_utf8_lossy(&doc_out.stderr)
    );
    let doc_json: Value = serde_json::from_slice(&doc_out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON from doctor: {e}"));
    assert_eq!(doc_json["configured"]["tunnel"], "cloudflare");
    assert!(doc_json["environment"]["cloudflaredInstalled"].is_boolean());
    assert!(doc_json["environment"]["recommendedTunnel"].as_str().is_some_and(|s| !s.is_empty()));

    // 3. `sandbox rotate-key` creates and rotates the persistent MCP token
    let rot1 = Command::new(&bin)
        .args(["--config-dir", &cfg_str, "sandbox", "rotate-key"])
        .env_remove("EASY_MCP_TOKEN")
        .output()
        .expect("run rotate-key #1");
    assert!(rot1.status.success(), "rotate-key #1 failed");
    let tok_file = cfg_dir.path.join("token");
    let tok1 = fs::read_to_string(&tok_file).expect("token missing after rotate-key #1");
    assert!(tok1.trim().len() >= 16, "token too short: {}", tok1.trim().len());

    let rot2 = Command::new(&bin)
        .args(["--config-dir", &cfg_str, "sandbox", "rotate-key"])
        .env_remove("EASY_MCP_TOKEN")
        .output()
        .expect("run rotate-key #2");
    assert!(rot2.status.success(), "rotate-key #2 failed");
    let tok2 = fs::read_to_string(&tok_file).expect("token missing after rotate-key #2");
    assert_ne!(tok1.trim(), tok2.trim(), "rotate-key did not generate a new token");
}

#[test]
fn all_html_data_actions_have_rust_handlers_and_cloudflare_i18n_parity() {
    let root = repo_root();
    let html = fs::read_to_string(root.join("interface/index.html")).expect("read index.html");
    let actions_rs =
        fs::read_to_string(root.join("rust/src/ui/actions.rs")).expect("read actions.rs");
    let textes: Value = serde_json::from_str(
        &fs::read_to_string(root.join("interface/textes.json")).expect("read textes.json"),
    )
    .expect("parse textes.json");

    let html_re = Regex::new(r#"data-action="([^"]+)""#).unwrap();
    let html_actions: BTreeSet<String> = html_re
        .captures_iter(&html)
        .map(|c| c[1].to_string())
        .collect();
    assert!(!html_actions.is_empty(), "expected data-action attributes in index.html");

    let rs_re = Regex::new(r#"(?m)^\s*"([a-z0-9-]+)"\s*=>"#).unwrap();
    let rs_actions: BTreeSet<String> = rs_re
        .captures_iter(&actions_rs)
        .map(|c| c[1].to_string())
        .collect();

    let missing: Vec<String> = html_actions.difference(&rs_actions).cloned().collect();
    assert!(
        missing.is_empty(),
        "HTML data-action(s) missing handler in rust/src/ui/actions.rs: {:?}",
        missing
    );

    // Cloudflare guide & palette keys must exist and be non-empty in both FR and EN
    let required_keys = [
        "cfg.tunnel.help",
        "ui.guide.tun_cf_title",
        "ui.guide.tun_cf_desc",
        "ui.guide.cf_box_title",
        "ui.guide.cf_status_installed",
        "ui.guide.cf_status_ondemand",
        "ui.guide.cf_step1",
        "ui.guide.cf_step2",
        "ui.guide.cf_step3",
        "ui.guide.cf_step4",
        "ui.palette.cmd_reconnect_tunnel",
        "srv.act.restored",
    ];
    for lang in ["fr", "en"] {
        let dict = textes[lang]
            .as_object()
            .unwrap_or_else(|| panic!("missing {lang} dictionary in textes.json"));
        for k in required_keys {
            let val = dict
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert!(
                !val.trim().is_empty(),
                "missing or empty i18n key {lang}.{k}"
            );
        }
    }
}
