//! KT-1496 — the gate that makes the routes returning a secret, or destroying
//! data, ask for the strong confirmation of KT-1492 when one is enrolled.
//!
//! The owner's rule is "never bridle more than before": without an enrolment
//! no request is touched. With one, a protected request (`core::strong_confirm`)
//! must carry a proof, whoever sends it and wherever it comes from, loopback
//! included. The code is the proof on every channel:
//! - the `X-Kronn-Confirm` header (a script, a CLI, an agent the owner gave
//!   the code to), or a `kronn_confirm` body field on the routes the gate
//!   itself protects: a handler that asks on its own ([`Strong::require`])
//!   reads the headers only (KT-2348);
//! - an `X-Kronn-Grant` header: a single-use grant bound to one call, minted
//!   by `POST /api/trust/grants` from a code (what the screen does after the
//!   dialog, and what a browser download needs);
//! - a bridge-token request carrying either: accepted for that one action
//!   (`BridgeCodePass`, set by the bridge gate), and only when a strong
//!   confirmation is enrolled.
//!
//! A code is single use (the TOTP step is consumed, a recovery code is spent),
//! bound to the one route and object of the call that presented it, journalled
//! with its channel, and rate limited (5 failures, then 60 s) by
//! `core::trust_proof`. A grant is bound to a method and a path, expires after
//! two minutes and is spent by the first attempt that names it.
//!
//! The owner may let a code stay valid for a while (KT-2152,
//! [`crate::core::strong_window`]): the tab that typed it then sends the
//! window's token instead, on the few routes a window covers.
//!
//! Routes where only some calls matter ask from the handler, through
//! [`Strong::require`]. A bridge request on a route of its own list
//! (`BRIDGE_ROUTES`) is left to that list's scoping, as before.

// The refusal is a whole response on purpose: it is returned as is.
#![allow(clippy::result_large_err)]

