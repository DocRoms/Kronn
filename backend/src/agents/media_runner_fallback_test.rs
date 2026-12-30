// KT-1706 — the runner honours the media fallback: a generation the provider
// refused BEFORE accepting it moves to the fallback of its mode; one it may be
// producing never does.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use tokio::sync::RwLock;

use super::{hand_over, Handover};
use crate::core::comfyui::CONNECTION_ID as COMFYUI;
use crate::core::connection_fallback::set_row;
use crate::db::media_jobs::{self, MediaJob, NewMediaJob};
use crate::models::{
    ApiKey, ConnectionFallbackTarget, ExternalApiConnection, ExternalApiConnectionPreset,
    FallbackMode, MediaJobStatus, MediaModality, MediaParams,
};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-12T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn to(connection: &str) -> ConnectionFallbackTarget {
    ConnectionFallbackTarget {
        connection: connection.into(),
        model: None,
    }
}

fn connection(id: &str, image: Option<&str>, video: Option<&str>) -> ExternalApiConnection {
    ExternalApiConnection {
        id: id.into(),
        display_name: id.into(),
        mention_alias: id.into(),
        endpoint: Some("https://media.example.test".into()),
        credential_slug: format!("slug-{id}"),
        origin_preset: ExternalApiConnectionPreset::OpenRouter,
        economy_model: None,
        default_model: None,
        reasoning_model: None,
        created_at: now(),
        updated_at: now(),
        image_model: image.map(str::to_string),
        video_model: video.map(str::to_string),
        media_endpoint: None,
        decision_model: None,
        tools_enabled: None,
    }
}

async fn fall_back_if_refused(
    state: &crate::AppState,
    job: &MediaJob,
    refusal: Option<&str>,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    Ok(matches!(
        hand_over(state, job, refusal, now).await?,
        Handover::Moved
    ))
}

async fn state() -> crate::AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory db"));
    let config = Arc::new(RwLock::new(crate::core::config::default_config()));
    crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

/// `conn-b` is usable (endpoint, key, image and video slots); `conn-c` has no key.
async fn with_connections(state: &crate::AppState) {
    state
        .db
        .with_conn(|conn| {
            for c in [
                connection("conn-a", Some("a-img"), Some("a-vid")),
                connection("conn-b", Some("b-img"), Some("b-vid")),
                connection("conn-c", Some("c-img"), Some("c-vid")),
            ] {
                crate::db::external_api_connections::insert(conn, &c)?;
            }
            Ok(())
        })
        .await
        .expect("seed connections");
    let mut config = state.config.write().await;
    for id in ["conn-a", "conn-b"] {
        config.tokens.keys.push(ApiKey {
            id: id.into(),
            name: id.into(),
            provider: format!("slug-{id}"),
            value: "secret".into(),
            active: true,
        });
    }
}

async fn seed(
    state: &crate::AppState,
    connection_id: &str,
    modality: MediaModality,
    params: MediaParams,
    handle: Option<&str>,
) -> MediaJob {
    let (id, connection_id, handle) = (
        "job-1".to_string(),
        connection_id.to_string(),
        handle.map(str::to_string),
    );
    state
        .db
        .with_conn(move |conn| {
            media_jobs::insert(
                conn,
                NewMediaJob {
                    id: &id,
                    modality,
                    connection_id: &connection_id,
                    model: "first-model",
                    prompt: "un chat",
                    params: &params,
                    discussion_id: None,
                    message_id: None,
                    project_id: None,
                    scheduled_at: now(),
                    deadline_at: now() + Duration::minutes(20),
                },
                now(),
            )?;
            media_jobs::claim(conn, &id, now())?;
            media_jobs::mark_submit_attempt(conn, &id, now())?;
            if let Some(handle) = handle.as_deref() {
                media_jobs::record_submission(conn, &id, handle, now())?;
            }
            Ok(())
        })
        .await
        .expect("seed job");
    stored(state).await
}

async fn stored(state: &crate::AppState) -> MediaJob {
    state
        .db
        .with_read_conn(|conn| media_jobs::get(conn, "job-1"))
        .await
        .expect("read")
        .expect("job")
}

async fn set_fallback(
    state: &crate::AppState,
    owner: &str,
    mode: FallbackMode,
    target: ConnectionFallbackTarget,
) {
    set_row(
        &mut state.config.write().await.agents,
        owner,
        mode,
        Some(target),
    );
}

