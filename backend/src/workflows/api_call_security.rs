//! Security guards for `StepType::ApiCall`.
//!
//! Three checks sit between a step's declared target and the wire:
//!
//! 1. **Host must match the plugin's `base_url`** — a step cannot reach an
//!    arbitrary origin, only the one the plugin registry declared. Without
//!    this, a templated `{{previous_step.data}}` that contained a URL
//!    could redirect the request anywhere.
//! 2. **Resolved IP must be public** — blocks SSRF against the backend's
//!    own loopback, the Docker network (`169.254.*` metadata endpoint,
//!    `172.17.*`), and RFC1918 private ranges. A compromised plugin
//!    server with a split-horizon DNS can't trick us into scanning the
//!    intranet.
//! 3. **`ResolvedAuth` never logs its secrets** — manual `Debug` impl
//!    redacts bearer tokens and api-key headers. Errors emitted by
//!    reqwest often include the URL (with query string); the redaction
//!    helpers below strip the auth query params before those messages
//!    reach `tracing`.

use reqwest::Url;
use std::collections::HashMap;
use std::net::IpAddr;

/// Tags returned by the guards; let the caller map them to `StepResult`
/// or surface in the test-api-call endpoint response.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum SecurityError {
    #[error("Refusing to call {target_host}: plugin base URL is {expected_host}")]
    CrossHost {
        target_host: String,
        expected_host: String,
    },
    #[error("Target URL has no host component")]
    NoHost,
    #[error("Target URL cannot be parsed: {reason}")]
    InvalidUrl { reason: String },
    #[error("Refusing to call {host} — resolves to loopback/private IP {ip}")]
    PrivateOrLoopback { host: String, ip: IpAddr },
    #[error("Refusing to call {host} — DNS resolution failed: {reason}")]
    ResolutionFailed { host: String, reason: String },
}

/// Asserts the target URL shares its host with the plugin's declared
/// `base_url`. Port differences are allowed (a plugin may be behind a
/// reverse proxy); scheme must match (HTTPS stays HTTPS). Subdomains
/// do NOT count as a match — `atlassian.net` != `evil.atlassian.net`.
pub fn assert_host_matches_base(target: &Url, plugin_base_url: &str) -> Result<(), SecurityError> {
    let base = Url::parse(plugin_base_url).map_err(|e| SecurityError::InvalidUrl {
        reason: format!("plugin base_url invalid: {e}"),
    })?;
    let target_host = target
        .host_str()
        .ok_or(SecurityError::NoHost)?
        .to_ascii_lowercase();
    let base_host = base
        .host_str()
        .ok_or(SecurityError::NoHost)?
        .to_ascii_lowercase();
    if target_host != base_host {
        return Err(SecurityError::CrossHost {
            target_host,
            expected_host: base_host,
        });
    }
    if target.scheme() != base.scheme() {
        return Err(SecurityError::CrossHost {
            target_host: format!("{}://{}", target.scheme(), target_host),
            expected_host: format!("{}://{}", base.scheme(), base_host),
        });
    }
    Ok(())
}

/// Resolves the target host via the OS resolver and rejects any
/// loopback/private/link-local address. Run **after**
/// [`assert_host_matches_base`] (which catches the cheap case) and
/// **before** issuing the real request.
///
/// An early, readable refusal only: the connection itself goes through
/// [`crate::core::safe_http`], whose resolver re-checks and pins the
/// addresses, so a DNS answer that changes after this check is still refused.
pub async fn assert_public_ip(target: &Url) -> Result<(), SecurityError> {
    let refused = is_disallowed_ip;
    let host = target.host_str().ok_or(SecurityError::NoHost)?.to_string();

    // Fast path: the URL already contains an IP literal (`127.0.0.1`,
    // `[::1]`, `169.254.169.254`, …). No DNS needed, and crucially no
    // dependency on the env having IPv6 connectivity — literal `::1`
    // must block even on IPv4-only hosts. `host_str()` includes the
    // `[…]` brackets for IPv6 literals, hence the trim.
    let host_stripped = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host_stripped.parse::<IpAddr>() {
        if refused(&ip) {
            return Err(SecurityError::PrivateOrLoopback { host, ip });
        }
        return Ok(());
    }

    // Hostname: resolve through the OS resolver and check every address.
    let port = target.port_or_known_default().unwrap_or(443);
    let addr_key = (host.clone(), port);
    let lookup = match tokio::net::lookup_host(addr_key).await {
        Ok(iter) => iter,
        Err(e) => {
            return Err(SecurityError::ResolutionFailed {
                host,
                reason: e.to_string(),
            })
        }
    };
    for sock in lookup {
        let ip = sock.ip();
        if refused(&ip) {
            return Err(SecurityError::PrivateOrLoopback { host, ip });
        }
    }
    Ok(())
}

