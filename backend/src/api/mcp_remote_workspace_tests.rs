// KT-2209 — `qp_run` and `qp_batch_run` can isolate: they accept
// `workspace_mode` (Direct | Isolated) and `base_branch`, checked like the HTTP
// batch route, Direct by default. The project an agent omits is the QP's own,
// else the agent's: its bridge token's, or without a token the room's project
// the bridge sends as `fallback_project_id` — what the bridge's manual says.
use super::*;
use std::sync::Arc;

fn quick_prompt(id: &str, project_id: Option<&str>) -> crate::models::QuickPrompt {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": "Write code", "icon": "Q", "description": "Writes code",
        "prompt_template": "Change a.txt", "project_id": project_id, "variables": [],
        "agent": "ClaudeCode",
        "created_at": "2026-12-02T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z"
    }))
    .unwrap()
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let out = crate::core::cmd::git_cmd()
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository with `main`, `develop` and `release/1.2`: the launch checks
/// that an Isolated base resolves to a commit.
fn git_repo(root: &std::path::Path, name: &str) -> String {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one").unwrap();
    run_git(&repo, &["add", "a.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "one"]);
    run_git(&repo, &["branch", "develop"]);
    run_git(&repo, &["branch", "release/1.2"]);
    repo.to_string_lossy().into_owned()
}

/// `p-qp` and `p-agent` are git repositories under the returned folder;
/// `p-plain` is a folder that is not one.
async fn state() -> (AppState, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    // git searches upward for a repository: a temp dir inside a checkout (as on
    // the integration host) would make `plain` look like one. A `.git` file
    // pointing at nothing stops that search, so `plain` is no repository
    // wherever the temp dir lives.
    std::fs::write(plain.join(".git"), "gitdir: missing-repository\n").unwrap();
    let projects = [
        ("p-qp", git_repo(root.path(), "qp")),
        ("p-agent", git_repo(root.path(), "agent")),
        ("p-plain", plain.to_string_lossy().into_owned()),
    ];
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(move |conn| {
        for (project, path) in &projects {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES (?1, ?1, ?2, 'now', 'now')",
                [project, path.as_str()],
            )?;
        }
        crate::db::quick_prompts::insert_quick_prompt(
            conn,
            &quick_prompt("qp-bound", Some("p-qp")),
        )?;
        crate::db::quick_prompts::insert_quick_prompt(conn, &quick_prompt("qp-global", None))?;
        crate::db::quick_prompts::insert_quick_prompt(
            conn,
            &quick_prompt("qp-plain", Some("p-plain")),
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some(crate::core::crypto::generate_secret());
    let state = AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
    state.declare_installed(&[crate::models::AgentType::ClaudeCode]);
    (state, root)
}

/// An agent's bridge token, launched in `project`.
fn agent_in(
    project: Option<&str>,
) -> Option<axum::Extension<crate::core::bridge_token::BridgeCaller>> {
    Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
        token_id: "token".into(),
        project: project.map(str::to_owned),
        own_discussions: Vec::new(),
        own_run: None,
        agent: None,
        room_agent_of: Vec::new(),
        own_execution: None,
        own_sessions: Vec::new(),
        full_access: false,
    }))
}

fn batch(qp_id: &str, extra: serde_json::Value) -> McpQpBatchRunRequest {
    let mut body = serde_json::json!({
        "qp_id": qp_id,
        "items": [{"title": "One"}, {"title": "Two"}],
    });
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    serde_json::from_value(body).unwrap()
}

fn single(qp_id: &str, extra: serde_json::Value) -> McpQpRunRequest {
    let mut body = serde_json::json!({ "qp_id": qp_id });
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    serde_json::from_value(body).unwrap()
}

async fn discussion(state: &AppState, id: &str) -> crate::models::Discussion {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

async fn count(state: &AppState, table: &'static str) -> i64 {
    state
        .db
        .with_conn(move |conn| {
            Ok(
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn qp_batch_run_isolates_every_child_and_records_the_base_branch() {
    let (state, _repos) = state().await;
    let Json(response) = qp_batch_run(
        State(state.clone()),
        None,
        Json(batch(
            "qp-bound",
            serde_json::json!({"workspace_mode": "Isolated", "base_branch": "develop"}),
        )),
    )
    .await;
    let created = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(created.disc_ids.len(), 2);
    for id in &created.disc_ids {
        let disc = discussion(&state, id).await;
        assert_eq!(disc.workspace_mode, "Isolated");
        assert_eq!(disc.project_id.as_deref(), Some("p-qp"));
    }
    let run_id = created.run_id.clone();
    let base = state
        .db
        .with_conn(move |conn| crate::db::workflows::batch_base_branch(conn, &run_id))
        .await
        .unwrap();
    assert_eq!(
        base.as_deref(),
        Some("develop"),
        "the dispatch reads it back"
    );
}

#[tokio::test]
async fn recovery_finds_both_quick_prompt_launches_by_their_cli_seat() {
    let (state, _repos) = state().await;
    let seat = state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                      VALUES ('home','test','now','now')",
                [],
            )?;
            crate::db::discussion_sessions::join_disc_session_resumable(
                conn, "home", "Codex", "one",
            )
        })
        .await
        .unwrap();
    let proof = serde_json::json!({"session_credential":seat.resume_token});
    let Json(response) = qp_batch_run(
        State(state.clone()),
        None,
        Json(batch("qp-bound", proof.clone())),
    )
    .await;
    response.data.expect("batch");
    let Json(response) = qp_run(State(state.clone()), None, Json(single("qp-bound", proof))).await;
    response.data.expect("single");
    let owned = state.db.with_conn(move |conn| {
        Ok(conn.query_row("SELECT COUNT(*) FROM workflow_runs WHERE run_type = 'batch' AND launch_cli_session_id = ?1",
            [seat.session_pk], |row| row.get::<_,i64>(0))?)
    }).await.unwrap();
    assert_eq!(owned, 2);
}

#[tokio::test]
async fn qp_batch_run_and_qp_run_stay_direct_by_default() {
    let (state, _repos) = state().await;
    let Json(batch_response) = qp_batch_run(
        State(state.clone()),
        None,
        Json(batch("qp-bound", serde_json::json!({}))),
    )
    .await;
    let batch_created = batch_response.data.expect("batch created");
    let Json(single_response) = qp_run(
        State(state.clone()),
        None,
        Json(single("qp-bound", serde_json::json!({}))),
    )
    .await;
    let single_created = single_response.data.expect("run created");
    for id in batch_created
        .disc_ids
        .iter()
        .chain(std::iter::once(&single_created.disc_id))
    {
        assert_eq!(discussion(&state, id).await.workspace_mode, "Direct");
    }
    let run_id = batch_created.run_id.clone();
    let base = state
        .db
        .with_conn(move |conn| crate::db::workflows::batch_base_branch(conn, &run_id))
        .await
        .unwrap();
    assert_eq!(base, None);
}

#[tokio::test]
async fn qp_run_launches_an_isolated_discussion() {
    let (state, _repos) = state().await;
    let Json(response) = qp_run(
        State(state.clone()),
        None,
        Json(single(
            "qp-bound",
            serde_json::json!({"workspace_mode": "Isolated", "base_branch": "release/1.2"}),
        )),
    )
    .await;
    let created = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    let disc = discussion(&state, &created.disc_id).await;
    assert_eq!(disc.workspace_mode, "Isolated");
    let run_id = disc.workflow_run_id.clone().expect("a batch run");
    let base = state
        .db
        .with_conn(move |conn| crate::db::workflows::batch_base_branch(conn, &run_id))
        .await
        .unwrap();
    assert_eq!(base.as_deref(), Some("release/1.2"));
}

#[tokio::test]
async fn both_tools_refuse_what_the_http_batch_route_refuses_and_store_nothing() {
    let (state, _repos) = state().await;
    let refusals = [
        // Isolated needs a project: neither the request, the QP nor a human caller names one.
        (
            "qp-global",
            serde_json::json!({"workspace_mode": "Isolated"}),
            "project",
        ),
        (
            "qp-bound",
            serde_json::json!({"workspace_mode": "Sandbox"}),
            "workspace_mode",
        ),
        (
            "qp-bound",
            serde_json::json!({"base_branch": "develop"}),
            "Isolated",
        ),
        (
            "qp-bound",
            serde_json::json!({"workspace_mode": "Isolated", "base_branch": "--detach"}),
            "base_branch",
        ),
        (
            "qp-bound",
            serde_json::json!({"workspace_mode": "Isolated", "base_branch": "a..b"}),
            "base_branch",
        ),
        // Resolved at launch: a base the repository lacks, or a project that is
        // no git repository, is refused before any child exists.
        (
            "qp-bound",
            serde_json::json!({"workspace_mode": "Isolated", "base_branch": "no-such-branch"}),
            "no-such-branch",
        ),
        (
            "qp-plain",
            serde_json::json!({"workspace_mode": "Isolated"}),
            "Isolated needs a commit",
        ),
    ];
    for (qp_id, extra, mentions) in refusals {
        let Json(batch_response) = qp_batch_run(
            State(state.clone()),
            None,
            Json(batch(qp_id, extra.clone())),
        )
        .await;
        let Json(single_response) = qp_run(
            State(state.clone()),
            None,
            Json(single(qp_id, extra.clone())),
        )
        .await;
        for (tool, success, error) in [
            ("qp_batch_run", batch_response.success, batch_response.error),
            ("qp_run", single_response.success, single_response.error),
        ] {
            assert!(!success, "{tool} must refuse {extra}");
            let error = error.unwrap_or_default();
            assert!(error.contains(mentions), "{tool} {extra}: {error}");
        }
    }
    assert_eq!(count(&state, "discussions").await, 0, "nothing was stored");
    assert_eq!(
        count(&state, "execution_variable_snapshots").await,
        0,
        "no variables were prepared"
    );
}

async fn project_of(state: &AppState, id: &str) -> Option<String> {
    discussion(state, id).await.project_id
}

/// The bridge of a host CLI (no token) in a room of `p-agent`: it sends the
/// room's project only as `fallback_project_id` (bridge test
/// `test_sends_the_current_disc_project_only_as_a_fallback`).
fn from_room_of_p_agent(mut extra: serde_json::Value) -> serde_json::Value {
    extra["fallback_project_id"] = serde_json::json!("p-agent");
    extra
}

#[tokio::test]
async fn without_a_token_an_omitted_project_is_the_quick_prompts_own_else_the_rooms() {
    let (state, _repos) = state().await;

    // The room's project never wins over the QP's own.
    let Json(bound) = qp_batch_run(
        State(state.clone()),
        None,
        Json(batch(
            "qp-bound",
            from_room_of_p_agent(serde_json::json!({})),
        )),
    )
    .await;
    let bound = bound.data.expect("bound batch");
    assert_eq!(
        project_of(&state, &bound.disc_ids[0]).await.as_deref(),
        Some("p-qp")
    );
    let Json(single_bound) = qp_run(
        State(state.clone()),
        None,
        Json(single(
            "qp-bound",
            from_room_of_p_agent(serde_json::json!({})),
        )),
    )
    .await;
    let single_bound = single_bound.data.expect("bound run");
    assert_eq!(
        project_of(&state, &single_bound.disc_id).await.as_deref(),
        Some("p-qp")
    );

    // A QP without a project runs in the room's, so Isolated is accepted.
    let isolated = || from_room_of_p_agent(serde_json::json!({"workspace_mode": "Isolated"}));
    let Json(global) = qp_batch_run(
        State(state.clone()),
        None,
        Json(batch("qp-global", isolated())),
    )
    .await;
    let global = global.data.unwrap_or_else(|| panic!("{:?}", global.error));
    let disc = discussion(&state, &global.disc_ids[0]).await;
    assert_eq!(disc.project_id.as_deref(), Some("p-agent"));
    assert_eq!(disc.workspace_mode, "Isolated");
    let Json(single_global) = qp_run(
        State(state.clone()),
        None,
        Json(single("qp-global", isolated())),
    )
    .await;
    let single_global = single_global
        .data
        .unwrap_or_else(|| panic!("{:?}", single_global.error));
    assert_eq!(
        project_of(&state, &single_global.disc_id).await.as_deref(),
        Some("p-agent")
    );

    // An explicit project still wins over the QP's own.
    let Json(explicit) = qp_run(
        State(state.clone()),
        None,
        Json(single(
            "qp-bound",
            serde_json::json!({"project_id": "p-agent"}),
        )),
    )
    .await;
    let explicit = explicit.data.expect("explicit run");
    assert_eq!(
        project_of(&state, &explicit.disc_id).await.as_deref(),
        Some("p-agent")
    );
}

#[tokio::test]
async fn with_a_token_a_project_less_quick_prompt_runs_in_the_tokens_project_never_the_fallback() {
    let (state, _repos) = state().await;
    // Admission refuses a QP of another project for a token, so only a QP
    // without a project reaches this rule; the body's `fallback_project_id`
    // is ignored for a token.
    let Json(global) = qp_batch_run(
        State(state.clone()),
        agent_in(Some("p-agent")),
        Json(batch(
            "qp-global",
            serde_json::json!({"workspace_mode": "Isolated", "fallback_project_id": "p-qp"}),
        )),
    )
    .await;
    let global = global.data.unwrap_or_else(|| panic!("{:?}", global.error));
    assert_eq!(
        project_of(&state, &global.disc_ids[0]).await.as_deref(),
        Some("p-agent")
    );
    let Json(single_global) = qp_run(
        State(state.clone()),
        agent_in(Some("p-agent")),
        Json(single(
            "qp-global",
            serde_json::json!({"fallback_project_id": "p-qp"}),
        )),
    )
    .await;
    let single_global = single_global.data.expect("global run");
    assert_eq!(
        project_of(&state, &single_global.disc_id).await.as_deref(),
        Some("p-agent")
    );
    // A project-less token stays project-less: Isolated is refused.
    let Json(unbound) = qp_run(
        State(state.clone()),
        agent_in(None),
        Json(single(
            "qp-global",
            serde_json::json!({"workspace_mode": "Isolated", "fallback_project_id": "p-qp"}),
        )),
    )
    .await;
    assert!(!unbound.success, "a project-less token got a project");
}

/// KT-2209 — the HTTP batch route checks an Isolated base at launch, as the
/// MCP tools do: a project that is not a git repository stores no child, and
/// a git project still launches its Isolated batch.
#[tokio::test]
async fn the_http_batch_route_refuses_an_isolated_batch_on_a_non_git_project() {
    let (state, _repos) = state().await;
    let request = |workspace_mode: &str| -> crate::api::quick_prompts::BatchRunRequest {
        serde_json::from_value(serde_json::json!({
            "items": [{"title": "One"}, {"title": "Two"}],
            "batch_name": "HTTP batch",
            "workspace_mode": workspace_mode,
        }))
        .unwrap()
    };
    let Json(refused) = crate::api::quick_prompts::batch_run(
        State(state.clone()),
        axum::extract::Path("qp-plain".to_string()),
        Json(request("Isolated")),
    )
    .await;
    assert!(!refused.success, "a non-git project was accepted");
    // KT-2270 — coded: the interface words it in its own language.
    assert_eq!(
        refused.error_code.as_deref(),
        Some("isolated_base_unresolved")
    );
    let error = refused.error.unwrap_or_default();
    assert!(error.contains("Isolated needs a commit"), "{error}");
    assert_eq!(count(&state, "discussions").await, 0, "nothing was stored");
    assert_eq!(
        count(&state, "execution_variable_snapshots").await,
        0,
        "no variables were prepared"
    );

    let Json(launched) = crate::api::quick_prompts::batch_run(
        State(state.clone()),
        axum::extract::Path("qp-bound".to_string()),
        Json(request("Isolated")),
    )
    .await;
    let launched = launched
        .data
        .unwrap_or_else(|| panic!("{:?}", launched.error));
    assert_eq!(launched.discussion_ids.len(), 2);
}

/// KT-2209 — a blank project id (empty, or spaces) is no project: it never
/// shadows the Quick Prompt's own, the token's, or the room's fallback.
#[test]
fn a_blank_project_id_is_no_project() {
    use crate::api::mcp_remote::launch_project;
    assert_eq!(
        launch_project(Some(" "), Some("p-qp"), None, None).as_deref(),
        Some("p-qp")
    );
    assert_eq!(
        launch_project(Some(""), Some("  "), None, Some("p-room")).as_deref(),
        Some("p-room")
    );
    let token = Some(Some(" ".to_string()));
    assert_eq!(
        launch_project(None, None, token.as_ref(), Some("p-room")),
        None,
        "a token caller never gets the room's fallback"
    );
    assert_eq!(launch_project(None, None, None, Some(" ")), None);
}

/// KT-2209 — a blank `project_id` in a request never shadows the Quick
/// Prompt's own project: `qp_run`, `qp_batch_run` and the HTTP batch route
/// all run the QP in its own project, never in the room's fallback.
#[tokio::test]
async fn a_blank_project_id_keeps_the_quick_prompts_own_project_on_every_route() {
    let (state, _repos) = state().await;
    for blank in ["", "   "] {
        let extra = || from_room_of_p_agent(serde_json::json!({ "project_id": blank }));
        let Json(run) = qp_run(
            State(state.clone()),
            None,
            Json(single("qp-bound", extra())),
        )
        .await;
        let run = run
            .data
            .unwrap_or_else(|| panic!("{blank:?}: {:?}", run.error));
        assert_eq!(
            project_of(&state, &run.disc_id).await.as_deref(),
            Some("p-qp"),
            "qp_run, project_id {blank:?}"
        );
        let Json(batch_run) =
            qp_batch_run(State(state.clone()), None, Json(batch("qp-bound", extra()))).await;
        let batch_run = batch_run
            .data
            .unwrap_or_else(|| panic!("{blank:?}: {:?}", batch_run.error));
        assert_eq!(
            project_of(&state, &batch_run.disc_ids[0]).await.as_deref(),
            Some("p-qp"),
            "qp_batch_run, project_id {blank:?}"
        );
        let request: crate::api::quick_prompts::BatchRunRequest =
            serde_json::from_value(serde_json::json!({
                "items": [{ "title": "One" }],
                "batch_name": "HTTP batch",
                "workspace_mode": "Isolated",
                "project_id": blank,
            }))
            .unwrap();
        let Json(http) = crate::api::quick_prompts::batch_run(
            State(state.clone()),
            axum::extract::Path("qp-bound".to_string()),
            Json(request),
        )
        .await;
        let http = http
            .data
            .unwrap_or_else(|| panic!("{blank:?}: {:?}", http.error));
        assert_eq!(
            project_of(&state, &http.discussion_ids[0]).await.as_deref(),
            Some("p-qp"),
            "HTTP batch, project_id {blank:?}"
        );
    }
}