const RATE_LIMIT: &str = "provider answered HTTP 429: rate limit exceeded, too many requests";

#[tokio::test]
async fn a_refused_generation_moves_to_the_fallback_of_its_mode() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Video, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Video,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(job.submit_attempted_at.is_some());

    let moved = fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap();
    assert!(moved);

    let job = stored(&state).await;
    assert_eq!(job.connection_id, "conn-b");
    // The model is the target's own video slot, never the one of the source.
    assert_eq!(job.model, "b-vid");
    assert_eq!(job.status, MediaJobStatus::Pending);
    // A fresh submission: the old mark must not make the new source refuse it.
    assert!(job.submit_attempted_at.is_none());
    assert_eq!(job.attempts, 0);
    assert_eq!(job.params.fallback_from, vec!["conn-a".to_string()]);
    assert!(job.last_error.as_deref().unwrap().contains("conn-a"));
}

#[tokio::test]
async fn an_explicit_model_on_the_row_wins_over_the_slot_of_the_target() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(
        &state,
        "conn-a",
        FallbackMode::Image,
        ConnectionFallbackTarget {
            connection: "conn-b".into(),
            model: Some("chosen-img".into()),
        },
    )
    .await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    assert_eq!(stored(&state).await.model, "chosen-img");
}

#[tokio::test]
async fn only_the_row_of_the_kind_of_the_job_applies() {
    let state = state().await;
    with_connections(&state).await;
    // An image fallback does not take a video job.
    set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Video,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    assert_eq!(stored(&state).await.connection_id, "conn-a");
}

#[tokio::test]
async fn a_failure_the_provider_may_have_accepted_never_falls_back() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Video, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Video,
        MediaParams::default(),
        None,
    )
    .await;
    // An outage or a lost connection after the request left: it may be generating.
    for reason in [
        "provider answered HTTP 503 service unavailable",
        "error sending request: operation timed out",
        "the generation failed: content policy",
    ] {
        assert!(
            !fall_back_if_refused(&state, &job, Some(reason), now())
                .await
                .unwrap(),
            "{reason}"
        );
    }
    assert_eq!(stored(&state).await.connection_id, "conn-a");
}

#[tokio::test]
async fn a_job_the_provider_has_a_handle_for_is_never_moved() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Video, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Video,
        MediaParams::default(),
        Some("handle-1"),
    )
    .await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    let job = stored(&state).await;
    assert_eq!(job.connection_id, "conn-a");
    assert_eq!(job.provider_job_id.as_deref(), Some("handle-1"));
}

#[tokio::test]
async fn a_job_with_a_source_image_is_not_moved() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Video, to("conn-b")).await;
    let params = MediaParams {
        reference_asset_ids: vec!["file-1".into()],
        ..Default::default()
    };
    let job = seed(&state, "conn-a", MediaModality::Video, params, None).await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
}

/// KT-2711 — another source may not know how, and would bill an opaque image.
#[tokio::test]
async fn a_job_with_a_transparent_background_is_not_moved() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-b")).await;
    let params = MediaParams {
        transparent_background: true,
        ..Default::default()
    };
    let job = seed(&state, "conn-a", MediaModality::Image, params, None).await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
}