/// Everything [`crate::core::safe_http::is_global`] refuses, including the
/// IPv4-mapped and other embedded-IPv4 forms of a private address.
fn is_disallowed_ip(ip: &IpAddr) -> bool {
    !crate::core::safe_http::is_global(*ip)
}

/// Resolved auth material ready to be attached to a reqwest::RequestBuilder.
/// The `Debug` impl is hand-rolled to redact every field — never derive it.
///
/// Typical flow: `resolve_auth(&plugin.api_spec.auth, &env) -> ResolvedAuth`,
/// then `req.headers(auth.headers()).query(&auth.query_params())`.
pub struct ResolvedAuth {
    /// `Authorization: Bearer <token>` or `Authorization: Basic <base64>`.
    pub bearer: Option<String>,
    /// Headers to attach (e.g. `X-Api-Key: …`, custom OAuth2 extras).
    pub headers: HashMap<String, String>,
    /// Query params to merge (e.g. `apikey=…` for Chartbeat / Google Search).
    pub query: HashMap<String, String>,
}

impl std::fmt::Debug for ResolvedAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bearer_view = self
            .bearer
            .as_deref()
            .map(mask_secret)
            .unwrap_or_else(|| "None".into());
        let header_view: HashMap<_, _> = self
            .headers
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str(),
                    if looks_like_secret_key(k) {
                        mask_secret(v)
                    } else {
                        v.clone()
                    },
                )
            })
            .collect();
        let query_view: HashMap<_, _> = self
            .query
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str(),
                    if looks_like_secret_key(k) {
                        mask_secret(v)
                    } else {
                        v.clone()
                    },
                )
            })
            .collect();
        f.debug_struct("ResolvedAuth")
            .field("bearer", &bearer_view)
            .field("headers", &header_view)
            .field("query", &query_view)
            .finish()
    }
}

/// Heuristic: a header / query key that's likely a secret container.
/// Used ONLY for redaction decisions — false positives are fine (we
/// redact more than strictly needed), false negatives leak tokens.
pub fn looks_like_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("key")
        || k.contains("token")
        || k.contains("secret")
        || k.contains("auth")
        || k == "apikey"
        || k == "api_key"
        || k == "x-api-key"
        || k == "x-cb-ak"          // Chartbeat
        || k == "x-auth-email"     // Cloudflare legacy
        || k == "x-auth-key" // Cloudflare legacy
}

/// Masks a secret to `"***({len} chars)"` — length enough to spot a
/// truncation bug, zero content disclosure. Empty strings surface as
/// `"<empty>"` so we notice when auth resolution silently failed.
pub(crate) fn mask_secret(raw: &str) -> String {
    if raw.is_empty() {
        return "<empty>".into();
    }
    format!("***({} chars)", raw.chars().count())
}

