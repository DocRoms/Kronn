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

#[derive(Debug, PartialEq)]
enum Fetched {
    Image(GravatarImage),
    /// Gravatar answered, without a usable image.
    NoImage,
    /// No answer (connection, DNS or timeout): every avatar waits [`MISS_TTL`].
    Unreachable,
}

/// `KRONN_GRAVATAR_BASE` replaces Gravatar (an operator's mirror, a test stub).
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
    respond(client(), &base_url(), &hash, query.s).await
}

async fn respond(
    client: Option<&reqwest::Client>,
    base: &str,
    hash: &str,
    size: Option<u16>,
) -> Response {
    let size = size.unwrap_or(DEFAULT_SIZE);
    if !valid_hash(hash) || !(1..=MAX_SIZE).contains(&size) {
        return (StatusCode::BAD_REQUEST, "invalid avatar hash or size").into_response();
    }
    match cached_or_fetch(client, base, hash, size).await {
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

/// Per base, until when no request is sent: on a network that drops packets,
/// each avatar would otherwise hold a browser connection to Kronn for seconds.
fn unreachable_until() -> &'static Mutex<HashMap<String, Instant>> {
    static UNTIL: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    UNTIL.get_or_init(Default::default)
}

fn fresh(entry: &Entry) -> bool {
    let ttl = if entry.image.is_some() {
        IMAGE_TTL
    } else {
        MISS_TTL
    };
    entry.at.elapsed() < ttl
}

async fn cached_or_fetch(
    client: Option<&reqwest::Client>,
    base: &str,
    hash: &str,
    size: u16,
) -> Option<GravatarImage> {
    let key = (base.to_string(), hash.to_string(), size);
    {
        let cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key).filter(|entry| fresh(entry)) {
            return entry.image.clone();
        }
    }
    {
        let until = unreachable_until()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if until.get(base).is_some_and(|until| Instant::now() < *until) {
            return None;
        }
    }
    let image = match client {
        Some(client) => match fetch(client, base, hash, size).await {
            Fetched::Image(image) => Some(image),
            Fetched::NoImage => None,
            Fetched::Unreachable => {
                unreachable_until()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(base.to_string(), Instant::now() + MISS_TTL);
                None
            }
        },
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

/// Short timeouts; a redirect is followed only on the origin it came from.
fn client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| build_client(Duration::from_secs(2), Duration::from_secs(4)))
        .as_ref()
}

