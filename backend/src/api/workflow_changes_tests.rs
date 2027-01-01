use super::*;
use crate::api::workflows::{create_as, reenable, update_as, update_as_labeled, WorkflowWriter};

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

fn step(name: &str, value: u32) -> Value {
    serde_json::json!({
        "name": name, "step_type": {"type": "JsonData"}, "json_data_payload": {"value": value}
    })
}

async fn workflow(state: &AppState, name: &str, steps: Value) -> Workflow {
    let request = serde_json::from_value(serde_json::json!({
        "name": name, "project_id": null, "enabled": true,
        "trigger": {"type": "Cron", "schedule": "0 7 * * *", "timezone": "Europe/Paris"},
        "steps": steps
    }))
    .unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
    created
        .data
        .unwrap_or_else(|| panic!("{:?}", created.error))
}

async fn agent_edit(state: &AppState, id: &str, update: Value) {
    let Json(saved) = update_as_labeled(
        state.clone(),
        id.to_owned(),
        serde_json::from_value(update).unwrap(),
        WorkflowWriter::Agent,
        Some("Codex".into()),
    )
    .await;
    assert!(saved.success, "{:?}", saved.error);
}

async fn changes(state: &AppState, id: &str) -> Option<WorkflowChanges> {
    let id = id.to_owned();
    state
        .db
        .with_read_conn(move |conn| changes_of(conn, &id))
        .await
        .unwrap()
}

async fn enable(state: &AppState, shown: &WorkflowChanges) -> ApiResponse<Vec<Workflow>> {
    let Json(answer) = reenable(
        State(state.clone()),
        None,
        None,
        Json(ReenableWorkflowsRequest {
            ids: shown.reenable.iter().map(|item| item.id.clone()).collect(),
            reviewed: Some(ReviewedWorkflowChanges {
                workflow_id: shown.workflow_id.clone(),
                revision: shown.revision.clone(),
            }),
        }),
    )
    .await;
    answer
}

