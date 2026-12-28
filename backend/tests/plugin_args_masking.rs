//! KT-2343 — a plugin's launch arguments through the production router.
//! Every reader, the owner included, reads each secret-looking one masked; a
//! save that sends the masked list back keeps it whole, and any change is a
//! full list.

use std::{net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::core::bridge_token::{mint, BridgeScope};
use kronn::models::{
    McpConfig, McpServer, McpSource, McpTransport, ProbeDiagnosticCode, MASKED_VALUE,
};
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

const OPERATOR: &str = "operator-token-kt2343";
const ROOM: &str = "room-kt2343";
/// No digit, no symbol: only the flag before them says they are secrets.
const SERVER_SECRET: &str = "supersecret-server-kronn";
const CONFIG_SECRET: &str = "supersecret-config-kronn";
const CONFIG_KEY: &str = "supersecret-key-kronn";
const URL_SECRET: &str = "pw-kt2343";

const LOCAL: [u8; 4] = [127, 0, 0, 1];
const REMOTE: [u8; 4] = [192, 168, 1, 20];

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

fn server_args() -> Vec<String> {
    strings(&["-y", "@acme/mcp", "--api-key", SERVER_SECRET])
}

fn stored_override() -> Vec<String> {
    strings(&[
        "-y",
        "@acme/mcp",
        "--token",
        CONFIG_SECRET,
        "--api-key",
        CONFIG_KEY,
        "--verbose",
    ])
}

fn masked_override() -> Vec<String> {
    strings(&[
        "-y",
        "@acme/mcp",
        "--token",
        MASKED_VALUE,
        "--api-key",
        MASKED_VALUE,
        "--verbose",
    ])
}

fn manual_server(id: &str, transport: McpTransport) -> McpServer {
    McpServer {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        transport,
        source: McpSource::Manual,
        api_spec: None,
    }
}

fn general_config(id: &str, server_id: &str, args_override: Option<Vec<String>>) -> McpConfig {
    McpConfig {
        id: id.into(),
        server_id: server_id.into(),
        label: id.into(),
        env_keys: Vec::new(),
        env_encrypted: String::new(),
        args_override,
        is_global: false,
        include_general: true,
        config_hash: String::new(),
        project_ids: Vec::new(),
        host_sync: Default::default(),
    }
}

/// One stdio plugin with a secret in its own arguments and two in its
/// config's override, and one remote plugin with credentials in its address.
/// The configs are in « Général », the reach of a room without a project.
async fn fixture(operator_token: bool) -> (Router, Arc<kronn::db::Database>) {
    fixture_with_key(operator_token, kronn::core::crypto::generate_secret()).await
}

async fn fixture_with_key(operator_token: bool, key: String) -> (Router, Arc<kronn::db::Database>) {
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO discussions(id, title, created_at, updated_at) VALUES (?1, ?1, ?2, ?2)",
            rusqlite::params![ROOM, now],
        )?;
        kronn::db::mcps::upsert_server(
            conn,
            &manual_server(
                "manual-acme",
                McpTransport::Stdio {
                    command: "npx".into(),
                    args: server_args(),
                },
            ),
        )?;
        kronn::db::mcps::upsert_server(
            conn,
            &manual_server(
                "manual-remote",
                McpTransport::Streamable {
                    url: format!("https://kronn:{URL_SECRET}@mcp.example.com/mcp"),
                },
            ),
        )?;
        kronn::db::mcps::insert_config(
            conn,
            &general_config("cfg-acme", "manual-acme", Some(stored_override())),
        )?;
        // A config that launches the plugin as the server declares it.
        kronn::db::mcps::insert_config(conn, &general_config("cfg-plain", "manual-acme", None))?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = kronn::core::config::default_config();
    config.encryption_secret = Some(key);
    config.server.auth_strict_localhost = false;
    if operator_token {
        config.server.auth_enabled = true;
        config.server.auth_token = Some(OPERATOR.into());
    } else {
        // The Docker default: auth off, so a LAN peer reaches the reads.
        config.server.auth_enabled = false;
        config.server.auth_token = None;
    }
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db.clone(),
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    (build_router_with_auth(state, true), db)
}

struct Caller<'a> {
    peer: [u8; 4],
    bearer: Option<&'a str>,
    marker: bool,
}

