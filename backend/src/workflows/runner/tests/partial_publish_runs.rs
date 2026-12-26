//! KT-718 — exercise publication through the real runner and Artifact store.
use super::*;
use crate::models::{
    CreateLivePageDataset, LivePageDatasetKind, LivePageWriteOperation, PublishPageDataConfig,
    PublishPageDataWrite,
};

fn publish(name: &str, writes: &[(&str, &str)]) -> WorkflowStep {
    let mut step = fake_step(name);
    step.step_type = StepType::PublishPageData;
    step.page_publish = Some(PublishPageDataConfig {
        page_id: "artifact".into(),
        writes: writes
            .iter()
            .map(|(dataset, path)| PublishPageDataWrite {
                dataset: (*dataset).into(),
                operation: LivePageWriteOperation::Replace,
                value_from: (*path).into(),
                dedupe_key: None,
                observed_at: None,
                key_field: None,
            })
            .collect(),
    });
    step
}

async fn failed_run(tail: Vec<WorkflowStep>) -> (WorkflowRun, serde_json::Value, crate::AppState) {
    let (state, tokens, agents) = test_state_and_configs();
    let mut wf = make_workflow_with_artifacts(::std::collections::HashMap::new());
    wf.id = "wf-data".into();
    let mut broken = fake_step("advise");
    broken.step_type = StepType::JsonData;
    broken.json_data_payload = None;
    wf.steps = vec![
        json_data_step("shape", serde_json::json!({"toppages":[1,2]})),
        broken,
    ];
    wf.steps.extend(tail);
    wf.on_failure = vec![json_data_step(
        "compensate",
        serde_json::json!("rolled back"),
    )];
    let mut run = pending_run("run-data", "wf-data");
    let stored = (wf.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            let now = "2026-01-01T00:00:00Z";
            conn.execute(
                "INSERT INTO live_pages(id,title,slug,current_revision_id,created_at,updated_at)
             VALUES ('artifact','page','page','r1',?1,?1)",
                [now],
            )?;
            conn.execute(
                "INSERT INTO live_page_revisions (id,page_id,revision,html,created_at)
             VALUES ('r1','artifact',1,'<p>test</p>',?1)",
                [now],
            )?;
            for name in [
                "toppages",
                "advice",
                "timestamp",
                "unavailable",
                "pending",
                "aftergate",
                "points",
            ] {
                let series = name == "points";
                crate::db::live_pages::add_live_page_dataset(
                    conn,
                    "artifact",
                    &CreateLivePageDataset {
                        name: name.into(),
                        kind: if series {
                            LivePageDatasetKind::TimeSeries
                        } else {
                            LivePageDatasetKind::Snapshot
                        },
                        initial: (!series).then(|| serde_json::json!("old")),
                        schema: None,
                        max_points: None,
                        max_age_days: None,
                    },
                )?;
            }
            crate::db::workflows::insert_workflow(conn, &stored.0)?;
            crate::db::workflows::insert_run(conn, &stored.1)?;
            Ok(())
        })
        .await
        .unwrap();
    execute_run(
        state.clone(),
        &wf,
        &mut run,
        &tokens,
        &agents,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let (stored, values) = state
        .db
        .with_conn(|conn| {
            let stored = crate::db::workflows::get_run(conn, "run-data")?.expect("run");
            let mut values = serde_json::json!({});
            let mut stmt = conn.prepare(
                "SELECT name,current_json FROM live_page_datasets WHERE page_id='artifact' AND name <> 'points'",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                values[row.get::<_, String>(0)?] = serde_json::from_str(&row.get::<_, String>(1)?)?;
            }
            let mut keys = conn.prepare(
                "SELECT dedupe_key FROM live_page_dataset_points ORDER BY dedupe_key",
            )?;
            let points = keys.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            values["points"] = serde_json::json!(points);
            Ok((stored, values))
        })
        .await
        .unwrap();
    (stored, values, state)
}

#[tokio::test]
async fn publish_only_available_sources_after_failure_and_keep_the_original_failure() {
    let mut mixed = publish(
        "publish",
        &[
            ("advice", "steps.advise.output"),
            ("toppages", "{{steps.shape.data.toppages}}"),
            ("timestamp", "steps.shape.data"),
            ("unavailable", "steps.shape.data.absent"),
            ("pending", "steps.not_run.data"),
        ],
    );
    mixed.page_publish.as_mut().unwrap().writes[2].observed_at =
        Some("{{steps.advise.output ?? \"2026-01-01T00:00:00Z\"}}".into());
    let mut gate = fake_step("confirm");
    gate.step_type = StepType::Gate;
    let (run, data, _) = failed_run(vec![
        json_data_step("not_run", serde_json::json!("later")),
        mixed,
        gate,
        publish("protected", &[("aftergate", "steps.shape.data")]),
    ])
    .await;
    assert_eq!(data["toppages"], serde_json::json!([1, 2]));
    for key in ["advice", "timestamp", "unavailable", "pending", "aftergate"] {
        assert_eq!(data[key], "old", "{key}");
    }
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.step_results[1].step_name, "advise");
    assert_eq!(run.step_results[1].status, RunStatus::Failed);
    assert!(run.step_results[1].output.contains("json_data_payload"));
    assert!(run.step_results.last().unwrap().is_rollback);
    assert_eq!(run.step_results.len(), 3);
    assert!(!run.state.contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY));
    let report: serde_json::Value =
        serde_json::from_str(&run.state["__kronn.artifact_publication"]).unwrap();
    assert_eq!(report[0]["published"], serde_json::json!(["toppages"]));
    assert_eq!(
        report[0]["missing"],
        serde_json::json!(["advice", "timestamp", "unavailable", "pending"])
    );
}

