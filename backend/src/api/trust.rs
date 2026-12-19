//! KT-1492 — trust levels. None of these routes is a bridge route: the bridge
//! gate lets a bridge token reach a write here only when the request carries a
//! strong-confirmation code (`lib.rs`, `bridge_gate`), and the handler checks it.
//! A change is a destructive request (`is_destructive`), refused to a remote
//! caller without a token.
//!
//! Raising a level above Standard needs, in this order: the risk panel's
//! confirmation, an acknowledgement that names the missing vault protection
//! when the host has no sandbox (or the owner turned the protection off), and,
//! when an authenticator is enrolled, a proof of the strong confirmation
//! (`core::trust_proof`, a TOTP code or a recovery code) that no request driven
//! through the UI can produce, loopback included. With none enrolled the
//! confirmation alone raises (KT-2103, decision 7). The code is the proof
//! whatever the channel: the UI, an `X-Kronn-Confirm` header or a body field, a
//! bridge-token call. Lowering or revoking never needs it, except on the bridge
//! channel, which always presents one (and so raises nothing without an
//! enrolment). This module is the only caller of `db::trust::set_level`.

use axum::{
    extract::{FromRequestParts, Path, Query, State},
    http::{request::Parts, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::core::trust_proof::{self, Binding, Channel, ProofError};
use crate::db::trust::{self, Refusal, TrustOrigin};
use crate::models::{
    ApiErrorCode, ApiResponse, ClearAgentTrustRequest, ConfirmTrustProofRequest, EffectiveTrust,
    SetTrustRequest, TrustAuditEntry, TrustEnrolment, TrustLevel, TrustOverview, TrustProofKind,
    TrustProofRefusal, TrustProofRequest, TrustProofView, TrustRecoveryCodes, TrustSandboxView,
    TrustScope, TrustSetting,
};
use crate::AppState;

type Reply<T> = (StatusCode, Json<ApiResponse<T>>);

pub use crate::api::strong_confirm::CONFIRM_HEADER;

/// How a request reached a trust route: the channel, and the code its
/// `X-Kronn-Confirm` header carried. The bridge channel is decided by the
/// bridge gate (a live bridge token), never by what the request says; the UI
/// channel is a browser request (it carries an `Origin`), a label for the
/// journal and not a privilege.
#[derive(Clone)]
pub struct Confirm {
    channel: Channel,
    header: Option<String>,
    /// `strong_confirm::may_present_proof` of the request: a stranger's code is
    /// never checked, so it never counts toward the lockout (KT-2332).
    trusted: bool,
}

crate::debug_without_secrets!(Confirm { channel, trusted; masked: header });

/// An in-process call (a test): the owner, on the HTTP channel.
#[cfg(any(test, feature = "test-support"))]
impl Default for Confirm {
    fn default() -> Self {
        Self::on(Channel::default())
    }
}

impl Confirm {
    /// An in-process call (a test) on `channel`, from the owner.
    #[cfg(any(test, feature = "test-support"))]
    pub fn on(channel: Channel) -> Self {
        Self {
            channel,
            header: None,
            trusted: true,
        }
    }

    pub fn with_header(mut self, code: &str) -> Self {
        self.header = Some(code.to_owned());
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn channel_for_tests(&self) -> Channel {
        self.channel
    }

    pub fn is_bridge(&self) -> bool {
        self.channel == Channel::Bridge
    }

    /// The code of the request: the body field, else the header.
    fn code(&self, body: Option<String>) -> Option<String> {
        body.map(|code| code.trim().to_owned())
            .filter(|code| !code.is_empty())
            .or_else(|| self.header.clone())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Confirm {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        // An agent-marked request (a host-launched CLI behind the MCP bridge,
        // KT-1490) is the agent channel like a bridge token: it needs a code on
        // every write and is never handed a secret. The marker is checked before
        // `Origin`, which a script can set.
        let channel = if parts
            .extensions
            .get::<crate::core::bridge_token::BridgeCaller>()
            .is_some()
            || parts
                .extensions
                .get::<crate::core::bridge_token::AgentMarker>()
                .is_some()
        {
            Channel::Bridge
        } else if parts.headers.contains_key(axum::http::header::ORIGIN)
            || parts.headers.contains_key("sec-fetch-site")
        {
            Channel::Ui
        } else {
            Channel::Http
        };
        let header = parts
            .headers
            .get(CONFIRM_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_owned);
        Ok(Self {
            channel,
            header,
            trusted: crate::api::strong_confirm::may_present_proof(&parts.extensions),
        })
    }
}

/// A scope's own setting and the level in force there.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TrustScopeView {
    pub setting: TrustSetting,
    pub effective: EffectiveTrust,
    /// KT-2103 — each CLI agent's level from this scope, read only: the
    /// per-agent routes write it.
    pub agents: Vec<AgentAccessView>,
    /// A human chose the instance level. While not, and migration rows exist,
    /// the screen offers the one-time card to choose it (KT-2103 E).
    pub instance_level_explicit: bool,
    /// Every row the boot migration of the old switch wrote that is still
    /// stored, whatever its scope.
    pub migration_rows: Vec<AgentMigrationRow>,
}

/// Where one agent's level in force comes from (KT-2103): a scope's level or
/// an exception set there, or nothing set anywhere (the Standard default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentAccessSource {
    Room,
    Workflow,
    Instance,
    Default,
}

/// One agent's access in a scope, as its launches get it (KT-2103). Read only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentAccessView {
    pub agent: crate::models::AgentType,
    /// The level the agent's launches from this scope run under.
    pub level: TrustLevel,
    pub source: AgentAccessSource,
    /// The room or workflow of `source`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    /// An exception for this agent decided it, not a scope's level. Serialized
    /// `exception`, the name the screens read.
    #[serde(rename = "exception")]
    pub agent_exception: bool,
    /// The old per-agent switch decided it (a migration row, or the switch
    /// itself): it only lifts the launch's confinement. Shown as « sans
    /// confinement (ancien réglage) », never as Accès complet: project reach
    /// and approvals follow `reach_level`, not this.
    pub migrated: bool,
    /// The level project reach and approvals follow here: the scope's own,
    /// whatever the agent's exception or the old switch says.
    pub reach_level: TrustLevel,
    /// The level of this scope's own row for the agent, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub row_level: Option<TrustLevel>,
    /// Whether this scope's own row for the agent grants. False: it was written
    /// without the raise gates and only lowers what the wider rows give, so
    /// `level` may be below `row_level`. True when there is no row.
    pub grants: bool,
}

/// A row the boot migration of the old per-agent switch wrote (KT-2103 E). It
/// stays until the owner removes it (`DELETE …/agents/{agent}` on its scope);
/// choosing an instance level never removes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentMigrationRow {
    pub scope: TrustScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope_id: Option<String>,
    pub agent: crate::models::AgentType,
    pub level: TrustLevel,
    /// What the row gives: the level the agent's launches from its scope run
    /// under now (a human row or a lower scope can hold it below `level`).
    pub effective: TrustLevel,
    /// Whether the row grants (false: it only lowers what the wider rows give).
    pub grants: bool,
}

fn refused<T: Serialize>(status: StatusCode, code: ApiErrorCode, message: &str) -> Reply<T> {
    (
        status,
        Json(ApiResponse::err_coded(code, message.to_owned())),
    )
}

fn internal<T: Serialize>(error: anyhow::Error) -> Reply<T> {
    refused(
        StatusCode::INTERNAL_SERVER_ERROR,
        ApiErrorCode::Internal,
        &error.to_string(),
    )
}

/// The routes that hand out secret material (the seed, the recovery codes)
/// never answer a bridge token: the reply would reach a model. The gate in
/// front of the router already refuses it; this is the same refusal where the
/// decision is made.
fn refuse_secret_to_agent<T: Serialize>(confirm: &Confirm) -> Option<Reply<T>> {
    confirm.is_bridge().then(|| {
        refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::Validation,
            "the authenticator seed and recovery codes are never handed to an agent: enrol from the Kronn screen",
        )
    })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The installation key and the data directory the confirmation lives in.
