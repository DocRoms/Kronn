//! KT-2058 — a model its provider no longer serves is remembered on the
//! connection the step ran on, and the next step on it sends nothing.

use super::*;
use crate::db::model_catalog as store;
use crate::models::{ExternalApiConnectionPreset, ModelAvailability, ModelUnavailableReason};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const MODEL: &str = "vendor/retired-model";

async fn database(endpoint: &str) -> crate::db::Database {
    let db = crate::db::Database::open_in_memory().unwrap();
    let connection = ExternalApiConnection {
        id: "conn-a".into(),
        display_name: "Provider A".into(),
        mention_alias: "provider-a".into(),
        endpoint: Some(endpoint.into()),
        credential_slug: "conn-provider-a".into(),
        origin_preset: ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: Some(MODEL.into()),
        reasoning_model: None,
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: Some(false),
        media_endpoint: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    db.with_conn(move |conn| {
        crate::db::external_api_connections::insert(conn, &connection)?;
        store::reconcile_live(
            conn,
            "http:conn-a",
            &AgentType::Custom,
            &[store::DiscoveredModel {
                model_id: MODEL.into(),
                display_name: MODEL.into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: Vec::new(),
                default_reasoning_mode: None,
            }],
        )
    })
    .await
    .unwrap();
    db
}

async fn run(db: &crate::db::Database) -> StepOutcome {
    let step = WorkflowStep {
        name: "review".into(),
        step_type: StepType::Agent,
        agent: AgentType::Custom,
        prompt_template: "Answer".into(),
        agent_settings: Some(AgentSettings {
            connection_id: Some("conn-a".into()),
            ..Default::default()
        }),
        ..WorkflowStep::default()
    };
    let tokens = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    };
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy();
    execute_step(
        &step,
        &project,
        None,
        &project,
        &tokens,
        false,
        &TemplateContext::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        Some(db),
        None,
        None,
    )
    .await
}

async fn entry(db: &crate::db::Database) -> crate::models::CatalogModelEntry {
    db.with_conn(|conn| store::list_for_target(conn, "http:conn-a"))
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test]
async fn a_retired_model_is_flagged_by_a_step_and_refused_before_the_next_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(410).set_body_string("reached its end of life"))
        .mount(&server)
        .await;
    let db = database(&server.uri()).await;

    let first = run(&db).await;
    assert_eq!(first.result.status, RunStatus::Failed);
    let flagged = entry(&db).await;
    assert_eq!(
        (flagged.availability, flagged.unavailable_reason),
        (
            ModelAvailability::Unavailable,
            Some(ModelUnavailableReason::NotFound)
        ),
        "{:?}",
        first.result
    );
    let sent = server.received_requests().await.unwrap().len();
    assert!(sent >= 1);

    let second = run(&db).await;
    assert_eq!(
        second.result.step_kind.as_deref(),
        Some("preflight_failed"),
        "{:?}",
        second.result
    );
    assert!(second.result.output.contains(MODEL));
    assert_eq!(server.received_requests().await.unwrap().len(), sent);
}

#[tokio::test]
async fn an_answer_in_a_step_clears_the_flag_of_its_model() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            // Refused meanwhile by another launch: the answer comes after.
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(600))
                .set_body_string(
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"done\"}}]}\n\n\
                     data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                     data: [DONE]\n\n",
                ),
        )
        .mount(&server)
        .await;
    let db = database(&server.uri()).await;
    let refused_elsewhere = async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        crate::api::lite_llm::note_refused_launch(
            &db,
            &AgentType::Custom,
            Some("conn-a"),
            Some(MODEL),
            "Provider A error 404 Not Found: Provider response: gone",
        )
        .await;
        assert_eq!(
            entry(&db).await.availability,
            ModelAvailability::Unavailable
        );
    };
    let (outcome, ()) = tokio::join!(run(&db), refused_elsewhere);
    assert_eq!(
        outcome.result.status,
        RunStatus::Success,
        "{:?}",
        outcome.result
    );
    let cleared = entry(&db).await;
    assert_eq!(cleared.availability, ModelAvailability::Available);
    assert_eq!(cleared.unavailable_reason, None);
}

/// The first answer came (cut, so asked again), then the model was refused: the
/// process had started, and the refusal is remembered all the same.
#[tokio::test]
async fn a_model_refused_after_its_turn_started_is_remembered_too() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(410).set_body_string("reached its end of life"))
        .mount(&server)
        .await;
    let db = database(&server.uri()).await;
    let outcome = run(&db).await;
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    assert_eq!(
        entry(&db).await.unavailable_reason,
        Some(ModelUnavailableReason::NotFound),
        "{:?}",
        outcome.result
    );
}
