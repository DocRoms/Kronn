use super::*;
use serde_json::json;
use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

/// A file that starts like a PNG, so the source-image sniffing accepts it.
fn png_bytes(tail: &str) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    bytes
}

/// Explicit local recipe only: creates a real unbilled generation on ComfyUI.
/// Supply KRONN_REFERENCE_RECIPE_DIR containing a.png, b.png and c.png, and
/// KRONN_REFERENCE_RECIPE_MODALITY=image|video. The proof stays in that directory.
#[tokio::test]
#[ignore = "requires an explicitly selected local ComfyUI with Redux or Wan VACE installed"]
async fn live_comfyui_three_reference_recipe() {
    use kronn::models::{ComfyUiConfig, MediaJobStatus};
    let directory = std::path::PathBuf::from(
        kronn::core::child_env::var("KRONN_REFERENCE_RECIPE_DIR").expect("recipe directory"),
    );
    let modality =
        kronn::core::child_env::var("KRONN_REFERENCE_RECIPE_MODALITY").expect("image or video");
    assert!(matches!(modality.as_str(), "image" | "video"));
    let endpoint = kronn::core::child_env::var("KRONN_REFERENCE_RECIPE_ENDPOINT")
        .unwrap_or_else(|_| "http://127.0.0.1:8188".into());
    let state = test_state();
    seed_media_connection(&state, None, None).await;
    let mut config = ComfyUiConfig {
        endpoint: Some(endpoint.clone()),
        image_model: Some("flux1-schnell-fp8.safetensors".into()),
        video_model: Some("wan2.1_vace_1.3B_fp16.safetensors".into()),
        ..Default::default()
    };
    config.video_settings.steps = Some(8);
    state.config.write().await.comfyui = config;
    for id in ["a", "b", "c"] {
        let file = directory.join(format!("{id}.png"));
        assert!(file.is_file());
        seed_reference_image(&state, id, "disc-media", "image/png", file.to_str()).await;
    }
    let app = build_router_with_auth(state.clone(), false);
    let mut request = json!({"connection_id":"local:comfyui", "modality":modality,
        "discussion_id":"disc-media", "prompt":"A clean white tabletop holding a red circle, a blue square and a green triangle from the reference images, side by side, slow smooth camera movement, all three objects visible.",
        "reference_mode":"reference", "reference_asset_ids":["a","b","c"], "aspect_ratio":"1:1"});
    if modality == "video" {
        request["duration_secs"] = json!(2);
    }
    std::fs::write(
        directory.join("request.json"),
        serde_json::to_vec_pretty(&request).unwrap(),
    )
    .unwrap();
    let (_, answer) = post_json(app.clone(), "/api/media/generate", request).await;
    assert_eq!(answer["success"], true, "{answer}");
    let id = answer["data"]["job_id"].as_str().unwrap().to_owned();
    println!("Recipe job: {id}");
    // Simulate changing the selected slot after queueing. The persisted job
    // must still use its accepted family, endpoint and sampler settings.
    state.config.write().await.comfyui = ComfyUiConfig::default();
    let client = reqwest::Client::new();
    for iteration in 0..1080 {
        kronn::agents::media_runner::tick(&state, &client)
            .await
            .unwrap();
        let lookup = id.clone();
        let job = state
            .db
            .with_read_conn(move |conn| kronn::db::media_jobs::get(conn, &lookup))
            .await
            .unwrap()
            .unwrap();
        if iteration % 12 == 0 {
            println!(
                "Recipe {}: {:?}, prompt {:?}, {:?}",
                id, job.status, job.provider_job_id, job.last_error
            );
        }
        if job.status.is_terminal() {
            assert_eq!(job.status, MediaJobStatus::Completed, "{job:?}");
            assert_eq!(job.params.reference_ids(), ["a", "b", "c"]);
            assert!(job.cost.is_none());
            let asset_id = job.context_file_id.clone().unwrap();
            let asset = state
                .db
                .with_read_conn(move |conn| {
                    Ok(kronn::db::discussions::get_context_file(conn, &asset_id)?)
                })
                .await
                .unwrap()
                .unwrap();
            let suffix = if modality == "image" { "png" } else { "mp4" };
            std::fs::copy(
                asset.disk_path.unwrap(),
                directory.join(format!("result.{suffix}")),
            )
            .unwrap();
            let (_, receipt) = get_json(app, &format!("/api/media/jobs/{id}")).await;
            std::fs::write(
                directory.join("receipt.json"),
                serde_json::to_vec_pretty(&receipt).unwrap(),
            )
            .unwrap();
            let handle = job.provider_job_id.unwrap();
            let history: Value = client
                .get(format!("{endpoint}/history/{handle}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            let graph = &history[&handle]["prompt"][2];
            for index in 0..3 {
                assert!(graph[format!("reference_load_{index}")]["inputs"]["image"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("-{index}.png")));
            }
            std::fs::write(
                directory.join("history.json"),
                serde_json::to_vec_pretty(&history).unwrap(),
            )
            .unwrap();
            println!("Recipe completed: {}", directory.display());
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
    panic!("recipe exceeded the local generation deadline");
}

async fn remote() -> (AppState, Router, MockServer) {
    let state = test_state();
    seed_media_connection(&state, Some("image-model"), Some("video-model")).await;
    // Unpooled: a pooled server reuses an earlier test's URI, and the media
    // capability cache is keyed by endpoint.
    let server = MockServer::builder().start().await;
    kronn::api::media::clear_capability_cache();
    let base = server.uri();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE external_api_connections SET endpoint = ?1 WHERE id = 'conn-media'",
                [base],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let app = build_router_with_auth(state.clone(), false);
    (state, app, server)
}

#[tokio::test]
async fn comfyui_three_sources_survive_a_slot_change_between_the_api_and_worker() {
    for (modality, image_model, moved) in [
        ("image", "flux1-schnell-fp8.safetensors", false),
        ("image", "flux-2-klein-4b.safetensors", false),
        ("video", "flux1-schnell-fp8.safetensors", false),
        // The address changed after queueing: nothing is uploaded anywhere.
        ("image", "flux1-schnell-fp8.safetensors", true),
    ] {
        let state = test_state();
        seed_media_connection(&state, None, None).await;
        let server = MockServer::builder().start().await;
        for node in [
            "LoadImage",
            "StyleModelLoader",
            "CLIPVisionLoader",
            "CLIPVisionEncode",
            "StyleModelApply",
            "WanVaceToVideo",
            "TrimVideoLatent",
        ]
        .into_iter()
        .chain(kronn::core::comfyui_klein::REQUIRED_NODES.iter().copied())
        {
            Mock::given(path(format!("/object_info/{node}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({node:{}})))
                .mount(&server)
                .await;
        }
        for (folder, files) in [
            ("checkpoints", vec!["flux1-schnell-fp8.safetensors"]),
            (
                "diffusion_models",
                vec![
                    "wan2.1_vace_1.3B_fp16.safetensors",
                    "flux-2-klein-4b.safetensors",
                ],
            ),
            ("style_models", vec!["flux1-redux-dev.safetensors"]),
            (
                "clip_vision",
                vec!["sigclip_vision_patch14_384.safetensors"],
            ),
            (
                "text_encoders",
                vec![
                    "umt5_xxl_fp8_e4m3fn_scaled.safetensors",
                    "qwen_3_4b.safetensors",
                ],
            ),
            (
                "vae",
                vec!["wan_2.1_vae.safetensors", "flux2-vae.safetensors"],
            ),
        ] {
            Mock::given(path(format!("/models/{folder}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(files))
                .mount(&server)
                .await;
        }
        Mock::given(path("/system_stats"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"system":{"comfyui_version":"0.42.1"}})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/upload/image"))
            .respond_with(|request: &wiremock::Request| {
                let body = String::from_utf8_lossy(&request.body);
                let filename = body
                    .split("filename=\"")
                    .nth(1)
                    .unwrap()
                    .split('"')
                    .next()
                    .unwrap();
                ResponseTemplate::new(200)
                    .set_body_json(json!({"name":filename,"subfolder":"","type":"input"}))
            })
            .expect(if moved { 0 } else { 3 })
            .mount(&server)
            .await;
        Mock::given(path("/prompt"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"prompt_id":"three-reference-prompt"})),
            )
            .expect(if moved { 0 } else { 1 })
            .mount(&server)
            .await;
        let mut config = kronn::models::ComfyUiConfig {
            endpoint: Some(server.uri()),
            image_model: Some(image_model.into()),
            video_model: Some("wan2.1_vace_1.3B_fp16.safetensors".into()),
            ..Default::default()
        };
        config.image_settings.steps = Some(7);
        config.video_settings.steps = Some(9);
        state.config.write().await.comfyui = config;
        let directory = tempfile::tempdir().unwrap();
        for id in ["a", "b", "c"] {
            let file = directory.path().join(id);
            std::fs::write(&file, png_bytes(&format!("source-{id}"))).unwrap();
            seed_reference_image(&state, id, "disc-media", "image/png", file.to_str()).await;
        }
        state
            .db
            .with_conn(|conn| {
                for (id, filename) in [
                    ("a", "rouge.png"),
                    ("b", "carré bleu.png"),
                    ("c", "vert.png"),
                ] {
                    conn.execute(
                        "UPDATE context_files SET filename = ?2 WHERE id = ?1",
                        rusqlite::params![id, filename],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let app = build_router_with_auth(state.clone(), false);
        let (_, answer) = post_json(app, "/api/media/generate", json!({
            "connection_id":"local:comfyui", "modality":modality, "discussion_id":"disc-media",
            "prompt":"compose", "reference_mode":"reference", "reference_asset_ids":["vert.png","a","carré bleu.png"]
        })).await;
        assert_eq!(answer["success"], true, "{answer}");
        // The slots are cleared; the address stays unless the case moves it.
        state.config.write().await.comfyui = kronn::models::ComfyUiConfig {
            endpoint: Some(if moved {
                "http://127.0.0.1:9".into()
            } else {
                server.uri()
            }),
            ..Default::default()
        };
        kronn::agents::media_runner::tick(&state, &reqwest::Client::new())
            .await
            .unwrap();
        let id = answer["data"]["job_id"].as_str().unwrap().to_owned();
        let job = state
            .db
            .with_read_conn(move |conn| kronn::db::media_jobs::get(conn, &id))
            .await
            .unwrap()
            .unwrap();
        if moved {
            assert!(job.provider_job_id.is_none(), "{job:?}");
            assert!(
                job.last_error
                    .as_deref()
                    .is_some_and(|error| error.contains("ComfyUI address changed")),
                "{job:?}"
            );
            assert!(server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .all(|request| request.url.path() != "/upload/image"
                    && request.url.path() != "/prompt"));
            continue;
        }
        assert_eq!(
            job.provider_job_id.as_deref(),
            Some("three-reference-prompt"),
            "{job:?}"
        );
        assert_eq!(job.params.reference_ids(), ["c", "a", "b"]);
        let requests = server.received_requests().await.unwrap();
        let uploads: Vec<_> = requests
            .iter()
            .filter(|request| request.url.path() == "/upload/image")
            .collect();
        for (index, source) in ["c", "a", "b"].iter().enumerate() {
            let body = String::from_utf8_lossy(&uploads[index].body);
            assert!(body.contains(&format!("source-{source}")));
            assert!(body.contains(&format!("-{index}.png")));
        }
        let submitted: Value = requests
            .iter()
            .find(|request| request.url.path() == "/prompt")
            .unwrap()
            .body_json()
            .unwrap();
        let graph = &submitted["prompt"];
        for index in 0..3 {
            assert!(graph[format!("reference_load_{index}")]["inputs"]["image"]
                .as_str()
                .unwrap()
                .ends_with(&format!("-{index}.png")));
        }
        let sampler = if image_model == "flux-2-klein-4b.safetensors" {
            assert_eq!(graph["model"]["inputs"]["unet_name"], image_model);
            assert_eq!(
                graph["guider"]["inputs"]["positive"],
                json!(["reference_positive_2", 0])
            );
            assert_eq!(
                graph["reference_positive_2"]["inputs"]["conditioning"],
                json!(["reference_positive_1", 0])
            );
            "sigmas"
        } else if modality == "image" {
            "5"
        } else {
            "8"
        };
        assert_eq!(
            graph[sampler]["inputs"]["steps"],
            if modality == "image" { 7 } else { 9 }
        );
    }
}

#[tokio::test]
async fn media_generate_refuses_a_stale_displayed_model_before_writing_a_job() {
    let (state, app, _server) = remote().await;
    let (_, refused) = post_json(
        app,
        "/api/media/generate",
        json!({
            "connection_id":"conn-media", "expected_model":"the-previous-model", "modality":"image",
            "discussion_id":"disc-media", "prompt":"compose"
        }),
    )
    .await;
    assert_eq!(refused["success"], false, "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("model changed"));
    assert_eq!(
        state
            .db
            .with_read_conn(|conn| Ok(conn.query_row(
                "SELECT COUNT(*) FROM media_jobs",
                [],
                |row| row.get::<_, i64>(0)
            )?))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn media_reference_limit_persists_zero_three_and_automatic_without_leaking_to_another_model()
{
    // It reads config.toml back: its own process and data directory, so no
    // other test's save lands in between.
    if crate::own_process::delegated(
        module_path!(),
        "media_reference_limit_persists_zero_three_and_automatic_without_leaking_to_another_model",
    ) {
        return;
    }
    let (state, app, _server) = remote().await;
    let data = tempfile::tempdir().unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let route = "/api/media/models?connection_id=conn-media&modality=image";
    let (_, initial) = get_json(app.clone(), route).await;
    assert!(
        initial["data"]["capabilities"]["max_input_references"].is_null(),
        "{initial}"
    );
    let request = |value: Value| json!({"connection_id":"conn-media", "model":"image-model", "modality":"image", "max_input_references":value});
    for maximum in [json!(3), json!(0), Value::Null] {
        let (_, saved) =
            put_json_root(app.clone(), "/api/media/models", request(maximum.clone())).await;
        assert_eq!(saved["success"], true, "{saved}");
        assert_eq!(
            saved["data"]["capabilities"]["max_input_references"],
            maximum
        );
        let persisted: toml::Value = toml::from_str(
            &std::fs::read_to_string(kronn::core::config::config_path().unwrap()).unwrap(),
        )
        .unwrap();
        let limits = persisted
            .get("media_reference_limits")
            .and_then(toml::Value::as_array);
        if maximum.is_null() {
            assert!(limits.is_none_or(Vec::is_empty));
        } else {
            assert_eq!(
                limits.unwrap()[0]["max_input_references"].as_integer(),
                maximum.as_i64()
            );
        }
    }
    let (_, saved) = put_json_root(app.clone(), "/api/media/models", request(json!(3))).await;
    assert_eq!(saved["success"], true);
    state.db.with_conn(|conn| {
        conn.execute("UPDATE external_api_connections SET image_model = 'changed' WHERE id = 'conn-media'", [])?;
        Ok(())
    }).await.unwrap();
    let (_, changed) = get_json(app.clone(), route).await;
    assert!(changed["data"]["capabilities"]["max_input_references"].is_null());
    let (_, refused) = put_json_root(app.clone(), "/api/media/models", request(json!(2))).await;
    assert_eq!(refused["success"], false);
    assert!(refused["error"].as_str().unwrap().contains("model changed"));
    let (_, invalid) = put_json_root(app, "/api/media/models", request(json!(65))).await;
    assert_eq!(invalid["success"], false);
}

#[tokio::test]
async fn media_reference_limit_cannot_exceed_the_provider_or_create_multi_reference_video_transport(
) {
    let (_state, app, server) = remote().await;
    Mock::given(path("/v1/images/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{
            "id":"image-model", "supported_parameters":{"input_references":{"type":"range","max":2}}
        }]})))
        .mount(&server)
        .await;
    let (_, refused) = put_json_root(app.clone(), "/api/media/models", json!({
        "connection_id":"conn-media", "model":"image-model", "modality":"image", "max_input_references":3
    })).await;
    assert_eq!(refused["success"], false, "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("at most 2"));
    let (_, declared) = put_json_root(app, "/api/media/models", json!({
        "connection_id":"conn-media", "model":"video-model", "modality":"video", "max_input_references":3
    })).await;
    assert_eq!(declared["success"], true, "{declared}");
    assert_eq!(declared["data"]["capabilities"]["max_input_references"], 0);
    assert!(
        declared["data"]["capabilities"]["reference_support"]["blocker"]
            .as_str()
            .unwrap()
            .contains("input frames only")
    );
}

#[tokio::test]
async fn media_reference_preflight_rejects_missing_bytes_unknown_limits_and_excess_without_jobs() {
    let (state, app, _server) = remote().await;
    let directory = tempfile::tempdir().unwrap();
    for id in ["a", "b", "c"] {
        let file = directory.path().join(id);
        std::fs::write(&file, png_bytes(id)).unwrap();
        seed_reference_image(&state, id, "disc-media", "image/png", file.to_str()).await;
    }
    seed_reference_image(
        &state,
        "gone",
        "disc-media",
        "image/png",
        directory.path().join("gone").to_str(),
    )
    .await;
    let request = |ids: Value| json!({"connection_id":"conn-media", "modality":"image", "discussion_id":"disc-media", "prompt":"compose", "reference_mode":"reference", "reference_asset_ids":ids});
    for (ids, expected) in [
        (json!(["gone"]), "no readable stored file"),
        (json!(["a"]), "unknown"),
    ] {
        let (_, refused) = post_json(app.clone(), "/api/media/generate", request(ids)).await;
        assert_eq!(refused["success"], false, "{refused}");
        assert!(
            refused["error"].as_str().unwrap().contains(expected),
            "{refused}"
        );
    }
    let (_, saved) = put_json_root(app.clone(), "/api/media/models", json!({"connection_id":"conn-media", "model":"image-model", "modality":"image", "max_input_references":2})).await;
    assert_eq!(saved["success"], true, "{saved}");
    let (_, excess) = post_json(
        app.clone(),
        "/api/media/generate",
        request(json!(["a", "b", "c"])),
    )
    .await;
    assert_eq!(excess["success"], false, "{excess}");
    assert!(excess["error"].as_str().unwrap().contains("at most 2"));
    assert_eq!(
        state
            .db
            .with_read_conn(|conn| Ok(conn.query_row(
                "SELECT COUNT(*) FROM media_jobs",
                [],
                |row| row.get::<_, i64>(0)
            )?))
            .await
            .unwrap(),
        0
    );
    let (_, saved) = put_json_root(app.clone(), "/api/media/models", json!({"connection_id":"conn-media", "model":"image-model", "modality":"image", "max_input_references":3})).await;
    assert_eq!(saved["success"], true);
    let (_, accepted) =
        post_json(app, "/api/media/generate", request(json!(["c", "a", "b"]))).await;
    assert_eq!(accepted["success"], true, "{accepted}");
    let id = accepted["data"]["job_id"].as_str().unwrap().to_owned();
    let job = state
        .db
        .with_read_conn(move |conn| kronn::db::media_jobs::get(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.params.reference_ids(), ["c", "a", "b"]);
    assert_eq!(
        job.params.reference_mode,
        Some(kronn::models::MediaReferenceMode::Reference)
    );
}

/// An unreadable catalogue is "unknown", never "no": a first frame goes to the
/// provider, and the silence only lasts its short window, so a catalogue that
/// answers after it is the one that decides.
#[tokio::test]
async fn media_frame_request_survives_an_unreadable_catalogue_and_is_not_cached_as_a_refusal() {
    let (state, app, server) = remote().await;
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("frame");
    std::fs::write(&file, png_bytes("frame")).unwrap();
    seed_reference_image(&state, "frame", "disc-media", "image/png", file.to_str()).await;
    let request = || json!({"connection_id":"conn-media", "modality":"video", "discussion_id":"disc-media", "prompt":"continue", "reference_mode":"first_frame", "reference_asset_ids":["frame"]});
    let (_, accepted) = post_json(app.clone(), "/api/media/generate", request()).await;
    assert_eq!(accepted["success"], true, "{accepted}");
    Mock::given(path("/v1/videos/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{
            "id":"video-model", "supported_frame_images":["last_frame"]
        }]})))
        .mount(&server)
        .await;
    // The unknown entry's window has elapsed.
    kronn::api::media::clear_capability_cache();
    let (_, refused) = post_json(app, "/api/media/generate", request()).await;
    assert_eq!(refused["success"], false, "{refused}");
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("it advertises: last_frame"), "{error}");
}

/// A dead catalogue is probed once per window, not once per check: both
/// generations go through as "unknown".
#[tokio::test]
async fn media_unreachable_catalogue_is_probed_once_within_its_window() {
    let (state, app, server) = remote().await;
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("frame");
    std::fs::write(&file, png_bytes("frame")).unwrap();
    seed_reference_image(&state, "frame", "disc-media", "image/png", file.to_str()).await;
    let request = || json!({"connection_id":"conn-media", "modality":"video", "discussion_id":"disc-media", "prompt":"continue", "reference_mode":"first_frame", "reference_asset_ids":["frame"]});
    for _ in 0..2 {
        let (_, accepted) = post_json(app.clone(), "/api/media/generate", request()).await;
        assert_eq!(accepted["success"], true, "{accepted}");
    }
    let probes = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/v1/videos/models")
        .count();
    assert_eq!(probes, 1);
}

/// The first bytes decide what an image is, and all the sources of a request
/// share one ceiling on top of the per-file one.
#[tokio::test]
async fn media_references_are_sniffed_and_capped_together() {
    let (state, app, _server) = remote().await;
    let directory = tempfile::tempdir().unwrap();
    let fake = directory.path().join("fake.png");
    std::fs::write(&fake, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    seed_reference_image(&state, "fake", "disc-media", "image/png", fake.to_str()).await;
    let mut ids = Vec::new();
    for index in 0..6 {
        // 11 MB each, sparse: under the per-file 12 MB, 66 MB together.
        let path = directory.path().join(format!("big-{index}.png"));
        std::fs::write(&path, png_bytes("big")).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(11 * 1024 * 1024)
            .unwrap();
        let id = format!("big-{index}");
        seed_reference_image(&state, &id, "disc-media", "image/png", path.to_str()).await;
        ids.push(id);
    }
    let request = |ids: Value| json!({"connection_id":"conn-media", "modality":"image", "discussion_id":"disc-media", "prompt":"compose", "reference_mode":"reference", "reference_asset_ids":ids});
    let (_, sniffed) =
        post_json(app.clone(), "/api/media/generate", request(json!(["fake"]))).await;
    assert_eq!(sniffed["success"], false, "{sniffed}");
    assert!(
        sniffed["error"]
            .as_str()
            .unwrap()
            .contains("not a PNG, JPEG, WebP or GIF"),
        "{sniffed}"
    );
    let (_, capped) = post_json(app, "/api/media/generate", request(json!(ids))).await;
    assert_eq!(capped["success"], false, "{capped}");
    assert!(
        capped["error"]
            .as_str()
            .unwrap()
            .contains("exceed 64 MB together"),
        "{capped}"
    );
    assert_eq!(
        state
            .db
            .with_read_conn(|conn| Ok(conn.query_row(
                "SELECT COUNT(*) FROM media_jobs",
                [],
                |row| row.get::<_, i64>(0)
            )?))
            .await
            .unwrap(),
        0
    );
}

/// KT-2727 — a chosen seed submits the same picture twice, whatever the settings
/// became while the second one waited, and the recipe is read back with the job
/// and with the file.
#[tokio::test]
async fn a_chosen_seed_submits_the_same_local_picture_twice_and_is_read_back() {
    let state = test_state();
    seed_media_connection(&state, None, None).await;
    let server = MockServer::start().await;
    Mock::given(path("/system_stats"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"system": {"comfyui_version": "0.42.1"}})),
        )
        .mount(&server)
        .await;
    Mock::given(path("/prompt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"prompt_id": "p-1"})))
        .mount(&server)
        .await;
    let config = |steps: Option<u32>| {
        let mut config = kronn::models::ComfyUiConfig {
            endpoint: Some(server.uri()),
            image_model: Some("RealVisXL_V5.0_fp16.safetensors".into()),
            ..Default::default()
        };
        config.image_settings.steps = steps;
        config
    };
    let app = build_router_with_auth(state.clone(), false);
    let mut jobs = Vec::new();
    for seed in [json!(42), json!(42), json!(null)] {
        state.config.write().await.comfyui = config(Some(7));
        let (_, answer) = post_json(
            app.clone(),
            "/api/media/generate",
            json!({"connection_id": "local:comfyui", "modality": "image", "prompt": "a tile",
                   "discussion_id": "disc-media", "aspect_ratio": "1:1", "seed": seed,
                   "negative_prompt": "visible seams"}),
        )
        .await;
        assert_eq!(answer["success"], true, "{answer}");
        jobs.push(answer["data"]["job_id"].as_str().unwrap().to_owned());
        // Changed while the job waits: it must not change the job.
        state.config.write().await.comfyui = config(Some(33));
        kronn::agents::media_runner::tick(&state, &reqwest::Client::new())
            .await
            .unwrap();
    }
    let sent: Vec<serde_json::Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/prompt")
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0], sent[1]);
    let sampler = &sent[0]["prompt"]["5"]["inputs"];
    assert_eq!(
        (&sampler["seed"], &sampler["steps"]),
        (&json!(42), &json!(7))
    );

    assert_eq!(sent[0]["prompt"]["3"]["inputs"]["text"], "visible seams");

    let (_, chosen) = get_json(app.clone(), &format!("/api/media/jobs/{}", jobs[0])).await;
    assert_eq!(chosen["data"]["prompt"], "a tile");
    assert_eq!(chosen["data"]["requested"]["seed"], 42);
    assert_eq!(chosen["data"]["recipe"]["negative_prompt"], "visible seams");
    let recipe = &chosen["data"]["recipe"];
    assert_eq!(
        (
            &recipe["seed"],
            &recipe["steps"],
            &recipe["width"],
            &recipe["workflow"]
        ),
        (&json!(42), &json!(7), &json!(1024), &json!("sdxl"))
    );
    // Nobody chose this one: it is told all the same, and it is the one sent.
    let (_, drawn) = get_json(app, &format!("/api/media/jobs/{}", jobs[2])).await;
    assert!(drawn["data"]["requested"].get("seed").is_none());
    assert_eq!(
        drawn["data"]["recipe"]["seed"],
        sent[2]["prompt"]["5"]["inputs"]["seed"]
    );

    let job = jobs[0].clone();
    let file = state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO context_files (id, discussion_id, filename, mime_type)
                 VALUES ('made', 'disc-media', 'tile.png', 'image/png')",
                [],
            )?;
            conn.execute(
                "UPDATE media_jobs SET context_file_id = 'made', status = 'completed'
                 WHERE id = ?1",
                [job],
            )?;
            Ok(kronn::db::discussions::get_context_file(conn, "made")?)
        })
        .await
        .unwrap()
        .unwrap();
    let made = file.ai_generation.unwrap();
    assert_eq!(made.prompt, "a tile");
    assert_eq!(made.recipe.unwrap().seed, Some(42));
}

/// KT-2727 — a source that would ignore the seed says so before any job exists.
#[tokio::test]
async fn a_source_without_a_seed_refuses_it_before_a_job_exists() {
    let server = MockServer::builder().start().await;
    kronn::api::media::clear_capability_cache();
    Mock::given(path("/v1/images/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": "seeded", "supported_parameters": {"seed": {"type": "boolean"}}},
            {"id": "plain", "supported_parameters": {"n": {"type": "range", "max": 1}}},
            {"id": "silent"}
        ]})))
        .mount(&server)
        .await;
    for (model, preset, seed, expected) in [
        ("seeded", "open_router", json!(0), None),
        (
            "seeded",
            "open_router",
            json!(1u64 << 48),
            Some("between 0 and"),
        ),
        ("plain", "open_router", json!(1), Some("takes no seed")),
        (
            "silent",
            "open_router",
            json!(1),
            Some("nothing says whether"),
        ),
        (
            "absent",
            "open_router",
            json!(1),
            Some("nothing says whether"),
        ),
        ("seeded", "nvidia", json!(1), Some("takes no seed")),
    ] {
        let state = test_state();
        seed_media_connection(&state, Some(model), None).await;
        let base = server.uri();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE external_api_connections SET endpoint = ?1, origin_preset = ?2
                     WHERE id = 'conn-media'",
                    [base.as_str(), preset],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let (_, answer) = post_json(
            build_router_with_auth(state.clone(), false),
            "/api/media/generate",
            json!({"connection_id": "conn-media", "modality": "image", "prompt": "a tile",
                   "discussion_id": "disc-media", "seed": seed}),
        )
        .await;
        let jobs: i64 = state
            .db
            .with_read_conn(|conn| {
                Ok(conn.query_row("SELECT COUNT(*) FROM media_jobs", [], |row| row.get(0))?)
            })
            .await
            .unwrap();
        match expected {
            None => assert_eq!(
                (answer["success"].as_bool(), jobs),
                (Some(true), 1),
                "{answer}"
            ),
            Some(reason) => {
                assert!(
                    answer["error"].as_str().unwrap().contains(reason),
                    "{answer}"
                );
                assert_eq!(jobs, 0, "{model} {preset}");
            }
        }
    }
}