#[allow(clippy::result_large_err)]
async fn proof_store<T: Serialize>(
    state: &AppState,
) -> Result<([u8; 32], std::path::PathBuf), Reply<T>> {
    let unavailable = || {
        refused(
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

/// Each refusal of a proof has its own code, so a screen never reads the message.
fn proof_refusal<T: Serialize>(error: ProofError) -> Reply<T> {
    let (status, code) = match &error {
        ProofError::NotEnrolled => (StatusCode::FORBIDDEN, ApiErrorCode::NotEnrolled),
        ProofError::Invalid => (
            StatusCode::FORBIDDEN,
            ApiErrorCode::StrongConfirmationRequired,
        ),
        ProofError::Locked(_) | ProofError::NowLocked(_) | ProofError::RecoveryRefused(_) => (
            StatusCode::TOO_MANY_REQUESTS,
            ApiErrorCode::ConfirmationLocked,
        ),
        ProofError::PendingEnrolment => (StatusCode::CONFLICT, ApiErrorCode::EnrolmentPending),
        ProofError::Storage(_) => (StatusCode::INTERNAL_SERVER_ERROR, ApiErrorCode::Internal),
    };
    refused(status, code, &error.to_string())
}

/// KT-2332 — a caller neither local, nor with the operator token, nor a bridge
/// token never has a code checked (even an empty one would count toward the
/// lockout the owner then meets), nor raises anything.
#[allow(clippy::result_large_err)]
fn refuse_a_strangers_code<T: Serialize>(confirm: &Confirm) -> Result<(), Reply<T>> {
    if confirm.trusted {
        return Ok(());
    }
    Err(refused(
        StatusCode::UNAUTHORIZED,
        ApiErrorCode::LocalOrTokenRequired,
        crate::api::strong_confirm::STRANGERS_CODE,
    ))
}

/// Check a proof of the strong confirmation, off the async worker (it reads and
/// writes the record). The code comes from the body field or the
/// `X-Kronn-Confirm` header, whatever the channel; it is spent on this route and
/// object only, and the use or the refusal is journalled with the channel.
#[allow(clippy::result_large_err)]
async fn require_proof<T: Serialize>(
    state: &AppState,
    confirm: &Confirm,
    body_proof: Option<String>,
    route: &str,
    object: &str,
) -> Result<(), Reply<T>> {
    refuse_a_strangers_code(confirm)?;
    let (key, dir) = proof_store::<T>(state).await?;
    let code = confirm.code(body_proof).unwrap_or_default();
    let binding = Binding {
        channel: confirm.channel,
        route: route.to_owned(),
        object: object.to_owned(),
    };
    let spent_on = binding.clone();
    let checked = tokio::task::spawn_blocking(move || {
        trust_proof::check_bound(&dir, &key, &code, now_secs(), &spent_on)
    })
    .await
    .map_err(|error| {
        refused(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::Internal,
            &error.to_string(),
        )
    })?;
    if let Some((refused, reason)) = trust::proof_note(&checked) {
        if let Err(error) = state
            .db
            .with_conn(move |conn| {
                trust::record_proof(conn, TrustProofKind::Code, refused, &binding, &reason)
            })
            .await
        {
            tracing::warn!(%error, "the confirmation could not be journalled");
        }
    }
    checked.map_err(proof_refusal)
}

/// KT-2103, decision 7 — whether a raise asks for the authenticator code: when
/// one is enrolled, or when the record cannot be read. With none enrolled, the
/// explicit confirmation alone raises. The bridge channel always needs a code.
async fn code_required(confirm: &Confirm) -> bool {
    if confirm.is_bridge() {
        return true;
    }
    let enrolled = tokio::task::spawn_blocking(|| {
        let dir =
            crate::core::config::config_dir().map_err(|e| ProofError::Storage(e.to_string()))?;
        trust_proof::is_enrolled(&dir)
    })
    .await;
    !matches!(enrolled, Ok(Ok(false)))
}

/// The proof of a raise (and of any bridge call): [`require_proof`] when
/// [`code_required`], else the confirmation alone, journalled as such.
#[allow(clippy::result_large_err)]
async fn require_raise_proof<T: Serialize>(
    state: &AppState,
    confirm: &Confirm,
    body_proof: Option<String>,
    route: &str,
    object: &str,
) -> Result<(), Reply<T>> {
    // Not even the confirmation alone raises for a stranger.
    refuse_a_strangers_code(confirm)?;
    if code_required(confirm).await {
        return require_proof(state, confirm, body_proof, route, object).await;
    }
    let binding = Binding {
        channel: confirm.channel,
        route: route.to_owned(),
        object: object.to_owned(),
    };
    if let Err(error) = state
        .db
        .with_conn(move |conn| trust::record_confirmation_only(conn, &binding))
        .await
    {
        tracing::warn!(%error, "the confirmation could not be journalled");
    }
    Ok(())
}

/// Proof that the old switch's raise passed its gates: only
/// [`require_switch_proof`] makes one, and only with it may the switch's rows
/// raise an agent.
pub struct SwitchGated(());

impl SwitchGated {
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests() -> Self {
        SwitchGated(())
    }
}

/// KT-2103 — the old per-agent switch asks what a trust route asks: raising it,
/// or any call on the bridge channel, needs the proof when an authenticator is
/// enrolled (decision 7). A missing or wrong code is answered so the screen
/// asks for one.
#[allow(clippy::result_large_err)]
pub async fn require_switch_proof(
    state: &AppState,
    confirm: &Confirm,
    agent: &crate::models::AgentType,
) -> Result<SwitchGated, Reply<()>> {
    require_raise_proof::<()>(
        state,
        confirm,
        None,
        "POST /api/config/agent-access",
        &trust::agent_key(agent),
    )
    .await?;
    Ok(SwitchGated(()))
}

/// The object a trust call acts on, as the proof is bound to it.
fn object_of(scope: TrustScope, scope_id: Option<&str>) -> String {
    match scope {
        TrustScope::Instance => "instance".to_owned(),
        _ => format!("{}:{}", scope.as_str(), scope_id.unwrap_or_default()),
    }
}

/// Who changes the setting, as this instance knows its human: never a name the
/// request body supplies.
async fn human(state: &AppState) -> String {
    state
        .config
        .read()
        .await
        .server
        .pseudo
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "human".into())
}

/// GET /api/trust — the instance level and the policy table the risk panel lists.
pub async fn overview(State(state): State<AppState>) -> Reply<TrustOverview> {
    let instance = match state
        .db
        .with_read_conn(|conn| trust::get_setting(conn, TrustScope::Instance, None))
        .await
    {
        Ok(instance) => instance,
        Err(error) => return internal(error),
    };
    let proof = proof_view().await;
    (
        StatusCode::OK,
        Json(ApiResponse::ok(TrustOverview {
            instance,
            effects: crate::core::trust::effects(),
            never_covered: crate::models::NeverCovered::ALL.to_vec(),
            sandbox: sandbox_view().await,
            proof,
        })),
    )
}

/// The vault protection as the screen shows it: the host, the setting, and the
/// sentence naming what is missing.
async fn sandbox_view() -> TrustSandboxView {
    let host = tokio::task::spawn_blocking(crate::core::trust_sandbox::host_sandbox)
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
    let protect_vault = crate::core::trust_sandbox::protect_vault_setting();
    let protection = match &host {
        Err(reason) if protect_vault => {
            crate::core::trust_sandbox::VaultProtection::Unavailable(reason.clone())
        }
        _ if !protect_vault => crate::core::trust_sandbox::VaultProtection::Disabled,
        _ => crate::core::trust_sandbox::VaultProtection::Active,
    };
    TrustSandboxView {
        available: host.is_ok(),
        reason: host.err(),
        protect_vault,
        protected: protection.is_active(),
        missing: protection.missing(),
    }
}

/// The confirmation's state as the screen shows it. An unreadable record reads
/// as not enrolled: nothing can then be raised.
async fn proof_view() -> TrustProofView {
    let status = tokio::task::spawn_blocking(|| {
        let dir =
            crate::core::config::config_dir().map_err(|e| ProofError::Storage(e.to_string()))?;
        trust_proof::status(&dir, now_secs())
    })
    .await
    .ok()
    .and_then(Result::ok);
    let (admin_secret_path, data_dir, in_docker) = proof_locations();
    match status {
        Some(status) => TrustProofView {
            enrolled: status.enrolled,
            pending: status.pending,
            recovery_codes_left: status.recovery_codes_left as u32,
            locked_for_secs: status.locked_for_secs as u32,
            admin_secret_path,
            data_dir,
            in_docker,
        },
        None => TrustProofView {
            enrolled: false,
            pending: false,
            recovery_codes_left: 0,
            locked_for_secs: 0,
            admin_secret_path,
            data_dir,
            in_docker,
        },
    }
}

/// Where the admin secret and the data directory are, for the screen to name
/// them; an unresolvable directory leaves them empty.
fn proof_locations() -> (String, String, bool) {
    let display = |path: anyhow::Result<std::path::PathBuf>| {
        path.map(|path| path.display().to_string())
            .unwrap_or_default()
    };
    (
        display(crate::core::operator_secret::secret_path()),
        display(crate::core::config::config_dir()),
        crate::core::env::is_docker(),
    )
}

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    pub limit: Option<usize>,
}

/// GET /api/trust/audit — what the levels granted on their own, newest first.
pub async fn audit(
    State(state): State<AppState>,
    Query(query): Query<AuditQuery>,
) -> Reply<Vec<TrustAuditEntry>> {
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    match state
        .db
        .with_read_conn(move |conn| trust::audit_entries(conn, limit))
        .await
    {
        Ok(entries) => (StatusCode::OK, Json(ApiResponse::ok(entries))),
        Err(error) => internal(error),
    }
}

/// Whether the room or workflow a scope names exists (the instance always does).
fn scope_exists_in(
    conn: &rusqlite::Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
) -> anyhow::Result<bool> {
    Ok(match (scope, scope_id) {
        (TrustScope::Instance, _) => true,
        (TrustScope::Room, Some(id)) => crate::db::discussions::get_discussion(conn, id)?.is_some(),
        (TrustScope::Workflow, Some(id)) => crate::db::workflows::get_workflow(conn, id)?.is_some(),
        _ => false,
    })
}

async fn scope_exists(
    state: &AppState,
    scope: TrustScope,
    scope_id: Option<String>,
) -> anyhow::Result<bool> {
    state
        .db
        .with_read_conn(move |conn| scope_exists_in(conn, scope, scope_id.as_deref()))
        .await
}

async fn view(
    state: &AppState,
    scope: TrustScope,
    scope_id: Option<String>,
) -> Result<Option<TrustScopeView>, anyhow::Error> {
    let switches = switches(state).await;
    state
        .db
        .with_read_conn(move |conn| {
            if !scope_exists_in(conn, scope, scope_id.as_deref())? {
                return Ok(None);
            }
            let origin = origin_of(scope, scope_id.as_deref());
            Ok(Some(TrustScopeView {
                setting: trust::get_setting(conn, scope, scope_id.as_deref())?,
                effective: trust::effective(conn, &origin)?,
                agents: agents_view(conn, scope, scope_id.as_deref(), &switches)?,
                instance_level_explicit: trust::get_setting(conn, TrustScope::Instance, None)?
                    .level
                    .is_some(),
                migration_rows: migration_rows_view(conn, &switches)?,
            }))
        })
        .await
}

/// Each CLI agent's level from `origin`, as its launches read it (the old
/// switch included), and where it comes from.
fn agents_view(
    conn: &rusqlite::Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    switches: &[(crate::models::AgentType, bool)],
) -> anyhow::Result<Vec<AgentAccessView>> {
    let origin = &origin_of(scope, scope_id);
    let instance_set = trust::get_setting(conn, TrustScope::Instance, None)?
        .level
        .is_some();
    switches
        .iter()
        .map(|(agent, switch_on)| {
            let (level, from, reach_level) =
                crate::core::access_launch::level_for(conn, origin, agent, *switch_on)?;
            let row = trust::get_agent_row(conn, scope, scope_id, &trust::agent_key(agent))?;
            let source = match from.scope {
                TrustScope::Room => AgentAccessSource::Room,
                TrustScope::Workflow => AgentAccessSource::Workflow,
                TrustScope::Instance if from.agent_exception || from.migrated || instance_set => {
                    AgentAccessSource::Instance
                }
                TrustScope::Instance => AgentAccessSource::Default,
            };
            Ok(AgentAccessView {
                agent: agent.clone(),
                level,
                source,
                source_id: from.id,
                agent_exception: from.agent_exception,
                migrated: from.migrated,
                reach_level,
                row_level: row.map(|(level, _, _)| level),
                grants: row.is_none_or(|(_, _, grants)| grants),
            })
        })
        .collect()
}

fn migration_rows_view(
    conn: &rusqlite::Connection,
    switches: &[(crate::models::AgentType, bool)],
) -> anyhow::Result<Vec<AgentMigrationRow>> {
    let mut rows = Vec::new();
    for (scope, scope_id, key, level) in trust::migration_rows(conn)? {
        let Ok(agent) = serde_json::from_value::<crate::models::AgentType>(
            serde_json::Value::String(key.clone()),
        ) else {
            continue;
        };
        let switch_on = switches.iter().any(|(other, on)| *other == agent && *on);
        let origin = origin_of(scope, scope_id.as_deref());
        let effective = crate::core::access_launch::level_for(conn, &origin, &agent, switch_on)?.0;
        let grants = trust::get_agent_row(conn, scope, scope_id.as_deref(), &key)?
            .is_none_or(|(_, _, grants)| grants);
        rows.push(AgentMigrationRow {
            scope,
            scope_id,
            agent,
            level,
            effective,
            grants,
        });
    }
    Ok(rows)
}

async fn get_scope(
    state: AppState,
    scope: TrustScope,
    scope_id: Option<String>,
) -> Reply<TrustScopeView> {
    match view(&state, scope, scope_id).await {
        Ok(Some(found)) => (StatusCode::OK, Json(ApiResponse::ok(found))),
        Ok(None) => refused(StatusCode::NOT_FOUND, ApiErrorCode::NotFound, "not found"),
        Err(error) => internal(error),
    }
}

/// `METHOD /pattern` of a scope's route, as a code is bound to it.
fn route_of(method: &str, scope: TrustScope) -> String {
    let pattern = match scope {
        TrustScope::Instance => "/api/trust/instance",
        TrustScope::Workflow => "/api/trust/workflows/{id}",
        TrustScope::Room => "/api/trust/rooms/{id}",
    };
    format!("{method} {pattern}")
}

async fn put_scope(
    state: AppState,
    confirm: Confirm,
    scope: TrustScope,
    scope_id: Option<String>,
    request: SetTrustRequest,
) -> Reply<TrustScopeView> {
    match view(&state, scope, scope_id.clone()).await {
        Ok(Some(_)) => {}
        Ok(None) => return refused(StatusCode::NOT_FOUND, ApiErrorCode::NotFound, "not found"),
        Err(error) => return internal(error),
    }
    // Choosing Trusted or Full access is what the risk panel confirms: the
    // server asks for the confirmation too, not only the screen. A raise is a
    // pin at or above the level in force, or any agent's level rising anywhere
    // (a scope's level reaches an agent another scope had held lower).
    let switches = switches(&state).await;
    let reach = Reach::scope(scope, scope_id.clone(), switches.clone());
    let level = request.level;
    let judge = reach.clone();
    let raising = match state
        .db
        .with_conn(move |conn| judge_write(conn, &judge, trust::LevelChange::Scope(Some(level))))
        .await
    {
        Ok(raising) => raising,
        Err(error) => return internal(error),
    };
    let gated =
        raising || asks_to_grant(&confirm, level, request.acknowledged_risks, &request.proof).await;
    if let Err(refusal) = gate_raise(
        &state,
        &confirm,
        gated,
        request.acknowledged_risks,
        request.acknowledged_vault_unprotected,
        request.proof.clone(),
        &route_of("PUT", scope),
        &object_of(scope, scope_id.as_deref()),
    )
    .await
    {
        return refusal;
    }
    let by = human(&state).await;
    let (id, measured) = (scope_id.clone(), switches.clone());
    let origin = origin_of(scope, scope_id.as_deref());
    let written = state
        .db
        .with_conn(move |conn| {
            // Measured with the write, so a change in between is seen.
            let in_force = trust::effective(conn, &origin)?.level;
            let running = running_of_agents(conn, &measured)?;
            let parents = full_orchestration_rooms(conn)?;
            let withdrawn = write_measured(
                conn,
                &reach,
                gated,
                trust::LevelChange::Scope(Some(level)),
                |conn| trust::set_level_as(conn, scope, id.as_deref(), level, &by, gated_as(gated)),
            )?;
            let now = trust::effective(conn, &origin)?.level;
            let parents = rooms_losing_full(conn, parents)?;
            Ok(withdrawn.map(|withdrawn| (withdrawn, in_force, now, running, parents)))
        })
        .await;
    let (withdrawn, in_force, now, running, parents) = match written {
        Ok(Some(written)) => written,
        Ok(None) => return changed_meanwhile(),
        Err(error) => return internal(error),
    };
    stop_turns_losing_code(&state, &withdrawn, parents).await;
    if now < in_force {
        stop_turns_confined_by_lowering(&state, scope, scope_id.as_deref(), now).await;
    }
    stop_agents_launches_lowered(&state, &switches, running).await;
    get_scope(state, scope, scope_id).await
}

/// Full access may have opened a second project without a grant to withdraw.
/// Include campaigns between workers and parents whose own turn already ended.
/// Snapshot under the same connection as the trust write so that delegated
/// rooms and workflow caps also follow their own effective level.
fn full_orchestration_rooms(conn: &rusqlite::Connection) -> anyhow::Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT parent_discussion_id FROM task_executions
         WHERE parent_discussion_id IS NOT NULL AND status NOT IN ('Done', 'Failed', 'Cancelled')
         UNION
         SELECT discussion_id FROM orchestration_runs
         WHERE kind = 'campaign' AND project_id IS NOT NULL AND discussion_id IS NOT NULL
           AND control_state NOT IN ('completed', 'cancelled', 'failed')",
    )?;
    let mut rooms = Vec::new();
    for row in statement.query_map([], |row| row.get::<_, String>(0))? {
        let room = row?;
        if trust::effective(conn, &TrustOrigin::room(&room))?.level == TrustLevel::Full {
            rooms.push(room);
        }
    }
    Ok(rooms)
}

