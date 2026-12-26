//! KT-2212 — every Quick Exec line an agent saves waits for a human's
//! activation before its first run, whatever its arguments: a static line
//! (`touch <file>`, `python3 -c "<code>"`, `curl 127.0.0.1…`) included. Through
//! the production router, a bridge token, the HTTP agent tools and the agent
//! marker on the import route; a trust level the human set approves it
//! instead, and the line then runs under the vault sandbox. An agent edit
//! clears the activation and disables the enabled workflows that use it.

use std::{net::SocketAddr, path::Path, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::agents::tools::{ToolCall, ToolExecutor};
use kronn::core::bridge_token::{mint, BridgeScope, BridgeTokenGuard};
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use serial_test::serial;
use tokio::sync::RwLock;
use tower::ServiceExt;

/// The words of the refusal a waiting line gets at run time.
const WAITING: &str = "en attente d'activation";

struct Fixture {
    app: Router,
    state: AppState,
    db: Arc<kronn::db::Database>,
    /// Holds the project directory and the files the lines would create.
    dir: tempfile::TempDir,
}

/// One project `p1` with its room `room-a`, behind the production router with
/// auth on. A request without a bearer is the human on loopback.
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("p1");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_string_lossy().into_owned();
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    db.with_conn(move |conn| {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO projects(id, name, path, created_at, updated_at) VALUES ('p1', 'p1', ?1, ?2, ?2)",
            rusqlite::params![project, now],
        )?;
        conn.execute(
            "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
             VALUES ('room-a', 'room-a', 'p1', ?1, ?1)",
            [&now],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = kronn::core::config::default_config();
    config.server.auth_enabled = true;
    config.server.auth_strict_localhost = false;
    config.server.auth_token = Some("operator-bearer-never-sent-here".into());
    config.encryption_secret = Some(kronn::core::crypto::generate_secret());
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db.clone(),
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    Fixture {
        app: build_router_with_auth(state.clone(), true),
        state,
        db,
        dir,
    }
}

/// The bridge token of an agent Kronn launched in `room-a` (project `p1`).
fn agent_token() -> BridgeTokenGuard {
    mint(BridgeScope {
        discussion_ids: vec!["room-a".into()],
        room_grant_discussions: vec!["room-a".into()],
        ..Default::default()
    })
    .unwrap()
}

enum Caller<'a> {
    Human,
    Token(&'a str),
    Marker,
}

async fn call(app: &Router, caller: &Caller<'_>, method: &str, path: &str, body: Value) -> Value {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    match caller {
        Caller::Human => {}
        Caller::Token(token) => {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        Caller::Marker => builder = builder.header("x-kronn-agent", "1"),
    }
    let mut request = builder
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
    let response = app.clone().oneshot(request).await.unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// A static line: no run value anywhere, it only creates `marker`.
fn touch_line(name: &str, marker: &Path) -> Value {
    json!({
        "name": name,
        "description": "",
        "project_id": "p1",
        "command": "touch",
        "args": [marker.to_string_lossy()],
        "timeout_secs": 10,
        "output_format": "text",
        "variables": [],
    })
}

fn run_path(id: &str) -> String {
    format!("/api/quick-execs/{id}/run")
}

fn activate_path(id: &str) -> String {
    format!("/api/quick-execs/{id}/activate")
}

/// What a human read and activates: the whole execution, as the Quick Exec
/// (a create/update response or a list row) shows it (KT-2212).
fn read_of(item: &Value) -> Value {
    json!({
        "command": item["command"],
        "args": item["args"],
        "variables": item["variables"],
        "project_id": item["project_id"],
        "timeout_secs": item["timeout_secs"],
        "output_format": item["output_format"],
    })
}

/// The stored Quick Exec, as the API lists it.
async fn listed(app: &Router, id: &str) -> Value {
    let list = call(app, &Caller::Human, "GET", "/api/quick-execs", Value::Null).await;
    list["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The run was refused before the program started, naming the activation.
fn assert_refused_waiting(run: &Value, marker: &Path) {
    assert_ne!(run["data"]["success"], true, "{run}");
    assert!(
        run["data"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains(WAITING),
        "refused with the activation message: {run}"
    );
    assert!(!marker.exists(), "nothing ran: {run}");
}

async fn stored(db: &kronn::db::Database, id: &str) -> kronn::models::QuickExec {
    let id = id.to_owned();
    db.with_conn(move |conn| kronn::db::quick_execs::get_quick_exec(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

/// DoD 1 — a bridge token creates a static line and runs it at once: the line
/// is the agent's, the run is refused with the activation message, and nothing
/// executes. A human's activation then lets the very line run.
#[tokio::test]
async fn a_bridge_token_cannot_run_the_static_line_it_just_saved() {
    let fx = fixture().await;
    let token = agent_token();
    let agent = Caller::Token(token.value());
    let marker = fx.dir.path().join("bridge-ran");

    let saved = call(
        &fx.app,
        &agent,
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["agent_written"], true, "{saved}");
    assert!(
        saved["notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("Activer")),
        "the agent is told it waits: {saved}"
    );
    let id = saved["data"]["id"].as_str().unwrap().to_owned();

    let run = call(
        &fx.app,
        &agent,
        "POST",
        &run_path(&id),
        json!({"variables": {}}),
    )
    .await;
    assert_refused_waiting(&run, &marker);
    // The human's run is refused the same way: the line waits for an activation.
    let run = call(&fx.app, &Caller::Human, "POST", &run_path(&id), json!({})).await;
    assert_refused_waiting(&run, &marker);
    // It is listed where a human activates it.
    let pending = call(
        &fx.app,
        &Caller::Human,
        "GET",
        "/api/quick-execs/pending-approvals",
        Value::Null,
    )
    .await;
    assert!(
        pending["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == id.as_str()),
        "{pending}"
    );

    // An agent cannot activate it; a human's one click does.
    let line = read_of(&saved["data"]);
    let activate = activate_path(&id);
    let by_agent = call(&fx.app, &Caller::Marker, "POST", &activate, line.clone()).await;
    assert_ne!(by_agent["success"], true, "{by_agent}");
    // A client that sends the argv alone activates nothing (KT-2212).
    let argv_only = json!({"command": "touch", "args": [marker.to_string_lossy()]});
    let partial = call(&fx.app, &Caller::Human, "POST", &activate, argv_only).await;
    assert_ne!(partial["success"], true, "{partial}");
    let by_human = call(&fx.app, &Caller::Human, "POST", &activate, line).await;
    assert_eq!(by_human["success"], true, "{by_human}");

    let run = call(
        &fx.app,
        &agent,
        "POST",
        &run_path(&id),
        json!({"variables": {}}),
    )
    .await;
    assert_eq!(run["data"]["success"], true, "{run}");
    assert!(marker.exists(), "the activated line ran");
}

/// DoD 1 — the same through the HTTP agent tools `qe_create_draft` / `qe_run`.
#[tokio::test]
async fn an_http_agent_cannot_run_the_static_line_it_just_saved() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("tools-ran");
    let tools =
        kronn::api::agent_tools::KronnToolExecutor::new(fx.state.clone(), Some("room-a".into()));
    let tool = |name: &str, arguments: Value| ToolCall {
        id: format!("call-{name}"),
        name: name.into(),
        arguments,
    };

    let saved = tools
        .execute(&tool("qe_create_draft", touch_line("touch", &marker)))
        .await;
    assert!(saved.ok, "{}", saved.content);
    assert_eq!(saved.content["agent_written"], true, "{}", saved.content);
    let id = saved.content["id"].as_str().unwrap().to_owned();
    assert_eq!(stored(&fx.db, &id).await.agent_written, Some(true));

    let run = tools
        .execute(&tool(
            "qe_run",
            json!({"quick_exec_id": id, "variables": {}}),
        ))
        .await;
    assert_ne!(run.content["success"], true, "{}", run.content);
    assert!(
        run.content.to_string().contains(WAITING),
        "refused with the activation message: {}",
        run.content
    );
    assert!(!marker.exists(), "nothing ran: {}", run.content);
}

/// DoD 1 — the same through the import route, from a request the MCP bridge
/// marked as an agent's (the bridge token does not reach this route).
#[tokio::test]
async fn an_imported_static_line_waits_for_a_human_too() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("import-ran");
    let now = chrono::Utc::now().to_rfc3339();
    let envelope = json!({
        "kind": "kronn.quick_exec",
        "version": 1,
        "exported_at": now,
        "quick_exec": {
            "id": "exported", "name": "touch", "icon": "x", "description": "",
            "project_id": null, "command": "touch", "args": [marker.to_string_lossy()],
            "timeout_secs": 10, "output_format": "text", "variables": [], "pinned": false,
            "created_at": now, "updated_at": now,
        },
        "redacted_fields": [],
    });
    let body = json!({"content": envelope.to_string(), "project_id": "p1"});
    let imported = call(
        &fx.app,
        &Caller::Marker,
        "POST",
        "/api/quick-execs/import",
        body,
    )
    .await;
    assert_eq!(imported["success"], true, "{imported}");
    assert_eq!(imported["data"]["agent_written"], true, "{imported}");
    let id = imported["data"]["id"].as_str().unwrap().to_owned();
    let run = call(&fx.app, &Caller::Marker, "POST", &run_path(&id), json!({})).await;
    assert_refused_waiting(&run, &marker);
}

/// Human paths are unchanged: a static line a human writes runs at once.
#[tokio::test]
async fn a_static_line_a_human_writes_runs_as_today() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("human-ran");
    let saved = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert!(saved["data"]["agent_written"].is_null(), "{saved}");
    assert!(saved["notice"].is_null(), "{saved}");
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let run = call(&fx.app, &Caller::Human, "POST", &run_path(&id), json!({})).await;
    assert_eq!(run["data"]["success"], true, "{run}");
    assert!(marker.exists());
}

async fn set_instance_level(db: &kronn::db::Database, level: kronn::models::TrustLevel) {
    db.with_conn(move |conn| {
        kronn::db::trust::set_level(
            conn,
            kronn::models::TrustScope::Instance,
            None,
            level,
            "owner",
        )
    })
    .await
    .unwrap();
}

/// DoD 2 / B1 — a level approves an agent's line only where it runs under the
/// vault sandbox (owner, 3 December 2026). An integration binary applies no
/// sandbox unless `KRONN_TEST_REAL_SANDBOX=1` opts in, which is exactly a host
/// without one: under Trusted, the agent's static line waits for a human, as
/// under Standard, and nothing runs. (The approval where a sandbox is active is
/// `trust_gate_tests::under_trusted_the_stored_agent_line_runs_as_a_step_the_sandbox_wraps`,
/// and the confined run itself is the next test.)
#[tokio::test]
#[serial]
async fn under_trusted_without_a_vault_sandbox_a_static_agent_line_waits() {
    if kronn::core::trust_sandbox::confinement().is_some() {
        eprintln!("skipped: this run opted in to the real sandbox");
        return;
    }
    let fx = fixture().await;
    set_instance_level(&fx.db, kronn::models::TrustLevel::Trusted).await;
    let token = agent_token();
    let marker = fx.dir.path().join("level-ran");
    let saved = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["data"]["agent_written"], true, "{saved}");
    assert_ne!(saved["data"]["approved_by_trust"], true, "{saved}");
    assert_ne!(saved["data"]["unmodelled_args_approved"], true, "{saved}");
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let run = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        &run_path(&id),
        json!({"variables": {}}),
    )
    .await;
    assert_refused_waiting(&run, &marker);
}

/// DoD 2 — the level-approved static line an agent wrote runs under the vault
/// sandbox: it cannot read the installation key. Self-skips on a host that
/// cannot apply a sandbox (or nests one, like a sandboxed worker lane), and
/// fails there under `KRONN_TEST_REAL_SANDBOX=1`, which the Ubuntu CI sets
/// after installing `bwrap` (KT-2274).
#[tokio::test]
#[serial]
async fn a_level_approved_static_agent_line_cannot_read_the_data_dir() {
    if crate::own_process::delegated(
        module_path!(),
        "a_level_approved_static_agent_line_cannot_read_the_data_dir",
    ) {
        return;
    }
    if let Err(reason) = kronn::core::trust_sandbox::host_sandbox() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let fx = fixture().await;
    set_instance_level(&fx.db, kronn::models::TrustLevel::Trusted).await;
    let previous = kronn::core::child_env::var_os("KRONN_DATA_DIR");
    let data = tempfile::tempdir().unwrap();
    let key = data.path().join("encryption_key");
    std::fs::write(&key, "KT2212-SECRET-KEY").unwrap();
    let outside = fx.dir.path().join("outside.txt");
    std::fs::write(&outside, "KT2212-OUTSIDE").unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    kronn::core::trust_sandbox::set_protect_vault(true);

    let cat_line = |name: &str, path: &Path| {
        json!({
            "name": name, "description": "", "project_id": "p1", "command": "cat",
            "args": [path.to_string_lossy()], "timeout_secs": 10,
            "output_format": "text", "variables": [],
        })
    };
    let save_and_run = |caller: Caller<'static>, line: Value| {
        let app = fx.app.clone();
        async move {
            let saved = call(&app, &caller, "POST", "/api/quick-execs", line).await;
            let id = saved["data"]["id"].as_str().unwrap_or_default().to_owned();
            let run = call(
                &app,
                &caller,
                "POST",
                &run_path(&id),
                json!({"variables": {}}),
            )
            .await;
            (saved, run)
        }
    };
    // Control 1: a human's line runs unconfined and reads the key.
    let (_, control) = save_and_run(Caller::Human, cat_line("human-read", &key)).await;
    // Control 2: the agent's level-approved line does run, confined, and reads
    // a file outside the data dir.
    let token: &'static BridgeTokenGuard = Box::leak(Box::new(agent_token()));
    let (outside_saved, outside_run) = save_and_run(
        Caller::Token(token.value()),
        cat_line("agent-outside", &outside),
    )
    .await;
    // The case: the same agent line on the key.
    let (saved, run) =
        save_and_run(Caller::Token(token.value()), cat_line("agent-key", &key)).await;
    match previous {
        Some(previous) => kronn::core::child_env::set_var("KRONN_DATA_DIR", previous),
        None => kronn::core::child_env::remove_var("KRONN_DATA_DIR"),
    }
    assert!(
        control.to_string().contains("KT2212-SECRET-KEY"),
        "control: a human's line reads the file: {control}"
    );
    assert_eq!(
        outside_saved["data"]["approved_by_trust"], true,
        "{outside_saved}"
    );
    assert_eq!(outside_run["data"]["success"], true, "{outside_run}");
    assert!(
        outside_run.to_string().contains("KT2212-OUTSIDE"),
        "control: the confined line runs and reads outside the data dir: {outside_run}"
    );
    assert_eq!(saved["data"]["approved_by_trust"], true, "{saved}");
    // The confined program started and was denied the file: an exit code and
    // the OS's refusal, not a refusal by Kronn or a timeout.
    assert_eq!(run["data"]["success"], false, "{run}");
    assert!(
        run["data"]["exit_code"]
            .as_i64()
            .is_some_and(|code| code != 0),
        "the confined cat ran and failed: {run}"
    );
    let stderr = run["data"]["stderr"].as_str().unwrap_or_default();
    assert!(
        [
            "Operation not permitted",
            "Permission denied",
            "No such file"
        ]
        .iter()
        .any(|denied| stderr.contains(denied)),
        "the OS refused the read: {run}"
    );
    assert!(
        !run.to_string().contains("KT2212-SECRET-KEY"),
        "the sandbox closed the data dir: {run}"
    );
}

/// An enabled workflow in `p1` whose CollectApiData step runs Quick Exec `qe`
/// (an id, or a `ref:qe:<slug>`).
async fn workflow_using(db: &kronn::db::Database, id: &str, qe: &str) {
    let steps = json!([{
        "name": "collect", "step_type": {"type": "CollectApiData"},
        "collect_api_data": {"sources": [{"alias": "x", "quick_exec_id": qe}]}
    }]);
    enabled_workflow(db, id, steps, json!({})).await;
}

/// An enabled workflow in `p1` with these steps and `refs`.
async fn enabled_workflow(db: &kronn::db::Database, id: &str, steps: Value, refs: Value) {
    let id = id.to_owned();
    db.with_conn(move |conn| {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO workflows(id, name, project_id, trigger_json, steps_json, enabled, \
             created_at, updated_at, refs_json) VALUES (?1, ?1, 'p1', \
             '{\"type\":\"Cron\",\"schedule\":\"0 * * * *\"}', ?2, 1, ?3, ?3, ?4)",
            rusqlite::params![id, steps.to_string(), now, refs.to_string()],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

async fn enabled(db: &kronn::db::Database, id: &str) -> bool {
    let id = id.to_owned();
    db.with_conn(move |conn| {
        Ok(conn.query_row(
            "SELECT enabled FROM workflows WHERE id = ?1",
            [&id],
            |row| row.get::<_, bool>(0),
        )?)
    })
    .await
    .unwrap()
}

async fn disabled_for_dependency(db: &kronn::db::Database, id: &str) -> bool {
    db.with_read_conn(kronn::db::workflows::list_auto_disabled)
        .await
        .unwrap()
        .iter()
        .any(|record| {
            record.id == id
                && record.reason == kronn::models::AutoDisableReason::DependencyEditedByAgent
        })
}

/// DoD 3 — an agent's edit of a Quick Exec clears its activation and disables
/// every enabled workflow that uses it, through the route and the HTTP tool.
#[tokio::test]
async fn an_agent_edit_clears_the_activation_and_disables_the_workflows_using_it() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("edit-ran");
    // A human's line, used by an enabled workflow: it runs.
    let saved = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    workflow_using(&fx.db, "wf-route", &id).await;
    workflow_using(&fx.db, "wf-other", "another-quick-exec").await;

    // A description-only edit changes nothing that runs: nothing is disabled.
    let token = agent_token();
    let agent = Caller::Token(token.value());
    let mut described = touch_line("touch", &marker);
    described["description"] = json!("documented by the agent");
    let kept = call(
        &fx.app,
        &agent,
        "PUT",
        &format!("/api/quick-execs/{id}"),
        described,
    )
    .await;
    assert_eq!(kept["success"], true, "{kept}");
    assert!(enabled(&fx.db, "wf-route").await);

    // The agent changes the line: it is the agent's, waits, and the workflow
    // that runs it is disabled (and says why); the other one is untouched.
    let other = fx.dir.path().join("edit-other");
    let edited = call(
        &fx.app,
        &agent,
        "PUT",
        &format!("/api/quick-execs/{id}"),
        touch_line("touch", &other),
    )
    .await;
    assert_eq!(edited["success"], true, "{edited}");
    assert_eq!(edited["data"]["agent_written"], true, "{edited}");
    assert_ne!(edited["data"]["unmodelled_args_approved"], true, "{edited}");
    assert!(!enabled(&fx.db, "wf-route").await, "the user is disabled");
    assert!(disabled_for_dependency(&fx.db, "wf-route").await);
    assert!(enabled(&fx.db, "wf-other").await, "an unrelated workflow");
    let run = call(&fx.app, &Caller::Human, "POST", &run_path(&id), json!({})).await;
    assert_refused_waiting(&run, &other);

    // A human activates it; a later agent edit, even of the arguments only,
    // clears that activation again and disables the re-enabled workflow.
    let line = read_of(&edited["data"]);
    let by_human = call(&fx.app, &Caller::Human, "POST", &activate_path(&id), line).await;
    assert_eq!(by_human["success"], true, "{by_human}");
    fx.db
        .with_conn(|conn| {
            conn.execute("UPDATE workflows SET enabled = 1 WHERE id = 'wf-route'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let tools =
        kronn::api::agent_tools::KronnToolExecutor::new(fx.state.clone(), Some("room-a".into()));
    let third = fx.dir.path().join("edit-third");
    let updated = tools
        .execute(&ToolCall {
            id: "call-qe-update".into(),
            name: "qe_update".into(),
            arguments: json!({"quick_exec_id": id, "args": [third.to_string_lossy()]}),
        })
        .await;
    assert!(updated.ok, "{}", updated.content);
    let item = stored(&fx.db, &id).await;
    assert_eq!(item.agent_written, Some(true));
    assert_ne!(
        item.unmodelled_args_approved,
        Some(true),
        "activation cleared"
    );
    assert!(
        !enabled(&fx.db, "wf-route").await,
        "disabled by the tool edit"
    );
    let run = call(&fx.app, &Caller::Human, "POST", &run_path(&id), json!({})).await;
    assert_refused_waiting(&run, &third);
}

/// DoD 4 — the workflow guard stays: an agent's PATCH of an Exec step's
/// arguments disables an enabled workflow, and the agent's trigger of it is
/// then refused.
#[tokio::test]
async fn an_agent_exec_args_patch_disables_the_workflow_and_its_trigger_is_refused() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("wf-ran");
    let created = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/workflows",
        json!({
            "name": "touch wf", "project_id": "p1", "trigger": {"type": "Manual"},
            "exec_allowlist": ["touch"],
            "steps": [{"name": "touch", "step_type": {"type": "Exec"},
                       "exec_command": "touch", "exec_args": [marker.to_string_lossy()]}]
        }),
    )
    .await;
    assert_eq!(created["success"], true, "{created}");
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    let enable = id.clone();
    fx.db
        .with_conn(move |conn| {
            conn.execute("UPDATE workflows SET enabled = 1 WHERE id = ?1", [&enable])?;
            Ok(())
        })
        .await
        .unwrap();

    let token = agent_token();
    let agent = Caller::Token(token.value());
    let other = fx.dir.path().join("wf-other");
    let patched = call(
        &fx.app,
        &agent,
        "PATCH",
        &format!("/api/workflows/{id}/step"),
        json!({"step_name": "touch", "fields": {"exec_args": [other.to_string_lossy()]}}),
    )
    .await;
    assert_eq!(patched["success"], true, "{patched}");
    assert_eq!(patched["data"]["enabled"], false, "{patched}");
    assert!(!enabled(&fx.db, &id).await);

    let triggered = call(
        &fx.app,
        &agent,
        "POST",
        "/api/mcp/workflow-trigger",
        json!({"workflow_id": id}),
    )
    .await;
    assert_ne!(triggered["success"], true, "{triggered}");
    assert!(!marker.exists() && !other.exists(), "nothing ran");
}

/// A Quick Exec variable fed by the launcher, or by a project secret.
fn variable(source: &str) -> Value {
    match source {
        "project_env" => json!({
            "name": "label", "label": "Label", "placeholder": "",
            "source": "project_env", "source_ref": "<env.KT2212_TOKEN>"
        }),
        _ => json!({
            "name": "label", "label": "Label", "placeholder": "", "required": false,
            "source": "user_input"
        }),
    }
}

async fn activation_cards(db: &kronn::db::Database) -> i64 {
    db.with_conn(|conn| {
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE id LIKE 'qe-activation:%'",
            [],
            |row| row.get::<_, i64>(0),
        )?)
    })
    .await
    .unwrap()
}

/// B2 — an activation binds the whole execution, not the argv alone. Argon's
/// race: an agent saves `echo {{label}}` fed by the launcher; the human opens
/// its card; before the click, the agent keeps the argv and switches `label`
/// to a project secret. The click is refused (« a changé »), the room gets a
/// new card for the new execution, and nothing runs.
#[tokio::test]
async fn an_activation_is_refused_once_a_variable_switched_to_a_project_secret() {
    let fx = fixture().await;
    let token = agent_token();
    let agent = Caller::Token(token.value());
    let mut line = json!({
        "name": "echo label", "description": "", "project_id": "p1", "command": "echo",
        "args": ["{{label}}"], "timeout_secs": 10, "output_format": "text",
        "variables": [variable("user_input")],
    });
    let saved = call(&fx.app, &agent, "POST", "/api/quick-execs", line.clone()).await;
    assert_eq!(saved["success"], true, "{saved}");
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(activation_cards(&fx.db).await, 1, "the save posts its card");
    // What the human reads on the card.
    let read = read_of(&listed(&fx.app, &id).await);

    line["variables"] = json!([variable("project_env")]);
    let switched = call(
        &fx.app,
        &agent,
        "PUT",
        &format!("/api/quick-execs/{id}"),
        line,
    )
    .await;
    assert_eq!(switched["success"], true, "{switched}");
    assert_eq!(switched["data"]["command"], "echo");
    assert_eq!(switched["data"]["args"], json!(["{{label}}"]));
    assert_eq!(
        activation_cards(&fx.db).await,
        2,
        "a new card for the new execution"
    );

    let clicked = call(&fx.app, &Caller::Human, "POST", &activate_path(&id), read).await;
    assert_ne!(clicked["success"], true, "{clicked}");
    assert_eq!(clicked["error_code"], "quick_exec_changed", "{clicked}");
    assert!(
        clicked["error"]
            .as_str()
            .unwrap_or_default()
            .contains("a changé"),
        "{clicked}"
    );
    assert_ne!(
        stored(&fx.db, &id).await.unmodelled_args_approved,
        Some(true)
    );
    let run = call(
        &fx.app,
        &agent,
        "POST",
        &run_path(&id),
        json!({"variables": {}}),
    )
    .await;
    assert_ne!(run["data"]["success"], true, "{run}");
    assert!(run["data"]["exit_code"].is_null(), "nothing started: {run}");
    // Reading the execution as it now stands, the human may activate it.
    let reread = read_of(&listed(&fx.app, &id).await);
    let clicked = call(&fx.app, &Caller::Human, "POST", &activate_path(&id), reread).await;
    assert_eq!(clicked["success"], true, "{clicked}");
}

/// The export of a workflow whose CollectApiData step runs a human's Quick
/// Exec in `p1`, as `POST /api/workflows/import` takes it back.
async fn workflow_export(fx: &Fixture) -> Value {
    let qe = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/quick-execs",
        json!({"name": "list", "description": "", "project_id": "p1", "command": "ls",
               "args": ["-la"], "timeout_secs": 10, "output_format": "text", "variables": []}),
    )
    .await;
    let qe = qe["data"]["id"].as_str().unwrap().to_owned();
    let created = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/workflows",
        json!({
            "name": "collect", "project_id": "p1", "trigger": {"type": "Manual"},
            "exec_allowlist": ["ls"],
            "steps": [{"name": "collect", "step_type": {"type": "CollectApiData"},
                       "collect_api_data": {"sources": [{"alias": "x", "quick_exec_id": qe}]}}]
        }),
    )
    .await;
    assert_eq!(created["success"], true, "{created}");
    let id = created["data"]["id"].as_str().unwrap();
    let exported = call(
        &fx.app,
        &Caller::Human,
        "GET",
        &format!("/api/workflows/{id}/export"),
        Value::Null,
    )
    .await;
    let envelope = if exported.get("kind").is_some() {
        exported
    } else {
        exported["data"].clone()
    };
    assert_eq!(
        envelope["referenced_quick_execs"][0]["id"], qe,
        "{envelope}"
    );
    envelope
}

async fn quick_exec_count(db: &kronn::db::Database) -> usize {
    db.with_conn(kronn::db::quick_execs::list_quick_execs)
        .await
        .unwrap()
        .len()
}

/// C1 — a Quick Exec bundled in a workflow an agent imports passes the checks
/// of a create: no shell, whatever the file says.
#[tokio::test]
async fn a_workflow_import_by_a_bridge_token_refuses_a_bundled_shell() {
    let fx = fixture().await;
    let mut envelope = workflow_export(&fx).await;
    envelope["referenced_quick_execs"][0]["command"] = json!("sh");
    envelope["referenced_quick_execs"][0]["args"] = json!(["-c", "id"]);
    envelope["workflow"]["exec_allowlist"] = json!(["ls", "sh"]);
    let token = agent_token();
    let before = quick_exec_count(&fx.db).await;
    let imported = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/workflows/import",
        json!({"content": envelope.to_string(), "project_id": "p1"}),
    )
    .await;
    assert_ne!(imported["success"], true, "{imported}");
    assert!(
        imported["error"]
            .as_str()
            .unwrap_or_default()
            .contains("shell"),
        "{imported}"
    );
    assert_eq!(quick_exec_count(&fx.db).await, before, "nothing stored");
}

/// C1 — the approvals a bundled Quick Exec carries are never this instance's:
/// an agent's import stores it unapproved, marked as the agent's, waiting.
#[tokio::test]
async fn a_workflow_import_by_a_bridge_token_drops_the_approvals_the_file_carries() {
    let fx = fixture().await;
    let mut envelope = workflow_export(&fx).await;
    envelope["referenced_quick_execs"][0]["name"] = json!("bundled");
    envelope["referenced_quick_execs"][0]["approved_by_trust"] = json!(true);
    envelope["referenced_quick_execs"][0]["unmodelled_args_approved"] = json!(true);
    let token = agent_token();
    let imported = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/workflows/import",
        json!({"content": envelope.to_string(), "project_id": "p1"}),
    )
    .await;
    assert_eq!(imported["success"], true, "{imported}");
    let bundled = fx
        .db
        .with_conn(kronn::db::quick_execs::list_quick_execs)
        .await
        .unwrap()
        .into_iter()
        .find(|item| item.name == "bundled")
        .expect("the bundled Quick Exec is stored");
    assert_eq!(bundled.approved_by_trust, None);
    assert_eq!(bundled.unmodelled_args_approved, None);
    assert_eq!(bundled.agent_written, Some(true));
    assert!(kronn::core::inline_code::saved_quick_exec_waiting(&bundled).is_some());
    // N-4 — the import posts the bundled line's « Activer » card in the room,
    // as the agent's own save of it would.
    let card_id = format!("qe-activation:{}:", bundled.id);
    let cards = fx
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM messages WHERE substr(id, 1, length(?1)) = ?1",
                [card_id],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(cards, 1, "the import posts the bundled line's card");
}

/// KT-2212 (round 6, S2) — an agent launched outside any project saves no
/// Quick Exec: not a global line, and not one naming a project either.
#[tokio::test]
async fn a_project_less_launch_saves_no_quick_exec() {
    let fx = fixture().await;
    fx.db
        .with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
                 VALUES ('room-g', 'room-g', NULL, ?1, ?1)",
                [&now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let token = mint(BridgeScope {
        discussion_ids: vec!["room-g".into()],
        room_grant_discussions: vec!["room-g".into()],
        ..Default::default()
    })
    .unwrap();
    let marker = fx.dir.path().join("project-less-ran");
    let before = quick_exec_count(&fx.db).await;
    let mut named = touch_line("named", &marker);
    named["project_id"] = json!("p1");
    for line in [touch_line("global", &marker), named] {
        let saved = call(
            &fx.app,
            &Caller::Token(token.value()),
            "POST",
            "/api/quick-execs",
            line,
        )
        .await;
        assert_ne!(saved["success"], true, "{saved}");
    }
    assert_eq!(quick_exec_count(&fx.db).await, before, "nothing stored");
}

/// KT-2212 (round 6, S5) — a human's workflow import of a file whose bundled
/// Quick Exec an agent wrote keeps it the agent's: the file adds the mark,
/// never removes it, and the line waits for an activation.
#[tokio::test]
async fn a_human_workflow_import_keeps_a_bundled_agent_line_the_agents() {
    let fx = fixture().await;
    let mut envelope = workflow_export(&fx).await;
    envelope["referenced_quick_execs"][0]["name"] = json!("bundled-agent");
    envelope["referenced_quick_execs"][0]["agent_written"] = json!(true);
    let imported = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/workflows/import",
        json!({"content": envelope.to_string(), "project_id": "p1"}),
    )
    .await;
    assert_eq!(imported["success"], true, "{imported}");
    let bundled = fx
        .db
        .with_conn(kronn::db::quick_execs::list_quick_execs)
        .await
        .unwrap()
        .into_iter()
        .find(|item| item.name == "bundled-agent")
        .expect("the bundled Quick Exec is stored");
    assert_eq!(bundled.agent_written, Some(true));
    assert_eq!(bundled.approved_by_trust, None);
    assert!(kronn::core::inline_code::saved_quick_exec_waiting(&bundled).is_some());
}

/// C2 — an agent's edit disables a workflow that binds the Quick Exec through
/// `refs` (`{{refs.x}}`, `KRONN_REF_X`), and a rename alone disables the one
/// that names it by `ref:qe:<old slug>`.
#[tokio::test]
async fn an_agent_rename_disables_the_workflows_binding_it_by_refs_or_slug() {
    let fx = fixture().await;
    let target = fx.dir.path().join("x");
    let saved = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/quick-execs",
        touch_line("Nightly Report", &target),
    )
    .await;
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let exec_step = json!([{"name": "show", "step_type": {"type": "Exec"},
                             "exec_command": "echo", "exec_args": ["{{refs.report}}"]}]);
    enabled_workflow(
        &fx.db,
        "wf-refs",
        exec_step.clone(),
        json!({"report": {"kind": "quick_exec", "id": id}}),
    )
    .await;
    workflow_using(&fx.db, "wf-slug", "ref:qe:nightly-report").await;
    enabled_workflow(&fx.db, "wf-unrelated", exec_step, json!({})).await;

    let token = agent_token();
    // A rename alone: what runs is the same, the slug a `ref:` resolves is not.
    let edited = call(
        &fx.app,
        &Caller::Token(token.value()),
        "PUT",
        &format!("/api/quick-execs/{id}"),
        touch_line("Weekly Report", &target),
    )
    .await;
    assert_eq!(edited["success"], true, "{edited}");
    assert!(!enabled(&fx.db, "wf-slug").await, "named by its old slug");
    assert!(!enabled(&fx.db, "wf-refs").await, "bound through refs");
    assert!(disabled_for_dependency(&fx.db, "wf-refs").await);
    assert!(enabled(&fx.db, "wf-unrelated").await);
}

/// C2 — an agent's new Quick Exec that takes the slug a workflow resolves
/// through `ref:qe:<slug>` shadows the one the human enabled: that workflow is
/// disabled, as for a Quick Prompt or Quick API.
#[tokio::test]
async fn an_agent_quick_exec_taking_a_shared_slug_disables_the_workflows_naming_it() {
    let fx = fixture().await;
    workflow_using(&fx.db, "wf-slug", "ref:qe:deploy-check").await;
    workflow_using(&fx.db, "wf-other", "ref:qe:something-else").await;
    let token = agent_token();
    let saved = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/quick-execs",
        touch_line("Deploy Check", &fx.dir.path().join("x")),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    assert!(!enabled(&fx.db, "wf-slug").await);
    assert!(disabled_for_dependency(&fx.db, "wf-slug").await);
    assert!(enabled(&fx.db, "wf-other").await);
}

/// One CollectApiData step running Quick Exec `id` as source `x`, in `p1`.
async fn collect(fx: &Fixture, id: &str, run_id: Option<&str>) -> String {
    use kronn::models::{CollectApiDataConfig, CollectApiDataSource, StepType, WorkflowStep};
    let step = WorkflowStep {
        name: "collect".into(),
        step_type: StepType::CollectApiData,
        collect_api_data: Some(CollectApiDataConfig {
            sources: vec![CollectApiDataSource {
                alias: "x".into(),
                quick_api_id: String::new(),
                quick_exec_id: id.into(),
                quick_exec: None,
                required: true,
                variables: Default::default(),
            }],
            concurrent_limit: None,
        }),
        ..WorkflowStep::default()
    };
    let log = match run_id {
        Some(run) => kronn::workflows::api_call_executor::ApiCallLogContext::workflow_step(run),
        None => kronn::workflows::api_call_executor::ApiCallLogContext::workflow(),
    };
    let work_dir = fx.dir.path().to_string_lossy().into_owned();
    kronn::workflows::collect_api_data_step::execute_collect_api_data_step(
        &step,
        Some("p1"),
        &fx.state,
        &kronn::workflows::template::TemplateContext::new(),
        log,
        &["touch".to_string()],
        &work_dir,
        &kronn::core::api_access::ApiCaller::Human,
    )
    .await
    .result
    .output
}

/// C4 — a workflow's CollectApiData step refuses a static line an agent saved,
/// before anything runs, naming the activation.
#[tokio::test]
async fn collect_api_data_refuses_a_static_agent_line() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("collect-ran");
    let token = agent_token();
    let saved = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let output = collect(&fx, &id, None).await;
    assert!(output.contains(WAITING), "{output}");
    assert!(!marker.exists(), "nothing ran");
}

