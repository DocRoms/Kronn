//! `StepType::ApiCall` — HTTP executor.
//!
//! Side-effectful counterpart of `api_call_step` (pure extraction). The
//! executor orchestrates:
//!
//! 1. Render query / header / body templates (`{{steps.X.data}}`).
//! 2. Resolve auth from plugin spec + decrypted env → `ResolvedAuth`.
//! 3. Security guards (host match vs plugin base URL, public IP check).
//! 4. Send HTTP request with per-request timeout + retry on 5xx/429.
//! 5. Parse JSON → `apply_extract` → `StepOutcome` with structured
//!    envelope `{data, status, summary}`.
//!
//! Rate limiting + pagination walking land in follow-ups. The single-
//! request path covers the Chartbeat vertical (P1) and feeds real wiremock
//! tests today — it's the minimal fit for the "first vertical" milestone.
//!
//! See `docs/operations/deagent-apicall.md` for scope + decisions.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION},
    Method, StatusCode, Url,
};
use serde_json::Value;

use crate::db::api_call_logs::{self, ApiCallSource, ApiCallStatus, NewApiCallLog};
use crate::models::*;

use super::api_call_binary::{
    binary_summary, read_binary_body, resolve_binary_policy, BinaryPolicy,
};
use super::api_call_security::{
    assert_host_matches_base, assert_public_ip, redact_url_query, ResolvedAuth,
};
use crate::core::safe_http::{self, ClientOptions, Outbound, Redirects, SafeClient, SendError};

type OAuth2Cache =
    std::sync::Arc<tokio::sync::Mutex<HashMap<String, crate::core::oauth2_cache::CachedToken>>>;

/// Logging context plumbed through `execute_api_call_step_with_db` so the
/// audit table (`api_call_logs`) can attribute each call to its source +
/// optional workflow run / disc context. Default = workflow run with no
/// extra IDs.
#[derive(Debug, Clone, Default)]
pub struct ApiCallLogContext {
    pub source: ApiCallLogSource,
    pub run_id: Option<String>,
    pub disc_id: Option<String>,
    pub agent: Option<String>,
    /// The run whose pinned Quick API revision a workflow step loads
    /// (KT-1096). An agent's own call attributed to a run is not pinned.
    pub pinned_run_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ApiCallLogSource {
    #[default]
    Workflow,
    ManualTest,
    AgentBroker,
}

impl ApiCallLogContext {
    pub fn workflow() -> Self {
        Self::default()
    }
    pub fn workflow_for_run(run_id: impl Into<String>) -> Self {
        Self {
            source: ApiCallLogSource::Workflow,
            run_id: Some(run_id.into()),
            ..Self::default()
        }
    }
    /// A step of `run_id` itself: logged for the run, and pinned to it.
    pub fn workflow_step(run_id: impl Into<String>) -> Self {
        let run_id = run_id.into();
        Self {
            source: ApiCallLogSource::Workflow,
            run_id: Some(run_id.clone()),
            pinned_run_id: Some(run_id),
            ..Self::default()
        }
    }
    pub fn manual_test() -> Self {
        Self {
            source: ApiCallLogSource::ManualTest,
            ..Self::default()
        }
    }
    fn to_db_source(&self) -> ApiCallSource {
        match self.source {
            ApiCallLogSource::Workflow => ApiCallSource::Workflow,
            ApiCallLogSource::ManualTest => ApiCallSource::ManualTest,
            ApiCallLogSource::AgentBroker => ApiCallSource::AgentBroker,
        }
    }
}
use super::api_call_step::{apply_extract, ExtractError, ExtractionOutcome};
use super::steps::StepOutcome;
use super::template::TemplateContext;

// ── Defaults — keep in sync with `docs/operations/deagent-apicall.md` ──
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_MAX_RETRIES: u8 = 2;
const RETRY_BACKOFF_INITIAL_MS: u64 = 250;
const RETRY_BACKOFF_MULTIPLIER: u64 = 3;

// ─── Public API ─────────────────────────────────────────────────────────

/// Security policy for an ApiCall step execution. The default (`enforce_*`
/// all true) is what production uses — tests that need to hit a local
/// wiremock server flip `enforce_public_ip` to false. `enforce_host_match`
/// stays on even in tests: the wiremock URL DOES match the plugin base,
/// so that guard is always exercised end-to-end.
#[derive(Debug, Clone, Copy)]
pub struct SecurityPolicy {
    pub enforce_host_match: bool,
    pub enforce_public_ip: bool,
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self {
            enforce_host_match: true,
            enforce_public_ip: true,
        }
    }
}

impl SecurityPolicy {
    /// Production default. Use this from the runner dispatch.
    pub fn production() -> Self {
        Self::default()
    }

    /// The outbound transport policy: public addresses only, except the
    /// test-only loopback allowance.
    pub fn destinations(self) -> safe_http::SafeHttpPolicy {
        #[cfg(any(test, feature = "test-support"))]
        if !self.enforce_public_ip {
            return safe_http::SafeHttpPolicy::PublicOrLoopbackForTests;
        }
        safe_http::SafeHttpPolicy::Public
    }

    /// For integration tests that MUST hit localhost (wiremock). Host-match
    /// guard stays on because the plugin base URL is the same localhost —
    /// so the actual allowlist path still runs.
    #[cfg(any(test, feature = "test-support"))]
    pub fn allow_loopback_for_tests() -> Self {
        Self {
            enforce_host_match: true,
            enforce_public_ip: false,
        }
    }
}

/// Execute an `ApiCall` step against a pre-resolved plugin + decrypted env.
/// The runner wrapper (elsewhere) is responsible for loading those from DB
/// before invoking this function — keeping the core pure-ish (no DB
/// access) makes it trivially testable against wiremock.
pub async fn execute_api_call_step_core(
    step: &WorkflowStep,
    plugin: &McpServer,
    env: &HashMap<String, String>,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
) -> StepOutcome {
    execute_core_gated(step, plugin, env, ctx, policy, None).await
}

/// [`execute_api_call_step_core`] with an access-policy gate checked on
/// every request the call sends.
async fn execute_core_gated(
    step: &WorkflowStep,
    plugin: &McpServer,
    env: &HashMap<String, String>,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    gate: Option<crate::core::api_access::EndpointGate>,
) -> StepOutcome {
    let mut secrets = call_secrets(plugin, env);
    // The inner call adds what it resolves (default headers) to the same set,
    // so errors, the summary and the success output share one complete set.
    let mut outcome =
        execute_core_unscrubbed(step, plugin, env, ctx, policy, &mut secrets, gate).await;
    // The output of a failed step only describes the call: it also loses the
    // path segments of a URL secret (see `diagnostic_secrets`). The data of a
    // successful one keeps them; its summary was scrubbed with them already.
    if outcome.result.status != RunStatus::Success {
        secrets.extend(&url_path_secrets(plugin, env));
    }
    // Every byte the step hands on (success JSON, summary, error) loses the
    // credentials this call resolved, in every wire form.
    outcome.result.output = secrets.scrub(&outcome.result.output);
    outcome
}

inventory::submit! { crate::core::uplink::ApiCallSecrets(written_secrets) }

/// [`call_secrets`] as a text a person writes about the plugin repeats them
/// (its description, a helper message): a URL's user is left out, a word
/// there (`Connects to PostgreSQL as postgres`), its password kept (KT-2343,
/// round-14 review D2). A call's output still loses the user.
fn written_secrets(
    plugin: &McpServer,
    env: &HashMap<String, String>,
) -> crate::core::secret_scrub::SecretSet {
    secrets_of(plugin, env, false)
}

/// Every value this call takes from the env or the credential store is a
/// secret wherever it lands, except the config values that are public (see
/// [`is_public_config`]): masking a base URL would rewrite the links of the
/// data handed to the next steps (`***/browse/EW-1`). The resolved auth adds
/// its wire forms (Basic decoded to its password, bearer and header tokens).
pub fn call_secrets(
    plugin: &McpServer,
    env: &HashMap<String, String>,
) -> crate::core::secret_scrub::SecretSet {
    secrets_of(plugin, env, true)
}

/// [`call_secrets`], a URL's user included when `url_user`.
fn secrets_of(
    plugin: &McpServer,
    env: &HashMap<String, String>,
    url_user: bool,
) -> crate::core::secret_scrub::SecretSet {
    let mut set = crate::core::secret_scrub::SecretSet::new();
    let Some(spec) = plugin.api_spec.as_ref() else {
        return set;
    };
    for value in masked_env_values(plugin, env) {
        set.add(value);
        add_url_parts(&mut set, value, url_user);
    }
    if let ApiAuthKind::Basic {
        user_env,
        password_env,
    } = &spec.auth
    {
        if let (Some(user), Some(password)) = (env.get(user_env), env.get(password_env)) {
            set.add_basic(user, password);
        }
    }
    if let Ok(auth) = resolve_auth(&spec.auth, env) {
        add_resolved_auth(&mut set, &auth);
    }
    for header in &spec.default_headers {
        add_default_header(&mut set, &header.name, &header.value, env);
    }
    set
}

/// A default header sends its value, `${ENV.X}` filled, as a call marks it
/// sensitive (see `apply_default_headers`): every header, in order, a
/// literal one and a name declared twice included. Its value as written
/// adds the credentials it carries by the header's name ([`add_header_literal`]:
/// the whole literal under `Authorization` or `X-Api-Key`, only shaped
/// tokens under `Accept-Encoding`, so ordinary words stay readable). A value
/// with references also adds itself filled and the credentials it carries.
/// A reference the env lacks fails the call, but the value may still be
/// repeated: each referenced value is added, after the header's scheme word
/// (`Basic`, decoded).
///
/// [`add_header_literal`]: crate::core::secret_scrub::add_header_literal
fn add_default_header(
    set: &mut crate::core::secret_scrub::SecretSet,
    name: &str,
    value: &str,
    env: &HashMap<String, String>,
) {
    use crate::core::secret_scrub::{add_credential_value, add_header_literal};
    add_header_literal(set, name, value);
    if crate::core::oauth2_cache::env_ref_keys(value).is_empty() {
        return;
    }
    if let Ok(sent) = crate::core::oauth2_cache::substitute_env_in_string(value, env) {
        add_credential_value(set, &sent);
        return;
    }
    let scheme = value
        .trim()
        .split_once(char::is_whitespace)
        .map(|(word, _)| word)
        .filter(|word| word.chars().all(|c| c.is_ascii_alphabetic()));
    for key in crate::core::oauth2_cache::env_ref_keys(value) {
        if let Some(found) = env.get(&key) {
            add_credential_value(set, found);
            if let Some(scheme) = scheme {
                add_credential_value(set, &format!("{scheme} {found}"));
            }
        }
    }
}

/// The env values of this call that are secrets: all of them, except a
/// diagnostic (`__token_error__` and friends) and public configuration (see
/// [`is_public_config`]).
fn masked_env_values<'a>(plugin: &McpServer, env: &'a HashMap<String, String>) -> Vec<&'a str> {
    let Some(spec) = plugin.api_spec.as_ref() else {
        return Vec::new();
    };
    let trusted = matches!(plugin.source, McpSource::Registry);
    env.iter()
        .filter(|(key, _)| !(key.starts_with("__") && key.ends_with("_error__")))
        .filter(|(key, value)| !is_public_config(spec, trusted, key, value))
        .map(|(_, value)| value.as_str())
        .collect()
}

/// [`call_secrets`] for the text that only describes a call: an HTTP error
/// excerpt, a transport error, the summary line, the logged error and the
/// whole output of a step that failed. It adds [`url_path_secrets`]: a
/// server answering « bad token Bsec^rettoken99 » to a webhook base URL
/// echoes one path segment alone.
///
/// Not for the data a successful call hands to the next step: there a path
/// segment's word (`services`, `customers`) is ordinary data, and masking it
/// would rewrite the payload. A 2xx body that echoes a path token alone is
/// handed on as it is; the remedy is a bare origin in the env value and the
/// path in the endpoint.
pub fn diagnostic_secrets(
    plugin: &McpServer,
    env: &HashMap<String, String>,
) -> crate::core::secret_scrub::SecretSet {
    let mut set = call_secrets(plugin, env);
    set.extend(&url_path_secrets(plugin, env));
    set
}

/// The path segments of every masked env value that is a URL with a path (a
/// webhook URL used as a base URL), serialised as `url` hands them back and
/// decoded, each form only from
/// [`MIN_ANYWHERE_LEN`](crate::core::secret_scrub::MIN_ANYWHERE_LEN) bytes on
/// its own length (`T0001` would mask every such token of an error). A
/// segment holding `;` (matrix parameters, `AbCdEf123456;v=1`) also adds its
/// pieces, each from the same 8 bytes (see
/// [`add_semicolon_pieces`](crate::core::secret_scrub::add_semicolon_pieces)).
fn url_path_secrets(
    plugin: &McpServer,
    env: &HashMap<String, String>,
) -> crate::core::secret_scrub::SecretSet {
    use crate::core::secret_scrub::{add_semicolon_pieces, percent_decode, MIN_ANYWHERE_LEN};
    let mut set = crate::core::secret_scrub::SecretSet::new();
    for value in masked_env_values(plugin, env) {
        let Ok(url) = Url::parse(value.trim()) else {
            continue;
        };
        for segment in url.path_segments().into_iter().flatten() {
            for form in [segment.to_string(), percent_decode(segment)] {
                if form.len() >= MIN_ANYWHERE_LEN {
                    set.add(&form);
                }
            }
            add_semicolon_pieces(&mut set, segment, MIN_ANYWHERE_LEN);
        }
    }
    set
}

/// A masked value that parses as a URL (`http:user:SECRET@host`,
/// `http:host?token=SECRET`) is rewritten by the URL normalisation in the
/// request line the summary prints (`http://host/?token=SECRET`), so the raw
/// text no longer matches: its user info, query, fragment and normalised form
/// are secrets too. `url` hands those parts back serialised (a `^` or `:` in
/// a password comes back escaped): each is added decoded as well, the value a
/// server would echo, and so is each query pair's value, a server echoing one
/// token rather than the whole query: form-decoded (`query_pairs()`, a `+`
/// read as a space), as written in the query (`AbC+dEf/ghIJ==`) and
/// percent-decoded; a pair with no `=` is a value whole (`?a=1&SecretToken`),
/// also form-decoded (`?AbC+dEf/ghIJkl` read as `AbC dEf/ghIJkl`), and a
/// value holding `;` adds its pieces (`AbC+dEf/ghIJ==;v=1`, and the value of
/// a later `key=value` piece, `v=1;token=…`). Every part but the password,
/// raw or decoded (the whole query, the fragment, the user name, a pair value
/// or piece), is added only from
/// [`MIN_ANYWHERE_LEN`](crate::core::secret_scrub::MIN_ANYWHERE_LEN) bytes on
/// its own length (`?ok`, `#id`, `%7B%7D` decoded to `{}`, `v=1`, a user name
/// `user`: masked as whole tokens they would break the JSON handed to the
/// next step); the password is a credential whatever its length. The whole
/// URL value is still registered, so the request line hides it. The path
/// segments are left to [`diagnostic_secrets`]. The user name only when
/// `user` (see [`written_secrets`]).
///
/// Limits: a part is split on `/`, `&`, `=` and `;` only, so a token glued
/// to other text by any other character (`,`, `|`, `:`) is masked only with
/// that text; a part under 8 bytes is not masked alone (the password
/// excepted); and a non-secret query value of 8 bytes or more
/// (`?mode=production&token=…`) is masked in the data handed on too, since a
/// value cannot tell which pair is the credential: keep a bare origin in the
/// env value and the parameters in the endpoint.
fn add_url_parts(set: &mut crate::core::secret_scrub::SecretSet, value: &str, user: bool) {
    use crate::core::secret_scrub::{
        add_semicolon_pieces, bare_query_tokens, literal_query_values, percent_decode,
        MIN_ANYWHERE_LEN,
    };
    let Ok(url) = Url::parse(value.trim()) else {
        return;
    };
    if let Some(password) = url.password() {
        set.add(password);
        set.add(&percent_decode(password));
    }
    // A short user name (`user`) masked as a whole token would rewrite every
    // `"user"` key of the JSON handed on: each form is gated on its own length.
    for form in [url.username().to_string(), percent_decode(url.username())] {
        if user && form.len() >= MIN_ANYWHERE_LEN {
            set.add(&form);
        }
    }
    // A short whole query or fragment (`?ok`, `#id`) masked as a whole token
    // would rewrite every `"id"` key handed on: each form on its own length.
    for part in [url.query(), url.fragment()].into_iter().flatten() {
        for form in [part.to_string(), percent_decode(part)] {
            if form.len() >= MIN_ANYWHERE_LEN {
                set.add(&form);
            }
        }
    }
    for token in bare_query_tokens(&url) {
        if token.len() >= MIN_ANYWHERE_LEN {
            set.add(&token);
        }
    }
    for (_, pair_value) in url.query_pairs() {
        if pair_value.len() >= MIN_ANYWHERE_LEN {
            set.add(&pair_value);
        }
        add_semicolon_pieces(set, &pair_value, MIN_ANYWHERE_LEN);
    }
    for literal in literal_query_values(&url) {
        for value in [literal.to_string(), percent_decode(literal)] {
            if value.len() >= MIN_ANYWHERE_LEN {
                set.add(&value);
            }
        }
        add_semicolon_pieces(set, literal, MIN_ANYWHERE_LEN);
    }
    if url.has_host() {
        set.add(url.as_str().trim_end_matches('/'));
        // `build_url` calls `query_pairs_mut()`, which gives a URL with a
        // fragment and no query an empty one: `https://h/v1#id` is sent and
        // printed `https://h/v1?#id/items`. Registered in that form too, so
        // the request line hides the whole value even when its fragment is
        // too short to be masked alone.
        let mut built = url.clone();
        built.query_pairs_mut();
        set.add(built.as_str().trim_end_matches('/'));
    }
}

/// Whether an env value is public configuration rather than a credential.
/// Everything is masked by default; a value is public only if
///
/// 1. it is declared `public` in `api_spec.config_keys` AND the server is a
///    trusted registry one (`McpSource::Registry`): a bundle, a custom API or
///    any other editable definition cannot grant it. Every declared value is
///    checked: no [`has_credential_marker`] text (user info, query, fragment,
///    `;param`, backslash, whitespace, encoded forms, non-ASCII), and a value
///    holding `:` or `/` must pass the full raw URL check; or
/// 2. it is the plugin's base URL (`{KEY}` in `base_url`) and a bare origin:
///    http(s) scheme + host[+port] with an empty or `/` path, no user info,
///    query or fragment. A path may hold a secret (a webhook URL), so no name
///    heuristic ever makes a URL public.
///
/// An auth key (including a `CliToken` fallback key) is never public.
fn is_public_config(spec: &ApiSpec, trusted: bool, key: &str, value: &str) -> bool {
    if auth_env_keys(&spec.auth).contains(&key) {
        return false;
    }
    let declared = trusted
        && spec
            .config_keys
            .iter()
            .any(|config| config.env_key == key && config.public);
    if declared {
        return config_value_is_clean(value);
    }
    spec.base_url.contains(&format!("{{{key}}}")) && is_credential_free_url(value, false)
}

/// Whether a declared configuration value carries no credential: the check a
/// public key's value passes before it is shown unmasked, and before an export
/// treats it as plain (KT-1331). A declared value is never taken on trust: no
/// credential marker, ever, and anything that can parse as a URL (a `:` or `/`)
/// goes through the full raw URL check. Only a plain token (host, workspace
/// id) is taken as is.
pub fn config_value_is_clean(value: &str) -> bool {
    if has_credential_marker(value) {
        return false;
    }
    !value.contains([':', '/']) || is_credential_free_url(value, true)
}

/// Text that can carry or hide a credential in a URL-ish value, whatever the
/// shape: user info (`@`, `%40`), query (`?`, `%3f`), fragment (`#`, `%23`),
/// `;param`, a backslash, a percent-encoded `.`, whitespace or control
/// characters (the URL parser strips tabs and newlines), and any non-ASCII
/// character (zero-width, soft hyphen, U+2215, U+3002 fold into the host or a
/// separator once IDNA has run).
fn has_credential_marker(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    !value.is_ascii()
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
        || value.contains([';', '\\', '?', '#', '@'])
        || ["%2e", "%3f", "%23", "%3b", "%5c", "%40"]
            .iter()
            .any(|marker| lower.contains(marker))
}