/// Compare under the write lock. Unrelated rooms and rooms that kept their
/// own Full setting must not enter the cancellation path.
fn rooms_losing_full(
    conn: &rusqlite::Connection,
    parents: Vec<String>,
) -> anyhow::Result<Vec<String>> {
    let mut lost = Vec::new();
    for room in parents {
        if trust::effective(conn, &TrustOrigin::room(&room))?.level != TrustLevel::Full {
            lost.push(room);
        }
    }
    Ok(lost)
}

/// KT-1491 — a withdrawn code grant also closes a running parent turn.
/// Recheck each worker and campaign against the current project rights, so
/// a saved code grant or a room with its own Full setting keeps its work.
async fn stop_turns_losing_code(
    state: &AppState,
    withdrawn: &[trust::Withdrawn],
    mut parents: Vec<String>,
) {
    for room in trust::rooms_losing_code(withdrawn) {
        crate::api::discussions::stop_running_turn(state, &room).await;
        parents.push(room);
    }
    parents.sort();
    parents.dedup();
    for room in parents {
        crate::api::orchestration::stop_workers_the_room_lost(state, &room).await;
    }
}

/// KT-2103 — the old per-agent "full access" switch (`/config/agent-access`)
/// writes the level rows it stands for (Claude Code and Codex: a native agent's
/// switch is its enable, never a level); turning it off stops that agent's
/// running turns and runs, whatever the agent. The only door through which the
/// shim writes a level, measured like a trust route's write: one that raises an
/// agent is kept only with `gated` (the switch's own gates passed). Rows that
/// cannot be written when turning off stop everything running before the error
/// is returned.
pub async fn apply_legacy_switch(
    state: &AppState,
    agent: &crate::models::AgentType,
    switch_on: bool,
    gated: Option<SwitchGated>,
) -> anyhow::Result<()> {
    let (key, by) = (trust::agent_key(agent), human(state).await);
    if matches!(
        agent,
        crate::models::AgentType::ClaudeCode | crate::models::AgentType::Codex
    ) {
        let rows_key = key.clone();
        let written = state
            .db
            .with_conn(move |conn| {
                switch_write_measured(conn, &rows_key, switch_on, gated.is_some(), |conn| {
                    trust::apply_agent_switch(conn, &rows_key, switch_on, &by)
                })?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "the switch would raise {rows_key}'s access without its confirmation"
                    )
                })
            })
            .await;
        if let Err(error) = written {
            if !switch_on {
                crate::api::discussions::messaging::stop_everything_running(
                    state,
                    &error.to_string(),
                );
            }
            return Err(error);
        }
    }
    if !switch_on {
        stop_runs_of_agent(state, agent).await;
        let running = agent.clone();
        match state
            .db
            .with_read_conn(move |conn| {
                crate::db::agent_dispatch::rooms_with_running_turn(conn, Some(&running))
            })
            .await
        {
            Ok(rooms) => {
                crate::api::discussions::messaging::stop_turns_for_lowered_access(
                    state,
                    &rooms,
                    crate::models::TrustLevel::Standard,
                )
                .await;
            }
            Err(error) => stop_everything_running(state, &error.to_string()),
        }
    }
    Ok(())
}

/// A lowering whose affected turns or runs cannot be read fails closed: every
/// running process is stopped, since none can be shown to keep its level.
fn stop_everything_running(state: &AppState, why: &str) {
    crate::api::discussions::messaging::stop_everything_running(state, why);
}

