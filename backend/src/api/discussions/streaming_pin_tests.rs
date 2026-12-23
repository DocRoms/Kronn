//! KT-1096 — a BatchQuickPrompt child discussion of a pinned workflow run
//! starts on the skills, directives and profiles that run pinned, carried in
//! its prompt rather than in shared native files a live sync can rewrite.

use super::AgentExecutionOutcome;
use crate::models::{AgentType, DirectiveCategory, SkillCategory};
use std::sync::{Arc, Mutex};

/// Answers every prompt at once and records it. Before reading a prompt it
/// runs `before_read`: the agent is suspended while a live sync happens.
struct Recording(Arc<Mutex<Vec<String>>>, Box<dyn Fn() + Send + Sync>);

#[async_trait::async_trait]
impl crate::acp::AcpTransport for Recording {
    async fn initialize(
        &self,
        _: crate::acp::AcpInitialize,
    ) -> Result<crate::acp::AcpNegotiatedCapabilities, crate::acp::AcpError> {
        Ok(crate::acp::AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities: std::collections::BTreeSet::from([
                crate::acp::AcpCapability::Sessions,
                crate::acp::AcpCapability::Streaming,
                crate::acp::AcpCapability::Cancellation,
                crate::acp::AcpCapability::McpInjection,
            ]),
        })
    }
    async fn create_session(&self) -> Result<crate::acp::AcpSessionTarget, crate::acp::AcpError> {
        crate::acp::AcpSessionTarget::new(crate::acp::AcpAgent::ClaudeCode, "pinned-child")
    }
    async fn config_options(&self) -> Vec<crate::acp::AcpConfigOption> {
        Vec::new()
    }
    async fn set_config_option(
        &self,
        _: &crate::acp::AcpSessionTarget,
        _: &str,
        _: &str,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn resume_session(
        &self,
        _: &crate::acp::AcpSessionTarget,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn prompt(
        &self,
        _: &crate::acp::AcpSessionTarget,
        prompt: &str,
        events: tokio::sync::mpsc::Sender<crate::acp::AcpSessionEvent>,
    ) -> Result<(), crate::acp::AcpError> {
        (self.1)();
        self.0.lock().unwrap().push(prompt.to_string());
        let _ = events
            .send(crate::acp::AcpSessionEvent::TextDelta("done".into()))
            .await;
        let _ = events.send(crate::acp::AcpSessionEvent::Completed).await;
        Ok(())
    }
    async fn cancel(&self, _: &crate::acp::AcpSessionTarget) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
}

fn state_on(db: Arc<crate::db::Database>) -> crate::AppState {
    let mut config = crate::core::config::default_config();
    config.agents.claude_code.full_access = true;
    crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn child(db: &crate::db::Database, id: &str, skill: &str, directive: &str) {
    let (id, skill, directive) = (id.to_string(), skill.to_string(), directive.to_string());
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, project_id, created_at, updated_at,
                                      awaiting_agent, workflow_run_id, skill_ids_json, directive_ids_json)
             VALUES (?1, ?1, 'ClaudeCode', 'fr', 'proj-pin', datetime('now'), datetime('now'), 1,
                     'batch-pin', ?2, ?3)",
            rusqlite::params![
                id,
                serde_json::to_string(&[skill])?,
                serde_json::to_string(&[directive])?
            ],
        )?;
        let user = crate::models::DiscussionMessage {
            id: format!("{id}-u"),
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: "item".into(),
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
        crate::db::discussions::insert_message(conn, &id, &user)?;
        Ok(())
    })
    .await
    .unwrap();
}