use axum::{
    extract::{FromRequestParts, MatchedPath, Request, State},
    http::{request::Parts, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};

use crate::core::strong_confirm::{self as strong, Protection};
use crate::core::strong_window::{self, Covered};
use crate::core::trust_proof::{self, Binding, Channel, ProofError};
use crate::db::trust::Refusal;
use crate::models::{
    ApiErrorCode, ApiResponse, StrongCodeCovered, StrongCodeWindow, StrongCodeWorth, StrongGrant,
    StrongGrantRequest, TrustProofKind, TrustProofRefusal,
};
use crate::AppState;

/// The header that carries the strong-confirmation code on any channel.
pub const CONFIRM_HEADER: &str = "x-kronn-confirm";

/// Largest JSON body read to look for a `kronn_confirm` field.
const PEEK_LIMIT: usize = 1024 * 1024;

/// The most [`read_out`] reads of a refused body.
const READ_OUT_LIMIT: usize = 512 * 1024 * 1024;

/// Set by the bridge gate on a bridge-token request that reached a protected
/// route outside the bridge list because it carries a code or a grant.
#[derive(Debug, Clone, Copy)]
pub struct BridgeCodePass;

/// Set by the gate once the request's proof was accepted (and spent).
#[derive(Debug, Clone, Copy)]
pub struct StrongProven;

/// What a request carries as proof.
#[derive(Clone, Default)]
pub struct Presented {
    pub code: Option<String>,
    pub grant: Option<String>,
    /// KT-2152 — the token of a code still valid, never read from a request an
    /// agent marked as its own.
    pub window: Option<String>,
    /// The user confirmed this call in the dialog, the code being still valid.
    pub confirmed: bool,
}
crate::debug_without_secrets!(Presented { confirmed; masked: code, grant, window });

impl Presented {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let read = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Self {
            code: read(CONFIRM_HEADER),
            grant: read(strong::GRANT_HEADER),
            window: read(strong_window::WINDOW_HEADER)
                .filter(|_| !headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER)),
            confirmed: read(strong_window::CONFIRMED_HEADER).as_deref() == Some("1"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.code.is_none() && self.grant.is_none()
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .is_some_and(|mime| mime == "application/json" || mime.ends_with("+json"))
}

/// The proof of a request: its headers, else the body field. A body is read
/// only when it is JSON and declares a size under [`PEEK_LIMIT`]; it is put
/// back whole.
pub async fn presented_by(parts: &Parts, body: axum::body::Body) -> (Presented, axum::body::Body) {
    let mut presented = Presented::from_headers(&parts.headers);
    if !presented.is_empty() || !is_json(&parts.headers) {
        return (presented, body);
    }
    let declared = parts
        .headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    if !declared.is_some_and(|size| size <= PEEK_LIMIT) {
        return (presented, body);
    }
    match axum::body::to_bytes(body, PEEK_LIMIT).await {
        Ok(bytes) => {
            presented.code = strong::body_code(&bytes);
            (presented, axum::body::Body::from(bytes))
        }
        // Unreadable: the handler will see the same failure.
        Err(_) => (presented, axum::body::Body::empty()),
    }
}

fn channel_of(parts: &Parts) -> Channel {
    if parts
        .extensions
        .get::<crate::core::bridge_token::BridgeCaller>()
        .is_some()
    {
        Channel::Bridge
    } else if parts.headers.contains_key(axum::http::header::ORIGIN)
        || parts.headers.contains_key("sec-fetch-site")
    {
        Channel::Ui
    } else {
        Channel::Http
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn refusal(status: StatusCode, code: ApiErrorCode, message: &str) -> Response {
    (
        status,
        Json(ApiResponse::<()>::err_coded(code, message.to_owned())),
    )
        .into_response()
}

fn required(message: &str) -> Response {
    refusal(
        StatusCode::FORBIDDEN,
        ApiErrorCode::StrongConfirmationRequired,
        message,
    )
}

const NO_PROOF: &str = "this action needs the strong confirmation: send the current code of your authenticator in the X-Kronn-Confirm header, or confirm it on the Kronn screen";

/// The refusal of a call that carried no proof, for a handler that finds the
/// need for one only once it holds the write connection (KT-2332).
pub fn proof_required() -> Response {
    required(NO_PROOF)
}

/// What an agent's bridge token reads on a route only a person calls.
pub const PERSON_ONLY: &str =
    "this route is not available to a Kronn-launched agent's bridge token, code or not";

/// KT-2342 PERSON_ONLY_ROUTES — the refusal of a bridge token on a route only a
/// person calls, before any code it carries is checked.
pub fn person_only() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(ApiResponse::<()>::err_coded(
            crate::models::ApiErrorCode::Validation,
            PERSON_ONLY,
        )),
    )
        .into_response()
}

/// What `auth_middleware` found: a local caller or the operator token, the
/// trust `DESTRUCTIVE_POSTS` require even with auth off (KT-2332). A request
/// it did not mark has neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalOrToken(pub bool);

impl<S: Send + Sync> FromRequestParts<S> for LocalOrToken {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<LocalOrToken>()
            .copied()
            .unwrap_or_default())
    }
}

/// The 401 of a caller that is neither on this machine nor carries the
/// operator token, where only such a caller may act (KT-2332).
pub fn local_or_token_required(message: &str) -> Response {
    refusal(
        StatusCode::UNAUTHORIZED,
        ApiErrorCode::LocalOrTokenRequired,
        message,
    )
}

/// Why a code from a caller [`may_present_proof`] refuses is not checked.
pub const STRANGERS_CODE: &str =
    "a confirmation code is accepted only from the machine Kronn runs on, or with the API token";

/// Whether a code from this request may be checked: a local caller or the
/// operator token (`LocalOrToken`), or a bridge token of this instance. Any
/// other caller's wrong codes would lock the owner out.
pub fn may_present_proof(extensions: &axum::http::Extensions) -> bool {
    extensions
        .get::<LocalOrToken>()
        .is_some_and(|trust| trust.0)
        || extensions
            .get::<crate::core::bridge_token::BridgeCaller>()
            .is_some()
}