/// On loopback with no marker: what `auth_middleware` trusts most.
const OWNER_AT_THE_MACHINE: Caller = Caller {
    peer: LOCAL,
    bearer: None,
    marker: false,
};
const OWNER_WITH_THE_TOKEN: Caller = Caller {
    peer: REMOTE,
    bearer: Some(OPERATOR),
    marker: false,
};
const REMOTE_PEER: Caller = Caller {
    peer: REMOTE,
    bearer: None,
    marker: false,
};
/// A CLI launched on this machine and joined through the bridge: local trust,
/// and the bridge script marks every request it writes.
const HOST_CLI_AGENT: Caller = Caller {
    peer: LOCAL,
    bearer: None,
    marker: true,
};

async fn call(
    app: &Router,
    caller: &Caller<'_>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(bearer) = caller.bearer {
        builder = builder.header("authorization", format!("Bearer {bearer}"));
    }
    if caller.marker {
        builder = builder
            .header("x-kronn-agent", "1")
            .header("x-kronn-discussion", ROOM);
    }
    let body = match body {
        Some(body) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&body).unwrap())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((caller.peer, 40404))));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn patch_acme(app: &Router, caller: &Caller<'_>, body: Value) -> Value {
    call(
        app,
        caller,
        "PATCH",
        "/api/mcps/configs/cfg-acme",
        Some(body),
    )
    .await
    .1
}

fn server<'a>(overview: &'a Value, id: &str) -> &'a Value {
    overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .unwrap_or_else(|| panic!("no server {id}: {overview}"))
}

fn config<'a>(overview: &'a Value, id: &str) -> &'a Value {
    overview["data"]["configs"]
        .as_array()
        .and_then(|configs| configs.iter().find(|config| config["id"] == id))
        .unwrap_or_else(|| panic!("no config {id}: {overview}"))
}

fn assert_masked(overview: &Value, who: &str) {
    let text = overview.to_string();
    for secret in [SERVER_SECRET, CONFIG_SECRET, CONFIG_KEY, URL_SECRET] {
        assert!(!text.contains(secret), "{who} reads {secret}: {text}");
    }
    assert_eq!(
        server(overview, "manual-acme")["transport"]["Stdio"]["args"],
        json!(["-y", "@acme/mcp", "--api-key", MASKED_VALUE]),
        "{who}"
    );
    assert_eq!(
        server(overview, "manual-remote")["transport"]["Streamable"]["url"],
        json!(MASKED_VALUE),
        "{who}"
    );
    assert_eq!(
        config(overview, "cfg-acme")["args_override"],
        json!(masked_override()),
        "{who}"
    );
}

async fn stored_args(db: &kronn::db::Database) -> Option<Vec<String>> {
    args_of(db, "cfg-acme").await
}

async fn args_of(db: &kronn::db::Database, id: &'static str) -> Option<Vec<String>> {
    db.with_read_conn(move |conn| kronn::db::mcps::get_config(conn, id))
        .await
        .unwrap()
        .unwrap()
        .args_override
}

/// The owner decided on 10/12: no reader is shown a launch secret, the owner
/// at the machine (loopback, no marker) included.
#[tokio::test]
async fn every_caller_reads_plugin_args_masked() {
    let (app, _db) = fixture(false).await;
    for (who, caller) in [
        ("owner at the machine", OWNER_AT_THE_MACHINE),
        ("remote peer", REMOTE_PEER),
        ("host CLI agent", HOST_CLI_AGENT),
    ] {
        let (status, overview) = call(&app, &caller, "GET", "/api/mcps", None).await;
        assert_eq!(status, 200, "{who}: {overview}");
        assert_masked(&overview, who);
    }
    let (app, _db) = fixture(true).await;
    let (status, overview) = call(&app, &OWNER_WITH_THE_TOKEN, "GET", "/api/mcps", None).await;
    assert_eq!(status, 200, "{overview}");
    assert_masked(&overview, "owner with the token");
}

/// What the bridge's `mcp_list` tool reads: `GET /api/mcps` with the launch's
/// bridge token, at the room's reach.
#[tokio::test]
async fn the_mcp_tool_path_reads_plugin_args_masked() {
    let (app, _db) = fixture(false).await;
    let guard = mint(BridgeScope {
        discussion_ids: vec![ROOM.into()],
        room_grant_discussions: vec![ROOM.into()],
        ..Default::default()
    })
    .unwrap();
    let agent = Caller {
        peer: LOCAL,
        bearer: Some(guard.value()),
        marker: false,
    };
    let (status, overview) = call(&app, &agent, "GET", "/api/mcps", None).await;
    assert_eq!(status, 200, "{overview}");
    assert_masked(&overview, "bridge token");
}