/// KT-2103 — a lowered level cannot narrow a turn already running, so the turns
/// it tightens are stopped and the room says why. A room scope tightens its own
/// room; the instance level every room without its own. A workflow's runs it
/// tightens are stopped too.
async fn stop_turns_confined_by_lowering(
    state: &AppState,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
) {
    // A workflow's steps launch under the level read at their start: the runs it
    // tightens are stopped (Cancelled, with the reason) and a rerun starts at the new level.
    if matches!(scope, TrustScope::Workflow | TrustScope::Instance) {
        stop_runs_confined_by_lowering(state, scope, scope_id, level).await;
    }
    let rooms = match (scope, scope_id) {
        (TrustScope::Room, Some(id)) => vec![id.to_owned()],
        (TrustScope::Instance, _) => match state
            .db
            .with_read_conn(|conn| {
                let running = crate::db::agent_dispatch::rooms_with_running_turn(conn, None)?;
                // A room with its own level keeps it: the instance does not reach it.
                let mut inherits = Vec::new();
                for room in running {
                    let own = trust::get_setting(conn, TrustScope::Room, Some(&room))?;
                    // A level that only confines follows the instance down.
                    if own.level.is_none() || !own.grants {
                        inherits.push(room);
                    }
                }
                Ok(inherits)
            })
            .await
        {
            Ok(rooms) => rooms,
            Err(error) => return stop_everything_running(state, &error.to_string()),
        },
        _ => return,
    };
    crate::api::discussions::messaging::stop_turns_for_lowered_access(state, &rooms, level).await;
}

/// The running runs whose workflow names `agent` (a step or a fallback): the
/// switch's rows reached every workflow, so turning it off tightens each of them.
async fn stop_runs_of_agent(state: &AppState, agent: &crate::models::AgentType) {
    let agent = agent.clone();
    let runs = state
        .db
        .with_read_conn(move |conn| {
            let mut statement = conn.prepare(
                "SELECT r.id, w.steps_json FROM workflow_runs r
                 LEFT JOIN workflows w ON w.id = r.workflow_id
                 WHERE r.status = 'Running'",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // A run whose workflow is gone or unreadable cannot be shown to spare the agent.
            Ok(rows
                .into_iter()
                .filter(|(_, steps)| {
                    steps
                        .as_deref()
                        .is_none_or(|steps| steps_name_agent(steps, &agent))
                })
                .map(|(run, _)| run)
                .collect::<Vec<_>>())
        })
        .await;
    match runs {
        Ok(runs) => stop_runs(state, runs, TrustLevel::Standard).await,
        Err(error) => stop_everything_running(state, &error.to_string()),
    }
}

/// Whether a workflow's `steps_json` may run `agent`: a step's own agent as it
/// deserializes (a step with none runs the default), or the agent named at any
/// depth (a fallback, a reviewer, a nested step). Unreadable steps say yes.
pub(crate) fn steps_name_agent(steps: &str, agent: &crate::models::AgentType) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(steps) else {
        return true;
    };
    let key = serde_json::Value::String(trust::agent_key(agent));
    fn names(value: &serde_json::Value, key: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Array(items) => items.iter().any(|item| names(item, key)),
            serde_json::Value::Object(map) => map.values().any(|item| names(item, key)),
            other => other == key,
        }
    }
    if names(&value, &key) {
        return true;
    }
    match serde_json::from_value::<Vec<crate::models::WorkflowStep>>(value) {
        Ok(parsed) => parsed.iter().any(|step| step.agent == *agent),
        Err(_) => true,
    }
}

/// Running workflow runs a lowered level tightens: a workflow's own, or at the
/// instance those whose workflow has no level of its own.
pub(crate) async fn stop_runs_confined_by_lowering(
    state: &AppState,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
) {
    let workflow = scope_id.map(str::to_owned);
    let runs = state
        .db
        .with_read_conn(move |conn| {
            let mut statement =
                conn.prepare("SELECT id, workflow_id FROM workflow_runs WHERE status = 'Running'")?;
            let running = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut affected = Vec::new();
            for (run, run_workflow) in running {
                let hit = match (scope, workflow.as_deref()) {
                    (TrustScope::Workflow, Some(id)) => run_workflow == id,
                    (TrustScope::Instance, _) => {
                        let own =
                            trust::get_setting(conn, TrustScope::Workflow, Some(&run_workflow))?;
                        own.level.is_none() || !own.grants
                    }
                    _ => false,
                };
                if hit {
                    affected.push(run);
                }
            }
            Ok(affected)
        })
        .await;
    match runs {
        Ok(runs) => stop_runs(state, runs, level).await,
        Err(error) => stop_everything_running(state, &error.to_string()),
    }
}

/// Cancel each run and say why in its rooms.
async fn stop_runs(state: &AppState, runs: Vec<String>, level: TrustLevel) {
    for run in runs {
        let reason = format!("access_lowered_to_{}", level.as_str());
        if let Err(error) = crate::workflows::cancellation::cancel_run_tree(
            state,
            &run,
            crate::workflows::cancellation::CancellationScope::RunTree,
            &reason,
        )
        .await
        {
            tracing::warn!(run, "Run not stopped after the access was lowered: {error}");
            continue;
        }
        let lookup = run.clone();
        let rooms = state
            .db
            .with_read_conn(move |conn| {
                let mut rooms =
                    conn.prepare("SELECT id FROM discussions WHERE workflow_run_id = ?1")?;
                let ids = rooms
                    .query_map([&lookup], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(ids)
            })
            .await
            .unwrap_or_default();
        crate::api::discussions::messaging::post_access_notice(
            state,
            &rooms,
            &format!(
                "Access was lowered to {}: the running step kept the old level, so this run was stopped. Run it again to start at the new level.",
                level.as_str()
            ),
        )
        .await;
    }
}

async fn delete_scope(
    state: AppState,
    confirm: Confirm,
    scope: TrustScope,
    scope_id: Option<String>,
    request: ClearAgentTrustRequest,
) -> Reply<TrustScopeView> {
    // Dropping an override falls back to the instance level. When that is higher
    // than what is in force, dropping it would raise the level without the
    // strong confirmation: it is a PUT, with the proof, not a DELETE.
    let in_force = match view(&state, scope, scope_id.clone()).await {
        Ok(Some(found)) => found.effective.level,
        Ok(None) => return refused(StatusCode::NOT_FOUND, ApiErrorCode::NotFound, "not found"),
        Err(error) => return internal(error),
    };
    let inherited = match state.db.with_read_conn(trust::instance_level).await {
        Ok(level) if scope != TrustScope::Instance => level,
        Ok(_) => TrustLevel::Standard,
        Err(error) => return internal(error),
    };
    if inherited > in_force {
        return refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::Validation,
            "following the instance level would raise this scope's level: choose it explicitly, with the strong confirmation",
        );
    }
    // The scope's level does not rise, but one agent's may: an exception held
    // it lower here, or the instance gives it more than this scope did. That is
    // a raise, with its gates. Lowering needs no code, except on the bridge channel.
    let switches = switches(&state).await;
    let reach = Reach::scope(scope, scope_id.clone(), switches.clone());
    let judge = reach.clone();
    let raising = match state
        .db
        .with_conn(move |conn| judge_write(conn, &judge, trust::LevelChange::Scope(None)))
        .await
    {
        Ok(raising) => raising,
        Err(error) => return internal(error),
    };
    if let Err(refusal) = gate_raise(
        &state,
        &confirm,
        raising,
        request.acknowledged_risks,
        request.acknowledged_vault_unprotected,
        request.proof.clone(),
        &route_of("DELETE", scope),
        &object_of(scope, scope_id.as_deref()),
    )
    .await
    {
        return refusal;
    }
    let by = human(&state).await;
    let (id, measured) = (scope_id.clone(), switches.clone());
    let origin = origin_of(scope, scope_id.as_deref());
    let written = state
        .db
        .with_conn(move |conn| {
            let in_force = trust::effective(conn, &origin)?.level;
            let running = running_of_agents(conn, &measured)?;
            let parents = full_orchestration_rooms(conn)?;
            let withdrawn = write_measured(
                conn,
                &reach,
                raising,
                trust::LevelChange::Scope(None),
                |conn| {
                    trust::clear_level_withdrawing(
                        conn,
                        scope,
                        id.as_deref(),
                        &by,
                        gated_as(raising),
                    )
                    .map(|(_, withdrawn)| withdrawn)
                },
            )?;
            let now = trust::effective(conn, &origin)?.level;
            let parents = rooms_losing_full(conn, parents)?;
            Ok(withdrawn.map(|withdrawn| (withdrawn, in_force, now, running, parents)))
        })
        .await;
    let (withdrawn, in_force, now, running, parents) = match written {
        Ok(Some(written)) => written,
        Ok(None) => return changed_meanwhile(),
        Err(error) => return internal(error),
    };
    stop_turns_losing_code(&state, &withdrawn, parents).await;
    if now < in_force {
        stop_turns_confined_by_lowering(&state, scope, scope_id.as_deref(), now).await;
    }
    stop_agents_launches_lowered(&state, &switches, running).await;
    get_scope(state, scope, scope_id).await
}

/// GET /api/trust/instance
pub async fn get_instance(State(state): State<AppState>) -> Reply<TrustScopeView> {
    get_scope(state, TrustScope::Instance, None).await
}

/// PUT /api/trust/instance
pub async fn put_instance(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_scope(state, confirm, TrustScope::Instance, None, request).await
}