#[tokio::test]
async fn filtered_append_keeps_its_original_key_and_does_not_clear_other_data() {
    let mut step = publish(
        "history",
        &[
            ("advice", "previous_step.output"),
            ("points", "steps.shape.data.toppages"),
            ("pending", ""),
        ],
    );
    let writes = &mut step.page_publish.as_mut().unwrap().writes;
    writes[1].operation = LivePageWriteOperation::Append;
    writes[2].operation = LivePageWriteOperation::Clear;
    let (run, data, state) = failed_run(vec![step.clone()]).await;
    assert_eq!(
        data["points"],
        serde_json::json!(["run-data:1", "run-data:1:1"])
    );
    assert_eq!(data["pending"], "old");
    assert_eq!(data["advice"], "old");
    assert_eq!(run.status, RunStatus::Failed);

    // Rebuild the full request after the failed producer succeeds on retry.
    let mut context = TemplateContext::new();
    context.set_step_output("shape", &run.step_results[0].output);
    context.set_step_output("advise", "new advice");
    let request = crate::workflows::publish_page_step::build_request(
        &step,
        &run.workflow_id,
        &run.id,
        &context,
    )
    .unwrap();
    let replay = state
        .db
        .with_conn(move |conn| crate::db::live_pages::publish_live_page(conn, "artifact", &request))
        .await
        .unwrap();
    assert_eq!(replay.points_added, 0);
    assert!(replay.changed_datasets.contains(&"advice".to_string()));
}

#[tokio::test]
async fn failure_report_preserves_transaction_boundaries_and_continues_to_an_independent_page_step()
{
    let invalid = publish(
        "invalid",
        &[
            ("toppages", "steps.shape.data"),
            ("unknown", "steps.shape.data"),
        ],
    );
    let later = publish("later", &[("pending", "steps.shape.data.toppages")]);
    let (run, data, _) = failed_run(vec![invalid, later]).await;
    assert_eq!(data["toppages"], "old");
    assert_eq!(data["pending"], serde_json::json!([1, 2]));
    let report: serde_json::Value =
        serde_json::from_str(&run.state["__kronn.artifact_publication"]).unwrap();
    assert_eq!(report[0]["published"], serde_json::json!([]));
    assert_eq!(
        report[0]["refused"],
        serde_json::json!(["toppages", "unknown"])
    );
    assert_eq!(report[1]["published"], serde_json::json!(["pending"]));
    assert!(run.step_results.last().unwrap().is_rollback);
}

#[tokio::test]
async fn missing_target_or_dedupe_source_cannot_use_a_fallback_and_a_guard_is_not_bypassed() {
    let mut page = publish("page", &[("toppages", "steps.shape.data")]);
    page.page_publish.as_mut().unwrap().page_id =
        r#"{{steps.advise.data.id ?? "artifact"}}"#.into();
    let mut keyed = publish("keyed", &[("advice", "steps.shape.data")]);
    keyed.page_publish.as_mut().unwrap().writes[0].dedupe_key =
        Some(r#"{{steps.advise.data.id ?? "retry"}}"#.into());
    let mut decision = json_data_step("decision", serde_json::json!("stop"));
    decision.on_result.push(StepConditionRule {
        contains: "stop".into(),
        action: ConditionAction::Guard,
    });
    let (run, data, _) = failed_run(vec![
        page,
        keyed,
        decision,
        publish("protected", &[("pending", "steps.shape.data")]),
    ])
    .await;
    for key in ["toppages", "advice", "pending"] {
        assert_eq!(data[key], "old", "{key}");
    }
    assert_eq!(run.status, RunStatus::Failed);
    let report: serde_json::Value =
        serde_json::from_str(&run.state["__kronn.artifact_publication"]).unwrap();
    assert_eq!(report[0]["missing"], serde_json::json!(["toppages"]));
    assert_eq!(report[1]["missing"], serde_json::json!(["advice"]));
    assert_eq!(report.as_array().unwrap().len(), 2);
}