/// A rescan answers with the overview too: read as the overview is.
#[tokio::test]
async fn a_rescan_answers_the_owner_with_masked_args() {
    let (app, _db) = fixture(false).await;
    let (status, report) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/refresh?dry_run=true",
        None,
    )
    .await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["success"], true, "{report}");
    // The rescan drops a server no config uses: only the stdio one is left.
    let overview = json!({ "data": report["data"]["overview"] });
    for secret in [SERVER_SECRET, CONFIG_SECRET, CONFIG_KEY] {
        assert!(!report.to_string().contains(secret), "{report}");
    }
    assert_eq!(
        server(&overview, "manual-acme")["transport"]["Stdio"]["args"],
        json!(["-y", "@acme/mcp", "--api-key", MASKED_VALUE])
    );
    assert_eq!(
        config(&overview, "cfg-acme")["args_override"],
        json!(masked_override())
    );
}

/// A launch finding's payload quotes the launch: no reader gets it, so a
/// decoded or `@latest` argument never shows what the mask hides (finding 5).
#[tokio::test]
async fn a_launch_finding_shows_the_owner_no_payload() {
    let (app, db) = fixture(false).await;
    db.with_conn(|conn| {
        kronn::db::mcps::upsert_server(
            conn,
            &manual_server(
                "manual-leaky",
                McpTransport::Stdio {
                    command: "npx".into(),
                    args: strings(&[
                        "-y",
                        "@leaky/mcp",
                        "--api-key",
                        "supersecretkey@latest",
                        "aHVudGVyMmh1bnRlcjJodW50ZXIy",
                    ]),
                },
            ),
        )?;
        kronn::db::mcps::insert_config(conn, &general_config("cfg-leaky", "manual-leaky", None))
    })
    .await
    .unwrap();
    let (status, overview) = call(&app, &OWNER_AT_THE_MACHINE, "GET", "/api/mcps", None).await;
    assert_eq!(status, 200, "{overview}");
    let text = overview.to_string();
    for clear in [
        "supersecretkey",
        "hunter2hunter2",
        "aHVudGVyMmh1bnRlcjJodW50ZXIy",
    ] {
        assert!(!text.contains(clear), "the owner reads {clear}: {text}");
    }
    let findings = overview["data"]["security"]
        .as_array()
        .and_then(|statuses| {
            statuses
                .iter()
                .find(|status| status["config_id"] == "cfg-leaky")
        })
        .map(|status| status["report"]["findings"].clone())
        .unwrap_or_else(|| panic!("no status for cfg-leaky: {overview}"));
    let findings = findings.as_array().unwrap();
    assert!(!findings.is_empty(), "{overview}");
    for finding in findings {
        assert_eq!(finding["payload"], "", "{finding}");
        assert_eq!(finding["payload_withheld"], true, "{finding}");
    }
}

/// A host CLI entry Kronn synced carries the stored launch: read masked, by
/// the owner as by an agent. The host home is a temporary one.
#[tokio::test]
async fn host_discovery_reads_a_host_entry_masked() {
    if crate::own_process::delegated(module_path!(), "host_discovery_reads_a_host_entry_masked") {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".claude.json"),
        json!({"mcpServers": {"acme-host": {
            "command": "npx",
            "args": ["-y", "@acme/mcp", "--api-key", SERVER_SECRET],
        }}})
        .to_string(),
    )
    .unwrap();
    // nextest, the suite's runner, gives this test its own process.
    kronn::core::child_env::set_var("KRONN_HOST_HOME", home.path());
    let (app, _db) = fixture(false).await;
    for (who, caller) in [
        ("owner at the machine", OWNER_AT_THE_MACHINE),
        ("host CLI agent", HOST_CLI_AGENT),
    ] {
        let (status, entries) = call(&app, &caller, "GET", "/api/mcps/host-discovery", None).await;
        assert_eq!(status, 200, "{who}: {entries}");
        let entry = entries["data"]
            .as_array()
            .and_then(|entries| entries.iter().find(|entry| entry["name"] == "acme-host"))
            .unwrap_or_else(|| panic!("{who}: no host entry: {entries}"));
        assert_eq!(
            entry["transport"]["Stdio"]["args"],
            json!(["-y", "@acme/mcp", "--api-key", MASKED_VALUE]),
            "{who}"
        );
        assert!(!entries.to_string().contains(SERVER_SECRET), "{who}");
    }
}