/// GET /api/trust/workflows/{id}
pub async fn get_workflow(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Reply<TrustScopeView> {
    get_scope(state, TrustScope::Workflow, Some(id)).await
}

/// PUT /api/trust/workflows/{id}
pub async fn put_workflow(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(id): Path<String>,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_scope(state, confirm, TrustScope::Workflow, Some(id), request).await
}

/// DELETE /api/trust/workflows/{id} — the workflow follows the instance again.
/// The optional body is what a raise asks, when following it raises an agent.
pub async fn delete_workflow(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Reply<TrustScopeView> {
    match clear_request(&body) {
        Ok(request) => delete_scope(state, confirm, TrustScope::Workflow, Some(id), request).await,
        Err(refusal) => *refusal,
    }
}

/// GET /api/trust/rooms/{id}
pub async fn get_room(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Reply<TrustScopeView> {
    get_scope(state, TrustScope::Room, Some(id)).await
}

/// PUT /api/trust/rooms/{id}
pub async fn put_room(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(id): Path<String>,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_scope(state, confirm, TrustScope::Room, Some(id), request).await
}

/// DELETE /api/trust/rooms/{id} — the room follows its workflow or the instance again.
/// The optional body is what a raise asks, when following it raises an agent.
pub async fn delete_room(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Reply<TrustScopeView> {
    match clear_request(&body) {
        Ok(request) => delete_scope(state, confirm, TrustScope::Room, Some(id), request).await,
        Err(refusal) => *refusal,
    }
}

// ── per-agent exceptions (KT-2103) ─────────────────────────────────────────

/// The agents a level confines: the CLI agents. An HTTP agent has no
/// confinement to lift.
pub const ACCESS_AGENTS: [crate::models::AgentType; 7] = [
    crate::models::AgentType::ClaudeCode,
    crate::models::AgentType::Codex,
    crate::models::AgentType::GeminiCli,
    crate::models::AgentType::CopilotCli,
    crate::models::AgentType::OpenCode,
    crate::models::AgentType::Kiro,
    crate::models::AgentType::Vibe,
];

/// The agent a path names, by its stored key; nothing else (no marker row,
/// no HTTP agent) is ever addressed.
fn access_agent(key: &str) -> Option<crate::models::AgentType> {
    ACCESS_AGENTS
        .iter()
        .find(|agent| trust::agent_key(agent) == key)
        .cloned()
}

/// The old per-agent switch, as a launch reads it: a native agent's switch is
/// its enable, never a level.
async fn legacy_switch_on(state: &AppState, agent: &crate::models::AgentType) -> bool {
    !crate::agents::runner::requires_explicit_full_access(agent)
        && state.config.read().await.agents.full_access_for(agent)
}

/// What a launch of `agent` from `origin` gets now: the level it runs under
/// (the old switch included, as a launch reads it), and the level the rows a
/// human wrote give it alone. A raise of either is a raise.
fn agent_levels(
    conn: &rusqlite::Connection,
    origin: &TrustOrigin,
    agent: &crate::models::AgentType,
    switch_on: bool,
) -> anyhow::Result<(TrustLevel, TrustLevel)> {
    let launch = crate::core::access_launch::level_for(conn, origin, agent, switch_on)?.0;
    let human = trust::human_effective_for_agent(conn, origin, &trust::agent_key(agent))?.level;
    Ok((launch, human))
}

/// Each CLI agent with its old switch, as a launch reads it.
async fn switches(state: &AppState) -> Vec<(crate::models::AgentType, bool)> {
    let mut switches = Vec::with_capacity(ACCESS_AGENTS.len());
    for agent in ACCESS_AGENTS {
        let on = legacy_switch_on(state, &agent).await;
        switches.push((agent, on));
    }
    switches
}

/// What a write in a scope can change: the levels launches read, for the
/// agents of `switches`. A room's rows reach the room, alone or read with any
/// other room or workflow, and the rooms it delegated to; a workflow's, its
/// runs; the instance's, every origin that inherits it. One agent's row reaches
/// that agent only.
#[derive(Clone)]
pub struct Reach {
    scope: TrustScope,
    scope_id: Option<String>,
    switches: Vec<(crate::models::AgentType, bool)>,
}

impl Reach {
    pub fn scope(
        scope: TrustScope,
        scope_id: Option<String>,
        switches: Vec<(crate::models::AgentType, bool)>,
    ) -> Self {
        Self {
            scope,
            scope_id,
            switches,
        }
    }

    fn agent(
        scope: TrustScope,
        scope_id: Option<String>,
        agent: crate::models::AgentType,
        switch_on: bool,
    ) -> Self {
        Self {
            scope,
            scope_id,
            switches: vec![(agent, switch_on)],
        }
    }

    /// The origins to measure. A launch's level is the lowest of the rooms
    /// that grant (the workflow, then the instance, only when none does),
    /// capped by every confining row and delegating room: it never rises when
    /// no part rises. So a scope's rows are measured once in each context that
    /// can decide against them: no other row, each kind of workflow, each kind
    /// of room (scopes with the same rows count once). A room hands its workers
    /// the cap it puts on itself, so its own origins measure them too. A wider
    /// scope is measured with each kind of room as well: once no human row
    /// grants, a room's rows from the old switch decide.
    fn probes(&self, conn: &rusqlite::Connection) -> anyhow::Result<Vec<TrustOrigin>> {
        let workflows = trust::scopes_by_rows(conn, TrustScope::Workflow, None)?;
        match (self.scope, self.scope_id.as_deref()) {
            (TrustScope::Room, Some(room)) => {
                let mut contexts = vec![TrustOrigin::default()];
                contexts.extend(workflows.iter().map(|id| TrustOrigin::workflow(id)));
                contexts.extend(
                    trust::scopes_by_rows(conn, TrustScope::Room, Some(room))?
                        .iter()
                        .map(|id| TrustOrigin::room(id)),
                );
                for context in &mut contexts {
                    context.discussion_ids.insert(0, room.to_owned());
                }
                Ok(contexts)
            }
            (TrustScope::Instance, _) => {
                let mut probes = vec![TrustOrigin::default()];
                probes.extend(workflows.iter().map(|id| TrustOrigin::workflow(id)));
                probes.extend(
                    trust::scopes_by_rows(conn, TrustScope::Room, None)?
                        .iter()
                        .map(|id| TrustOrigin::room(id)),
                );
                Ok(probes)
            }
            (TrustScope::Workflow, Some(workflow)) => {
                let own = TrustOrigin::workflow(workflow);
                let mut probes = vec![own.clone()];
                for room in trust::scopes_by_rows(conn, TrustScope::Room, None)? {
                    let mut with_room = own.clone();
                    with_room.discussion_ids.push(room);
                    probes.push(with_room);
                }
                Ok(probes)
            }
            (scope, id) => Ok(vec![origin_of(scope, id)]),
        }
    }

    /// From each origin: the level reach follows, then each agent's launch
    /// level and the level human rows alone give it.
    fn levels(
        &self,
        conn: &rusqlite::Connection,
        probes: &[TrustOrigin],
    ) -> anyhow::Result<Vec<TrustLevel>> {
        let mut levels = Vec::with_capacity(probes.len() * (1 + 2 * self.switches.len()));
        for origin in probes {
            levels.push(trust::effective(conn, origin)?.level);
            for (agent, switch_on) in &self.switches {
                let (launch, by_humans) = agent_levels(conn, origin, agent, *switch_on)?;
                levels.extend([launch, by_humans]);
            }
        }
        Ok(levels)
    }
}

/// Whether a cap rose: a level that went up, or a cap below Full that went
/// away (a Full cap holds nothing).
fn caps_rise(before: &[Option<TrustLevel>], after: &[Option<TrustLevel>]) -> bool {
    before
        .iter()
        .zip(after.iter().map(Some).chain(std::iter::repeat(None)))
        .any(|(was, now)| match (was, now.copied().flatten()) {
            (Some(was), None) => *was < TrustLevel::Full,
            (Some(was), Some(now)) => now > *was,
            (None, _) => false,
        })
}

fn rises(before: &[TrustLevel], after: &[TrustLevel]) -> bool {
    before.iter().zip(after).any(|(was, now)| now > was)
}

/// Whether `change` would raise a level `reach` covers: a pin, or a probe's
/// level rising once the change is made (rolled back). The gates and the
/// write's own transaction ask this same question.
fn judge_write(
    conn: &rusqlite::Connection,
    reach: &Reach,
    change: trust::LevelChange<'_>,
) -> anyhow::Result<bool> {
    let pins = match change {
        trust::LevelChange::Scope(Some(level)) => pins_scope(conn, reach, level)?,
        trust::LevelChange::Agent(_, Some(level)) => pins_agent(conn, reach, level)?,
        _ => false,
    };
    if pins {
        return Ok(true);
    }
    // What the scope lent (rooms it opened or delegated to, its runs' rooms)
    // is capped by its rows: a cap that rises lifts them.
    let agents: Vec<String> = reach
        .switches
        .iter()
        .map(|(agent, _)| trust::agent_key(agent))
        .collect();
    let id = reach.scope_id.as_deref();
    if let Some(lent) = trust::lent_caps(conn, reach.scope, id, &agents)? {
        let after = trust::with_change(conn, reach.scope, id, change, |conn| {
            trust::lent_caps(conn, reach.scope, id, &agents)
        })?
        .unwrap_or_default();
        if caps_rise(&lent, &after) {
            return Ok(true);
        }
    }
    let probes = reach.probes(conn)?;
    let before = reach.levels(conn, &probes)?;
    let after = trust::with_change(
        conn,
        reach.scope,
        reach.scope_id.as_deref(),
        change,
        |conn| reach.levels(conn, &probes),
    )?;
    Ok(rises(&before, &after))
}

/// The write itself, judged again in its own transaction: the gates ran on an
/// earlier read. A write that now raises something is kept only if the gates
/// ran (`gated`); else nothing is written and `None` comes back.
pub fn write_measured<T>(
    conn: &rusqlite::Connection,
    reach: &Reach,
    gated: bool,
    change: trust::LevelChange<'_>,
    write: impl FnOnce(&rusqlite::Connection) -> anyhow::Result<T>,
) -> anyhow::Result<Option<T>> {
    let tx = conn.unchecked_transaction()?;
    #[cfg(any(test, feature = "test-support"))]
    meanwhile::run(&tx, reach.scope_id.as_deref())?;
    if !gated && judge_write(&tx, reach, change)? {
        tx.rollback()?;
        return Ok(None);
    }
    let value = write(&tx)?;
    tx.commit()?;
    Ok(Some(value))
}

/// One of an agent's rows: scope, scope id, level, whether it grants, origin.
type SwitchRow = (String, String, String, bool, String);

/// The old switch's rows rewritten in one transaction. Turning it off only
/// removes the rows that left the agent unconfined and confines under Full, so
/// it lifts nothing; turning it on is kept only with its gates when it changes
/// any of the agent's rows.
fn switch_write_measured(
    conn: &rusqlite::Connection,
    agent: &str,
    switch_on: bool,
    gated: bool,
    write: impl FnOnce(&rusqlite::Connection) -> anyhow::Result<()>,
) -> anyhow::Result<Option<()>> {
    let rows = |conn: &rusqlite::Connection| -> anyhow::Result<Vec<SwitchRow>> {
        let mut statement = conn.prepare(
            "SELECT scope, scope_id, level, grants, origin FROM trust_agent_levels \
             WHERE agent = ?1 ORDER BY scope, scope_id",
        )?;
        let found = statement
            .query_map([agent], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(found)
    };
    let tx = conn.unchecked_transaction()?;
    let before = rows(&tx)?;
    write(&tx)?;
    if switch_on && !gated && rows(&tx)? != before {
        tx.rollback()?;
        return Ok(None);
    }
    tx.commit()?;
    Ok(Some(()))
}

/// A test stands in for a concurrent write, made between the gates and the
/// write's own measure, for the scope id it names.
#[cfg(any(test, feature = "test-support"))]
pub mod meanwhile {
    pub type Hook = Box<dyn FnOnce(&rusqlite::Connection) -> anyhow::Result<()> + Send>;

    static HOOKS: std::sync::Mutex<Vec<(String, Hook)>> = std::sync::Mutex::new(Vec::new());

    pub fn set(scope_id: &str, hook: Hook) {
        HOOKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((scope_id.to_owned(), hook));
    }

    pub(super) fn run(conn: &rusqlite::Connection, scope_id: Option<&str>) -> anyhow::Result<()> {
        let Some(id) = scope_id else { return Ok(()) };
        let hook = {
            let mut hooks = HOOKS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let at = hooks.iter().position(|(other, _)| other == id);
            at.map(|at| hooks.remove(at).1)
        };
        hook.map_or(Ok(()), |hook| hook(conn))
    }
}

/// A write that would now raise what the gates were told it would not.
fn changed_meanwhile() -> Reply<TrustScopeView> {
    refused(
        StatusCode::CONFLICT,
        ApiErrorCode::AccessChanged,
        "the access levels changed while this was being confirmed: it would now raise an agent's access. Try again",
    )
}

/// A scope's level pinned at or above what is in force there is a raise: once
/// stored, it keeps that level when the owner lowers a wider scope. Standard,
/// the floor, and the level the scope already holds pin nothing.
fn pins_scope(
    conn: &rusqlite::Connection,
    reach: &Reach,
    level: TrustLevel,
) -> anyhow::Result<bool> {
    let id = reach.scope_id.as_deref();
    let stored = trust::get_setting(conn, reach.scope, id)?;
    // A granting row lowered pins less than it already did.
    if level == TrustLevel::Standard
        || (stored.grants && stored.level.is_some_and(|was| level <= was))
    {
        return Ok(false);
    }
    Ok(level >= trust::effective(conn, &origin_of(reach.scope, id))?.level)
}

/// One agent's row pinned at or above what it gets now, or what human rows
/// alone give it, is a raise: it would keep that level when the owner lowers a
/// scope or removes the old switch's rows. Lower than both is a lowering.
fn pins_agent(
    conn: &rusqlite::Connection,
    reach: &Reach,
    level: TrustLevel,
) -> anyhow::Result<bool> {
    let (agent, switch_on) = &reach.switches[0];
    let id = reach.scope_id.as_deref();
    let stored = trust::get_agent_row(conn, reach.scope, id, &trust::agent_key(agent))?;
    // A human's granting row lowered pins less than it already did.
    if level == TrustLevel::Standard
        || stored.is_some_and(|(was, origin, grants)| {
            grants && origin == trust::AgentLevelOrigin::Human && level <= was
        })
    {
        return Ok(false);
    }
    let (launch, by_humans) = agent_levels(conn, &origin_of(reach.scope, id), agent, *switch_on)?;
    Ok(level >= launch || level >= by_humans)
}

/// Whether a write that raises nothing still asks to grant: the request carries
/// the confirmation and, when one is needed, a code. It then passes the gates
/// and its row grants; without them a row below the level in force only lowers.
async fn asks_to_grant(
    confirm: &Confirm,
    level: TrustLevel,
    acknowledged_risks: bool,
    proof: &Option<String>,
) -> bool {
    level != TrustLevel::Standard
        && acknowledged_risks
        && (confirm.code(proof.clone()).is_some() || !code_required(confirm).await)
}

fn gated_as(gated: bool) -> trust::Gated {
    if gated {
        trust::Gated::Yes
    } else {
        trust::Gated::No
    }
}

/// Each agent's running turns and runs, with the level each launch gets now.
fn running_of_agents(
    conn: &rusqlite::Connection,
    switches: &[(crate::models::AgentType, bool)],
) -> anyhow::Result<Vec<Running>> {
    switches
        .iter()
        .map(|(agent, switch_on)| running_of_agent(conn, agent, *switch_on))
        .collect()
}

/// [`stop_agent_launches_lowered`] for each agent of `switches`.
async fn stop_agents_launches_lowered(
    state: &AppState,
    switches: &[(crate::models::AgentType, bool)],
    before: Vec<Running>,
) {
    for ((agent, switch_on), running) in switches.iter().zip(before) {
        stop_agent_launches_lowered(state, agent, *switch_on, running).await;
    }
}

/// The running turns (by room) and runs of `agent`, each with the level its
/// launch would get now.
type Running = (Vec<(String, TrustLevel)>, Vec<(String, TrustLevel)>);

fn running_of_agent(
    conn: &rusqlite::Connection,
    agent: &crate::models::AgentType,
    switch_on: bool,
) -> anyhow::Result<Running> {
    let mut turns = Vec::new();
    for room in crate::db::agent_dispatch::rooms_with_running_turn(conn, Some(agent))? {
        let level = crate::core::access_launch::level_for(
            conn,
            &TrustOrigin::room(&room),
            agent,
            switch_on,
        )?
        .0;
        turns.push((room, level));
    }
    let mut statement = conn.prepare(
        "SELECT r.id, w.steps_json FROM workflow_runs r
         LEFT JOIN workflows w ON w.id = r.workflow_id
         WHERE r.status = 'Running'",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let mut runs = Vec::new();
    for (run, steps) in rows {
        // A run whose workflow is gone or unreadable cannot be shown to spare the agent.
        if steps
            .as_deref()
            .is_none_or(|steps| steps_name_agent(steps, agent))
        {
            let origin = TrustOrigin {
                workflow_run_id: Some(run.clone()),
                ..TrustOrigin::default()
            };
            let level = crate::core::access_launch::level_for(conn, &origin, agent, switch_on)?.0;
            runs.push((run, level));
        }
    }
    Ok((turns, runs))
}

/// A running process cannot be narrowed in flight: each turn or run of
/// `agent` whose launch level dropped with the write is stopped. When they
/// cannot be read again, everything running is (fail closed).
async fn stop_agent_launches_lowered(
    state: &AppState,
    agent: &crate::models::AgentType,
    switch_on: bool,
    before: Running,
) {
    let probe = agent.clone();
    let after = match state
        .db
        .with_read_conn(move |conn| running_of_agent(conn, &probe, switch_on))
        .await
    {
        Ok(after) => after,
        Err(error) => return stop_everything_running(state, &error.to_string()),
    };
    let lowered = |was: &[(String, TrustLevel)], id: &str, level: TrustLevel| {
        was.iter()
            .any(|(other, previous)| other == id && level < *previous)
    };
    for (room, level) in after.0 {
        if lowered(&before.0, &room, level) {
            crate::api::discussions::messaging::stop_turns_for_lowered_access(
                state,
                std::slice::from_ref(&room),
                level,
            )
            .await;
        }
    }
    for (run, level) in after.1 {
        if lowered(&before.1, &run, level) {
            stop_runs(state, vec![run], level).await;
        }
    }
}

/// The origin a scope's own setting decides for.
fn origin_of(scope: TrustScope, scope_id: Option<&str>) -> TrustOrigin {
    match (scope, scope_id) {
        (TrustScope::Room, Some(id)) => TrustOrigin::room(id),
        (TrustScope::Workflow, Some(id)) => TrustOrigin::workflow(id),
        _ => TrustOrigin::default(),
    }
}

/// `METHOD /pattern` of a scope's per-agent route, as a code is bound to it.
fn agent_route_of(method: &str, scope: TrustScope) -> String {
    format!("{}/agents/{{agent}}", route_of(method, scope))
}

/// The gates of a write that may raise a level, the same for a scope and for
/// one agent, in this order: the risk panel's confirmation, the acknowledgement
/// of a missing vault protection, then the proof (decision 7: the code only
/// when an authenticator is enrolled; always on the bridge channel). The proof
/// comes last: only a request that could otherwise succeed spends an attempt.
#[allow(clippy::result_large_err, clippy::too_many_arguments)]
async fn gate_raise(
    state: &AppState,
    confirm: &Confirm,
    raising: bool,
    acknowledged_risks: bool,
    acknowledged_vault_unprotected: bool,
    proof: Option<String>,
    route: &str,
    object: &str,
) -> Result<(), Reply<TrustScopeView>> {
    if raising && !acknowledged_risks {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::RaiseConfirmationRequired,
            "choosing Trusted or Full access needs acknowledged_risks: true — the risk panel's confirmation",
        ));
    }
    // A host with no sandbox, or the protection turned off, does not refuse a
    // level: it asks for an acknowledgement that names what is missing.
    if raising && !acknowledged_vault_unprotected {
        let protection = tokio::task::spawn_blocking(crate::core::trust_sandbox::vault_protection)
            .await
            .unwrap_or_else(|error| {
                crate::core::trust_sandbox::VaultProtection::Unavailable(error.to_string())
            });
        if let Some(missing) = protection.missing() {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                ApiErrorCode::VaultUnprotectedAcknowledgementRequired,
                &format!(
                    "{missing}: choosing Trusted or Full access needs acknowledged_vault_unprotected: true"
                ),
            ));
        }
    }
    if raising || confirm.is_bridge() {
        require_raise_proof::<TrustScopeView>(state, confirm, proof, route, object).await?;
    }
    Ok(())
}

/// One agent's exception in a scope, set by a human. The level it gives is
/// judged as a launch reads it: raising it asks what raising the scope asks,
/// lowering it stops that agent's turns and runs it tightens.
async fn put_agent(
    state: AppState,
    confirm: Confirm,
    scope: TrustScope,
    scope_id: Option<String>,
    agent: String,
    request: SetTrustRequest,
) -> Reply<TrustScopeView> {
    let Some(agent) = access_agent(&agent) else {
        return refused(
            StatusCode::NOT_FOUND,
            ApiErrorCode::NotFound,
            "no such agent: an access level is set for a CLI agent only",
        );
    };
    match scope_exists(&state, scope, scope_id.clone()).await {
        Ok(true) => {}
        Ok(false) => return refused(StatusCode::NOT_FOUND, ApiErrorCode::NotFound, "not found"),
        Err(error) => return internal(error),
    }
    let switch_on = legacy_switch_on(&state, &agent).await;
    let reach = Reach::agent(scope, scope_id.clone(), agent.clone(), switch_on);
    let (judge, level, judged) = (reach.clone(), request.level, trust::agent_key(&agent));
    let before = state
        .db
        .with_conn(move |conn| {
            judge_write(
                conn,
                &judge,
                trust::LevelChange::Agent(&judged, Some(level)),
            )
        })
        .await;
    let raising = match before {
        Ok(raising) => raising,
        Err(error) => return internal(error),
    };
    let gated =
        raising || asks_to_grant(&confirm, level, request.acknowledged_risks, &request.proof).await;
    let object = format!(
        "{}/{}",
        object_of(scope, scope_id.as_deref()),
        trust::agent_key(&agent)
    );
    if let Err(refusal) = gate_raise(
        &state,
        &confirm,
        gated,
        request.acknowledged_risks,
        request.acknowledged_vault_unprotected,
        request.proof.clone(),
        &agent_route_of("PUT", scope),
        &object,
    )
    .await
    {
        return refusal;
    }
    let (by, id, key, probe) = (
        human(&state).await,
        scope_id.clone(),
        trust::agent_key(&agent),
        agent.clone(),
    );
    let running = match state
        .db
        .with_conn(move |conn| {
            let running = running_of_agent(conn, &probe, switch_on)?;
            let written = write_measured(
                conn,
                &reach,
                gated,
                trust::LevelChange::Agent(&key, Some(level)),
                |conn| {
                    trust::set_agent_level_as(
                        conn,
                        scope,
                        id.as_deref(),
                        &key,
                        level,
                        trust::AgentLevelOrigin::Human,
                        &by,
                        gated_as(gated),
                    )
                },
            )?;
            Ok(written.map(|()| running))
        })
        .await
    {
        Ok(Some(running)) => running,
        Ok(None) => return changed_meanwhile(),
        Err(error) => return internal(error),
    };
    stop_agent_launches_lowered(&state, &agent, switch_on, running).await;
    get_scope(state, scope, scope_id).await
}

/// One agent's exception removed: it follows the scope again. A migration row
/// of the old switch is removed this way too, explicitly, by the owner. When
/// the agent's level would rise, the gates of a raise apply; when it drops
/// (a row that left the agent unconfined), its turns and runs are stopped.
async fn delete_agent(
    state: AppState,
    confirm: Confirm,
    scope: TrustScope,
    scope_id: Option<String>,
    agent: String,
    request: ClearAgentTrustRequest,
) -> Reply<TrustScopeView> {
    let Some(agent) = access_agent(&agent) else {
        return refused(
            StatusCode::NOT_FOUND,
            ApiErrorCode::NotFound,
            "no such agent: an access level is set for a CLI agent only",
        );
    };
    match scope_exists(&state, scope, scope_id.clone()).await {
        Ok(true) => {}
        Ok(false) => return refused(StatusCode::NOT_FOUND, ApiErrorCode::NotFound, "not found"),
        Err(error) => return internal(error),
    }
    let switch_on = legacy_switch_on(&state, &agent).await;
    let reach = Reach::agent(scope, scope_id.clone(), agent.clone(), switch_on);
    let (judge, key) = (reach.clone(), trust::agent_key(&agent));
    let measured = state
        .db
        .with_conn(move |conn| judge_write(conn, &judge, trust::LevelChange::Agent(&key, None)))
        .await;
    let raising = match measured {
        Ok(raising) => raising,
        Err(error) => return internal(error),
    };
    let object = format!(
        "{}/{}",
        object_of(scope, scope_id.as_deref()),
        trust::agent_key(&agent)
    );
    if let Err(refusal) = gate_raise(
        &state,
        &confirm,
        raising,
        request.acknowledged_risks,
        request.acknowledged_vault_unprotected,
        request.proof.clone(),
        &agent_route_of("DELETE", scope),
        &object,
    )
    .await
    {
        return refusal;
    }
    let (by, id, key, probe) = (
        human(&state).await,
        scope_id.clone(),
        trust::agent_key(&agent),
        agent.clone(),
    );
    let running = match state
        .db
        .with_conn(move |conn| {
            let running = running_of_agent(conn, &probe, switch_on)?;
            let written = write_measured(
                conn,
                &reach,
                raising,
                trust::LevelChange::Agent(&key, None),
                |conn| {
                    trust::clear_agent_level_as(
                        conn,
                        scope,
                        id.as_deref(),
                        &key,
                        &by,
                        gated_as(raising),
                    )
                },
            )?;
            Ok(written.map(|_| running))
        })
        .await
    {
        Ok(Some(running)) => running,
        Ok(None) => return changed_meanwhile(),
        Err(error) => return internal(error),
    };
    stop_agent_launches_lowered(&state, &agent, switch_on, running).await;
    get_scope(state, scope, scope_id).await
}

/// The body a DELETE may carry: what a raise asks, when dropping the
/// exception would raise the agent's level. Empty is fine otherwise.
fn clear_request(body: &[u8]) -> Result<ClearAgentTrustRequest, Box<Reply<TrustScopeView>>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(ClearAgentTrustRequest::default());
    }
    serde_json::from_slice(body).map_err(|error| {
        Box::new(refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::Validation,
            &format!("invalid body: {error}"),
        ))
    })
}