/// KT-2711 — the connection changed provider while the job waited: nothing is sent.
#[tokio::test]
async fn a_queued_transparent_job_is_not_sent_to_a_provider_that_cannot_be_asked() {
    let state = state().await;
    with_connections(&state).await;
    for preset in ["nvidia", "litellm"] {
        state
            .db
            .with_conn(move |conn| {
                conn.execute("DELETE FROM media_jobs", [])?;
                conn.execute(
                    "UPDATE external_api_connections SET origin_preset = ?1 WHERE id = 'conn-a'",
                    [preset],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let params = MediaParams {
            transparent_background: true,
            ..Default::default()
        };
        let job = seed(&state, "conn-a", MediaModality::Image, params, None).await;
        let refused = super::advance_claimed(&state, &reqwest::Client::new(), &job, now()).await;
        let Err(super::AdvanceFailure::Permanent(reason)) = refused else {
            panic!("{preset}: {refused:?}");
        };
        assert!(reason.contains("transparent background"), "{reason}");
    }
}

#[tokio::test]
async fn a_target_that_cannot_serve_is_skipped_and_the_walk_goes_on() {
    let state = state().await;
    with_connections(&state).await;
    // conn-c has no key: skipped; conn-c's own row leads to conn-b.
    set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-c")).await;
    set_fallback(&state, "conn-c", FallbackMode::Image, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    let job = stored(&state).await;
    assert_eq!(job.connection_id, "conn-b");
    assert_eq!(
        job.params.fallback_from,
        vec!["conn-a".to_string(), "conn-c".to_string()]
    );
}

#[tokio::test]
async fn a_source_the_job_already_left_is_never_offered_again() {
    let state = state().await;
    with_connections(&state).await;
    // A loop written by hand: a → b → a.
    set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-b")).await;
    set_fallback(&state, "conn-b", FallbackMode::Image, to("conn-a")).await;
    let params = MediaParams {
        fallback_from: vec!["conn-a".into()],
        ..Default::default()
    };
    let job = seed(&state, "conn-b", MediaModality::Image, params, None).await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    assert_eq!(stored(&state).await.connection_id, "conn-b");
}

#[tokio::test]
async fn a_stopped_comfyui_hands_its_image_to_the_fallback() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, COMFYUI, FallbackMode::Image, to("conn-b")).await;
    let job = seed(
        &state,
        COMFYUI,
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    let reason =
        "ComfyUI does not answer at http://127.0.0.1:8188: start it, then retry the generation";
    assert!(fall_back_if_refused(&state, &job, Some(reason), now())
        .await
        .unwrap());
    let job = stored(&state).await;
    assert_eq!(job.connection_id, "conn-b");
    assert_eq!(job.model, "b-img");
    assert_eq!(job.status, MediaJobStatus::Pending);
}

#[tokio::test]
async fn a_remote_source_falls_back_to_comfyui_with_its_own_slot() {
    let state = state().await;
    with_connections(&state).await;
    state.config.write().await.comfyui.video_model = Some("wan.safetensors".into());
    set_fallback(&state, "conn-a", FallbackMode::Video, to(COMFYUI)).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Video,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
    let job = stored(&state).await;
    assert_eq!(job.connection_id, COMFYUI);
    assert_eq!(job.model, "wan.safetensors");
}

#[tokio::test]
async fn a_job_the_advance_itself_settled_as_failed_is_read_from_the_store() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-b")).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    state
        .db
        .with_conn(|conn| {
            media_jobs::fail(conn, "job-1", MediaJobStatus::Failed, RATE_LIMIT, now())?;
            Ok(())
        })
        .await
        .unwrap();
    // No error from the advance (it settled the job itself): the stored one counts.
    assert!(fall_back_if_refused(&state, &job, None, now())
        .await
        .unwrap());
    let job = stored(&state).await;
    assert_eq!(job.status, MediaJobStatus::Pending);
    assert_eq!(job.connection_id, "conn-b");
    // A cancelled or completed job is left alone.
    state
        .db
        .with_conn(|conn| {
            media_jobs::fail(conn, "job-1", MediaJobStatus::Cancelled, RATE_LIMIT, now())?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(!fall_back_if_refused(&state, &job, None, now())
        .await
        .unwrap());
}

#[tokio::test]
async fn without_a_row_nothing_moves() {
    let state = state().await;
    with_connections(&state).await;
    let job = seed(
        &state,
        "conn-a",
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    assert!(!fall_back_if_refused(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap());
}

/// KT-2758 — a fallback takes everything that was asked, or is not used, and the
/// error says which option it lacks.
#[tokio::test]
async fn a_fallback_is_used_only_when_it_takes_every_option() {
    let with_seed = || MediaParams {
        seed: Some(7),
        ..Default::default()
    };
    let named = || MediaParams {
        model: Some("first-model".into()),
        ..Default::default()
    };
    let with_sound = || MediaParams {
        generate_audio: Some(true),
        ..Default::default()
    };
    for (params, lacks) in [
        (with_sound(), "make sound"),
        (with_seed(), "seed"),
        (named(), "not the first-model asked for"),
    ] {
        let state = state().await;
        with_connections(&state).await;
        // Closed on purpose: its catalogue cannot be read, so nothing says it takes a seed.
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE external_api_connections SET endpoint = 'http://127.0.0.1:1'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        set_fallback(&state, "conn-a", FallbackMode::Image, to("conn-b")).await;
        let job = seed(&state, "conn-a", MediaModality::Image, params, None).await;
        let Handover::Stays(refusals) = hand_over(&state, &job, Some(RATE_LIMIT), now())
            .await
            .unwrap()
        else {
            panic!("moved without {lacks}");
        };
        assert!(
            refusals[0].starts_with("conn-b: ") && refusals[0].contains(lacks),
            "{refusals:?}"
        );
    }

    // ComfyUI takes a seed: the job moves with it.
    let state = state().await;
    with_connections(&state).await;
    state.config.write().await.comfyui.image_model = Some("sd_xl_base_1.0.safetensors".into());
    set_fallback(&state, "conn-a", FallbackMode::Image, to(COMFYUI)).await;
    let job = seed(&state, "conn-a", MediaModality::Image, with_seed(), None).await;
    let handover = hand_over(&state, &job, Some(RATE_LIMIT), now())
        .await
        .unwrap();
    if let Handover::Stays(refusals) = handover {
        panic!("{refusals:?}");
    }
    let moved = stored(&state).await;
    assert_eq!(moved.connection_id, COMFYUI);
    assert_eq!(moved.params.seed, Some(7));
    assert_eq!(moved.recipe.unwrap().seed, Some(7));
}

/// KT-2758 — a free list does not become a bill of the same length on its own.
#[tokio::test]
async fn a_fallback_stops_at_the_limit_of_a_billed_source() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, COMFYUI, FallbackMode::Image, to("conn-b")).await;
    let job = seed(
        &state,
        COMFYUI,
        MediaModality::Image,
        MediaParams::default(),
        None,
    )
    .await;
    let limit = crate::api::media_request_guard::MAX_JOBS_PER_REQUEST;
    state
        .db
        .with_conn(move |conn| {
            for n in 0..limit {
                let id = format!("paid-{n}");
                media_jobs::insert(
                    conn,
                    NewMediaJob {
                        id: &id,
                        modality: MediaModality::Image,
                        connection_id: "conn-b",
                        model: "b-img",
                        prompt: "p",
                        params: &MediaParams::default(),
                        discussion_id: None,
                        message_id: None,
                        project_id: None,
                        scheduled_at: now(),
                        deadline_at: now(),
                    },
                    now(),
                )?;
                media_jobs::set_request_root(conn, &id, "r1")?;
            }
            media_jobs::set_request_root(conn, "job-1", "r1")
        })
        .await
        .unwrap();
    let down = "ComfyUI does not answer at http://127.0.0.1:8188: start it";
    let Handover::Stays(refusals) = hand_over(&state, &job, Some(down), now()).await.unwrap()
    else {
        panic!("over the limit");
    };
    assert!(
        refusals[0].contains("the most one request may start"),
        "{refusals:?}"
    );
    assert_eq!(stored(&state).await.connection_id, COMFYUI);
}

/// KT-2758 — a command line's request has no root, and jobs move two by two: counting
/// only what is unfinished, 24 free pictures became 24 bills.
#[tokio::test]
async fn a_long_free_list_never_turns_into_as_many_bills_wave_after_wave() {
    let state = state().await;
    with_connections(&state).await;
    set_fallback(&state, COMFYUI, FallbackMode::Image, to("conn-b")).await;
    let down = "ComfyUI does not answer at http://127.0.0.1:8188: start it";
    let mut billed = 0;
    for at in 0..24 {
        let id = format!("free-{at}");
        let job = state
            .db
            .with_conn(move |conn| {
                media_jobs::insert(
                    conn,
                    NewMediaJob {
                        id: &id,
                        modality: MediaModality::Image,
                        connection_id: COMFYUI,
                        model: "local",
                        prompt: "p",
                        params: &MediaParams::default(),
                        discussion_id: None,
                        message_id: None,
                        project_id: None,
                        scheduled_at: now(),
                        deadline_at: now() + Duration::minutes(20),
                    },
                    now(),
                )?;
                media_jobs::claim(conn, &id, now())?;
                media_jobs::get(conn, &id)
            })
            .await
            .unwrap()
            .expect("job");
        let handover = hand_over(&state, &job, Some(down), now()).await.unwrap();
        if matches!(handover, Handover::Moved) {
            billed += 1;
        }
        // Settled before the next one moves: nothing is left unfinished to count.
        let settled = job.id.clone();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE media_jobs SET status = 'completed' WHERE id = ?1",
                    [settled],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }
    assert_eq!(
        billed,
        crate::api::media_request_guard::MAX_JOBS_PER_REQUEST
    );
}