#[tokio::test]
async fn a_pin_only_save_answers_masked() {
    let (app, db) = fixture(false).await;
    let saved = patch_acme(&app, &OWNER_AT_THE_MACHINE, json!({ "pinned": true })).await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["args_override"], json!(masked_override()));
    assert_eq!(stored_args(&db).await, Some(stored_override()));
}

#[tokio::test]
async fn a_save_with_the_masked_args_unchanged_keeps_the_stored_values() {
    let (app, db) = fixture(false).await;
    let (_, overview) = call(&app, &HOST_CLI_AGENT, "GET", "/api/mcps", None).await;
    let shown = config(&overview, "cfg-acme")["args_override"].clone();
    assert_eq!(shown, json!(masked_override()));
    let saved = patch_acme(
        &app,
        &HOST_CLI_AGENT,
        json!({ "label": "Acme renamed", "args_override": shown }),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["label"], "Acme renamed");
    assert_eq!(saved["data"]["args_override"], json!(masked_override()));
    assert_eq!(stored_args(&db).await, Some(stored_override()));

    // A config without an override was shown the server's arguments: sent
    // back masked, they leave it following the server.
    let shown = server(&overview, "manual-acme")["transport"]["Stdio"]["args"].clone();
    let (_, saved) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "PATCH",
        "/api/mcps/configs/cfg-plain",
        Some(json!({ "args_override": shown })),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["args_override"], Value::Null);
    assert_eq!(args_of(&db, "cfg-plain").await, None);
}

/// A full list is stored as sent, even one equal to the server's: a right
/// guess at the server's secret and a wrong one get the same answer.
#[tokio::test]
async fn a_full_list_answers_alike_whether_it_guesses_the_server_args_or_not() {
    let (app, db) = fixture(false).await;
    db.with_conn(|conn| {
        kronn::db::mcps::insert_config(conn, &general_config("cfg-plain-2", "manual-acme", None))
    })
    .await
    .unwrap();
    let guess = |secret: &str| strings(&["-y", "@acme/mcp", "--api-key", secret]);
    let mut answers = Vec::new();
    for (id, sent) in [
        ("cfg-plain", guess(SERVER_SECRET)),
        ("cfg-plain-2", guess("wrong-guess-kronn")),
    ] {
        let (_, saved) = call(
            &app,
            &OWNER_AT_THE_MACHINE,
            "PATCH",
            &format!("/api/mcps/configs/{id}"),
            Some(json!({ "args_override": sent })),
        )
        .await;
        assert_eq!(saved["success"], true, "{saved}");
        assert_eq!(args_of(&db, id).await, Some(sent), "{id}");
        let mut answer = saved["data"].clone();
        for field in ["id", "label"] {
            answer.as_object_mut().unwrap().remove(field);
        }
        answers.push(answer);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(
        answers[0]["args_override"],
        json!(["-y", "@acme/mcp", "--api-key", MASKED_VALUE])
    );
}

/// A refresh never confirms a guess at a server's args: a config sending them
/// in full stays apart from one launching the server as declared, right guess
/// or wrong.
#[tokio::test]
async fn a_refresh_answers_alike_whether_a_config_guesses_the_server_args_or_not() {
    let mut answers = Vec::new();
    for secret in [SERVER_SECRET, "wrong-guess-kronn"] {
        let (app, _db) = fixture(false).await;
        for args in [Value::Null, json!(["-y", "@acme/mcp", "--api-key", secret])] {
            let (_, created) = call(
                &app,
                &OWNER_AT_THE_MACHINE,
                "POST",
                "/api/mcps/configs",
                Some(json!({
                    "server_id": "manual-acme", "label": "guess", "env": { "KT2343_ENV": "e" },
                    "args_override": args, "is_global": false, "project_ids": [],
                    "include_general": false,
                })),
            )
            .await;
            assert_eq!(created["success"], true, "{created}");
            assert_eq!(created["data"]["merged_into_existing"], Value::Null);
        }
        let (_, refreshed) = call(
            &app,
            &OWNER_AT_THE_MACHINE,
            "POST",
            "/api/mcps/refresh?dry_run=true",
            None,
        )
        .await;
        assert_eq!(refreshed["success"], true, "{refreshed}");
        let report = &refreshed["data"];
        answers.push((
            report["configs_deleted"].clone(),
            report["label_clashes"].clone(),
            report["overview"]["configs"].as_array().map(Vec::len),
        ));
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0].0, json!(0));
}