fn build_client(connect: Duration, total: Duration) -> Option<reqwest::Client> {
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
        .connect_timeout(connect)
        .timeout(total)
        .redirect(redirect)
        .user_agent(concat!("Kronn/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

/// Private: reached only through [`respond`], which validates the hash and size.
async fn fetch(client: &reqwest::Client, base: &str, hash: &str, size: u16) -> Fetched {
    let url = format!("{base}/avatar/{hash}?s={size}&d=retro");
    let mut response = match client.get(url).send().await {
        Ok(response) => response,
        Err(error) if error.is_connect() || error.is_timeout() => return Fetched::Unreachable,
        Err(_) => return Fetched::NoImage,
    };
    if response.status().as_u16() != 200 {
        return Fetched::NoImage;
    }
    let Some(content_type) = image_type(response.headers()) else {
        return Fetched::NoImage;
    };
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Fetched::NoImage;
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() > MAX_BYTES => return Fetched::NoImage,
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(error) if error.is_timeout() => return Fetched::Unreachable,
            Err(_) => return Fetched::NoImage,
        }
    }
    Fetched::Image(GravatarImage {
        content_type,
        bytes: body.into(),
    })
}

fn image_type(headers: &reqwest::header::HeaderMap) -> Option<&'static str> {
    let declared = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    let essence = declared.split(';').next()?.trim().to_ascii_lowercase();
    IMAGE_TYPES.into_iter().find(|t| *t == essence)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const HASH: &str = "3eb9ff6aeba9ec10cc46c0407437003906364055739acd8a290d9f3d4f6af0e3";
    const OTHER: &str = "1753bdb368271a785887ddbfb926164f2f7c6a88f609c07ff0401c5572955206";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfictional";

    fn client() -> &'static reqwest::Client {
        super::client().expect("client")
    }

    fn gated(base: &str) -> bool {
        let until = unreachable_until().lock().unwrap();
        until.get(base).is_some_and(|until| Instant::now() < *until)
    }

    /// A body sent chunked, with no Content-Length (wiremock always sets one).
    async fn chunked_stub(chunks: usize, chunk_len: usize) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 4096]).await;
            let head =
                "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ntransfer-encoding: chunked\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            let chunk = vec![7u8; chunk_len];
            for _ in 0..chunks {
                let size = format!("{chunk_len:x}\r\n");
                let _ = socket.write_all(size.as_bytes()).await;
                let _ = socket.write_all(&chunk).await;
                let _ = socket.write_all(b"\r\n").await;
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });
        base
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
            let response = respond(Some(client()), &server.uri(), hash, size).await;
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
            let response = respond(Some(client()), &server.uri(), HASH, Some(96)).await;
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
        // Port 9 (discard) refuses the connection on a machine with no listener;
        // a `.invalid` name never resolves, as on a machine with no DNS.
        for base in ["http://127.0.0.1:9", "http://gravatar.invalid"] {
            let response = respond(Some(client()), base, HASH, Some(20)).await;
            assert_eq!(response.status(), StatusCode::NO_CONTENT, "{base}");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert!(gated(base), "{base}");
        }
    }

    #[tokio::test]
    async fn after_a_timeout_no_avatar_is_asked_for_a_while() {
        let server = MockServer::start().await;
        Mock::given(path(format!("/avatar/{HASH}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(PNG, "image/png")
                    .set_delay(Duration::from_secs(3)),
            )
            .mount(&server)
            .await;
        Mock::given(path(format!("/avatar/{OTHER}")))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png"))
            .mount(&server)
            .await;
        let fast = build_client(Duration::from_millis(200), Duration::from_millis(300)).unwrap();
        let response = respond(Some(&fast), &server.uri(), HASH, Some(20)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        // Another avatar, which the server would serve at once: not even asked.
        let response = respond(Some(&fast), &server.uri(), OTHER, Some(40)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_refused_avatar_does_not_stop_the_others() {
        let server = MockServer::start().await;
        Mock::given(path(format!("/avatar/{HASH}")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(path(format!("/avatar/{OTHER}")))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png"))
            .mount(&server)
            .await;
        let response = respond(Some(client()), &server.uri(), HASH, Some(20)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(!gated(&server.uri()));
        let response = respond(Some(client()), &server.uri(), OTHER, Some(20)).await;
        assert_eq!(response.status(), StatusCode::OK);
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
                Fetched::NoImage,
                "{name}"
            );
        }
        Mock::given(path("/avatar/e"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(PNG, "image/png; charset=binary"))
            .mount(&server)
            .await;
        let Fetched::Image(image) = fetch(client(), &server.uri(), "e", 20).await else {
            panic!("no image");
        };
        assert_eq!(image.content_type, "image/png");
    }

    #[tokio::test]
    async fn a_chunked_body_is_capped_without_a_content_length() {
        let small = chunked_stub(3, 1024).await;
        let Fetched::Image(image) = fetch(client(), &small, HASH, 20).await else {
            panic!("the stub's small body is an image");
        };
        assert_eq!(image.bytes.len(), 3 * 1024);
        let large = chunked_stub(5, 64 * 1024).await;
        assert_eq!(fetch(client(), &large, HASH, 20).await, Fetched::NoImage);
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
        assert_eq!(
            fetch(client(), &server.uri(), "away", 20).await,
            Fetched::NoImage
        );
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
        assert!(matches!(
            fetch(client(), &server.uri(), "home", 20).await,
            Fetched::Image(_)
        ));
    }
}