fn proof_refusal(error: ProofError) -> Response {
    match &error {
        ProofError::NotEnrolled | ProofError::Invalid => required(&error.to_string()),
        ProofError::Locked(_) | ProofError::NowLocked(_) | ProofError::RecoveryRefused(_) => {
            refusal(
                StatusCode::TOO_MANY_REQUESTS,
                ApiErrorCode::ConfirmationLocked,
                &error.to_string(),
            )
        }
        ProofError::PendingEnrolment => refusal(
            StatusCode::CONFLICT,
            ApiErrorCode::Validation,
            &error.to_string(),
        ),
        ProofError::Storage(_) => refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::Internal,
            &error.to_string(),
        ),
    }
}

/// The installation key and the data directory of the confirmation record.
async fn store(state: &AppState) -> Result<([u8; 32], std::path::PathBuf), Response> {
    let unavailable = || {
        refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::Internal,
            "the confirmation record is unavailable: the installation key is not readable",
        )
    };
    let secret = state.config.read().await.encryption_secret.clone();
    let key = secret
        .as_deref()
        .and_then(|secret| crate::core::crypto::parse_secret(secret).ok())
        .ok_or_else(unavailable)?;
    let dir = crate::core::config::config_dir().map_err(|_| unavailable())?;
    Ok((key, dir))
}

/// Whether a strong confirmation is enrolled. An unreadable record is an
/// error, never "not enrolled": a protected route does not open on a failure.
async fn enrolled() -> Result<bool, Response> {
    let read = tokio::task::spawn_blocking(|| {
        let dir =
            crate::core::config::config_dir().map_err(|e| ProofError::Storage(e.to_string()))?;
        trust_proof::is_enrolled(&dir)
    })
    .await;
    match read {
        Ok(Ok(enrolled)) => Ok(enrolled),
        Ok(Err(error)) => Err(proof_refusal(error)),
        Err(error) => Err(refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::Internal,
            &error.to_string(),
        )),
    }
}

async fn journal(
    state: &AppState,
    kind: TrustProofKind,
    refused: Option<Refusal>,
    binding: Binding,
    reason: &str,
) {
    let reason = reason.to_owned();
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            crate::db::trust::record_proof(conn, kind, refused, &binding, &reason)
        })
        .await
    {
        tracing::warn!(%error, "the confirmation could not be journalled");
    }
}

/// Check a proof for one call and spend it. `binding` names the route, the
/// object and the channel the journal records; `trusted` is
/// [`may_present_proof`] of the request.
async fn spend(
    state: &AppState,
    presented: &Presented,
    binding: Binding,
    target: &str,
    trusted: bool,
) -> Result<(), Response> {
    // Refused before it is checked: a stranger's guesses never count toward
    // the lockout the owner would then meet.
    if !trusted && !presented.is_empty() {
        return Err(local_or_token_required(STRANGERS_CODE));
    }
    if let Some(grant) = presented.grant.as_deref() {
        let spent = strong::consume(grant, target, now_secs());
        let reason = if spent {
            "accepted (grant)"
        } else {
            "refused (grant unknown, expired or for another call)"
        };
        let refused = (!spent).then(|| Refusal::new(TrustProofRefusal::Invalid));
        journal(state, TrustProofKind::Grant, refused, binding, reason).await;
        return if spent {
            Ok(())
        } else {
            Err(required(
                "the grant is unknown, expired or for another action: enter the confirmation code again",
            ))
        };
    }
    // No proof at all is the first request of a dialog, not a failed guess: it
    // neither counts toward the lockout nor fills the journal.
    let Some(code) = presented.code.clone() else {
        if trusted && window_proves(state, presented, &binding, target).await {
            let reason = "accepted (a code still valid for this tab)";
            journal(state, TrustProofKind::Grant, None, binding, reason).await;
            return Ok(());
        }
        return Err(required_with_worth(state, target).await);
    };
    let (key, dir) = store(state).await?;
    let spent_on = binding.clone();
    let checked = tokio::task::spawn_blocking(move || {
        trust_proof::check_bound(&dir, &key, &code, now_secs(), &spent_on)
    })
    .await
    .map_err(|error| {
        refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::Internal,
            &error.to_string(),
        )
    })?;
    if let Some((refused, reason)) = crate::db::trust::proof_note(&checked) {
        journal(state, TrustProofKind::Code, refused, binding, &reason).await;
    }
    checked.map_err(proof_refusal)
}