/// An http(s) URL decided on its RAW text, never on a parsed form:
/// `Url::parse` resolves `..` and `%2e%2e`, which would turn
/// `https://host/SECRET/..` into a bare origin. After the authority there must
/// be nothing or exactly `/` (with `allow_path` false), or a path with no `.`
/// / `..` segment. The authority is ASCII host characters only (letters,
/// digits, `.`, `-`, `_`, and `:`/`[`/`]` for a port or IPv6 literal). Never
/// accepted: any [`has_credential_marker`] text.
fn is_credential_free_url(value: &str, allow_path: bool) -> bool {
    let value = value.trim();
    if has_credential_marker(value) {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    if authority.is_empty()
        || !authority
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
    {
        return false;
    }
    let path_ok = if allow_path {
        !path.split('/').any(|segment| matches!(segment, "." | ".."))
    } else {
        matches!(path, "" | "/")
    };
    path_ok && Url::parse(value).is_ok_and(|url| url.host_str().is_some())
}

/// The env keys that hold the credential of this auth kind.
fn auth_env_keys(auth: &ApiAuthKind) -> Vec<&str> {
    match auth {
        ApiAuthKind::Basic {
            user_env,
            password_env,
        } => vec![user_env.as_str(), password_env.as_str()],
        ApiAuthKind::ApiKeyQuery { env_key, .. }
        | ApiAuthKind::ApiKeyHeader { env_key, .. }
        | ApiAuthKind::Bearer { env_key }
        | ApiAuthKind::BasicApiKey { env_key } => vec![env_key.as_str()],
        ApiAuthKind::OAuth2ClientCredentials {
            client_id_env,
            client_secret_env,
            ..
        } => vec![client_id_env.as_str(), client_secret_env.as_str()],
        ApiAuthKind::TokenExchange { creds_env_keys, .. } => {
            creds_env_keys.iter().map(String::as_str).collect()
        }
        ApiAuthKind::CliToken {
            fallback_env_key, ..
        } => fallback_env_key.as_deref().into_iter().collect(),
        ApiAuthKind::None => Vec::new(),
    }
}

fn add_resolved_auth(set: &mut crate::core::secret_scrub::SecretSet, auth: &ResolvedAuth) {
    if let Some(bearer) = &auth.bearer {
        set.add(bearer);
    }
    for value in auth.headers.values().chain(auth.query.values()) {
        crate::core::secret_scrub::add_credential_value(set, value);
    }
}

async fn execute_core_unscrubbed(
    step: &WorkflowStep,
    plugin: &McpServer,
    env: &HashMap<String, String>,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    secrets: &mut crate::core::secret_scrub::SecretSet,
    gate: Option<crate::core::api_access::EndpointGate>,
) -> StepOutcome {
    let start = Instant::now();

    // Validate declared fields.
    let Some(spec) = plugin.api_spec.as_ref() else {
        return fail(
            step,
            start,
            "Plugin has no `api_spec` — not an API plugin".into(),
        );
    };
    let Some(endpoint_path) = step.api_endpoint_path.as_ref() else {
        return fail(
            step,
            start,
            "ApiCall step missing `api_endpoint_path`".into(),
        );
    };

    let binary = match resolve_binary_policy(step) {
        Ok(policy) => policy,
        Err(msg) => return fail(step, start, msg),
    };

    // Resolve auth first — even if a subsequent step fails, surfacing an
    // auth error now is far more actionable than an opaque 401 later.
    let mut auth = match resolve_auth(&spec.auth, env) {
        Ok(a) => a,
        Err(msg) => return fail(step, start, msg),
    };

    // Render parameter templates. 0.8.6 — both `{{var}}` (workflow
    // template) AND `${ENV.X}` (plugin env) substitution happen here
    // so plugin specs can declare path/query/headers using either
    // family. `${ENV.X}` is resolved AFTER `{{var}}` so a `{{steps.X}}`
    // value that itself contains `${ENV.X}` gets both expansions.
    let query = match render_map(&step.api_query, ctx).and_then(|m| substitute_env_in_map(m, env)) {
        Ok(q) => q,
        Err(e) => return fail(step, start, format!("Template render error (query): {e}")),
    };
    let extra_headers =
        match render_map(&step.api_headers, ctx).and_then(|m| substitute_env_in_map(m, env)) {
            Ok(h) => h,
            Err(e) => return fail(step, start, format!("Template render error (headers): {e}")),
        };
    if let Err(msg) = apply_default_headers(&mut auth, &spec.default_headers, &extra_headers, env) {
        return fail(step, start, msg);
    }
    let body = match render_body(&step.api_body, ctx).and_then(|b| match b {
        None => Ok(None),
        Some(v) => substitute_env_in_value(&v, env).map(Some),
    }) {
        Ok(b) => b,
        Err(e) => return fail(step, start, format!("Template render error (body): {e}")),
    };

    // 0.8.5 — render `{{var}}` template vars in the endpoint path FIRST.
    // Pre-fix the endpoint only honoured the single-brace `{key}` form
    // (resolved against `step.api_path_params`), masking and restoring
    // any `{{...}}` runs verbatim. That left users who wrote
    // `/rest/api/3/issue/{{issue_key}}` directly (the natural shape
    // suggested by the AI helper) with a URL-encoded literal
    // `%7B%7Bissue_key%7D%7D` and a confusing Jira 404. The wizard's
    // helper had no way to know users had to detour through
    // `api_path_params` — caught during EW-7247 AutoPilot dogfooding.
    //
    // Render order matters: `ctx.render()` runs first so `{{issue_key}}`
    // becomes `EW-7247`, THEN `resolve_path_params` does its
    // percent-encoded `{key}` pass on the result. `{{var}}` values land
    // unescaped — workflow-step values are typically URL-safe (issue
    // keys, project slugs, etc.); if you need percent-encoding, use the
    // explicit `{key}` + `path_params` form which encodes per RFC 3986.
    let resolved_path = match render_endpoint(endpoint_path, step, env, ctx) {
        Ok(p) => p,
        Err(e) => return fail(step, start, e),
    };

    // Resolve `{ENV_KEY}` placeholders in `base_url` against the
    // decrypted plugin env. Used by Jira (`{{config.JIRA_BASE_URL}}` →
    // `https://acme.atlassian.net`) and Adobe Analytics
    // (`{ADOBE_COMPANY_ID}`). Plugins with a fixed base URL
    // (Chartbeat, GitHub) come out unchanged. The same routine is also
    // used by `mcp_scanner::build_api_context_block` so the agent's
    // prompt and the actual request stay in sync.
    let resolved_base_url = interpolate_env(&spec.base_url, env);
    if resolved_base_url.contains("<NOT_CONFIGURED:") {
        return fail(
            step,
            start,
            format!(
                "Plugin base URL has unresolved env placeholder(s): `{resolved_base_url}`. \
                 Open Settings → APIs and fill in every required config key for this plugin."
            ),
        );
    }

    // Build final URL: base_url interpolated, endpoint path from step
    // (after path-param substitution), query = auth.query ∪ rendered
    // query.
    let full_url = match build_url(&resolved_base_url, &resolved_path, &auth.query, &query) {
        Ok(u) => u,
        Err(msg) => return fail(step, start, msg),
    };

    // Security gates (policy-configurable so integration tests can hit
    // wiremock on localhost; production always runs both checks).
    if policy.enforce_host_match {
        if let Err(e) = assert_host_matches_base(&full_url, &resolved_base_url) {
            return fail(step, start, format!("Security: {e}"));
        }
    }
    if policy.enforce_public_ip {
        if let Err(e) = assert_public_ip(&full_url).await {
            return fail(step, start, format!("Security: {e}"));
        }
    }

    // Method: step override > spec endpoint default > GET. Invalid method
    // strings fail the step loudly (pre-fix they silently became GET).
    let method = match resolve_method(&step.api_method, endpoint_path, spec) {
        Ok(m) => m,
        Err(e) => return fail(step, start, e),
    };

    // Fire with retry, walking pagination if the spec requests it. The
    // walker handles its own rate-limit (one slot per HTTP page), retries,
    // and accumulates the paginated array under its detected key so the
    // caller's `api_extract` JSONPath stays the same — no need to know
    // whether the underlying call walked 1 or 50 pages.
    let timeout = Duration::from_millis(step.api_timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let max_retries = step.api_max_retries.unwrap_or(DEFAULT_MAX_RETRIES);
    let plugin_slug = step.api_plugin_slug.as_deref().unwrap_or("");
    let config_id = step.api_config_id.as_deref().unwrap_or("");
    let pagination = step.api_pagination.clone().unwrap_or(PaginationSpec::None);
    // Set by the walk below (Ok arm); the Err arm returns, so it's always
    // definitely-assigned before use — avoids a dead initial store.
    let pagination_truncated: bool;
    let empty_response_status: Option<u16>;

    // 0.8.2 — explicit User-Agent: GitHub refuses requests without one.
    let client = match safe_http::client(
        policy.destinations(),
        ClientOptions::new(Redirects::Manual)
            .timeout(timeout)
            .user_agent(concat!("Kronn/", env!("CARGO_PKG_VERSION"))),
    ) {
        Ok(client) => client,
        Err(e) => return fail(step, start, e),
    };
    // Default headers rendered into `auth` may hold more credentials.
    add_resolved_auth(secrets, &auth);
    // Error excerpts, transport errors and the summary only describe the
    // call: they also lose the path segments of a URL secret.
    let mut diagnostics = secrets.clone();
    diagnostics.extend(&url_path_secrets(plugin, env));
    let transport = ApiTransport {
        client,
        gate,
        secrets: diagnostics.clone(),
        pinned_base: if policy.enforce_host_match {
            Url::parse(&resolved_base_url).ok()
        } else {
            None
        },
    };
    let response = match walk_pages(
        method.clone(),
        full_url.clone(),
        &auth,
        &extra_headers,
        body.as_ref(),
        &query,
        max_retries,
        &pagination,
        plugin_slug,
        config_id,
        binary.as_ref(),
        &transport,
    )
    .await
    {
        Ok((v, was_truncated, empty_status)) => {
            pagination_truncated = was_truncated;
            empty_response_status = empty_status;
            v
        }
        Err(msg) => return fail(step, start, msg),
    };

    // Apply extract (or pass through if no spec given).
    let extract_out = match step.api_extract.as_ref() {
        Some(spec) => match apply_extract(spec, &response) {
            Ok(out) => out,
            Err(ExtractError::InvalidPath { path, reason }) => {
                return fail(step, start, format!("Invalid JSONPath `{path}`: {reason}"));
            }
        },
        None => ExtractionOutcome {
            value: response.clone(),
            is_empty: false,
        },
    };

    // Build structured envelope so downstream agents / batch steps can
    // consume `steps.X.data`. `fail_on_empty` flips NO_RESULTS — matches
    // the existing `StepConditionRule` routing (Skip/Stop/Goto).
    let fail_on_empty = step.api_extract.as_ref().is_some_and(|s| s.fail_on_empty);
    let status_str = if extract_out.is_empty && fail_on_empty {
        "NO_RESULTS"
    } else {
        "OK"
    };
    let summary = match empty_response_status {
        Some(status) => format!(
            "{} {} → HTTP {status} (empty response)",
            method,
            redact_url_query(&full_url)
        ),
        // An extracted `data_uri` is a scalar: the generic summary would copy
        // the whole payload into the one-line summary.
        None => match binary.as_ref().and_then(|_| binary_summary(&response)) {
            Some(detail) => format!("{method} {} → {detail}", redact_url_query(&full_url)),
            None => summarize(&extract_out.value, &full_url, method.as_str()),
        },
    };
    // Scrubbed before it joins the data, which keeps its path-segment words.
    let summary = diagnostics.scrub(&summary);

    // 0.8.5 — emit the canonical Kronn step-output envelope (markers +
    // signal) via `format_step_output`. Pre-fix this site emitted a
    // bare JSON line + a single signal — extractable, but inconsistent
    // with the Agent/Exec shape and a recurring source of confusion
    // when wiring up cross-step references. Cf.
    // [[project_step_output_homogenisation_0_9_0]] (now shipped in
    // 0.8.5) and `workflows/step_output_format.rs`.
    let signal = if extract_out.is_empty && fail_on_empty {
        "NO_RESULTS"
    } else {
        "OK"
    };
    // 2026-06-11 — append PAGINATION_TRUNCATED when the walk hit max_pages
    // with more pages remaining, so a workflow can branch (re-run with a
    // tighter filter, alert, etc.) instead of trusting a silently-partial
    // result. Status stays OK/NO_RESULTS — truncation is informational.
    let mut signals: Vec<&str> = vec![signal];
    let empty_http_signal = empty_response_status.map(|status| format!("http_{status}"));
    if let Some(signal) = empty_http_signal.as_deref() {
        signals.push(signal);
    }
    if pagination_truncated {
        signals.push("PAGINATION_TRUNCATED");
    }
    let output = super::step_output_format::format_step_output(
        extract_out.value.clone(),
        status_str,
        &summary,
        None,
        &signals,
    );
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(|a| match a {
        ConditionAction::Stop => "Stop".to_string(),
        ConditionAction::Skip => "Skip".to_string(),
        ConditionAction::Goto { step_name, .. } => format!("Goto:{}", step_name),
    });

    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Success,
            output,
            tokens_used: Some(0),
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: None,
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: None,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

/// The endpoint path as the request sends it: `{{var}}` rendered, `${ENV.X}`
/// substituted, `{key}` path params encoded. The access gate decides on this
/// same path, so the two can never disagree.
fn render_endpoint(
    endpoint_path: &str,
    step: &WorkflowStep,
    env: &HashMap<String, String>,
    ctx: &TemplateContext,
) -> Result<String, String> {
    let templated_endpoint = match ctx.render_strict(endpoint_path) {
        Ok(s) => s,
        Err(e) => return Err(format!("Endpoint template render error: {e}")),
    };
    // 0.8.6 — also substitute `${ENV.X}` placeholders so plugin specs
    // can reference encrypted config values directly in the endpoint
    // path (e.g. Didomi's `/consents/users/${ENV.ORGANIZATION_ID}`)
    // without forcing the agent to know the value. The agent calls
    // the path as-declared, Kronn injects. Same pattern in query +
    // headers + body below. Missing env var surfaces a clean error
    // naming the missing key (no silent `undefined` strings hitting
    // the vendor API — caught 2026-05-20 on Didomi 403 "organization
    // undefined").
    let templated_endpoint =
        match crate::core::oauth2_cache::substitute_env_in_string(&templated_endpoint, env) {
            Ok(s) => s,
            Err(e) => return Err(format!("Endpoint env-substitution error: {e}")),
        };
    // Substitute `{key}` path-segment params (e.g. /repos/{owner}/{repo}).
    // Values are rendered through TemplateContext FIRST so a previous
    // step's output can drive a segment (`{owner}` = `{{steps.X.data}}`).
    // The resolver validates the declared and supplied keys in both
    // directions before any HTTP request, so a typo or missing segment
    // produces an actionable local error instead of an opaque vendor 404.
    resolve_path_params(&templated_endpoint, &step.api_path_params, ctx)
        .map_err(|e| format!("Path param render error: {e}"))
}

/// The path of the plugin's base URL, without its trailing slash.
pub fn base_path(spec: &ApiSpec, env: &HashMap<String, String>) -> Result<String, String> {
    let base = interpolate_env(&spec.base_url, env);
    Url::parse(base.trim_end_matches('/'))
        .map(|u| u.path().trim_end_matches('/').to_string())
        .map_err(|e| format!("URL parse error: {e}"))
}

/// The method and the path relative to the plugin's base URL that this step
/// would send, computed without any network access (KT-1026 access gate).
pub fn request_target(
    step: &WorkflowStep,
    spec: &ApiSpec,
    env: &HashMap<String, String>,
    ctx: &TemplateContext,
) -> Result<crate::core::api_access::Target, String> {
    let Some(endpoint_path) = step.api_endpoint_path.as_ref() else {
        return Err("ApiCall step missing `api_endpoint_path`".into());
    };
    let resolved_path = render_endpoint(endpoint_path, step, env, ctx)?;
    let base = interpolate_env(&spec.base_url, env);
    let url = build_url(&base, &resolved_path, &HashMap::new(), &HashMap::new())?;
    let base_path = base_path(spec, env)?;
    // A path that climbs out of the base URL's path is no endpoint of it.
    let path = match url.path().strip_prefix(base_path.as_str()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.to_string(),
        _ => {
            return Err(format!(
                "Access policy: `{endpoint_path}` leaves the plugin's base URL, call refused."
            ))
        }
    };
    let method = resolve_method(&step.api_method, endpoint_path, spec)?;
    Ok(crate::core::api_access::Target {
        method: method.as_str().to_string(),
        path,
    })
}

/// Runner dispatch helper — loads the plugin + decrypted env from the
/// database based on the step's `api_plugin_slug` / `api_config_id`, then
/// forwards to [`execute_api_call_step_core`] under production security.
///
/// Callers are the workflow runner (`StepType::ApiCall` arm) and the
/// `/api/workflow-steps/test-api-call` endpoint — they both need the
/// same DB plumbing but pass different policies. The `test-api-call`
/// endpoint uses [`SecurityPolicy::production`] too: a misconfigured
/// URL that hits localhost MUST fail in the wizard too, otherwise
/// users happily test a workflow that'll then refuse to run.
pub async fn execute_api_call_step_with_db(
    step: &WorkflowStep,
    project_id: Option<&str>,
    state: &crate::AppState,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    caller: &crate::core::api_access::ApiCaller,
) -> StepOutcome {
    // 0.8.6 (#59) — default entry point logs as a workflow call. For
    // wizard "Test the call" + standalone Quick API runs, callers use
    // `execute_api_call_step_with_db_as` with a different source.
    execute_api_call_step_with_db_as(
        step,
        project_id,
        state,
        ctx,
        policy,
        ApiCallLogContext::workflow(),
        caller,
    )
    .await
}

/// Execute a plugin-readiness probe against the exact configured server/env,
/// without requiring a project link and without persisting a response excerpt.
/// Dynamic OAuth/token-exchange/CLI credentials follow the production path.
pub async fn execute_api_call_probe(
    step: &WorkflowStep,
    plugin: &McpServer,
    config_id: &str,
    env: &HashMap<String, String>,
    state: &crate::AppState,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
) -> StepOutcome {
    let mut outcome = execute_with_token_refresh(
        step,
        plugin,
        config_id,
        &state.oauth2_cache,
        env.clone(),
        ctx,
        policy,
        None,
    )
    .await;
    // The probe parses its raw failure text: it records the connection's
    // auth state (a "Test" that gets a 401 flags it) without annotating.
    let secrets = diagnostic_secrets(plugin, env);
    super::api_auth_failure::track_outcome(state, plugin, config_id, &mut outcome, &secrets, false)
        .await;
    outcome
}

/// Same as [`execute_api_call_step_with_db`] but lets the caller stamp a
/// source on the audit-log row + propagate optional run_id / disc_id /
/// agent context. The outcome is identical; only the log row metadata
/// differs.
///
/// Sources:
/// - `Workflow` (default) — called from the workflow runner / batch fan-out.
/// - `ManualTest` — called from `/api/workflow-steps/test-api-call` (wizard)
///   AND `/api/quick-apis/:id/run` (standalone Quick API execution).
/// - `AgentBroker` — called from `/api/agent-api/call` (the MCP `api_call`
///   tool that agents invoke directly). Currently logs from the broker
///   route itself, NOT via this path — left here for future unification.
pub async fn execute_api_call_step_with_db_as(
    step: &WorkflowStep,
    project_id: Option<&str>,
    state: &crate::AppState,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    log_ctx: ApiCallLogContext,
    caller: &crate::core::api_access::ApiCaller,
) -> StepOutcome {
    let outcome = execute_api_call_step_with_db_inner(
        step,
        project_id,
        state,
        ctx,
        policy,
        log_ctx.pinned_run_id.as_deref(),
        caller,
    )
    .await;
    record_api_call_log(state, step, project_id, &outcome, &log_ctx).await;
    outcome
}

async fn execute_api_call_step_with_db_inner(
    step: &WorkflowStep,
    project_id: Option<&str>,
    state: &crate::AppState,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    pinned_run_id: Option<&str>,
    caller: &crate::core::api_access::ApiCaller,
) -> StepOutcome {
    let start = Instant::now();
    let (step_owned, plugin, env) =
        match load_broker_target(step, project_id, state, pinned_run_id).await {
            Ok(target) => target,
            Err(msg) => return fail(step, start, msg),
        };
    let step = &step_owned;

    // Before token minting: a refused call sends nothing anywhere.
    let gate = match crate::core::api_access::enforce(state, &plugin, step, &env, ctx, caller).await
    {
        Ok(gate) => gate,
        Err(refusal) => {
            return fail(
                step,
                start,
                diagnostic_secrets(&plugin, &env).scrub(&refusal),
            )
        }
    };

    let config_id = step.api_config_id.clone().unwrap_or_default();
    let secrets = diagnostic_secrets(&plugin, &env);
    let mut outcome = execute_with_token_refresh(
        step,
        &plugin,
        &config_id,
        &state.oauth2_cache,
        env,
        ctx,
        policy,
        gate,
    )
    .await;
    // KT-1524 — flag / unflag the connection, and say which one refused.
    super::api_auth_failure::track_outcome(
        state,
        &plugin,
        &config_id,
        &mut outcome,
        &secrets,
        true,
    )
    .await;
    outcome
}

/// Mint (or fetch the cached) dynamic credential, run the call, and, when the
/// API answers 401 to a cached OAuth2 / token-exchange bearer, drop that entry,
/// mint once more and send the call once more. A token without `expires_in`
/// is cached for a guessed hour, so a provider that issued a shorter one
/// refuses it long before the cache lets go of it; the 401 is the only signal.
/// A second 401 is the answer: the credentials themselves are refused.
#[allow(clippy::too_many_arguments)]
async fn execute_with_token_refresh(
    step: &WorkflowStep,
    plugin: &McpServer,
    config_id: &str,
    cache: &OAuth2Cache,
    mut env: HashMap<String, String>,
    ctx: &TemplateContext,
    policy: SecurityPolicy,
    gate: Option<crate::core::api_access::EndpointGate>,
) -> StepOutcome {
    resolve_dynamic_auth(plugin, config_id, cache, &mut env, policy).await;
    let outcome = execute_core_gated(step, plugin, &env, ctx, policy, gate.clone()).await;
    let rejected = env.remove("__access_token__");
    let refused = outcome.result.status == RunStatus::Failed
        && extract_http_status_from_output(&outcome.result.output) == Some(401);
    let Some(rejected) = rejected.filter(|_| uses_cached_token(plugin) && refused) else {
        return outcome;
    };
    crate::core::oauth2_cache::invalidate_token(cache, config_id, &rejected).await;
    resolve_dynamic_auth(plugin, config_id, cache, &mut env, policy).await;
    execute_core_gated(step, plugin, &env, ctx, policy, gate).await
}

/// Whether the plugin's bearer comes from the OAuth2 / token-exchange cache,
/// the only credentials a 401 can be cured by minting again.
fn uses_cached_token(plugin: &McpServer) -> bool {
    plugin.api_spec.as_ref().is_some_and(|spec| {
        matches!(
            spec.auth,
            ApiAuthKind::OAuth2ClientCredentials { .. } | ApiAuthKind::TokenExchange { .. }
        )
    })
}

/// Same rule as [`quick_prompt_for`] for a Quick API.
pub fn quick_api_for(
    conn: &rusqlite::Connection,
    run_id: Option<&str>,
    id: &str,
) -> anyhow::Result<std::result::Result<Option<QuickApi>, String>> {
    crate::db::workflow_run_pins::pinned_or_live(
        conn,
        run_id,
        crate::db::workflow_run_pins::QUICK_API,
        "Quick API",
        id,
        crate::db::quick_apis::get_quick_api,
    )
}

/// Tag pour le diagnostic d'erreur — quel step type a déclenché l'hydratation.
fn step_kind_label(step: &WorkflowStep) -> &'static str {
    match step.step_type {
        crate::models::StepType::BatchApiCall => "BatchApiCall",
        crate::models::StepType::ApiCall => "ApiCall",
        _ => "ApiCall-like",
    }
}

/// Si `step.quick_api_id` est set, charge le QuickApi correspondant et applique
/// l'override per-field (step wins). Mutate `step` in place.
///
/// Retourne `Err(message)` si :
///   - Le QuickApi référencé est introuvable
///   - L'accès DB échoue
///
/// No-op si `quick_api_id` est `None`.
/// `run_id` is the workflow run executing the step: a pinned run gets its
/// pinned revision (KT-1096).
pub async fn hydrate_step_from_quick_api(
    step: &mut WorkflowStep,
    db: &crate::db::Database,
    run_id: Option<&str>,
) -> Result<(), String> {
    let qa_id = match step.quick_api_id.clone() {
        Some(id) => id,
        None => return Ok(()),
    };
    let kind = step_kind_label(step);

    let qa_lookup = qa_id.clone();
    let pinned_run = run_id.map(str::to_string);
    let qa = match db
        .with_read_conn(move |conn| {
            let api = match quick_api_for(conn, pinned_run.as_deref(), &qa_lookup)? {
                Ok(api) => api,
                Err(reason) => return Ok(Err(reason)),
            };
            if let Some(api) = &api {
                crate::core::repository_resources::ensure_quick_api_execution_approved(conn, api)
                    .map_err(anyhow::Error::msg)?;
            }
            Ok(Ok(api))
        })
        .await
    {
        Ok(Err(reason)) => return Err(reason),
        Ok(Ok(Some(q))) => q,
        Ok(Ok(None)) => {
            return Err(format!(
                "{} step references QuickApi `{}` which does not exist.",
                kind, qa_id
            ));
        }
        Err(e) => return Err(format!("QuickApi preflight failed: {}", e)),
    };

    // Per-field override : la valeur du step gagne si présente, sinon fallback
    // sur la valeur du QuickApi. Aligne batch + single sur la même règle.
    if step.api_plugin_slug.is_none() {
        step.api_plugin_slug = Some(qa.api_plugin_slug);
    }
    if step.api_config_id.is_none() {
        step.api_config_id = Some(qa.api_config_id);
    }
    if step.api_endpoint_path.is_none() {
        step.api_endpoint_path = Some(qa.api_endpoint_path);
    }
    if step.api_method.is_none() {
        step.api_method = qa.api_method;
    }
    if step.api_query.is_none() {
        step.api_query = qa.api_query;
    }
    if step.api_path_params.is_none() {
        step.api_path_params = qa.api_path_params;
    }
    if step.api_headers.is_none() {
        step.api_headers = qa.api_headers;
    }
    if step.api_body.is_none() {
        step.api_body = qa.api_body;
    }
    if step.api_extract.is_none() {
        step.api_extract = qa.api_extract;
    }
    if step.api_pagination.is_none() {
        step.api_pagination = qa.api_pagination;
    }
    if step.api_timeout_ms.is_none() {
        step.api_timeout_ms = qa.api_timeout_ms;
    }
    if step.api_max_retries.is_none() {
        step.api_max_retries = qa.api_max_retries;
    }
    Ok(())
}

/// The step hydrated from its Quick API, its plugin and its decrypted env:
/// what every broker call sends from. Dynamic credentials are not minted yet,
/// so an access decision can run before any token exists.
async fn load_broker_target(
    step: &WorkflowStep,
    project_id: Option<&str>,
    state: &crate::AppState,
    pinned_run_id: Option<&str>,
) -> Result<(WorkflowStep, McpServer, HashMap<String, String>), String> {
    // 0.7+ — référence optionnelle vers un QuickApi. Hydrate les champs
    // `api_*` manquants depuis le QA (per-field override, le step gagne).
    // Même règle que pour `BatchApiCall`. Permet à l'utilisateur de définir
    // un appel canonique côté QuickApi et de le réutiliser dans un step
    // ApiCall single sans tout re-saisir.
    let mut step_owned = step.clone();
    hydrate_step_from_quick_api(&mut step_owned, &state.db, pinned_run_id).await?;
    let step = &step_owned;

    let Some(slug) = step.api_plugin_slug.as_ref() else {
        return Err("ApiCall step missing `api_plugin_slug`".into());
    };
    let Some(config_id) = step.api_config_id.as_ref() else {
        return Err("ApiCall step missing `api_config_id`".into());
    };

    // Read the encryption secret under the short-lived config read lock,
    // release immediately — holding it across the DB call serializes
    // every other config reader for no reason.
    let secret_opt = { state.config.read().await.encryption_secret.clone() };
    let Some(secret) = secret_opt else {
        return Err("Encryption secret not configured — cannot decrypt plugin env".into());
    };

    // Scope resolution. A projectless call really is a General-discussion
    // scope: it may use global configs and the explicit `include_general`
    // opt-in. Project-linked configs keep the historical first-project
    // fallback for standalone Quick API runs that carry no discussion.
    let resolved_scope: Option<String> = match project_id {
        Some(p) => Some(p.to_string()),
        None => {
            let cid = config_id.clone();
            let cfg = state
                .db
                .with_conn(move |conn| crate::db::mcps::get_config(conn, &cid))
                .await
                .ok()
                .flatten();
            match cfg {
                Some(c) if c.is_global || c.include_general => None,
                Some(c) if !c.project_ids.is_empty() => Some(c.project_ids[0].clone()),
                _ => {
                    return Err(format!(
                        "API plugin config `{config_id}` is not linked to any project. \
                             Open Settings → APIs and tick at least one project on this config, \
                             or attach the workflow to a project."
                    ));
                }
            }
        }
    };

    let scope_owned = resolved_scope.clone();
    let secret_owned = secret.clone();
    let plugins = state
        .db
        .with_conn(move |conn| {
            crate::core::mcp_scanner::collect_active_api_plugins_for_scope(
                conn,
                scope_owned.as_deref(),
                &secret_owned,
            )
        })
        .await
        .unwrap_or_default();

    // Match plugin by slug AND exact config id. `McpServer.id` is the
    // registry slug (e.g. "chartbeat", "jira"); `config_id` pins the
    // specific instance since a project can wire the same plugin several
    // times with DIFFERENT credentials. Pre-fix (2026-06-10) the config
    // match was a `true` stub (`matches_config`) → the FIRST instance won
    // → potentially the wrong secret injected on multi-instance projects.
    let found = plugins
        .into_iter()
        .find(|(server, cid, _env)| server.id == *slug && cid == config_id);
    let Some((plugin, _cid, env)) = found else {
        let pid_label = resolved_scope
            .clone()
            .unwrap_or_else(|| "(general)".to_string());
        let diagnostic_config_id = config_id.to_string();
        let diagnostic_slug = slug.to_string();
        let diagnostic_scope = resolved_scope.clone();
        let diagnostic_scope_label = pid_label.clone();
        let diagnostic_secret = secret.clone();
        let diagnostic = state
            .db
            .with_conn(move |conn| -> anyhow::Result<String> {
                let Some(config) = crate::db::mcps::get_config(conn, &diagnostic_config_id)? else {
                    return Ok(format!(
                        "config `{diagnostic_config_id}` does not exist; call mcp_list again and use a current configs[].config_id"
                    ));
                };
                if config.server_id != diagnostic_slug {
                    return Ok(format!(
                        "config `{diagnostic_config_id}` belongs to server `{}`, not requested plugin `{diagnostic_slug}`; use the matching configs[].server_id",
                        config.server_id
                    ));
                }
                let in_scope = match diagnostic_scope.as_deref() {
                    Some(project_id) => {
                        config.is_global || config.project_ids.iter().any(|pid| pid == project_id)
                    }
                    None => config.is_global || config.include_general,
                };
                if !in_scope {
                    let scopes = if config.project_ids.is_empty() {
                        "no project".to_string()
                    } else {
                        config.project_ids.join(", ")
                    };
                    return Ok(format!(
                        "config `{diagnostic_config_id}` is scoped to [{scopes}], not `{diagnostic_scope_label}`; link it to the workflow project, enable General, or make it global"
                    ));
                }
                let servers = crate::db::mcps::list_servers(conn)?;
                let Some(server) = servers.iter().find(|server| server.id == config.server_id) else {
                    return Ok(format!(
                        "server `{}` referenced by config `{diagnostic_config_id}` is missing from the registry; refresh or reinstall the plugin",
                        config.server_id
                    ));
                };
                if server.api_spec.is_none() {
                    return Ok(format!(
                        "server `{}` currently has no api_spec, so it is MCP/CLI-only and cannot execute an ApiCall; verify servers_with_api from a fresh mcp_list",
                        server.id
                    ));
                }
                if crate::db::mcps::decrypt_env(&config.env_encrypted, &diagnostic_secret).is_err() {
                    return Ok(format!(
                        "config `{diagnostic_config_id}` is correctly scoped but its encrypted configuration cannot be opened; re-save the plugin credentials"
                    ));
                }
                Ok("plugin/config passed static checks but was absent from the active snapshot; retry after a fresh mcp_list and inspect captured_at".to_string())
            })
            .await
            .unwrap_or_else(|error| format!("diagnostic lookup failed: {error}"));
        return Err(format!(
                "API plugin `{slug}` / config `{config_id}` unavailable in scope `{pid_label}`: {diagnostic}"
            ),
        );
    };

    Ok((step_owned, plugin, env))
}

/// Resolve OAuth2/token-exchange/CLI credentials only at request time.
/// Discussion startup deliberately does not mint or render tokens: doing so
/// would expose them to model context, process argv and durable logs. The
/// virtual env keys below stay inside this backend call path.
async fn resolve_dynamic_auth(
    plugin: &McpServer,
    config_id: &str,
    cache: &OAuth2Cache,
    env: &mut HashMap<String, String>,
    policy: SecurityPolicy,
) {
    if let Some(spec) = plugin.api_spec.as_ref() {
        if matches!(spec.auth, ApiAuthKind::OAuth2ClientCredentials { .. }) {
            match crate::core::oauth2_cache::resolve_token(
                cache,
                config_id,
                &spec.auth,
                env,
                policy.destinations(),
            )
            .await
            {
                Ok(token) => {
                    env.insert("__access_token__".into(), token);
                }
                Err(e) => {
                    env.insert("__token_error__".into(), e.to_string());
                }
            }
        } else if matches!(spec.auth, ApiAuthKind::TokenExchange { .. }) {
            // 0.8.6 — Generic token-exchange (Didomi-shape, etc.). Same
            // upstream pattern as OAuth2: mint or fetch-cached token,
            // stash in `__access_token__` for resolve_auth to route per
            // the spec's `inject` field. Reuses the same `oauth2_cache`
            // store — both auth kinds produce CachedToken values keyed
            // by config_id and share TTL/refresh semantics.
            match crate::core::oauth2_cache::resolve_token_exchange(
                cache,
                config_id,
                &spec.auth,
                &spec.base_url,
                env,
                policy.destinations(),
            )
            .await
            {
                Ok(token) => {
                    env.insert("__access_token__".into(), token);
                }
                Err(e) => {
                    env.insert("__token_error__".into(), e.to_string());
                }
            }
        } else if let ApiAuthKind::CliToken {
            command,
            args,
            fallback_env_key,
            ..
        } = &spec.auth
        {
            match resolve_cli_token(command, args).await {
                Ok(token) => {
                    env.insert("__cli_token__".into(), token);
                }
                Err(e) => {
                    if let Some(token) =
                        configured_cli_token_fallback(env, fallback_env_key.as_deref())
                    {
                        env.insert("__cli_token__".into(), token);
                    } else {
                        env.insert("__cli_token_error__".into(), e);
                    }
                }
            }
        }
    }
}

// `matches_config` (the TODO P0.5b `true` stub) is gone (2026-06-10):
// `collect_active_api_plugins` now surfaces the config_id per entry, so the
// plugin lookup above matches the exact instance directly.

// ─── Auth resolution ────────────────────────────────────────────────────

/// A credential CLI process: its cloud configuration and the base allow-list,
/// nothing else of the backend's environment (KT-1006).
fn credential_cli_command(command: &str, args: &[String]) -> tokio::process::Command {
    let mut cmd =
        crate::core::cmd::async_cmd(command, crate::core::child_env::ChildRoute::CredentialCli);
    cmd.args(args);
    cmd.kill_on_drop(true);
    cmd
}

/// Resolve a credential from a registry-declared local CLI without ever
/// logging or persisting its stdout. The command is executed directly (no
/// shell), bounded to five seconds, and its output remains in-memory only.
async fn resolve_cli_token(command: &str, args: &[String]) -> Result<String, String> {
    let mut cmd = credential_cli_command(command, args);
    let output = tokio::time::timeout(std::time::Duration::from_secs(5), cmd.output())
        .await
        .map_err(|_| format!("Credential CLI `{command}` timed out after 5 seconds"))?
        .map_err(|e| cli_token_unavailable_message(command, &e.to_string()))?;

    if !output.status.success() {
        return Err(cli_token_failure_message(
            command,
            output.status.code().unwrap_or(-1),
        ));
    }

    let token = String::from_utf8(output.stdout)
        .map_err(|_| format!("Credential CLI `{command}` returned non-UTF-8 output"))?
        .trim()
        .to_string();
    if token.is_empty() {
        return Err(format!(
            "Credential CLI `{command}` returned an empty token; authenticate it first"
        ));
    }
    Ok(token)
}

fn cli_token_unavailable_message(command: &str, detail: &str) -> String {
    if command == "az" {
        return format!(
            "Azure CLI `az` is unavailable: {detail}. Install Azure CLI and run `az login` on the host; Docker users must rebuild the Kronn backend image so the bundled CLI is present"
        );
    }
    format!("Credential CLI `{command}` is unavailable: {detail}")
}

fn cli_token_failure_message(command: &str, exit_code: i32) -> String {
    if command == "az" {
        return format!(
            "Azure CLI `az` could not resolve a Microsoft Graph credential (exit {exit_code}). Run `az login` on the host, verify `az account get-access-token --resource https://graph.microsoft.com`, then retry. Your organisation's Conditional Access policy may require its SSO/broker flow"
        );
    }
    format!("Credential CLI `{command}` failed (exit {exit_code})")
}

fn configured_cli_token_fallback(
    env: &HashMap<String, String>,
    fallback_env_key: Option<&str>,
) -> Option<String> {
    fallback_env_key
        .and_then(|key| env.get(key))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Builds a `ResolvedAuth` from the plugin's declared `ApiAuthKind` plus
/// the decrypted env. Mirrors what `build_api_context_block` does to hand
/// creds to an agent, but returns a structured value instead of prose.
pub fn resolve_auth(
    auth: &ApiAuthKind,
    env: &HashMap<String, String>,
) -> Result<ResolvedAuth, String> {
    let mut out = ResolvedAuth {
        bearer: None,
        headers: HashMap::new(),
        query: HashMap::new(),
    };
    match auth {
        ApiAuthKind::ApiKeyQuery {
            param_name,
            env_key,
        } => {
            let value = env.get(env_key).ok_or_else(|| {
                format!("Auth error: env key `{env_key}` missing for ApiKeyQuery")
            })?;
            out.query.insert(param_name.clone(), value.clone());
        }
        ApiAuthKind::ApiKeyHeader {
            header_name,
            env_key,
        } => {
            let value = env.get(env_key).ok_or_else(|| {
                format!("Auth error: env key `{env_key}` missing for ApiKeyHeader")
            })?;
            out.headers.insert(header_name.clone(), value.clone());
        }
        ApiAuthKind::Bearer { env_key } => {
            let value = env
                .get(env_key)
                .ok_or_else(|| format!("Auth error: env key `{env_key}` missing for Bearer"))?;
            out.bearer = Some(value.clone());
        }
        ApiAuthKind::Basic {
            user_env,
            password_env,
        } => {
            // HTTP Basic = `Authorization: Basic <base64(user:password)>`.
            // We compose the header here rather than reusing the Bearer
            // path because the wire format differs ("Basic" prefix +
            // base64) and the header builder downstream needs to skip the
            // `Bearer ` prefix it adds otherwise. Both halves are required;
            // a missing user OR token is an actionable error so the
            // operator knows exactly which env key to fix in Settings →
            // APIs.
            let user = env.get(user_env).ok_or_else(|| {
                format!("Auth error: env key `{user_env}` missing for Basic auth (user)")
            })?;
            let password = env.get(password_env).ok_or_else(|| {
                format!(
                    "Auth error: env key `{password_env}` missing for Basic auth (password/token)"
                )
            })?;
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let encoded = STANDARD.encode(format!("{user}:{password}"));
            out.headers
                .insert("Authorization".into(), format!("Basic {encoded}"));
        }
        ApiAuthKind::BasicApiKey { env_key } => {
            // HTTP Basic with the API key as user and empty password —
            // `Authorization: Basic <base64(API_KEY:)>`. SpeedCurve,
            // Stripe, etc. The trailing colon in `KEY:` is significant
            // (the user/password separator); without it, Basic decoders
            // see a single field and reject as malformed.
            let key = env.get(env_key).ok_or_else(|| {
                format!("Auth error: env key `{env_key}` missing for BasicApiKey auth")
            })?;
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let encoded = STANDARD.encode(format!("{key}:"));
            out.headers
                .insert("Authorization".into(), format!("Basic {encoded}"));
        }
        ApiAuthKind::CliToken { inject, .. } => match env.get("__cli_token__") {
            Some(token) => match inject {
                TokenInjection::BearerHeader => out.bearer = Some(token.clone()),
                TokenInjection::CustomHeader { name } => {
                    out.headers.insert(name.clone(), token.clone());
                }
                TokenInjection::QueryParam { name } => {
                    out.query.insert(name.clone(), token.clone());
                }
            },
            None => {
                let err = env
                    .get("__cli_token_error__")
                    .cloned()
                    .unwrap_or_else(|| "credential CLI was not resolved".into());
                return Err(format!("CLI token unavailable: {err}"));
            }
        },
        ApiAuthKind::OAuth2ClientCredentials { extra_headers, .. } => {
            // Same contract as `build_api_context_block`: the caller has
            // already resolved the token via `core::oauth2_cache` and
            // stashed it under the virtual keys `__access_token__` or
            // `__token_error__`. We translate those into ResolvedAuth or
            // surface an actionable error.
            match env.get("__access_token__") {
                Some(tok) => out.bearer = Some(tok.clone()),
                None => {
                    let err = env
                        .get("__token_error__")
                        .cloned()
                        .unwrap_or_else(|| "unknown token-exchange failure".into());
                    return Err(format!("OAuth2 token unavailable: {err}"));
                }
            }
            for eh in extra_headers {
                let rendered = interpolate_env(&eh.value_template, env);
                out.headers.insert(eh.name.clone(), rendered);
            }
        }
        ApiAuthKind::TokenExchange { inject, .. } => {
            // 0.8.6 — Same upstream contract as OAuth2: the
            // `resolve_token_exchange` call has already minted the
            // token and stashed it in `__access_token__`. Here we just
            // route it into the right slot (Bearer header / custom
            // header / query) per the spec's `inject` field. The
            // `__token_error__` virtual key carries actionable errors
            // (e.g. "missing env var", "JSONPath miss").
            match env.get("__access_token__") {
                Some(tok) => {
                    use crate::models::TokenInjection;
                    match inject {
                        TokenInjection::BearerHeader => {
                            out.bearer = Some(tok.clone());
                        }
                        TokenInjection::CustomHeader { name } => {
                            out.headers.insert(name.clone(), tok.clone());
                        }
                        TokenInjection::QueryParam { name } => {
                            out.query.insert(name.clone(), tok.clone());
                        }
                    }
                }
                None => {
                    let err = env
                        .get("__token_error__")
                        .cloned()
                        .unwrap_or_else(|| "unknown token-exchange failure".into());
                    return Err(format!("TokenExchange token unavailable: {err}"));
                }
            }
        }
        ApiAuthKind::None => {
            // Public endpoint — leave ResolvedAuth empty.
        }
    }
    Ok(out)
}

/// Adds the plugin's default headers to the resolved auth (so their values
/// are marked sensitive), unless the call or the auth already sends the
/// same header name.
fn apply_default_headers(
    auth: &mut ResolvedAuth,
    defaults: &[ApiDefaultHeader],
    call_headers: &HashMap<String, String>,
    env: &HashMap<String, String>,
) -> Result<(), String> {
    for header in defaults {
        let same = |name: &String| name.eq_ignore_ascii_case(&header.name);
        let sent_by_auth = auth.headers.keys().any(same)
            || (auth.bearer.is_some() && header.name.eq_ignore_ascii_case("authorization"));
        if sent_by_auth || call_headers.keys().any(same) {
            continue;
        }
        let value = crate::core::oauth2_cache::substitute_env_in_string(&header.value, env)
            .map_err(|e| format!("Default header `{}`: {e}", header.name))?;
        auth.headers.insert(header.name.clone(), value);
    }
    Ok(())
}

/// Minimal `{ENV_KEY}` substitution used by `ApiAuthKind::OAuth2` extra
/// headers. Missing keys render as `<NOT_CONFIGURED:KEY>` so the agent /
/// operator sees which env var is missing instead of a silently broken
/// header.
fn interpolate_env(template: &str, env: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(end) = rest.find('}') {
            let key = &rest[1..end];
            match env.get(key) {
                Some(v) => out.push_str(v),
                None => {
                    out.push_str("<NOT_CONFIGURED:");
                    out.push_str(key);
                    out.push('>');
                }
            }
            rest = &rest[end + 1..];
        } else {
            out.push_str(rest);
            break;
        }
    }
    out.push_str(rest);
    out
}

// ─── URL + templating helpers ───────────────────────────────────────────

fn render_map(
    input: &Option<HashMap<String, String>>,
    ctx: &TemplateContext,
) -> anyhow::Result<HashMap<String, String>> {
    let Some(map) = input else {
        return Ok(HashMap::new());
    };
    let mut out = HashMap::with_capacity(map.len());
    for (k, v) in map {
        out.insert(k.clone(), ctx.render_strict(v)?);
    }
    Ok(out)
}

/// 0.8.6 — substitute `${ENV.X}` placeholders in every value of a
/// `<String, String>` map. Used post-`render_map` so both `{{var}}` and
/// `${ENV.X}` work in query params + extra headers. Reuses the same
/// substitution function as token-exchange body templates for
/// consistency (one syntax, one impl).
fn substitute_env_in_map(
    map: HashMap<String, String>,
    env: &HashMap<String, String>,
) -> anyhow::Result<HashMap<String, String>> {
    let mut out = HashMap::with_capacity(map.len());
    for (k, v) in map {
        let resolved = crate::core::oauth2_cache::substitute_env_in_string(&v, env)
            .map_err(|e| anyhow::anyhow!(e))?;
        out.insert(k, resolved);
    }
    Ok(out)
}

/// 0.8.6 — substitute `${ENV.X}` placeholders in every string leaf of
/// a JSON value. Walks arrays/objects recursively. Non-string leaves
/// pass through.
fn substitute_env_in_value(value: &Value, env: &HashMap<String, String>) -> anyhow::Result<Value> {
    match value {
        Value::String(s) => {
            let resolved = crate::core::oauth2_cache::substitute_env_in_string(s, env)
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(Value::String(resolved))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(substitute_env_in_value(it, env)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), substitute_env_in_value(v, env)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}

fn render_body(body: &Option<Value>, ctx: &TemplateContext) -> anyhow::Result<Option<Value>> {
    let Some(body) = body else {
        return Ok(None);
    };
    Ok(Some(render_json_value(body, ctx)?))
}

/// Substitute path-segment placeholders (`{key}`) in `endpoint_path` with
/// values from `path_params`. Each value is first rendered through the
/// template engine (so `{{steps.X.data}}` inside a value works) and then
/// percent-encoded for path-segment safety. Declared placeholders and
/// supplied keys must match exactly: missing or unknown parameters fail
/// before the HTTP request and name the valid keys.
///
/// Disambiguating `{key}` from the existing `{{var}}` template syntax:
/// the regex `\{(\w+)\}` only matches single-brace tokens. Inside `{{x}}`,
/// the regex would match `{x}` (the inner pair) — so we explicitly mask
/// double-brace runs before substitution and restore them after. Cheap
/// and bullet-proof, no `fancy-regex` dependency needed.
pub fn resolve_path_params(
    endpoint_path: &str,
    path_params: &Option<HashMap<String, String>>,
    ctx: &TemplateContext,
) -> anyhow::Result<String> {
    // Mask `{{` / `}}` so we don't accidentally substitute inside a
    // template var. We use form-feed (\u{000C}) and vertical-tab
    // (\u{000B}) — neither is valid in URLs nor in our existing path
    // strings, so the round-trip is reliable.
    const MASK_OPEN: char = '\u{000C}';
    const MASK_CLOSE: char = '\u{000B}';
    let masked = endpoint_path
        .replace("{{", &MASK_OPEN.to_string().repeat(2))
        .replace("}}", &MASK_CLOSE.to_string().repeat(2));

    // Validate the contract before rendering any value. BTreeSet keeps
    // diagnostics deterministic, which matters both to users and tests.
    let mut expected = BTreeSet::new();
    let mut scan = masked.as_str();
    while let Some(open) = scan.find('{') {
        let after = &scan[open + 1..];
        let Some(close_rel) = after.find('}') else {
            break;
        };
        let key = &after[..close_rel];
        let is_clean = !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if is_clean {
            expected.insert(key);
        }
        scan = &after[close_rel + 1..];
    }

    let provided: BTreeSet<&str> = path_params
        .iter()
        .flat_map(|params| params.keys().map(String::as_str))
        .collect();
    let unknown: Vec<_> = provided.difference(&expected).copied().collect();
    let missing: Vec<_> = expected.difference(&provided).copied().collect();
    if !unknown.is_empty() || !missing.is_empty() {
        let expected_label = if expected.is_empty() {
            "none".to_string()
        } else {
            expected.iter().copied().collect::<Vec<_>>().join(", ")
        };
        let mut problems = Vec::new();
        if !unknown.is_empty() {
            problems.push(format!("unknown: {}", unknown.join(", ")));
        }
        if !missing.is_empty() {
            problems.push(format!("missing: {}", missing.join(", ")));
        }
        anyhow::bail!(
            "invalid path parameters ({}); expected: {expected_label}",
            problems.join("; ")
        );
    }

    if expected.is_empty() {
        return Ok(endpoint_path.to_string());
    }
    let path_params = path_params
        .as_ref()
        .expect("validated non-empty path parameters above");

    // Substitute single-brace placeholders. 2026-06-10 — rewritten to be
    // UTF-8 SAFE: the previous version did `out.push(bytes[i] as char)` on a
    // byte index, which mangles every multi-byte char (a continuation byte
    // becomes a garbage Latin-1 codepoint). We now walk on the &str and copy
    // literal runs as whole slices — `{`/`}` are ASCII so `find` always lands
    // on a char boundary. Substituted VALUES stay percent-encoded byte-wise
    // (correct: percent-encoding operates on bytes).
    let mut out = String::with_capacity(masked.len() + 32);
    let mut rest = masked.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]); // literal run before the brace (UTF-8 safe)
        let after = &rest[open + 1..];
        if let Some(close_rel) = after.find('}') {
            let key = &after[..close_rel];
            // Empty `{}` or non-identifier-ish (whitespace, slashes) keys
            // aren't ours — leave the literal `{` and keep scanning.
            let is_clean = !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if is_clean {
                if let Some(raw_value) = path_params.get(key) {
                    let rendered = ctx.render_strict(raw_value)?;
                    // Percent-encode for path-segment safety: any char outside
                    // RFC 3986 unreserved (`A-Za-z0-9-._~`) is escaped, so `/`
                    // in a value can't break out into a different endpoint.
                    for byte in rendered.bytes() {
                        let unreserved = byte.is_ascii_alphanumeric()
                            || matches!(byte, b'-' | b'.' | b'_' | b'~');
                        if unreserved {
                            out.push(byte as char);
                        } else {
                            out.push_str(&format!("%{byte:02X}"));
                        }
                    }
                    rest = &after[close_rel + 1..];
                    continue;
                }
            }
            // Not our placeholder — emit the literal `{`, resume after it.
            out.push('{');
            rest = after;
        } else {
            // No closing brace — emit `{` + the verbatim tail and stop.
            out.push('{');
            out.push_str(after);
            rest = "";
        }
    }
    out.push_str(rest); // trailing literal run

    // Restore the masked template braces.
    let restored = out
        .replace(&MASK_OPEN.to_string().repeat(2), "{{")
        .replace(&MASK_CLOSE.to_string().repeat(2), "}}");
    Ok(restored)
}

/// If `s` is EXACTLY one `{{ … }}` placeholder spanning the whole string (no
/// surrounding text, no second placeholder), return the inner key. This is the
/// only case where typed injection is safe + meaningful: a placeholder embedded
/// in surrounding text (`"PR #{{n}}"`) must string-render, but a lone
/// placeholder (`"{{steps.review.data.inlineComments}}"`) can be replaced by the
/// real JSON value it points at.
fn whole_placeholder(s: &str) -> Option<&str> {
    let t = s.trim();
    let inner = t.strip_prefix("{{")?.strip_suffix("}}")?;
    if inner.contains("{{") || inner.contains("}}") {
        return None;
    }
    Some(inner.trim())
}

/// Walks a JSON value and renders string leaves through the template engine.
/// A string leaf that is a LONE `{{key}}` placeholder pointing at structured
/// data is replaced by the real typed JSON value (so `"comments":
/// "{{steps.review.data.inlineComments}}"` becomes a real array, not an escaped
/// string). This is injection-SAFE — we inject a parsed `serde_json::Value`
/// that reqwest re-serializes, never splicing raw text into a template, so a
/// `"}` inside the data still can't break out of its field. Any other string
/// (placeholder embedded in surrounding text, or an unknown ref) string-renders
/// as before.
fn render_json_value(value: &Value, ctx: &TemplateContext) -> anyhow::Result<Value> {
    match value {
        Value::String(s) => {
            if let Some(key) = whole_placeholder(s) {
                if let Some(v) = ctx.resolve_value(key) {
                    return Ok(v);
                }
            }
            Ok(Value::String(ctx.render_strict(s)?))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for v in items {
                out.push(render_json_value(v, ctx)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_json_value(v, ctx)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// Composes the final URL by joining `base_url` + `endpoint_path` and
/// appending both auth query params and rendered step query params. Auth
/// goes last so a user can't clobber an `apikey` by accident.
pub fn build_url(
    base_url: &str,
    endpoint_path: &str,
    auth_query: &HashMap<String, String>,
    step_query: &HashMap<String, String>,
) -> Result<Url, String> {
    // Normalize: strip trailing `/` on base, ensure path starts with `/`.
    let base = base_url.trim_end_matches('/');
    let path = if endpoint_path.starts_with('/') {
        endpoint_path.to_string()
    } else {
        format!("/{endpoint_path}")
    };
    let joined = format!("{base}{path}");
    let mut url = Url::parse(&joined).map_err(|e| format!("URL parse error: {e}"))?;

    // Append params. `query_pairs_mut` percent-encodes on insert, so a
    // value containing `&` or `=` is safely escaped.
    {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in step_query {
            pairs.append_pair(k, v);
        }
        for (k, v) in auth_query {
            pairs.append_pair(k, v);
        }
    }
    Ok(url)
}

fn resolve_method(
    step_override: &Option<String>,
    endpoint_path: &str,
    spec: &ApiSpec,
) -> Result<Method, String> {
    // 2026-06-10 audit P1 — an invalid override used to silently fall back
    // to GET: a "PSOT" typo turned a write into a 200-OK read and the step
    // reported Success having written nothing. Invalid = loud error now.
    if let Some(override_method) = step_override {
        let normalized = override_method.trim().to_ascii_uppercase();
        return Method::from_bytes(normalized.as_bytes()).map_err(|_| {
            format!("Invalid HTTP method override `{override_method}` — use GET/POST/PUT/PATCH/DELETE/HEAD")
        });
    }
    // Match by path in the registry. The spec may carry default method
    // per endpoint; absent that, GET is the safe default (read-only —
    // a wrong GET can't mutate anything, unlike the old override path).
    if let Some(ep) = spec.endpoints.iter().find(|e| e.path == endpoint_path) {
        return Method::from_bytes(ep.method.trim().to_ascii_uppercase().as_bytes()).map_err(
            |_| {
                format!(
                    "Invalid HTTP method `{}` declared on endpoint `{endpoint_path}`",
                    ep.method
                )
            },
        );
    }
    Ok(Method::GET)
}

// ─── Watch trigger poll ─────────────────────────────────────────────────

/// One conditional GET a `Watch` trigger sends from the scheduler (KT-1099).
pub struct WatchPollRequest<'a> {
    /// A synthetic ApiCall step naming the source (API + endpoint, or a Quick API).
    pub source: &'a WorkflowStep,
    /// The workflow whose runs receive the response: the audience an API
    /// access policy decides for.
    pub workflow: &'a Workflow,
    /// Scope the source's config is resolved in.
    pub project_id: Option<&'a str>,
    pub if_none_match: Option<&'a str>,
    pub if_modified_since: Option<&'a str>,
    pub max_body_bytes: u64,
    pub timeout: Duration,
}

/// What a poll returned; every text field has had the call's credentials removed.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchPollResponse {
    pub status: u16,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// `None` on a 304.
    pub body: Option<String>,
}

/// Sends a Watch poll through the broker: the source's stored credentials,
/// the API's default headers and the guarded transport, a GET only, no
/// retry (the next poll is the retry, bar the one re-mint after a 401 on a
/// cached bearer) and no `api_call_logs` row.
pub async fn execute_watch_poll(
    state: &crate::AppState,
    policy: SecurityPolicy,
    request: WatchPollRequest<'_>,
) -> Result<WatchPollResponse, String> {
    let (step, plugin, env) =
        load_broker_target(request.source, request.project_id, state, None).await?;
    // Before token minting: a poll the workflow's audience may not make
    // sends nothing; the gate then re-decides the request and every hop.
    let caller = crate::core::api_access::workflow_caller(state, request.workflow).await;
    let gate = crate::core::api_access::enforce(
        state,
        &plugin,
        &step,
        &env,
        &TemplateContext::new(),
        &caller,
    )
    .await
    .map_err(|refusal| diagnostic_secrets(&plugin, &env).scrub(&refusal))?;
    let config_id = step.api_config_id.clone().unwrap_or_default();
    tracing::debug!(
        workflow_id = %request.workflow.id,
        plugin = %plugin.id,
        "Watch poll"
    );
    poll_with_token_refresh(
        &step,
        &plugin,
        &config_id,
        &state.oauth2_cache,
        env,
        policy,
        &request,
        gate.as_ref(),
    )
    .await
}

/// Mint (or fetch the cached) dynamic credential and poll once; when the API
/// answers 401 to a cached OAuth2 / token-exchange bearer, drop that entry,
/// mint again and poll once more, as [`execute_with_token_refresh`] does for a
/// call. A token without `expires_in` is cached for a guessed hour, so
/// without this a watch would keep sending the dead token until the guess
/// ran out. A second 401 is the answer.
#[allow(clippy::too_many_arguments)]
async fn poll_with_token_refresh(
    step: &WorkflowStep,
    plugin: &McpServer,
    config_id: &str,
    cache: &OAuth2Cache,
    mut env: HashMap<String, String>,
    policy: SecurityPolicy,
    request: &WatchPollRequest<'_>,
    gate: Option<&crate::core::api_access::EndpointGate>,
) -> Result<WatchPollResponse, String> {
    resolve_dynamic_auth(plugin, config_id, cache, &mut env, policy).await;
    let first = poll_scrubbed(step, plugin, &env, policy, request, gate).await;
    let rejected = env.remove("__access_token__");
    let refused = matches!(&first, Err(error) if error.starts_with("HTTP 401 "));
    let Some(rejected) = rejected.filter(|_| uses_cached_token(plugin) && refused) else {
        return first;
    };
    crate::core::oauth2_cache::invalidate_token(cache, config_id, &rejected).await;
    resolve_dynamic_auth(plugin, config_id, cache, &mut env, policy).await;
    poll_scrubbed(step, plugin, &env, policy, request, gate).await
}

/// One poll with this env's credentials, every text field scrubbed of them.
async fn poll_scrubbed(
    step: &WorkflowStep,
    plugin: &McpServer,
    env: &HashMap<String, String>,
    policy: SecurityPolicy,
    request: &WatchPollRequest<'_>,
    gate: Option<&crate::core::api_access::EndpointGate>,
) -> Result<WatchPollResponse, String> {
    let mut secrets = call_secrets(plugin, env);
    let outcome =
        watch_poll_unscrubbed(step, plugin, env, policy, request, gate, &mut secrets).await;
    match outcome {
        // The body is data the watch hands on: the call set only.
        Ok(response) => Ok(WatchPollResponse {
            status: response.status,
            etag: response.etag.map(|v| secrets.scrub(&v)),
            last_modified: response.last_modified.map(|v| secrets.scrub(&v)),
            body: response.body.map(|v| secrets.scrub(&v)),
        }),
        // An error only describes the poll (see `diagnostic_secrets`).
        Err(error) => {
            secrets.extend(&url_path_secrets(plugin, env));
            Err(secrets.scrub(&error))
        }
    }
}

async fn watch_poll_unscrubbed(
    step: &WorkflowStep,
    plugin: &McpServer,
    env: &HashMap<String, String>,
    policy: SecurityPolicy,
    request: &WatchPollRequest<'_>,
    gate: Option<&crate::core::api_access::EndpointGate>,
    secrets: &mut crate::core::secret_scrub::SecretSet,
) -> Result<WatchPollResponse, String> {
    let spec = plugin
        .api_spec
        .as_ref()
        .ok_or("Plugin has no `api_spec` — not an API plugin")?;
    let endpoint_path = step
        .api_endpoint_path
        .as_ref()
        .ok_or("Watch source missing `api_endpoint_path`")?;
    let method = resolve_method(&step.api_method, endpoint_path, spec)?;
    if method != Method::GET {
        return Err(format!(
            "A Watch trigger only sends GET requests; this source uses {method}."
        ));
    }
    let ctx = TemplateContext::new();
    let mut auth = resolve_auth(&spec.auth, env)?;
    let query = render_map(&step.api_query, &ctx)
        .and_then(|m| substitute_env_in_map(m, env))
        .map_err(|e| format!("Template render error (query): {e}"))?;
    let mut extra_headers = render_map(&step.api_headers, &ctx)
        .and_then(|m| substitute_env_in_map(m, env))
        .map_err(|e| format!("Template render error (headers): {e}"))?;
    apply_default_headers(&mut auth, &spec.default_headers, &extra_headers, env)?;
    if let Some(etag) = request.if_none_match {
        extra_headers.insert("If-None-Match".into(), etag.to_string());
    }
    if let Some(date) = request.if_modified_since {
        extra_headers.insert("If-Modified-Since".into(), date.to_string());
    }
    let templated = ctx
        .render_strict(endpoint_path)
        .map_err(|e| format!("Endpoint template render error: {e}"))?;
    let templated = crate::core::oauth2_cache::substitute_env_in_string(&templated, env)
        .map_err(|e| format!("Endpoint env-substitution error: {e}"))?;
    let path = resolve_path_params(&templated, &step.api_path_params, &ctx)
        .map_err(|e| format!("Path param render error: {e}"))?;
    let base_url = interpolate_env(&spec.base_url, env);
    if base_url.contains("<NOT_CONFIGURED:") {
        return Err(format!(
            "Plugin base URL has unresolved env placeholder(s): `{base_url}`. \
             Open Settings → APIs and fill in every required config key for this plugin."
        ));
    }
    let url = build_url(&base_url, &path, &auth.query, &query)?;
    if policy.enforce_host_match {
        assert_host_matches_base(&url, &base_url).map_err(|e| format!("Security: {e}"))?;
    }
    if policy.enforce_public_ip {
        assert_public_ip(&url)
            .await
            .map_err(|e| format!("Security: {e}"))?;
    }
    let client = safe_http::client(
        policy.destinations(),
        ClientOptions::new(Redirects::Manual)
            .timeout(request.timeout)
            .user_agent(concat!("Kronn/", env!("CARGO_PKG_VERSION"))),
    )?;
    add_resolved_auth(secrets, &auth);
    let headers = build_request_headers(&auth, &extra_headers)?;
    let (secret_headers, secret_query_keys) = secret_slots(&auth, &extra_headers, &url);
    let pinned_base = if policy.enforce_host_match {
        Url::parse(&base_url).ok()
    } else {
        None
    };
    if let Some(gate) = gate {
        gate.check(Method::GET.as_str(), url.path())?;
    }
    let hop_guard = |hop_method: &Method, hop_url: &Url| match gate {
        Some(gate) => gate.check(hop_method.as_str(), hop_url.path()),
        None => Ok(()),
    };
    let no_body = |req: safe_http::SafeRequest| req;
    let response = match safe_http::send_following(
        &client,
        Outbound {
            method: Method::GET,
            url: url.clone(),
            headers,
            secret_headers: &secret_headers,
            secret_query_keys: &secret_query_keys,
            attach_body: &no_body,
            has_body: false,
            pinned_base: pinned_base.as_ref(),
            hop_guard: Some(&hop_guard),
        },
    )
    .await
    {
        Ok(response) => response,
        Err(SendError::Blocked(reason)) => return Err(format!("Security: {reason}")),
        Err(error @ SendError::Transport(_)) => {
            return Err(format!("HTTP request failed: {error}"))
        }
    };
    let status = response.status();
    let header = |name: reqwest::header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    let etag = header(reqwest::header::ETAG);
    let last_modified = header(reqwest::header::LAST_MODIFIED);
    if status == StatusCode::NOT_MODIFIED {
        return Ok(WatchPollResponse {
            status: status.as_u16(),
            etag,
            last_modified,
            body: None,
        });
    }
    if !status.is_success() {
        let head = match read_body_capped(response, ERROR_BODY_READ_BYTES).await {
            Ok(CappedBody::Whole(bytes)) => bytes,
            _ => Vec::new(),
        };
        let mut diagnostics = secrets.clone();
        diagnostics.extend(&url_path_secrets(plugin, env));
        let excerpt = diagnostics.scrub(&String::from_utf8_lossy(&head));
        return Err(format!(
            "HTTP {} on GET {} — {}",
            status.as_u16(),
            redact_url_query(&url),
            truncate(&excerpt, 512),
        ));
    }
    let bytes = match read_body_capped(response, request.max_body_bytes).await {
        Ok(CappedBody::Whole(bytes)) => bytes,
        Ok(CappedBody::TooLarge(seen)) => {
            return Err(format!(
                "Response refused ({}): the body exceeds {} bytes ({seen} read); \
                 watch a narrower endpoint",
                status.as_u16(),
                request.max_body_bytes
            ))
        }
        Err(e) => {
            return Err(format!(
                "Response body read failed ({}): {e}",
                status.as_u16()
            ))
        }
    };
    Ok(WatchPollResponse {
        status: status.as_u16(),
        etag,
        last_modified,
        body: Some(String::from_utf8_lossy(&bytes).into_owned()),
    })
}

// ─── Pagination walk ────────────────────────────────────────────────────

/// The two URLs the off-origin `Link: rel="next"` warning logs: through
/// [`redact_url_query`] (a secret-named query value, the user-info password)
/// and then the transport's set, the diagnostic one (see
/// [`diagnostic_secrets`]), so a token in the base URL's path, under a plain
/// query key or as its user name does not reach the backend log.
fn off_origin_log_urls(
    next: &Url,
    base: &Url,
    secrets: &crate::core::secret_scrub::SecretSet,
) -> (String, String) {
    (
        secrets.scrub(&redact_url_query(next)),
        secrets.scrub(&redact_url_query(base)),
    )
}

/// Walks paginated responses according to `PaginationSpec` and returns a
/// single merged `Value`. For `None` / `Auto` we issue one request and
/// return the body verbatim (single page, caller's `api_extract` runs as
/// usual). For explicit `Offset` / `Cursor` / `Page` variants we loop
/// up to `max_pages`, accumulate the items array detected on page 1, and
/// substitute the merged array back into a clone of page 1's body — the
/// caller's JSONPath (`$.issues[*].key`, etc.) keeps working unchanged.
///
/// Limitation kept on purpose: items detection is shallow (top-level
/// object → first array-valued key). Nested GraphQL responses
/// (`data.viewer.zones.edges`) won't auto-walk; the caller falls back to
/// `Auto` (single page) or runs without pagination. Lifting this needs
/// a `items_path` field on `PaginationSpec` — Phase 5 territory.
#[allow(clippy::too_many_arguments)]
async fn walk_pages(
    method: Method,
    base_url: Url,
    auth: &ResolvedAuth,
    extra_headers: &HashMap<String, String>,
    body: Option<&Value>,
    base_query: &HashMap<String, String>,
    max_retries: u8,
    pagination: &PaginationSpec,
    plugin_slug: &str,
    config_id: &str,
    binary: Option<&BinaryPolicy>,
    transport: &ApiTransport,
) -> Result<(Value, bool, Option<u16>), String> {
    // Returns `(merged_response, truncated, empty_response_status)`. The HTTP
    // code is kept separate from API data when the first response has no body.
    // `truncated` is
    // true when the walk stopped because it hit `max_pages` while the API
    // still had more pages — the caller surfaces it as a branchable
    // `[SIGNAL: PAGINATION_TRUNCATED]` instead of silently returning a
    // partial result that looks complete.
    use super::api_call_step::pagination_max_pages;

    let max_pages = pagination_max_pages(pagination);
    let mut current_query: HashMap<String, String> = base_query.clone();
    let mut next_offset: u32 = 0;
    let mut next_cursor: Option<String> = None;
    let mut next_page_num: u32 = 1;

    // Seed the first request with starting pagination params so a server
    // that requires `startAt` / `page` to be present even on page 1 (Jira
    // does, GitHub doesn't) gets a well-formed call. `entry().or_insert`
    // means we never overwrite a value the user explicitly set in
    // `step.api_query` — they keep control if they need a specific
    // resume point.
    match pagination {
        PaginationSpec::Offset {
            start_param,
            limit_param,
            limit,
            ..
        } => {
            current_query
                .entry(start_param.clone())
                .or_insert_with(|| "0".to_string());
            current_query
                .entry(limit_param.clone())
                .or_insert_with(|| limit.to_string());
        }
        PaginationSpec::Page {
            page_param,
            page_size_param,
            page_size,
            ..
        } => {
            current_query
                .entry(page_param.clone())
                .or_insert_with(|| "1".to_string());
            current_query
                .entry(page_size_param.clone())
                .or_insert_with(|| page_size.to_string());
        }
        PaginationSpec::LinkHeader {
            page_size_param: Some(p),
            page_size: Some(n),
            ..
        } => {
            current_query
                .entry(p.clone())
                .or_insert_with(|| n.to_string());
        }
        _ => {}
    }

    let mut first_response: Option<Value> = None;
    let mut items_key: Option<String> = None;
    // C2 — GitHub-style bodies are a bare top-level array: no items key, the
    // whole body IS the page. Merged result is then a plain array too.
    let mut bare_array = false;
    let mut accumulated_items: Vec<Value> = Vec::new();
    let mut next_link: Option<Url> = None;
    let mut page_url_base = base_url.clone();
    let mut truncated = false;

    for page_idx in 0..max_pages {
        // Inject pagination params on every page after the first.
        if page_idx > 0 {
            match pagination {
                PaginationSpec::Offset {
                    start_param,
                    limit_param,
                    limit,
                    ..
                } => {
                    current_query.insert(start_param.clone(), next_offset.to_string());
                    current_query.insert(limit_param.clone(), limit.to_string());
                }
                PaginationSpec::Cursor { cursor_param, .. } => {
                    let Some(cursor) = next_cursor.as_ref() else {
                        break;
                    };
                    current_query.insert(cursor_param.clone(), cursor.clone());
                }
                PaginationSpec::Page {
                    page_param,
                    page_size_param,
                    page_size,
                    ..
                } => {
                    current_query.insert(page_param.clone(), next_page_num.to_string());
                    current_query.insert(page_size_param.clone(), page_size.to_string());
                }
                PaginationSpec::LinkHeader { .. } => {
                    let Some(next) = next_link.take() else { break };
                    // The server's next URL carries its own cursor params —
                    // adopt them wholesale (rebuild_query clears the query).
                    current_query = next.query_pairs().into_owned().collect();
                    page_url_base = next;
                }
                _ => break,
            }
        }

        let url = rebuild_query(&page_url_base, &current_query, &auth.query)?;

        // Rate-limit gate BEFORE every HTTP page — siblings in a batch
        // fan-out compete for the same bucket.
        super::api_call_ratelimit::acquire_slot(plugin_slug, config_id).await;

        let (resp, link_header, empty_status) = send_with_retry(
            method.clone(),
            &url,
            auth,
            extra_headers,
            body,
            max_retries,
            binary,
            transport,
        )
        .await?;

        // A bodyless success terminates pagination. On a later page, preserve
        // data already collected; on the first page, expose the absent body as
        // null and retain the transport status outside the API payload.
        if let Some(status) = empty_status {
            if first_response.is_none() {
                return Ok((Value::Null, false, Some(status)));
            }
            break;
        }

        // First-page handling: short-circuit for None/Auto, detect items
        // key for explicit pagination variants.
        if first_response.is_none() {
            if matches!(
                pagination,
                PaginationSpec::None | PaginationSpec::Auto { .. }
            ) {
                return Ok((resp, false, None));
            }
            bare_array = resp.is_array();
            if !bare_array {
                items_key = detect_items_key(&resp);
            }
            first_response = Some(resp.clone());
        }

        if bare_array {
            if let Value::Array(page_items) = resp.clone() {
                accumulated_items.extend(page_items);
            }
        } else if let Some(key) = items_key.as_ref() {
            let page_items = extract_array_at(&resp, key);
            accumulated_items.extend(page_items);
        }

        // Pull the next-page anchor from THIS page's body. Each variant's
        // termination condition is what tells us to break.
        match pagination {
            PaginationSpec::Offset {
                total_path, limit, ..
            } => {
                let total = jsonpath_first_u32(&resp, total_path).unwrap_or(0);
                let consumed = accumulated_items.len() as u32;
                if consumed >= total || consumed == 0 {
                    break;
                }
                next_offset = consumed;
                let _ = limit; // already injected via limit_param
            }
            PaginationSpec::Cursor { next_path, .. } => {
                let cursor = jsonpath_first_string(&resp, next_path);
                if cursor.is_none() {
                    break;
                }
                next_cursor = cursor;
            }
            PaginationSpec::Page { has_more_path, .. } => {
                let has_more = jsonpath_first_bool(&resp, has_more_path).unwrap_or(false);
                if !has_more {
                    break;
                }
                next_page_num += 1;
            }
            PaginationSpec::LinkHeader { .. } => {
                // Resolve against the CURRENT page URL (relative links are
                // RFC-legal), then enforce SAME ORIGIN as the plugin's base:
                // the next request re-sends the plugin's auth, so following a
                // cross-origin `rel="next"` from a compromised/misbehaving
                // server would exfiltrate the credentials to that host.
                let next = link_header
                    .as_deref()
                    .and_then(parse_link_next)
                    .and_then(|u| page_url_base.join(&u).ok());
                let Some(next) = next else { break };
                let same_origin = next.scheme() == base_url.scheme()
                    && next.host() == base_url.host()
                    && next.port_or_known_default() == base_url.port_or_known_default();
                if !same_origin {
                    let (next, base) = off_origin_log_urls(&next, &base_url, &transport.secrets);
                    tracing::warn!(
                        target: "kronn::invariant",
                        plugin = %plugin_slug, config = %config_id,
                        next = %next, base = %base,
                        "Link rel=next points OFF-ORIGIN — refusing to follow (auth would leak to that host)"
                    );
                    break;
                }
                next_link = Some(next);
            }
            _ => break,
        }

        // Reaching the end of the loop body on the LAST allowed page means
        // the termination condition above did NOT fire (otherwise we'd have
        // broken) — i.e. the API still had more pages but we hit the cap.
        if page_idx + 1 == max_pages {
            truncated = true;
            tracing::warn!(
                target: "kronn::api_call",
                plugin = %plugin_slug, config = %config_id, max_pages,
                "pagination hit max_pages cap — result is TRUNCATED (more pages existed)"
            );
        }
    }

    // Build the merged response: copy page 1, swap the items array for the
    // accumulator. Keeps the rest of the body (counters, metadata) intact
    // so callers reading `total` / pagination cursors still see them.
    let mut final_resp = first_response.unwrap_or(Value::Null);
    if bare_array {
        final_resp = Value::Array(accumulated_items);
    } else if let (Some(key), true) = (items_key.as_deref(), !accumulated_items.is_empty()) {
        if let Value::Object(map) = &mut final_resp {
            map.insert(key.to_string(), Value::Array(accumulated_items));
        }
    }
    Ok((final_resp, truncated, None))
}

/// Heuristic: top-level object → first key whose value is an array.
/// Returns the key name. Sufficient for Jira (`issues`), Stripe (`data`),
/// GitHub (`items`), Confluence (`results`). Returns `None` for anything
/// else — caller falls back to single-page behaviour.
fn detect_items_key(response: &Value) -> Option<String> {
    let obj = response.as_object()?;
    // 2026-06-11 — pick the array-valued field with the MOST elements (the
    // data payload: `issues`, `results`, `data`), not the first array in map
    // order. serde_json's default `Map` is a BTreeMap → alphabetical, so the
    // previous "first array wins" returned `errors: []` over `issues: [...]`
    // (audit). Longest-array is order-independent; ties break on key name for
    // determinism.
    let mut candidates: Vec<(&String, usize)> = obj
        .iter()
        .filter_map(|(k, v)| v.as_array().map(|a| (k, a.len())))
        .collect();
    candidates.sort_by(|(ka, la), (kb, lb)| lb.cmp(la).then_with(|| ka.cmp(kb)));
    candidates.first().map(|(k, _)| (*k).clone())
}

fn extract_array_at(response: &Value, key: &str) -> Vec<Value> {
    response
        .as_object()
        .and_then(|m| m.get(key))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn jsonpath_first_u32(value: &Value, path: &str) -> Option<u32> {
    let p = serde_json_path::JsonPath::parse(path).ok()?;
    let nodes = p.query(value);
    nodes
        .first()
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
}

fn jsonpath_first_string(value: &Value, path: &str) -> Option<String> {
    let p = serde_json_path::JsonPath::parse(path).ok()?;
    let nodes = p.query(value);
    nodes
        .first()
        .and_then(|v| v.as_str().map(|s| s.to_string()))
}

fn jsonpath_first_bool(value: &Value, path: &str) -> Option<bool> {
    let p = serde_json_path::JsonPath::parse(path).ok()?;
    let nodes = p.query(value);
    nodes.first().and_then(|v| v.as_bool())
}

/// Re-builds a `Url` with a fresh query string. Used by the paginated
/// walker to inject updated `startAt` / `cursor` / `page` params on each
/// loop iteration without re-parsing the base URL.
/// Extract the `rel="next"` target from a raw `Link` header
/// (`<https://api.github.com/…?page=2>; rel="next", <…>; rel="last"`).
fn parse_link_next(link: &str) -> Option<String> {
    for part in link.split(',') {
        let Some((target, params)) = part.split_once(';') else {
            continue;
        };
        if params.split(';').any(|p| {
            let p = p.trim();
            p == "rel=\"next\"" || p == "rel=next"
        }) {
            return Some(
                target
                    .trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string(),
            );
        }
    }
    None
}

fn rebuild_query(
    base: &Url,
    step_query: &HashMap<String, String>,
    auth_query: &HashMap<String, String>,
) -> Result<Url, String> {
    let mut url = base.clone();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (k, v) in step_query {
            pairs.append_pair(k, v);
        }
        for (k, v) in auth_query {
            pairs.append_pair(k, v);
        }
    }
    if url.query().is_some_and(|q| q.is_empty()) {
        url.set_query(None);
    }
    Ok(url)
}

// ─── HTTP with retry ────────────────────────────────────────────────────

/// Send with exponential backoff on 5xx + 429. 4xx is a *client* error
/// and retrying never helps — we fail fast and surface the status + body
/// excerpt so the user can fix their params.
/// Returns the parsed body plus the raw `Link` response header (C2 — the
/// only continuation signal GitHub-style list APIs give is in the headers).
#[allow(clippy::too_many_arguments)]
async fn send_with_retry(
    method: Method,
    url: &Url,
    auth: &ResolvedAuth,
    extra_headers: &HashMap<String, String>,
    body: Option<&Value>,
    max_retries: u8,
    binary: Option<&BinaryPolicy>,
    transport: &ApiTransport,
) -> Result<(Value, Option<String>, Option<u16>), String> {
    let headers = build_request_headers(auth, extra_headers)?;
    let (secret_headers, secret_query_keys) = secret_slots(auth, extra_headers, url);

    // 2026-06-10 audit P1 — automatic retries are only safe on idempotent
    // verbs. A network timeout can land AFTER the server processed a POST:
    // blind re-sends created duplicate Jira tickets / PR comments. For
    // mutating verbs the effective retry budget is forced to 0 — the step
    // fails loudly and the user (or an on_result rule) decides. GET/HEAD/
    // OPTIONS keep the configured budget. PUT/DELETE are idempotent per
    // RFC 9110 but a retry still doubles side-effect logs upstream, so we
    // stay conservative and only auto-retry the read-only verbs.
    let max_retries = if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        max_retries
    } else {
        0
    };
    // Every page is re-decided under a policy; every redirect hop too.
    if let Some(gate) = &transport.gate {
        gate.check(method.as_str(), url.path())?;
    }
    let hop_guard = |hop_method: &Method, hop_url: &Url| match &transport.gate {
        Some(gate) => gate.check(hop_method.as_str(), hop_url.path()),
        None => Ok(()),
    };
    let mut attempt: u8 = 0;
    loop {
        let attach_body = |req: safe_http::SafeRequest| match body {
            Some(b) => req.json(b),
            None => req,
        };
        let response = match safe_http::send_following(
            &transport.client,
            Outbound {
                method: method.clone(),
                url: url.clone(),
                headers: headers.clone(),
                secret_headers: &secret_headers,
                secret_query_keys: &secret_query_keys,
                attach_body: &attach_body,
                has_body: body.is_some(),
                pinned_base: transport.pinned_base.as_ref(),
                hop_guard: Some(&hop_guard),
            },
        )
        .await
        {
            Ok(r) => r,
            Err(SendError::Blocked(reason)) => return Err(format!("Security: {reason}")),
            Err(error @ SendError::Transport(_)) => {
                // SendError's Display never carries the URL.
                let detail = transport.secrets.scrub(&error.to_string());
                // Network error — retryable within limits.
                if attempt >= max_retries {
                    return Err(format!(
                        "HTTP request failed after {max_retries} retries: {detail}"
                    ));
                }
                sleep_backoff(attempt).await;
                attempt += 1;
                continue;
            }
        };

        let status = response.status();
        if status.is_success() {
            let link = response
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            if let Some(policy) = binary {
                return Ok(match read_binary_body(response, policy).await? {
                    Some(value) => (value, link, None),
                    None => (Value::Null, link, Some(status.as_u16())),
                });
            }
            let bytes = match read_body_capped(response, MAX_JSON_RESPONSE_BYTES).await {
                Ok(CappedBody::Whole(bytes)) => bytes,
                Ok(CappedBody::TooLarge(seen)) => {
                    return Err(format!(
                        "Response refused ({}): the JSON body exceeds {} MiB ({seen} bytes \
                         read before stopping); narrow the request or paginate",
                        status.as_u16(),
                        MAX_JSON_RESPONSE_BYTES / (1024 * 1024)
                    ))
                }
                Err(e) => {
                    return Err(format!(
                        "Response body read failed ({}): {e}",
                        status.as_u16()
                    ))
                }
            };
            if bytes.is_empty() {
                return Ok((Value::Null, link, Some(status.as_u16())));
            }
            return serde_json::from_slice::<Value>(&bytes)
                .map(|value| (value, link, None))
                .map_err(|e| format!("Response JSON parse failed ({}): {e}", status.as_u16()));
        }

        // Non-success. Retry only on 5xx + 429, never 4xx.
        let retryable = status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS;
        if !retryable || attempt >= max_retries {
            // An upstream error body may echo the credential it rejected.
            let head = match read_body_capped(response, ERROR_BODY_READ_BYTES).await {
                Ok(CappedBody::Whole(bytes)) => bytes,
                _ => Vec::new(),
            };
            let excerpt = transport.secrets.scrub(&String::from_utf8_lossy(&head));
            let redacted_url = redact_url_query(url);
            return Err(format!(
                "HTTP {} on {} {} — {}",
                status.as_u16(),
                method,
                redacted_url,
                truncate(&excerpt, 512),
            ));
        }
        sleep_backoff(attempt).await;
        attempt += 1;
    }
}

/// A JSON response past this size fails the step before it is held whole.
pub const MAX_JSON_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
/// An error body only feeds a 512-character excerpt.
const ERROR_BODY_READ_BYTES: u64 = 64 * 1024;

pub enum CappedBody {
    Whole(Vec<u8>),
    /// Bytes read when the cap was crossed (or the declared length).
    TooLarge(u64),
}

/// Reads a body chunk by chunk and stops as soon as it crosses `max`.
pub async fn read_body_capped(
    mut response: reqwest::Response,
    max: u64,
) -> Result<CappedBody, reqwest::Error> {
    if let Some(length) = response.content_length().filter(|length| *length > max) {
        return Ok(CappedBody::TooLarge(length));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let total = (body.len() + chunk.len()) as u64;
        if total > max {
            return Ok(CappedBody::TooLarge(total));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(CappedBody::Whole(body))
}

/// Every request a step makes (each page, retry and hop) goes through one
/// guarded client and, when the host is enforced, the plugin's base.
struct ApiTransport {
    client: SafeClient,
    /// Under an access policy, every page and redirect hop is re-decided.
    gate: Option<crate::core::api_access::EndpointGate>,
    /// Applied to error text before it is truncated: the diagnostic set (see
    /// [`diagnostic_secrets`]).
    secrets: crate::core::secret_scrub::SecretSet,
    pinned_base: Option<Url>,
}

/// The header and query slots that hold the resolved credential, whatever
/// their names; a cross-origin hop drops them.
fn secret_slots(
    auth: &ResolvedAuth,
    extra_headers: &HashMap<String, String>,
    url: &Url,
) -> (Vec<HeaderName>, Vec<String>) {
    // Every header the plugin or the step supplied, and every query key of
    // the request: any of them may carry a substituted credential.
    let mut headers: Vec<HeaderName> = auth
        .headers
        .keys()
        .chain(extra_headers.keys())
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect();
    if auth.bearer.is_some() {
        headers.push(AUTHORIZATION);
    }
    let mut query: Vec<String> = auth.query.keys().cloned().collect();
    query.extend(url.query_pairs().map(|(k, _)| k.into_owned()));
    (headers, query)
}

/// Parse every header before constructing the request. Besides producing a
/// useful error (instead of reqwest's opaque `builder error`), this keeps
/// CLI-resolved credentials on the same validated path as stored API keys.
/// Auth values are marked sensitive so future request diagnostics cannot
/// accidentally render them.
fn build_request_headers(
    auth: &ResolvedAuth,
    extra_headers: &HashMap<String, String>,
) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    if let Some(bearer) = &auth.bearer {
        let mut value = HeaderValue::from_str(&format!("Bearer {bearer}"))
            .map_err(|_| "Invalid value resolved for auth header `Authorization`".to_string())?;
        value.set_sensitive(true);
        headers.append(AUTHORIZATION, value);
    }
    for (name, value) in &auth.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("Invalid auth header name `{name}`"))?;
        let mut value = HeaderValue::from_str(value)
            .map_err(|_| format!("Invalid value resolved for auth header `{name}`"))?;
        value.set_sensitive(true);
        headers.append(name, value);
    }
    for (name, value) in extra_headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("Invalid request header name `{name}`"))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| format!("Invalid value for request header `{name}`"))?;
        headers.append(name, value);
    }
    Ok(headers)
}

