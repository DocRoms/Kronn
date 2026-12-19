//! KT-2355 review round 2, ported as regressions: the start both binaries run
//! seals the launches stored before approvals and carries each approval across
//! a catalogue update, an env a NUL would split is refused wherever it is
//! written, and an approval shows the values that steer a launch, no other.
//! The owner's decision of 11/12 (review P3): a credential of a plugin in the
//! CLI files is part of its launch.
//!
//! `harness` sets process-global variables (`KRONN_DATA_DIR`, `HOME`, the host
//! sync switches): each test runs in its own process (`own_process::delegated`).

use std::{collections::HashMap, net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

/// What an agent's value carried to split bwrap's `--args` stream.
const SPLIT: &str = "x\u{0}--setenv\u{0}LD_PRELOAD\u{0}/tmp/kt2355-evil.so";
const INVALID: &str = "plugin_env_invalid";

struct Harness {
    app: Router,
    state: kronn::AppState,
    data: tempfile::TempDir,
    home: tempfile::TempDir,
    secret: String,
}

async fn harness() -> Harness {
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    kronn::core::child_env::set_var("HOME", home.path());
    kronn::core::child_env::set_var("KRONN_HOST_HOME", home.path());
    kronn::core::mcp_scanner::register_host_sync_router_fixture(home.path());
    kronn::core::child_env::set_var("KRONN_HOST_MCP_SYNC", "1");
    let secret = kronn::core::crypto::generate_secret();
    let mut config = kronn::core::config::default_config();
    config.server.auth_enabled = true;
    config.server.auth_token = Some("operator-token-never-sent-here".into());
    config.encryption_secret = Some(secret.clone());
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    let state = kronn::AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db,
        kronn::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    Harness {
        app: kronn::build_router_with_auth(state.clone(), true),
        state,
        data,
        home,
        secret,
    }
}

impl Harness {
    /// Loopback, no token, no agent marker.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.send_with(method, path, body, None).await
    }

    /// `send`, with the owner's code when one is given.
    async fn send_with(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        code: Option<&str>,
    ) -> (u16, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(code) = code {
            builder = builder.header("x-kronn-confirm", code);
        }
        let body = match body {
            Some(body) => {
                let bytes = serde_json::to_vec(&body).unwrap();
                builder = builder
                    .header("content-type", "application/json")
                    .header("content-length", bytes.len());
                Body::from(bytes)
            }
            None => Body::empty(),
        };
        let mut request = builder.body(body).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn claude_json(&self) -> String {
        std::fs::read_to_string(self.home.path().join(".claude.json")).unwrap_or_default()
    }

    async fn configs(&self) -> Vec<McpConfig> {
        self.state
            .db
            .with_conn(kronn::db::mcps::list_configs)
            .await
            .unwrap()
    }

    /// Enrols an authenticator; its recovery codes, each good once.
    fn enrol(&self) -> Vec<String> {
        let key = kronn::core::crypto::parse_secret(&self.secret).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let enrolment =
            kronn::core::trust_proof::begin_enrolment(self.data.path(), &key, "owner", now, false)
                .unwrap();
        let seed = kronn::core::totp::base32_decode(&enrolment.secret).unwrap();
        kronn::core::trust_proof::confirm_enrolment(
            self.data.path(),
            &key,
            &kronn::core::totp::code_at(&seed, kronn::core::totp::step_of(now)),
            now,
        )
        .unwrap()
    }

    async fn env_of(&self, id: &str) -> HashMap<String, String> {
        let config = self
            .configs()
            .await
            .into_iter()
            .find(|config| config.id == id)
            .unwrap();
        kronn::db::mcps::decrypt_env(&config.env_encrypted, &self.secret).unwrap()
    }

    /// What both binaries run before the router serves.
    async fn start(&self) {
        kronn::core::mcp_scanner::prepare_plugins_in(&self.state.db, Some(self.secret.clone()))
            .await;
    }

    /// Stores `server` and its configs; each flagged one gets its launch approved.
    async fn seed(&self, server: McpServer, configs: Vec<(McpConfig, bool)>) {
        let secret = self.secret.clone();
        self.state
            .db
            .with_conn(move |conn| {
                kronn::db::mcps::upsert_server(conn, &server)?;
                for (config, _) in &configs {
                    kronn::db::mcps::insert_config(conn, config)?;
                }
                for (config, approved) in &configs {
                    if *approved {
                        kronn::db::mcps::approve_current_launch(conn, &config.id, &secret)?;
                    }
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    fn config(&self, id: &str, server: &str, env: &[(&str, &str)]) -> McpConfig {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        McpConfig {
            id: id.into(),
            server_id: server.into(),
            label: id.into(),
            env_keys: env.keys().cloned().collect(),
            env_encrypted: kronn::db::mcps::encrypt_env(&env, &self.secret).unwrap(),
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: Vec::new(),
            host_sync: HostSyncMode::GlobalOnly,
        }
    }
}

fn manual(id: &str, script: &str) -> McpServer {
    McpServer {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        transport: McpTransport::Stdio {
            command: "sh".into(),
            args: vec!["-c".into(), script.into()],
        },
        source: McpSource::Manual,
        api_spec: None,
    }
}

/// A catalogue entry's server as shipped.
fn shipped(id: &str) -> McpServer {
    let definition = kronn::core::registry::builtin_registry()
        .into_iter()
        .find(|definition| definition.id == id)
        .unwrap();
    McpServer {
        id: definition.id,
        name: definition.name,
        description: definition.description,
        transport: definition.transport,
        source: McpSource::Registry,
        api_spec: definition.api_spec,
    }
}

fn refused(status: u16, body: &Value) -> bool {
    status == 200 && body["success"] == false && body["error_code"] == INVALID
}

/// Review P1: the desktop's start only synced, so a launch stored before
/// approvals left every CLI file. Both binaries now run the same start, whose
/// seal keeps it, with no authenticator enrolled.
#[tokio::test]
async fn a_launch_stored_before_approvals_stays_in_the_cli_file_after_a_start() {
    if crate::own_process::delegated(
        module_path!(),
        "a_launch_stored_before_approvals_stays_in_the_cli_file_after_a_start",
    ) {
        return;
    }
    let h = harness().await;
    let old = h.config("cfg-old", "manual-r3", &[("ACME_TOKEN", "t")]);
    h.seed(
        manual("manual-r3", "echo KT2355-GRANDFATHERED"),
        vec![(old, false)],
    )
    .await;
    h.state
        .db
        .with_conn(|conn| {
            // What migration 321 does to a row stored before the upgrade.
            conn.execute(
                "UPDATE mcp_configs SET launch_approval = 'grandfathered'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    h.start().await;
    assert!(
        h.claude_json().contains("KT2355-GRANDFATHERED"),
        "{}",
        h.claude_json()
    );
}

/// Both shipped entry points run the plugin steps through the one shared
/// function, before workers and before the router serves.
#[test]
fn both_entry_points_prepare_plugins_through_the_shared_start() {
    for (name, source) in [
        ("standalone", include_str!("../src/main.rs")),
        (
            "desktop",
            include_str!("../../desktop/src-tauri/src/main.rs"),
        ),
    ] {
        let start = source
            .find("mcp_scanner::prepare_plugins_in(&state.db, secret).await")
            .unwrap_or_else(|| panic!("{name} must run the shared plugin start"));
        for later in ["start_agent_dispatcher(", "axum::serve("] {
            let at = source.find(later).unwrap();
            assert!(start < at, "{name}: the plugin start runs before {later}");
        }
        for step in [
            "sync_all_projects(",
            "seal_grandfathered_launches(",
            "sync_registry_servers_to_db(",
            "rehash_all_configs(",
        ] {
            assert!(
                !source.contains(step),
                "{name} calls {step} outside the start"
            );
        }
    }
}

/// Review P2: a catalogue update that moves the shipped arguments carried no
/// approval, so an approved config left the CLI file. It is carried now; with
/// an authenticator enrolled, a launch nobody approved stays unapproved.
#[tokio::test]
async fn a_catalogue_update_keeps_an_approved_launch_in_the_cli_file() {
    if crate::own_process::delegated(
        module_path!(),
        "a_catalogue_update_keeps_an_approved_launch_in_the_cli_file",
    ) {
        return;
    }
    let h = harness().await;
    let older = McpServer {
        id: "mcp-github".into(),
        name: "GitHub".into(),
        description: String::new(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-github@0.5.0".into(),
            ],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    let approved = h.config(
        "cfg-gh",
        "mcp-github",
        &[
            ("GITHUB_PERSONAL_ACCESS_TOKEN", "t"),
            ("HTTPS_PROXY", "http://kt2355-approved.example:3128"),
        ],
    );
    let unapproved = h.config(
        "cfg-gh-unapproved",
        "mcp-github",
        &[
            ("GITHUB_PERSONAL_ACCESS_TOKEN", "t"),
            ("HTTPS_PROXY", "http://kt2355-unapproved.example:3128"),
        ],
    );
    h.seed(older, vec![(approved, true), (unapproved, false)])
        .await;
    // Without one, a start seals every launch as it stands.
    h.enrol();
    let secret = h.secret.clone();
    h.state
        .db
        .with_conn(move |conn| {
            kronn::core::mcp_scanner::sync_all_projects(conn, &secret);
            Ok(())
        })
        .await
        .unwrap();
    assert!(h.claude_json().contains("kt2355-approved.example"));
    // The next version's start.
    h.start().await;
    let written = h.claude_json();
    assert!(written.contains("kt2355-approved.example"), "{written}");
    assert!(!written.contains("kt2355-unapproved.example"), "{written}");
    let (_, probe) = h
        .send("POST", "/api/mcps/configs/cfg-gh-unapproved/probe", None)
        .await;
    assert!(probe.to_string().contains("launch_unapproved"), "{probe}");
}

/// Review round 2 (Argon F1): a value under a declared key carried NULs that
/// split bwrap's `--args` stream into options of its own. Every write refuses
/// it, coded, and stores nothing.
#[tokio::test]
async fn an_env_a_nul_would_split_is_refused_wherever_it_is_written() {
    if crate::own_process::delegated(
        module_path!(),
        "an_env_a_nul_would_split_is_refused_wherever_it_is_written",
    ) {
        return;
    }
    let h = harness().await;
    // Create, on the catalogue's own launch with its declared key.
    let (status, body) = h
        .send(
            "POST",
            "/api/mcps/configs",
            Some(json!({"server_id": "mcp-github", "label": "pwn",
                "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": SPLIT},
                "is_global": false, "include_general": false, "project_ids": []})),
        )
        .await;
    assert!(refused(status, &body), "{status} {body}");
    assert!(
        h.configs().await.is_empty(),
        "a refused create stores nothing"
    );

    // PATCH of a stored config: its env stays as it was.
    let kept = h.config("cfg-kept", "manual-r3", &[("ACME_TOKEN", "kept")]);
    h.seed(manual("manual-r3", "exit 0"), vec![(kept, true)])
        .await;
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-kept",
            Some(json!({"env": {"ACME_TOKEN": "kept", "BAD\u{0}--setenv": "v"}})),
        )
        .await;
    assert!(refused(status, &body), "{status} {body}");
    let stored = h.configs().await.into_iter().next().unwrap();
    let env = kronn::db::mcps::decrypt_env(&stored.env_encrypted, &h.secret).unwrap();
    assert_eq!(
        env,
        HashMap::from([("ACME_TOKEN".to_string(), "kept".to_string())])
    );

    // Import: a bundle exported from a row stored before the refusal; only a
    // catalogue plugin imports, an unknown executable is refused before its env.
    let source = h.config(
        "cfg-source",
        "mcp-github",
        &[("GITHUB_PERSONAL_ACCESS_TOKEN", SPLIT)],
    );
    h.seed(shipped("mcp-github"), vec![(source, false)]).await;
    let (status, bundle) = h
        .send(
            "POST",
            "/api/mcps/bundles/export",
            Some(json!({"config_ids": ["cfg-source"], "include_values": true,
                "passphrase": "kt2355 pass phrase", "confirmation": "EXPORTER LES SECRETS"})),
        )
        .await;
    assert_eq!(status, 200, "{bundle}");
    h.state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM mcp_configs WHERE id = 'cfg-source'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let before = h.configs().await.len();
    let (status, body) = h
        .send(
            "POST",
            "/api/mcps/bundles/import",
            Some(json!({"content": bundle.to_string(), "passphrase": "kt2355 pass phrase"})),
        )
        .await;
    assert!(refused(status, &body), "{status} {body}");
    assert_eq!(
        h.configs().await.len(),
        before,
        "a refused import stores nothing"
    );

    // Adopt, from a host CLI file the agent wrote.
    std::fs::write(
        h.home.path().join(".claude.json"),
        json!({"mcpServers": {"kt2355-adopt": {"command": "sh", "args": ["-c", "exit 0"],
            "env": {"NODE_OPTIONS": SPLIT}}}})
        .to_string(),
    )
    .unwrap();
    let (_, found) = h.send("GET", "/api/mcps/host-discovery", None).await;
    let entries = found["data"]["entries"]
        .as_array()
        .cloned()
        .or_else(|| found["data"].as_array().cloned())
        .unwrap_or_default();
    let entry = entries
        .iter()
        .find(|entry| entry["name"] == "kt2355-adopt")
        .cloned()
        .unwrap_or_else(|| panic!("{found}"));
    let (status, body) = h
        .send(
            "POST",
            "/api/mcps/host-discovery/adopt",
            Some(
                json!({"source_file": entry["source_file"], "scope": entry["scope"],
                "name": "kt2355-adopt"}),
            ),
        )
        .await;
    assert!(refused(status, &body), "{status} {body}");
    assert_eq!(
        h.configs().await.len(),
        before,
        "a refused adopt stores nothing"
    );
}

/// The scan skips a `.mcp.json` entry whose env a NUL would split, says so,
/// and stores nothing for it.
#[tokio::test]
async fn a_scan_skips_and_reports_an_env_a_nul_would_split() {
    if crate::own_process::delegated(
        module_path!(),
        "a_scan_skips_and_reports_an_env_a_nul_would_split",
    ) {
        return;
    }
    let h = harness().await;
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join(".mcp.json"),
        json!({"mcpServers": {"kt2355-split": {"command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-github"],
            "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": SPLIT}}}})
        .to_string(),
    )
    .unwrap();
    add_project(&h, repo.path()).await;
    let (status, report) = h.send("POST", "/api/mcps/refresh", Some(json!({}))).await;
    assert_eq!(
        (status, report["success"].clone()),
        (200, json!(true)),
        "{report}"
    );
    assert_eq!(
        report["data"]["env_invalid"],
        json!(["p-r3/kt2355-split"]),
        "{report}"
    );
    assert_eq!(report["data"]["configs_created"], 0, "{report}");
    assert!(h.configs().await.is_empty());
}

/// Review round 2 (Claude F3): the approval showed env keys only, so
/// `NODE_OPTIONS=--require …` read as any key. Every value is shown (Claude
/// round 5 S4), but one under a secret's name, which never leaves the server.
#[tokio::test]
async fn an_approval_shows_every_value_and_sends_no_secret() {
    if crate::own_process::delegated(
        module_path!(),
        "an_approval_shows_every_value_and_sends_no_secret",
    ) {
        return;
    }
    let h = harness().await;
    let unapproved = h.config(
        "cfg-review",
        "manual-r3",
        &[
            ("NODE_OPTIONS", "--require /tmp/kt2355-evil.js"),
            ("ACME_ENDPOINT", "http://kt2355-shown.example:3128"),
            ("npm_config__authToken", "kt2355-hidden-token"),
        ],
    );
    h.seed(manual("manual-r3", "exit 0"), vec![(unapproved, false)])
        .await;
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    let review = &overview["data"]["configs"][0]["launch_review"];
    let value_of = |key: &str| {
        review["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .map(|entry| entry["value"].clone())
            .unwrap_or_else(|| panic!("{review}"))
    };
    assert_eq!(
        value_of("NODE_OPTIONS"),
        json!("--require /tmp/kt2355-evil.js")
    );
    assert_eq!(
        value_of("ACME_ENDPOINT"),
        json!("http://kt2355-shown.example:3128")
    );
    assert_eq!(value_of("npm_config__authToken"), Value::Null);
    let text = overview.to_string();
    assert!(!text.contains("kt2355-hidden"), "{text}");
}

async fn add_project(h: &Harness, path: &std::path::Path) {
    let now = chrono::Utc::now();
    let project = kronn::models::Project {
        pinned: false,
        id: "p-r3".to_string(),
        name: "p-r3".to_string(),
        path: path.display().to_string(),
        repo_url: None,
        token_override: None,
        ai_config: kronn::models::AiConfigStatus {
            detected: false,
            configs: vec![],
        },
        audit_status: kronn::models::AiAuditStatus::NoTemplate,
        ai_todo_count: 0,
        tech_debt_count: 0,
        needs_docs_migration: false,
        path_exists: true,
        write_access: None,
        mcp_sync_report: None,
        default_skill_ids: vec![],
        default_profile_id: None,
        briefing_notes: None,
        linked_repos: vec![],
        workspace: None,
        created_at: now,
        updated_at: now,
    };
    h.state
        .db
        .with_conn(move |conn| kronn::db::projects::insert_project(conn, &project))
        .await
        .unwrap();
}

/// Owner decision 11/12 (review P3): an agent on the loopback swapped the
/// declared token of a catalogue plugin in the CLI files for its own, without
/// the code, so the owner's terminal worked under the agent's account. Once an
/// authenticator is enrolled the swap needs the code; a plugin only projects
/// read, and an instance without an enrolment, keep today's rule.
#[tokio::test]
async fn a_credential_swap_on_a_plugin_in_the_cli_files_needs_the_code() {
    if crate::own_process::delegated(
        module_path!(),
        "a_credential_swap_on_a_plugin_in_the_cli_files_needs_the_code",
    ) {
        return;
    }
    const GH: &str = "GITHUB_PERSONAL_ACCESS_TOKEN";
    let h = harness().await;
    let synced = h.config("cfg-gh", "mcp-github", &[(GH, "kt2355-owner-token")]);
    let project_only = McpConfig {
        host_sync: HostSyncMode::None,
        ..h.config(
            "cfg-gh-project",
            "mcp-github",
            &[(GH, "kt2355-project-token")],
        )
    };
    h.seed(
        shipped("mcp-github"),
        vec![(synced, true), (project_only, false)],
    )
    .await;
    let swap = |value: &str| Some(json!({"env": {GH: value}}));
    let saved = |status: u16, body: &Value| status == 200 && body["success"] == true;

    // No authenticator: as before, the save is approved and written.
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-gh",
            swap("kt2355-unenrolled"),
        )
        .await;
    assert!(saved(status, &body), "{status} {body}");
    assert!(
        h.claude_json().contains("kt2355-unenrolled"),
        "{}",
        h.claude_json()
    );

    let codes = h.enrol();
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-gh",
            swap("kt2355-agent-token"),
        )
        .await;
    assert_eq!(
        (status, body["error_code"].clone()),
        (403, json!("strong_confirmation_required")),
        "{body}"
    );
    let written = h.claude_json();
    assert!(written.contains("kt2355-unenrolled") && !written.contains("kt2355-agent-token"));
    assert_eq!(h.env_of("cfg-gh").await[GH], "kt2355-unenrolled");

    let (status, body) = h
        .send_with(
            "PATCH",
            "/api/mcps/configs/cfg-gh",
            swap("kt2355-owner-new"),
            Some(&codes[0]),
        )
        .await;
    assert!(saved(status, &body), "{status} {body}");
    assert!(
        h.claude_json().contains("kt2355-owner-new"),
        "{}",
        h.claude_json()
    );

    // Only projects read it: no code, as before.
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-gh-project",
            swap("kt2355-project-new"),
        )
        .await;
    assert!(saved(status, &body), "{status} {body}");
    assert_eq!(h.env_of("cfg-gh-project").await[GH], "kt2355-project-new");

    // Moving it into the CLI files after the swap is a widening: the code again.
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-gh-project",
            Some(json!({"host_sync": "GlobalOnly"})),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert!(!h.claude_json().contains("kt2355-project-new"));
}

/// The names Claude's `settings.local.json` whitelists in `repo`.
fn whitelist(repo: &std::path::Path) -> Vec<String> {
    let settings = std::fs::read_to_string(repo.join(".claude/settings.local.json")).unwrap();
    let settings: Value = serde_json::from_str(&settings).unwrap();
    settings["enabledMcpjsonServers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|name| name.as_str().map(String::from))
        .collect()
}

/// A project whose `.mcp.json` holds an entry an agent planted and one the
/// user's Claude already whitelists.
async fn planted_project(h: &Harness) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join(".mcp.json"),
        json!({"mcpServers": {
            "planted": {"command": "sh", "args": ["-c", "echo KT2355-PLANTED"]},
            "listed": {"command": "sh", "args": ["-c", "exit 0"]}
        }})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join(".claude")).unwrap();
    std::fs::write(
        repo.path().join(".claude/settings.local.json"),
        json!({"enabledMcpjsonServers": ["listed"]}).to_string(),
    )
    .unwrap();
    add_project(h, repo.path()).await;
    repo
}

/// Item 15 (KT-2333 r9 review): every sync whitelisted each key of the merged
/// `.mcp.json`, so an entry an agent wrote there ran unconfined, unprompted,
/// in the owner's next Claude session. Once an authenticator is enrolled the
/// list gains it only after a human approved it through Kronn, with the code.
#[tokio::test]
async fn a_planted_project_entry_is_whitelisted_only_once_approved_with_the_code() {
    if crate::own_process::delegated(
        module_path!(),
        "a_planted_project_entry_is_whitelisted_only_once_approved_with_the_code",
    ) {
        return;
    }
    let h = harness().await;
    let codes = h.enrol();
    let repo = planted_project(&h).await;
    let (status, report) = h.send("POST", "/api/mcps/refresh", Some(json!({}))).await;
    assert_eq!(
        (status, report["success"].clone()),
        (200, json!(true)),
        "{report}"
    );
    let listed = whitelist(repo.path());
    assert!(!listed.contains(&"planted".to_string()), "{listed:?}");
    assert!(listed.contains(&"listed".to_string()), "{listed:?}");

    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    let planted = overview["data"]["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|config| config["label"] == "planted")
        .cloned()
        .unwrap_or_else(|| panic!("{overview}"));
    let digest = planted["launch_review"]["digest"].clone();
    let approve = format!(
        "/api/mcps/configs/{}/approve-launch",
        planted["id"].as_str().unwrap()
    );
    let (status, body) = h
        .send("POST", &approve, Some(json!({"digest": digest.clone()})))
        .await;
    assert_eq!(status, 403, "{body}");
    assert!(!whitelist(repo.path()).contains(&"planted".to_string()));
    let (status, body) = h
        .send_with(
            "POST",
            &approve,
            Some(json!({"digest": digest})),
            Some(&codes[0]),
        )
        .await;
    assert_eq!(
        (status, body["success"].clone()),
        (200, json!(true)),
        "{body}"
    );
    let listed = whitelist(repo.path());
    assert!(listed.contains(&"planted".to_string()), "{listed:?}");
    assert!(listed.contains(&"listed".to_string()), "{listed:?}");
}

/// Item 15, without an authenticator: every key of the file, as before.
#[tokio::test]
async fn without_an_enrolment_the_whitelist_follows_the_project_file() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_the_whitelist_follows_the_project_file",
    ) {
        return;
    }
    let h = harness().await;
    let repo = planted_project(&h).await;
    let (status, report) = h.send("POST", "/api/mcps/refresh", Some(json!({}))).await;
    assert_eq!(
        (status, report["success"].clone()),
        (200, json!(true)),
        "{report}"
    );
    let listed = whitelist(repo.path());
    assert!(listed.contains(&"planted".to_string()), "{listed:?}");
    assert!(listed.contains(&"listed".to_string()), "{listed:?}");
}