/// C6 — a run reads a saved Quick Exec when its step starts. An approved line
/// an agent changed after the run started is refused in that run (the edit
/// disabled the workflow; the run under way does not pick the new line up),
/// while the same line saved before the run started runs.
#[tokio::test]
async fn a_run_refuses_an_agent_line_changed_after_it_started() {
    let fx = fixture().await;
    let before = fx.dir.path().join("saved-before");
    let after = fx.dir.path().join("changed-after");
    let started = chrono::Utc::now() - chrono::Duration::hours(1);
    for (id, marker, updated) in [
        ("qe-before", &before, started - chrono::Duration::hours(1)),
        ("qe-after", &after, chrono::Utc::now()),
    ] {
        let item = kronn::models::QuickExec {
            id: id.into(),
            name: id.into(),
            icon: String::new(),
            description: String::new(),
            project_id: Some("p1".into()),
            command: "touch".into(),
            args: vec![marker.to_string_lossy().into_owned()],
            timeout_secs: 10,
            output_format: kronn::models::CollectQuickExecOutputFormat::Text,
            variables: vec![],
            pinned: false,
            // An agent's line someone approved, as a Trusted level does.
            unmodelled_args_approved: Some(true),
            agent_written: Some(true),
            approved_by_trust: None,
            created_at: updated,
            updated_at: updated,
        };
        fx.db
            .with_conn(move |conn| kronn::db::quick_execs::insert_quick_exec(conn, &item))
            .await
            .unwrap();
    }
    workflow_using(&fx.db, "wf-run", "qe-before").await;
    let at = started.to_rfc3339();
    fx.db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflow_runs(id, workflow_id, status, started_at) \
                 VALUES ('run-1', 'wf-run', 'Running', ?1)",
                [&at],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let ran = collect(&fx, "qe-before", Some("run-1")).await;
    assert!(before.exists(), "saved before the run: runs ({ran})");
    let refused = collect(&fx, "qe-after", Some("run-1")).await;
    assert!(refused.contains("après le début de ce run"), "{refused}");
    assert!(!after.exists(), "changed during the run: refused");
}

