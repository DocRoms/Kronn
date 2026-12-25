//! KT-2088 — a finished run launched again from its start, through the
//! production router: what a human reads first, the new run and its link, what
//! an agent may not do, and the discussion card that follows.

use std::{net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

const OPERATOR: &str = "operator-token-of-the-run-relaunch-test";

struct World {
    app: Router,
    db: Arc<kronn::db::Database>,
}

/// A workflow of one Gate, so a launched run stops there, with `variables`.
async fn world(steps: Value, variables: &[(&str, bool)]) -> World {
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    let variables: Vec<Value> = variables
        .iter()
        .map(|(name, required)| {
            json!({"name": name, "label": name, "placeholder": "", "required": required})
        })
        .collect();
    let (steps, variables) = (steps.to_string(), json!(variables).to_string());
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, variables, enabled,
                                    created_at, updated_at)
             VALUES ('wf', 'Release', '{\"type\":\"Manual\"}', ?1, ?2, 1,
                     '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z')",
            [steps, variables],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = kronn::core::config::default_config();
    config.server.auth_enabled = true;
    config.server.auth_strict_localhost = false;
    config.server.auth_token = Some(OPERATOR.into());
    config.encryption_secret = Some(kronn::core::crypto::generate_secret());
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db.clone(),
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    World {
        app: build_router_with_auth(state, true),
        db,
    }
}

fn gate(message: &str) -> Value {
    json!([{"name": "review", "step_type": {"type": "Gate"}, "gate_message": message}])
}