/// Returns `url` as it is sent, with the password of its user info and the
/// value of every query pair whose decoded key matches
/// [`looks_like_secret_key`] replaced by `"***"`. Call this before logging a
/// URL or echoing it back to the frontend. Every other byte is kept as
/// `url` serialised it, never decoded and re-encoded: the by-value scrub
/// registers the forms a secret is sent in, so a form the request never
/// carried (`+` turned into `%2B`, `/` into `%2F`) would slip past it.
pub fn redact_url_query(url: &Url) -> String {
    let mut shown = url.clone();
    if shown.password().is_some() {
        // Fails only for a URL that cannot hold user info, which has none.
        let _ = shown.set_password(Some("***"));
    }
    let Some(query) = shown.query() else {
        return shown.to_string();
    };
    let masked: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((raw_key, _))
                if looks_like_secret_key(&crate::core::secret_scrub::percent_decode(
                    &raw_key.replace('+', " "),
                )) =>
            {
                format!("{raw_key}=***")
            }
            _ => pair.to_string(),
        })
        .collect();
    let text = shown.as_str();
    let end = text.len() - shown.fragment().map_or(0, |fragment| fragment.len() + 1);
    let start = end - query.len();
    format!("{}{}{}", &text[..start], masked.join("&"), &text[end..])
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    // ─── assert_host_matches_base ───────────────────────────────────

    #[test]
    fn host_match_exact_passes() {
        let target = Url::parse("https://api.jira.com/rest/api/3/search").unwrap();
        assert!(assert_host_matches_base(&target, "https://api.jira.com").is_ok());
    }

    #[test]
    fn host_match_different_port_passes() {
        // Same host, different port = still the same plugin (reverse proxies).
        let target = Url::parse("https://api.jira.com:8443/v1").unwrap();
        assert!(assert_host_matches_base(&target, "https://api.jira.com:443").is_ok());
    }

    #[test]
    fn host_match_subdomain_fails() {
        // Regression guard: `evil.atlassian.net` must NOT slip through a
        // plugin declaring `atlassian.net` as its base.
        let target = Url::parse("https://evil.atlassian.net/").unwrap();
        let err = assert_host_matches_base(&target, "https://atlassian.net").unwrap_err();
        assert!(matches!(err, SecurityError::CrossHost { .. }));
    }

    #[test]
    fn host_match_different_host_fails() {
        let target = Url::parse("https://attacker.com/api").unwrap();
        let err = assert_host_matches_base(&target, "https://api.jira.com").unwrap_err();
        match err {
            SecurityError::CrossHost {
                target_host,
                expected_host,
            } => {
                assert_eq!(target_host, "attacker.com");
                assert_eq!(expected_host, "api.jira.com");
            }
            other => panic!("expected CrossHost, got {other:?}"),
        }
    }

    #[test]
    fn host_match_scheme_downgrade_fails() {
        // https → http must fail; otherwise an attacker redirects to
        // plaintext and sniffs the bearer in transit.
        let target = Url::parse("http://api.jira.com/").unwrap();
        let err = assert_host_matches_base(&target, "https://api.jira.com").unwrap_err();
        assert!(matches!(err, SecurityError::CrossHost { .. }));
    }

    #[test]
    fn host_match_case_insensitive() {
        let target = Url::parse("https://API.Jira.com/").unwrap();
        assert!(assert_host_matches_base(&target, "https://api.jira.com").is_ok());
    }

    #[test]
    fn mapped_ipv6_forms_of_private_addresses_are_disallowed() {
        for blocked in [
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(is_disallowed_ip(&ip), "{blocked}");
        }
    }

    // ─── assert_public_ip ───────────────────────────────────────────

    #[tokio::test]
    async fn assert_public_ip_rejects_localhost() {
        let target = Url::parse("https://localhost/").unwrap();
        let err = assert_public_ip(&target).await.unwrap_err();
        assert!(matches!(err, SecurityError::PrivateOrLoopback { .. }));
    }

    #[tokio::test]
    async fn assert_public_ip_rejects_loopback_literal_v4() {
        let target = Url::parse("https://127.0.0.1/").unwrap();
        let err = assert_public_ip(&target).await.unwrap_err();
        assert!(matches!(err, SecurityError::PrivateOrLoopback { .. }));
    }

    #[tokio::test]
    async fn assert_public_ip_rejects_loopback_literal_v6() {
        let target = Url::parse("https://[::1]/").unwrap();
        let err = assert_public_ip(&target).await.unwrap_err();
        assert!(matches!(err, SecurityError::PrivateOrLoopback { .. }));
    }

    #[tokio::test]
    async fn assert_public_ip_rejects_rfc1918() {
        for host in ["10.0.0.1", "172.17.0.1", "192.168.1.1"] {
            let target = Url::parse(&format!("https://{host}/")).unwrap();
            let err = assert_public_ip(&target).await.unwrap_err();
            assert!(
                matches!(err, SecurityError::PrivateOrLoopback { .. }),
                "host {host} should be blocked, got {err:?}",
            );
        }
    }

    #[tokio::test]
    async fn assert_public_ip_rejects_aws_metadata_link_local() {
        // The canonical SSRF target. Blocking 169.254.* stops it.
        let target = Url::parse("https://169.254.169.254/latest/meta-data/").unwrap();
        let err = assert_public_ip(&target).await.unwrap_err();
        assert!(matches!(err, SecurityError::PrivateOrLoopback { .. }));
    }

    #[tokio::test]
    async fn assert_public_ip_rejects_fc00_ula() {
        let target = Url::parse("https://[fc00::1]/").unwrap();
        let err = assert_public_ip(&target).await.unwrap_err();
        assert!(matches!(err, SecurityError::PrivateOrLoopback { .. }));
    }

    // ─── is_disallowed_ip (pure) ────────────────────────────────────

    #[test]
    fn is_disallowed_ip_covers_v4_ranges() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "0.0.0.0",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(is_disallowed_ip(&ip), "expected {blocked} to be disallowed");
        }
    }

    #[test]
    fn is_disallowed_ip_allows_public_v4() {
        for ok in ["1.1.1.1", "8.8.8.8", "140.82.112.4"] {
            let ip: IpAddr = ok.parse().unwrap();
            assert!(!is_disallowed_ip(&ip), "expected {ok} to be allowed");
        }
    }

    // ─── ResolvedAuth Debug redaction ───────────────────────────────

    #[test]
    fn resolved_auth_debug_masks_bearer() {
        let auth = ResolvedAuth {
            bearer: Some("sk-live-verysecret".into()),
            headers: HashMap::new(),
            query: HashMap::new(),
        };
        let dbg = format!("{auth:?}");
        assert!(dbg.contains("***"), "expected *** in {dbg}");
        assert!(!dbg.contains("verysecret"), "bearer leaked in {dbg}");
    }

    #[test]
    fn resolved_auth_debug_masks_apikey_in_query_and_headers() {
        let mut headers = HashMap::new();
        headers.insert("X-Cb-Ak".into(), "chartbeat-secret-key".into());
        headers.insert("User-Agent".into(), "Kronn/0.5.2".into());
        let mut query = HashMap::new();
        query.insert("apikey".into(), "google-secret-api-key".into());
        query.insert("q".into(), "cats".into());
        let auth = ResolvedAuth {
            bearer: None,
            headers,
            query,
        };
        let dbg = format!("{auth:?}");
        assert!(
            !dbg.contains("chartbeat-secret-key"),
            "header secret leaked: {dbg}"
        );
        assert!(
            !dbg.contains("google-secret-api-key"),
            "query secret leaked: {dbg}"
        );
        // Non-secret fields must survive intact to keep debug useful.
        assert!(dbg.contains("Kronn/0.5.2"));
        assert!(dbg.contains("cats"));
    }

    #[test]
    fn mask_secret_counts_unicode_chars_not_bytes() {
        // Regression: `.chars().count()` prevents misleading "32 chars"
        // on a 16-character-but-32-bytes emoji token.
        let raw = "token🔒🔒🔒";
        let masked = mask_secret(raw);
        assert!(masked.contains("(8 chars)"), "got {masked}");
    }

    #[test]
    fn mask_secret_handles_empty_string() {
        // An empty secret usually means resolution silently failed —
        // flag it visibly so we don't send an auth-less request.
        assert_eq!(mask_secret(""), "<empty>");
    }

    // ─── looks_like_secret_key heuristic ────────────────────────────

    #[test]
    fn looks_like_secret_key_catches_common_names() {
        for key in [
            "Authorization",
            "X-Api-Key",
            "api_key",
            "APIKEY",
            "access_token",
            "client_secret",
        ] {
            assert!(
                looks_like_secret_key(key),
                "{key} should look like a secret"
            );
        }
    }

    #[test]
    fn looks_like_secret_key_leaves_benign_keys_alone() {
        for key in ["User-Agent", "Content-Type", "Accept", "q", "limit"] {
            assert!(
                !looks_like_secret_key(key),
                "{key} should be considered benign"
            );
        }
    }

    // ─── redact_url_query ────────────────────────────────────────────

    #[test]
    fn redact_url_query_masks_apikey_preserves_rest() {
        let url = Url::parse(
            "https://api.chartbeat.com/live/toppages/v4?apikey=supersecret&host=news.example&limit=5",
        ).unwrap();
        let redacted = redact_url_query(&url);
        assert!(
            !redacted.contains("supersecret"),
            "apikey leaked: {redacted}"
        );
        assert!(redacted.contains("apikey=***"));
        assert!(redacted.contains("host=news.example"));
        assert!(redacted.contains("limit=5"));
    }

    /// KT-2007 — the query is printed byte for byte as `url` holds it: no
    /// pair is decoded and form-encoded again (`+`, `/`, `=`, `%20` kept).
    #[test]
    fn redact_url_query_prints_the_query_as_sent() {
        for sent in [
            "https://h.example/x?q=AbC+dEf/ghIJ==",
            "https://h.example/x?q=Abc%20def:ghi&b=%2F",
            "https://h.example/x?flag&q=1",
            "https://h.example/x?",
            "https://h.example/x?#frag",
            "https://h.example/x?a=1#frag?b=2",
        ] {
            let url = Url::parse(sent).unwrap();
            assert_eq!(url.as_str(), sent, "the case is written as url sends it");
            assert_eq!(redact_url_query(&url), sent);
        }
    }

    #[test]
    fn redact_url_query_masks_only_the_value_of_a_secret_named_key() {
        let url =
            Url::parse("https://h.example/x?q=AbC+dEf&api%5Fkey=Sec+ret/1&token&x=1#f").unwrap();
        assert_eq!(
            redact_url_query(&url),
            "https://h.example/x?q=AbC+dEf&api%5Fkey=***&token&x=1#f"
        );
    }

    #[test]
    fn redact_url_query_leaves_a_url_without_query_untouched() {
        for sent in ["https://h.example/x#frag", "https://h.example/x#a?b=1"] {
            let url = Url::parse(sent).unwrap();
            assert_eq!(redact_url_query(&url), sent);
        }
    }

    /// The function is the one to call before logging a URL: the password
    /// of its user info is masked, the user name kept.
    #[test]
    fn redact_url_query_masks_the_user_info_password() {
        let url = Url::parse("https://bot:P@ss!word1@h.example/x?token=abc&q=1").unwrap();
        assert_eq!(
            redact_url_query(&url),
            "https://bot:***@h.example/x?token=***&q=1"
        );
        let url = Url::parse("https://bot@h.example/x").unwrap();
        assert_eq!(redact_url_query(&url), "https://bot@h.example/x");
    }

    #[test]
    fn redact_url_query_noop_when_no_query() {
        let url = Url::parse("https://api.cloudflare.com/client/v4/zones").unwrap();
        let redacted = redact_url_query(&url);
        assert_eq!(redacted, "https://api.cloudflare.com/client/v4/zones");
    }
}