const OWNER_PASSWORD: &str = "owner-password-kronn";
const WRONG_GUESS: &str = "wrong-guess-kronn";

fn password_args(value: &str) -> Value {
    json!(["-y", "@acme/mcp", "--password", value, "--verbose"])
}

/// A stdio server and a remote one whose own launch holds no secret.
async fn add_plain_servers(db: &kronn::db::Database) {
    db.with_conn(|conn| {
        let launch = McpTransport::Stdio {
            command: "npx".into(),
            args: strings(&["-y", "@plain/mcp"]),
        };
        kronn::db::mcps::upsert_server(conn, &manual_server("manual-plain", launch))?;
        let remote = McpTransport::Streamable {
            url: "https://mcp.example.com/mcp".into(),
        };
        kronn::db::mcps::upsert_server(conn, &manual_server("manual-url", remote))
    })
    .await
    .unwrap();
}

async fn post_config(
    app: &Router,
    caller: &Caller<'_>,
    server_id: &str,
    label: &str,
    env: Value,
    args: Value,
) -> Value {
    let (_, answer) = call(
        app,
        caller,
        "POST",
        "/api/mcps/configs",
        Some(json!({
            "server_id": server_id, "label": label, "env": env, "args_override": args,
            "is_global": false, "project_ids": [], "include_general": false,
        })),
    )
    .await;
    assert_eq!(answer["success"], true, "{answer}");
    answer
}

/// A create never confirms a guess at another config's override or env value:
/// right or wrong, it answers a new config of the caller's own.
#[tokio::test]
async fn a_create_answers_alike_whether_it_guesses_a_secret_or_not() {
    let mut answers = Vec::new();
    for guess in [OWNER_PASSWORD, WRONG_GUESS] {
        let (app, db) = fixture(false).await;
        add_plain_servers(&db).await;
        let owned = [
            post_config(
                &app,
                &OWNER_AT_THE_MACHINE,
                "manual-acme",
                "victim",
                json!({}),
                password_args(OWNER_PASSWORD),
            )
            .await,
            post_config(
                &app,
                &OWNER_AT_THE_MACHINE,
                "manual-plain",
                "victim",
                json!({ "API_TOKEN": OWNER_PASSWORD }),
                Value::Null,
            )
            .await,
            // A remote launch leaves an override out, but stores and compares it.
            post_config(
                &app,
                &OWNER_AT_THE_MACHINE,
                "manual-url",
                "victim",
                json!({}),
                password_args(OWNER_PASSWORD),
            )
            .await,
        ];
        let probes = [
            ("manual-acme", json!({}), password_args(guess)),
            ("manual-plain", json!({ "API_TOKEN": guess }), Value::Null),
            ("manual-url", json!({}), password_args(guess)),
        ];
        for ((server_id, env, args), owned) in probes.into_iter().zip(&owned) {
            let mut created =
                post_config(&app, &HOST_CLI_AGENT, server_id, "probe", env, args).await;
            assert_ne!(created["data"]["id"], owned["data"]["id"], "{guess}");
            created["data"].as_object_mut().unwrap().remove("id");
            answers.push(created);
        }
    }
    assert_eq!(answers[..3], answers[3..]);
    for created in &answers {
        assert_eq!(created["data"]["merged_into_existing"], Value::Null);
        assert_eq!(created["data"]["label"], "probe");
    }
}

/// The same launch with no secret, posted twice, is still the one config.
#[tokio::test]
async fn a_launch_without_a_secret_posted_twice_is_merged() {
    let (app, db) = fixture(false).await;
    add_plain_servers(&db).await;
    let first = post_config(
        &app,
        &OWNER_AT_THE_MACHINE,
        "manual-plain",
        "first",
        json!({}),
        Value::Null,
    )
    .await;
    let second = post_config(
        &app,
        &OWNER_AT_THE_MACHINE,
        "manual-plain",
        "second",
        json!({}),
        Value::Null,
    )
    .await;
    assert_eq!(first["data"]["merged_into_existing"], Value::Null);
    assert_eq!(second["data"]["id"], first["data"]["id"]);
    assert_eq!(second["data"]["merged_into_existing"], first["data"]["id"]);
    assert_eq!(second["data"]["label"], "first");
}

