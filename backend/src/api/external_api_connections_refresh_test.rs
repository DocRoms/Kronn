//! KT-2058 — a stale connection listing is read again before a launch, without
//! « Test » and without calling a model.

use super::*;
use crate::models::ModelAvailability;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn listing(ids: &[&str]) -> ResponseTemplate {
    let data: Vec<_> = ids
        .iter()
        .map(|id| serde_json::json!({ "id": id }))
        .collect();
    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": data }))
}

async fn state_with_listing(endpoint: &str) -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let connection = ExternalApiConnection {
        id: "conn-a".into(),
        display_name: "Provider A".into(),
        mention_alias: "provider-a".into(),
        endpoint: Some(endpoint.into()),
        credential_slug: "conn-provider-a".into(),
        origin_preset: ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: Some("retired".into()),
        reasoning_model: None,
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: None,
        media_endpoint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    state
        .db
        .with_conn(move |conn| {
            store::insert(conn, &connection)?;
            let models = ["kept", "retired"].map(|id| catalog_store::DiscoveredModel {
                model_id: id.into(),
                display_name: id.into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: Vec::new(),
                default_reasoning_mode: None,
            });
            catalog_store::reconcile_live(conn, "http:conn-a", &AgentType::Custom, &models)
        })
        .await
        .unwrap();
    state
}

async fn age_listing(state: &AppState) {
    let old = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE model_catalog_refresh_log SET last_attempt_at = ?1",
                [old],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn retired(state: &AppState) -> (ModelAvailability, Option<ModelUnavailableReason>) {
    let entries = state
        .db
        .with_conn(|conn| catalog_store::list_for_target(conn, "http:conn-a"))
        .await
        .unwrap();
    let entry = entries.iter().find(|e| e.model_id == "retired").unwrap();
    (entry.availability, entry.unavailable_reason)
}

async fn before_a_launch(state: &AppState) {
    crate::core::uplink_state::refresh_stale_http_catalog(state, "http:conn-a").await;
}

#[tokio::test]
async fn a_stale_listing_is_read_again_and_a_dropped_model_reads_disappeared() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(listing(&["kept"]))
        .mount(&server)
        .await;
    let state = state_with_listing(&server.uri()).await;

    before_a_launch(&state).await;
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "a fresh listing is not read again"
    );

    age_listing(&state).await;
    before_a_launch(&state).await;
    assert_eq!(
        retired(&state).await,
        (
            ModelAvailability::Unavailable,
            Some(ModelUnavailableReason::Disappeared)
        )
    );
    before_a_launch(&state).await;
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "one listing, and no model call");
}

#[tokio::test]
async fn a_listing_that_fails_or_is_empty_changes_nothing_and_waits_for_the_ttl() {
    for answer in [ResponseTemplate::new(503), listing(&[])] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let state = state_with_listing(&server.uri()).await;
        age_listing(&state).await;
        before_a_launch(&state).await;
        before_a_launch(&state).await;
        assert_eq!(retired(&state).await, (ModelAvailability::Available, None));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        let log = state
            .db
            .with_conn(|conn| catalog_store::get_refresh_log(conn, "http:conn-a"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(log.last_error_reason, None, "no launch is refused for it");
    }
}

/// A Test that ends while an older listing is still being read is the newer
/// word: the late listing neither replaces it nor moves its date.
#[tokio::test]
async fn a_listing_read_late_never_replaces_a_newer_test() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(listing(&["kept"]).set_delay(std::time::Duration::from_millis(400)))
        .mount(&server)
        .await;
    let state = state_with_listing(&server.uri()).await;
    age_listing(&state).await;
    let newer = (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
    let stamp = newer.clone();
    let test_ends = async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE model_catalog_refresh_log SET last_attempt_at = ?1",
                    [stamp],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    };
    tokio::join!(before_a_launch(&state), test_ends);
    assert_eq!(retired(&state).await, (ModelAvailability::Available, None));
    let log = state
        .db
        .with_conn(|conn| catalog_store::get_refresh_log(conn, "http:conn-a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(log.last_attempt_at.to_rfc3339(), newer);
}