/// KT-2152 — whether a code still valid proves this call: it comes from the
/// screen, the route is one a window covers, and any call but showing a value
/// was confirmed in the dialog.
async fn window_proves(
    state: &AppState,
    presented: &Presented,
    binding: &Binding,
    target: &str,
) -> bool {
    let Some(token) = presented.window.as_deref() else {
        return false;
    };
    let allowed = match covered_target(target) {
        Some(Covered::Show) => true,
        Some(Covered::Confirm) => presented.confirmed,
        Some(Covered::Approve) => presented.confirmed && strong_window::approves(token),
        None => false,
    };
    if !allowed || binding.channel != Channel::Ui {
        return false;
    }
    let valid_secs = state.config.read().await.server.strong_code_valid_secs;
    strong_window::remaining(token, valid_secs, now_secs()) > 0
}

/// The refusal of a call that carried no proof, saying what a code would be
/// worth on it, for the dialog that asks for one (KT-2152).
async fn required_with_worth(state: &AppState, target: &str) -> Response {
    let valid_secs = state.config.read().await.server.strong_code_valid_secs;
    let covered = covered_target(target).map(|covered| match covered {
        Covered::Show => StrongCodeCovered::Show,
        Covered::Confirm => StrongCodeCovered::Confirm,
        Covered::Approve => StrongCodeCovered::Approve,
    });
    let mut refused = ApiResponse::<StrongCodeWorth>::err_coded(
        ApiErrorCode::StrongConfirmationRequired,
        NO_PROOF,
    );
    refused.data = Some(StrongCodeWorth {
        valid_for_secs: valid_secs.min(strong_window::MAX_VALID_SECS),
        covered,
    });
    (StatusCode::FORBIDDEN, Json(refused)).into_response()
}

/// What a window covers of `METHOD /path`.
fn covered_target(target: &str) -> Option<Covered> {
    let (method, path) = target.split_once(' ')?;
    strong_window::covered(method, path)
}

/// DELETE /api/trust/code-window — the user ends the window of this tab.
pub async fn close_code_window(headers: HeaderMap) -> Json<ApiResponse<bool>> {
    if let Some(token) = Presented::from_headers(&headers).window {
        strong_window::close(&token);
    }
    Json(ApiResponse::ok(true))
}

/// Reads a refused body to its end, keeping nothing: closed in the middle of it, the connection
/// breaks on the caller before the refusal is read (an Artifact of several MB, KT-1820).
async fn read_out(body: axum::body::Body) {
    use futures::StreamExt;
    let mut left = READ_OUT_LIMIT;
    let mut frames = body.into_data_stream();
    let read = async {
        while let Some(Ok(frame)) = frames.next().await {
            left = left.saturating_sub(frame.len());
            if left == 0 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(20), read).await;
}

/// The gate. A protected route of an instance with no enrolment is untouched.
pub async fn strong_gate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_owned();
    let Some(pattern) = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
    else {
        return next.run(request).await;
    };
    let protection = strong::protection(&method, &pattern);
    if protection == Protection::Open {
        return next.run(request).await;
    }
    // KT-1438: the owner may release the lane-seeds save from the code
    // (Settings › Worktrees). Only the human's own request: a bridge token keeps
    // the full gate whatever the setting says.
    if strong::is_lane_seeds_save(&method, &pattern)
        && request
            .extensions()
            .get::<crate::core::bridge_token::BridgeCaller>()
            .is_none()
        && !state.config.read().await.server.lane_seeds_strong_confirm
    {
        return next.run(request).await;
    }
    let bridge_pass = request.extensions().get::<BridgeCodePass>().is_some();
    // A bridge request admitted on its own list keeps that list's scoping.
    let on_bridge_list = request
        .extensions()
        .get::<crate::core::bridge_token::BridgeCaller>()
        .is_some()
        && !bridge_pass;
    if on_bridge_list {
        return next.run(request).await;
    }

    let path = request.uri().path().to_owned();
    let (mut parts, body) = request.into_parts();
    let (presented, body) = presented_by(&parts, body).await;
    let enrolled = match enrolled().await {
        Ok(enrolled) => enrolled,
        Err(refused) => return refused,
    };
    if !enrolled {
        // An agent reaches a protected route outside its list only with a code
        // the owner gave it: with nothing enrolled there is none, so it stays
        // refused as before.
        if bridge_pass {
            return required(
                "this route is not available to a Kronn-launched agent's bridge token unless a strong confirmation is enrolled and its code is sent",
            );
        }
        parts.extensions.insert(presented);
        return next.run(Request::from_parts(parts, body)).await;
    }
    if protection == Protection::Conditional && !bridge_pass {
        // The handler decides whether this call needs the proof.
        parts.extensions.insert(presented);
        return next.run(Request::from_parts(parts, body)).await;
    }

    let binding = Binding {
        channel: channel_of(&parts),
        route: strong::route_label(&method, &pattern),
        object: strong::object_of(&pattern, &path),
    };
    let target = strong::target_of(&method, &path);
    let trusted = may_present_proof(&parts.extensions);
    if let Err(refused) = spend(&state, &presented, binding, &target, trusted).await {
        if trusted {
            read_out(body).await;
        }
        return refused;
    }
    parts.extensions.insert(presented);
    parts.extensions.insert(StrongProven);
    next.run(Request::from_parts(parts, body)).await
}