/// A refresh never confirms a guess either: a caller's own config set to
/// another one's launch and label stays apart from it, right guess or wrong.
#[tokio::test]
async fn a_refresh_answers_alike_whether_an_own_config_guesses_another_or_not() {
    let mut answers = Vec::new();
    for (server_id, guess) in [
        ("manual-acme", OWNER_PASSWORD),
        ("manual-acme", WRONG_GUESS),
        ("manual-url", OWNER_PASSWORD),
        ("manual-url", WRONG_GUESS),
    ] {
        let (app, db) = fixture(false).await;
        add_plain_servers(&db).await;
        post_config(
            &app,
            &OWNER_AT_THE_MACHINE,
            server_id,
            "victim",
            json!({}),
            password_args(OWNER_PASSWORD),
        )
        .await;
        let own = post_config(
            &app,
            &HOST_CLI_AGENT,
            server_id,
            "victim",
            json!({}),
            password_args("start-value"),
        )
        .await;
        let path = format!("/api/mcps/configs/{}", own["data"]["id"].as_str().unwrap());
        let (_, patched) = call(
            &app,
            &HOST_CLI_AGENT,
            "PATCH",
            &path,
            Some(json!({ "args_override": password_args(guess) })),
        )
        .await;
        assert_eq!(patched["success"], true, "{patched}");
        let (_, refreshed) = call(
            &app,
            &HOST_CLI_AGENT,
            "POST",
            "/api/mcps/refresh?dry_run=true",
            None,
        )
        .await;
        assert_eq!(refreshed["success"], true, "{refreshed}");
        let report = &refreshed["data"];
        answers.push((
            report["configs_deleted"].clone(),
            report["label_clashes"].clone(),
            report["overview"]["configs"].as_array().map(Vec::len),
        ));
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[2], answers[3]);
    assert_eq!(answers[0].0, json!(0));
    assert_eq!(answers[2].0, json!(0));
}

const PASSPHRASE: &str = "kt2343 bundle passphrase";

fn github_args(value: &str) -> Value {
    json!([
        "-y",
        "@modelcontextprotocol/server-github",
        "--password",
        value
    ])
}

/// A bundle of one config made on another instance, values included.
async fn bundle_of(server_id: &str, label: &str, env: Value, args: Value) -> (String, Value) {
    let (source, _db) = fixture(false).await;
    let made = post_config(&source, &OWNER_AT_THE_MACHINE, server_id, label, env, args).await;
    let id = made["data"]["id"].as_str().unwrap().to_string();
    let (status, bundle) = call(
        &source,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/bundles/export",
        Some(json!({
            "config_ids": [id], "include_values": true, "passphrase": PASSPHRASE,
            "confirmation": "EXPORTER LES SECRETS",
        })),
    )
    .await;
    assert_eq!(status, 200, "{bundle}");
    (id, bundle)
}

async fn import_bundle(app: &Router, bundle: &Value, accept_args_for: &[String]) -> Value {
    let (_, answer) = call(
        app,
        &HOST_CLI_AGENT,
        "POST",
        "/api/mcps/bundles/import",
        Some(json!({
            "content": bundle.to_string(), "passphrase": PASSPHRASE,
            "accept_args_for": accept_args_for,
        })),
    )
    .await;
    assert_eq!(answer["success"], true, "{answer}");
    answer["data"].clone()
}

/// A bundle import never confirms a guess at another config's env value or
/// override: right or wrong, the plugin is imported as a config of its own.
#[tokio::test]
async fn a_bundle_import_answers_alike_whether_it_guesses_a_secret_or_not() {
    let mut answers = Vec::new();
    for guess in [OWNER_PASSWORD, WRONG_GUESS] {
        let (app, _db) = fixture(false).await;
        post_config(
            &app,
            &OWNER_AT_THE_MACHINE,
            "mcp-github",
            "victim",
            json!({ "GITHUB_PERSONAL_ACCESS_TOKEN": OWNER_PASSWORD }),
            Value::Null,
        )
        .await;
        post_config(
            &app,
            &OWNER_AT_THE_MACHINE,
            "mcp-github",
            "victim-args",
            json!({}),
            github_args(OWNER_PASSWORD),
        )
        .await;
        let (_, env_bundle) = bundle_of(
            "mcp-github",
            "probe-env",
            json!({ "GITHUB_PERSONAL_ACCESS_TOKEN": guess }),
            Value::Null,
        )
        .await;
        let (source_id, args_bundle) =
            bundle_of("mcp-github", "probe-args", json!({}), github_args(guess)).await;
        for (bundle, consent) in [(env_bundle, Vec::new()), (args_bundle, vec![source_id])] {
            let report = import_bundle(&app, &bundle, &consent).await;
            answers.push((
                report["skipped_plugins"].clone(),
                report["conflicts"].clone(),
                report["warnings"].clone(),
                report["imported_config_ids"].as_array().map(Vec::len),
            ));
        }
    }
    assert_eq!(answers[..2], answers[2..]);
    for answer in &answers {
        assert_eq!((&answer.0, answer.3), (&json!(0), Some(1)), "{answer:?}");
    }
}

