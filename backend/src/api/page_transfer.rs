//! What an Artifact read costs on the wire (KT-2073): an answer the browser
//! already holds is not sent again, and a remote reader gets it compressed.

use std::convert::Infallible;
use std::sync::Arc;
use tokio::sync::RwLock;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, Extensions, HeaderMap, HeaderValue, StatusCode, Version},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use tower_http::{
    compression::{
        predicate::{Predicate, SizeAbove},
        CompressionLayer,
    },
    CompressionLevel,
};

use crate::core::l0_scan::sha256_hex;
use crate::AppState;

/// Below this, the headers of a compressed answer cost about what it saves.
const MIN_COMPRESSED_BYTES: u64 = 1024;

/// How a successful answer starts. Anything else is neither kept nor compressed.
const SUCCESS: &[u8] = b"{\"success\":true";

/// For the reads of an Artifact only. What they answer on success never repeats
/// the request, so its compressed size tells nothing about what sits next to it;
/// a route that echoes its input beside a secret must not come through here.
pub fn page_reads(route: MethodRouter<AppState>, state: &AppState) -> MethodRouter<AppState> {
    route
        .layer::<_, Infallible>(middleware::from_fn(answer_not_modified))
        .layer::<_, Infallible>(
            CompressionLayer::new()
                .quality(CompressionLevel::Fastest)
                .compress_when(SizeAbove::new(MIN_COMPRESSED_BYTES).and(
                    |_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions| {
                        headers.contains_key(header::ETAG)
                    },
                )),
        )
        .layer(middleware::from_fn_with_state(
            state.config.clone(),
            plain_on_this_machine,
        ))
}

/// Between two programs of one machine, compressing takes longer than sending.
/// A declared TLS proxy may forward a remote reader over loopback. Use
/// the live setting because the operator can change it without a restart.
async fn plain_on_this_machine(
    State(config): State<Arc<RwLock<crate::AppConfig>>>,
    mut request: Request,
    next: Next,
) -> Response {
    if crate::request_is_local_ip(request.headers(), &request)
        && !crate::core::net_expose::proxy_declared_for(&config.read().await.server)
    {
        request.headers_mut().remove(header::ACCEPT_ENCODING);
    }
    next.run(request).await
}

/// The validator is a digest of the whole answer, not a revision: a rename, a
/// slug or a data point changes it without a new HTML revision. Weak, because
/// the same answer also travels compressed.
async fn answer_not_modified(request: Request, next: Next) -> Response {
    let held: Vec<HeaderValue> = request
        .headers()
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .cloned()
        .collect();
    let response = next.run(request).await;
    if response.status() != StatusCode::OK {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    // Already whole in memory: the handler answers JSON, never a stream.
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if !bytes.starts_with(SUCCESS) {
        parts
            .headers
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Response::from_parts(parts, Body::from(bytes));
    }
    let digested = tokio::task::spawn_blocking(move || (sha256_hex(&bytes), bytes)).await;
    let Ok((digest, bytes)) = digested else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let tag = format!("\"{digest}\"");
    let mut validators = HeaderMap::new();
    // `no-cache` stores the answer but asks again before each use.
    validators.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    validators.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    if let Ok(weak) = HeaderValue::from_str(&format!("W/{tag}")) {
        validators.insert(header::ETAG, weak);
    }
    if holds(&held, &tag) {
        return (StatusCode::NOT_MODIFIED, validators).into_response();
    }
    parts.headers.extend(validators);
    Response::from_parts(parts, Body::from(bytes))
}

/// The weak comparison of RFC 9110; `*` holds any successful answer.
fn holds(held: &[HeaderValue], tag: &str) -> bool {
    if held.len() == 1 && held[0] == "*" {
        return true;
    }
    held.iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|known| known.strip_prefix("W/").unwrap_or(known) == tag)
}