/// KT-2754 — a text to avoid that would change nothing is refused before any job,
/// a local workflow without guidance included.
#[tokio::test]
async fn a_text_to_avoid_is_refused_where_it_changes_nothing() {
    for (model, cfg, connection, works) in [
        (
            "RealVisXL_V5.0_fp16.safetensors",
            None,
            "local:comfyui",
            true,
        ),
        (
            "RealVisXL_V5.0_fp16.safetensors",
            Some(1.0),
            "local:comfyui",
            false,
        ),
        (
            "flux1-schnell-fp8.safetensors",
            None,
            "local:comfyui",
            false,
        ),
        ("any", None, "conn-media", false),
    ] {
        let state = test_state();
        seed_media_connection(&state, Some("any"), None).await;
        let mut config = kronn::models::ComfyUiConfig {
            endpoint: Some("http://127.0.0.1:9".into()),
            image_model: Some(model.into()),
            ..Default::default()
        };
        config.image_settings.cfg = cfg;
        state.config.write().await.comfyui = config;
        let (_, answer) = post_json(
            build_router_with_auth(state.clone(), false),
            "/api/media/generate",
            json!({"connection_id": connection, "modality": "image", "prompt": "a tile",
                   "discussion_id": "disc-media", "negative_prompt": ""}),
        )
        .await;
        assert_eq!(answer["success"], works, "{model} {cfg:?}: {answer}");
        if !works {
            let error = answer["error"].as_str().unwrap();
            assert!(error.contains("negative_prompt"), "{error}");
        }
    }
}