async fn start(state: crate::AppState, id: &str) {
    use axum::response::IntoResponse;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let response =
        super::make_agent_stream_inner(state, id.into(), None, None, None, None, Some(tx))
            .await
            .into_response();
    let _ = axum::body::to_bytes(response.into_body(), 1024 * 1024).await;
    let outcome = rx.await.unwrap();
    assert!(
        !matches!(outcome, AgentExecutionOutcome::PreflightFailed { .. }),
        "{id} did not start: {outcome:?}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn batch_children_start_on_the_pinned_skills_and_directives_even_after_a_restart() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().to_str().unwrap().to_owned();
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let work_dir =
        crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path).unwrap();
    let skill_cell: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let live_sync = {
        let (cell, project_path) = (skill_cell.clone(), project_path.clone());
        move || {
            // A normal sync of the same project, from the live catalog.
            if let Some(skill) = cell.lock().unwrap().clone() {
                let _ = crate::core::native_files::sync_project_native_files(
                    &project_path,
                    &[skill],
                    &[],
                );
            }
        }
    };
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        Arc::new(Recording(prompts.clone(), Box::new(live_sync))),
    );
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);

    let skill = crate::core::skills::save_custom_skill(
        "Pinned Child Skill",
        "desc",
        "S",
        &SkillCategory::Domain,
        "PINNED-SKILL-BODY",
        None,
        None,
        None,
    )
    .unwrap();
    let directive = crate::core::directives::save_custom_directive(
        "Pinned Child Rule",
        "desc",
        "D",
        &DirectiveCategory::Output,
        "PINNED-RULE-BODY",
        &[],
    )
    .unwrap();

    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let project_row: crate::models::Project = serde_json::from_value(serde_json::json!({
        "id": "proj-pin", "name": "proj-pin", "path": project_path,
        "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
        "created_at": chrono::Utc::now().to_rfc3339(), "updated_at": chrono::Utc::now().to_rfc3339()
    }))
    .unwrap();
    let (pinned_skill, pinned_directive) = (skill.clone(), directive.clone());
    db.with_conn(move |conn| {
        crate::db::projects::insert_project(conn, &project_row)?;
        let workflow: crate::models::Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf-pin-batch", "name": "batch", "project_id": "proj-pin",
            "trigger": {"type": "Manual"},
            "steps": [{"name": "fan", "step_type": {"type": "Agent"},
                       "skill_ids": [pinned_skill], "directive_ids": [pinned_directive]}],
            "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))?;
        crate::db::workflows::insert_workflow(conn, &workflow)?;
        let mut run: crate::models::WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": "wf-run-pin", "workflow_id": "wf-pin-batch", "status": "Running",
            "step_results": [], "tokens_used": 0, "started_at": chrono::Utc::now()
        }))?;
        crate::db::workflows::insert_run(conn, &run)?;
        crate::workflows::run_pins::pin_or_load(conn, &workflow, &run)?
            .map_err(anyhow::Error::msg)?;
        run.id = "batch-pin".into();
        run.run_type = "batch".into();
        run.parent_run_id = Some("wf-run-pin".into());
        crate::db::workflows::insert_run(conn, &run)?;
        crate::workflows::run_pins::inherit_for_batch(conn, "wf-run-pin", "batch-pin")
    })
    .await
    .unwrap();
    for id in ["child-1", "child-2", "child-3"] {
        child(&db, id, &skill, &directive).await;
    }
    *skill_cell.lock().unwrap() = Some(skill.clone());

    start(state_on(db.clone()), "child-1").await;

    // Edited between two children of the same batch.
    crate::core::skills::update_custom_skill(
        &skill,
        "Pinned Child Skill",
        "desc",
        "S",
        &SkillCategory::Domain,
        "LIVE-SKILL-BODY",
        None,
        None,
        None,
    )
    .unwrap();
    crate::core::directives::update_custom_directive(
        &directive,
        "Pinned Child Rule",
        "desc",
        "D",
        &DirectiveCategory::Output,
        "LIVE-RULE-BODY",
        &[],
    )
    .unwrap();
    start(state_on(db.clone()), "child-2").await;

    // A restart: a fresh state, nothing in memory but the database.
    start(state_on(db.clone()), "child-3").await;

    // The live sync really rewrote the shared file to the new revision...
    let shared = project
        .path()
        .join(".claude/skills")
        .join(crate::core::native_files::slug(&skill))
        .join("SKILL.md");
    assert!(std::fs::read_to_string(&shared)
        .unwrap()
        .contains("LIVE-SKILL-BODY"));
    // ...yet what each child read is its pinned revision, carried inline.
    let prompts = prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    for prompt in &prompts {
        assert!(prompt.contains("PINNED-SKILL-BODY"), "{prompt}");
        assert!(prompt.contains("PINNED-RULE-BODY"), "{prompt}");
        assert!(!prompt.contains("LIVE-RULE-BODY") && !prompt.contains("LIVE-SKILL-BODY"));
    }
    let _ = crate::core::skills::delete_custom_skill(&skill);
    let _ = crate::core::directives::delete_custom_directive(&directive);
}