/// PUT /api/trust/instance/agents/{agent}
pub async fn put_instance_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(agent): Path<String>,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_agent(state, confirm, TrustScope::Instance, None, agent, request).await
}

/// DELETE /api/trust/instance/agents/{agent}
pub async fn delete_instance_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path(agent): Path<String>,
    body: axum::body::Bytes,
) -> Reply<TrustScopeView> {
    match clear_request(&body) {
        Ok(request) => {
            delete_agent(state, confirm, TrustScope::Instance, None, agent, request).await
        }
        Err(refusal) => *refusal,
    }
}

/// PUT /api/trust/workflows/{id}/agents/{agent}
pub async fn put_workflow_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path((id, agent)): Path<(String, String)>,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_agent(
        state,
        confirm,
        TrustScope::Workflow,
        Some(id),
        agent,
        request,
    )
    .await
}

/// DELETE /api/trust/workflows/{id}/agents/{agent}
pub async fn delete_workflow_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path((id, agent)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Reply<TrustScopeView> {
    match clear_request(&body) {
        Ok(request) => {
            delete_agent(
                state,
                confirm,
                TrustScope::Workflow,
                Some(id),
                agent,
                request,
            )
            .await
        }
        Err(refusal) => *refusal,
    }
}

/// PUT /api/trust/rooms/{id}/agents/{agent}
pub async fn put_room_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path((id, agent)): Path<(String, String)>,
    Json(request): Json<SetTrustRequest>,
) -> Reply<TrustScopeView> {
    put_agent(state, confirm, TrustScope::Room, Some(id), agent, request).await
}

