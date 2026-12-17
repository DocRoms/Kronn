//! GET /api/gravatar/{hash}?s=<size> (KT-2448): the backend fetches the avatar,
//! so an offline browser shows the initials instead of logging a failed load.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    body::Bytes,
    extract::{Path, Query},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

const DEFAULT_BASE: &str = "https://www.gravatar.com";
/// The UI asks for 16 to 96 px; Gravatar serves up to 2048.
pub const MAX_SIZE: u16 = 256;
const DEFAULT_SIZE: u16 = 80;
const MAX_BYTES: usize = 256 * 1024;
const IMAGE_TTL: Duration = Duration::from_secs(60 * 60);
/// An unreachable Gravatar is asked again after this, not on every render.
const MISS_TTL: Duration = Duration::from_secs(5 * 60);
const CACHE_ENTRIES: usize = 64;
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

#[derive(Debug, Deserialize)]
pub struct GravatarQuery {
    s: Option<u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GravatarImage {
    pub content_type: &'static str,
    pub bytes: Bytes,
}

/// `(base, hash, size)`: the base is in the key so a test stub never serves
/// what Gravatar answered.
type Key = (String, String, u16);

struct Entry {
    at: Instant,
    image: Option<GravatarImage>,
}

/// `KRONN_GRAVATAR_BASE` lets tests point at a stub; Gravatar otherwise.
pub fn base_url() -> String {
    crate::core::child_env::var("KRONN_GRAVATAR_BASE")
        .ok()
        .map(|base| base.trim().trim_end_matches('/').to_string())
        .filter(|base| !base.is_empty())
        .unwrap_or_else(|| DEFAULT_BASE.to_string())
}

/// A lowercase SHA-256 hex digest, the only form Gravatar's API takes.
pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub async fn get(Path(hash): Path<String>, Query(query): Query<GravatarQuery>) -> Response {
    respond(&base_url(), &hash, query.s).await
}

pub async fn respond(base: &str, hash: &str, size: Option<u16>) -> Response {
    let size = size.unwrap_or(DEFAULT_SIZE);
    if !valid_hash(hash) || !(1..=MAX_SIZE).contains(&size) {
        return (StatusCode::BAD_REQUEST, "invalid avatar hash or size").into_response();
    }
    match cached_or_fetch(base, hash, size).await {
        Some(image) => (
            [
                (header::CONTENT_TYPE, image.content_type),
                (header::CACHE_CONTROL, "private, max-age=3600"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            image.bytes,
        )
            .into_response(),
        // A 2xx: a failed status would be logged by the browser too.
        None => (
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response(),
    }
}

fn cache() -> &'static Mutex<HashMap<Key, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Entry>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn fresh(entry: &Entry) -> bool {
    let ttl = if entry.image.is_some() {
        IMAGE_TTL
    } else {
        MISS_TTL
    };
    entry.at.elapsed() < ttl
}

async fn cached_or_fetch(base: &str, hash: &str, size: u16) -> Option<GravatarImage> {
    let key = (base.to_string(), hash.to_string(), size);
    {
        let cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key).filter(|entry| fresh(entry)) {
            return entry.image.clone();
        }
    }
    let image = match client() {
        Some(client) => fetch(client, base, hash, size).await,
        None => None,
    };
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= CACHE_ENTRIES {
        cache.retain(|_, entry| fresh(entry));
    }
    if cache.len() >= CACHE_ENTRIES {
        let oldest = cache
            .iter()
            .min_by_key(|(_, e)| e.at)
            .map(|(k, _)| k.clone());
        if let Some(oldest) = oldest {
            cache.remove(&oldest);
        }
    }
    cache.insert(
        key,
        Entry {
            at: Instant::now(),
            image: image.clone(),
        },
    );
    image
}

/// Short timeouts and the system proxy, like the other fixed public hosts; a
/// redirect is followed only on the origin it came from.
fn client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let redirect = reqwest::redirect::Policy::custom(|attempt| {
                let stays = attempt
                    .previous()
                    .last()
                    .is_some_and(|from| crate::core::safe_http::same_origin(from, attempt.url()));
                if stays && attempt.previous().len() <= 3 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            });
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(4))
                .redirect(redirect)
                .user_agent(concat!("Kronn/", env!("CARGO_PKG_VERSION")))
                .build()
                .ok()
        })
        .as_ref()
}

