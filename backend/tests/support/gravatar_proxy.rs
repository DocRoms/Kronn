//! KT-2448 — `GET /api/gravatar/{hash}` through the router: the UI's only way
//! to an avatar, so an offline browser logs no failed load.

use super::*;
use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

const HASH: &str = "3eb9ff6aeba9ec10cc46c0407437003906364055739acd8a290d9f3d4f6af0e3";

async fn get_raw(uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let app = build_router_with_auth(test_state(), false);
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, body.to_vec())
}

#[tokio::test]
#[serial(gravatar_base)]
async fn the_route_refuses_a_bad_hash_or_size() {
    if crate::own_process::delegated(module_path!(), "the_route_refuses_a_bad_hash_or_size") {
        return;
    }
    // Unreachable on purpose: a refusal must not depend on a request.
    kronn::core::child_env::set_overlay_var("KRONN_GRAVATAR_BASE", "http://127.0.0.1:9");
    let upper = HASH.to_uppercase();
    for uri in [
        "/api/gravatar/not-a-hash?s=20".to_string(),
        format!("/api/gravatar/{upper}?s=20"),
        format!("/api/gravatar/{HASH}?s=0"),
        format!("/api/gravatar/{HASH}?s=257"),
        format!("/api/gravatar/{HASH}?s=70000"),
        format!("/api/gravatar/{HASH}?s=big"),
    ] {
        let (status, _, _) = get_raw(&uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
    kronn::core::child_env::remove_var("KRONN_GRAVATAR_BASE");
}

#[tokio::test]
#[serial(gravatar_base)]
async fn an_offline_instance_answers_no_content_and_a_reachable_one_the_image() {
    if crate::own_process::delegated(
        module_path!(),
        "an_offline_instance_answers_no_content_and_a_reachable_one_the_image",
    ) {
        return;
    }
    kronn::core::child_env::set_overlay_var("KRONN_GRAVATAR_BASE", "http://gravatar.invalid");
    let (status, headers, body) = get_raw(&format!("/api/gravatar/{HASH}?s=20")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(headers["cache-control"], "no-store");
    assert!(body.is_empty());

    let server = MockServer::start().await;
    let png = b"\x89PNG\r\n\x1a\nfictional".to_vec();
    Mock::given(path(format!("/avatar/{HASH}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(png.clone(), "image/png"))
        .mount(&server)
        .await;
    kronn::core::child_env::set_overlay_var("KRONN_GRAVATAR_BASE", server.uri());
    let (status, headers, body) = get_raw(&format!("/api/gravatar/{HASH}?s=20")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/png");
    assert_eq!(body, png);
    kronn::core::child_env::remove_var("KRONN_GRAVATAR_BASE");
}
