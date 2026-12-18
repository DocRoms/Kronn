//! KT-2447 — an HTTP agent's room turn stores the access it really ran with:
//! the room's level and its source, not the restricted launch of the old switch.
use crate::models::{DiscussionMessage, MessageChannel, MessageRole, TrustLevel, TrustScope};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ROOM: &str = "http-access-room";

/// The room a turn runs in, besides its level.
#[derive(Default)]
struct Room {
    /// The project's directory: a fresh one when `None`.
    project: Option<std::path::PathBuf>,
    no_project: bool,
    /// LiteLLM's tools setting.
    tools_enabled: Option<bool>,
    /// The room is a task worker's.
    worker: bool,
    /// The turn is the claimed dispatch of an HTTP task worker's launch.
    dispatch: bool,
}

fn actor() -> crate::models::OrchestrationActor {
    crate::models::OrchestrationActor {
        kind: crate::models::PlanningActorKind::Backend,
        id: Some("access-record-test".into()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    }
}

fn seed_worker_room(conn: &rusqlite::Connection, http_worker: bool) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at)
         VALUES ('d-parent', 'Parent', datetime('now'), datetime('now'))",
        [],
    )?;
    conn.execute(
        "INSERT INTO planning_tasks (id, task_number, title, status, created_at, updated_at)
         VALUES ('t-worker', 1, 'Worker task', 'todo', datetime('now'), datetime('now'))",
        [],
    )?;
    let mut launch = crate::models::LaunchSingleTaskInput::new("t-worker", "d-parent");
    if http_worker {
        launch.worker_target_kind = Some(crate::models::MessageTargetKind::DiscussionAgent);
        launch.worker_agent_type = Some("LiteLlm".into());
    }
    let execution =
        crate::db::orchestration::launch_single_task(conn, &launch, &actor())?.execution;
    crate::db::orchestration::set_execution_sub_discussion(conn, &execution.id, ROOM)?;
    Ok(())
}

/// The worker's launch through the provisioning checkpoint, as an HTTP worker
/// (`discussion_agent`) is launched, then its dispatch claimed.
fn seed_worker_dispatch(
    conn: &rusqlite::Connection,
    brief: &DiscussionMessage,
) -> anyhow::Result<String> {
    let execution = crate::db::orchestration::get_execution_for_sub_discussion(conn, ROOM)?
        .ok_or_else(|| anyhow::anyhow!("no worker execution"))?;
    let execution = crate::api::orchestration::advance_to_provisioning(conn, execution, &actor())?;
    let target = crate::models::MessageTarget::discussion_agent(crate::models::AgentType::LiteLlm);
    let outcome = crate::db::orchestration::commit_provisioning_checkpoint(
        conn,
        &crate::db::orchestration::ProvisioningCheckpoint {
            exec_id: &execution.id,
            sub_discussion_id: ROOM,
            task_reference: "t-worker",
            attempt_no: 0,
            brief,
            target: &target,
            actor: &actor(),
        },
    )?;
    let crate::db::orchestration::CheckpointOutcome::Committed { dispatch_job_id } = outcome else {
        anyhow::bail!("the provisioning checkpoint did not commit");
    };
    conn.execute(
        "UPDATE agent_dispatch_jobs SET status = 'Running', claimed_at = datetime('now') WHERE id = ?1",
        [&dispatch_job_id],
    )?;
    Ok(dispatch_job_id)
}

/// One LiteLLM turn in `room` at `level`, against a local upstream: the access
/// stored on its reply.
async fn recorded_access(level: TrustLevel, room: Room) -> Value {
    let state = run_turn(level, room).await;
    let stored: Option<String> = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT access FROM messages WHERE discussion_id = ?1 AND role = 'Agent'",
                [ROOM],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    serde_json::from_str(&stored.expect("the reply records its access")).unwrap()
}

/// One LiteLLM turn in `room` at `level`, against a local upstream, run to its end.
async fn run_turn(level: TrustLevel, room: Room) -> crate::AppState {
    let fresh = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let frame = json!({"choices":[{"index":0,"delta":{"content":"done"},"finish_reason":"stop"}]});
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    let mut config = crate::core::config::default_config();
    config.agents.lite_llm.base_url = Some(server.uri());
    config.agents.model_tiers.lite_llm.default = Some("proxy-model".into());
    config.agents.lite_llm.tools_enabled = room.tools_enabled;
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let project_path = room.project.unwrap_or_else(|| fresh.path().to_path_buf());
    let project_path = project_path.canonicalize().unwrap();
    let project_path = project_path.to_string_lossy().into_owned();
    let (no_project, worker, dispatch) = (room.no_project, room.worker, room.dispatch);
    let dispatch_id = db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-http', 'Project', ?1, datetime('now'), datetime('now'))",
            [&project_path],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at, awaiting_agent)
             VALUES (?1, ?2, 'Room', 'LiteLlm', 'en', datetime('now'), datetime('now'), 1)",
            rusqlite::params![ROOM, (!no_project).then_some("p-http")],
        )?;
        if worker {
            seed_worker_room(conn, dispatch)?;
        }
        crate::db::trust::set_level(conn, TrustScope::Room, Some(ROOM), level, "t")?;
        let user = DiscussionMessage {
            id: "u1".into(),
            role: MessageRole::User,
            channel: MessageChannel::Main,
            content: "commit the change".into(),
            agent_type: None,
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
            recovered_partial: false,
            auth_mode: None,
            model_tier: None,
            model: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            source_msg_id: None,
            duration_ms: None,
            lint_report: None,
            target_agent: None,
            reply_to_message_id: None,
        };
        crate::db::discussions::insert_message(conn, ROOM, &user)?;
        let brief = DiscussionMessage {
            id: "brief".into(),
            ..user
        };
        dispatch
            .then(|| seed_worker_dispatch(conn, &brief))
            .transpose()
    })
    .await
    .unwrap();
    let state = crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    let response = super::make_agent_stream_inner(
        state.clone(),
        ROOM.into(),
        None,
        None,
        dispatch_id,
        None,
        Some(tx),
    )
    .await
    .into_response();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("bounded turn")
    .expect("SSE body");
    // A worker's reply that delivers nothing still runs to its end, unsuccessful.
    assert!(
        matches!(
            rx.await.unwrap(),
            super::AgentExecutionOutcome::Finished { success } if success != worker
        ),
        "{}",
        String::from_utf8_lossy(&body)
    );
    state
}

