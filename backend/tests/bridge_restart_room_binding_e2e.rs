//! KT-1514 — after a backend restart, a host CLI gets back the room it is
//! principal of, even when its durable session link names an older room.
//!
//! On 2026-10-30 the owner restarted Kronn. The reloaded bridge resumed the
//! room in its binding file, then gave it up because the session link still
//! named the previous room, and every room-scoped call answered "no disc bound
//! … session already linked to discussion …". The bridge's unit tests mock the
//! backend; this one runs the real bridge against a real server, restarted on
//! the same database file.
#![cfg(unix)] // the bridge keeps its resume credential only when chmod mode bits make it owner-only

use std::{net::SocketAddr, path::Path, process::Stdio, sync::Arc, time::Duration};

use axum::{body::Body, http::Request, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::{io::AsyncWriteExt, sync::RwLock};
use tower::ServiceExt;

use kronn::{build_router_with_auth, db::Database, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};

const OLDER_ROOM: &str = "room-older";
const PRINCIPAL_ROOM: &str = "room-principal";
/// The host Codex conversation: what makes the session durable across reloads.
const CONVERSATION: &str = "5f0c9a52-6d1e-4b8a-9c3e-1a2b3c4d5e6f";

struct Backend {
    app: Router,
    db: Arc<Database>,
    addr: SocketAddr,
    server: tokio::task::JoinHandle<()>,
}

/// A backend process: a fresh state over the database file, served over TCP.
async fn boot(db_path: &Path) -> Backend {
    let db = Arc::new(Database::open_path(&db_path.to_path_buf()).unwrap());
    let mut config = kronn::core::config::default_config();
    config.server.auth_token = None;
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db.clone(),
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let app = build_router_with_auth(state, false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = app
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    Backend {
        app,
        db,
        addr,
        server,
    }
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Value {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(SocketAddr::from((
            [127, 0, 0, 1],
            45678,
        ))));
    let response = app.clone().oneshot(request).await.unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// One run of the real bridge as a host Codex CLI: a single tool call, then EOF.
async fn bridge(addr: SocketAddr, home: &Path, process: &str, tool: &str, args: Value) -> Value {
    use kronn::core::cmd::{async_cmd, ChildRoute};
    let mut child = async_cmd("python3", ChildRoute::Tool)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/disc-introspection-mcp.py"
        ))
        .env_clear()
        .env(
            "PATH",
            kronn::core::child_env::var_os("PATH").unwrap_or_default(),
        )
        .env("HOME", home)
        .env("KRONN_BACKEND_URL", format!("http://{addr}"))
        .env("KRONN_AGENT_TYPE", "Codex")
        .env("CODEX_THREAD_ID", CONVERSATION)
        // A reloaded bridge is a new process: only the credential re-attaches it.
        .env("KRONN_SESSION_ID", process)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": args}});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("the bridge answers within a minute")
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let reply = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|message| message["id"] == 1)
        .unwrap_or_else(|| panic!("no reply to {tool}: {stderr}"));
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    assert_ne!(reply["result"]["isError"], true, "{tool}: {text}");
    serde_json::from_str(text).unwrap_or_else(|_| panic!("{tool}: {text}"))
}

#[tokio::test]
async fn kt1514_restart_resumes_the_principal_room_over_an_older_transfer_link() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let db_path = dir.path().join("kronn.db");

    let first = boot(&db_path).await;
    first
        .db
        .with_conn(|conn| {
            for room in [OLDER_ROOM, PRINCIPAL_ROOM] {
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES (?1, ?1, '2026-10-30T00:00:00Z', '2026-10-30T00:00:00Z')",
                    [room],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let invite = call(
        &first.app,
        "POST",
        &format!("/api/discussions/{PRINCIPAL_ROOM}/invite-peer"),
        Some(json!({})),
    )
    .await;
    let token = invite["data"]["token"].as_str().expect("invite token");

    // The CLI joins the room it will be principal of; the join links its
    // durable session there and keeps the reload credential on disk.
    let joined = bridge(
        first.addr,
        &home,
        "bridge-before-restart",
        "disc_join",
        json!({"token": token}),
    )
    .await;
    assert_eq!(joined["disc_id"], PRINCIPAL_ROOM, "{joined}");
    assert_eq!(joined["session_bound"], true, "{joined}");
    let durable = joined["session_id"].as_str().expect("durable session id");
    let session_pk = joined["session_pk"].clone();

    // The 30/10 state: the durable link names another room through a transfer
    // that the binding file never followed.
    let moved = call(
        &first.app,
        "POST",
        "/api/disc/transfer-session",
        Some(json!({
            "from_disc_id": PRINCIPAL_ROOM,
            "to_disc_id": OLDER_ROOM,
            "source_agent": "Codex",
            "source_session_id": durable,
            "confirm_transfer": true,
        })),
    )
    .await;
    assert_eq!(moved["success"], true, "{moved}");

    // The backend restarts: a new process state on the same database file.
    first.server.abort();
    let _ = first.server.await;
    drop(first.app);
    drop(first.db);
    let second = boot(&db_path).await;

    // A room-scoped call from the reloaded bridge lands in the principal room.
    let appended = bridge(
        second.addr,
        &home,
        "bridge-after-restart",
        "disc_append",
        json!({"content": "back after the restart", "wait_for_reply": false}),
    )
    .await;
    assert_ne!(appended, Value::Null);
    let (rooms, row, open_links) = second
        .db
        .with_conn(move |conn| {
            let rooms = conn
                .prepare("SELECT discussion_id FROM messages WHERE content = ?1")?
                .query_map(["back after the restart"], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let row: (i64, String, String) = conn.query_row(
                "SELECT id, session_id, status FROM discussion_sessions
                  WHERE disc_id = ?1 AND agent_type = 'Codex'",
                [PRINCIPAL_ROOM],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let open_links = conn
                .prepare(
                    "SELECT disc_id FROM disc_source_history
                      WHERE source_agent = 'Codex' AND unlinked_at IS NULL",
                )?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rooms, row, open_links))
        })
        .await
        .unwrap();
    assert_eq!(rooms, [PRINCIPAL_ROOM], "never the older room");
    assert_eq!(json!(row.0), session_pk, "the same participant row");
    assert_eq!(row.1, "bridge-after-restart");
    assert_eq!(row.2, "active");
    // The stale link follows the principal room instead of winning over it.
    assert_eq!(open_links, [PRINCIPAL_ROOM]);
    let found = call(
        &second.app,
        "GET",
        &format!("/api/disc/find_by_session?source_agent=Codex&source_session_id={durable}"),
        None,
    )
    .await;
    assert_eq!(found["data"]["disc_id"], PRINCIPAL_ROOM, "{found}");
    second.server.abort();
}