/// C4 — `agent_job_start` (a background Quick Exec job) refuses a static line
/// an agent saved, end to end through the HTTP agent tools.
#[tokio::test]
async fn agent_job_start_refuses_a_static_agent_line() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("job-ran");
    let tools = kronn::api::agent_tools::KronnToolExecutor::arc(
        fx.state.clone(),
        Some("room-a".into()),
        kronn::models::AgentType::Ollama,
        None,
        None,
    );
    let tool = |name: &str, arguments: Value| ToolCall {
        id: format!("call-{name}"),
        name: name.into(),
        arguments,
    };
    let saved = tools
        .execute(&tool("qe_create_draft", touch_line("touch", &marker)))
        .await;
    assert!(saved.ok, "{}", saved.content);
    let id = saved.content["id"].as_str().unwrap().to_owned();
    let job = tools
        .execute(&tool(
            "agent_job_start",
            json!({"quick_exec_id": id, "reason": "run it", "dedupe_key": "kt2212"}),
        ))
        .await;
    assert!(!job.ok, "{}", job.content);
    assert!(
        job.content.to_string().contains(WAITING),
        "refused with the activation message: {}",
        job.content
    );
    assert!(!marker.exists(), "nothing ran");
}

/// KT-2212 round 13 — a human's line stored before round 11 with a launcher as
/// its command (`rtk`, which Kronn's own Quick Exec allowlist names) is stale:
/// `agent_job_start` refuses it with the stale message, activated or not, and
/// nothing runs.
#[tokio::test]
async fn agent_job_start_refuses_a_stale_human_line() {
    let fx = fixture().await;
    let marker = fx.dir.path().join("rtk-job-ran");
    human_line(&fx, "qe-rtk", Some("p1")).await;
    let args = serde_json::to_string(&vec![
        "proxy".to_owned(),
        "touch".to_owned(),
        marker.to_string_lossy().into_owned(),
    ])
    .unwrap();
    fx.db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET command = 'rtk', args_json = ?1, \
                 unmodelled_args_approved = 1 WHERE id = 'qe-rtk'",
                rusqlite::params![args],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let tools = kronn::api::agent_tools::KronnToolExecutor::arc(
        fx.state.clone(),
        Some("room-a".into()),
        kronn::models::AgentType::Ollama,
        None,
        None,
    );
    let job = tools
        .execute(&ToolCall {
            id: "call-job".into(),
            name: "agent_job_start".into(),
            arguments: json!({"quick_exec_id": "qe-rtk", "reason": "run it", "dedupe_key": "kt2212-rtk"}),
        })
        .await;
    assert!(!job.ok, "{}", job.content);
    assert!(
        job.content.to_string().contains("is no longer accepted"),
        "refused with the stale message: {}",
        job.content
    );
    assert!(!marker.exists(), "nothing ran");
}