/// DELETE /api/trust/rooms/{id}/agents/{agent}
pub async fn delete_room_agent(
    State(state): State<AppState>,
    confirm: Confirm,
    Path((id, agent)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Reply<TrustScopeView> {
    match clear_request(&body) {
        Ok(request) => {
            delete_agent(state, confirm, TrustScope::Room, Some(id), agent, request).await
        }
        Err(refusal) => *refusal,
    }
}

// ── the strong confirmation ────────────────────────────────────────────────

/// GET /api/trust/proof
pub async fn get_proof() -> Reply<TrustProofView> {
    (StatusCode::OK, Json(ApiResponse::ok(proof_view().await)))
}

/// While nothing is enrolled, a code proves nothing yet: whoever enrols owns
/// the proof. The root of trust is then the human-admin secret, a file in the
/// data directory that a level-granted command cannot read (the vault sandbox)
/// and that the owner can. An agent's token-less loopback `curl` has neither
/// the file nor, therefore, the right to enrol. Journalled when accepted; a
/// refusal is not (a flood would fill the journal).
#[allow(clippy::result_large_err)]
async fn require_admin_secret<T: Serialize>(
    state: &AppState,
    confirm: &Confirm,
    presented: Option<String>,
    route: &str,
) -> Result<(), Reply<T>> {
    // KT-2334: a missing secret and a wrong one are told apart, each with its
    // own code; neither says anything about the secret itself.
    let Some(secret) = presented
        .map(|secret| secret.trim().to_owned())
        .filter(|secret| !secret.is_empty())
    else {
        return Err(refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::AdminSecretMissing,
            "the first enrolment needs the Kronn admin secret: paste the content of the human-admin-secret file from the Kronn data directory",
        ));
    };
    let authenticated = state
        .db
        .with_conn(move |conn| {
            crate::db::human_credentials::admin_secret_authenticates(
                conn,
                &crate::db::human_credentials::Secret::new(secret),
            )
        })
        .await
        .map_err(internal)?;
    if !authenticated {
        return Err(refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::AdminSecretWrong,
            "this is not the current Kronn admin secret: paste the content of the human-admin-secret file from the Kronn data directory again",
        ));
    }
    let (route, channel) = (route.to_owned(), confirm.channel);
    if let Err(error) = state
        .db
        .with_conn(move |conn| trust::record_enrolment_step(conn, &route, channel))
        .await
    {
        tracing::warn!(%error, "the enrolment step could not be journalled");
    }
    Ok(())
}

