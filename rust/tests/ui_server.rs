//! E2E integration tests for `easy-mcp ui --no-browser` migrated from `test-rust.js` section 6.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};

use common::{easy_mcp_bin, free_port, ServerOptions, TempDir, TestServer};

struct TestUiServer {
    child: Child,
    url: String,
    base_url: String,
    token: String,
    client: Client,
}

impl TestUiServer {
    fn start(home: &Path) -> Self {
        let mut cmd = Command::new(easy_mcp_bin());
        cmd.args(["ui", "--no-browser"])
            .env_remove("REBOUND_MCP_HOME")
            .env_remove("EASY_MCP_HOME")
            .env_remove("REBOUND_MCP_DEBUG")
            .env_remove("EASY_MCP_DEBUG")
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("XDG_DATA_HOME", home)
            .env("LOCALAPPDATA", home)
            .env("EASY_MCP_NO_TS_BOUNCE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().expect("failed to spawn easy-mcp ui");
        let stdout = child.stdout.take().expect("missing UI stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .expect("failed to read UI server URL from stdout");
        let url = line.trim().to_string();
        assert!(
            url.starts_with("http://127.0.0.1:"),
            "unexpected UI stdout URL: {url}"
        );
        let parsed = url::Url::parse(&url).expect("invalid UI URL");
        let token = parsed
            .query_pairs()
            .find(|(k, _)| k == "t")
            .map(|(_, v)| v.to_string())
            .expect("missing ?t= token in UI URL");
        let base_url = format!(
            "{}://{}:{}",
            parsed.scheme(),
            parsed.host_str().unwrap(),
            parsed.port().unwrap()
        );
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();

        Self {
            child,
            url,
            base_url,
            token,
            client,
        }
    }

    async fn get_json(&self, path: &str) -> Value {
        self.client
            .get(format!("{}{path}", self.base_url))
            .header("X-Token", &self.token)
            .send()
            .await
            .unwrap_or_else(|e| panic!("GET {path} failed: {e}"))
            .json()
            .await
            .unwrap_or_else(|e| panic!("invalid JSON from GET {path}: {e}"))
    }

    async fn post_json(&self, path: &str, body: Value) -> Value {
        self.client
            .post(format!("{}{path}", self.base_url))
            .header("X-Token", &self.token)
            .json(&body)
            .send()
            .await
            .unwrap_or_else(|e| panic!("POST {path} failed: {e}"))
            .json()
            .await
            .unwrap_or_else(|e| panic!("invalid JSON from POST {path}: {e}"))
    }
}

impl Drop for TestUiServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn ui_server_core_settings_ide_mode_and_permanent_folders() {
    let proj = TempDir::new("easymcp-ui-proj");
    proj.write("hello.txt", "hello\n");
    proj.write("proj-private-note.txt", "top-private\n");

    let srv = TestServer::start_with("ui-mcp", proj, ServerOptions::default()).await;
    let init = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "UiTester" } }),
            None,
        )
        .await;
    let sid = init.session_id.expect("missing session id");

    let ui = TestUiServer::start(&srv.home.path);

    // 1. HTML + Favicon + auth gates + headless show-window
    let html_resp = ui.client.get(format!("{}/", ui.base_url)).send().await.unwrap();
    assert_eq!(html_resp.status().as_u16(), 200);
    let html_txt = html_resp.text().await.unwrap();
    assert!(html_txt.contains("<title>rebound-mcp</title>"));

    let fav_resp = ui
        .client
        .get(format!("{}/favicon.ico", ui.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(fav_resp.status().as_u16(), 200);
    let fav_bytes = fav_resp.bytes().await.unwrap();
    assert!(fav_bytes.len() > 64 && &fav_bytes[..4] == &[0, 0, 1, 0]);

    let mod_resp = ui
        .client
        .get(format!("{}/modules/integrate.js", ui.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(mod_resp.status().as_u16(), 200);
    let mod_text = mod_resp.text().await.unwrap();
    assert!(mod_text.contains("export async function rendrePanneauIntegrer"));

    let ms_full = ui.get_json("/api/multi-sync?mode=full").await;
    assert_eq!(ms_full["ok"], Value::Bool(true));
    assert_eq!(ms_full["mode"], json!("full"));
    assert!(ms_full["items"].is_array());
    let ms_act = ui.get_json("/api/multi-sync?mode=activity").await;
    assert_eq!(ms_act["ok"], Value::Bool(true));
    assert_eq!(ms_act["mode"], json!("activity"));
    assert!(ms_act["active"].is_array());

    assert_eq!(
        ui.client
            .get(format!("{}/api/etat", ui.base_url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        ui.client
            .post(format!("{}/api/show-window", ui.base_url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    let show_win = ui.post_json("/api/show-window", json!({})).await;
    assert_eq!(show_win["ok"], Value::Bool(true));
    assert_eq!(show_win["native"], Value::Bool(false));

    // 2. Single-instance check: second `ui --no-browser` reuses existing UI server
    let second = Command::new(easy_mcp_bin())
        .args(["ui", "--no-browser"])
        .env("HOME", &srv.home.path)
        .env("USERPROFILE", &srv.home.path)
        .env("XDG_DATA_HOME", &srv.home.path)
        .env("LOCALAPPDATA", &srv.home.path)
        .output()
        .expect("failed to run second ui instance");
    assert!(second.status.success());
    assert_eq!(String::from_utf8_lossy(&second.stdout).trim(), ui.url);

    // 3. /api/config schema & settings toggles
    let cfg = ui.get_json("/api/config").await;
    let champs = cfg["champs"].as_array().expect("missing champs");
    let keys: Vec<&str> = champs.iter().filter_map(|c| c["k"].as_str()).collect();
    let uniq: BTreeSet<&str> = keys.iter().copied().collect();
    assert!(keys.len() >= 40, "expected >= 40 config fields, got {}", keys.len());
    assert_eq!(uniq.len(), keys.len(), "duplicate keys in /api/config");
    assert!(champs.iter().all(|c| {
        c["libelle"]
            .as_str()
            .is_some_and(|l| !l.is_empty() && !l.starts_with("cfg."))
    }));
    assert!(cfg["themes"].is_array());

    for (key, v1, v2) in [
        ("easy:ui.trayIcon", "False", "True"),
        ("easy:tailscaleRefreshOnLaunch", "False", "True"),
        ("easy:autoCleanDeadRootFunnel", "True", "False"),
        // A profile this computer does not have stays shown as chosen, and a number stays a name.
        ("easy:agentTabsProfile", "Agents of mine", ""),
        ("easy:agentTabsProfile", "29", ""),
    ] {
        assert_eq!(ui.post_json("/api/reglages", json!({ key: v1 })).await["ok"], Value::Bool(true));
        let c1 = ui.get_json("/api/config").await;
        let got1 = c1["champs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["k"] == key)
            .and_then(|c| c["valeur"].as_str());
        assert_eq!(got1, Some(v1), "toggle {key} -> {v1}");
        assert_eq!(ui.post_json("/api/reglages", json!({ key: v2 })).await["ok"], Value::Bool(true));
    }

    assert_eq!(
        ui.post_json("/api/reglages", json!({ "easy:rules.instructionsFile": "AGENTS.md" })).await["ok"],
        Value::Bool(true)
    );
    assert_eq!(
        ui.post_json("/api/reglages", json!({ "easy:rules.instructionsFile": "" })).await["ok"],
        Value::Bool(true)
    );

    // 4. Dynamic external folders & live MCP hot-reload
    let ext1 = TempDir::new("easymcp-ext1");
    let ext2 = TempDir::new("easymcp-ext2");
    ext1.write("hot.txt", "hot-reloaded-ok");
    let save_ok = ui
        .post_json(
            "/api/reglages",
            json!({
                "easy:lecture": json!({
                    "docs": ext1.path.to_string_lossy(),
                    "shared_notes": ext2.path.to_string_lossy()
                }).to_string()
            }),
        )
        .await;
    assert_eq!(save_ok["ok"], Value::Bool(true));
    let save_bad = ui
        .post_json(
            "/api/reglages",
            json!({
                "easy:lecture": json!({ "bad alias!": ext1.path.to_string_lossy() }).to_string()
            }),
        )
        .await;
    assert_eq!(save_bad["ok"], Value::Bool(false));

    let hot_read = srv
        .call_tool("read_file", json!({ "path": "@docs/hot.txt" }), Some(&sid))
        .await;
    assert!(hot_read.contains("hot-reloaded-ok"), "hot reload failed: {hot_read}");

    // 5. /api/mcp discovers running MCP instance
    let mcp_info = ui.get_json("/api/mcp").await;
    assert_eq!(mcp_info["enMarche"], Value::Bool(true));
    assert_eq!(mcp_info["port"], json!(srv.port));
    assert!(mcp_info["appels"].is_number() && mcp_info["derniers"].is_array());

    // 6. Studio IDE Mode E2E (create, read hash, write, conflict, exec with MCP shell off, rename, delete)
    let ide_create = ui
        .post_json(
            "/api/studio-file-op",
            json!({ "port": srv.port, "op": "create", "path": "ide-demo.txt" }),
        )
        .await;
    assert_eq!(ide_create["ok"], Value::Bool(true));
    let ide_read0 = ui
        .get_json(&format!("/api/scene-file?port={}&path=ide-demo.txt&raw=1", srv.port))
        .await;
    let hash0 = ide_read0["hash"].as_str().expect("missing hash0");
    assert_eq!(hash0.len(), 64);

    let ide_write1 = ui
        .post_json(
            "/api/studio-write",
            json!({
                "port": srv.port,
                "path": "ide-demo.txt",
                "content": "hello studio ide\n",
                "expectedHash": hash0
            }),
        )
        .await;
    assert_eq!(ide_write1["ok"], Value::Bool(true));
    assert!(ide_write1["changeId"].as_i64().unwrap_or(0) > 0);

    let ide_conflict = ui
        .post_json(
            "/api/studio-write",
            json!({
                "port": srv.port,
                "path": "ide-demo.txt",
                "content": "stale overwrite",
                "expectedHash": hash0
            }),
        )
        .await;
    assert_eq!(ide_conflict["ok"], Value::Bool(false));
    assert_eq!(ide_conflict["conflict"], Value::Bool(true));

    let ide_exec = ui
        .post_json(
            "/api/studio-exec",
            json!({ "port": srv.port, "command": "echo studio-ide-cmd-ok", "waitMs": 4000 }),
        )
        .await;
    assert_eq!(ide_exec["ok"], Value::Bool(true));
    assert!(ide_exec["output"]
        .as_str()
        .unwrap_or("")
        .contains("studio-ide-cmd-ok"));

    let ide_rename = ui
        .post_json(
            "/api/studio-file-op",
            json!({ "port": srv.port, "op": "rename", "path": "ide-demo.txt", "newPath": "ide-renamed.txt" }),
        )
        .await;
    assert_eq!(ide_rename["ok"], Value::Bool(true));
    let ide_del = ui
        .post_json(
            "/api/studio-file-op",
            json!({ "port": srv.port, "op": "delete", "path": "ide-renamed.txt" }),
        )
        .await;
    assert_eq!(ide_del["ok"], Value::Bool(true));
    assert!(!srv.proj.exists("ide-renamed.txt"));

    // 7. Permanent folders CRUD & link safety
    let perm_dir = TempDir::new("rebound-perm");
    let perm_add = ui
        .post_json(
            "/api/action",
            json!({
                "nom": "ajouter-permanente",
                "dossier": perm_dir.path.to_string_lossy(),
                "slug": "Mon Dossier",
                "demarrer": false,
                "autostart": true
            }),
        )
        .await;
    assert_eq!(perm_add["ok"], Value::Bool(true));
    let mcp_after = ui.get_json("/api/mcp").await;
    let perm_item = mcp_after["permanentes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["slug"] == "mon-dossier")
        .expect("permanent item missing");
    assert!(perm_item.get("token").is_none(), "token must not leak in /api/mcp");
    let perm_id = perm_item["id"].as_str().unwrap().to_string();

    let copy_stopped = ui
        .post_json("/api/action", json!({ "nom": "lien-permanente", "id": perm_id }))
        .await;
    assert_eq!(copy_stopped["ok"], Value::Bool(false));

    assert_eq!(
        ui.post_json(
            "/api/action",
            json!({ "nom": "basculer-autostart", "id": perm_id, "autostart": false })
        )
        .await["ok"],
        Value::Bool(true)
    );
    assert_eq!(
        ui.post_json("/api/action", json!({ "nom": "supprimer-permanente", "id": perm_id }))
            .await["ok"],
        Value::Bool(true)
    );

    // 8. /api/env & /api/prefs
    let env_resp = ui.get_json("/api/env").await;
    assert!(env_resp["os"].is_string() && env_resp["recommendedEngine"].is_string());
    let prefs = ui
        .post_json(
            "/api/prefs",
            json!({ "onboardingDone": true, "settingsView": "all", "projectsSort": "nom-asc" }),
        )
        .await;
    assert_eq!(prefs["ok"], Value::Bool(true));
    assert_eq!(prefs["prefs"]["projectsSort"], "nom-asc");

    // 9. Non-rebound TCP occupant on permanent port is refused safely without killing it
    let orphan_dir = TempDir::new("rebound-orphan");
    let orphan_port = free_port();
    let perm_json_path = srv.home.path.join(".easy-mcp/permanent-instances.json");
    fs::write(
        &perm_json_path,
        serde_json::to_string_pretty(&json!([{
            "id": "orphan01",
            "slug": "orphan-test",
            "folder": orphan_dir.path.to_string_lossy(),
            "port": orphan_port,
            "token": "orphantok123456",
            "autostart": false
        }]))
        .unwrap(),
    )
    .unwrap();
    let blocker = TcpListener::bind(("127.0.0.1", orphan_port)).expect("bind blocker");
    let blocked_start = ui
        .post_json(
            "/api/action",
            json!({ "nom": "demarrer-permanente", "id": "orphan01" }),
        )
        .await;
    assert_eq!(blocked_start["ok"], Value::Bool(false));
    drop(blocker);

    // 9b. Another project's server sits on the port of a stopped one: acting on the stopped one never touches it
    let neighbour_proj = TempDir::new("rebound-neighbour");
    let neighbour_port = free_port();
    let mut neighbour = Command::new(easy_mcp_bin())
        .args(["serve", &neighbour_proj.path.to_string_lossy(), "--port", &neighbour_port.to_string(), "--no-tunnel", "--no-open"])
        .env("HOME", &srv.home.path)
        .env("USERPROFILE", &srv.home.path)
        .env("LOCALAPPDATA", &srv.home.path)
        .env("XDG_DATA_HOME", &srv.home.path)
        .env("EASY_MCP_NO_TS_BOUNCE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let neighbour_admin = srv.home.path.join(format!(".easy-mcp/admin-{neighbour_port}.json"));
    for _ in 0..200 {
        if neighbour_admin.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(neighbour_admin.exists(), "neighbour server did not start");
    fs::write(
        &perm_json_path,
        json!([{
            "id": "stopped1", "slug": "stopped-test", "folder": orphan_dir.path.to_string_lossy(),
            "port": neighbour_port, "token": "stoppedtok123456", "autostart": false
        }])
        .to_string(),
    )
    .unwrap();
    let _ = ui.post_json("/api/action", json!({ "nom": "arreter-permanente", "id": "stopped1" })).await;
    assert!(neighbour.try_wait().unwrap().is_none(), "stopping a project ended its neighbour");

    // 9c. Its own server: "stopped" is only said once the process is really gone
    fs::write(
        &perm_json_path,
        json!([{
            "id": "running1", "slug": "running-test", "folder": neighbour_proj.path.to_string_lossy(),
            "port": neighbour_port, "token": "runningtok123456", "autostart": false
        }])
        .to_string(),
    )
    .unwrap();
    let stopped = ui.post_json("/api/action", json!({ "nom": "arreter-permanente", "id": "running1" })).await;
    let gone = neighbour.try_wait().unwrap().is_some();
    let _ = neighbour.kill();
    let _ = neighbour.wait();
    assert_eq!(stopped["ok"], Value::Bool(true), "{stopped}");
    assert!(gone, "answered stopped while the server still runs");

    // 9d. A save that cannot be written says so
    let _ = fs::remove_file(&perm_json_path);
    fs::create_dir_all(perm_json_path.join("not-a-file")).unwrap();
    let unsaved_dir = TempDir::new("rebound-unsaved");
    let unsaved = ui
        .post_json(
            "/api/action",
            json!({ "nom": "ajouter-permanente", "dossier": unsaved_dir.path.to_string_lossy(), "slug": "unsaved", "demarrer": false }),
        )
        .await;
    fs::remove_dir_all(&perm_json_path).unwrap();
    assert_eq!(unsaved["ok"], Value::Bool(false), "{unsaved}");
    let _ = fs::remove_file(&perm_json_path);

    // 10. Per-project config inheritance, overrides, hot-reload, preset & reset
    let proj_str = srv.proj.path.to_string_lossy().to_string();
    let enc_proj = percent_encoding::utf8_percent_encode(
        &proj_str,
        percent_encoding::NON_ALPHANUMERIC,
    )
    .to_string();
    let cfg_before = ui.get_json(&format!("/api/config?project={enc_proj}")).await;
    assert_eq!(cfg_before["scope"], "project");
    assert_eq!(cfg_before["overrideCount"], 0);

    let save_ov = ui
        .post_json(
            "/api/reglages",
            json!({
                "_project": proj_str,
                "easy:rules.blockedPaths": "proj-private-note.txt",
                "easy:trustMode": "undoable",
                "bac:moteur": "custom",
                "bac:binaireConteneur": "finch"
            }),
        )
        .await;
    assert_eq!(save_ov["ok"], Value::Bool(true));
    let blocked_rd = srv
        .call_tool("read_file", json!({ "path": "proj-private-note.txt" }), Some(&sid))
        .await;
    assert!(
        blocked_rd.to_lowercase().contains("blocked by rules"),
        "project override did not hot-reload: {blocked_rd}"
    );

    let preset_audit = ui
        .post_json("/api/reglages", json!({ "_project": proj_str, "_preset": "audit" }))
        .await;
    assert_eq!(preset_audit["ok"], Value::Bool(true));
    let cfg_audit = ui.get_json(&format!("/api/config?project={enc_proj}")).await;
    let ro_val = cfg_audit["champs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["k"] == "easy:readOnly")
        .and_then(|c| c["valeur"].as_str());
    assert_eq!(ro_val, Some("True"));

    assert_eq!(
        ui.post_json("/api/reglages", json!({ "_project": proj_str, "_resetAll": true }))
            .await["ok"],
        Value::Bool(true)
    );
}

#[tokio::test]
async fn settings_saved_at_the_same_time_are_all_kept() {
    let home = TempDir::new("saves-home");
    let ui = TestUiServer::start(&home.path);
    let (rules, tray) = ("easy:rules.instructionsFile", "easy:ui.trayIcon");
    for round in 0..12 {
        let file = format!("RULES-{round}.md");
        let icon = if round % 2 == 0 { "False" } else { "True" };
        let clean = if round % 3 == 0 { "False" } else { "True" };
        let answers = futures_util::future::join_all([
            ui.post_json("/api/reglages", json!({ rules: file })),
            ui.post_json("/api/reglages", json!({ tray: icon })),
            ui.post_json("/api/reglages", json!({ "easy:autoCleanDeadRootFunnel": clean })),
            ui.post_json("/api/prefs", json!({ "showTree": round % 2 == 0 })),
            ui.post_json("/api/prefs", json!({ "showTerminal": round % 3 == 0 })),
        ])
        .await;
        assert!(answers.iter().all(|a| a["ok"] == true), "{answers:?}");
        let cfg = ui.get_json("/api/config").await;
        let kept = |key: &str| cfg["champs"].as_array().unwrap_or_else(|| panic!("round {round}: {cfg}")).iter().find(|c| c["k"] == key).unwrap_or_else(|| panic!("round {round}: no {key}"))["valeur"].clone();
        let seen = [kept(rules), kept(tray), kept("easy:autoCleanDeadRootFunnel")];
        assert_eq!(seen, [json!(file), json!(icon), json!(clean)], "round {round}");
        let disk: Value = serde_json::from_slice(&fs::read(home.path.join(".easy-mcp/interface.json")).unwrap()).unwrap();
        assert_eq!((&disk["showTree"], &disk["showTerminal"]), (&json!(round % 2 == 0), &json!(round % 3 == 0)), "round {round}");
    }
}

#[tokio::test]
async fn undo_all_reaches_every_change_and_a_damaged_config_never_replaces_its_good_copy() {
    let srv = TestServer::start_with("undo-all", TempDir::new("undo-all-proj"), ServerOptions::default()).await;
    let ui = TestUiServer::start(&srv.home.path);

    // The dashboard lists the last 8 changes; "undo all" is about all of them.
    for i in 0..10 {
        let out = srv.call_tool("write_file", json!({ "path": format!("f{i}.txt"), "content": "x" }), None).await;
        assert!(out.contains("Wrote"), "{out}");
    }
    let info = ui.get_json(&format!("/api/mcp?port={}", srv.port)).await;
    assert_eq!(info["changementsActifs"], json!(10), "{info}");
    let undone = ui.post_json("/api/mcp-annuler-tout", json!({ "port": srv.port })).await;
    assert_eq!((&undone["count"], &undone["total"]), (&json!(10), &json!(10)), "{undone}");
    assert!((0..10).all(|i| !srv.proj.exists(&format!("f{i}.txt"))));

    // A profile applied to every project says so, with the name the user reads on the button.
    let preset = ui.post_json("/api/reglages", json!({ "_preset": "dev" })).await;
    let said = preset["message"].as_str().unwrap_or("");
    assert!(preset["ok"] == true && !said.contains("\"dev\"") && !said.contains("\u{ab} dev \u{bb}"), "{preset}");
    let for_one = ui
        .post_json("/api/reglages", json!({ "_preset": "dev", "_project": srv.proj.path.to_string_lossy() }))
        .await;
    assert_ne!(for_one["message"], preset["message"]);

    // The previous settings stay next to the file; damaged ones never take their place.
    let cfg = srv.home.path.join(".easy-mcp/config.json");
    let bak = cfg.with_extension("json.bak");
    assert_eq!(ui.post_json("/api/reglages", json!({ "easy:trustMode": "standard" })).await["ok"], Value::Bool(true));
    let good = fs::read(&bak).unwrap();
    fs::write(&cfg, "{ broken").unwrap();
    for body in [json!({ "easy:trustMode": "full" }), json!({ "_preset": "audit" })] {
        let refused = ui.post_json("/api/reglages", body).await;
        assert_eq!(refused["ok"], Value::Bool(false), "{refused}");
    }
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "{ broken");
    assert_eq!(fs::read(&bak).unwrap(), good);

    // Same for a preference: "ok" is only said once it is on disk.
    let prefs = srv.home.path.join(".easy-mcp/interface.json");
    let _ = fs::remove_file(&prefs);
    fs::create_dir_all(prefs.join("in-the-way")).unwrap();
    for (route, body) in [("/api/langue", json!({ "langue": "en" })), ("/api/favoris", json!({ "favoris": ["C:/x"] })), ("/api/prefs", json!({ "density": "compact" }))] {
        let refused = ui.post_json(route, body).await;
        assert_eq!(refused["ok"], Value::Bool(false), "{route}: {refused}");
    }
}

#[tokio::test]
async fn ui_action_restaurer_and_reparer_tunnel_work_cleanly() {
    let home = TempDir::new("easymcp-ui-restore");
    let cfg_dir = home.path.join(".easy-mcp");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        cfg_dir.join("config.json"),
        serde_json::to_string_pretty(&json!({ "tunnel": "cloudflare", "trustMode": "undoable" })).unwrap(),
    )
    .unwrap();

    let ui = TestUiServer::start(&home.path);

    // Modify tunnel setting from cloudflare -> none
    let save_res = ui
        .post_json("/api/reglages", json!({ "easy:tunnel": "none" }))
        .await;
    assert_eq!(save_res["ok"], Value::Bool(true));

    let cfg_after_edit = ui.get_json("/api/config").await;
    let tunnel_edited = cfg_after_edit["champs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["k"] == "easy:tunnel")
        .and_then(|c| c["valeur"].as_str());
    assert_eq!(tunnel_edited, Some("none"));

    // Click "Restore initial settings" (`data-action="restaurer"`)
    let restore_res = ui
        .post_json("/api/action", json!({ "nom": "restaurer" }))
        .await;
    assert_eq!(restore_res["ok"], Value::Bool(true), "restaurer failed: {restore_res}");
    assert_eq!(restore_res["recharger"], Value::Bool(true));

    let cfg_restored = ui.get_json("/api/config").await;
    let tunnel_restored = cfg_restored["champs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["k"] == "easy:tunnel")
        .and_then(|c| c["valeur"].as_str());
    assert_eq!(tunnel_restored, Some("cloudflare"));

    // `reparer-tunnel` (global and targeted) returns structured response, never unknown_action
    let rep_all = ui
        .post_json("/api/action", json!({ "nom": "reparer-tunnel" }))
        .await;
    assert_eq!(rep_all["ok"], Value::Bool(false));
    assert_eq!(rep_all["repaired"], json!(0));
    assert!(
        !rep_all["message"].as_str().unwrap_or("").to_lowercase().contains("unknown"),
        "unexpected unknown action response: {rep_all}"
    );

    let rep_id = ui
        .post_json("/api/action", json!({ "nom": "reparer-tunnel", "id": "missing-id" }))
        .await;
    assert_eq!(rep_id["ok"], Value::Bool(false));
    assert_eq!(rep_id["repaired"], json!(0));
}

#[tokio::test]
async fn ui_project_tunnel_override_and_reset_work_cleanly() {
    let home = TempDir::new("easymcp-ui-tunnel-proj");
    let proj = TempDir::new("easymcp-ui-tunnel-target");
    let cfg_dir = home.path.join(".easy-mcp");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        cfg_dir.join("config.json"),
        serde_json::to_string_pretty(&json!({ "tunnel": "funnel" })).unwrap(),
    )
    .unwrap();

    let ui = TestUiServer::start(&home.path);
    let proj_str = proj.path.to_string_lossy().to_string();

    let save_res = ui
        .post_json(
            "/api/reglages",
            json!({ "_project": proj_str, "easy:tunnel": "none" }),
        )
        .await;
    assert_eq!(save_res["ok"], Value::Bool(true));

    let reset_key = ui
        .post_json(
            "/api/reglages",
            json!({ "_project": proj_str, "_resetKey": "easy:tunnel" }),
        )
        .await;
    assert_eq!(reset_key["ok"], Value::Bool(true));
    assert_eq!(reset_key["recharger"], Value::Bool(true));

    let reset_all = ui
        .post_json(
            "/api/reglages",
            json!({ "_project": proj_str, "_resetAll": true }),
        )
        .await;
    assert_eq!(reset_all["ok"], Value::Bool(true));
}

#[tokio::test]
async fn ui_recordings_library_persists_supports_range_and_actions() {
    let home = TempDir::new("easymcp-ui-recordings");
    let ui = TestUiServer::start(&home.path);

    let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let up = ui
        .client
        .post(format!("{}/api/film", ui.base_url))
        .header("X-Token", &ui.token)
        .header("X-Film-Project", "demo-app")
        .header("X-Film-Mode", "replay")
        .header("X-Film-Duration-Ms", "4200")
        .header("X-Film-Ext", "webm")
        .header("X-Film-Compress", "0")
        .body(payload.to_vec())
        .send()
        .await
        .expect("POST /api/film failed");
    assert_eq!(up.status().as_u16(), 200);
    let up_json: Value = up.json().await.unwrap();
    let rec_id = up_json["id"].as_str().expect("missing recording id").to_string();
    assert_eq!(up_json["meta"]["mode"], "replay");
    assert_eq!(up_json["meta"]["status"], "ready");

    // Listed via GET /api/films
    let list = ui.get_json("/api/films").await;
    assert_eq!(list["ok"], true);
    assert_eq!(list["count"], 1);
    assert_eq!(list["recordings"][0]["id"], rec_id);

    // Repeated GET /api/film-fichier?variant=raw NEVER deletes the file, and supports HTTP Range 206
    let dl1 = ui
        .client
        .get(format!("{}/api/film-fichier?id={rec_id}&variant=raw&t={}", ui.base_url, ui.token))
        .send()
        .await
        .unwrap();
    assert_eq!(dl1.status().as_u16(), 200);
    assert_eq!(dl1.bytes().await.unwrap().as_ref(), payload);

    let dl2 = ui
        .client
        .get(format!("{}/api/film-fichier?id={rec_id}&variant=raw&t={}", ui.base_url, ui.token))
        .header("Range", "bytes=10-19")
        .send()
        .await
        .unwrap();
    assert_eq!(dl2.status().as_u16(), 206);
    assert_eq!(dl2.bytes().await.unwrap().as_ref(), &payload[10..20]);

    // Pin, rename, and explicit delete via POST /api/film-action
    let pinned = ui
        .post_json("/api/film-action", json!({ "action": "pin", "id": rec_id }))
        .await;
    assert_eq!(pinned["ok"], true);
    assert_eq!(pinned["meta"]["pinned"], true);

    let renamed = ui
        .post_json(
            "/api/film-action",
            json!({ "action": "rename", "id": rec_id, "title": "Release replay" }),
        )
        .await;
    assert_eq!(renamed["ok"], true);
    assert_eq!(renamed["meta"]["title"], "Release replay");

    let deleted = ui
        .post_json("/api/film-action", json!({ "action": "delete", "id": rec_id }))
        .await;
    assert_eq!(deleted["ok"], true);

    let list_after = ui.get_json("/api/films").await;
    assert_eq!(list_after["count"], 0);
}

#[tokio::test]
async fn ui_integrations_snippets_embed_validation_and_disconnect_auto() {
    let proj = TempDir::new("easymcp-int-proj");
    proj.write("readme.txt", "ok\n");
    let srv = TestServer::start_with("int-mcp", proj, ServerOptions::default()).await;
    let ui = TestUiServer::start(&srv.home.path);

    // 1. /api/snippets includes running ad-hoc instance in projects[] with folder & populates desktop snippets locally
    let snips = ui.get_json(&format!("/api/snippets?port={}", srv.port)).await;
    let local_url = snips["localMcpUrl"].as_str().unwrap_or("");
    assert!(local_url.starts_with("http://127.0.0.1:"), "expected localMcpUrl, got {snips}");
    assert!(
        snips["claudeDesktop"].as_str().unwrap_or("").contains(local_url),
        "claudeDesktop snippet must include local URL when no tunnel is set"
    );
    assert!(
        snips["vscode"].as_str().unwrap_or("").contains(local_url),
        "vscode snippet must include local URL when no tunnel is set"
    );
    let projects = snips["projects"].as_array().expect("projects array");
    let live_entry = projects
        .iter()
        .find(|p| p["port"].as_u64() == Some(srv.port as u64))
        .expect("ad-hoc live instance must appear in /api/snippets projects");
    assert_eq!(live_entry["active"], Value::Bool(true));
    assert!(
        !live_entry["folder"].as_str().unwrap_or("").is_empty(),
        "project entry should carry folder path"
    );

    // 2. /api/embed/catalog also lists live ad-hoc instance
    let catalog = ui.get_json("/api/embed/catalog").await;
    assert!(
        catalog["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["port"].as_u64() == Some(srv.port as u64) && p["active"] == Value::Bool(true)),
        "ad-hoc live instance must appear in /api/embed/catalog"
    );

    // 3. sauver-embed-config rejects invalid ports (1..1023 or >65535) instead of silently ignoring them
    let bad_port = ui
        .post_json(
            "/api/action",
            json!({
                "nom": "sauver-embed-config",
                "port": 80,
                "host": "127.0.0.1",
                "embedOrigins": "https://dash.example.com",
                "corsOrigins": "",
                "allowedHosts": ""
            }),
        )
        .await;
    assert_eq!(bad_port["ok"], Value::Bool(false), "port 80 must be rejected: {bad_port}");

    // Saving with port=0 (unchanged default) must succeed with restartRequired=false
    let good_cfg = ui
        .post_json(
            "/api/action",
            json!({
                "nom": "sauver-embed-config",
                "port": 0,
                "host": "127.0.0.1",
                "embedOrigins": "https://dash.example.com",
                "corsOrigins": "https://dash.example.com",
                "allowedHosts": "rebound.example.com"
            }),
        )
        .await;
    assert_eq!(good_cfg["ok"], Value::Bool(true));
    assert_eq!(good_cfg["restartRequired"], Value::Bool(false));

    // Changing port to a new valid fixed port reports restartRequired=true
    let fixed_port = ui
        .post_json(
            "/api/action",
            json!({
                "nom": "sauver-embed-config",
                "port": 9495,
                "host": "127.0.0.1"
            }),
        )
        .await;
    assert_eq!(fixed_port["ok"], Value::Bool(true));
    assert_eq!(fixed_port["restartRequired"], Value::Bool(true));

    // 4. aistudio-disconnect with browser="auto" cleanly disconnects
    let disc = ui
        .post_json(
            "/api/action",
            json!({ "nom": "aistudio-disconnect", "browser": "auto" }),
        )
        .await;
    assert_eq!(disc["ok"], Value::Bool(true));
    assert_eq!(disc["status"]["connected"], Value::Bool(false));

    // 5. Firefox extension path & standalone Tampermonkey userscript endpoint
    assert!(
        snips["aiStudioFirefoxExtDir"]
            .as_str()
            .is_some_and(|s| s.contains("aistudio-bridge-firefox")),
        "snippets must expose aiStudioFirefoxExtDir: {snips}"
    );
    let package = ui
        .client
        .get(format!("{}/api/extension/rebound-mcp-firefox.xpi?t={}", ui.base_url, ui.token))
        .send()
        .await
        .expect("GET Firefox package failed");
    assert_eq!(package.status().as_u16(), 200);
    assert!(package.headers()["content-disposition"].to_str().unwrap().starts_with("attachment"));
    assert!(package.bytes().await.unwrap().starts_with(b"PK\x03\x04"));
    assert_eq!(
        snips["userscriptPath"].as_str(),
        Some("/api/userscript/rebound-mcp-bridge.user.js")
    );
    let tm_resp = ui
        .client
        .get(format!(
            "{}/api/userscript/rebound-mcp-bridge.user.js?t={}",
            ui.base_url, ui.token
        ))
        .send()
        .await
        .expect("GET userscript failed");
    assert_eq!(tm_resp.status().as_u16(), 200);
    let tm_body = tm_resp.text().await.expect("read userscript body");
    assert!(tm_body.starts_with("// ==UserScript=="));
    assert!(tm_body.contains("// @grant        GM_xmlhttpRequest"));
    assert!(tm_body.contains("window.__reboundCdpSend = function"));
    assert!(!tm_body.contains("eval("));
}