async fn sleep_backoff(attempt: u8) {
    // 250ms, 750ms, 2.25s, … bounded by max_retries (≤ 2 by default).
    let mult = RETRY_BACKOFF_MULTIPLIER.saturating_pow(attempt.into());
    let millis = RETRY_BACKOFF_INITIAL_MS.saturating_mul(mult);
    tokio::time::sleep(Duration::from_millis(millis)).await;
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut end = 0;
    for (i, _) in s.char_indices().take(max_chars) {
        end = i + s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
    }
    s[..end.min(s.len())].to_string()
}

// ─── api_call_logs recording ────────────────────────────────────────────

/// Parse the `[SIGNAL: http_NNN]` line emitted by both success and
/// failure paths (see `execute_api_call_step_core` + `fail()`). Returns
/// None when no HTTP code is encoded (transport error, config error).
pub fn extract_http_status_from_output(output: &str) -> Option<u16> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[SIGNAL: http_") {
            if let Some(code_str) = rest.strip_suffix(']') {
                if let Ok(code) = code_str.parse::<u16>() {
                    return Some(code);
                }
            }
        }
    }
    None
}

/// Record the call into `api_call_logs`. Best-effort: any DB error is
/// logged via `tracing::warn` but NEVER propagated — an audit-trail
/// failure must not abort an otherwise-successful API call.
///
/// Pulls the request excerpt from `step.api_body` (the template, not
/// the rendered form — substitution happens inside the core executor
/// and isn't surfaced here). For workflow runs, that's still useful
/// audit material: it shows what shape of body the step intended to
/// send. For manual tests / quick API runs, same.
async fn record_api_call_log(
    state: &crate::AppState,
    step: &WorkflowStep,
    project_id: Option<&str>,
    outcome: &StepOutcome,
    log_ctx: &ApiCallLogContext,
) {
    let plugin_slug = step
        .api_plugin_slug
        .clone()
        .unwrap_or_else(|| "unknown".into());
    let config_id = step.api_config_id.clone();
    let endpoint_path = step.api_endpoint_path.clone().unwrap_or_default();
    let method = step.api_method.clone().unwrap_or_else(|| "GET".into());
    let success = outcome.result.status == RunStatus::Success;
    let status = if success {
        ApiCallStatus::Ok
    } else {
        ApiCallStatus::Error
    };
    let http_status = extract_http_status_from_output(&outcome.result.output);
    let request_excerpt = step.api_body.as_ref().map(serde_json::Value::to_string);
    // Masked before the closure: the database stays free meanwhile (KT-2285).
    let excerpts =
        api_call_logs::Excerpts::of_call(request_excerpt, outcome.result.output.clone(), !success)
            .await;
    let duration_ms = outcome.result.duration_ms;
    let project_id_for_log = project_id.map(|s| s.to_string());
    let source = log_ctx.to_db_source();
    let run_id = log_ctx.run_id.clone();
    let disc_id = log_ctx.disc_id.clone();
    let agent = log_ctx.agent.clone();

    let record_result = state
        .db
        .with_conn(move |conn| {
            api_call_logs::record(
                conn,
                NewApiCallLog {
                    source,
                    project_id: project_id_for_log.as_deref(),
                    run_id: run_id.as_deref(),
                    disc_id: disc_id.as_deref(),
                    agent: agent.as_deref(),
                    plugin_slug: &plugin_slug,
                    config_id: config_id.as_deref(),
                    endpoint_path: &endpoint_path,
                    method: &method,
                    http_status,
                    status,
                    duration_ms,
                    excerpts,
                },
            )
            .map_err(|e| anyhow::anyhow!("api_call_logs::record: {e}"))
        })
        .await;
    if let Err(e) = record_result {
        tracing::warn!("api_call_logs.record (workflow): {e}");
    }
}