/// The image, or `None` for anything else: unreachable, not a 200, not a
/// raster image, or larger than [`MAX_BYTES`].
pub async fn fetch(
    client: &reqwest::Client,
    base: &str,
    hash: &str,
    size: u16,
) -> Option<GravatarImage> {
    let url = format!("{base}/avatar/{hash}?s={size}&d=retro");
    let mut response = client.get(url).send().await.ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let declared = response
        .headers()
        .get(header::CONTENT_TYPE)?
        .to_str()
        .ok()?;
    let essence = declared.split(';').next()?.trim().to_ascii_lowercase();
    let content_type = IMAGE_TYPES.into_iter().find(|t| *t == essence)?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(GravatarImage {
        content_type,
        bytes: body.into(),
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const HASH: &str = "3eb9ff6aeba9ec10cc46c0407437003906364055739acd8a290d9f3d4f6af0e3";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfictional";

    fn client() -> &'static reqwest::Client {
        super::client().expect("client")
    }

    #[test]
    fn only_a_lowercase_sha256_hex_digest_is_a_hash() {
        assert!(valid_hash(HASH));
        assert!(!valid_hash(&HASH.to_uppercase()));
        assert!(!valid_hash(&HASH[..63]));
        assert!(!valid_hash(&format!("{HASH}0")));
        assert!(!valid_hash(&format!("{}g", &HASH[..63])));
        assert!(!valid_hash(&format!("{}/", &HASH[..63])));
        assert!(!valid_hash(""));
        // 64 bytes, but not 64 hex characters.
        assert!(!valid_hash(&"é".repeat(32)));
    }

    #[tokio::test]
    async fn a_bad_hash_or_size_is_refused_before_any_request() {
        let server = MockServer::start().await;
        let upper = HASH.to_uppercase();
        for (hash, size) in [
            ("not-a-hash", Some(20)),
            (upper.as_str(), Some(20)),
            (HASH, Some(0)),
            (HASH, Some(MAX_SIZE + 1)),
        ] {
            let response = respond(&server.uri(), hash, size).await;
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{hash} {size:?}"
            );
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_image_is_served_and_then_answered_from_the_cache() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/avatar/{HASH}")))
            .and(query_param("s", "96"))
            .and(query_param("d", "retro"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png"))
            .expect(1)
            .mount(&server)
            .await;
        for _ in 0..2 {
            let response = respond(&server.uri(), HASH, Some(96)).await;
            assert_eq!(response.status(), StatusCode::OK);
            let headers = response.headers();
            assert_eq!(headers[header::CONTENT_TYPE], "image/png");
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(&body[..], PNG);
        }
    }

    #[tokio::test]
    async fn an_unreachable_gravatar_answers_no_content() {
        // Port 9 (discard) refuses the connection on a machine with no listener.
        let response = respond("http://127.0.0.1:9", HASH, Some(20)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        // A name that never resolves, as on a machine with no DNS.
        let response = respond("http://gravatar.invalid", HASH, Some(20)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn anything_but_a_small_raster_image_is_no_image() {
        let server = MockServer::start().await;
        let cases = [
            (
                "/avatar/a",
                ResponseTemplate::new(404).set_body_raw(PNG, "image/png"),
            ),
            (
                "/avatar/b",
                ResponseTemplate::new(200).set_body_raw("<svg/>", "image/svg+xml"),
            ),
            (
                "/avatar/c",
                ResponseTemplate::new(200).set_body_raw("<p>", "text/html"),
            ),
            (
                "/avatar/d",
                ResponseTemplate::new(200).set_body_raw(vec![0u8; MAX_BYTES + 1], "image/png"),
            ),
        ];
        for (at, template) in cases {
            Mock::given(path(at))
                .respond_with(template)
                .mount(&server)
                .await;
        }
        for name in ["a", "b", "c", "d"] {
            assert_eq!(
                fetch(client(), &server.uri(), name, 20).await,
                None,
                "{name}"
            );
        }
        Mock::given(path("/avatar/e"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png; charset=binary"))
            .mount(&server)
            .await;
        let image = fetch(client(), &server.uri(), "e", 20).await.unwrap();
        assert_eq!(image.content_type, "image/png");
    }

    #[tokio::test]
    async fn a_redirect_is_followed_on_its_origin_only() {
        let server = MockServer::start().await;
        let elsewhere = MockServer::start().await;
        Mock::given(path("/elsewhere"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png"))
            .mount(&elsewhere)
            .await;
        Mock::given(path("/avatar/away"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/elsewhere", elsewhere.uri())),
            )
            .mount(&server)
            .await;
        Mock::given(path("/avatar/home"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/moved"))
            .mount(&server)
            .await;
        Mock::given(path("/moved"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png"))
            .mount(&server)
            .await;
        assert_eq!(fetch(client(), &server.uri(), "away", 20).await, None);
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
        assert!(fetch(client(), &server.uri(), "home", 20).await.is_some());
    }
}