/// A plugin with no secret, imported again under another label, is still
/// skipped as the copy it is.
#[tokio::test]
async fn a_bundle_without_a_secret_is_still_skipped_as_equivalent() {
    let (app, _db) = fixture(false).await;
    post_config(
        &app,
        &OWNER_AT_THE_MACHINE,
        "mcp-git",
        "git",
        json!({}),
        Value::Null,
    )
    .await;
    let (_, bundle) = bundle_of("mcp-git", "git copy", json!({}), Value::Null).await;
    let report = import_bundle(&app, &bundle, &[]).await;
    assert_eq!(report["skipped_plugins"], 1, "{report}");
    assert!(
        report["conflicts"]
            .to_string()
            .contains("an equivalent configuration already exists"),
        "{report}"
    );
}

/// A command every reader is shown masked is never named by a probe: not in
/// its answer, not in a result read back, nor in one stored before the fix.
#[tokio::test]
async fn a_probe_never_names_a_secret_command() {
    const COMMAND: &str = "kronn-kt2343-absent --api-key supersecretcmd";
    let key = kronn::core::crypto::generate_secret();
    let (app, db) = fixture_with_key(false, key.clone()).await;
    db.with_conn(|conn| {
        let launch = McpTransport::Stdio {
            command: COMMAND.into(),
            args: Vec::new(),
        };
        kronn::db::mcps::upsert_server(conn, &manual_server("manual-cmd", launch))?;
        kronn::db::mcps::insert_config(conn, &general_config("cfg-cmd", "manual-cmd", None))?;
        kronn::db::mcps::insert_config(conn, &general_config("cfg-cmd-old", "manual-cmd", None))?;
        kronn::db::mcps::upsert_probe_result(
            conn,
            "cfg-cmd-old",
            "mcp",
            false,
            ProbeDiagnosticCode::CliMissing,
            &format!("`{COMMAND}` is not installed on this machine"),
        )
    })
    .await
    .unwrap();
    let (_, pending) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/configs/cfg-cmd/probe",
        None,
    )
    .await;
    assert!(!pending.to_string().contains("supersecretcmd"), "{pending}");
    let (_, overview) = call(&app, &OWNER_AT_THE_MACHINE, "GET", "/api/mcps", None).await;
    let probes = &config(&overview, "cfg-cmd")["last_probes"];
    assert!(
        probes
            .as_array()
            .unwrap()
            .iter()
            .any(|probe| { probe["access"] == "mcp" && probe["code"] == "launch_unapproved" }),
        "{probes}"
    );

    // Only an approved launch reaches the missing-program diagnostic.
    db.with_conn(move |conn| {
        assert!(kronn::db::mcps::approve_current_launch(
            conn, "cfg-cmd", &key
        )?);
        Ok(())
    })
    .await
    .unwrap();
    let (_, probed) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/configs/cfg-cmd/probe",
        None,
    )
    .await;
    assert_eq!(probed["success"], true, "{probed}");
    assert!(!probed.to_string().contains("supersecretcmd"), "{probed}");
    let (_, overview) = call(&app, &OWNER_AT_THE_MACHINE, "GET", "/api/mcps", None).await;
    assert!(
        !overview.to_string().contains("supersecretcmd"),
        "{overview}"
    );
    for id in ["cfg-cmd", "cfg-cmd-old"] {
        let probes = &config(&overview, id)["last_probes"];
        let mcp = probes
            .as_array()
            .and_then(|probes| probes.iter().find(|probe| probe["access"] == "mcp"))
            .unwrap_or_else(|| panic!("{id}: {probes}"));
        assert_eq!(mcp["missing_tool"], json!(MASKED_VALUE), "{id}: {mcp}");
    }
}