/// POST /api/trust/proof/enroll — issue a seed for an authenticator. It needs
/// the admin secret (nothing proves the caller yet); replacing a confirmed
/// enrolment needs a proof of the current one as well. A pending enrolment is
/// not replaced for a few minutes: whoever started it keeps it.
pub async fn enroll_proof(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<TrustProofRequest>,
) -> Reply<TrustEnrolment> {
    if let Some(refusal) = refuse_secret_to_agent(&confirm) {
        return refusal;
    }
    let (key, dir) = match proof_store::<TrustEnrolment>(&state).await {
        Ok(store) => store,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = require_admin_secret::<TrustEnrolment>(
        &state,
        &confirm,
        request.admin_secret,
        "POST /api/trust/proof/enroll",
    )
    .await
    {
        return refusal;
    }
    let enrolled = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || trust_proof::is_enrolled(&dir))
            .await
            .unwrap_or(Ok(false))
    };
    let replacing = match enrolled {
        Ok(true) => {
            if let Err(refusal) = require_proof::<TrustEnrolment>(
                &state,
                &confirm,
                request.proof,
                "POST /api/trust/proof/enroll",
                "proof",
            )
            .await
            {
                return refusal;
            }
            true
        }
        Ok(false) => false,
        Err(error) => return proof_refusal(error),
    };
    let account = human(&state).await;
    let started = tokio::task::spawn_blocking(move || {
        trust_proof::begin_enrolment(&dir, &key, &account, now_secs(), replacing)
    })
    .await;
    match started {
        Ok(Ok(enrolment)) => (
            StatusCode::OK,
            Json(ApiResponse::ok(TrustEnrolment {
                secret: enrolment.secret,
                uri: enrolment.uri,
            })),
        ),
        Ok(Err(error)) => proof_refusal(error),
        Err(error) => internal(error.into()),
    }
}

/// POST /api/trust/proof/confirm — the first code of the authenticator turns
/// the enrolment on and returns the ten recovery codes, once. It needs the
/// admin secret too, or an agent could confirm the owner's pending seed and
/// read the recovery codes.
pub async fn confirm_proof(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<ConfirmTrustProofRequest>,
) -> Reply<TrustRecoveryCodes> {
    if let Some(refusal) = refuse_secret_to_agent(&confirm) {
        return refusal;
    }
    // A wrong first code counts toward the same lockout as any other.
    if let Err(refusal) = refuse_a_strangers_code(&confirm) {
        return refusal;
    }
    let (key, dir) = match proof_store::<TrustRecoveryCodes>(&state).await {
        Ok(store) => store,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = require_admin_secret::<TrustRecoveryCodes>(
        &state,
        &confirm,
        request.admin_secret,
        "POST /api/trust/proof/confirm",
    )
    .await
    {
        return refusal;
    }
    let confirmed = tokio::task::spawn_blocking(move || {
        trust_proof::confirm_enrolment(&dir, &key, &request.code, now_secs())
    })
    .await;
    match confirmed {
        Ok(Ok(codes)) => (
            StatusCode::OK,
            Json(ApiResponse::ok(TrustRecoveryCodes { codes })),
        ),
        Ok(Err(error)) => proof_refusal(error),
        Err(error) => internal(error.into()),
    }
}

/// POST /api/trust/proof/recovery-codes — ten new codes; the old ones stop working.
pub async fn renew_recovery_codes(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<TrustProofRequest>,
) -> Reply<TrustRecoveryCodes> {
    if let Some(refusal) = refuse_secret_to_agent(&confirm) {
        return refusal;
    }
    if let Err(refusal) = require_proof::<TrustRecoveryCodes>(
        &state,
        &confirm,
        request.proof,
        "POST /api/trust/proof/recovery-codes",
        "proof",
    )
    .await
    {
        return refusal;
    }
    let (key, dir) = match proof_store::<TrustRecoveryCodes>(&state).await {
        Ok(store) => store,
        Err(refusal) => return refusal,
    };
    match tokio::task::spawn_blocking(move || trust_proof::regenerate_recovery(&dir, &key)).await {
        Ok(Ok(codes)) => (
            StatusCode::OK,
            Json(ApiResponse::ok(TrustRecoveryCodes { codes })),
        ),
        Ok(Err(error)) => proof_refusal(error),
        Err(error) => internal(error.into()),
    }
}

/// POST /api/trust/proof/disable — remove the enrolment. Raising a level then
/// needs a new one. A **pending** enrolment (a seed issued, no first code yet)
/// has nothing to prove with: the owner cancels it with the admin secret
/// instead of waiting for it to expire, and an agent cannot.
pub async fn disable_proof(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<TrustProofRequest>,
) -> Reply<TrustProofView> {
    let (_, dir) = match proof_store::<TrustProofView>(&state).await {
        Ok(store) => store,
        Err(refusal) => return refusal,
    };
    let enrolled = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || trust_proof::is_enrolled(&dir))
            .await
            .unwrap_or(Ok(false))
    };
    match enrolled {
        Ok(true) => {
            // Nothing secret comes back, so a bridge call carrying a valid code is fine.
            if let Err(refusal) = require_proof::<TrustProofView>(
                &state,
                &confirm,
                request.proof,
                "POST /api/trust/proof/disable",
                "proof",
            )
            .await
            {
                return refusal;
            }
        }
        Ok(false) => {
            if let Some(refusal) = refuse_secret_to_agent(&confirm) {
                return refusal;
            }
            if let Err(refusal) = require_admin_secret::<TrustProofView>(
                &state,
                &confirm,
                request.admin_secret,
                "POST /api/trust/proof/disable",
            )
            .await
            {
                return refusal;
            }
        }
        Err(error) => return proof_refusal(error),
    }
    match tokio::task::spawn_blocking(move || trust_proof::disable(&dir)).await {
        Ok(Ok(())) => (StatusCode::OK, Json(ApiResponse::ok(proof_view().await))),
        Ok(Err(error)) => proof_refusal(error),
        Err(error) => internal(error.into()),
    }
}

/// `GET /api/trust/quick-exec-blocks` query: one project's blocks, or all.
#[derive(Debug, Deserialize)]
pub struct QuickExecBlocksQuery {
    #[serde(default)]
    pub project_id: Option<String>,
}

/// GET /api/trust/quick-exec-blocks — the binaries a human refused from an
/// agent, per project (KT-2212): the trust level approves no agent line of
/// that project running one of them until a human lifts it.
pub async fn quick_exec_blocks(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Query(query): Query<QuickExecBlocksQuery>,
) -> Reply<Vec<crate::models::QuickExecBinaryBlock>> {
    // The list is the human's (round 8): no bridge token reaches this route,
    // and a request the MCP bridge marked as an agent's is refused here too.
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::Validation,
            "The Quick Exec blocks are listed to a human only",
        );
    }
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::quick_execs::list_binary_blocks(conn, query.project_id.as_deref())
        })
        .await
    {
        Ok(blocks) => (StatusCode::OK, Json(ApiResponse::ok(blocks))),
        Err(error) => internal(error),
    }
}

/// The route a lift's proof is bound to.
const LIFT_BLOCK_ROUTE: &str = "POST /api/trust/quick-exec-blocks/lift";

/// POST /api/trust/quick-exec-blocks/lift — a human lifts the block on one
/// binary in one project (KT-2212, owner decision of 5 December 2026). Only a
/// human, and only explicitly: an agent (bridge token or marker) is refused,
/// and the lift asks what raising a level asks — the explicit confirmation,
/// and the authenticator code when one is enrolled. Activating a line never
/// lifts a block.
pub async fn lift_quick_exec_block(
    State(state): State<AppState>,
    confirm: Confirm,
    Json(request): Json<crate::models::LiftQuickExecBinaryBlockRequest>,
) -> Reply<bool> {
    if confirm.is_bridge() {
        return refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::Validation,
            "Only a human lifts a Quick Exec block: an agent cannot",
        );
    }
    let project = request.project_id.trim().to_owned();
    let binary = crate::db::quick_execs::binary_of(&request.binary);
    if project.is_empty() || binary.is_empty() {
        return refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::Validation,
            "project_id and binary are required",
        );
    }
    if !request.confirmed {
        return refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::RaiseConfirmationRequired,
            "lifting a Quick Exec block needs confirmed: true — the dialog's confirmation",
        );
    }
    // No code yet, while one is needed (round 8): ask for it without
    // checking, so asking costs no failed attempt toward the lockout and
    // journals no refused proof.
    if confirm.code(request.proof.clone()).is_none() && code_required(&confirm).await {
        return refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::StrongConfirmationRequired,
            "Lifting a Quick Exec block needs the authenticator code",
        );
    }
    if let Err(refusal) = require_raise_proof::<bool>(
        &state,
        &confirm,
        request.proof.clone(),
        LIFT_BLOCK_ROUTE,
        &format!("quick-exec-block:{project}:{binary}"),
    )
    .await
    {
        return refusal;
    }
    match state
        .db
        .with_conn(move |conn| crate::db::quick_execs::lift_binary_block(conn, &project, &binary))
        .await
    {
        Ok(true) => (StatusCode::OK, Json(ApiResponse::ok(true))),
        Ok(false) => refused(
            StatusCode::NOT_FOUND,
            ApiErrorCode::QuickExecBlockAlreadyLifted,
            "No such block: it was lifted already",
        ),
        Err(error) => internal(error),
    }
}

#[cfg(test)]
#[path = "trust_judge_tests.rs"]
mod judge_tests;