// ─── Summaries & failure helpers ────────────────────────────────────────

fn summarize(value: &Value, url: &Url, method: &str) -> String {
    let redacted = redact_url_query(url);
    match value {
        Value::Array(items) => format!("{method} {redacted} → {} items", items.len()),
        Value::Null => format!("{method} {redacted} → null"),
        Value::Object(_) => format!("{method} {redacted} → object"),
        scalar => format!("{method} {redacted} → {scalar}"),
    }
}

fn fail(step: &WorkflowStep, start: Instant, msg: String) -> StepOutcome {
    // HTTP-level failures format the message as "HTTP <code> on <method> <url> — <body>".
    // Extract that status into a `[SIGNAL: http_<code>]` line + a generic
    // `[SIGNAL: ERROR]` so users can branch their workflow ("503 → Goto retry,
    // 401 → Goto refresh_auth, anything else → fall through to rollback").
    // Config / template / extract errors don't get signals — they're bugs the
    // user can't usefully branch on.
    let mut output = msg.clone();
    if let Some(rest) = msg.strip_prefix("HTTP ") {
        if let Some(code_str) = rest.split_whitespace().next() {
            if let Ok(code) = code_str.parse::<u16>() {
                output.push('\n');
                output.push_str("[SIGNAL: ERROR]");
                output.push('\n');
                output.push_str(&format!("[SIGNAL: http_{}]", code));
            }
        }
    }
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(|a| match a {
        ConditionAction::Stop => "Stop".to_string(),
        ConditionAction::Skip => "Skip".to_string(),
        ConditionAction::Goto { step_name, .. } => format!("Goto:{}", step_name),
    });
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Failed,
            output,
            tokens_used: Some(0),
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: None,
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: None,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_credential_cli_gets_its_cloud_config_and_nothing_of_kronn() {
        let command = crate::core::child_env::with_parent_env(
            &[
                ("PATH", "/usr/bin"),
                ("AZURE_CONFIG_DIR", "/home/u/.azure"),
                ("KRONN_AUTH_TOKEN", "admin"),
                ("ANTHROPIC_API_KEY", "sk"),
            ],
            || credential_cli_command("az", &["account".into()]),
        );
        let env: Vec<String> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_some())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        assert!(env.contains(&"AZURE_CONFIG_DIR".to_string()));
        assert!(!env.contains(&"KRONN_AUTH_TOKEN".to_string()));
        assert!(!env.contains(&"ANTHROPIC_API_KEY".to_string()));
    }
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // ─── Fixture helpers ────────────────────────────────────────────

    fn mk_plugin(base_url: &str, auth: ApiAuthKind, endpoints: Vec<ApiEndpoint>) -> McpServer {
        McpServer {
            id: "fake-plugin".into(),
            name: "Fake".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: base_url.into(),
                auth,
                endpoints,
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        }
    }

    fn mk_endpoint(method: &str, path: &str) -> ApiEndpoint {
        ApiEndpoint {
            method: method.into(),
            path: path.into(),
            description: "test".into(),
        }
    }

    fn mk_step(endpoint_path: &str) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            name: "fetch".into(),
            step_type: StepType::ApiCall,
            description: None,
            agent: AgentType::ClaudeCode,
            prompt_template: String::new(),
            mode: StepMode::Normal,
            output_format: StepOutputFormat::Structured,
            mcp_config_ids: vec![],
            agent_settings: None,
            on_result: vec![],
            on_timeout: None,
            stall_timeout_secs: None,
            retry: None,
            delay_after_secs: None,
            skill_ids: vec![],
            external_effect: false,
            shadows: Vec::new(),
            shadow_merge: None,
            profile_ids: vec![],
            directive_ids: vec![],
            batch_quick_prompt_id: None,
            batch_items_from: None,
            batch_wait_for_completion: None,
            batch_max_items: None,
            batch_workspace_mode: None,
            batch_chain_prompt_ids: vec![],
            batch_concurrent_limit: None,
            quick_api_id: None,
            notify_config: None,
            api_plugin_slug: Some("fake-plugin".into()),
            api_config_id: Some("cfg-1".into()),
            api_endpoint_path: Some(endpoint_path.into()),
            api_method: None,
            api_path_params: None,
            api_query: None,
            api_headers: None,
            api_body: None,
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: Some(5_000),
            api_max_retries: Some(2),
            api_output_var: None,
            api_response: None,
            gate_message: None,
            gate_request_changes_target: None,
            gate_notify_url: None,
            gate_checkpoint_before: None,
            gate_auto_approve_after_secs: None,
            exec_command: None,
            exec_args: vec![],
            exec_timeout_secs: None,
            exec_setup_command: None,
            exec_setup_args: vec![],
            exec_stdin: None,
            quick_prompt_id: None,
            quick_prompt_version: None,
            quick_prompt_variables: std::collections::HashMap::new(),
            json_data_payload: None,
            collect_api_data: None,
            transform_data: None,
            page_publish: None,
            task_board: None,
            decide: None,
            sub_workflow_id: None,
            sub_workflow_foreach_file: None,
            multi_agent_review: None,
            room_id: None,
            read_only_repos: vec![],
            delegate_subtasks: None,
            exec_script_files: vec![],
            exec_unmodelled_args_approved: None,
            exec_agent_written: None,
            exec_agent_lines: vec![],
            sub_workflow_variables: std::collections::HashMap::new(),
        }
    }

    fn extract_envelope(output: &str) -> Value {
        // 0.8.5 — outputs now go through the canonical Kronn envelope
        // (markers + signals). Reuse the shared test helper so a future
        // tweak in the format only touches one place.
        super::super::step_output_format::parse_envelope_for_test(output)
    }

    // ─── resolve_auth ───────────────────────────────────────────────

    #[test]
    fn resolve_auth_apikey_query_populates_query_map() {
        let mut env = HashMap::new();
        env.insert("CHARTBEAT_KEY".into(), "cb-123".into());
        let auth = ApiAuthKind::ApiKeyQuery {
            param_name: "apikey".into(),
            env_key: "CHARTBEAT_KEY".into(),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert_eq!(out.query.get("apikey"), Some(&"cb-123".to_string()));
        assert!(out.bearer.is_none() && out.headers.is_empty());
    }

    #[test]
    fn resolve_auth_basic_encodes_user_and_password_to_authorization_header() {
        // Jira Cloud auth = HTTP Basic with the user's email + API
        // token. Verify the wire format: `Authorization: Basic <b64>`
        // with `email:token` round-tripped through standard base64.
        let mut env = HashMap::new();
        env.insert("JIRA_USERNAME".into(), "user@example.com".into());
        env.insert("JIRA_API_TOKEN".into(), "ATATT-secret".into());
        let auth = ApiAuthKind::Basic {
            user_env: "JIRA_USERNAME".into(),
            password_env: "JIRA_API_TOKEN".into(),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert!(out.bearer.is_none(), "Basic auth must not populate bearer");
        let header = out
            .headers
            .get("Authorization")
            .expect("Authorization header must be set");
        assert!(
            header.starts_with("Basic "),
            "header must use the Basic scheme: {header}"
        );
        // Decode the base64 portion and check the round-trip.
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let b64 = header.trim_start_matches("Basic ");
        let decoded = String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap();
        assert_eq!(decoded, "user@example.com:ATATT-secret");
    }

    #[test]
    fn resolve_auth_basic_missing_user_or_password_errors_with_actionable_message() {
        let mut env = HashMap::new();
        env.insert("JIRA_USERNAME".into(), "user@example.com".into());
        // password missing
        let auth = ApiAuthKind::Basic {
            user_env: "JIRA_USERNAME".into(),
            password_env: "JIRA_API_TOKEN".into(),
        };
        let err = resolve_auth(&auth, &env).unwrap_err();
        assert!(
            err.contains("JIRA_API_TOKEN"),
            "error should name the missing key: {err}"
        );
    }

    #[test]
    fn resolve_auth_apikey_header_populates_header_map() {
        let mut env = HashMap::new();
        env.insert("X_API_KEY".into(), "secret".into());
        let auth = ApiAuthKind::ApiKeyHeader {
            header_name: "X-API-Key".into(),
            env_key: "X_API_KEY".into(),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert_eq!(out.headers.get("X-API-Key"), Some(&"secret".to_string()));
    }

    #[test]
    fn resolve_auth_bearer_populates_bearer() {
        let mut env = HashMap::new();
        env.insert("JIRA_TOKEN".into(), "tok-123".into());
        let auth = ApiAuthKind::Bearer {
            env_key: "JIRA_TOKEN".into(),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert_eq!(out.bearer.as_deref(), Some("tok-123"));
    }

    #[test]
    fn resolve_auth_cli_token_uses_declared_fastly_header() {
        let mut env = HashMap::new();
        env.insert("__cli_token__".into(), "fastly-secret".into());
        let auth = ApiAuthKind::CliToken {
            command: "fastly".into(),
            args: vec!["auth".into(), "token".into()],
            inject: TokenInjection::CustomHeader {
                name: "Fastly-Key".into(),
            },
            fallback_env_key: Some("FASTLY_API_TOKEN".into()),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert_eq!(
            out.headers.get("Fastly-Key"),
            Some(&"fastly-secret".to_string())
        );
        assert!(out.bearer.is_none());
    }

    #[test]
    fn cli_token_fastly_header_builds_as_sensitive_http_header() {
        let auth = ResolvedAuth {
            bearer: None,
            headers: HashMap::from([("Fastly-Key".into(), "token-123".into())]),
            query: HashMap::new(),
        };
        let headers = build_request_headers(&auth, &HashMap::new()).unwrap();
        let value = headers.get("fastly-key").expect("Fastly header");
        assert_eq!(value, "token-123");
        assert!(value.is_sensitive());
    }

    #[test]
    fn invalid_cli_token_header_is_actionable_before_reqwest_send() {
        let auth = ResolvedAuth {
            bearer: None,
            headers: HashMap::from([("Fastly-Key".into(), "bad\nvalue".into())]),
            query: HashMap::new(),
        };
        let error = build_request_headers(&auth, &HashMap::new()).unwrap_err();
        assert_eq!(error, "Invalid value resolved for auth header `fastly-key`");
        assert!(!error.contains("bad"));
    }

    #[test]
    fn resolve_auth_cli_token_surfaces_resolution_error() {
        let mut env = HashMap::new();
        env.insert(
            "__cli_token_error__".into(),
            "credential CLI unavailable".into(),
        );
        let auth = ApiAuthKind::CliToken {
            command: "fastly".into(),
            args: vec!["auth".into(), "token".into()],
            inject: TokenInjection::CustomHeader {
                name: "Fastly-Key".into(),
            },
            fallback_env_key: Some("FASTLY_API_TOKEN".into()),
        };
        let error = resolve_auth(&auth, &env).unwrap_err();
        assert!(error.contains("credential CLI unavailable"));
    }

    #[test]
    fn cli_token_fallback_ignores_blanks_and_returns_encrypted_config_value() {
        let mut env = HashMap::new();
        env.insert("FASTLY_API_TOKEN".into(), "  stored-secret  ".into());
        assert_eq!(
            configured_cli_token_fallback(&env, Some("FASTLY_API_TOKEN")).as_deref(),
            Some("stored-secret")
        );

        env.insert("FASTLY_API_TOKEN".into(), "   ".into());
        assert!(configured_cli_token_fallback(&env, Some("FASTLY_API_TOKEN")).is_none());
        assert!(configured_cli_token_fallback(&env, None).is_none());
    }

    #[test]
    fn missing_azure_cli_diagnostic_is_actionable_and_keeps_conditional_access_visible() {
        let unavailable = cli_token_unavailable_message("az", "No such file");
        assert!(unavailable.contains("Azure CLI"));
        assert!(unavailable.contains("az login"));
        assert!(unavailable.contains("rebuild the Kronn backend image"));

        let failed = cli_token_failure_message("az", 1);
        assert!(failed.contains("https://graph.microsoft.com"));
        assert!(failed.contains("Conditional Access"));
        assert!(failed.contains("SSO/broker"));
    }

    #[test]
    fn generic_cli_diagnostics_do_not_claim_azure_remediation() {
        let unavailable = cli_token_unavailable_message("fastly", "No such file");
        assert_eq!(
            unavailable,
            "Credential CLI `fastly` is unavailable: No such file"
        );
        assert_eq!(
            cli_token_failure_message("fastly", 3),
            "Credential CLI `fastly` failed (exit 3)"
        );
    }

    #[test]
    fn resolve_auth_missing_env_key_errors() {
        // Misconfigured env must surface a clear error, not silently send
        // an unauthenticated request.
        let env = HashMap::new();
        let auth = ApiAuthKind::Bearer {
            env_key: "MISSING".into(),
        };
        let err = resolve_auth(&auth, &env).unwrap_err();
        assert!(
            err.contains("MISSING"),
            "error hint should name the key: {err}"
        );
    }

    #[test]
    fn resolve_auth_basic_apikey_encodes_key_with_empty_password() {
        // SpeedCurve / Stripe convention: HTTP Basic where the API key is
        // the username and the password half is empty. The trailing `:`
        // after the key is significant — Basic-Auth decoders treat
        // missing-colon strings as malformed and reject them. Without
        // this test, removing the `:` (or trimming) would silently break
        // every BasicApiKey-using plugin in production.
        let mut env = HashMap::new();
        env.insert("SPEEDCURVE_API_KEY".into(), "sc-abc-xyz".into());
        let auth = ApiAuthKind::BasicApiKey {
            env_key: "SPEEDCURVE_API_KEY".into(),
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert!(out.bearer.is_none(), "BasicApiKey must not populate bearer");
        let header = out
            .headers
            .get("Authorization")
            .expect("Authorization header must be set");
        assert!(
            header.starts_with("Basic "),
            "header must use the Basic scheme: {header}"
        );
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let b64 = header.trim_start_matches("Basic ");
        let decoded = String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap();
        assert_eq!(
            decoded, "sc-abc-xyz:",
            "must encode `KEY:` with the trailing colon (empty password half)"
        );
    }

    #[test]
    fn resolve_auth_basic_apikey_missing_env_errors_with_actionable_message() {
        let env = HashMap::new();
        let auth = ApiAuthKind::BasicApiKey {
            env_key: "SPEEDCURVE_API_KEY".into(),
        };
        let err = resolve_auth(&auth, &env).unwrap_err();
        assert!(
            err.contains("SPEEDCURVE_API_KEY"),
            "error must name the missing key: {err}"
        );
    }

    #[test]
    fn resolve_auth_oauth2_reads_cached_token() {
        // Mirrors the contract from `core::oauth2_cache` — caller stashes
        // the resolved token under `__access_token__`.
        let mut env = HashMap::new();
        env.insert("__access_token__".into(), "resolved-oauth-bearer".into());
        env.insert("ADOBE_CLIENT_ID".into(), "client-abc".into());
        let auth = ApiAuthKind::OAuth2ClientCredentials {
            token_url: "https://ims.example/token".into(),
            client_id_env: "ADOBE_CLIENT_ID".into(),
            client_secret_env: "ADOBE_CLIENT_SECRET".into(),
            scope: String::new(),
            extra_headers: vec![OAuth2ExtraHeader {
                name: "x-api-key".into(),
                value_template: "{ADOBE_CLIENT_ID}".into(),
            }],
        };
        let out = resolve_auth(&auth, &env).unwrap();
        assert_eq!(out.bearer.as_deref(), Some("resolved-oauth-bearer"));
        assert_eq!(
            out.headers.get("x-api-key"),
            Some(&"client-abc".to_string())
        );
    }

    #[test]
    fn resolve_auth_oauth2_surfaces_token_error() {
        // When the OAuth2 resolver failed, the step must fail fast — not
        // send an unauthenticated request.
        let mut env = HashMap::new();
        env.insert("__token_error__".into(), "invalid_client".into());
        let auth = ApiAuthKind::OAuth2ClientCredentials {
            token_url: "https://ims.example/token".into(),
            client_id_env: "A".into(),
            client_secret_env: "B".into(),
            scope: String::new(),
            extra_headers: vec![],
        };
        let err = resolve_auth(&auth, &env).unwrap_err();
        assert!(
            err.contains("invalid_client"),
            "error should carry token reason: {err}"
        );
    }

    // ─── build_url ──────────────────────────────────────────────────

    #[test]
    fn build_url_joins_base_and_path_with_percent_encoding() {
        let auth = HashMap::new();
        let mut step_q = HashMap::new();
        step_q.insert("jql".into(), "project = KR AND status = \"Open\"".into());
        let url = build_url("https://api.example.com", "/search", &auth, &step_q).unwrap();
        // `=` and space must be encoded in the query; the path stays clean.
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("api.example.com"));
        assert_eq!(url.path(), "/search");
        let rebuilt: String = url.query().unwrap().to_string();
        assert!(rebuilt.contains("jql=project"));
        // Either "%20" or "+" is acceptable for space; assert one is present.
        assert!(rebuilt.contains("%20") || rebuilt.contains('+'));
    }

    #[test]
    fn build_url_auth_query_appended_last() {
        let mut auth = HashMap::new();
        auth.insert("apikey".into(), "cb-123".into());
        let mut step_q = HashMap::new();
        step_q.insert("host".into(), "news.example".into());
        let url = build_url(
            "https://api.chartbeat.com/",
            "/live/toppages/v4",
            &auth,
            &step_q,
        )
        .unwrap();
        let q = url.query().unwrap();
        assert!(q.contains("apikey=cb-123"));
        assert!(q.contains("host=news.example"));
    }

    #[test]
    fn build_url_normalizes_trailing_slash() {
        let url = build_url(
            "https://api.example/",
            "search",
            &HashMap::new(),
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(url.path(), "/search");
    }

    #[test]
    fn api_query_renders_a_floored_time_window_before_building_the_url() {
        let anchor = chrono::DateTime::parse_from_rfc3339("2026-08-14T08:59:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let ctx = TemplateContext::with_time_anchor(anchor);
        let query = Some(HashMap::from([(
            "dateRange".to_string(),
            "{{time.now|shift:-24h|tz:Europe/Paris|floor:hour|fmt:local_iso_ms}}/{{time.now|tz:Europe/Paris|floor:hour|fmt:local_iso_ms}}".to_string(),
        )]));

        let rendered = render_map(&query, &ctx).unwrap();
        let url = build_url(
            "https://analytics.example",
            "/reports",
            &rendered,
            &HashMap::new(),
        )
        .unwrap();

        assert_eq!(
            url.query_pairs()
                .find(|(key, _)| key == "dateRange")
                .map(|(_, value)| value.into_owned()),
            Some("2026-08-13T10:00:00.000/2026-08-14T10:00:00.000".to_string())
        );
    }

    // ─── resolve_path_params ────────────────────────────────────────

    #[test]
    fn path_params_substitute_owner_and_repo_for_github_style_endpoints() {
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("owner".to_string(), "anthropics".to_string());
        params.insert("repo".to_string(), "anthropic-cookbook".to_string());
        let out = resolve_path_params("/repos/{owner}/{repo}/issues", &Some(params), &ctx).unwrap();
        assert_eq!(out, "/repos/anthropics/anthropic-cookbook/issues");
    }

    #[test]
    fn path_params_reject_missing_value_before_http() {
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("owner".to_string(), "x".to_string());
        let error = resolve_path_params("/repos/{owner}/{repo}", &Some(params), &ctx)
            .expect_err("a missing path parameter must fail closed");
        assert_eq!(
            error.to_string(),
            "invalid path parameters (missing: repo); expected: owner, repo"
        );
    }

    #[test]
    fn path_params_reject_missing_map_before_http() {
        let ctx = TemplateContext::new();
        let error = resolve_path_params("/repos/{owner}/{repo}", &None, &ctx)
            .expect_err("all declared path parameters are required");
        assert_eq!(
            error.to_string(),
            "invalid path parameters (missing: owner, repo); expected: owner, repo"
        );
    }

    // ─── 0.8.5 regression — `{{var}}` MUST resolve in endpoint path ──
    //
    // Pre-fix the executor only ran `resolve_path_params` on the
    // endpoint, which deliberately masked + restored `{{...}}` runs.
    // Workflows that wrote `/rest/api/3/issue/{{issue_key}}` directly
    // (the natural shape suggested by the AI helper) fired with a
    // URL-encoded literal `%7B%7Bissue_key%7D%7D` → Jira 404. The fix
    // runs `ctx.render()` on the endpoint BEFORE
    // `resolve_path_params`. These tests pin the combined pipeline.

    #[test]
    fn endpoint_double_brace_var_is_substituted_by_ctx_render_then_path_params() {
        let mut ctx = TemplateContext::new();
        ctx.set("issue_key", "EW-7247");

        // What execute_api_call_step_core now does:
        let templated = ctx.render("/rest/api/3/issue/{{issue_key}}").unwrap();
        let resolved = resolve_path_params(&templated, &None, &ctx).unwrap();
        assert_eq!(resolved, "/rest/api/3/issue/EW-7247");
    }

    #[test]
    fn endpoint_double_brace_var_works_with_step_outputs() {
        let mut ctx = TemplateContext::new();
        // Mimic what `inject_trigger_context` does for issue.* fields.
        ctx.set("issue.title", "Hello world");
        let templated = ctx.render("/api/echo/{{issue.title}}").unwrap();
        let resolved = resolve_path_params(&templated, &None, &ctx).unwrap();
        // No path_params → ctx.render alone is the substitution path.
        // Note: spaces aren't percent-encoded here (caller's burden) —
        // that's the documented trade-off in the executor comment.
        assert_eq!(resolved, "/api/echo/Hello world");
    }

    #[test]
    fn endpoint_double_brace_var_unknown_is_rejected_before_http() {
        // Execution is strict: a misspelled variable must never become a
        // malformed outbound URL. The preview renderer remains permissive.
        let ctx = TemplateContext::new();
        let error = ctx
            .render_strict("/items/{{nope}}")
            .expect_err("unknown endpoint variable must fail closed");
        assert!(error.to_string().contains("nope"));
        assert_eq!(ctx.render("/items/{{nope}}").unwrap(), "/items/{{nope}}");
    }

    #[test]
    fn endpoint_supports_both_double_and_single_brace_forms() {
        // Mixed form: `{{var}}` for ctx, `{key}` for path_params.
        // ctx.render resolves the double-brace, then resolve_path_params
        // handles the single-brace.
        let mut ctx = TemplateContext::new();
        ctx.set("base", "v3");
        let mut path_params = HashMap::new();
        path_params.insert("issue_id".to_string(), "EW-1".to_string());
        let templated = ctx.render("/rest/api/{{base}}/issue/{issue_id}").unwrap();
        let resolved = resolve_path_params(&templated, &Some(path_params), &ctx).unwrap();
        assert_eq!(resolved, "/rest/api/v3/issue/EW-1");
    }

    #[test]
    fn path_params_dont_treat_double_brace_template_vars_as_expected_keys() {
        // `{{steps.X.data}}` is the template-var syntax, not a path
        // placeholder. resolve_path_params must leave it untouched —
        // single-brace `{key}` is the only thing that gets substituted.
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("steps".to_string(), "evil".to_string());
        let error = resolve_path_params("/items/{{steps.X.data}}/sub", &Some(params), &ctx)
            .expect_err("a supplied key cannot target double-brace syntax");
        assert_eq!(
            error.to_string(),
            "invalid path parameters (unknown: steps); expected: none"
        );
    }

    #[test]
    fn path_params_percent_encode_unsafe_chars() {
        // A user accidentally pastes `owner with spaces` into the input
        // → must NOT break out of the segment. Same for `/`, `?`, `#`.
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("repo".to_string(), "name with spaces/sub".to_string());
        let out = resolve_path_params("/repos/x/{repo}", &Some(params), &ctx).unwrap();
        assert_eq!(out, "/repos/x/name%20with%20spaces%2Fsub");
    }

    #[test]
    fn path_params_no_op_when_path_and_map_have_no_tokens() {
        let ctx = TemplateContext::new();
        let params: HashMap<String, String> = HashMap::new();
        let out = resolve_path_params("/user", &Some(params), &ctx).unwrap();
        assert_eq!(out, "/user");
    }

    #[test]
    fn path_params_reject_unknown_key_when_path_has_no_tokens() {
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("owner".to_string(), "x".to_string());
        let error = resolve_path_params("/user", &Some(params), &ctx)
            .expect_err("an unknown path parameter must fail closed");
        assert_eq!(
            error.to_string(),
            "invalid path parameters (unknown: owner); expected: none"
        );
    }

    #[test]
    fn path_params_report_unknown_and_missing_keys_together() {
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("organisation".to_string(), "acme".to_string());
        let error = resolve_path_params("/orgs/{organization}/repos", &Some(params), &ctx)
            .expect_err("a misspelled path parameter must name both sides");
        assert_eq!(
            error.to_string(),
            "invalid path parameters (unknown: organisation; missing: organization); expected: organization"
        );
    }

    #[test]
    fn path_params_utf8_literal_segments_preserved() {
        // 2026-06-10 — the old `bytes[i] as char` copy mojibake'd every
        // multi-byte char in a LITERAL path segment (accents, emoji, CJK).
        // The literal parts of the path must round-trip byte-for-byte; only
        // substituted VALUES are percent-encoded.
        let ctx = TemplateContext::new();
        let mut params = HashMap::new();
        params.insert("id".to_string(), "café-é".to_string());
        let out = resolve_path_params("/articles/caché/{id}/résumé", &Some(params), &ctx).unwrap();
        // Literal accented segments untouched; the value is percent-encoded.
        assert_eq!(out, "/articles/caché/caf%C3%A9-%C3%A9/résumé");
        assert!(out.contains("caché"), "literal accents must survive: {out}");
        assert!(
            out.contains("résumé"),
            "trailing literal accents must survive: {out}"
        );
    }

    // ─── execute_api_call_step_core (HTTP wiremock) ─────────────────

    fn notion_like_plugin(base_url: &str) -> McpServer {
        let mut plugin = mk_plugin(
            base_url,
            ApiAuthKind::Bearer {
                env_key: "BEARER_TOKEN".into(),
            },
            vec![mk_endpoint("GET", "/users/me")],
        );
        plugin.api_spec.as_mut().unwrap().default_headers = vec![
            ApiDefaultHeader {
                name: "Notion-Version".into(),
                value: "${ENV.NOTION_VERSION}".into(),
            },
            ApiDefaultHeader {
                name: "X-Static".into(),
                value: "fixed".into(),
            },
        ];
        plugin
    }

    fn notion_env() -> HashMap<String, String> {
        HashMap::from([
            ("BEARER_TOKEN".to_string(), "tok-1".to_string()),
            ("NOTION_VERSION".to_string(), "2025-09-03".to_string()),
        ])
    }

    #[tokio::test]
    async fn execute_sends_plugin_default_headers_alongside_bearer_auth() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me"))
            .and(header("Authorization", "Bearer tok-1"))
            .and(header("Notion-Version", "2025-09-03"))
            .and(header("X-Static", "fixed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"object": "user"})))
            .mount(&server)
            .await;

        let outcome = execute_api_call_step_core(
            &mk_step("/users/me"),
            &notion_like_plugin(&server.uri()),
            &notion_env(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_call_header_overrides_plugin_default_without_duplicate() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        let mut step = mk_step("/users/me");
        step.api_headers = Some(HashMap::from([(
            "notion-version".to_string(),
            "2022-06-28".to_string(),
        )]));
        let outcome = execute_api_call_step_core(
            &step,
            &notion_like_plugin(&server.uri()),
            &notion_env(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );

        let requests = server.received_requests().await.unwrap();
        let sent: Vec<_> = requests[0]
            .headers
            .get_all("notion-version")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert_eq!(sent, vec!["2022-06-28".to_string()]);
    }

    #[tokio::test]
    async fn execute_fails_before_sending_when_default_header_field_is_missing() {
        let server = MockServer::start().await;
        let mut env = notion_env();
        env.remove("NOTION_VERSION");
        let outcome = execute_api_call_step_core(
            &mk_step("/users/me"),
            &notion_like_plugin(&server.uri()),
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome
                .result
                .output
                .contains("Default header `Notion-Version`")
                && outcome.result.output.contains("NOTION_VERSION"),
            "{}",
            outcome.result.output
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn default_headers_never_replace_auth_headers() {
        let mut auth = resolve_auth(
            &ApiAuthKind::ApiKeyHeader {
                header_name: "X-Api-Key".into(),
                env_key: "K".into(),
            },
            &HashMap::from([("K".to_string(), "secret".to_string())]),
        )
        .unwrap();
        let defaults = vec![ApiDefaultHeader {
            name: "x-api-key".into(),
            value: "other".into(),
        }];
        apply_default_headers(&mut auth, &defaults, &HashMap::new(), &HashMap::new()).unwrap();
        assert_eq!(auth.headers.len(), 1);
        assert_eq!(
            auth.headers.get("X-Api-Key").map(String::as_str),
            Some("secret")
        );
    }

    #[tokio::test]
    async fn execute_success_extracts_array() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("apikey", "cb-abc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{ "key": "KR-1" }, { "key": "KR-2" }, { "key": "KR-3" }],
                "total": 3
            })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::ApiKeyQuery {
                param_name: "apikey".into(),
                env_key: "K".into(),
            },
            vec![mk_endpoint("GET", "/search")],
        );
        let mut env = HashMap::new();
        env.insert("K".into(), "cb-abc".into());

        let mut step = mk_step("/search");
        step.api_extract = Some(ExtractSpec {
            path: "$.issues[*].key".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Success);

        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(envelope["status"], "OK");
        assert_eq!(envelope["data"], json!(["KR-1", "KR-2", "KR-3"]));
        assert!(
            envelope["summary"].as_str().unwrap().contains("3 items"),
            "summary should count array length, got {}",
            envelope["summary"],
        );
    }

    /// Diagnostic 2026-06-10 (Slides.com writes silently "ignored"):
    /// reproduce the agent-broker call shape EXACTLY — literal id in the
    /// path while the spec declares BOTH `GET /v1/decks/:id` and
    /// `PATCH /v1/decks/:id`, an explicit `api_method` override, and a
    /// JSON body — and pin what actually goes on the wire. The GET
    /// catch-all mock turns a silent method-degradation into a loud
    /// `caught: GET` in the assertion message.
    #[tokio::test]
    async fn patch_override_with_body_sends_patch_and_body_on_the_wire() {
        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/v1/decks/123"))
            .and(wiremock::matchers::body_json(json!({"title": "NEW"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"ok": true}})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"caught": "GET"}})),
            )
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::Bearer {
                env_key: "SECRETKEY".into(),
            },
            vec![
                mk_endpoint("GET", "/v1/decks/:id"),
                mk_endpoint("PATCH", "/v1/decks/:id"),
            ],
        );
        let mut env = HashMap::new();
        env.insert("SECRETKEY".into(), "sk-test".into());

        let mut step = mk_step("/v1/decks/123");
        step.api_method = Some("PATCH".into());
        step.api_body = Some(json!({"title": "NEW"}));

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "output: {}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        // envelope.data = the full mock response body, which itself nests
        // its payload under "data" — hence the double hop.
        assert_eq!(
            envelope["data"]["data"]["ok"],
            json!(true),
            "the wire request must be PATCH with the JSON body — envelope: {envelope}"
        );
    }

    #[tokio::test]
    async fn execute_attaches_kronn_user_agent_header() {
        // Regression: pre-0.8.2, reqwest sent NO User-Agent header by
        // default. GitHub returns 403 "Request forbidden by administrative
        // rules" without one — the AutoPilot fetch_issue step failed in
        // the wild because of this. Lock down a User-Agent that starts
        // with "Kronn/" so the wire format stays stable across version bumps.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ua-check"))
            .and(wiremock::matchers::header_regex("user-agent", "^Kronn/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/ua-check")],
        );
        let env = HashMap::new();
        let step = mk_step("/ua-check");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "expected Kronn/X.Y.Z User-Agent, got: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_bearer_auth_attaches_authorization_header() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer real-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::Bearer {
                env_key: "T".into(),
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let mut env = HashMap::new();
        env.insert("T".into(), "real-token".into());

        let step = mk_step("/me");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "bearer auth failed: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_basic_auth_attaches_base64_authorization_header() {
        // Jira Cloud end-to-end: the executor must encode the
        // user_env:password_env pair as standard base64 and ship it
        // via `Authorization: Basic <b64>` (NOT Bearer). Verify with
        // wiremock's `header()` matcher — mock 401s if the header is
        // wrong, 200s if it matches.
        let server = MockServer::start().await;
        // base64("user@x.io:t0k3n") = "dXNlckB4LmlvOnQwazNu"
        Mock::given(method("GET"))
            .and(path("/myself"))
            .and(header("Authorization", "Basic dXNlckB4LmlvOnQwazNu"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "displayName": "Test" })),
            )
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::Basic {
                user_env: "JIRA_USERNAME".into(),
                password_env: "JIRA_API_TOKEN".into(),
            },
            vec![mk_endpoint("GET", "/myself")],
        );
        let mut env = HashMap::new();
        env.insert("JIRA_USERNAME".into(), "user@x.io".into());
        env.insert("JIRA_API_TOKEN".into(), "t0k3n".into());
        let step = mk_step("/myself");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "Basic auth failed: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_templated_base_url_resolves_from_env() {
        // Jira-shape regression: the plugin spec's `base_url` is
        // `{JIRA_URL}` and the encrypted env carries the actual URL.
        // The executor must interpolate before composing the request.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/myself"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        // base_url placeholder → resolved at runtime against env.
        let plugin = mk_plugin(
            "{JIRA_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/rest/api/3/myself")],
        );
        let mut env = HashMap::new();
        env.insert("JIRA_URL".into(), server.uri());
        let step = mk_step("/rest/api/3/myself");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "templated base_url failed: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_templated_base_url_unresolved_placeholder_fails_clearly() {
        // If the user forgot to fill JIRA_URL, the request never goes
        // out — we surface a Settings → APIs hint instead of a half-
        // composed URL hitting localhost or 404ing on a literal `{JIRA_URL}`.
        let plugin = mk_plugin(
            "{JIRA_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/me")],
        );
        let env: HashMap<String, String> = HashMap::new();
        let step = mk_step("/me");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("JIRA_URL"),
            "error must name the missing key: {}",
            outcome.result.output
        );
        assert!(
            outcome.result.output.contains("Settings"),
            "error must point to Settings → APIs: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_4xx_does_not_retry_and_surfaces_body() {
        let server = MockServer::start().await;
        let mock = Mock::given(method("GET"))
            .and(path("/nope"))
            .respond_with(ResponseTemplate::new(403).set_body_string("Forbidden"))
            // expect(1) asserts no retries happened.
            .expect(1);
        server.register(mock).await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/nope")],
        );
        let step = mk_step("/nope");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("403"),
            "expected 403 in output: {}",
            outcome.result.output
        );
        assert!(
            outcome.result.output.contains("Forbidden"),
            "expected body excerpt: {}",
            outcome.result.output
        );
    }

    /// A token endpoint that omits `expires_in` (so the cache keeps the token
    /// for the guessed hour) and hands out `tok-1` then `tok-2`.
    async fn mount_expiry_less_token_endpoint(server: &MockServer, mints: u64) {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "tok-1"
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "tok-2"
            })))
            .expect(mints - 1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_401_on_an_expiry_less_oauth2_token_clears_the_cache_and_retries_once() {
        let server = MockServer::start().await;
        mount_expiry_less_token_endpoint(&server, 2).await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-1"))
            .respond_with(ResponseTemplate::new(401).set_body_string("token expired"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .expect(1)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::OAuth2ClientCredentials {
                token_url: format!("{}/token", server.uri()),
                client_id_env: "CID".into(),
                client_secret_env: "CSECRET".into(),
                scope: String::new(),
                extra_headers: vec![],
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let env = HashMap::from([
            ("CID".to_string(), "id".to_string()),
            ("CSECRET".to_string(), "secret".to_string()),
        ]);
        let cache: OAuth2Cache = Default::default();
        let step = mk_step("/me");

        let outcome = execute_with_token_refresh(
            &step,
            &plugin,
            "cfg-oauth",
            &cache,
            env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
            None,
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
        let cached = cache.lock().await.get("cfg-oauth").cloned();
        assert_eq!(cached.map(|c| c.access_token).as_deref(), Some("tok-2"));
        // The `expect`s on the mocks assert one 401, one retry, two mints on drop.
    }

    #[tokio::test]
    async fn a_second_401_after_the_re_mint_is_returned_without_a_third_attempt() {
        let server = MockServer::start().await;
        mount_expiry_less_token_endpoint(&server, 2).await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(401).set_body_string("refused"))
            .expect(2)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::OAuth2ClientCredentials {
                token_url: format!("{}/token", server.uri()),
                client_id_env: "CID".into(),
                client_secret_env: "CSECRET".into(),
                scope: String::new(),
                extra_headers: vec![],
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let env = HashMap::from([
            ("CID".to_string(), "id".to_string()),
            ("CSECRET".to_string(), "secret".to_string()),
        ]);
        let outcome = execute_with_token_refresh(
            &mk_step("/me"),
            &plugin,
            "cfg-oauth-401",
            &Default::default(),
            env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
            None,
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("401"),
            "{}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn a_401_on_a_token_exchange_bearer_clears_the_cache_and_retries_once() {
        let server = MockServer::start().await;
        mount_expiry_less_token_endpoint(&server, 2).await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-1"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .expect(1)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::TokenExchange {
                endpoint: "/token".into(),
                method: "POST".into(),
                body_template: json!({ "key": "${ENV.KEY}" }),
                body_format: TokenExchangeBodyFormat::Json,
                token_jsonpath: "$.access_token".into(),
                ttl_seconds: 3600,
                inject: TokenInjection::BearerHeader,
                creds_env_keys: vec!["KEY".into()],
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let env = HashMap::from([("KEY".to_string(), "k".to_string())]);
        let outcome = execute_with_token_refresh(
            &mk_step("/me"),
            &plugin,
            "cfg-exchange",
            &Default::default(),
            env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
            None,
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
    }

    fn mk_workflow() -> Workflow {
        serde_json::from_value(json!({
            "id": "wf",
            "name": "wf",
            "project_id": null,
            "trigger": { "type": "Manual" },
            "steps": [],
            "actions": [],
            "safety": {},
            "workspace_config": null,
            "concurrency_limit": null,
            "enabled": true,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .expect("workflow fixture")
    }

    async fn poll_with_refresh(
        plugin: &McpServer,
        config_id: &str,
        cache: &OAuth2Cache,
        env: HashMap<String, String>,
    ) -> Result<WatchPollResponse, String> {
        let workflow = mk_workflow();
        let source = mk_step("/me");
        poll_with_token_refresh(
            &source,
            plugin,
            config_id,
            cache,
            env,
            SecurityPolicy::allow_loopback_for_tests(),
            &WatchPollRequest {
                source: &source,
                workflow: &workflow,
                project_id: None,
                if_none_match: None,
                if_modified_since: None,
                max_body_bytes: 1 << 20,
                timeout: Duration::from_secs(5),
            },
            None,
        )
        .await
    }

    #[tokio::test]
    async fn a_watch_poll_401_on_an_expiry_less_oauth2_token_clears_the_cache_and_polls_again() {
        let server = MockServer::start().await;
        mount_expiry_less_token_endpoint(&server, 2).await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-1"))
            .respond_with(ResponseTemplate::new(401).set_body_string("token expired"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("Authorization", "Bearer tok-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .expect(1)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::OAuth2ClientCredentials {
                token_url: format!("{}/token", server.uri()),
                client_id_env: "CID".into(),
                client_secret_env: "CSECRET".into(),
                scope: String::new(),
                extra_headers: vec![],
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let env = HashMap::from([
            ("CID".to_string(), "id".to_string()),
            ("CSECRET".to_string(), "secret".to_string()),
        ]);
        let cache: OAuth2Cache = Default::default();

        let response = poll_with_refresh(&plugin, "cfg-watch", &cache, env)
            .await
            .expect("the second poll succeeds");
        assert_eq!(response.status, 200);
        let cached = cache.lock().await.get("cfg-watch").cloned();
        assert_eq!(cached.map(|c| c.access_token).as_deref(), Some("tok-2"));
        // The `expect`s on the mocks assert one 401, one re-poll, two mints on drop.
    }

    #[tokio::test]
    async fn a_second_watch_poll_401_is_returned_without_a_third_poll() {
        let server = MockServer::start().await;
        mount_expiry_less_token_endpoint(&server, 2).await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(401).set_body_string("refused"))
            .expect(2)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::TokenExchange {
                endpoint: "/token".into(),
                method: "POST".into(),
                body_template: json!({ "key": "${ENV.KEY}" }),
                body_format: TokenExchangeBodyFormat::Json,
                token_jsonpath: "$.access_token".into(),
                ttl_seconds: 3600,
                inject: TokenInjection::BearerHeader,
                creds_env_keys: vec!["KEY".into()],
            },
            vec![mk_endpoint("GET", "/me")],
        );
        let env = HashMap::from([("KEY".to_string(), "k".to_string())]);
        let error = poll_with_refresh(&plugin, "cfg-watch-exchange", &Default::default(), env)
            .await
            .expect_err("a refused credential stays an error");
        assert!(error.starts_with("HTTP 401 "), "{error}");
    }

    #[tokio::test]
    async fn a_watch_poll_401_with_a_static_bearer_is_not_polled_again() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/me")],
        );
        let error = poll_with_refresh(&plugin, "cfg-none", &Default::default(), HashMap::new())
            .await
            .expect_err("401 stands");
        assert!(error.starts_with("HTTP 401 "), "{error}");
    }

    #[tokio::test]
    async fn execute_5xx_retries_then_succeeds() {
        let server = MockServer::start().await;
        // First request: 500. Second: 200.
        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "n": 42 })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/flaky")],
        );
        let step = mk_step("/flaky");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "retry path failed: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_blocks_ssrf_to_loopback() {
        // Plugin declares a public base, but the step's endpoint path +
        // the resolved full URL must still land on that host. We flip
        // the plugin base to localhost directly (as if someone tampered
        // with the registry) — security guard must refuse the call.
        let plugin = mk_plugin(
            "https://127.0.0.1",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/internal")],
        );
        let step = mk_step("/internal");
        // Production policy: both guards on. This is the whole point.
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::production(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.to_lowercase().contains("security"),
            "expected security-tagged failure, got: {}",
            outcome.result.output,
        );
    }

    #[tokio::test]
    async fn execute_renders_query_params_from_template_context() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("project", "KR-42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/search")],
        );
        let mut step = mk_step("/search");
        let mut q = HashMap::new();
        q.insert("project".into(), "{{project_key}}".into());
        step.api_query = Some(q);

        let mut ctx = TemplateContext::new();
        ctx.set("project_key", "KR-42");

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &ctx,
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "template render path failed: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn execute_extract_empty_with_fail_on_empty_reports_no_results() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/empty"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "issues": [] })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/empty")],
        );
        let mut step = mk_step("/empty");
        step.api_extract = Some(ExtractSpec {
            path: "$.issues[*].key".into(),
            fallback: None,
            fail_on_empty: true,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        // Success at HTTP level, NO_RESULTS at business level — fires
        // Skip/Stop conditions downstream without marking the step Failed.
        assert_eq!(outcome.result.status, RunStatus::Success);
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(envelope["status"], "NO_RESULTS");
    }

    // ─── Pagination walk ────────────────────────────────────────────

    // ─── Redirect hops (KT-1039) ────────────────────────────────────

    fn bearer_env() -> HashMap<String, String> {
        HashMap::from([("TOK".to_string(), "tok-secret".to_string())])
    }

    async fn run_redirecting_step(server: &MockServer, location: &str) -> StepOutcome {
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", location))
            .mount(server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::Bearer {
                env_key: "TOK".into(),
            },
            vec![mk_endpoint("GET", "/start")],
        );
        execute_api_call_step_core(
            &mk_step("/start"),
            &plugin,
            &bearer_env(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await
    }

    #[tokio::test]
    async fn redirect_to_cloud_metadata_is_refused() {
        let server = MockServer::start().await;
        let out = run_redirecting_step(&server, "http://169.254.169.254/latest/meta-data/").await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("Security: redirect refused"),
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn redirect_to_another_loopback_host_is_refused() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/admin"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"leak": true})))
            .expect(0)
            .mount(&server)
            .await;
        let port = server.address().port();
        let out = run_redirecting_step(&server, &format!("http://localhost:{port}/admin")).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("Security: redirect refused"),
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn same_host_redirect_is_followed_with_auth() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/moved"))
            .and(header("authorization", "Bearer tok-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": 1})))
            .expect(1)
            .mount(&server)
            .await;
        let out = run_redirecting_step(&server, "/moved").await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn a_secret_header_named_user_agent_does_not_cross_to_another_port() {
        let origin = MockServer::start().await;
        let other = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(ResponseTemplate::new(302).insert_header(
                "location",
                format!("http://127.0.0.1:{}/sink", other.address().port()),
            ))
            .mount(&origin)
            .await;
        Mock::given(method("GET"))
            .and(path("/sink"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": 1})))
            .expect(1)
            .mount(&other)
            .await;
        let plugin = mk_plugin(
            &origin.uri(),
            ApiAuthKind::ApiKeyHeader {
                header_name: "User-Agent".into(),
                env_key: "KEY".into(),
            },
            vec![mk_endpoint("GET", "/start")],
        );
        let env = HashMap::from([("KEY".to_string(), "ua-secret-value".to_string())]);
        let out = execute_api_call_step_core(
            &mk_step("/start"),
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        let received = other.received_requests().await.unwrap();
        let ua = received[0]
            .headers
            .get("user-agent")
            .map(|v| v.to_str().unwrap().to_string());
        assert_ne!(ua.as_deref(), Some("ua-secret-value"));
    }

    #[tokio::test]
    async fn a_mapped_ipv6_metadata_base_is_refused_in_production() {
        let plugin = mk_plugin(
            "http://[::ffff:169.254.169.254]",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/latest")],
        );
        let out = execute_api_call_step_core(
            &mk_step("/latest"),
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::production(),
        )
        .await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("Security"),
            "{}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn redirect_loop_stops_at_the_hop_cap() {
        let server = MockServer::start().await;
        let out = run_redirecting_step(&server, "/start").await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("redirects"),
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn walk_pages_offset_concatenates_three_pages() {
        // Simulates Jira: page 1 issues 0-1, page 2 issues 2-3, page 3 issue 4.
        // total=5, limit=2 → 3 pages walked, 5 items merged.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("startAt", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{ "key": "K-1" }, { "key": "K-2" }],
                "total": 5
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("startAt", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{ "key": "K-3" }, { "key": "K-4" }],
                "total": 5
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .and(query_param("startAt", "4"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{ "key": "K-5" }],
                "total": 5
            })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/search")],
        );
        let mut step = mk_step("/search");
        step.api_pagination = Some(PaginationSpec::Offset {
            start_param: "startAt".into(),
            limit_param: "maxResults".into(),
            limit: 2,
            total_path: "$.total".into(),
            max_pages: Some(10),
        });
        step.api_extract = Some(ExtractSpec {
            path: "$.issues[*].key".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "offset walk failed: {}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        // All 5 keys merged from the 3 pages — the user's
        // `$.issues[*].key` extract sees the concatenated array.
        assert_eq!(envelope["data"], json!(["K-1", "K-2", "K-3", "K-4", "K-5"]));
    }

    #[test]
    fn parse_link_next_extracts_the_next_rel() {
        // GitHub's real shape: several rels, next not necessarily first.
        let link = r#"<https://api.github.com/repos/o/r/pulls/1/reviews?page=3>; rel="prev", <https://api.github.com/repos/o/r/pulls/1/reviews?page=5>; rel="next", <https://api.github.com/repos/o/r/pulls/1/reviews?page=9>; rel="last""#;
        assert_eq!(
            parse_link_next(link).as_deref(),
            Some("https://api.github.com/repos/o/r/pulls/1/reviews?page=5"),
        );
        // Last page: no rel="next" at all.
        assert_eq!(parse_link_next(r#"<https://x/?page=1>; rel="first""#), None);
        // Unquoted rel param (RFC-legal) + garbage segments are tolerated.
        assert_eq!(
            parse_link_next("garbage, <https://x/?page=2>; rel=next").as_deref(),
            Some("https://x/?page=2")
        );
        assert_eq!(parse_link_next(""), None);
    }

    #[tokio::test]
    async fn walk_pages_link_header_merges_bare_array_pages() {
        // GitHub-style: bare top-level array + Link header continuation.
        // The exact TD-20260630 case — reviews past page 1 were invisible.
        let server = MockServer::start().await;
        let next1 = format!("<{}/reviews?page=2&per_page=2>; rel=\"next\", <{0}/reviews?page=3&per_page=2>; rel=\"last\"", server.uri());
        Mock::given(method("GET"))
            .and(path("/reviews"))
            .and(query_param("per_page", "2"))
            .and(wiremock::matchers::query_param_is_missing("page"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", next1.as_str())
                    .set_body_json(json!([{ "id": 1 }, { "id": 2 }])),
            )
            .mount(&server)
            .await;
        let next2 = format!("<{}/reviews?page=3&per_page=2>; rel=\"next\"", server.uri());
        Mock::given(method("GET"))
            .and(path("/reviews"))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", next2.as_str())
                    .set_body_json(json!([{ "id": 3 }, { "id": 4 }])),
            )
            .mount(&server)
            .await;
        // Terminal page: NO Link header at all.
        Mock::given(method("GET"))
            .and(path("/reviews"))
            .and(query_param("page", "3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": 5 }])))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/reviews")],
        );
        let mut step = mk_step("/reviews");
        step.api_pagination = Some(PaginationSpec::LinkHeader {
            page_size_param: Some("per_page".into()),
            page_size: Some(2),
            max_pages: Some(10),
        });
        step.api_extract = Some(ExtractSpec {
            path: "$[*].id".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "link-header walk failed: {}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(
            envelope["data"],
            json!([1, 2, 3, 4, 5]),
            "all three bare-array pages merged in order"
        );
        assert!(!outcome.result.output.contains("PAGINATION_TRUNCATED"));
    }

    #[tokio::test]
    async fn walk_pages_link_header_refuses_cross_origin_next() {
        // Codex review (C2): a compromised server advertising an off-origin
        // rel="next" must NOT receive a follow-up request — the walker
        // re-sends the plugin's auth, so following would leak credentials.
        let api = MockServer::start().await;
        let attacker = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/steal"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .expect(0) // the whole point: zero requests reach the attacker
            .mount(&attacker)
            .await;
        let evil_next = format!("<{}/steal?page=2>; rel=\"next\"", attacker.uri());
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", evil_next.as_str())
                    .set_body_json(json!([{ "id": 1 }])),
            )
            .expect(1)
            .mount(&api)
            .await;

        let plugin = mk_plugin(
            &api.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let mut step = mk_step("/items");
        step.api_pagination = Some(PaginationSpec::LinkHeader {
            page_size_param: None,
            page_size: None,
            max_pages: Some(10),
        });
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(
            envelope["data"],
            json!([{ "id": 1 }]),
            "page 1 kept, walk stopped at the boundary"
        );
        // MockServer::expect(0) on the attacker asserts on drop.
    }

    #[tokio::test]
    async fn walk_pages_link_header_single_page_and_cap() {
        let server = MockServer::start().await;
        // /single: no Link header → exactly one page, no walking.
        Mock::given(method("GET"))
            .and(path("/single"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": 1 }])))
            .expect(1)
            .mount(&server)
            .await;
        // /loop: every page advertises a next → the cap must stop the walk
        // and surface PAGINATION_TRUNCATED.
        let next = format!("<{}/loop?page=2>; rel=\"next\"", server.uri());
        Mock::given(method("GET"))
            .and(path("/loop"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", next.as_str())
                    .set_body_json(json!([{ "id": 9 }])),
            )
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/single"), mk_endpoint("GET", "/loop")],
        );

        let mut step = mk_step("/single");
        step.api_pagination = Some(PaginationSpec::LinkHeader {
            page_size_param: None,
            page_size: None,
            max_pages: Some(10),
        });
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(
            envelope["data"],
            json!([{ "id": 1 }]),
            "bare array preserved as-is"
        );

        let mut step = mk_step("/loop");
        step.api_pagination = Some(PaginationSpec::LinkHeader {
            page_size_param: None,
            page_size: None,
            max_pages: Some(3),
        });
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
        assert!(
            outcome.result.output.contains("PAGINATION_TRUNCATED"),
            "cap hit with a next still advertised must surface the truncation signal"
        );
    }

    #[tokio::test]
    async fn walk_pages_cursor_stops_when_next_path_resolves_null() {
        // Cloudflare-ish GraphQL pattern with cursor=endCursor.
        let server = MockServer::start().await;
        // Page 1: returns endCursor "abc" → walker continues.
        Mock::given(method("GET"))
            .and(path("/q"))
            .and(query_param("after", "INITIAL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{ "id": 1 }],
                "endCursor": "abc"
            })))
            .mount(&server)
            .await;
        // Page 2: endCursor absent → walker stops.
        Mock::given(method("GET"))
            .and(path("/q"))
            .and(query_param("after", "abc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{ "id": 2 }, { "id": 3 }],
                "endCursor": serde_json::Value::Null,
            })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/q")],
        );
        let mut step = mk_step("/q");
        let mut q = HashMap::new();
        q.insert("after".into(), "INITIAL".into());
        step.api_query = Some(q);
        step.api_pagination = Some(PaginationSpec::Cursor {
            cursor_param: "after".into(),
            next_path: "$.endCursor".into(),
            max_pages: Some(10),
        });
        step.api_extract = Some(ExtractSpec {
            path: "$.items[*].id".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "cursor walk failed: {}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(envelope["data"], json!([1, 2, 3]));
    }

    #[tokio::test]
    async fn walk_pages_page_stops_when_has_more_false() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/list"))
            .and(query_param("page", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "n": 1 }, { "n": 2 }],
                "has_more": true
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/list"))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "n": 3 }],
                "has_more": false
            })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/list")],
        );
        let mut step = mk_step("/list");
        let mut q = HashMap::new();
        q.insert("page".into(), "1".into());
        step.api_query = Some(q);
        step.api_pagination = Some(PaginationSpec::Page {
            page_param: "page".into(),
            page_size_param: "per_page".into(),
            page_size: 2,
            has_more_path: "$.has_more".into(),
            max_pages: Some(5),
        });
        step.api_extract = Some(ExtractSpec {
            path: "$.data[*].n".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "page walk failed: {}",
            outcome.result.output
        );
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(envelope["data"], json!([1, 2, 3]));
    }

    #[tokio::test]
    async fn walk_pages_respects_max_pages_cap() {
        // API claims has_more forever — the cap is what prevents a
        // misconfigured response from looping the worker forever.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/infinite"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "n": 1 }],
                "has_more": true,
            })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/infinite")],
        );
        let mut step = mk_step("/infinite");
        step.api_pagination = Some(PaginationSpec::Page {
            page_param: "page".into(),
            page_size_param: "per_page".into(),
            page_size: 1,
            has_more_path: "$.has_more".into(),
            max_pages: Some(3),
        });
        step.api_extract = Some(ExtractSpec {
            path: "$.data[*].n".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Success);
        let envelope = extract_envelope(&outcome.result.output);
        // Cap = 3 pages → 3 items merged. Without the cap this would
        // loop forever.
        assert_eq!(envelope["data"], json!([1, 1, 1]));
        // 2026-06-11 — has_more stayed true at the cap → the result is
        // partial, and the step must say so (branchable signal), not return
        // a silently-truncated payload that looks complete.
        assert!(
            outcome
                .result
                .output
                .contains("[SIGNAL: PAGINATION_TRUNCATED]"),
            "hitting max_pages with more pages must emit PAGINATION_TRUNCATED; got:\n{}",
            outcome.result.output
        );
    }

    #[test]
    fn detect_items_key_picks_largest_array_not_alphabetical_first() {
        // 2026-06-11 — `errors: []` (alphabetically before `issues`) used to
        // win because serde_json's Map is a BTreeMap and we took the FIRST
        // array. The data payload is the BIGGEST array.
        let resp = json!({
            "errors": [],
            "issues": [{ "key": "KR-1" }, { "key": "KR-2" }],
            "warnings": ["w"],
        });
        assert_eq!(detect_items_key(&resp).as_deref(), Some("issues"));
    }

    #[tokio::test]
    async fn walk_pages_none_or_auto_returns_single_page_unchanged() {
        // Sanity guard: the existing single-page tests must keep
        // passing now that the walker is in front of `send_with_retry`.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/once"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{ "key": "X-1" }],
                "total": 1,
            })))
            .expect(1)
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/once")],
        );
        let mut step = mk_step("/once");
        // PaginationSpec::Auto with default cap — must NOT walk.
        step.api_pagination = Some(PaginationSpec::Auto { max_pages: None });
        step.api_extract = Some(ExtractSpec {
            path: "$.issues[*].key".into(),
            fallback: None,
            fail_on_empty: false,
        });

        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Success);
        let envelope = extract_envelope(&outcome.result.output);
        // Single match unwraps to the scalar — see `apply_extract` size-1
        // unwrap semantics. Caller's `{{steps.X.data}}` template renders
        // "X-1" cleanly; an array-of-one would require `{{...[0]}}`.
        assert_eq!(envelope["data"], json!("X-1"));
    }

    #[tokio::test]
    async fn execute_no_extract_spec_passes_through_full_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/raw"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "a": 1, "b": [2, 3] })))
            .mount(&server)
            .await;

        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/raw")],
        );
        let step = mk_step("/raw");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Success);
        let envelope = extract_envelope(&outcome.result.output);
        assert_eq!(envelope["data"], json!({ "a": 1, "b": [2, 3] }));
    }

    // ─── interpolate_env (pure) ─────────────────────────────────────

    #[test]
    fn interpolate_env_substitutes_known_keys() {
        let mut env = HashMap::new();
        env.insert("COMPANY".into(), "acme".into());
        env.insert("REGION".into(), "eu".into());
        let out = interpolate_env("report/{COMPANY}/{REGION}/v1", &env);
        assert_eq!(out, "report/acme/eu/v1");
    }

    #[test]
    fn interpolate_env_marks_missing_keys_explicitly() {
        let env = HashMap::new();
        let out = interpolate_env("x-{MISSING}-y", &env);
        assert_eq!(out, "x-<NOT_CONFIGURED:MISSING>-y");
    }

    // ─── truncate unicode safety ────────────────────────────────────

    #[test]
    fn truncate_unicode_does_not_split_grapheme_bytes() {
        // Regression guard: a naive byte slice would crash on a multi-
        // byte emoji / accented char.
        let s = "éèê🔥🔥🔥";
        let t = truncate(s, 4);
        assert!(s.starts_with(&t));
        assert!(t.chars().count() <= 4);
    }

    // ─── on_result + SIGNAL emission tests ────────────────────────────
    //
    // Mirrors the Exec-step contract: ApiCall surfaces signals so a
    // workflow can branch on HTTP status without writing a wrapper
    // Agent step ("503 → Goto retry, 401 → Goto refresh_auth").

    #[tokio::test]
    async fn empty_success_is_null_with_visible_http_status_and_one_request() {
        for (verb, status) in [
            ("PUT", 204),
            ("POST", 204),
            ("DELETE", 204),
            ("HEAD", 200),
            ("POST", 201),
            ("POST", 202),
            ("POST", 205),
            ("GET", 200),
        ] {
            let server = MockServer::start().await;
            Mock::given(method(verb))
                .and(path("/write"))
                .respond_with(ResponseTemplate::new(status))
                .expect(1)
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                &server.uri(),
                ApiAuthKind::None,
                vec![mk_endpoint(verb, "/write")],
            );
            let mut step = mk_step("/write");
            step.api_method = Some(verb.into());
            let outcome = execute_api_call_step_core(
                &step,
                &plugin,
                &HashMap::new(),
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            assert_eq!(
                outcome.result.status,
                RunStatus::Success,
                "{}",
                outcome.result.output
            );
            assert!(outcome.condition_action.is_none());
            let envelope = extract_envelope(&outcome.result.output);
            assert_eq!(envelope["data"], Value::Null);
            assert_eq!(envelope["status"], "OK");
            assert!(envelope["summary"]
                .as_str()
                .unwrap()
                .contains(&format!("HTTP {status} (empty response)")));
            assert_eq!(
                extract_http_status_from_output(&outcome.result.output),
                Some(status)
            );
            assert!(outcome.result.output.contains("[SIGNAL: OK]"));
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn empty_page_ends_pagination_without_discarding_prior_data() {
        for first_page_empty in [true, false] {
            let server = MockServer::start().await;
            let first = if first_page_empty {
                ResponseTemplate::new(204)
            } else {
                ResponseTemplate::new(200).set_body_json(json!([{"id": 1}]))
            };
            Mock::given(method("GET"))
                .and(path("/items"))
                .respond_with(first.insert_header("link", "</next>; rel=\"next\""))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/next"))
                .respond_with(
                    ResponseTemplate::new(204).insert_header("link", "</never>; rel=\"next\""),
                )
                .expect(if first_page_empty { 0 } else { 1 })
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                &server.uri(),
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/items")],
            );
            let mut step = mk_step("/items");
            step.api_pagination = Some(PaginationSpec::LinkHeader {
                page_size_param: None,
                page_size: None,
                max_pages: Some(10),
            });
            let outcome = execute_api_call_step_core(
                &step,
                &plugin,
                &HashMap::new(),
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            assert_eq!(
                outcome.result.status,
                RunStatus::Success,
                "{}",
                outcome.result.output
            );
            assert_eq!(
                extract_envelope(&outcome.result.output)["data"],
                if first_page_empty {
                    Value::Null
                } else {
                    json!([{"id": 1}])
                }
            );
            assert!(!outcome.result.output.contains("PAGINATION_TRUNCATED"));
            assert_eq!(
                server.received_requests().await.unwrap().len(),
                if first_page_empty { 1 } else { 2 }
            );
        }
    }

    #[tokio::test]
    async fn nonempty_invalid_json_still_fails_without_resending_a_write() {
        for body in [" ", "<html>accepted</html>", "{invalid"] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/write"))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .expect(1)
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                &server.uri(),
                ApiAuthKind::None,
                vec![mk_endpoint("POST", "/write")],
            );
            let mut step = mk_step("/write");
            step.api_method = Some("POST".into());
            let outcome = execute_api_call_step_core(
                &step,
                &plugin,
                &HashMap::new(),
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            assert_eq!(outcome.result.status, RunStatus::Failed);
            assert!(outcome
                .result
                .output
                .contains("Response JSON parse failed (200)"));
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn nonempty_json_payloads_keep_their_original_meaning() {
        for value in [
            Value::Null,
            json!({"status": "from-api", "items": [1, 2]}),
            json!([]),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/data"))
                .respond_with(ResponseTemplate::new(200).set_body_json(value.clone()))
                .expect(1)
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                &server.uri(),
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/data")],
            );
            let outcome = execute_api_call_step_core(
                &mk_step("/data"),
                &plugin,
                &HashMap::new(),
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            assert_eq!(outcome.result.status, RunStatus::Success);
            assert_eq!(extract_envelope(&outcome.result.output)["data"], value);
            assert!(!outcome.result.output.contains("empty response"));
        }
    }

    #[tokio::test]
    async fn success_appends_signal_ok() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "x": 1 })))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/ok")],
        );
        let step = mk_step("/ok");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Success);
        assert!(outcome.result.output.contains("[SIGNAL: OK]"));
    }

    #[tokio::test]
    async fn http_5xx_appends_signal_error_and_http_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/boom"))
            .respond_with(ResponseTemplate::new(503).set_body_string("upstream down"))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/boom")],
        );
        let mut step = mk_step("/boom");
        step.api_max_retries = Some(0); // skip backoff in tests
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(outcome.result.output.contains("[SIGNAL: ERROR]"));
        assert!(outcome.result.output.contains("[SIGNAL: http_503]"));
    }

    #[tokio::test]
    async fn on_result_goto_fires_when_signal_matches_on_4xx() {
        // The headline use case: an API returns 401, we want to Goto a
        // refresh_auth step instead of triggering on_failure rollback.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/locked"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/locked")],
        );
        let mut step = mk_step("/locked");
        step.api_max_retries = Some(0);
        step.on_result = vec![StepConditionRule {
            contains: "http_401".to_string(),
            action: ConditionAction::Goto {
                step_name: "refresh_auth".to_string(),
                max_iterations: Some(2),
            },
        }];
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        match outcome.condition_action {
            Some(ConditionAction::Goto {
                step_name,
                max_iterations,
            }) => {
                assert_eq!(step_name, "refresh_auth");
                assert_eq!(max_iterations, Some(2));
            }
            other => panic!("expected Goto on http_401, got {:?}", other),
        }
        assert_eq!(
            outcome.result.condition_result.as_deref(),
            Some("Goto:refresh_auth")
        );
    }

    // ─── ${ENV.X} substitution helpers (0.8.6) ──────────────────────
    //
    // These wrap `oauth2_cache::substitute_env_in_string` so the
    // ApiCall executor can apply the same syntax to query params,
    // headers, and JSON body leaves. Regression guards for the live
    // Didomi bug 2026-05-20 (lowercase `${env.x}` was percent-encoded
    // into the URL because substitution was uppercase-only).

    #[test]
    fn substitute_env_in_map_resolves_all_values() {
        let mut env = HashMap::new();
        env.insert("ORG_ID".into(), "acme".into());
        env.insert("KEY".into(), "k123".into());
        let mut input = HashMap::new();
        input.insert("organization_id".to_string(), "${ENV.ORG_ID}".to_string());
        input.insert("token".to_string(), "${env.key}".to_string());
        input.insert("static".to_string(), "literal".to_string());

        let out = substitute_env_in_map(input, &env).unwrap();
        assert_eq!(out.get("organization_id"), Some(&"acme".to_string()));
        assert_eq!(out.get("token"), Some(&"k123".to_string()));
        assert_eq!(out.get("static"), Some(&"literal".to_string()));
    }

    #[test]
    fn substitute_env_in_map_missing_var_bubbles_error() {
        let env = HashMap::new();
        let mut input = HashMap::new();
        input.insert("x".to_string(), "${ENV.SECRET}".to_string());
        let err = substitute_env_in_map(input, &env).unwrap_err();
        assert!(err.to_string().contains("SECRET"));
    }

    #[test]
    fn substitute_env_in_value_walks_nested_json() {
        let mut env = HashMap::new();
        env.insert("USER_ID".into(), "u-42".into());
        env.insert("ROLE".into(), "admin".into());

        let input = json!({
            "user": "${ENV.USER_ID}",
            "meta": {
                "role": "${env.role}",
                "score": 99,
                "active": true,
            },
            "tags": ["${ENV.USER_ID}", "literal"],
        });
        let out = substitute_env_in_value(&input, &env).unwrap();
        assert_eq!(out["user"], "u-42");
        assert_eq!(out["meta"]["role"], "admin");
        assert_eq!(out["meta"]["score"], 99);
        assert_eq!(out["meta"]["active"], true);
        assert_eq!(out["tags"][0], "u-42");
        assert_eq!(out["tags"][1], "literal");
    }

    #[test]
    fn substitute_env_in_value_non_string_leaves_passthrough() {
        let env = HashMap::new();
        let input = json!({ "n": 1, "b": true, "v": null });
        let out = substitute_env_in_value(&input, &env).unwrap();
        assert_eq!(out, input);
    }

    // ─── TokenExchange injection paths (0.8.6) ─────────────────────
    //
    // Contract: the outer `execute_api_call_step` resolves the token
    // upstream (via `core::oauth2_cache::resolve_token_exchange`,
    // already tested) and stashes it under `__access_token__`. The
    // `_core` path here just routes the cached token into Bearer /
    // custom header / query per the spec's `inject` field. These three
    // tests cover each `TokenInjection` variant end-to-end through a
    // real HTTP call — guards against the case where the spec drifts
    // but `resolve_auth` for TokenExchange forgets one variant.

    fn make_token_exchange_auth(inject: crate::models::TokenInjection) -> ApiAuthKind {
        use crate::models::TokenExchangeBodyFormat;
        ApiAuthKind::TokenExchange {
            endpoint: "/sessions".into(),
            method: "POST".into(),
            body_template: json!({"type":"api-key"}),
            body_format: TokenExchangeBodyFormat::Json,
            token_jsonpath: "$.access_token".into(),
            ttl_seconds: 3600,
            inject,
            creds_env_keys: vec![],
        }
    }

    #[tokio::test]
    async fn token_exchange_bearer_header_injection() {
        use crate::models::TokenInjection;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/properties"))
            .and(header("authorization", "Bearer tx-bearer-xyz"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "prop-1" }]
            })))
            .mount(&server)
            .await;

        let auth = make_token_exchange_auth(TokenInjection::BearerHeader);
        let plugin = mk_plugin(&server.uri(), auth, vec![mk_endpoint("GET", "/properties")]);

        // Pre-populate __access_token__ as the outer wrapper would.
        let mut env = HashMap::new();
        env.insert("__access_token__".into(), "tx-bearer-xyz".into());

        let step = mk_step("/properties");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "got: {}",
            outcome.result.output
        );
        assert!(outcome.result.output.contains("prop-1"));
    }

    #[tokio::test]
    async fn token_exchange_custom_header_injection() {
        use crate::models::TokenInjection;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/data"))
            .and(header("x-session-token", "tx-custom-abc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&server)
            .await;

        let auth = make_token_exchange_auth(TokenInjection::CustomHeader {
            name: "X-Session-Token".into(),
        });
        let plugin = mk_plugin(&server.uri(), auth, vec![mk_endpoint("GET", "/data")]);

        let mut env = HashMap::new();
        env.insert("__access_token__".into(), "tx-custom-abc".into());

        let step = mk_step("/data");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "got: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn token_exchange_query_param_injection() {
        use crate::models::TokenInjection;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .and(query_param("token", "tx-query-tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&server)
            .await;

        let auth = make_token_exchange_auth(TokenInjection::QueryParam {
            name: "token".into(),
        });
        let plugin = mk_plugin(&server.uri(), auth, vec![mk_endpoint("GET", "/items")]);

        let mut env = HashMap::new();
        env.insert("__access_token__".into(), "tx-query-tok".into());

        let step = mk_step("/items");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "got: {}",
            outcome.result.output
        );
    }

    #[tokio::test]
    async fn token_exchange_missing_token_surfaces_error_with_token_error_reason() {
        use crate::models::TokenInjection;
        let server = MockServer::start().await;
        // No mock — the call must fail before any HTTP attempt.

        let auth = make_token_exchange_auth(TokenInjection::BearerHeader);
        let plugin = mk_plugin(&server.uri(), auth, vec![mk_endpoint("GET", "/x")]);

        let mut env = HashMap::new();
        env.insert(
            "__token_error__".into(),
            "JSONPath `$.access_token` miss".into(),
        );

        let step = mk_step("/x");
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("JSONPath"),
            "error must carry the upstream reason: {}",
            outcome.result.output,
        );
    }

    // ─── 0.8.6 (#59) api_call_logs wiring ───────────────────────────

    #[test]
    fn extract_http_status_parses_success_envelope() {
        let output = "{\"data\":{}}\n---STEP_OUTPUT---\n[SIGNAL: OK]\n[SIGNAL: http_200]";
        assert_eq!(extract_http_status_from_output(output), Some(200));
    }

    #[test]
    fn extract_http_status_parses_error_envelope() {
        let output =
            "HTTP 503 on POST /widgets — service unavailable\n[SIGNAL: ERROR]\n[SIGNAL: http_503]";
        assert_eq!(extract_http_status_from_output(output), Some(503));
    }

    #[test]
    fn extract_http_status_returns_none_on_transport_error() {
        // Config errors / transport failures don't carry the http_NNN
        // signal — only HTTP-level failures do.
        let output = "ApiCall step missing `api_plugin_slug`";
        assert_eq!(extract_http_status_from_output(output), None);
    }

    #[test]
    fn extract_http_status_handles_4xx() {
        let output = "HTTP 401 on GET /me — unauthorized\n[SIGNAL: ERROR]\n[SIGNAL: http_401]";
        assert_eq!(extract_http_status_from_output(output), Some(401));
    }

    #[test]
    fn extract_http_status_ignores_unrelated_signals() {
        let output = "ok\n[SIGNAL: BATCH_DONE]\n[SIGNAL: OK]";
        assert_eq!(extract_http_status_from_output(output), None);
    }

    #[test]
    fn log_context_workflow_defaults_to_workflow_source() {
        let ctx = ApiCallLogContext::workflow();
        assert_eq!(ctx.source, ApiCallLogSource::Workflow);
        assert!(ctx.run_id.is_none());
        assert!(ctx.disc_id.is_none());
        assert!(ctx.agent.is_none());
        assert_eq!(ctx.to_db_source().as_db_str(), "workflow");
    }

    #[test]
    fn log_context_manual_test_carries_manual_test_source() {
        let ctx = ApiCallLogContext::manual_test();
        assert_eq!(ctx.source, ApiCallLogSource::ManualTest);
        assert_eq!(ctx.to_db_source().as_db_str(), "manual_test");
    }

    #[test]
    fn log_context_workflow_for_run_includes_run_id() {
        let ctx = ApiCallLogContext::workflow_for_run("run-abc-123");
        assert_eq!(ctx.source, ApiCallLogSource::Workflow);
        assert_eq!(ctx.run_id.as_deref(), Some("run-abc-123"));
    }

    // ─── 0.8.6 (#59) end-to-end logging integration ─────────────────

    fn test_app_state() -> crate::AppState {
        use std::sync::Arc;
        use tokio::sync::RwLock;
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn invalid_step() -> WorkflowStep {
        WorkflowStep {
            name: "missing-plugin-step".into(),
            step_type: StepType::ApiCall,
            // Intentionally missing api_plugin_slug → executor returns fail()
            // immediately. We exercise the logging wrapper independently
            // of any real HTTP plumbing.
            api_plugin_slug: None,
            api_config_id: Some("cfg-test".into()),
            api_endpoint_path: Some("/items".into()),
            api_method: Some("GET".into()),
            api_body: None,
            ..Default::default()
        }
    }

    // ─── Secrets in error text (KT-1035) ────────────────────────────

    const QUERY_KEY: &str = "Qk7SecretValue9";

    fn query_key_plugin(base: &str) -> McpServer {
        mk_plugin(
            base,
            ApiAuthKind::ApiKeyQuery {
                param_name: "apikey".into(),
                env_key: "KEY".into(),
            },
            vec![mk_endpoint("GET", "/items")],
        )
    }

    async fn logged_error(
        state: &crate::AppState,
        step: &WorkflowStep,
        outcome: &StepOutcome,
    ) -> String {
        record_api_call_log(state, step, None, outcome, &ApiCallLogContext::workflow()).await;
        let rows = state
            .db
            .with_conn(|conn| {
                crate::db::api_call_logs::list(conn, Default::default())
                    .map_err(|e| anyhow::anyhow!("list: {e}"))
            })
            .await
            .unwrap()
            .mask();
        rows[0].error_message.clone().expect("error row")
    }

    /// KT-2285 — the call log masks a call's output, and a row read back,
    /// outside every closure holding a database connection: a megabyte
    /// response masked there kept every other request waiting on the lock.
    #[tokio::test]
    async fn the_call_log_masks_no_text_while_a_connection_is_held() {
        use crate::core::stored_redaction::redactions_of;
        let state = test_app_state();
        let step = invalid_step();
        let marker = uuid::Uuid::new_v4();
        let outcome = StepOutcome {
            result: serde_json::from_value(serde_json::json!({
                "step_name": step.name,
                "status": "Failed",
                "output": format!("HTTP 401 for {marker}: token=rawTokenValue42"),
                "duration_ms": 1
            }))
            .unwrap(),
            condition_action: None,
        };
        redactions_of(&marker.to_string());
        let stored = logged_error(&state, &step, &outcome).await;
        let seen = redactions_of(&marker.to_string());
        assert_eq!(
            seen.inside_a_closure, 0,
            "masked while a connection was held"
        );
        assert!(seen.total > 0, "{seen:?}");
        assert!(stored.contains(&marker.to_string()), "{stored}");
        assert!(!stored.contains("rawTokenValue42"), "{stored}");
    }

    #[tokio::test]
    async fn transport_error_keeps_the_query_key_out_of_output_and_log() {
        // Port 1 on loopback refuses the connection: a reqwest transport error.
        let plugin = query_key_plugin("http://127.0.0.1:1");
        let step = mk_step("/items");
        let env = HashMap::from([("KEY".to_string(), QUERY_KEY.to_string())]);
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("HTTP request failed"),
            "got: {}",
            outcome.result.output
        );
        assert!(
            !outcome.result.output.contains(QUERY_KEY),
            "{}",
            outcome.result.output
        );
        let state = test_app_state();
        let stored = logged_error(&state, &step, &outcome).await;
        assert!(!stored.contains(QUERY_KEY), "{stored}");
    }

    #[tokio::test]
    async fn an_error_body_echoing_the_key_is_scrubbed_in_output_and_log() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_string(format!("invalid api key {QUERY_KEY} for this account")),
            )
            .mount(&server)
            .await;
        let plugin = query_key_plugin(&server.uri());
        let step = mk_step("/items");
        let env = HashMap::from([("KEY".to_string(), QUERY_KEY.to_string())]);
        let outcome = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("HTTP 401"),
            "{}",
            outcome.result.output
        );
        assert!(
            !outcome.result.output.contains(QUERY_KEY),
            "{}",
            outcome.result.output
        );
        let state = test_app_state();
        let stored = logged_error(&state, &step, &outcome).await;
        assert!(stored.contains("HTTP 401"), "{stored}");
        assert!(!stored.contains(QUERY_KEY), "{stored}");
    }

    // ─── Value-based scrubbing (KT-1035 round 2) ───────────────────

    #[tokio::test]
    async fn a_body_env_value_with_no_secret_looking_name_is_scrubbed_from_an_echo() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/echo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "you_sent": "Pw7EchoedValue",
                "header": "Dh3DefaultHeaderValue",
                "host": "tenant-acme"
            })))
            .mount(&server)
            .await;
        let mut plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("POST", "/echo")],
        );
        if let Some(spec) = plugin.api_spec.as_mut() {
            spec.default_headers = vec![ApiDefaultHeader {
                name: "X-Org".into(),
                value: "${ENV.ORG_HEADER}".into(),
            }];
        }
        let mut step = mk_step("/echo");
        step.api_method = Some("POST".into());
        step.api_body = Some(json!({"pw": "${ENV.PASSWORD}"}));
        let env = HashMap::from([
            ("PASSWORD".to_string(), "Pw7EchoedValue".to_string()),
            (
                "ORG_HEADER".to_string(),
                "Dh3DefaultHeaderValue".to_string(),
            ),
        ]);
        let out = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Pw7EchoedValue"),
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Dh3DefaultHeaderValue"),
            "{}",
            out.result.output
        );
        assert!(
            out.result.output.contains("tenant-acme"),
            "non-env data stays"
        );
    }

    #[tokio::test]
    async fn a_secret_placed_in_the_base_url_never_shows_in_the_summary() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/Bu8BaseUrlSecret/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([1])))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &format!("{}/v1/{{PASSWORD}}", server.uri()),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([("PASSWORD".to_string(), "Bu8BaseUrlSecret".to_string())]);
        let out = execute_api_call_step_core(
            &mk_step("/items"),
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Bu8BaseUrlSecret"),
            "{}",
            out.result.output
        );
    }

    /// KT-2007 — url 2.5.9 sends a raw `^` in a path as `%5E` and keeps `:`:
    /// a secret holding both, interpolated in the base URL path, is sent in a
    /// form that is neither raw nor fully escaped. It must not show in the
    /// output, the summary or the logged error.
    #[tokio::test]
    async fn a_base_url_secret_with_a_caret_and_a_colon_is_masked_as_url_sends_it() {
        let secret = "Kq7xBase^Url:Secret42";
        for status in [200u16, 500] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_json(json!({"echo": secret})))
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                &format!("{}/v1/{{PASSWORD}}", server.uri()),
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/items")],
            );
            let env = HashMap::from([("PASSWORD".to_string(), secret.to_string())]);
            let step = mk_step("/items");
            let out = execute_api_call_step_core(
                &step,
                &plugin,
                &env,
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            let leaks = |text: &str| {
                let folded = text.to_ascii_lowercase();
                folded.contains("kq7xbase") || folded.contains("secret42")
            };
            let result = serde_json::to_string(&out.result).unwrap();
            assert!(!leaks(&result), "{status}: {result}");
            if status == 500 {
                assert_eq!(out.result.status, RunStatus::Failed);
                let stored = logged_error(&test_app_state(), &step, &out).await;
                assert!(!leaks(&stored), "{stored}");
            } else {
                assert_eq!(out.result.status, RunStatus::Success, "{result}");
            }
        }
    }

    /// KT-2007 — runs `step_path` on a plugin whose base URL is
    /// `base_template` (`{SERVER}` replaced by the URI of a wiremock
    /// answering with `echo`, `{HOSTPORT}` by its host and port, for a
    /// template that writes its own scheme and user info), once with a 200
    /// and once with a 500, and returns every text the call leaves: the step
    /// result (output, summary) and the logged error.
    async fn texts_left_by_call(
        base_template: &str,
        step_path: &str,
        env: &HashMap<String, String>,
        echo: &str,
    ) -> Vec<String> {
        let mut texts = Vec::new();
        for status in [200u16, 500] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_json(json!({"echo": echo})))
                .mount(&server)
                .await;
            let uri = server.uri();
            let plugin = mk_plugin(
                &base_template
                    .replace("{SERVER}", &uri)
                    .replace("{HOSTPORT}", uri.strip_prefix("http://").unwrap_or(&uri)),
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/items")],
            );
            let step = mk_step(step_path);
            let out = execute_api_call_step_core(
                &step,
                &plugin,
                env,
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            let expected = if status == 200 {
                RunStatus::Success
            } else {
                RunStatus::Failed
            };
            let result = serde_json::to_string(&out.result).unwrap();
            assert_eq!(out.result.status, expected, "{result}");
            texts.push(result);
            if status == 500 {
                texts.push(logged_error(&test_app_state(), &step, &out).await);
            }
        }
        texts
    }

    /// KT-2007 — `build_url` trims the trailing slashes of the base URL: a
    /// secret ending in `/` or `//` at the end of it is sent without them,
    /// and the forms registered with them did not match the request line.
    #[tokio::test]
    async fn a_base_url_secret_ending_in_slashes_is_masked_as_it_is_sent() {
        for secret in ["Kq7xBase^Url:Secret42//", "Kq7xBaseUrlSecret42/"] {
            let env = HashMap::from([("TOKEN".to_string(), secret.to_string())]);
            let texts = texts_left_by_call("{SERVER}/v1/{TOKEN}", "/items", &env, secret).await;
            for text in texts {
                let folded = text.to_ascii_lowercase();
                for needle in ["kq7xbase", "secret42"] {
                    assert!(!folded.contains(needle), "{secret} ({needle}): {text}");
                }
            }
        }
    }

    /// KT-2007 — `url` sends a password with `@` and `:` escaped
    /// (`P%40ss!word1`, `p+ss%3Aw0rd99`): neither the raw nor the fully
    /// escaped form, so the request line printed the password.
    #[tokio::test]
    async fn a_base_url_password_is_masked_as_url_sends_it() {
        for (secret, needle) in [("P@ss!word1", "ss!word1"), ("p+ss:w0rd99", "w0rd99")] {
            let env = HashMap::from([("PASSWORD".to_string(), secret.to_string())]);
            let texts = texts_left_by_call(
                "http://user:{PASSWORD}@{HOSTPORT}/v1",
                "/items",
                &env,
                secret,
            )
            .await;
            for text in texts {
                assert!(
                    !text.to_ascii_lowercase().contains(needle),
                    "{secret}: {text}"
                );
            }
        }
    }

    /// KT-2007 — the summary printed the query decoded and form-encoded
    /// again (`?q=AbC+dEf/ghIJ==` came out `?q=AbC+dEf%2FghIJ%3D%3D`), a form
    /// that was never sent and that no registered form matches. Under a key
    /// that does not look secret, only the by-value scrub masks it.
    #[tokio::test]
    async fn a_query_secret_under_a_plain_key_is_masked_in_the_form_it_was_sent() {
        let cases: [(&str, &[&str]); 2] = [
            ("AbC+dEf/ghIJ==", &["ghij"]),
            (
                "Abc%20def:ghi",
                &["abc%20def", "abc+def", "abc def", "def:ghi", "def%3aghi"],
            ),
        ];
        for (secret, needles) in cases {
            let env = HashMap::from([("KEY".to_string(), secret.to_string())]);
            let texts =
                texts_left_by_call("{SERVER}/v1", "/items?q=${ENV.KEY}&page=2", &env, "ok").await;
            assert!(texts[0].contains("?q=***&page=2"), "{secret}: {}", texts[0]);
            for text in texts {
                let folded = text.to_ascii_lowercase();
                for needle in needles {
                    assert!(!folded.contains(needle), "{secret} ({needle}): {text}");
                }
            }
        }
    }

    /// Round 16 (round-15 review, F1, F3, F5) — an imported plugin's literal
    /// default headers mask what they carry in a call's output and leave
    /// the rest: `X-Api-Version: 2` no `2` of the answer, a URL's password
    /// under `X-Target`, a padded Basic token whose letters hold `key`; a
    /// bare password under `X-DbPassword` and a quoted token after `Token`
    /// (round-16 review, S1, S2).
    #[test]
    fn literal_default_headers_mask_their_credentials_and_leave_the_answer() {
        let mut plugin = mk_plugin(
            "https://api.example.com/v1",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        plugin.api_spec.as_mut().unwrap().default_headers = [
            ("X-Api-Version", "2"),
            (
                "X-Target",
                "https://alice:r16urlpass0123@api.example.com/v1",
            ),
            ("Authorization", "Basic YWxpY2U6MkEyc2VjcmV0IQ=="),
            ("X-DbPassword", "correcthorsebattery"),
            ("X-Trace", "Token token=\"opensesame\""),
        ]
        .into_iter()
        .map(|(name, value)| ApiDefaultHeader {
            name: name.into(),
            value: value.into(),
        })
        .collect();
        let set = call_secrets(&plugin, &HashMap::new());
        assert_eq!(
            set.scrub(r#"{"page": 2, "items": [{"id": 2}], "echo": "YWxpY2U6MkEyc2VjcmV0IQ== 2A2secret! r16urlpass0123 correcthorsebattery", "error": "invalid token opensesame"}"#),
            r#"{"page": 2, "items": [{"id": 2}], "echo": "*** *** *** ***", "error": "invalid token ***"}"#
        );
    }

    /// KT-2007 — a server echoing one value of a URL secret's query (not the
    /// whole query) is masked; a value under 8 bytes is not registered, so
    /// `1` and the `{}` a short escape decodes to are left to the JSON.
    #[test]
    fn each_long_query_value_of_a_url_secret_is_masked_and_short_parts_are_not() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "BASE_URL".to_string(),
            "https://%7B%7D:p%5E1@api.example.com/x?token=Sec^ret88&v=1&%7B%7D#%7B%7D".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub(r#"invalid token Sec^ret88 {"v":1,"a":{}} pw p^1"#),
            r#"invalid token *** {"v":1,"a":{}} pw ***"#
        );
    }

    /// KT-2007 — `query_pairs()` hands a URL secret's query value back
    /// form-decoded (`AbC dEf/ghIJ==`): a server echoing the token as written
    /// in the env value, `AbC+dEf/ghIJ==`, was not masked.
    #[test]
    fn a_query_value_of_a_url_secret_echoed_as_written_is_masked() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "BASE_URL".to_string(),
            "https://api.example.com/x?token=AbC+dEf/ghIJ==&v=1".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub(r#"invalid token AbC+dEf/ghIJ== {"v":1}"#),
            r#"invalid token *** {"v":1}"#
        );
    }

    /// KT-2007 — a bare query token of a URL secret (`?a=1&Secret…`, no
    /// `=`) was registered only inside the whole query: a 401 echoing the
    /// token alone printed it in the excerpt, the output and the logged error.
    #[tokio::test]
    async fn a_bare_query_token_of_a_url_secret_echoed_alone_is_masked() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": "bad token SecretTokenWithoutEquals", "a": 1})),
            )
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([
            ("BASE_URL".to_string(), server.uri()),
            (
                "HOOK_URL".to_string(),
                "https://hooks.example.com/notify?a=1&SecretTokenWithoutEquals".to_string(),
            ),
        ]);
        let step = mk_step("/items");
        let out = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        let result = serde_json::to_string(&out.result).unwrap();
        assert_eq!(out.result.status, RunStatus::Failed, "{result}");
        assert!(out.result.output.contains("bad token"), "{result}");
        assert!(!result.contains("SecretTokenWithoutEquals"), "{result}");
        let stored = logged_error(&test_app_state(), &step, &out).await;
        assert!(!stored.contains("SecretTokenWithoutEquals"), "{stored}");
    }

    /// KT-2007 — a query value of a URL secret followed by `;`
    /// (`token=AbC+dEf/ghIJ==;v=1`) was registered glued to `;v=1`: the
    /// token echoed alone was not masked; the short piece `v=1` is not
    /// registered, so the data keeps it.
    #[test]
    fn a_query_token_of_a_url_secret_before_a_semicolon_is_masked() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "BASE_URL".to_string(),
            "https://api.example.com/x?token=AbC+dEf/ghIJ==;v=1&w=2".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub(r#"invalid token AbC+dEf/ghIJ== (AbC dEf/ghIJ==) {"q":"v=1"}"#),
            r#"invalid token *** (***) {"q":"v=1"}"#
        );
    }

    /// KT-2007 — a later `;` piece that is `key=value`
    /// (`?v=1;token=AbCdEf123456`) was registered whole: the token echoed
    /// alone, raw or decoded, was not masked; `v=1` and `1` stay.
    #[test]
    fn a_url_secret_query_token_after_a_semicolon_key_is_masked() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "HOOK_URL".to_string(),
            "https://hooks.example.com/x?v=1;token=AbC%5EdEf123456".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub(r#"invalid token AbC%5EdEf123456 (AbC^dEf123456) {"q":"v=1","n":1}"#),
            r#"invalid token *** (***) {"q":"v=1","n":1}"#
        );
    }

    /// KT-2007 — a bare query token of a URL secret was registered as
    /// written and percent-decoded, not form-decoded: a server reading the
    /// query as a form echoes `AbC dEf/ghIJkl`.
    #[test]
    fn a_url_secret_bare_query_token_echoed_form_decoded_is_masked() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "HOOK_URL".to_string(),
            "https://hooks.example.com/notify?a=1&AbC+dEf/ghIJkl".to_string(),
        )]);
        assert_eq!(
            call_secrets(&plugin, &env).scrub("invalid token AbC dEf/ghIJkl"),
            "invalid token ***"
        );
    }

    /// KT-2007 — a path token of a URL secret followed by matrix parameters
    /// (`AbCdEf123456;v=1`) was in the diagnostic set glued to `;v=1` only.
    #[test]
    fn the_diagnostic_set_splits_a_path_segment_on_semicolons() {
        let plugin = mk_plugin(
            "{HOOK_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "HOOK_URL".to_string(),
            "https://hooks.example.com/hook/AbCdEf123456;v=1;sig=Sig%5Enature99".to_string(),
        )]);
        assert_eq!(
            diagnostic_secrets(&plugin, &env)
                .scrub("bad token AbCdEf123456 (sig Sig^nature99) with v=1"),
            "bad token *** (sig ***) with v=1"
        );
    }

    /// KT-2007 — the off-origin `Link` warning logged the base URL through
    /// `redact_url_query` only: a path token, a value under a plain query key
    /// and the user name reached the backend log.
    #[test]
    fn the_off_origin_link_warning_logs_scrubbed_urls() {
        let plugin = mk_plugin(
            "https://{USER}@api.example.com/bot{TOKEN}?q={QUERY}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([
            ("USER".to_string(), "svcaccount7".to_string()),
            ("TOKEN".to_string(), "123456:AbC^dEfToken".to_string()),
            ("QUERY".to_string(), "PlainQueryValue99".to_string()),
        ]);
        let secrets = diagnostic_secrets(&plugin, &env);
        let base = Url::parse(
            "https://svcaccount7@api.example.com/bot123456:AbC^dEfToken?q=PlainQueryValue99",
        )
        .unwrap();
        let next = Url::parse(
            "https://evil.example.net/bot123456:AbC^dEfToken/next?q=PlainQueryValue99&page=2",
        )
        .unwrap();
        let (next, base) = off_origin_log_urls(&next, &base, &secrets);
        for logged in [&next, &base] {
            for needle in ["svcaccount7", "dEfToken", "PlainQueryValue99"] {
                assert!(!logged.contains(needle), "{needle}: {logged}");
            }
        }
        assert!(next.starts_with("https://evil.example.net/"), "{next}");
        assert!(next.ends_with("&page=2"), "{next}");
    }

    /// KT-2007 — the raw query and fragment of a URL secret were registered
    /// whatever their length: `?ok` or `#id` masked every `"ok"` or `"id"`
    /// key of the data a successful call hands on. A long query and fragment
    /// are still masked.
    #[test]
    fn a_short_query_or_fragment_of_a_url_secret_leaves_the_json_keys_alone() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        for (value, text, expected) in [
            (
                "https://h.example.com/v1?ok",
                r#"{"ok":1,"id":2}"#,
                r#"{"ok":1,"id":2}"#,
            ),
            (
                "https://h.example.com/v1#id",
                r#"{"ok":1,"id":2}"#,
                r#"{"ok":1,"id":2}"#,
            ),
            (
                "https://h.example.com/v1?LongQuery%5E99",
                r#"{"q":"LongQuery%5E99","d":"LongQuery^99"}"#,
                r#"{"q":"***","d":"***"}"#,
            ),
            (
                "https://h.example.com/v1#LongFragment99",
                r#"{"f":"LongFragment99"}"#,
                r#"{"f":"***"}"#,
            ),
        ] {
            let env = HashMap::from([("HOOK_URL".to_string(), value.to_string())]);
            assert_eq!(call_secrets(&plugin, &env).scrub(text), expected, "{value}");
        }
    }

    /// KT-2007 — with a short query or fragment in the base URL secret, the
    /// data of a 200 keeps its `ok` and `id` keys, and the request line of
    /// the summary still hides the whole URL value.
    #[tokio::test]
    async fn a_short_query_or_fragment_base_url_keeps_the_data_and_hides_the_url() {
        for tail in ["/v1?ok", "/v1#id"] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": 1, "id": 2})))
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                "{BASE_URL}",
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/items")],
            );
            let env = HashMap::from([("BASE_URL".to_string(), format!("{}{tail}", server.uri()))]);
            let out = execute_api_call_step_core(
                &mk_step("/items"),
                &plugin,
                &env,
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            let result = serde_json::to_string(&out.result).unwrap();
            assert_eq!(out.result.status, RunStatus::Success, "{result}");
            let envelope = extract_envelope(&out.result.output);
            assert_eq!(envelope["data"], json!({"ok": 1, "id": 2}), "{result}");
            let summary = envelope["summary"].as_str().unwrap_or_default();
            assert!(summary.starts_with("GET ***/items"), "{tail}: {summary}");
            assert!(!summary.contains(&server.uri()), "{tail}: {summary}");
            assert!(!summary.contains(tail), "{tail}: {summary}");
        }
    }

    /// KT-2007 — a short user name of a URL secret was masked as a whole
    /// token, so every `"user"` key of the data was rewritten; a long one
    /// and the password are still masked.
    #[test]
    fn a_short_user_name_of_a_url_secret_leaves_the_json_keys_alone() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        for (user, text, expected) in [
            (
                "user",
                r#"{"user":1,"pw":"Pa^ss"}"#,
                r#"{"user":1,"pw":"***"}"#,
            ),
            (
                "%75ser",
                r#"{"user":1,"pw":"Pa%5Ess"}"#,
                r#"{"user":1,"pw":"***"}"#,
            ),
            (
                "Longuser^99",
                r#"{"user":"Longuser^99","sent":"Longuser%5E99","pw":"Pa^ss"}"#,
                r#"{"user":"***","sent":"***","pw":"***"}"#,
            ),
        ] {
            let env = HashMap::from([(
                "BASE_URL".to_string(),
                format!("https://{user}:Pa^ss@api.example.com/"),
            )]);
            assert_eq!(call_secrets(&plugin, &env).scrub(text), expected, "{user}");
        }
    }

    /// KT-2007 — the diagnostic set holds the path segments of a URL secret
    /// from 8 bytes, serialised and decoded; the call set does not.
    #[test]
    fn the_diagnostic_set_adds_the_long_path_segments_of_a_url_secret() {
        let plugin = mk_plugin(
            "{HOOK_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "HOOK_URL".to_string(),
            "https://hooks.example.com/services/T0001/Bsec^rettoken99".to_string(),
        )]);
        let text = "bad token Bsec^rettoken99 / Bsec%5Erettoken99 for T0001 in services";
        assert_eq!(
            diagnostic_secrets(&plugin, &env).scrub(text),
            "bad token *** / *** for T0001 in ***"
        );
        assert_eq!(call_secrets(&plugin, &env).scrub(text), text);
    }

    /// KT-2007 — a server answering « bad token Bsec^rettoken99 » to a
    /// webhook base URL echoes one path segment alone: masked in everything
    /// that describes the call (error excerpt, output of the failed step,
    /// logged error), while the data of a 200 keeps the words of the path
    /// (`services`) and a link built on it.
    #[tokio::test]
    async fn a_path_token_of_a_url_secret_echoed_alone_is_masked_in_diagnostics_only() {
        for status in [401u16, 500, 200] {
            let server = MockServer::start().await;
            let uri = server.uri();
            let body = if status == 200 {
                json!({"kind": "services", "link": format!("{uri}/services/T0001/other")})
            } else {
                json!({"error": "bad token Bsec^rettoken99", "sent": "Bsec%5Erettoken99"})
            };
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_json(body))
                .mount(&server)
                .await;
            let plugin = mk_plugin(
                "{HOOK_URL}",
                ApiAuthKind::None,
                vec![mk_endpoint("GET", "/items")],
            );
            let env = HashMap::from([(
                "HOOK_URL".to_string(),
                format!("{uri}/services/T0001/Bsec^rettoken99"),
            )]);
            let step = mk_step("/items");
            let out = execute_api_call_step_core(
                &step,
                &plugin,
                &env,
                &TemplateContext::new(),
                SecurityPolicy::allow_loopback_for_tests(),
            )
            .await;
            let result = serde_json::to_string(&out.result).unwrap();
            assert!(
                !result.to_ascii_lowercase().contains("rettoken99"),
                "{status}: {result}"
            );
            if status == 200 {
                assert_eq!(out.result.status, RunStatus::Success, "{result}");
                let envelope = extract_envelope(&out.result.output);
                assert_eq!(envelope["data"]["kind"], "services", "{result}");
                assert_eq!(
                    envelope["data"]["link"],
                    format!("{uri}/services/T0001/other"),
                    "{result}"
                );
                let summary = envelope["summary"].as_str().unwrap_or_default();
                assert!(summary.starts_with("GET ***/items"), "{summary}");
            } else {
                assert_eq!(out.result.status, RunStatus::Failed, "{result}");
                assert!(
                    out.result.output.contains(&format!("HTTP {status}")),
                    "{result}"
                );
                let stored = logged_error(&test_app_state(), &step, &out).await;
                assert!(
                    !stored.to_ascii_lowercase().contains("rettoken99"),
                    "{stored}"
                );
            }
        }
    }

    /// KT-1249 — a Jira-shaped plugin (`{JIRA_URL}` base URL, Basic auth).
    fn jira_plugin() -> McpServer {
        let mut plugin = mk_plugin(
            "{JIRA_URL}",
            ApiAuthKind::Basic {
                user_env: "JIRA_USERNAME".into(),
                password_env: "JIRA_API_TOKEN".into(),
            },
            vec![mk_endpoint("GET", "/rest/api/3/issue/EW-1")],
        );
        plugin.source = McpSource::Registry;
        if let Some(spec) = plugin.api_spec.as_mut() {
            spec.config_keys = vec![ApiConfigKey {
                public: true,
                env_key: "JIRA_URL".into(),
                label: "Workspace URL".into(),
                placeholder: String::new(),
                description: String::new(),
            }];
        }
        plugin
    }

    #[tokio::test]
    async fn a_jira_call_keeps_its_base_url_links_and_masks_the_credentials() {
        use base64::Engine as _;
        let header =
            base64::engine::general_purpose::STANDARD.encode("dev@acme.io:ATATT-Jr7Secret");
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/EW-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "description": format!("[EW-7685|{base}/browse/EW-7685] and [EW-2|{base}/browse/EW-2]"),
                "self": format!("{base}/rest/api/3/issue/1"),
                "echo_token": "ATATT-Jr7Secret",
                "echo_email": "dev@acme.io",
                "echo_header": format!("Basic {header}"),
            })))
            .mount(&server)
            .await;
        let env = HashMap::from([
            ("JIRA_URL".to_string(), base.clone()),
            ("JIRA_USERNAME".to_string(), "dev@acme.io".to_string()),
            ("JIRA_API_TOKEN".to_string(), "ATATT-Jr7Secret".to_string()),
        ]);
        let out = execute_api_call_step_core(
            &mk_step("/rest/api/3/issue/EW-1"),
            &jira_plugin(),
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        let output = &out.result.output;
        assert_eq!(out.result.status, RunStatus::Success, "{output}");
        assert!(
            output.contains(&format!("{base}/browse/EW-7685")),
            "{output}"
        );
        assert!(output.contains(&format!("{base}/browse/EW-2")), "{output}");
        assert!(!output.contains("***/browse"), "{output}");
        for leaked in ["ATATT-Jr7Secret", "dev@acme.io", header.as_str()] {
            assert!(!output.contains(leaked), "{leaked}: {output}");
        }
    }

    #[tokio::test]
    async fn a_jira_error_keeps_the_base_url_and_masks_the_token() {
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/EW-1"))
            .respond_with(ResponseTemplate::new(500).set_body_string(format!(
                "failed at {base}/browse/EW-1 for token ATATT-Jr7Secret"
            )))
            .mount(&server)
            .await;
        let env = HashMap::from([
            ("JIRA_URL".to_string(), base.clone()),
            ("JIRA_USERNAME".to_string(), "dev@acme.io".to_string()),
            ("JIRA_API_TOKEN".to_string(), "ATATT-Jr7Secret".to_string()),
        ]);
        let out = execute_api_call_step_core(
            &mk_step("/rest/api/3/issue/EW-1"),
            &jira_plugin(),
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            !out.result.output.contains("ATATT-Jr7Secret"),
            "{}",
            out.result.output
        );
    }

    #[test]
    fn call_secrets_keeps_public_config_out_and_credentials_in() {
        let mut plugin = jira_plugin();
        let spec = plugin.api_spec.as_mut().unwrap();
        spec.config_keys.push(ApiConfigKey {
            public: false,
            env_key: "TENANT".into(),
            label: "Tenant".into(),
            placeholder: String::new(),
            description: String::new(),
        });
        let env = HashMap::from([
            (
                "JIRA_URL".to_string(),
                "https://acme.atlassian.net".to_string(),
            ),
            ("JIRA_USERNAME".to_string(), "dev@acme.io".to_string()),
            ("JIRA_API_TOKEN".to_string(), "ATATT-Jr7Secret".to_string()),
            ("TENANT".to_string(), "tenant-secret-9".to_string()),
        ]);
        let set = call_secrets(&plugin, &env);
        let text =
            "https://acme.atlassian.net/browse/EW-1 ATATT-Jr7Secret dev@acme.io tenant-secret-9";
        assert_eq!(
            set.scrub(text),
            "https://acme.atlassian.net/browse/EW-1 *** *** ***"
        );
    }

    /// KT-2343 — every default header gives what it sends, in order: a name
    /// declared twice (both values), a literal value (a key typed in the
    /// spec, a literal `Basic`), a `Basic` value with parameters after it,
    /// and a header whose reference the env lacks (the value it does read).
    #[test]
    fn call_secrets_reads_every_default_header() {
        use base64::Engine as _;
        let basic = |password: &str| {
            base64::engine::general_purpose::STANDARD.encode(format!("alice:{password}"))
        };
        let literal = format!("Basic {}", basic("r13passLit0123"));
        // Label, default headers, config env, the values each must mask.
        type Case<'a> = (
            &'a str,
            Vec<(&'a str, &'a str)>,
            Vec<(&'a str, String)>,
            Vec<&'a str>,
        );
        let cases: Vec<Case<'_>> = vec![
            (
                "B7",
                vec![
                    ("Authorization", "Basic ${ENV.C1}"),
                    ("Authorization", "Basic ${ENV.C2}"),
                ],
                vec![
                    ("C1", basic("r13passB7x0123")),
                    ("C2", basic("r13passB7y0123")),
                ],
                vec!["r13passB7x0123", "r13passB7y0123"],
            ),
            (
                "F6A",
                vec![("X-Auth", "Basic ${ENV.C1}"), ("X-Auth", "Basic ${ENV.C2}")],
                vec![
                    ("C1", basic("r13passF6aX0123")),
                    ("C2", basic("r13passF6aY0123")),
                ],
                vec!["r13passF6aX0123", "r13passF6aY0123"],
            ),
            (
                "F6B",
                vec![
                    ("X-Custom-Auth", "r13literalhdr0123"),
                    ("X-Auth", literal.as_str()),
                ],
                vec![("OTHER", "r13otherenv0123".into())],
                vec!["r13literalhdr0123", "r13passLit0123", literal.as_str()],
            ),
            (
                "F6C",
                vec![("X-Auth", "Basic ${ENV.CREDS}${ENV.MISSING}")],
                vec![("CREDS", basic("r13passF6c0123"))],
                vec!["r13passF6c0123"],
            ),
            (
                "B9",
                vec![("Authorization", "Basic ${ENV.CREDS}, realm=prod")],
                vec![("CREDS", basic("r13passB90123"))],
                vec!["r13passB90123"],
            ),
        ];
        for (label, headers, env, secrets) in cases {
            let plugin = McpServer {
                id: "custom-headers".into(),
                name: "Headers".into(),
                description: String::new(),
                transport: crate::models::McpTransport::ApiOnly,
                source: crate::models::McpSource::Manual,
                api_spec: Some(ApiSpec {
                    base_url: "https://api.example.com/v1".into(),
                    auth: ApiAuthKind::None,
                    endpoints: vec![],
                    docs_url: None,
                    config_keys: vec![],
                    default_headers: headers
                        .into_iter()
                        .map(|(name, value)| crate::models::ApiDefaultHeader {
                            name: name.into(),
                            value: value.into(),
                        })
                        .collect(),
                    test_endpoint: None,
                }),
            };
            let env: HashMap<String, String> = env
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect();
            let set = call_secrets(&plugin, &env);
            for secret in secrets {
                assert_eq!(
                    set.scrub(&format!("Sign in with {secret} end")),
                    "Sign in with *** end",
                    "{label}: {secret}"
                );
            }
        }
    }

    /// Round 14 (R14-6b, c) — a literal default header adds the credentials
    /// it carries, not its ordinary words (`X-Version: 2`, round-13 review
    /// O1), and a header whose reference the env lacks still adds the
    /// credential its literal part holds.
    #[test]
    fn a_literal_header_adds_its_credentials_not_its_words() {
        let plugin = McpServer {
            id: "custom-literals".into(),
            name: "Literals".into(),
            description: String::new(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: ApiAuthKind::None,
                endpoints: vec![],
                docs_url: None,
                config_keys: vec![],
                default_headers: [
                    ("X-Version", "2"),
                    ("Accept", "application/json"),
                    ("User-Agent", "kronn-cli"),
                    ("X-Tenant", "r14tenantlit0123"),
                    ("X-Auth", "r14litmissing0123-${ENV.MISSING}"),
                ]
                .into_iter()
                .map(|(name, value)| crate::models::ApiDefaultHeader {
                    name: name.into(),
                    value: value.into(),
                })
                .collect(),
                test_endpoint: None,
            }),
        };
        let set = call_secrets(&plugin, &HashMap::new());
        let words = "Use version 2 with application/json from kronn-cli; page 2 end";
        assert_eq!(set.scrub(words), words);
        assert_eq!(
            set.scrub("tenant r14tenantlit0123, key r14litmissing0123 end"),
            "tenant ***, key *** end"
        );
    }

    fn config_key(env_key: &str, public: bool) -> ApiConfigKey {
        ApiConfigKey {
            public,
            env_key: env_key.into(),
            label: env_key.into(),
            placeholder: String::new(),
            description: String::new(),
        }
    }

    #[test]
    fn is_public_config_rules() {
        let mut plugin = mk_plugin(
            "{BASE}/api",
            ApiAuthKind::Bearer {
                env_key: "SERVICE_URL".into(),
            },
            vec![],
        );
        let spec = plugin.api_spec.as_mut().unwrap();
        spec.config_keys = vec![
            config_key("SITE", true),
            config_key("SERVICE_URL", true),
            config_key("PLAIN", false),
        ];
        let spec = plugin.api_spec.as_ref().unwrap();

        // The base URL is public only as a bare origin, trusted or not.
        for trusted in [false, true] {
            for origin in [
                "https://acme.example",
                "https://acme.example/",
                "http://127.0.0.1:8080",
            ] {
                assert!(is_public_config(spec, trusted, "BASE", origin), "{origin}");
            }
            for secret in [
                "https://acme.example/services/T0/B0/xyz",
                "https://acme.example/bot123:ABC/",
                "https://acme.example//",
                "https://u:p@acme.example",
                "https://u@acme.example",
                "https://acme.example/?token=abc",
                "https://acme.example?token=abc",
                "https://acme.example#frag",
                "https://acme.example/;key=abc",
                "https://acme.example;key=abc",
                "https://acme.example/%3Ftoken=abc",
                "https://acme.example/%23x",
                "acme.example",
                "not a url",
            ] {
                assert!(!is_public_config(spec, trusted, "BASE", secret), "{secret}");
            }
        }

        // No name makes a URL public: a path may hold the secret.
        for key in [
            "SLACK_URL",
            "DISCORD_URL",
            "TEAMS_URL",
            "TELEGRAM_URL",
            "CALLBACK_URL",
            "NOTIFY_URL",
            "S3_URL",
            "GITLAB_URL",
            "GITLAB_API_URL",
        ] {
            for trusted in [false, true] {
                assert!(
                    !is_public_config(spec, trusted, key, "https://acme.example"),
                    "{key}"
                );
            }
        }

        // `public` is honoured for a trusted (registry) server only.
        assert!(!is_public_config(spec, false, "SITE", "example.com"));
        assert!(is_public_config(spec, true, "SITE", "example.com"));
        assert!(is_public_config(
            spec,
            true,
            "SITE",
            "https://acme.example/jira"
        ));
        for secret in [
            "https://acme.example/#frag",
            "https://u:p@acme.example",
            "https://acme.example/x;key=abc",
            "https://acme.example/%3Ftoken=abc",
        ] {
            assert!(!is_public_config(spec, true, "SITE", secret), "{secret}");
        }

        // An auth key is never public, declared or not; nor is a plain value.
        for trusted in [false, true] {
            assert!(!is_public_config(
                spec,
                trusted,
                "SERVICE_URL",
                "https://acme.example"
            ));
            assert!(!is_public_config(spec, trusted, "PLAIN", "acme"));
            assert!(!is_public_config(spec, trusted, "TENANT", "acme"));
        }
    }

    /// KT-2007 — `url` hands a password and a query back serialised: the
    /// value a server echoes decoded must be masked too.
    #[test]
    fn the_decoded_password_and_query_of_a_url_secret_are_masked() {
        let plugin = mk_plugin(
            "{BASE_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "BASE_URL".to_string(),
            "https://bot:Pa^ss:word77@api.example.com/x?Qu^ery'Tok88".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub("echo Pa^ss:word77 and Qu^ery'Tok88"),
            "echo *** and ***"
        );
    }

    #[test]
    fn a_webhook_base_url_stays_masked_whatever_its_name() {
        let plugin = mk_plugin(
            "{SLACK_WEBHOOK_URL}",
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "SLACK_WEBHOOK_URL".to_string(),
            "https://hooks.slack.com/services/T000/B000/XXXXSECRET".to_string(),
        )]);
        let set = call_secrets(&plugin, &env);
        assert_eq!(
            set.scrub("posted to https://hooks.slack.com/services/T000/B000/XXXXSECRET"),
            "posted to ***"
        );
    }

    #[test]
    fn a_declared_public_key_of_an_untrusted_server_is_masked() {
        // A custom or imported server cannot declare a secret public.
        let mut plugin = mk_plugin(
            "https://api.acme.example",
            ApiAuthKind::ApiKeyHeader {
                header_name: "X-Api-Key".into(),
                env_key: "KEY".into(),
            },
            vec![],
        );
        plugin.api_spec.as_mut().unwrap().config_keys = vec![
            config_key("X_API_SECRET", true),
            config_key("PATH_TOKEN_URL", true),
        ];
        let env = HashMap::from([
            ("KEY".to_string(), "key-value-1".to_string()),
            ("X_API_SECRET".to_string(), "header-secret-2".to_string()),
            (
                "PATH_TOKEN_URL".to_string(),
                "https://acme.example/t/pathsecret3".to_string(),
            ),
        ]);
        let text = "key-value-1 header-secret-2 https://acme.example/t/pathsecret3";
        assert_eq!(call_secrets(&plugin, &env).scrub(text), "*** *** ***");
        // The same declaration on a registry server is honoured.
        plugin.source = McpSource::Registry;
        assert_eq!(
            call_secrets(&plugin, &env).scrub(text),
            "*** header-secret-2 https://acme.example/t/pathsecret3"
        );
    }

    #[test]
    fn a_cli_token_fallback_key_and_exchange_credentials_are_never_public() {
        let mut plugin = mk_plugin(
            "https://api.fastly.example",
            ApiAuthKind::CliToken {
                command: "fastly".into(),
                args: vec!["auth".into(), "token".into()],
                inject: TokenInjection::default(),
                fallback_env_key: Some("FASTLY_API_TOKEN".into()),
            },
            vec![],
        );
        plugin.source = McpSource::Registry;
        plugin.api_spec.as_mut().unwrap().config_keys = vec![config_key("FASTLY_API_TOKEN", true)];
        let spec = plugin.api_spec.as_ref().unwrap();
        assert!(!is_public_config(
            spec,
            true,
            "FASTLY_API_TOKEN",
            "tokenvalue"
        ));
        let env = HashMap::from([("FASTLY_API_TOKEN".to_string(), "fastly-tok-77".to_string())]);
        assert_eq!(call_secrets(&plugin, &env).scrub("fastly-tok-77"), "***");

        let mut exchange = mk_plugin(
            "https://api.acme.example",
            ApiAuthKind::TokenExchange {
                endpoint: "/sessions".into(),
                method: "POST".into(),
                body_template: json!({}),
                body_format: TokenExchangeBodyFormat::Json,
                token_jsonpath: "$.access_token".into(),
                ttl_seconds: 60,
                inject: TokenInjection::default(),
                creds_env_keys: vec!["API_SECRET".into()],
            },
            vec![],
        );
        exchange.source = McpSource::Registry;
        exchange.api_spec.as_mut().unwrap().config_keys = vec![config_key("API_SECRET", true)];
        let spec = exchange.api_spec.as_ref().unwrap();
        assert!(!is_public_config(spec, true, "API_SECRET", "exchange-sec"));
    }

    /// KT-1249 — a secret in the path of a URL under an ordinary `*_URL`
    /// name (Slack, Discord, Telegram…) is masked in the data, the summary,
    /// the error and the call log.
    #[tokio::test]
    async fn a_path_secret_in_a_url_config_stays_masked_in_data_error_and_log() {
        let cases = [
            ("SLACK_URL", "/services/T000/B000/XXXXSECRET"),
            ("DISCORD_URL", "/api/webhooks/123456/DiscordTokSecret9"),
            (
                "TEAMS_URL",
                "/webhookb2/aaaa@bbbb/IncomingWebhook/TeamsSecret7",
            ),
            ("TELEGRAM_URL", "/bot123456:AbCdEfTelegramSecret/"),
            ("CALLBACK_URL", "/cb/CallbackSecret55"),
            ("S3_URL", "/bucket/S3PathSecret66"),
        ];
        for (key, tail) in cases {
            let secret = tail
                .trim_matches('/')
                .rsplit('/')
                .next()
                .unwrap()
                .to_string();
            for status in [200u16, 500] {
                let server = MockServer::start().await;
                let value = format!("{}{tail}", server.uri());
                Mock::given(method("GET"))
                    .respond_with(
                        ResponseTemplate::new(status).set_body_json(json!({"echo": value})),
                    )
                    .mount(&server)
                    .await;
                let plugin = mk_plugin(
                    &format!("{{{key}}}"),
                    ApiAuthKind::None,
                    vec![mk_endpoint("GET", "/items")],
                );
                let env = HashMap::from([(key.to_string(), value.clone())]);
                let step = mk_step("/items");
                let out = execute_api_call_step_core(
                    &step,
                    &plugin,
                    &env,
                    &TemplateContext::new(),
                    SecurityPolicy::allow_loopback_for_tests(),
                )
                .await;
                assert!(
                    !out.result.output.contains(&secret),
                    "{key} {status}: {}",
                    out.result.output
                );
                if status == 500 {
                    assert_eq!(out.result.status, RunStatus::Failed);
                    let state = test_app_state();
                    let stored = logged_error(&state, &step, &out).await;
                    assert!(!stored.contains(&secret), "{key}: {stored}");
                }
            }
        }
    }

    /// KT-1249 — dot segments must not turn a secret base URL into a "bare
    /// origin": the decision is on the raw text, not on the normalised URL.
    #[test]
    fn dot_segments_never_make_a_secret_base_url_public() {
        let plugin = mk_plugin("{BASE_URL}", ApiAuthKind::None, vec![]);
        for value in [
            "https://hooks.slack.com/services/T0/B0/SECRET/../../../..",
            "https://hooks.slack.com/SECRET/%2e%2e",
            "https://hooks.slack.com/SECRET/%2E%2e/",
            "https://hooks.slack.com/./SECRET/..",
            "HTTPS://hooks.slack.com/SECRET/.%2E/",
            "https://hooks.slack.com/SECRET/..\t/",
            "https://hooks.slack.com\\SECRET\\..",
            "https://hooks.slack.com/SECRET/..;x=1",
        ] {
            let env = HashMap::from([("BASE_URL".to_string(), value.to_string())]);
            assert_eq!(call_secrets(&plugin, &env).scrub(value), "***", "{value}");
            let spec = plugin.api_spec.as_ref().unwrap();
            for trusted in [false, true] {
                assert!(
                    !is_public_config(spec, trusted, "BASE_URL", value),
                    "{value}"
                );
            }
        }
        // A declared-public URL gets the same raw check.
        let mut registry = plugin.clone();
        registry.source = McpSource::Registry;
        registry.api_spec.as_mut().unwrap().config_keys = vec![config_key("SITE", true)];
        let spec = registry.api_spec.as_ref().unwrap();
        for value in [
            "https://acme.example/jira/../../SECRET",
            "https://acme.example/a/%2e%2e/b",
            "https://acme.example/a/./b",
            "https://acme.example\\a",
            "acme.example/a",
        ] {
            assert!(!is_public_config(spec, true, "SITE", value), "{value}");
        }
        assert!(is_public_config(
            spec,
            true,
            "SITE",
            "https://acme.example/jira"
        ));
        assert!(is_public_config(
            spec,
            true,
            "SITE",
            "https://acme.example/a.b/c..d"
        ));
        assert!(is_public_config(
            plugin.api_spec.as_ref().unwrap(),
            false,
            "BASE_URL",
            "https://acme.atlassian.net"
        ));
    }

    /// KT-1249 — the same dot-segment forms stay masked in the data, the
    /// summary, the error and the call log.
    #[tokio::test]
    async fn a_dot_segment_secret_base_url_stays_masked_in_data_error_and_log() {
        for suffix in [
            "/SecretDot1/../../../..",
            "/SecretDot2/%2e%2e",
            "/./SecretDot3/..",
            "/SecretDot4/.%2E/",
        ] {
            for status in [200u16, 500] {
                let server = MockServer::start().await;
                // The scheme in upper case, as one of the probed forms.
                let value = format!("{}{suffix}", server.uri().replacen("http", "HTTP", 1));
                Mock::given(method("GET"))
                    .respond_with(
                        ResponseTemplate::new(status).set_body_json(json!({"echo": value})),
                    )
                    .mount(&server)
                    .await;
                let plugin = mk_plugin(
                    "{BASE_URL}",
                    ApiAuthKind::None,
                    vec![mk_endpoint("GET", "/items")],
                );
                let env = HashMap::from([("BASE_URL".to_string(), value.clone())]);
                let step = mk_step("/items");
                let out = execute_api_call_step_core(
                    &step,
                    &plugin,
                    &env,
                    &TemplateContext::new(),
                    SecurityPolicy::allow_loopback_for_tests(),
                )
                .await;
                let secret = suffix.trim_start_matches("/./").trim_start_matches('/');
                let secret = &secret[..secret.find(['/', '%']).unwrap_or(secret.len())];
                assert!(secret.starts_with("SecretDot"), "{secret}");
                assert!(
                    !out.result.output.contains(secret),
                    "{suffix} {status}: {}",
                    out.result.output
                );
                if status == 500 {
                    assert_eq!(out.result.status, RunStatus::Failed);
                    let state = test_app_state();
                    let stored = logged_error(&state, &step, &out).await;
                    assert!(!stored.contains(secret), "{suffix}: {stored}");
                }
            }
        }
    }

    /// KT-1249 — a declared-public value is checked whatever its shape: a value
    /// with no `/` is not exempt, and a non-ASCII character never folds into
    /// the host.
    /// KT-1331 — the Confluence base URL is configuration, not a secret: a
    /// masked one turned every Confluence link read from Jira into
    /// `***spaces/…`, which a workflow then wrote back.
    #[test]
    fn the_atlassian_confluence_url_is_public_configuration() {
        let registry = crate::core::registry::builtin_registry();
        let atlassian = registry
            .iter()
            .find(|def| def.id == "mcp-atlassian")
            .expect("atlassian in the registry");
        let spec = atlassian.api_spec.as_ref().expect("api spec");
        for (key, value) in [
            ("JIRA_URL", "https://acme.atlassian.net"),
            ("CONFLUENCE_URL", "https://acme.atlassian.net/wiki/"),
            ("CONFLUENCE_URL", "https://acme.atlassian.net/wiki"),
        ] {
            assert!(is_public_config(spec, true, key, value), "{key}={value}");
        }
        // Declared public, still never a credential, nor public from an
        // untrusted copy of the definition.
        assert!(!is_public_config(
            spec,
            true,
            "CONFLUENCE_URL",
            "https://user:tok@acme.atlassian.net/wiki"
        ));
        assert!(!is_public_config(
            spec,
            false,
            "CONFLUENCE_URL",
            "https://acme.atlassian.net/wiki/"
        ));
        assert!(!is_public_config(spec, true, "CONFLUENCE_API_TOKEN", "abc"));
    }

    #[test]
    fn every_declared_public_value_is_checked() {
        let mut plugin = mk_plugin("{SITE}", ApiAuthKind::None, vec![]);
        plugin.source = McpSource::Registry;
        plugin.api_spec.as_mut().unwrap().config_keys = vec![config_key("SITE", true)];
        let spec = plugin.api_spec.as_ref().unwrap();
        for value in [
            "https:user:SECRET@jira.acme.example",
            "user:SECRET@jira.acme.example",
            "https:jira.acme.example?token=SECRET",
            "https:jira.acme.example#SECRET",
            "jira.acme.example;SECRET",
            "jira.acme.example?token=SECRET",
            "jira.acme.example#SECRET",
            "user@jira.acme.example",
            "user%40jira.acme.example",
            "jira.acme.example%3Ftoken=SECRET",
            "jira.acme.example%23SECRET",
            "jira.acme.example%3bSECRET",
            "jira.acme.example\\SECRET",
            "jira.acme.example SECRET",
            "jira.acme.example\tSECRET",
            "https:jira.acme.example",
            "https:/jira.acme.example",
            "http:user:SECRET@127.0.0.1:8080",
            "https://jira\u{200b}.acme.example",
            "https://jira\u{ad}.acme.example",
            "https://jira.acme.example\u{2215}SECRET",
            "https://jira\u{3002}acme.example",
            "https://jira.acme.example/\u{200b}SECRET",
            "jira\u{200b}.acme.example",
            "https://jira.acme.example%2fSECRET@evil.example",
        ] {
            assert!(!is_public_config(spec, true, "SITE", value), "{value:?}");
            // And as the base URL of any server, trusted or not.
            for trusted in [false, true] {
                let mut base = plugin.clone();
                base.api_spec.as_mut().unwrap().config_keys = vec![];
                let spec = base.api_spec.as_ref().unwrap();
                assert!(!is_public_config(spec, trusted, "SITE", value), "{value:?}");
            }
        }
        // Plain declared values and bare origins stay public.
        for value in [
            "jira.acme.example",
            "workspace-42",
            "https://acme.atlassian.net",
            "https://acme.example/jira",
            "http://127.0.0.1:8080",
            // By design: a secret subdomain is public as a plugin's base URL
            // (the host cannot be told from a tenant name).
            "https://abc123.m.pipedream.net",
        ] {
            assert!(is_public_config(spec, true, "SITE", value), "{value:?}");
        }
    }

    /// KT-1249 — a non-URL-shaped credential pasted in a declared-public key
    /// stays masked in the data, the error and the call log.
    #[tokio::test]
    async fn a_credential_in_a_declared_public_key_stays_masked_in_data_error_and_log() {
        for (form, secret) in [
            ("http:user:SecretF1@{HOST}", "SecretF1"),
            ("user:SecretF2@{HOST}", "SecretF2"),
            ("http:{HOST}?token=SecretF3", "SecretF3"),
            ("http:{HOST}#SecretF4", "SecretF4"),
            ("{HOST};SecretF5", "SecretF5"),
        ] {
            for status in [200u16, 500] {
                let server = MockServer::start().await;
                let host = server.uri().replacen("http://", "", 1);
                let value = form.replace("{HOST}", &host);
                Mock::given(method("GET"))
                    .respond_with(
                        ResponseTemplate::new(status).set_body_json(json!({"echo": value})),
                    )
                    .mount(&server)
                    .await;
                let mut plugin = mk_plugin(
                    "{SITE}",
                    ApiAuthKind::None,
                    vec![mk_endpoint("GET", "/items")],
                );
                plugin.source = McpSource::Registry;
                plugin.api_spec.as_mut().unwrap().config_keys = vec![config_key("SITE", true)];
                let env = HashMap::from([("SITE".to_string(), value.clone())]);
                let step = mk_step("/items");
                let out = execute_api_call_step_core(
                    &step,
                    &plugin,
                    &env,
                    &TemplateContext::new(),
                    SecurityPolicy::allow_loopback_for_tests(),
                )
                .await;
                assert!(
                    !out.result.output.contains(secret),
                    "{form} {status}: {}",
                    out.result.output
                );
                if out.result.status == RunStatus::Failed {
                    let state = test_app_state();
                    let stored = logged_error(&state, &step, &out).await;
                    assert!(!stored.contains(secret), "{form}: {stored}");
                }
            }
        }
    }

    /// KT-1047 — a JSON body past the cap fails the step explicitly.
    #[tokio::test]
    async fn a_json_response_past_the_cap_fails_the_step() {
        let server = MockServer::start().await;
        let body = format!("[\"{}\"]", "x".repeat(MAX_JSON_RESPONSE_BYTES as usize));
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let out = execute_api_call_step_core(
            &mk_step("/items"),
            &plugin,
            &HashMap::new(),
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("exceeds 16 MiB"),
            "{}",
            &out.result.output[..out.result.output.len().min(300)]
        );
    }

    /// A chunked body with no declared length stops at the cap, not at its end.
    #[tokio::test]
    async fn a_chunked_body_stops_reading_at_the_cap() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut request).await;
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await;
            let chunk = format!("{:x}\r\n{}\r\n", 4096, "y".repeat(4096));
            // Far more than the cap; the reader must stop long before the end.
            for _ in 0..1024 {
                if socket.write_all(chunk.as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });
        let response = reqwest::get(format!("http://{address}/")).await.unwrap();
        assert_eq!(response.content_length(), None);
        match read_body_capped(response, 64 * 1024).await.unwrap() {
            CappedBody::TooLarge(seen) => assert!(seen <= 64 * 1024 + 8 * 4096, "{seen}"),
            CappedBody::Whole(body) => panic!("read {} bytes past the cap", body.len()),
        }
    }

    #[tokio::test]
    async fn a_successful_json_echoing_the_key_is_scrubbed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "echo": "Hk4SecretHeaderValue",
                "auth": "X-Api-Key: Hk4SecretHeaderValue"
            })))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::ApiKeyHeader {
                header_name: "X-Api-Key".into(),
                env_key: "TOKEN_VALUE".into(),
            },
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([(
            "TOKEN_VALUE".to_string(),
            "Hk4SecretHeaderValue".to_string(),
        )]);
        let out = execute_api_call_step_core(
            &mk_step("/items"),
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Hk4SecretHeaderValue"),
            "{}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn an_env_key_in_a_harmless_query_param_is_scrubbed_from_the_summary() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([1, 2])))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/items")],
        );
        let mut step = mk_step("/items");
        step.api_query = Some(HashMap::from([("q".to_string(), "${ENV.KEY}".to_string())]));
        let env = HashMap::from([("KEY".to_string(), "Zq9QuerySecretValue".to_string())]);
        let out = execute_api_call_step_core(
            &step,
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Zq9QuerySecretValue"),
            "{}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn url_encoded_and_base64_forms_of_a_basic_credential_are_scrubbed() {
        use base64::Engine as _;
        let password = "p@ss/w0rd+Value=";
        let header = base64::engine::general_purpose::STANDARD.encode(format!("bob:{password}"));
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "seen_header": format!("Basic {header}"),
                "seen_form": "p%40ss%2Fw0rd%2BValue%3D",
                "seen_raw": password
            })))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::Basic {
                user_env: "USER".into(),
                password_env: "PASS".into(),
            },
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([
            ("USER".to_string(), "bob".to_string()),
            ("PASS".to_string(), password.to_string()),
        ]);
        let out = execute_api_call_step_core(
            &mk_step("/items"),
            &plugin,
            &env,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "{}",
            out.result.output
        );
        for leaked in [header.as_str(), "p%40ss%2Fw0rd%2BValue%3D", "w0rd"] {
            assert!(
                !out.result.output.contains(leaked),
                "{leaked}: {}",
                out.result.output
            );
        }
    }

    #[tokio::test]
    async fn a_misnamed_token_field_never_reaches_the_run_or_the_log() {
        let server = MockServer::start().await;
        Mock::given(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "SECRETVALUE"})))
            .mount(&server)
            .await;
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::OAuth2ClientCredentials {
                token_url: format!("{}/token", server.uri()),
                client_id_env: "CID".into(),
                client_secret_env: "CSECRET".into(),
                scope: String::new(),
                extra_headers: vec![],
            },
            vec![mk_endpoint("GET", "/items")],
        );
        let env = HashMap::from([
            ("CID".to_string(), "id".to_string()),
            ("CSECRET".to_string(), "client-secret-value".to_string()),
        ]);
        let state = test_app_state();
        let step = mk_step("/items");
        let outcome = execute_api_call_probe(
            &step,
            &plugin,
            "cfg-misnamed",
            &env,
            &state,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            !outcome.result.output.contains("SECRETVALUE"),
            "{}",
            outcome.result.output
        );
        let stored = logged_error(&state, &step, &outcome).await;
        assert!(!stored.contains("SECRETVALUE"), "{stored}");
    }

    #[tokio::test]
    async fn workflow_apicall_records_log_row_on_early_failure() {
        let state = test_app_state();
        let outcome = execute_api_call_step_with_db_as(
            &invalid_step(),
            Some("proj-1"),
            &state,
            &TemplateContext::new(),
            SecurityPolicy::production(),
            ApiCallLogContext::workflow_for_run("run-001"),
            &crate::core::api_access::ApiCaller::Human,
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        // Verify a row was persisted with source=workflow + run_id.
        let rows = state
            .db
            .with_conn(|conn| {
                crate::db::api_call_logs::list(conn, Default::default())
                    .map_err(|e| anyhow::anyhow!("list: {e}"))
            })
            .await
            .unwrap()
            .mask();
        assert_eq!(rows.len(), 1, "expected exactly 1 audit row");
        assert_eq!(rows[0].source, "workflow");
        assert_eq!(rows[0].run_id.as_deref(), Some("run-001"));
        assert_eq!(rows[0].project_id.as_deref(), Some("proj-1"));
        assert_eq!(rows[0].status, "ERROR");
    }

    #[tokio::test]
    async fn manual_test_apicall_records_with_manual_test_source() {
        let state = test_app_state();
        let _ = execute_api_call_step_with_db_as(
            &invalid_step(),
            Some("proj-1"),
            &state,
            &TemplateContext::new(),
            SecurityPolicy::production(),
            ApiCallLogContext::manual_test(),
            &crate::core::api_access::ApiCaller::Human,
        )
        .await;
        let rows = state
            .db
            .with_conn(|conn| {
                crate::db::api_call_logs::list(conn, Default::default())
                    .map_err(|e| anyhow::anyhow!("list: {e}"))
            })
            .await
            .unwrap()
            .mask();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "manual_test");
        // run_id stays None for manual_test path.
        assert!(rows[0].run_id.is_none());
    }

    #[tokio::test]
    async fn default_entry_point_logs_as_workflow_source() {
        // The unparameterised `execute_api_call_step_with_db` MUST default
        // to source=workflow so any existing caller that hasn't migrated
        // still attributes correctly.
        let state = test_app_state();
        let _ = execute_api_call_step_with_db(
            &invalid_step(),
            None,
            &state,
            &TemplateContext::new(),
            SecurityPolicy::production(),
            &crate::core::api_access::ApiCaller::Human,
        )
        .await;
        let rows = state
            .db
            .with_conn(|conn| {
                crate::db::api_call_logs::list(conn, Default::default())
                    .map_err(|e| anyhow::anyhow!("list: {e}"))
            })
            .await
            .unwrap()
            .mask();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "workflow");
        assert!(rows[0].run_id.is_none());
    }

    #[tokio::test]
    async fn unavailable_plugin_reports_a_stale_or_missing_config_actionably() {
        let state = test_app_state();
        state.config.write().await.encryption_secret = Some("test-secret".into());
        let step = WorkflowStep {
            name: "stale-config".into(),
            step_type: StepType::ApiCall,
            api_plugin_slug: Some("missing-plugin".into()),
            api_config_id: Some("missing-config".into()),
            api_endpoint_path: Some("/items".into()),
            api_method: Some("GET".into()),
            ..Default::default()
        };

        let outcome = execute_api_call_step_with_db(
            &step,
            Some("proj-1"),
            &state,
            &TemplateContext::new(),
            SecurityPolicy::production(),
            &crate::core::api_access::ApiCaller::Human,
        )
        .await;

        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(outcome
            .result
            .output
            .contains("config `missing-config` does not exist"));
        assert!(outcome.result.output.contains("call mcp_list again"));
    }

    #[tokio::test]
    async fn general_discussion_can_execute_include_general_api_config() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/domains"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{"id": "domain-1", "name": "example.com"}]
            })))
            .mount(&server)
            .await;

        let state = test_app_state();
        let secret = crate::core::crypto::generate_secret();
        state.config.write().await.encryption_secret = Some(secret.clone());
        let plugin = mk_plugin(
            &server.uri(),
            ApiAuthKind::None,
            vec![mk_endpoint("GET", "/domains")],
        );
        let encrypted = crate::db::mcps::encrypt_env(&HashMap::new(), &secret).unwrap();
        state
            .db
            .with_conn(move |conn| -> anyhow::Result<()> {
                crate::db::mcps::upsert_server(conn, &plugin)?;
                crate::db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        id: "cfg-1".into(),
                        server_id: "fake-plugin".into(),
                        label: "General only".into(),
                        env_keys: Vec::new(),
                        env_encrypted: encrypted,
                        args_override: None,
                        is_global: false,
                        include_general: true,
                        config_hash: "general-only-config".into(),
                        project_ids: Vec::new(),
                        host_sync: HostSyncMode::None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let outcome = execute_api_call_step_with_db(
            &mk_step("/domains"),
            None,
            &state,
            &TemplateContext::new(),
            SecurityPolicy::allow_loopback_for_tests(),
            &crate::core::api_access::ApiCaller::Human,
        )
        .await;

        assert_eq!(outcome.result.status, RunStatus::Success);
        assert_eq!(
            extract_envelope(&outcome.result.output)["data"]["data"][0]["name"],
            "example.com"
        );
    }

    // ── api_body typed injection (whole-placeholder) ────────────────────
    #[test]
    fn render_body_injects_nested_array_as_real_json() {
        let mut ctx = TemplateContext::new();
        ctx.set(
            "steps.review.data_json",
            r#"{"verdict":"APPROVE","generalComment":"LGTM","inlineComments":[{"path":"a.rs","line":4,"body":"x"}]}"#,
        );
        let body = serde_json::json!({
            "event": "{{steps.review.data.verdict}}",
            "body": "{{steps.review.data.generalComment}}",
            "comments": "{{steps.review.data.inlineComments}}"
        });
        let out = render_json_value(&body, &ctx).unwrap();
        assert_eq!(out["event"], "APPROVE");
        assert_eq!(out["body"], "LGTM");
        assert!(
            out["comments"].is_array(),
            "nested array must inject as real JSON, got: {}",
            out["comments"]
        );
        assert_eq!(out["comments"][0]["line"], 4);
        assert_eq!(out["comments"][0]["path"], "a.rs");
    }

    #[test]
    fn render_body_data_json_alias_also_injects_typed() {
        let mut ctx = TemplateContext::new();
        ctx.set("steps.review.data_json", r#"{"comments":[{"line":1}]}"#);
        let body = serde_json::json!({ "comments": "{{steps.review.data_json.comments}}" });
        let out = render_json_value(&body, &ctx).unwrap();
        assert!(out["comments"].is_array());
        assert_eq!(out["comments"][0]["line"], 1);
    }

    #[test]
    fn render_body_embedded_placeholder_still_strings() {
        // A placeholder inside surrounding text must NOT type-inject.
        let mut ctx = TemplateContext::new();
        ctx.set("n", "42");
        let body = serde_json::json!({ "title": "PR #{{n}}" });
        let out = render_json_value(&body, &ctx).unwrap();
        assert_eq!(out["title"], "PR #42");
    }

    #[test]
    fn render_body_unknown_ref_is_rejected_before_http() {
        // An unresolved body reference must not be sent to the API. Its exact
        // name stays in the error so the workflow author can repair it.
        let ctx = TemplateContext::new();
        let body = serde_json::json!({ "x": "{{steps.nope.data.foo}}" });
        let error =
            render_json_value(&body, &ctx).expect_err("unknown body reference must fail closed");
        assert!(error.to_string().contains("steps.nope.data.foo"));
    }
}