/// What a handler needs to ask for the proof of a call it decided is sensitive.
#[derive(Debug, Clone)]
pub struct Strong {
    presented: Presented,
    proven: bool,
    trusted: bool,
    channel: Channel,
    method: String,
    pattern: String,
    path: String,
}

impl<S: Send + Sync> FromRequestParts<S> for Strong {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self {
            presented: parts
                .extensions
                .get::<Presented>()
                .cloned()
                .unwrap_or_else(|| Presented::from_headers(&parts.headers)),
            proven: parts.extensions.get::<StrongProven>().is_some(),
            trusted: may_present_proof(&parts.extensions),
            channel: channel_of(parts),
            method: parts.method.as_str().to_owned(),
            pattern: parts
                .extensions
                .get::<MatchedPath>()
                .map(|matched| matched.as_str().to_owned())
                .unwrap_or_default(),
            path: parts.uri.path().to_owned(),
        })
    }
}

impl Strong {
    /// A call that carries no proof, for a handler a test calls in-process:
    /// `require` then asks whenever a strong confirmation is enrolled.
    #[cfg(any(test, feature = "test-support"))]
    pub fn without_proof(method: &str, path: &str) -> Self {
        Self {
            presented: Presented::default(),
            proven: false,
            trusted: true,
            channel: Channel::Http,
            method: method.to_owned(),
            pattern: String::new(),
            path: path.to_owned(),
        }
    }

    /// Whether the call comes from the interface, not a script or an agent.
    pub fn from_screen(&self) -> bool {
        self.channel == Channel::Ui
    }

    /// Whether the gate spent a proof on this very call. False when no strong
    /// confirmation is enrolled, where [`require`](Self::require) passes.
    pub fn proven(&self) -> bool {
        self.proven
    }

    /// Ask for the proof of this call. Nothing is asked when no strong
    /// confirmation is enrolled, or when the gate already spent a proof.
    pub async fn require(&self, state: &AppState) -> Result<(), Response> {
        if self.proven || !enrolled().await? {
            return Ok(());
        }
        let binding = Binding {
            channel: self.channel,
            route: strong::route_label(&self.method, &self.pattern),
            object: strong::object_of(&self.pattern, &self.path),
        };
        let target = strong::target_of(&self.method, &self.path);
        spend(state, &self.presented, binding, &target, self.trusted).await
    }
}

/// What a grant meets on a route whose proof is the code itself (KT-2152).
const CODE_ONLY: &str = "this action takes the confirmation code itself, in the X-Kronn-Confirm header of the request it confirms: a grant names a route, not what the request approves, so none is accepted here";