#[tokio::test]
async fn several_agent_edits_are_compared_with_the_version_a_human_enabled() {
    let state = state();
    let created = workflow(
        &state,
        "Nightly",
        serde_json::json!([step("fetch", 1), step("gone", 9)]),
    )
    .await;
    assert!(changes(&state, &created.id).await.is_none());
    for value in [2, 3] {
        agent_edit(
            &state,
            &created.id,
            serde_json::json!({ "steps": [step("fetch", value)] }),
        )
        .await;
    }
    let shown = changes(&state, &created.id).await.unwrap();
    assert!(shown.scheduled);
    assert_eq!(shown.resources.len(), 1, "one row whatever the edits");
    let resource = &shown.resources[0];
    assert_eq!(
        (resource.kind.as_str(), resource.edited_by.as_str()),
        ("workflow", "Codex")
    );
    let told: Vec<_> = resource
        .changes
        .iter()
        .map(|c| {
            (
                c.field.as_str(),
                c.step.as_deref(),
                c.before.is_some(),
                c.after.is_some(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("json_data_payload", Some("fetch"), true, true),
            ("steps", Some("gone"), true, false),
        ]
    );
    let payload = &resource.changes[0];
    assert!(payload.before.as_deref().unwrap().contains("\"value\": 1"));
    assert!(payload.after.as_deref().unwrap().contains("\"value\": 3"));

    let enabled = enable(&state, &shown).await;
    assert!(enabled.success, "{:?}", enabled.error);
    assert!(changes(&state, &created.id).await.is_none());

    // The next edit is compared with the version just reviewed.
    agent_edit(
        &state,
        &created.id,
        serde_json::json!({ "steps": [step("fetch", 4)] }),
    )
    .await;
    let again = changes(&state, &created.id).await.unwrap();
    assert_eq!(again.resources[0].changes.len(), 1);
    assert!(again.resources[0].changes[0]
        .before
        .as_deref()
        .unwrap()
        .contains("\"value\": 3"));
}

#[tokio::test]
async fn a_change_made_after_the_review_was_shown_is_never_enabled() {
    let state = state();
    let created = workflow(&state, "Nightly", serde_json::json!([step("fetch", 1)])).await;
    let edit = |value| serde_json::json!({ "steps": [step("fetch", value)] });
    agent_edit(&state, &created.id, edit(2)).await;
    let shown = changes(&state, &created.id).await.unwrap();
    agent_edit(&state, &created.id, edit(3)).await;
    let refused = enable(&state, &shown).await;
    assert_eq!(refused.error_code.as_deref(), Some("changed_meanwhile"));
    assert!(changes(&state, &created.id).await.is_some(), "still off");
    let current = changes(&state, &created.id).await.unwrap();
    assert!(enable(&state, &current).await.success);
}

#[tokio::test]
async fn an_edited_quick_prompt_is_shown_in_each_workflow_that_uses_it() {
    let state = state();
    let prompt: QuickPrompt = serde_json::from_value(serde_json::json!({
        "id": "qp-1", "name": "Summary", "icon": "x", "prompt_template": "Old text",
        "variables": [], "agent": "ClaudeCode", "project_id": null,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    let edited = QuickPrompt {
        prompt_template: "New text".into(),
        ..prompt.clone()
    };
    state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::insert_quick_prompt(conn, &prompt)?;
            for id in ["w1", "w2"] {
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES (?1, ?1, '{\"type\":\"Manual\"}',
                             '[{\"name\":\"ask\",\"quick_prompt_id\":\"qp-1\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [id],
                )?;
            }
            crate::db::quick_prompts::update_quick_prompt_invalidating(conn, &edited, Some("Codex"))?;
            Ok(())
        })
        .await
        .unwrap();
    for id in ["w1", "w2"] {
        let shown = changes(&state, id).await.unwrap();
        let resource = &shown.resources[0];
        assert_eq!(
            (resource.kind.as_str(), resource.name.as_str()),
            ("prompt", "Summary")
        );
        assert_eq!(
            resource.changes,
            [WorkflowFieldChange {
                field: "prompt_template".into(),
                step: None,
                before: Some("Old text".into()),
                after: Some("New text".into()),
            }]
        );
    }
}

/// A field too large to show is still part of what was reviewed.
#[tokio::test]
async fn a_second_edit_of_a_field_too_large_to_show_refuses_the_re_enable() {
    let state = state();
    let prompt: QuickPrompt = serde_json::from_value(serde_json::json!({
        "id": "qp-1", "name": "Summary", "icon": "x", "prompt_template": "a".repeat(300 * 1024),
        "variables": [], "agent": "ClaudeCode", "project_id": null,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    let inserted = prompt.clone();
    state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::insert_quick_prompt(conn, &inserted))
        .await
        .unwrap();
    let mut ask = step("ask", 1);
    ask["quick_prompt_id"] = "qp-1".into();
    let created = workflow(&state, "Nightly", serde_json::json!([ask])).await;
    let edit = |text: &str| {
        let edited = QuickPrompt {
            prompt_template: text.repeat(300 * 1024),
            ..prompt.clone()
        };
        state.db.with_conn(move |conn| {
            crate::db::quick_prompts::update_quick_prompt_invalidating(conn, &edited, Some("Codex"))
        })
    };
    edit("b").await.unwrap();
    let shown = changes(&state, &created.id).await.unwrap();
    assert_eq!(shown.resources[0].omitted, ["prompt_template"]);
    assert!(shown.resources[0].changes.is_empty());
    edit("c").await.unwrap();
    let refused = enable(&state, &shown).await;
    assert_eq!(refused.error_code.as_deref(), Some("changed_meanwhile"));
    let current = changes(&state, &created.id).await.unwrap();
    assert_ne!(current.revision, shown.revision);
}

/// The version kept for the review never outlives a save that failed.
#[tokio::test]
async fn a_failed_save_keeps_no_earlier_version() {
    let state = state();
    let created = workflow(&state, "Nightly", serde_json::json!([step("fetch", 1)])).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER refuse BEFORE UPDATE ON workflows
                 BEGIN SELECT RAISE(ABORT, 'disk'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let Json(refused) = update_as_labeled(
        state.clone(),
        created.id.clone(),
        serde_json::from_value(serde_json::json!({ "steps": [step("fetch", 2)] })).unwrap(),
        WorkflowWriter::Agent,
        Some("Codex".into()),
    )
    .await;
    assert!(!refused.success);
    let kept = state
        .db
        .with_conn(move |conn| workflow_edits::list(conn, &created.id))
        .await
        .unwrap();
    assert!(kept.is_empty(), "{kept:?}");
}

#[tokio::test]
async fn an_agent_reads_no_changes_and_a_manual_disable_has_none() {
    let state = state();
    let created = workflow(&state, "Nightly", serde_json::json!([step("fetch", 1)])).await;
    let marked = Some(axum::Extension(
        crate::core::bridge_token::AgentMarker::default(),
    ));
    let Json(refused) = get(State(state.clone()), None, marked, Path(created.id.clone())).await;
    assert_eq!(refused.error_code.as_deref(), Some("workflow_enable_human"));
    let off = serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap();
    let Json(saved) = update_as(
        state.clone(),
        created.id.clone(),
        off,
        WorkflowWriter::Human,
    )
    .await;
    assert!(saved.success);
    assert!(changes(&state, &created.id).await.is_none());
}

#[test]
fn an_added_a_moved_and_a_renamed_step_are_told_apart() {
    let named = |id: &str, name: &str| serde_json::json!({ "id": id, "name": name });
    let before = serde_json::json!([named("1", "fetch"), named("2", "send")]);
    let after = serde_json::json!([named("2", "post"), named("1", "fetch"), named("3", "log")]);
    let told: Vec<_> = step_changes("steps", &before, &after)
        .into_iter()
        .map(|c| (c.field, c.step, c.before.is_some(), c.after.is_some()))
        .collect();
    assert_eq!(
        told,
        [
            ("name".to_owned(), Some("post".to_owned()), true, true),
            ("steps".to_owned(), Some("log".to_owned()), false, true),
            ("steps".to_owned(), None, true, true),
        ]
    );
}

#[test]
fn a_script_is_compared_line_by_line() {
    let args = |limit: u8| {
        text(&serde_json::json!([
            "-c",
            format!("import json\nLIMIT = {limit}\n")
        ]))
    };
    let (before, after) = (args(10).unwrap(), args(50).unwrap());
    let differ = before.lines().zip(after.lines()).filter(|(a, b)| a != b);
    assert_eq!(differ.collect::<Vec<_>>(), [("LIMIT = 10", "LIMIT = 50")]);
    assert_eq!(text(&serde_json::json!(["-l"])).unwrap(), "[\n  \"-l\"\n]");
}