/// #1153 — an item of a pinned batch receives the repository skill as its
/// workflow run pinned it, not as the checkout holds it now.
#[tokio::test]
#[serial_test::serial]
async fn a_batch_item_receives_the_repository_skill_its_run_pinned() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().to_str().unwrap().to_owned();
    let skill_dir = project.path().join(".agents/skills/block-migration");
    std::fs::create_dir_all(&skill_dir).unwrap();
    let write = |body: &str| {
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: block-migration\n---\n{body}\n"),
        )
        .unwrap()
    };
    write("PINNED-REPO-BODY");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["add", "--", "."],
        &["commit", "-q", "-m", "skill"],
    ] {
        let status = crate::core::cmd::git_cmd()
            .args(args)
            .current_dir(project.path())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let work_dir =
        crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path).unwrap();
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        Arc::new(Recording(prompts.clone(), Box::new(|| {}))),
    );
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let skill = "repository:proj-pin:block-migration";

    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let now = chrono::Utc::now();
    let project_row = |id: &str, path: &str| -> crate::models::Project {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": path,
            "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
            "created_at": now, "updated_at": now
        }))
        .unwrap()
    };
    let rows = [
        project_row("proj-pin", &project_path),
        project_row("proj-caller", "/nonexistent/caller"),
    ];
    db.with_conn(move |conn| {
        for row in &rows {
            crate::db::projects::insert_project(conn, row)?;
        }
        crate::db::project_skill_references::upsert(
            conn,
            "proj-pin",
            "block-migration",
            ".agents/skills/block-migration/SKILL.md",
            "Block migration",
            "2026-10-09T00:00:00Z",
        )?;
        let prompt: crate::models::QuickPrompt = serde_json::from_value(serde_json::json!({
            "id": "qp-batch", "name": "batch", "icon": "P", "prompt_template": "item",
            "variables": [], "agent": "ClaudeCode", "project_id": "proj-pin",
            "skill_ids": [skill], "tier": "default", "description": "",
            "created_at": now, "updated_at": now
        }))?;
        crate::db::quick_prompts::insert_quick_prompt(conn, &prompt)?;
        let workflow: crate::models::Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf-pin-batch", "name": "batch", "project_id": "proj-caller",
            "trigger": {"type": "Manual"},
            "steps": [{"name": "fan", "step_type": {"type": "BatchQuickPrompt"},
                       "batch_quick_prompt_id": "qp-batch"}],
            "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": now, "updated_at": now,
        }))?;
        crate::db::workflows::insert_workflow(conn, &workflow)?;
        let mut run: crate::models::WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": "wf-run-pin", "workflow_id": "wf-pin-batch", "status": "Running",
            "step_results": [], "tokens_used": 0, "started_at": now
        }))?;
        crate::db::workflows::insert_run(conn, &run)?;
        crate::workflows::run_pins::pin_or_load(conn, &workflow, &run)?
            .map_err(anyhow::Error::msg)?;
        run.id = "batch-pin".into();
        run.run_type = "batch".into();
        run.parent_run_id = Some("wf-run-pin".into());
        crate::db::workflows::insert_run(conn, &run)?;
        crate::workflows::run_pins::inherit_for_batch(conn, "wf-run-pin", "batch-pin")
    })
    .await
    .unwrap();
    write("LATER-REPO-BODY");
    child(&db, "child-repo", skill, "no-such-directive").await;
    start(state_on(db.clone()), "child-repo").await;

    let prompts = prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].contains("PINNED-REPO-BODY"), "{}", prompts[0]);
    assert!(!prompts[0].contains("LATER-REPO-BODY"), "{}", prompts[0]);
}