fn reasons(record: &Value) -> Vec<&str> {
    record["reasons"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder lands in a scratch home
async fn an_http_turn_records_the_room_level_it_ran_with() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let full = recorded_access(TrustLevel::Full, Room::default()).await;
    assert_eq!(full["level"], "full", "{full}");
    assert_eq!(full["origin"], format!("room:{ROOM}"), "{full}");
    assert_eq!(full["confinement"], "workspace_tools", "{full}");
    assert!(reasons(&full).contains(&"level_full"), "{full}");

    let standard = recorded_access(TrustLevel::Standard, Room::default()).await;
    assert_eq!(standard["level"], "standard", "{standard}");
    assert_eq!(standard["origin"], format!("room:{ROOM}"), "{standard}");
    assert_eq!(standard["confinement"], "workspace_tools", "{standard}");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder lands in a scratch home
async fn an_http_turn_with_its_tools_withheld_records_none() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let room = Room {
        tools_enabled: Some(false),
        ..Room::default()
    };
    let off = recorded_access(TrustLevel::Full, room).await;
    assert_eq!(off["level"], "full", "{off}");
    assert_eq!(off["origin"], format!("room:{ROOM}"), "{off}");
    assert_eq!(off["confinement"], "restricted", "{off}");
    assert!(reasons(&off).contains(&"http_tools_off"), "{off}");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder lands in a scratch home
async fn an_http_turn_in_a_worker_room_records_the_worker_lane() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let room = Room {
        worker: true,
        ..Room::default()
    };
    let lane = recorded_access(TrustLevel::Full, room).await;
    assert_eq!(lane["level"], "standard", "{lane}");
    assert_eq!(lane["origin"], "task_worker", "{lane}");
    assert_eq!(lane["confinement"], "worker_lane", "{lane}");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the scratch home is the shared directory
async fn an_http_turn_without_a_project_or_on_a_shared_directory_records_the_room_level() {
    let home = crate::agents::runner::ScratchHome::enter();
    let room = Room {
        no_project: true,
        ..Room::default()
    };
    let projectless = recorded_access(TrustLevel::Full, room).await;
    assert_eq!(projectless["level"], "full", "{projectless}");
    assert_eq!(
        projectless["origin"],
        format!("room:{ROOM}"),
        "{projectless}"
    );
    assert_eq!(
        projectless["confinement"], "workspace_tools",
        "{projectless}"
    );

    let room = Room {
        project: Some(home.path().to_path_buf()),
        ..Room::default()
    };
    let shared = recorded_access(TrustLevel::Full, room).await;
    assert_eq!(shared["level"], "full", "{shared}");
    assert_eq!(shared["origin"], format!("room:{ROOM}"), "{shared}");
    assert_eq!(shared["confinement"], "restricted", "{shared}");
}

/// KT-2118 — an HTTP task worker's launch is recorded like a CLI worker's, with
/// no agent group: release, the launch hold and boot read it.
#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder lands in a scratch home
async fn an_http_task_worker_launch_is_recorded_with_no_agent_group() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let room = Room {
        worker: true,
        dispatch: true,
        ..Room::default()
    };
    let state = run_turn(TrustLevel::Full, room).await;
    let launch = state
        .db
        .with_read_conn(|conn| {
            let execution = crate::db::orchestration::get_execution_for_sub_discussion(conn, ROOM)?;
            let dispatch = execution.and_then(|execution| execution.dispatch_job_id);
            crate::db::worker_processes::get(conn, dispatch.as_deref().unwrap_or_default())
        })
        .await
        .unwrap()
        .expect("the HTTP worker's launch is recorded");
    assert_eq!(
        launch.instance_id,
        crate::core::dispatch_reaper::instance_id()
    );
    assert_eq!(
        launch.agent_pgid, None,
        "an HTTP worker runs no agent process"
    );
    assert_eq!(launch.agent_type.as_deref(), Some("LiteLlm"));
}