impl Strong {
    /// [`require`](Self::require) for a route whose proof must be the code
    /// itself, sent with the request it confirms (KT-2152): the code is single
    /// use, so it is spent on that one request and the selection it names. A
    /// grant is bound to a method and a path only: one presented here is
    /// burnt, journalled and refused. `object` names the selection in the
    /// journal (no content, no code).
    pub async fn require_code(&self, state: &AppState, object: &str) -> Result<(), Response> {
        let binding = Binding {
            channel: self.channel,
            route: strong::route_label(&self.method, &self.pattern),
            object: object.to_owned(),
        };
        if let Some(grant) = self.presented.grant.as_deref() {
            if !self.trusted {
                return Err(local_or_token_required(STRANGERS_CODE));
            }
            strong::consume(grant, "", now_secs());
            journal(
                state,
                TrustProofKind::Grant,
                Some(Refusal::new(TrustProofRefusal::Invalid)),
                binding,
                "refused (a grant, on a route that takes the code itself)",
            )
            .await;
            return Err(required(CODE_ONLY));
        }
        if self.proven || !enrolled().await? {
            return Ok(());
        }
        let target = strong::target_of(&self.method, &self.path);
        spend(state, &self.presented, binding, &target, self.trusted).await
    }
}

/// Whether a strong confirmation is enrolled, for a handler that must word a
/// refusal by it. An unreadable record is the refusal to return.
pub async fn is_enrolled() -> Result<bool, Response> {
    enrolled().await
}

/// POST /api/trust/grants — exchange a code for a single-use grant bound to one
/// call. This is what the screen does once the owner typed the code; the grant
/// then travels in `X-Kronn-Grant`, and a browser download that cannot carry a
/// code header uses it too. An agent without the code cannot obtain one.
pub async fn mint_grant(
    State(state): State<AppState>,
    parts: StrongMint,
    Json(request): Json<StrongGrantRequest>,
) -> Response {
    let method = request.method.trim().to_ascii_uppercase();
    let path = request
        .path
        .trim()
        .split('?')
        .next()
        .unwrap_or("")
        .to_owned();
    if method.parse::<axum::http::Method>().is_err() || !path.starts_with("/api/") {
        return refusal(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::Validation,
            "a grant names the method and the /api path of the call it is for",
        );
    }
    match enrolled().await {
        Ok(true) => {}
        Ok(false) => {
            return refusal(
                StatusCode::CONFLICT,
                ApiErrorCode::Validation,
                "no strong confirmation is enrolled: nothing asks for a grant",
            )
        }
        Err(refused) => return refused,
    }
    let presented = Presented {
        code: request
            .code
            .map(|code| code.trim().to_owned())
            .filter(|code| !code.is_empty())
            .or(parts.0.code),
        // A window is spent on the call itself, never turned into a grant.
        ..Presented::default()
    };
    let binding = Binding {
        channel: parts.1,
        route: format!("{method} {path}"),
        object: "grant".to_owned(),
    };
    let target = strong::target_of(&method, &path);
    let epoch = strong_window::epoch();
    if let Err(refused) = spend(&state, &presented, binding, &target, parts.2).await {
        return refused;
    }
    let grant = strong::mint(&target, now_secs());
    // KT-2152 — typed on the screen, for a call a window covers.
    let from_screen = parts.1 == Channel::Ui && !parts.3;
    let valid_secs = state.config.read().await.server.strong_code_valid_secs;
    let approves = strong_window::covered(&method, &path) == Some(Covered::Approve);
    let code_window = (from_screen && strong_window::covered(&method, &path).is_some())
        .then(|| strong_window::open(valid_secs, now_secs(), epoch, approves))
        .flatten()
        .map(|token| StrongCodeWindow {
            valid_for_secs: strong_window::remaining(&token, valid_secs, now_secs()),
            approves,
            token,
        });
    (
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(ApiResponse::ok(StrongGrant {
            grant,
            expires_in_secs: strong::GRANT_TTL_SECS as u32,
            code_window,
        })),
    )
        .into_response()
}

/// The code a mint request carries in its header, the channel it came by,
/// whether its caller may present one, and whether an agent marked it.
pub struct StrongMint(Presented, Channel, bool, bool);

impl<S: Send + Sync> FromRequestParts<S> for StrongMint {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            Presented::from_headers(&parts.headers),
            channel_of(parts),
            may_present_proof(&parts.extensions),
            parts
                .headers
                .contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER),
        ))
    }
}