/// KT-2755 — a named ComfyUI file runs in place of the slot's, with the defaults of
/// its own workflow; one Kronn has no workflow for is refused with those that run.
#[tokio::test]
async fn a_named_local_model_runs_instead_of_the_slot_one() {
    let state = test_state();
    seed_media_connection(&state, None, None).await;
    let server = MockServer::start().await;
    for (folder, files) in [
        (
            "checkpoints",
            json!([
                "RealVisXL_V5.0_fp16.safetensors",
                "flux1-schnell-fp8.safetensors",
                "mystery.safetensors"
            ]),
        ),
        ("diffusion_models", json!([])),
    ] {
        Mock::given(path(format!("/models/{folder}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(files))
            .mount(&server)
            .await;
    }
    Mock::given(path("/system_stats"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"system": {"comfyui_version": "0.42.1"}})),
        )
        .mount(&server)
        .await;
    Mock::given(path("/prompt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"prompt_id": "p-1"})))
        .mount(&server)
        .await;
    let mut config = kronn::models::ComfyUiConfig {
        endpoint: Some(server.uri()),
        image_model: Some("RealVisXL_V5.0_fp16.safetensors".into()),
        ..Default::default()
    };
    config.image_settings.steps = Some(12);
    state.config.write().await.comfyui = config;
    let app = build_router_with_auth(state.clone(), false);
    let ask = |model: &str| json!({"modality": "image", "prompt": "a tile", "discussion_id": "disc-media", "model": model});
    // No connection named: the model alone finds its source.
    let (_, answer) = post_json(
        app.clone(),
        "/api/media/generate",
        ask("flux1-schnell-fp8.safetensors"),
    )
    .await;
    assert_eq!(answer["success"], true, "{answer}");
    kronn::agents::media_runner::tick(&state, &reqwest::Client::new())
        .await
        .unwrap();
    let sent = server.received_requests().await.unwrap();
    let sent = sent
        .iter()
        .find(|request| request.url.path() == "/prompt")
        .unwrap();
    let graph = serde_json::from_slice::<Value>(&sent.body).unwrap()["prompt"].clone();
    assert_eq!(
        graph["1"]["inputs"]["ckpt_name"],
        "flux1-schnell-fp8.safetensors"
    );
    assert_eq!(
        graph["5"]["inputs"]["steps"], 4,
        "twelve belongs to the slot"
    );
    let (_, shown) = get_json(
        app.clone(),
        &format!(
            "/api/media/jobs/{}",
            answer["data"]["job_id"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(
        shown["data"]["requested"]["model"],
        "flux1-schnell-fp8.safetensors"
    );

    let mut unknown = ask("mystery.safetensors");
    unknown["connection_id"] = json!("local:comfyui");
    let (_, refused) = post_json(app.clone(), "/api/media/generate", unknown).await;
    assert_eq!(refused["success"], false);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("RealVisXL_V5.0_fp16.safetensors, flux1-schnell-fp8.safetensors"),
        "{error}"
    );
    let (_, usable) = get_json(
        app,
        "/api/media/usable-models?connection_id=local:comfyui&modality=image",
    )
    .await;
    assert_eq!(
        usable["data"]["models"].as_array().unwrap().len(),
        2,
        "{usable}"
    );
    assert_eq!(
        usable["data"]["seamless"],
        json!(["flux1-schnell-fp8.safetensors"]),
        "{usable}"
    );
}

/// KT-2755 — on a billed source, only a person widens what may run.
#[tokio::test]
async fn a_billed_model_runs_only_once_a_person_allowed_it() {
    if crate::own_process::delegated(
        module_path!(),
        "a_billed_model_runs_only_once_a_person_allowed_it",
    ) {
        return;
    }
    let (state, app, _server) = remote().await;
    let data = tempfile::tempdir().unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let ask = json!({"connection_id": "conn-media", "modality": "image", "prompt": "a tile",
                     "discussion_id": "disc-media", "model": "other-model"});
    let (_, refused) = post_json(app.clone(), "/api/media/generate", ask.clone()).await;
    assert_eq!(refused["success"], false, "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("image-model"));

    let allow = |models: Value| json!({"connection_id": "conn-media", "modality": "image", "models": models});
    let by_agent = axum::http::Request::builder()
        .method("PUT")
        .uri("/api/media/usable-models")
        .header("content-type", "application/json")
        .header("x-kronn-agent", "1")
        .body(axum::body::Body::from(
            allow(json!(["other-model"])).to_string(),
        ))
        .unwrap();
    tower::ServiceExt::oneshot(app.clone(), by_agent)
        .await
        .unwrap();
    assert!(
        state.config.read().await.media_allowed_models.is_empty(),
        "an agent never allows itself a billed model"
    );

    let (_, saved) = put_json_root(
        app.clone(),
        "/api/media/usable-models",
        allow(json!([" other-model ", "other-model", ""])),
    )
    .await;
    assert_eq!(
        saved["data"]["models"],
        json!(["image-model", "other-model"]),
        "{saved}"
    );
    let (_, answer) = post_json(app.clone(), "/api/media/generate", ask.clone()).await;
    assert_eq!(answer["success"], true, "{answer}");
    assert_eq!(answer["data"]["model"], "other-model");

    put_json_root(app.clone(), "/api/media/usable-models", allow(json!([]))).await;
    let (_, again) = post_json(app, "/api/media/generate", ask).await;
    assert_eq!(again["success"], false, "{again}");
}

/// KT-2756 — a texture that repeats is made by a workflow that wraps the edges, or
/// refused with the models that can: a model that only blurs the seam is not one.
#[tokio::test]
async fn a_seamless_texture_is_wrapped_or_refused_with_the_models_that_can() {
    let state = test_state();
    seed_media_connection(&state, Some("any"), None).await;
    let server = MockServer::start().await;
    for (folder, files) in [
        (
            "checkpoints",
            json!([
                "RealVisXL_V5.0_fp16.safetensors",
                "flux1-schnell-fp8.safetensors"
            ]),
        ),
        ("diffusion_models", json!([])),
    ] {
        Mock::given(path(format!("/models/{folder}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(files))
            .mount(&server)
            .await;
    }
    Mock::given(path("/system_stats"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"system": {"comfyui_version": "0.42.1"}})),
        )
        .mount(&server)
        .await;
    Mock::given(path("/prompt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"prompt_id": "p-1"})))
        .mount(&server)
        .await;
    state.config.write().await.comfyui = kronn::models::ComfyUiConfig {
        endpoint: Some(server.uri()),
        image_model: Some("RealVisXL_V5.0_fp16.safetensors".into()),
        ..Default::default()
    };
    let app = build_router_with_auth(state.clone(), false);
    let ask = |connection: &str, model: Value| {
        post_json(
            app.clone(),
            "/api/media/generate",
            json!({"connection_id": connection, "modality": "image", "prompt": "bone",
                   "discussion_id": "disc-media", "model": model, "seamless": true}),
        )
    };
    let flux = json!("flux1-schnell-fp8.safetensors");
    for connection in ["local:comfyui", "conn-media"] {
        let (_, refused) = ask(connection, Value::Null).await;
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("cannot make a seamless texture")
                && error.contains("flux1-schnell-fp8.safetensors")
                && !error.contains("can, on connection local:comfyui: RealVis"),
            "{error}"
        );
    }
    // The nodes came with a later ComfyUI: named, never installed.
    let (_, old) = ask("local:comfyui", flux.clone()).await;
    let error = old["error"].as_str().unwrap();
    assert!(
        error.contains("SeamlessTiling, SeamlessTilingVAE"),
        "{error}"
    );

    for node in ["SeamlessTiling", "SeamlessTilingVAE"] {
        Mock::given(path(format!("/object_info/{node}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({node: {}})))
            .mount(&server)
            .await;
    }
    let (_, answer) = ask("local:comfyui", flux).await;
    assert_eq!(answer["success"], true, "{answer}");
    kronn::agents::media_runner::tick(&state, &reqwest::Client::new())
        .await
        .unwrap();
    let sent = server.received_requests().await.unwrap();
    let prompts: Vec<_> = sent
        .iter()
        .filter(|request| request.url.path() == "/prompt")
        .collect();
    assert_eq!(prompts.len(), 1, "a refusal sends nothing");
    let graph = serde_json::from_slice::<Value>(&prompts[0].body).unwrap()["prompt"].clone();
    assert_eq!(graph["seamless_model"]["inputs"]["tile_x"], true);
    let (_, shown) = get_json(
        app.clone(),
        &format!(
            "/api/media/jobs/{}",
            answer["data"]["job_id"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(shown["data"]["recipe"]["seamless"], true);
    assert_eq!(shown["data"]["requested"]["seamless"], true);
}

/// KT-2757 — a ComfyUI that draws, can be told to fail one text, and dies when it
/// is dropped.
struct FakeComfy {
    server: MockServer,
    /// The seed and the text of each graph it was sent.
    sent: std::sync::Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

impl FakeComfy {
    async fn start(listener: std::net::TcpListener, fails: &'static str) -> Self {
        let server = MockServer::builder().listener(listener).start().await;
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for (folder, files) in [
            ("checkpoints", json!(["flux1-schnell-fp8.safetensors"])),
            ("diffusion_models", json!([])),
        ] {
            Mock::given(path(format!("/models/{folder}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(files))
                .mount(&server)
                .await;
        }
        Mock::given(path("/system_stats"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"system": {"comfyui_version": "0.42.1"}})),
            )
            .mount(&server)
            .await;
        let texts = sent.clone();
        Mock::given(path("/prompt"))
            .respond_with(move |request: &wiremock::Request| {
                let graph =
                    serde_json::from_slice::<Value>(&request.body).unwrap()["prompt"].clone();
                let inputs = || {
                    graph
                        .as_object()
                        .unwrap()
                        .values()
                        .map(|node| &node["inputs"])
                };
                let seed = inputs().find_map(|node| node["seed"].as_u64()).unwrap();
                let text = inputs()
                    .filter_map(|node| node["text"].as_str())
                    .find(|text| !text.is_empty())
                    .unwrap();
                let mut sent = texts.lock().unwrap();
                sent.push((seed, text.to_string()));
                let kind = if !fails.is_empty() && text.contains(fails) {
                    "bad"
                } else {
                    "ok"
                };
                ResponseTemplate::new(200)
                    .set_body_json(json!({"prompt_id": format!("{kind}-{seed}-{}", sent.len())}))
            })
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::path_regex("^/history/"))
            .respond_with(|request: &wiremock::Request| {
                let id = request.url.path().rsplit('/').next().unwrap().to_string();
                let answer = if id.starts_with("bad") {
                    json!({"outputs": {}, "status": {"status_str": "error", "completed": false,
                        "messages": [["execution_error", {"exception_message": "bad texture"}]]}})
                } else {
                    json!({"outputs": {"7": {"images": [{"filename": format!("{id}.png"), "subfolder": "", "type": "output"}]}},
                        "status": {"status_str": "success", "completed": true, "messages": [
                            ["execution_start", {"timestamp": 1000}], ["execution_success", {"timestamp": 4500}]]}})
                };
                ResponseTemplate::new(200).set_body_json(json!({ id: answer }))
            })
            .mount(&server)
            .await;
        let mut picture = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30]))
            .write_to(&mut picture, image::ImageFormat::Png)
            .unwrap();
        Mock::given(path("/view"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(picture.into_inner()))
            .mount(&server)
            .await;
        Self { server, sent }
    }

    fn sent(&self) -> Vec<(u64, String)> {
        self.sent.lock().unwrap().clone()
    }
}

async fn batch_room(fails: &'static str) -> (AppState, Router, FakeComfy) {
    let state = test_state();
    seed_media_connection(&state, Some("any"), None).await;
    let comfy = FakeComfy::start(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), fails).await;
    state.config.write().await.comfyui = kronn::models::ComfyUiConfig {
        endpoint: Some(comfy.server.uri()),
        image_model: Some("flux1-schnell-fp8.safetensors".into()),
        ..Default::default()
    };
    let app = build_router_with_auth(state.clone(), false);
    (state, app, comfy)
}

/// One turn of the worker, with every wait elapsed.
async fn batch_tick(state: &AppState) {
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE media_jobs SET scheduled_at = '2026-01-01T00:00:00+00:00'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    kronn::agents::media_runner::tick(state, &reqwest::Client::new())
        .await
        .unwrap();
}

/// How many times the agent of the room was called back.
async fn batch_notices(state: &AppState) -> i64 {
    state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM agent_resume_jobs WHERE dedupe_key LIKE '%media-wake:mbatch-%'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap()
}

fn batch_request(texts: Value, key: &str) -> kronn::api::media::GenerateMediaRequest {
    serde_json::from_value(json!({
        "connection_id": "local:comfyui", "modality": "image", "prompts": texts,
        "discussion_id": "disc-media", "seed": 100, "idempotency_key": key,
    }))
    .unwrap()
}

/// What the native agent of the room passes: its request and the notice it wants.
fn by_the_agent(root: &str) -> kronn::api::media_batch::Launcher {
    kronn::api::media_batch::Launcher {
        requester: Some(kronn::api::media_request_guard::Requester::Request(
            root.into(),
        )),
        wake: Some(json!({"agent_type": "Ollama", "source_dispatch_job_id": null}).to_string()),
        pinned_connection: None,
        session: None,
    }
}

async fn batch_state(app: &Router, id: &str) -> Value {
    get_json(app.clone(), &format!("/api/media/jobs/{id}"))
        .await
        .1["data"]
        .clone()
}

#[tokio::test]
async fn twelve_texts_make_twelve_pictures_one_sheet_and_one_notice() {
    let (state, app, comfy) = batch_room("").await;
    // Two of the texts are the same: still two pictures.
    let texts: Vec<String> = (0..12).map(|n| format!("bone {}", n.min(10))).collect();
    let ask = || batch_request(json!(texts), "twelve-textures");
    let first = kronn::api::media_batch::launch(&state, ask(), by_the_agent("r1")).await;
    let id = first.data.expect("a batch").batch_id;
    for _ in 0..40 {
        batch_tick(&state).await;
    }
    let done = batch_state(&app, &id).await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(
        (done["done"].clone(), done["total"].clone()),
        (json!(12), json!(12))
    );
    let expected: Vec<_> = texts
        .iter()
        .cloned()
        .zip(100u64..)
        .map(|(t, s)| (s, t))
        .collect();
    // Two leave at a time, and either may arrive first.
    let mut sent = comfy.sent();
    sent.sort();
    assert_eq!(sent, expected, "each text with the next seed");
    for (at, item) in done["items"].as_array().unwrap().iter().enumerate() {
        assert_eq!(item["index"], at + 1);
        assert_eq!(item["seed"], 100 + at as u64);
        assert_eq!(item["took_ms"], 3500);
        assert!(item["library"]["id"].is_string(), "{item}");
    }
    assert_eq!(batch_notices(&state).await, 1);

    let sheet = done["contact_sheet_file_id"]
        .as_str()
        .expect("a sheet")
        .to_string();
    let file = state
        .db
        .with_read_conn(move |conn| Ok(kronn::db::discussions::get_context_file(conn, &sheet)?))
        .await
        .unwrap()
        .unwrap();
    let drawn = image::open(file.disk_path.unwrap()).unwrap();
    assert!(drawn.width() > drawn.height(), "four columns, three rows");

    // The same call after a lost answer: the same batch, nothing sent again.
    let again = kronn::api::media_batch::launch(&state, ask(), by_the_agent("r1")).await;
    assert_eq!(again.data.unwrap().batch_id, id);
    batch_tick(&state).await;
    assert_eq!(comfy.sent().len(), 12);
    assert_eq!(batch_notices(&state).await, 1);
    let other = batch_request(json!(["another"]), "twelve-textures");
    let refused = kronn::api::media_batch::launch(&state, other, by_the_agent("r1")).await;
    assert!(refused.error.unwrap().contains("different media request"));
}

#[tokio::test]
async fn one_bad_picture_does_not_stop_the_others_nor_restart_on_its_own() {
    let (state, app, comfy) = batch_room("cursed").await;
    let ask = || batch_request(json!(["a", "cursed", "b", "c"]), "one-is-bad");
    let id = kronn::api::media_batch::launch(&state, ask(), by_the_agent("r1"))
        .await
        .data
        .unwrap()
        .batch_id;
    for _ in 0..20 {
        batch_tick(&state).await;
    }
    let done = batch_state(&app, &id).await;
    assert_eq!(done["status"], "incomplete", "{done}");
    assert_eq!(
        (done["done"].clone(), done["failed"].clone()),
        (json!(3), json!(1))
    );
    assert!(done["items"][1]["last_error"]
        .as_str()
        .unwrap()
        .contains("bad texture"));
    assert_eq!(batch_notices(&state).await, 1);

    // Neither the same list nor a resume starts anything in the same request.
    let again = kronn::api::media_batch::launch(&state, ask(), by_the_agent("r1")).await;
    assert_eq!(again.data.unwrap().batch_id, id);
    let same = kronn::api::media_batch::resume(&state, &id, by_the_agent("r1")).await;
    assert!(same.error.unwrap().contains("report it to the user"));
    batch_tick(&state).await;
    assert_eq!(comfy.sent().len(), 4);

    // From another discussion, a batch does not exist.
    let (_, elsewhere) = post_json(
        app.clone(),
        "/api/media/generate",
        json!({"modality": "image", "resume_batch": id, "discussion_id": "other"}),
    )
    .await;
    assert_eq!(elsewhere["success"], false, "{elsewhere}");
}

/// What happened to the agent that asked for twelve textures: the computer's
/// graphics process died after the seventh.
#[tokio::test]
async fn a_batch_whose_source_died_is_finished_later_with_the_same_seeds() {
    let (state, app, comfy) = batch_room("").await;
    let texts: Vec<String> = (0..12).map(|n| format!("bone {n}")).collect();
    let ask = batch_request(json!(texts), "dies-on-the-way");
    let id = kronn::api::media_batch::launch(&state, ask, by_the_agent("r1"))
        .await
        .data
        .unwrap()
        .batch_id;
    for _ in 0..40 {
        if batch_state(&app, &id).await["done"].as_u64().unwrap() >= 7 {
            break;
        }
        batch_tick(&state).await;
    }
    let before = batch_state(&app, &id).await["done"].as_u64().unwrap();
    assert!((7..12).contains(&before), "{before} done");
    let address = *comfy.server.address();
    drop(comfy);
    for _ in 0..30 {
        batch_tick(&state).await;
    }
    let broken = batch_state(&app, &id).await;
    assert_eq!(broken["status"], "incomplete", "{broken}");
    assert_eq!(broken["done"], before);
    assert!(broken["not_sent"].as_u64().unwrap() >= 1, "{broken}");
    assert_eq!(broken["resumable"], 12 - before);
    assert_eq!(batch_notices(&state).await, 1);
    let old_sheet = broken["contact_sheet_file_id"].clone();

    let comfy = FakeComfy::start(std::net::TcpListener::bind(address).unwrap(), "").await;
    let resumed = kronn::api::media_batch::resume(&state, &id, by_the_agent("r2")).await;
    assert!(resumed.success, "{:?}", resumed.error);
    for _ in 0..40 {
        batch_tick(&state).await;
    }
    let done = batch_state(&app, &id).await;
    assert_eq!(done["status"], "completed", "{done}");
    let expected: Vec<_> = (before..12)
        .map(|n| (100 + n, format!("bone {n}")))
        .collect();
    // Two go at once: either may arrive first.
    let mut sent = comfy.sent();
    sent.sort_unstable();
    assert_eq!(sent, expected, "only the missing ones, as first asked");
    assert_eq!(batch_notices(&state).await, 2, "one for each round");
    assert_ne!(done["contact_sheet_file_id"], old_sheet);
    let sheets: i64 = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM context_files WHERE filename LIKE 'contact-sheet-%'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(sheets, 1, "the old sheet is replaced");
}

#[tokio::test]
async fn a_list_over_the_limit_starts_nothing_and_a_person_sets_the_local_one() {
    let (state, app, _comfy) = batch_room("").await;
    let texts = |count: usize| json!((0..count).map(|n| format!("t{n}")).collect::<Vec<_>>());
    let queued = |state: AppState| async move {
        state
            .db
            .with_read_conn(|conn| {
                Ok(
                    conn.query_row("SELECT COUNT(*) FROM media_jobs", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                )
            })
            .await
            .unwrap()
    };
    let launch = |count: usize, root: &'static str| {
        let request = batch_request(texts(count), &format!("limit-{root}-{count}"));
        let state = state.clone();
        async move { kronn::api::media_batch::launch(&state, request, by_the_agent(root)).await }
    };
    let over = launch(25, "r1").await;
    assert!(over.error.unwrap().contains("24 is the most"));
    assert_eq!(queued(state.clone()).await, 0);
    assert!(launch(20, "r1").await.success);
    assert!(launch(5, "r1").await.error.unwrap().contains("4 remain"));
    assert_eq!(queued(state.clone()).await, 20);

    let by_an_agent = axum::http::Request::builder()
        .method("PUT")
        .uri("/api/media/local-limit")
        .header("content-type", "application/json")
        .header("x-kronn-agent", "1")
        .body(axum::body::Body::from(json!({"limit": 90}).to_string()))
        .unwrap();
    let answer = tower::ServiceExt::oneshot(app.clone(), by_an_agent)
        .await
        .unwrap();
    let body = axum::body::to_bytes(answer.into_body(), 10_000)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["success"],
        false
    );
    let (_, set) = put_json_root(app.clone(), "/api/media/local-limit", json!({"limit": 30})).await;
    assert_eq!(set["success"], true, "{set}");
    assert!(launch(25, "r2").await.success);
}

#[tokio::test]
async fn stop_sends_nothing_more_and_drops_the_notice() {
    let (state, app, comfy) = batch_room("").await;
    let ask = batch_request(json!(["a", "b", "c", "d", "e"]), "stopped-batch");
    let id = kronn::api::media_batch::launch(&state, ask, by_the_agent("r1"))
        .await
        .data
        .unwrap()
        .batch_id;
    batch_tick(&state).await;
    let sent = comfy.sent().len();
    assert_eq!(sent, 2, "a few at a time");
    let (_, stopped) = post_json(app.clone(), "/api/discussions/disc-media/stop", json!({})).await;
    assert_eq!(stopped["success"], true, "{stopped}");
    for _ in 0..10 {
        batch_tick(&state).await;
    }
    let done = batch_state(&app, &id).await;
    assert_eq!(done["not_sent"], 3, "{done}");
    assert_eq!(done["done"], 2, "what was drawing is kept");
    assert_eq!(comfy.sent().len(), sent);
    assert_eq!(batch_notices(&state).await, 0);
}

/// What one joined session's wait returns, without waiting.
async fn heard_by(app: &Router, session: &str, since: i64) -> Vec<Value> {
    let uri = format!(
        "/api/discussions/disc-media/wait?since_sort_order={since}&timeout_secs=1\
         &exclude_agent_type=ClaudeCode&session_id={session}"
    );
    let (_, heard) = get_json(app.clone(), &uri).await;
    let told = heard["data"]["messages"]
        .as_array()
        .expect("messages")
        .clone();
    told.into_iter()
        .filter(|m| m["awareness"] != true)
        .collect()
}

/// A room without a native agent, where `other` and `asks` joined from a terminal.
/// Returns the proof `asks` sends with its requests.
async fn two_sessions(state: &AppState) -> String {
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE discussions SET no_agent = 1 WHERE id = 'disc-media'",
                [],
            )?;
            let join = |session| {
                kronn::db::discussion_sessions::join_disc_session_resumable(
                    conn,
                    "disc-media",
                    "ClaudeCode",
                    session,
                )
            };
            join("other")?;
            Ok(join("asks")?.resume_token)
        })
        .await
        .unwrap()
}

async fn ask_from_a_terminal(app: &Router, proof: &str, mut body: Value) -> Value {
    body["session_credential"] = json!(proof);
    body["modality"] = json!("image");
    body["discussion_id"] = json!("disc-media");
    if body.get("resume_batch").is_none() {
        body["connection_id"] = json!("local:comfyui");
    }
    let (_, answer) = post_json(app.clone(), "/api/media/generate", body).await;
    assert_eq!(answer["success"], true, "{answer}");
    answer["data"].clone()
}

/// KT-2760 — two command-line agents share the room. One asks: it hears once that all
/// is settled, and neither takes the request for a turn of the user.
#[tokio::test]
async fn the_session_that_asked_is_told_the_end_once_and_nobody_else() {
    let (state, app, _comfy) = batch_room("").await;
    let proof = two_sessions(&state).await;
    let list = json!({"prompts": ["a", "b", "c"], "idempotency_key": "three-of-them"});
    let batch = ask_from_a_terminal(&app, &proof, list).await;
    let batch = batch["batch_id"].as_str().expect("a batch").to_string();
    for session in ["asks", "other"] {
        assert_eq!(heard_by(&app, session, 0).await, Vec::<Value>::new());
    }
    let (role, author): (String, String) = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT m.role, m.agent_type FROM messages m
                   JOIN message_cli_authors a ON a.message_id = m.id
                  WHERE m.source_msg_id LIKE 'kronn-media-anchor:%'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!((role.as_str(), author.as_str()), ("Agent", "ClaudeCode"));

    // Stop is for the agents Kronn runs: this session still learns of the end.
    let (_, stopped) = post_json(app.clone(), "/api/discussions/disc-media/stop", json!({})).await;
    assert_eq!(stopped["success"], true, "{stopped}");
    for _ in 0..10 {
        batch_tick(&state).await;
    }
    let told = heard_by(&app, "asks", 0).await;
    assert_eq!(told.len(), 1, "{told:?}");
    let text = told[0]["content"].as_str().unwrap();
    assert!(text.starts_with("3 of the 3 images"), "{text}");
    assert!(text.contains(&batch), "{text}");
    assert_eq!(told[0]["no_reply_expected"], true);
    assert_eq!(heard_by(&app, "other", 0).await, Vec::<Value>::new());

    // One picture alone is told the same way.
    let since = told[0]["sort_order"].as_i64().unwrap();
    let one = json!({"prompt": "a gate", "idempotency_key": "a-single-one"});
    let one = ask_from_a_terminal(&app, &proof, one).await;
    let one = one["job_id"].as_str().expect("a job").to_string();
    for _ in 0..5 {
        batch_tick(&state).await;
    }
    let told = heard_by(&app, "asks", since).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0]["content"].as_str().unwrap().contains(&one));
    assert_eq!(heard_by(&app, "other", since).await, Vec::<Value>::new());
    assert_eq!(batch_notices(&state).await, 0, "no native agent is started");
}

/// The notice could not be written: it is written later, once.
#[tokio::test]
async fn a_session_whose_notice_failed_is_told_at_a_later_turn() {
    let (state, app, _comfy) = batch_room("").await;
    let proof = two_sessions(&state).await;
    let sql = |text: &'static str| {
        let db = state.db.clone();
        async move {
            db.with_conn(move |conn| Ok(conn.execute_batch(text)?))
                .await
                .unwrap()
        }
    };
    sql("CREATE TRIGGER full_disk BEFORE INSERT ON message_no_reply
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
    .await;
    let list = json!({"prompts": ["a", "b"], "idempotency_key": "two-of-them"});
    ask_from_a_terminal(&app, &proof, list).await;
    let one = json!({"prompt": "a gate", "idempotency_key": "a-single-one"});
    ask_from_a_terminal(&app, &proof, one).await;
    for _ in 0..10 {
        batch_tick(&state).await;
    }
    assert_eq!(heard_by(&app, "asks", 0).await, Vec::<Value>::new());
    sql("DROP TRIGGER full_disk;").await;
    for _ in 0..3 {
        batch_tick(&state).await;
    }
    let told = heard_by(&app, "asks", 0).await;
    assert_eq!(
        told.len(),
        2,
        "one for the batch, one for the picture: {told:?}"
    );
}

#[tokio::test]
async fn a_session_that_resumes_a_batch_is_told_its_new_end() {
    let (state, app, _comfy) = batch_room("cursed").await;
    let proof = two_sessions(&state).await;
    let list = json!({"prompts": ["a", "cursed"], "idempotency_key": "one-is-cursed"});
    let batch = ask_from_a_terminal(&app, &proof, list).await["batch_id"].clone();
    let mut since = 0;
    for round in 1..=2 {
        for _ in 0..10 {
            batch_tick(&state).await;
        }
        let told = heard_by(&app, "asks", since).await;
        assert_eq!(told.len(), 1, "round {round}: {told:?}");
        let text = told[0]["content"].as_str().unwrap();
        assert!(text.contains("1 of the 2 images"), "{text}");
        since = told[0]["sort_order"].as_i64().unwrap();
        ask_from_a_terminal(&app, &proof, json!({"resume_batch": batch})).await;
    }
}

/// KT-2758 — ComfyUI is down and no fallback is set: another source is paid only once
/// a person said so.
#[tokio::test]
async fn a_source_nobody_chose_is_paid_only_when_a_person_says_so() {
    let (state, app, comfy) = batch_room("").await;
    drop(comfy);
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
    state
        .config
        .write()
        .await
        .tokens
        .keys
        .push(kronn::models::ApiKey {
            id: "k".into(),
            name: "k".into(),
            provider: "conn-media".into(),
            value: "not-a-key".into(),
            active: true,
        });
    let single = |prompt: &str| {
        post_json(
            app.clone(),
            "/api/media/generate",
            json!({"connection_id": "local:comfyui", "modality": "image", "prompt": prompt,
                   "discussion_id": "disc-media"}),
        )
    };
    let mut ids = Vec::new();
    for prompt in ["one", "two"] {
        let (_, asked) = single(prompt).await;
        ids.push(asked["data"]["job_id"].as_str().unwrap().to_string());
    }
    let plain = |key: &str| {
        let mut request = batch_request(json!(["a", "b", "c", "d"]), key);
        request.seed = None;
        request
    };
    let batch = kronn::api::media_batch::launch(&state, plain("offered-batch"), by_the_agent("r1"))
        .await
        .data
        .unwrap()
        .batch_id;
    // This one asks for a seed the other source is not known to take.
    let seeded = batch_request(json!(["a", "b"]), "not-offered");
    let seeded = kronn::api::media_batch::launch(&state, seeded, by_the_agent("r1"))
        .await
        .data
        .unwrap()
        .batch_id;
    for _ in 0..12 {
        batch_tick(&state).await;
    }
    let mut offers = Vec::new();
    for id in ids.iter().chain([&batch]) {
        let waiting = batch_state(&app, id).await;
        offers.push(waiting["paid_offer"]["id"].as_str().unwrap().to_string());
        let offer = &waiting["paid_offer"]["options"][0];
        assert_eq!(offer["connection_id"], "conn-media", "{waiting}");
        assert_eq!(offer["model"], "any");
        assert!(offer["estimated_usd"].is_null(), "no price is made up");
    }
    let silent = batch_state(&app, &seeded).await;
    assert_eq!(silent["status"], "incomplete");
    assert!(silent["paid_offer"].is_null(), "{silent}");
    let told: String = state
        .db
        .with_read_conn({
            let batch = batch.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT reason FROM agent_resume_jobs WHERE dedupe_key LIKE '%' || ?1 || '%'",
                    [batch],
                    |row| row.get(0),
                )?)
            }
        })
        .await
        .unwrap();
    assert!(told.contains("only they can answer"), "{told}");

    let answer = |id: String, body: Value, agent: bool| {
        let app = app.clone();
        async move {
            let mut request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/api/media/offers/{id}"))
                .header("content-type", "application/json");
            if agent {
                request = request.header("x-kronn-agent", "1");
            }
            let request = request
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            let answer = tower::ServiceExt::oneshot(app, request).await.unwrap();
            let body = axum::body::to_bytes(answer.into_body(), 10_000)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()["success"] == true
        }
    };
    let yes = json!({"connection_id": "conn-media"});
    let [first, second, of_batch] = <[String; 3]>::try_from(offers).unwrap();
    assert!(
        !answer(of_batch.clone(), yes.clone(), true).await,
        "never an agent"
    );
    assert!(!answer(of_batch.clone(), json!({"connection_id": "other"}), false).await);
    assert!(answer(first.clone(), json!({}), false).await);
    assert!(!answer(first, yes.clone(), false).await, "answered once");
    assert_eq!(batch_state(&app, &ids[0]).await["status"], "failed");

    // Asked again after another try: the old screen no longer answers anything.
    let resumed = kronn::api::media_batch::resume(&state, &batch, by_the_agent("r2")).await;
    assert!(resumed.success, "{:?}", resumed.error);
    for _ in 0..6 {
        batch_tick(&state).await;
    }
    assert!(
        !answer(of_batch.clone(), yes.clone(), false).await,
        "an old screen"
    );
    let waiting = batch_state(&app, &batch).await["paid_offer"].clone();
    assert_eq!(waiting["count"], 4, "{waiting}");
    let newer = waiting["id"].as_str().unwrap().to_string();
    assert_ne!(newer, of_batch);

    // Nothing ticks from here on: the source must not really be called.
    assert!(answer(second, yes.clone(), false).await);
    let moved = batch_state(&app, &ids[1]).await;
    assert_eq!(moved["status"], "pending", "{moved}");
    assert_eq!(moved["connection_id"], "conn-media");
    assert_eq!(moved["model"], "any");
    assert_eq!(moved["moved_from"], json!(["local:comfyui"]));
    assert!(answer(newer, yes, false).await);
    let moved = batch_state(&app, &batch).await;
    assert_eq!(moved["status"], "running", "{moved}");
    for item in moved["items"].as_array().unwrap() {
        assert_eq!(item["status"], "pending");
        assert_eq!(item["connection_id"], "conn-media");
    }
    // The first call sent again still finds its batch.
    let again =
        kronn::api::media_batch::launch(&state, plain("offered-batch"), by_the_agent("r1")).await;
    assert_eq!(again.data.unwrap().batch_id, batch);
}

/// KT-2757 — a billed source accepted a job, then Kronn lost its key. Resuming asks what
/// became of it: it is never sent, and paid, a second time.
#[tokio::test]
async fn resuming_follows_what_a_billed_source_accepted_instead_of_paying_again() {
    let (state, app, _comfy) = batch_room("").await;
    let id = kronn::api::media_batch::launch(
        &state,
        batch_request(
            json!(["lost", "failed there", "never sent"]),
            "billed-batch",
        ),
        by_the_agent("r1"),
    )
    .await
    .data
    .unwrap()
    .batch_id;
    state
        .db
        .with_conn({
            let id = id.clone();
            move |conn| {
                let now = chrono::Utc::now();
                conn.execute(
                    "UPDATE media_jobs SET connection_id = 'conn-media', model = 'any'",
                    [],
                )?;
                for at in [1, 2] {
                    let job = format!("{id}-{at}");
                    kronn::db::media_jobs::mark_submit_attempt(conn, &job, now)?;
                    kronn::db::media_jobs::record_submission(conn, &job, "handle", now)?;
                }
                let failed = kronn::models::MediaJobStatus::Failed;
                for at in [1, 3] {
                    let job = format!("{id}-{at}");
                    kronn::db::media_jobs::fail(conn, &job, failed, "no stored credential", now)?;
                }
                kronn::db::media_jobs::fail_at_source(conn, &format!("{id}-2"), "no", now)?;
                conn.execute("UPDATE media_batches SET closed_at = 'now'", [])?;
                Ok(())
            }
        })
        .await
        .unwrap();
    assert_eq!(batch_state(&app, &id).await["resumable"], 3);
    let resumed = kronn::api::media_batch::resume(&state, &id, by_the_agent("r2")).await;
    assert!(resumed.success, "{:?}", resumed.error);
    let handles: Vec<(Option<String>, bool)> = state
        .db
        .with_read_conn(|conn| {
            let mut rows = conn.prepare(
                "SELECT provider_job_id, submit_attempted_at IS NOT NULL
                 FROM media_jobs WHERE status = 'pending' ORDER BY batch_index",
            )?;
            let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
        .unwrap();
    assert_eq!(
        handles,
        [(Some("handle".into()), true), (None, false), (None, false)],
        "only the first is followed; the two others are sent"
    );
}

/// KT-2757 — the same call twice at once, when the first fills the limit; and a seed
/// too large to add to.
#[tokio::test]
async fn the_same_list_twice_at_once_is_one_batch_even_at_the_limit() {
    let (state, _app, _comfy) = batch_room("").await;
    state.config.write().await.media_local_limit = Some(3);
    let ask = || {
        kronn::api::media_batch::launch(
            &state,
            batch_request(json!(["a", "b", "c"]), "twice-at-once"),
            by_the_agent("r1"),
        )
    };
    let (first, second) = tokio::join!(ask(), ask());
    assert_eq!(
        first.data.expect("first").batch_id,
        second.data.expect("second").batch_id
    );
    let mut request = batch_request(json!(["a", "b"]), "largest-seed");
    request.seed = Some(u64::MAX);
    let refused = kronn::api::media_batch::launch(&state, request, by_the_agent("r2")).await;
    assert!(refused
        .error
        .unwrap()
        .contains("each text takes the next seed"));
}

/// KT-2757 — « too many requests » answers the question, not the generation: the job a
/// billed source accepted is asked about again, sent once, and offered to nobody else.
#[tokio::test]
async fn an_error_while_following_a_billed_job_is_not_its_failure() {
    let (state, app, _comfy) = batch_room("").await;
    let source = MockServer::start().await;
    Mock::given(wiremock::matchers::method("GET"))
        .respond_with(
            ResponseTemplate::new(429)
                .set_body_json(json!({"error": {"message": "rate limit exceeded"}})),
        )
        .up_to_n_times(1)
        .mount(&source)
        .await;
    Mock::given(wiremock::matchers::method("GET"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({"status": "failed", "error": {"message": "refused content"}}),
            ),
        )
        .mount(&source)
        .await;
    let uri = source.uri();
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now();
            conn.execute(
                "UPDATE external_api_connections SET endpoint = ?1, media_endpoint = NULL",
                [uri],
            )?;
            kronn::db::media_jobs::insert(
                conn,
                kronn::db::media_jobs::NewMediaJob {
                    id: "accepted",
                    modality: kronn::models::MediaModality::Video,
                    connection_id: "conn-media",
                    model: "any",
                    prompt: "p",
                    params: &kronn::models::MediaParams::default(),
                    discussion_id: Some("disc-media"),
                    message_id: None,
                    project_id: None,
                    scheduled_at: now,
                    deadline_at: now + chrono::Duration::minutes(20),
                },
                now,
            )?;
            kronn::db::media_jobs::mark_submit_attempt(conn, "accepted", now)?;
            kronn::db::media_jobs::record_submission(conn, "accepted", "handle", now)?;
            Ok(())
        })
        .await
        .unwrap();
    state
        .config
        .write()
        .await
        .tokens
        .keys
        .push(kronn::models::ApiKey {
            id: "k".into(),
            name: "k".into(),
            provider: "conn-media".into(),
            value: "not-a-key".into(),
            active: true,
        });
    batch_tick(&state).await;
    let asked = batch_state(&app, "accepted").await;
    assert_eq!(asked["status"], "pending", "{asked}");
    assert!(asked["paid_offer"].is_null(), "{asked}");
    let said = asked["last_error"].as_str().unwrap();
    assert!(said.contains("rate limit exceeded"), "{said}");
    batch_tick(&state).await;
    let ended = batch_state(&app, "accepted").await;
    assert_eq!(ended["status"], "failed", "{ended}");
    assert_eq!(ended["last_error"], "refused content");
    let sent = source.received_requests().await.unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|request| request.method == "GET"));
}