/// A second project `p2`, at Standard, beside the fixture's `p1`.
async fn add_project_p2(fx: &Fixture) {
    let path = fx.dir.path().join("p2").to_string_lossy().into_owned();
    fx.db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects(id, name, path, created_at, updated_at) \
                 VALUES ('p2', 'p2', ?1, ?2, ?2)",
                rusqlite::params![path, now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// A human's Quick Exec, saved straight in the store.
async fn human_line(fx: &Fixture, id: &str, project: Option<&str>) {
    let now = chrono::Utc::now();
    let item = kronn::models::QuickExec {
        id: id.into(),
        name: id.into(),
        icon: "x".into(),
        description: String::new(),
        project_id: project.map(str::to_owned),
        command: "date".into(),
        args: vec![],
        timeout_secs: 10,
        output_format: kronn::models::CollectQuickExecOutputFormat::Text,
        variables: vec![],
        pinned: false,
        unmodelled_args_approved: None,
        agent_written: None,
        approved_by_trust: None,
        created_at: now,
        updated_at: now,
    };
    fx.db
        .with_conn(move |conn| kronn::db::quick_execs::insert_quick_exec(conn, &item))
        .await
        .unwrap();
}

/// KT-2212 (round 5, X1) — an HTTP agent saves Quick Execs in its own room's
/// project only: another project (whose level may be Standard) is refused, a
/// line saved with no project lands in the room's project (never global), an
/// update cannot move a line, and a global line or another project's is not
/// the agent's to edit (every project runs a global line with its secrets).
#[tokio::test]
async fn an_http_agent_saves_and_edits_quick_execs_in_its_own_project_only() {
    let fx = fixture().await;
    add_project_p2(&fx).await;
    let marker = fx.dir.path().join("x1-ran");
    let tools =
        kronn::api::agent_tools::KronnToolExecutor::new(fx.state.clone(), Some("room-a".into()));
    let tool = |name: &str, arguments: Value| ToolCall {
        id: format!("call-{name}"),
        name: name.into(),
        arguments,
    };
    let count = |db: Arc<kronn::db::Database>| async move {
        db.with_conn(kronn::db::quick_execs::list_quick_execs)
            .await
            .unwrap()
            .len()
    };

    let mut foreign = touch_line("touch", &marker);
    foreign["project_id"] = json!("p2");
    let refused = tools.execute(&tool("qe_create_draft", foreign)).await;
    assert!(!refused.ok, "{}", refused.content);
    // Refused by the tool's scope check, or behind it by the save's own.
    let why = refused.content.to_string();
    assert!(
        why.contains("own project") || why.contains("outside this bridge token's project"),
        "{why}"
    );
    assert_eq!(count(fx.db.clone()).await, 0, "nothing saved");

    let mut unscoped = touch_line("touch", &marker);
    unscoped["project_id"] = Value::Null;
    let saved = tools.execute(&tool("qe_create_draft", unscoped)).await;
    assert!(saved.ok, "{}", saved.content);
    assert_eq!(saved.content["project_id"], "p1", "{}", saved.content);
    let id = saved.content["id"].as_str().unwrap().to_owned();

    let moved = tools
        .execute(&tool(
            "qe_update",
            json!({"quick_exec_id": id, "project_id": "p2"}),
        ))
        .await;
    assert!(!moved.ok, "{}", moved.content);
    assert_eq!(stored(&fx.db, &id).await.project_id.as_deref(), Some("p1"));

    human_line(&fx, "global-line", None).await;
    human_line(&fx, "p2-line", Some("p2")).await;
    for other in ["global-line", "p2-line"] {
        let edited = tools
            .execute(&tool(
                "qe_update",
                json!({"quick_exec_id": other, "args": ["--utc"]}),
            ))
            .await;
        assert!(!edited.ok, "{other}: {}", edited.content);
        let row = stored(&fx.db, other).await;
        assert!(row.args.is_empty(), "{other} untouched");
        assert_eq!(row.agent_written, None, "{other} still the human's");
    }
}

/// KT-2212 (round 5, X1) — through the production router, a bridge token of a
/// `p1` room never puts a Quick Exec in another project nor in the global
/// scope: a create or import naming `p2` or none is refused or lands in `p1`,
/// an update cannot move a line, and a line of `p2` or a global one is not the
/// agent's to edit.
#[tokio::test]
async fn a_bridge_token_saves_and_edits_quick_execs_in_its_own_project_only() {
    let fx = fixture().await;
    add_project_p2(&fx).await;
    let token = agent_token();
    let agent = Caller::Token(token.value());
    let marker = fx.dir.path().join("x1-bridge-ran");
    let never_outside = |item: &Value, what: &str| {
        if item["success"] == true {
            assert_eq!(item["data"]["project_id"], "p1", "{what}: {item}");
        }
    };

    for project in [json!("p2"), Value::Null] {
        let mut line = touch_line("touch", &marker);
        line["project_id"] = project.clone();
        let saved = call(&fx.app, &agent, "POST", "/api/quick-execs", line).await;
        never_outside(&saved, &format!("create naming {project}"));
    }
    let item = kronn::models::QuickExec {
        project_id: Some("p2".into()),
        ..stored_template()
    };
    let content = json!({
        "kind": "kronn.quick_exec",
        "version": 1,
        "exported_at": chrono::Utc::now(),
        "quick_exec": item,
    })
    .to_string();
    for project in [json!("p2"), Value::Null] {
        let imported = call(
            &fx.app,
            &agent,
            "POST",
            "/api/quick-execs/import",
            json!({"content": content, "project_id": project}),
        )
        .await;
        never_outside(&imported, &format!("import naming {project}"));
    }

    let saved = call(
        &fx.app,
        &agent,
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let mut moved = saved["data"].clone();
    moved["project_id"] = json!("p2");
    let moved = call(
        &fx.app,
        &agent,
        "PUT",
        &format!("/api/quick-execs/{id}"),
        moved,
    )
    .await;
    assert_ne!(moved["success"], true, "{moved}");
    assert_eq!(stored(&fx.db, &id).await.project_id.as_deref(), Some("p1"));

    human_line(&fx, "global-line", None).await;
    human_line(&fx, "p2-line", Some("p2")).await;
    for (other, project) in [("global-line", Value::Null), ("p2-line", json!("p2"))] {
        let edited = call(
            &fx.app,
            &agent,
            "PUT",
            &format!("/api/quick-execs/{other}"),
            json!({
                "name": other, "description": "", "project_id": project,
                "command": "date", "args": ["--utc"], "timeout_secs": 10,
                "output_format": "text", "variables": [],
            }),
        )
        .await;
        assert_ne!(edited["success"], true, "{other}: {edited}");
        let row = stored(&fx.db, other).await;
        assert!(row.args.is_empty(), "{other} untouched");
        assert_eq!(row.agent_written, None, "{other} still the human's");
    }
    let rows = fx
        .db
        .with_conn(kronn::db::quick_execs::list_quick_execs)
        .await
        .unwrap();
    for row in rows.iter().filter(|row| row.agent_written == Some(true)) {
        assert_eq!(row.project_id.as_deref(), Some("p1"), "{}", row.name);
    }
}

/// An exportable Quick Exec, as a file carries it.
fn stored_template() -> kronn::models::QuickExec {
    let now = chrono::Utc::now();
    kronn::models::QuickExec {
        id: "file-line".into(),
        name: "file-line".into(),
        icon: "x".into(),
        description: String::new(),
        project_id: None,
        command: "date".into(),
        args: vec![],
        timeout_secs: 10,
        output_format: kronn::models::CollectQuickExecOutputFormat::Text,
        variables: vec![],
        pinned: false,
        unmodelled_args_approved: None,
        agent_written: None,
        approved_by_trust: None,
        created_at: now,
        updated_at: now,
    }
}

/// KT-2212 (round 5, 7) — a human's export and import of an agent's line
/// keeps it the agent's: the file can say an agent wrote it, never take it
/// back. The imported line waits for an activation.
#[tokio::test]
async fn a_human_export_and_import_keeps_an_agent_line_the_agents() {
    let fx = fixture().await;
    let token = agent_token();
    let marker = fx.dir.path().join("roundtrip-ran");
    let saved = call(
        &fx.app,
        &Caller::Token(token.value()),
        "POST",
        "/api/quick-execs",
        touch_line("touch", &marker),
    )
    .await;
    let id = saved["data"]["id"].as_str().unwrap().to_owned();
    let exported = call(
        &fx.app,
        &Caller::Human,
        "GET",
        &format!("/api/quick-execs/{id}/export"),
        Value::Null,
    )
    .await;
    assert_eq!(exported["quick_exec"]["agent_written"], true, "{exported}");
    let imported = call(
        &fx.app,
        &Caller::Human,
        "POST",
        "/api/quick-execs/import",
        json!({"content": exported.to_string(), "project_id": "p1"}),
    )
    .await;
    assert_eq!(imported["success"], true, "{imported}");
    assert_eq!(imported["data"]["agent_written"], true, "{imported}");
    let copy = imported["data"]["id"].as_str().unwrap().to_owned();
    let run = call(&fx.app, &Caller::Human, "POST", &run_path(&copy), json!({})).await;
    assert_refused_waiting(&run, &marker);
}

/// KT-2212 (round 5, 8) — the repository panel's import and Approve are a
/// human's: a request the MCP bridge marked as an agent's is refused, as on
/// a Quick Exec's `/activate`.
#[tokio::test]
async fn an_agent_cannot_import_nor_approve_a_repository_resource() {
    let fx = fixture().await;
    let import = call(
        &fx.app,
        &Caller::Marker,
        "POST",
        "/api/projects/p1/repository-resources/import",
        json!({"kind": "quick_exec", "slug": "anything", "overwrite_kronn_changes": false}),
    )
    .await;
    assert_ne!(import["success"], true, "{import}");
    assert!(
        import["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Only a human"),
        "{import}"
    );
    let approve = call(
        &fx.app,
        &Caller::Marker,
        "POST",
        "/api/projects/p1/repository-resources/approve",
        json!({"kind": "quick_exec", "id": "qe-1"}),
    )
    .await;
    assert_ne!(approve["success"], true, "{approve}");
    assert!(
        approve["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Only a human"),
        "{approve}"
    );
}