impl World {
    async fn call(&self, method: &str, path: &str, body: Option<Value>, agent: bool) -> Value {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {OPERATOR}"));
        if agent {
            builder = builder.header("x-kronn-agent", "1");
        }
        let body = match body {
            Some(body) => {
                builder = builder.header("content-type", "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let mut request = builder.body(body).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40406))));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("{method} {path}: {}", String::from_utf8_lossy(&bytes)))
    }

    /// Launches the workflow, waits for its Gate, then ends the run as `status`.
    async fn finished_run(&self, variables: Value, status: &str) -> String {
        let launched = self
            .call(
                "POST",
                "/api/mcp/workflow-trigger",
                Some(json!({"workflow_id": "wf", "variables": variables})),
                false,
            )
            .await;
        assert_eq!(launched["success"], true, "{launched}");
        let run_id = launched["data"]["run_id"].as_str().unwrap().to_string();
        self.at_gate(&run_id).await;
        self.set_status(&run_id, status).await;
        run_id
    }

    async fn at_gate(&self, run_id: &str) {
        for _ in 0..300 {
            if self.run(run_id).await["status"] == "WaitingApproval" {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!(
            "run {run_id} never reached its Gate: {}",
            self.run(run_id).await
        );
    }

    async fn set_status(&self, run_id: &str, status: &str) {
        self.execute(
            "UPDATE workflow_runs SET status = ?2, finished_at = '2026-12-25T10:00:00Z'
              WHERE id = ?1",
            vec![run_id.to_string(), status.to_string()],
        )
        .await;
    }

    async fn execute(&self, sql: &'static str, values: Vec<String>) {
        self.db
            .with_conn(move |conn| {
                conn.execute(sql, rusqlite::params_from_iter(values))?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn run(&self, run_id: &str) -> Value {
        let path = format!("/api/workflows/wf/runs/{run_id}");
        self.call("GET", &path, None, false).await["data"].clone()
    }

    async fn plan(&self, run_id: &str, agent: bool) -> Value {
        let path = format!("/api/workflow-runs/{run_id}/relaunch");
        self.call("GET", &path, None, agent).await
    }

    async fn relaunch(&self, run_id: &str, body: Value, agent: bool) -> Value {
        let path = format!("/api/workflow-runs/{run_id}/relaunch");
        self.call("POST", &path, Some(body), agent).await
    }

    async fn gate_text(&self, run_id: &str) -> String {
        self.at_gate(run_id).await;
        self.run(run_id).await["step_results"][0]["output"].to_string()
    }
}

fn new_run(response: &Value) -> String {
    assert_eq!(response["success"], true, "{response}");
    response["data"]["run_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_failed_run_starts_again_with_its_values_and_both_runs_link() {
    let world = world(
        gate("[{{ticket}}] [{{note}}]"),
        &[("ticket", true), ("note", false)],
    )
    .await;
    let values = json!({"ticket": "KT-1", "note": "first"});
    let source = world.finished_run(values.clone(), "Failed").await;

    let plan = world.plan(&source, false).await["data"].clone();
    assert_eq!(plan["workflow_id"], "wf");
    assert_eq!(plan["values"], values);
    assert_eq!(plan["hidden"], json!([]));
    assert_eq!(plan["effects"], json!([]), "a Gate has no external effect");

    // One value edited, the other left as it was.
    let second = new_run(
        &world
            .relaunch(&source, json!({"variables": {"note": "edited"}}), false)
            .await,
    );
    let text = world.gate_text(&second).await;
    assert!(text.contains("[KT-1] [edited]"), "{text}");
    assert_eq!(
        world.run(&second).await["relaunched_from_run_id"],
        source.as_str()
    );
    let before = world.run(&source).await;
    assert_eq!(before["relaunched_as_run_id"], second.as_str());
    assert_eq!(
        before["status"], "Failed",
        "the first run is left as it was"
    );

    // A run relaunched already is not relaunched twice, whoever clicks again.
    let again = world.relaunch(&source, json!({}), false).await;
    assert_eq!(again["error_code"], "run_relaunch_already", "{again}");
    assert_eq!(again["error_params"]["run_id"], second.as_str());
    // Nor once that relaunch is over or interrupted: the chain goes on from it.
    for status in ["Interrupted", "Cancelled"] {
        world.set_status(&second, status).await;
        let again = world.relaunch(&source, json!({}), false).await;
        assert_eq!(again["error_code"], "run_relaunch_already", "{again}");
    }
    let third = new_run(&world.relaunch(&second, json!({}), false).await);
    assert!(world.gate_text(&third).await.contains("[KT-1] [edited]"));
}

#[tokio::test]
async fn two_clicks_at_once_make_one_run() {
    let world = world(gate("wait"), &[]).await;
    let source = world.finished_run(json!({}), "Cancelled").await;
    let (one, two) = tokio::join!(
        world.relaunch(&source, json!({}), false),
        world.relaunch(&source, json!({}), false)
    );
    let made = [&one, &two]
        .iter()
        .filter(|response| response["success"] == true)
        .count();
    assert_eq!(made, 1, "{one} {two}");
}

#[tokio::test]
async fn only_a_run_that_did_not_succeed_and_is_over_starts_again() {
    let world = world(gate("wait"), &[]).await;
    let source = world.finished_run(json!({}), "Failed").await;
    for status in [
        "Success",
        "Pending",
        "Running",
        "WaitingApproval",
        "WaitingQuota",
        "Interrupted",
    ] {
        world.set_status(&source, status).await;
        for response in [
            world.plan(&source, false).await,
            world.relaunch(&source, json!({}), false).await,
        ] {
            assert_eq!(response["error_code"], "run_relaunch_state", "{status}");
        }
    }
    world.set_status(&source, "Failed").await;
    world
        .execute(
            "UPDATE workflow_runs SET run_type = 'subworkflow' WHERE id = ?1",
            vec![source.clone()],
        )
        .await;
    let response = world.relaunch(&source, json!({}), false).await;
    assert_eq!(response["error_code"], "run_relaunch_child", "{response}");
    let response = world.relaunch("missing", json!({}), false).await;
    assert_eq!(response["error_code"], "not_found", "{response}");
    world
        .execute(
            "UPDATE workflow_runs SET run_type = 'linear', status = 'StoppedByGuard' WHERE id = ?1",
            vec![source.clone()],
        )
        .await;
    new_run(&world.relaunch(&source, json!({}), false).await);
}

#[tokio::test]
async fn a_secret_value_is_named_never_shown_and_not_carried_over_for_an_agent() {
    let world = world(
        gate("[{{ticket}}] [{{api_token}}]"),
        &[("ticket", true), ("api_token", true)],
    )
    .await;
    let values = json!({"ticket": "KT-1", "api_token": "orchid-lantern"});
    let source = world.finished_run(values, "Failed").await;

    let plan = world.plan(&source, false).await;
    assert_eq!(plan["data"]["hidden"], json!(["api_token"]));
    assert_eq!(plan["data"]["values"], json!({"ticket": "KT-1"}));
    assert!(!plan.to_string().contains("orchid-lantern"), "{plan}");
    // An agent reads no launch value at all.
    let plan = world.plan(&source, true).await;
    assert_eq!(plan["error_code"], "run_relaunch_human_only", "{plan}");
    assert!(!plan.to_string().contains("KT-1"), "{plan}");

    // Beside a value it chooses, the secret could go anywhere.
    let refused = world
        .relaunch(&source, json!({"variables": {"ticket": "KT-2"}}), true)
        .await;
    assert_eq!(refused["error_code"], "run_relaunch_secrets", "{refused}");
    assert_eq!(refused["error_params"]["names"], "api_token");
    assert!(!refused.to_string().contains("orchid-lantern"));

    // The human's relaunch gives it again without showing it.
    let second = new_run(&world.relaunch(&source, json!({}), false).await);
    let text = world.gate_text(&second).await;
    assert!(text.contains("[KT-1]"), "{text}");
}

#[tokio::test]
async fn values_no_longer_kept_are_asked_again() {
    let world = world(gate("[{{ticket}}]"), &[("ticket", true)]).await;
    let source = world
        .finished_run(json!({"ticket": "KT-1"}), "Failed")
        .await;
    world
        .execute(
            "UPDATE execution_variable_snapshots SET values_encrypted = NULL WHERE run_id = ?1",
            vec![source.clone()],
        )
        .await;
    let plan = world.plan(&source, false).await;
    assert_eq!(plan["data"]["gone"], json!(["ticket"]), "{plan}");
    let refused = world.relaunch(&source, json!({}), false).await;
    assert_eq!(refused["error_code"], "run_relaunch_values_gone");
    assert_eq!(refused["error_params"]["names"], "ticket");
    let body = json!({"variables": {"ticket": "KT-3"}});
    let second = new_run(&world.relaunch(&source, body, false).await);
    assert!(world.gate_text(&second).await.contains("[KT-3]"));

    // A value the workflow no longer declares is not asked for.
    world.set_status(&second, "Failed").await;
    for sql in [
        "UPDATE execution_variable_snapshots SET values_encrypted = NULL",
        "UPDATE workflows SET variables = '[]',
                steps_json = '[{\"name\":\"review\",\"step_type\":{\"type\":\"Gate\"},\"gate_message\":\"wait\"}]'",
    ] {
        world.execute(sql, vec![]).await;
    }
    let plan = world.plan(&second, false).await;
    assert_eq!(plan["data"]["gone"], json!([]), "{plan}");
    new_run(&world.relaunch(&second, json!({}), false).await);
}

#[tokio::test]
async fn steps_that_may_have_acted_are_named_and_only_a_human_confirms_them() {
    let steps = json!([
        {"name": "review", "step_type": {"type": "Gate"}, "gate_message": "wait"},
        {"name": "announce", "step_type": {"type": "Notify"}},
        {"name": "never reached", "step_type": {"type": "Notify"}}
    ]);
    let world = world(steps, &[]).await;
    let source = world.finished_run(json!({}), "Failed").await;
    world
        .execute(
            "UPDATE workflow_runs SET step_results_json = ?2 WHERE id = ?1",
            vec![
                source.clone(),
                json!([
                    {"step_name": "review", "status": "Success", "output": "ok", "duration_ms": 1},
                    {"step_name": "announce", "status": "Success", "output": "ok", "duration_ms": 1}
                ])
                .to_string(),
            ],
        )
        .await;
    let plan = world.plan(&source, false).await;
    assert_eq!(
        plan["data"]["effects"],
        json!([{"step_name": "announce", "step_type": "Notify"}]),
        "{plan}"
    );
    let confirmed = json!({"effects_confirmed": true});
    for (body, agent) in [
        (json!({}), false),
        (json!({}), true),
        (confirmed.clone(), true),
    ] {
        let refused = world.relaunch(&source, body, agent).await;
        assert_eq!(refused["error_code"], "run_relaunch_effects", "{refused}");
        assert_eq!(refused["error_params"]["steps"], "announce");
    }
    let second = new_run(&world.relaunch(&source, confirmed, false).await);

    // The relaunch stopped before that step: what the first run did still counts.
    world.at_gate(&second).await;
    world.set_status(&second, "Cancelled").await;
    let refused = world.relaunch(&second, json!({}), true).await;
    assert_eq!(refused["error_code"], "run_relaunch_effects", "{refused}");
    assert_eq!(refused["error_params"]["steps"], "announce");
}

#[tokio::test]
async fn a_step_changed_since_keeps_the_type_the_run_recorded() {
    let world = world(gate("wait"), &[]).await;
    let source = world.finished_run(json!({}), "Cancelled").await;
    let results = json!([{"step_name": "review", "status": "Success", "output": "ok",
                          "duration_ms": 1, "step_kind": "Exec"}]);
    world
        .execute(
            "UPDATE workflow_runs SET step_results_json = ?2 WHERE id = ?1",
            vec![source.clone(), results.to_string()],
        )
        .await;
    let plan = world.plan(&source, false).await;
    assert_eq!(
        plan["data"]["effects"],
        json!([{"step_name": "review", "step_type": "Exec"}]),
        "{plan}"
    );
}

#[tokio::test]
async fn the_discussion_card_that_launched_the_run_follows_the_new_one() {
    let world = world(gate("wait"), &[]).await;
    let source = world.finished_run(json!({}), "Failed").await;
    for sql in [
        "INSERT INTO discussions (id, title, created_at, updated_at)
         VALUES ('disc', 'Release', '2026-12-25T09:00:00Z', '2026-12-25T09:00:00Z')",
        "INSERT INTO messages (id, discussion_id, role, channel, content, timestamp, sort_order)
         VALUES ('m', 'disc', 'Agent', 'main', '', '2026-12-25T09:00:00Z', 0)",
    ] {
        world.execute(sql, vec![]).await;
    }
    world
        .execute(
            "INSERT INTO discussion_actions (id, discussion_id, source_message_id, fence_index, kind,
                 target_id, target_name, state, shared_run_id, diagnostic, created_at, updated_at)
             VALUES ('card', 'disc', 'm', 0, 'workflow', 'wf', 'Release', 'failed', ?1, 'boom',
                     '2026-12-25T09:00:00Z', '2026-12-25T09:00:00Z')",
            vec![source.clone()],
        )
        .await;
    let second = new_run(&world.relaunch(&source, json!({}), false).await);
    world.at_gate(&second).await;
    let card = world
        .call("GET", "/api/discussion-actions/card", None, false)
        .await["data"]
        .clone();
    assert_eq!(card["shared_run_id"], second.as_str(), "{card}");
    assert_eq!(card["state"], "running", "{card}");
    assert!(card["diagnostic"].is_null(), "{card}");
}

#[tokio::test]
async fn the_data_of_a_tracker_trigger_is_given_again() {
    let world = world(gate("Ready"), &[]).await;
    let source = world.finished_run(json!({}), "Failed").await;
    // A manual launch has no issue: the step reads it only once the run has one.
    world
        .execute(
            "UPDATE workflows SET steps_json = ?1 WHERE id = 'wf'",
            vec![gate("[{{issue.title}}]").to_string()],
        )
        .await;
    world
        .execute(
            "UPDATE workflow_runs SET trigger_context = ?2 WHERE id = ?1",
            vec![
                source.clone(),
                json!({"type": "tracker", "issue_title": "Broken build", "__variant__": "x"})
                    .to_string(),
            ],
        )
        .await;
    let plan = world.plan(&source, false).await;
    assert_eq!(plan["data"]["trigger_fields"], json!(["issue_title"]));
    let second = new_run(&world.relaunch(&source, json!({}), false).await);
    let text = world.gate_text(&second).await;
    assert!(text.contains("[Broken build]"), "{text}");

    // A secret the trigger gave stays with humans.
    world.set_status(&second, "Failed").await;
    world
        .execute(
            "UPDATE workflow_runs SET trigger_context = ?2 WHERE id = ?1",
            vec![
                second.clone(),
                json!({"type": "tracker", "issue_title": "x", "api_token": "orchid-lantern"})
                    .to_string(),
            ],
        )
        .await;
    let refused = world.relaunch(&second, json!({}), true).await;
    assert_eq!(refused["error_code"], "run_relaunch_secrets", "{refused}");
    assert_eq!(refused["error_params"]["names"], "api_token");
}

#[tokio::test]
async fn the_item_of_a_manual_launch_is_given_again() {
    let world = world(gate("[{{current_task.number}}]"), &[]).await;
    let source = world
        .finished_run(json!({"current_task": "{\"number\":42}"}), "Failed")
        .await;
    let second = new_run(&world.relaunch(&source, json!({}), false).await);
    let text = world.gate_text(&second).await;
    assert!(text.contains("[42]"), "{text}");
}