/// KT-2261 — a launch refused for good (a skill of another project) ends its
/// dispatch at once: `Failed` with the reason and the error card linked to it.
/// It used to be settled as an unavailable runtime and deferred, then retried.
#[tokio::test]
#[serial_test::serial]
async fn a_refused_start_fails_its_dispatch_with_the_card_linked() {
    use crate::db::agent_dispatch::DispatchStatus;
    let _data_dir = crate::core::config::TestDataDir::new();
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().to_str().unwrap().to_owned();
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let work_dir =
        crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path).unwrap();
    // A launch past the refusal would reach this fixture, never a real CLI.
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        Arc::new(Recording(prompts.clone(), Box::new(|| {}))),
    );
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let skill = crate::core::skills::save_custom_skill(
        "Elsewhere Skill",
        "desc",
        "S",
        &SkillCategory::Domain,
        "ELSEWHERE-BODY",
        None,
        None,
        Some("proj-elsewhere"),
    )
    .unwrap();

    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let project_row: crate::models::Project = serde_json::from_value(serde_json::json!({
        "id": "proj-here", "name": "proj-here", "path": project_path,
        "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
        "created_at": chrono::Utc::now().to_rfc3339(), "updated_at": chrono::Utc::now().to_rfc3339()
    }))
    .unwrap();
    let foreign = skill.clone();
    let job = db
        .with_conn(move |conn| {
            crate::db::projects::insert_project(conn, &project_row)?;
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, project_id, created_at,
                                          updated_at, awaiting_agent, skill_ids_json)
                 VALUES ('d-refused', 'refused', 'ClaudeCode', 'en', 'proj-here', datetime('now'),
                         datetime('now'), 1, ?1)",
                [serde_json::to_string(&[foreign])?],
            )?;
            let mut user =
                crate::api::orchestration::orchestrator_message("d-refused-u".into(), "go".into());
            user.role = crate::models::MessageRole::User;
            user.author_pseudo = None;
            user.kind = Default::default();
            crate::db::discussions::insert_message(conn, "d-refused", &user)?;
            crate::db::agent_dispatch::enqueue_for_latest_user(
                conn,
                crate::db::agent_dispatch::NewLatestUserDispatch {
                    id: "j-refused",
                    discussion_id: "d-refused",
                    dedupe_key: "message:d-refused-u",
                    agent_override: Some(&AgentType::ClaudeCode),
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )?;
            Ok(crate::db::agent_dispatch::claim(conn, "j-refused")?.expect("claimed"))
        })
        .await
        .unwrap();

    let state = state_on(db.clone());
    if let Some(stream) =
        crate::api::discussions::runtime::stream_claimed_dispatch_job(state, job, None).await
    {
        use axum::response::IntoResponse;
        let _ = axum::body::to_bytes(stream.into_response().into_body(), 1024 * 1024).await;
    }
    // The settlement runs once the stream has ended.
    let mut settled = None;
    for _ in 0..100 {
        let current = db
            .with_conn(|conn| crate::db::agent_dispatch::get(conn, "j-refused"))
            .await
            .unwrap()
            .unwrap();
        if current.status != DispatchStatus::Running {
            settled = Some(current);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let settled = settled.expect("the dispatch is settled");
    assert_eq!(
        settled.status,
        DispatchStatus::Failed,
        "deferred as if waiting could help: {:?}",
        settled.last_error
    );
    let error = settled.last_error.unwrap_or_default();
    assert!(error.contains("belongs to another project"), "{error}");
    let cards = db
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT content FROM messages WHERE discussion_id = 'd-refused'
                   AND agent_dispatch_job_id = 'j-refused'",
            )?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(
        cards[0].contains("belongs to another project"),
        "{}",
        cards[0]
    );
    assert!(prompts.lock().unwrap().is_empty(), "nothing was started");
    let _ = crate::core::skills::delete_custom_skill(&skill);
}
