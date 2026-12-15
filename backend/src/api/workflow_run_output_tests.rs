//! KT-2420 — poll a persisted run exactly as an independent HTTP trigger does.
use crate::{models::WorkflowRun, AppState};
use axum::{
    body::{to_bytes, Body},
    http::Request,
    routing::get,
    Router,
};
use serde_json::{json, Value};
use tower::ServiceExt;

fn state(db: std::sync::Arc<crate::db::Database>) -> AppState {
    AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn response_for(state: &AppState, workflow: &str, id: &str) -> Value {
    let response = Router::new()
        .route("/api/workflows/{id}/runs/{run_id}", get(super::get_run))
        .with_state(state.clone())
        .oneshot(
            Request::get(format!("/api/workflows/{workflow}/runs/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let data: Value = serde_json::from_slice(&body).unwrap();
    data
}

async fn read(state: &AppState, id: &str) -> Value {
    let data = response_for(state, "wf", id).await;
    assert_eq!(data["success"], true);
    data["data"].clone()
}

fn envelope(chars: usize) -> String {
    let base = "---STEP_OUTPUT---\n{\"summary\":\"GET /issues\",\"data\":{\"issues\":[{\"key\":\"EW-8026\",\"fields\":{\"avatar\":\"\",\"status\":{\"name\":\"To Review\"}}}]}}\n---END_STEP_OUTPUT---";
    base.replace(
        "\"avatar\":\"\"",
        &format!("\"avatar\":\"{}\"", "🦀".repeat(chars - base.len())),
    )
}

async fn finish(app: &AppState, id: &str, output: &str, parent: Option<&str>) {
    let mut run: WorkflowRun = serde_json::from_value(json!({
        "id": id, "workflow_id":"wf", "status":"Success", "trigger_context":null,
        "parent_run_id":parent, "run_type":if parent.is_some() {"subworkflow"} else {"linear"},
        "tokens_used":0, "started_at":"2026-12-15T09:00:00Z", "finished_at":"2026-12-15T09:00:01Z",
        "step_results":[
            {"step_name":"tickets","step_kind":"ApiCall","duration_ms":1,"status":"Success","tokens_used":0,"output":output},
            {"step_name":"fin","step_kind":"JsonData","duration_ms":1,"status":"Success","tokens_used":0,"output":"{}"}
        ]
    })).unwrap();
    let stored = run.clone();
    app.db.with_conn(move |c| {
        c.execute("INSERT OR IGNORE INTO workflows (id,name,trigger_json,steps_json,created_at,updated_at)
                   VALUES ('wf','wf','\"Manual\"','[]','2026-12-15','2026-12-15')", [])?;
        crate::db::workflows::insert_run(c, &stored)
    }).await.unwrap();
    crate::workflows::run_effect::record(app, &mut run).await;
}

#[tokio::test]
async fn no_op_history_separates_unicode_previews_from_results() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    for size in [1999, 2000, 2001] {
        let id = size.to_string();
        let full = envelope(size);
        finish(&app, &id, &full, None).await;
        let history = read(&state(app.db.clone()), &id).await;
        assert_eq!(history["outcome"], "no_op");
        let step = &history["step_results"][0];
        if size > 2000 {
            assert_eq!(step["output_truncated"], true);
            assert_eq!(step["output"], "");
            assert_eq!(
                step["output_preview"],
                full.chars().take(2000).collect::<String>()
            );
        } else {
            assert_eq!(step["output"], full);
            assert!(step.get("output_preview").is_none());
        }
        assert_eq!(history["step_results"][1]["output"], "{}");
    }
}

#[tokio::test]
async fn a_recent_get_preserves_the_transition_and_a_native_child_stays_readable() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    let full = envelope(7800);
    finish(&app, "recent", &full, None).await;
    finish(&app, "child", &full, Some("recent")).await;
    let restarted = state(app.db.clone());
    for (server, id) in [(&app, "recent"), (&app, "recent"), (&restarted, "child")] {
        let run = read(server, id).await;
        let step = &run["step_results"][0];
        assert_eq!(step["output"].as_str().unwrap().chars().count(), 7800);
        assert!(step.get("output_preview").is_none());
        let output = step["output"].as_str().unwrap();
        assert_eq!(output, full);
        let payload = output
            .strip_prefix("---STEP_OUTPUT---")
            .unwrap()
            .strip_suffix("---END_STEP_OUTPUT---")
            .unwrap();
        let issue: Value = serde_json::from_str(payload).unwrap();
        let ticket = &issue["data"]["issues"][0];
        let previous = "En cours";
        let current = ticket["fields"]["status"]["name"].as_str().unwrap();
        assert_eq!(ticket["key"], "EW-8026");
        assert_ne!(current, previous);
        assert_eq!(current, "To Review");
    }
}

#[tokio::test]
async fn legacy_previews_and_recent_results_both_go_through_redaction() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    let output = envelope(4000).replace("GET /issues", "GET /issues?credential=Qk7SecretValue9");
    finish(&app, "legacy", &output, None).await;
    let recent = read(&app, "legacy").await;
    let result = recent["step_results"][0]["output"].as_str().unwrap();
    assert!(result.ends_with("---END_STEP_OUTPUT---"));
    assert!(!result.contains("Qk7SecretValue9"));

    // Restore the exact KT-1100 text-only storage format.
    app.db
        .with_conn(|c| {
            c.execute(
                "UPDATE workflow_runs SET step_results_json = json_remove(
            json_set(step_results_json, '$[0].output',
                json_extract(step_results_json, '$[0].output') || ?1),
            '$[0].output_truncated') WHERE id = 'legacy'",
                [crate::workflows::run_effect::NO_OP_OUTPUT_SUFFIX],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let history = read(&state(app.db.clone()), "legacy").await;
    let step = &history["step_results"][0];
    assert_eq!(step["output_truncated"], true);
    assert_eq!(step["output"], "");
    let preview = step["output_preview"].as_str().unwrap();
    assert!(preview.starts_with("---STEP_OUTPUT---"));
    assert!(!preview.contains("Qk7SecretValue9"));
    assert!(!preview.contains("output shortened"));
}

#[tokio::test]
async fn a_storage_cap_with_both_delimiters_is_still_only_a_preview() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    finish(&app, "parent", "{}", None).await;
    finish(&app, "capped", &envelope(5000), Some("parent")).await;
    let capped = app
        .db
        .with_conn(|c| {
            let mut run = crate::db::workflows::get_run(c, "capped")?
                .ok_or_else(|| anyhow::anyhow!("missing capped workflow run"))?;
            let count = crate::models::cap_step_outputs(&mut run.step_results, 4096);
            crate::db::workflows::update_run(c, &run)?;
            Ok(count)
        })
        .await
        .unwrap();
    assert_eq!(capped, 1);
    let detail = read(&app, "capped").await;
    let step = &detail["step_results"][0];
    assert_eq!(step["output_truncated"], true);
    assert_eq!(step["output"], "");
    let preview = step["output_preview"].as_str().unwrap();
    assert!(preview.starts_with("---STEP_OUTPUT---"));
    assert!(preview.ends_with("---END_STEP_OUTPUT---"));
}

/// Exercise the runner and SSE launch, not just the classification fixture.
/// The first step stands in for Jira so this needs no credentials or network.
#[tokio::test]
async fn http_trigger_delivers_a_large_result_then_leaves_only_a_bounded_history() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    let issues = json!({"issues": [{"key":"EW-8082", "fields":{
        "avatar":"x".repeat(7500), "status":{"name":"To Review"}
    }}]});
    let workflow: crate::models::Workflow = serde_json::from_value(json!({
        "id":"wf","name":"read tickets","project_id":null,"trigger":{"type":"Manual"},
        "steps":[
            {"name":"tickets","step_type":{"type":"JsonData"},"json_data_payload":issues},
            {"name":"fin","step_type":{"type":"JsonData"},"json_data_payload":{"done":true}}
        ],
        "actions":[],"enabled":true,
        "safety":{"sandbox":false,"max_files":null,"max_lines":null,"require_approval":false},
        "created_at":chrono::Utc::now(),"updated_at":chrono::Utc::now()
    }))
    .unwrap();
    app.db
        .with_conn(move |c| crate::db::workflows::insert_workflow(c, &workflow))
        .await
        .unwrap();
    let response = Router::new()
        .route(
            "/api/workflows/{id}/trigger",
            axum::routing::post(super::trigger),
        )
        .with_state(app.clone())
        .oneshot(
            Request::post("/api/workflows/wf/trigger")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        to_bytes(response.into_body(), 1 << 20),
    )
    .await
    .unwrap()
    .unwrap();
    let stream = std::str::from_utf8(&body).unwrap();
    let start: Value = serde_json::from_str(
        stream
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    let id = start["run_id"].as_str().expect("run started");
    let run = read(&app, id).await;
    assert_eq!(run["status"], "Success");
    assert_eq!(run["outcome"], "no_op");
    let output = run["step_results"][0]["output"].as_str().unwrap();
    let parsed =
        crate::workflows::template::extract_step_envelope(output).expect("complete result");
    assert_eq!(
        serde_json::from_str::<Value>(&parsed.data_json).unwrap(),
        issues
    );
    let history = read(&state(app.db.clone()), id).await;
    let step = &history["step_results"][0];
    assert_eq!(step["output_truncated"], true);
    assert_eq!(step["output"], "");
    assert_eq!(
        step["output_preview"].as_str().unwrap().chars().count(),
        2000
    );
}

#[tokio::test]
async fn run_history_rejects_a_mismatched_workflow() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    finish(&app, "owned", "private step", None).await;
    let wrong = response_for(&app, "other", "owned").await;
    assert_eq!(wrong["success"], false);
    assert_eq!(wrong["error_code"], "not_found");
    assert!(wrong["data"].is_null());
    assert_eq!(read(&app, "owned").await["workflow_id"], "wf");
}

#[tokio::test]
async fn run_history_keeps_the_resume_cursor_private_and_the_stop_visible() {
    let app = state(std::sync::Arc::new(
        crate::db::Database::open_in_memory().unwrap(),
    ));
    finish(&app, "stale", "ok", None).await;
    app.db
        .with_conn(|c| {
            c.execute(
                "UPDATE workflow_runs SET status='Running',finished_at=NULL,
          step_results_json=json_set(step_results_json,'$[#-1].status','Running') WHERE id='stale'",
                [],
            )?;
            crate::db::workflows::reconcile_stale_runs(c, -60)?;
            Ok(())
        })
        .await
        .unwrap();
    let interrupted = read(&app, "stale").await;
    assert_eq!(interrupted["step_results"][0]["status"], "Success");
    assert_eq!(interrupted["step_results"][1]["status"], "Interrupted");
    assert!(interrupted["step_results"][1]["terminal_stop"].is_string());
    let (run, card) = app
        .db
        .with_conn(|c| {
            Ok((
                crate::db::workflows::get_run(c, "stale")?,
                crate::db::shared_runs::get(c, "stale")?,
            ))
        })
        .await
        .unwrap();
    let run = run.expect("interrupted run");
    assert_eq!(
        run.step_results[1].status,
        crate::models::RunStatus::Running
    );
    let card = card
        .and_then(|card| card.result)
        .expect("shared run result");
    assert!(card["progress"]["current_label"].is_null());
    assert_eq!(card["steps"][1]["status"], "Interrupted");
    app.db.with_conn(|c| {
        // An older version settled this run without updating the step.
        c.execute("UPDATE workflow_runs SET status='Failed',
          step_results_json=json_set(step_results_json,'$[#-1].terminal_stop','Settled by run retention: interrupted and never resumed; worktree missing.') WHERE id='stale'", [])?;
        Ok(())
    }).await.unwrap();
    let history = read(&app, "stale").await;
    assert_eq!(history["status"], "Failed");
    assert_eq!(history["step_results"][1]["status"], "Interrupted");
    let axum::Json(status) = crate::api::mcp_remote::workflow_run_status(
        axum::extract::State(app),
        None,
        axum::extract::Path("stale".into()),
    )
    .await;
    let status = serde_json::to_value(status).unwrap();
    assert!(status["data"]["current_step"].is_null());
    assert_eq!(
        status["data"]["steps"][1]["terminal_stop"],
        history["step_results"][1]["terminal_stop"]
    );
}