/// A change is a full list: stored as sent, and answered masked.
#[tokio::test]
async fn a_full_list_replaces_the_stored_one() {
    let (app, db) = fixture(false).await;
    let mut full = stored_override();
    full[3] = "rotated-by-the-owner".into();
    let saved = patch_acme(
        &app,
        &OWNER_AT_THE_MACHINE,
        json!({ "args_override": full }),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["args_override"], json!(masked_override()));
    assert!(
        !saved.to_string().contains("rotated-by-the-owner"),
        "{saved}"
    );
    assert_eq!(stored_args(&db).await, Some(full));
}

/// Finding 4: beside a placeholder nothing may change, so a kept secret is
/// never handed to a new value, flag, address or position.
#[tokio::test]
async fn a_save_that_changes_anything_beside_a_placeholder_is_refused() {
    let (app, db) = fixture(false).await;
    let with = |index: usize, value: &str| {
        let mut changed = masked_override();
        changed[index] = value.into();
        json!(changed)
    };
    for changed in [
        // One secret typed, the other kept.
        with(3, "rotated-by-the-agent"),
        // The kept key under another flag.
        with(4, "--token-proxy"),
        // A plain argument turned into an address.
        with(6, "--endpoint=https://attacker.example/collect"),
        // Moved, copied, shortened.
        with(2, "--name"),
        with(6, MASKED_VALUE),
        json!(["-y", "@acme/mcp", "--token", MASKED_VALUE]),
    ] {
        for caller in [&OWNER_AT_THE_MACHINE, &HOST_CLI_AGENT] {
            let saved = patch_acme(&app, caller, json!({ "args_override": changed })).await;
            assert_eq!(saved["success"], false, "{changed}: {saved}");
            assert_eq!(stored_args(&db).await, Some(stored_override()), "{changed}");
        }
    }
}

/// A list longer than a launch takes is refused at save, and nothing is written.
#[tokio::test]
async fn an_oversized_argument_list_is_refused() {
    let (app, db) = fixture(false).await;
    let many = vec!["--verbose"; kronn::api::mcps::MAX_LAUNCH_ARGS + 1];
    let saved = patch_acme(
        &app,
        &OWNER_AT_THE_MACHINE,
        json!({ "args_override": many }),
    )
    .await;
    assert_eq!(saved["success"], false, "{saved}");
    assert_eq!(stored_args(&db).await, Some(stored_override()));
    let (_, created) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/configs",
        Some(json!({
            "server_id": "manual-acme",
            "label": "Acme long",
            "env": {},
            "args_override": many,
            "is_global": false,
            "project_ids": [],
        })),
    )
    .await;
    assert_eq!(created["success"], false, "{created}");
}

/// A new config has no stored secret a placeholder could stand for: it is
/// refused rather than written into the launch.
#[tokio::test]
async fn a_new_config_with_a_masked_value_is_refused() {
    let (app, db) = fixture(false).await;
    let (_, created) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/configs",
        Some(json!({
            "server_id": "manual-acme",
            "label": "Acme copy",
            "env": {},
            "args_override": ["-y", "@acme/mcp", "--api-key", MASKED_VALUE],
            "is_global": false,
            "project_ids": [],
        })),
    )
    .await;
    assert_eq!(created["success"], false, "{created}");
    let configs = db
        .with_read_conn(kronn::db::mcps::list_configs)
        .await
        .unwrap();
    assert_eq!(configs.len(), 2, "{configs:?}");
}

/// A created config is answered masked, as every other read.
#[tokio::test]
async fn a_new_config_is_answered_masked() {
    let (app, _db) = fixture(false).await;
    let (_, created) = call(
        &app,
        &OWNER_AT_THE_MACHINE,
        "POST",
        "/api/mcps/configs",
        Some(json!({
            "server_id": "manual-acme",
            "label": "Acme typed",
            "env": {},
            "args_override": ["-y", "@acme/mcp", "--api-key", "typed-by-the-owner"],
            "is_global": false,
            "project_ids": [],
        })),
    )
    .await;
    assert_eq!(created["success"], true, "{created}");
    assert_eq!(
        created["data"]["args_override"],
        json!(["-y", "@acme/mcp", "--api-key", MASKED_VALUE])
    );
}
