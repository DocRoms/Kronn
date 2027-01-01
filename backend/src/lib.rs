// Test fixtures may start processes directly; production code cannot (clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]
// Without `full-tests` (the macOS portability job) most unit-test modules are
// configured out, so test-only helpers that remain `cfg(test)` go unused.
// Scoped to test builds: production code keeps both lints with any feature set.
#![cfg_attr(
    all(test, not(feature = "full-tests")),
    allow(dead_code, unused_imports)
)]

pub mod acp {
    pub use kronn_l3::acp::*;
}
pub mod agents {
    pub use kronn_l3::agents::*;
    pub mod media_runner;
    pub mod readiness;
}
pub mod api {
    pub use kronn_l3::api::*;
    pub mod agents;
    pub mod api_call_logs;
    pub mod bundle;
    pub mod cli_telemetry;
    pub mod compare;
    pub mod context_audit;
    pub mod contribution;
    pub mod debug;
    pub mod default_contents;
    pub mod desktop_port;
    pub mod directives;
    pub mod disc_portability;
    pub mod disc_workspace;
    pub mod discussion_actions;
    pub mod discussion_video_sequence;
    pub mod discussion_weight;
    pub mod docs;
    pub mod execution_variables;
    pub mod export_folder;
    pub mod github_connection;
    pub mod human_credentials;
    pub mod id_resolver;
    pub mod learnings;
    pub mod library_archive;
    pub mod live_page_actions;
    pub mod maintenance;
    pub mod model_catalog;
    pub mod openapi;
    pub mod page_archive;
    pub mod page_gate;
    pub mod page_history;
    pub mod page_refresh;
    pub mod page_state;
    pub mod page_transfer;
    pub mod profiles;
    pub mod publish_bundle;
    pub mod resource_refs;
    pub mod rtk;
    pub mod rtk_state;
    pub mod setup;
    pub mod stats;
    pub mod themes;
    pub mod ui_preferences;
    pub mod usage;
    pub mod user_context;
    pub mod version;
}
pub mod core {
    pub use kronn_l3::core::*;
    pub mod backup;
    pub mod context_audit;
    pub mod faithfulness;
    pub mod key_discovery;
    pub mod learning_doc;
    pub mod learning_gate;
    pub mod learning_promote;
    pub mod learning_scope;
    pub mod learning_sweep;
    pub mod media_probe;
    pub mod quick_exec_templates;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "redact_debug_test.rs"]
    pub mod redact_debug_test;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "registry_test.rs"]
    pub mod registry_test;
    pub mod review_payload;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "scanner_test.rs"]
    pub mod scanner_test;
    pub mod set_aside;
    pub mod static_context;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "template_homogeneity_test.rs"]
    pub mod template_homogeneity_test;
    pub mod usage;
}
pub mod db {
    pub use kronn_l3::db::*;
    pub mod context_audits;
    pub mod discussion_video_sequences;
    pub mod discussion_weight;
    pub mod id_resolver;
    #[cfg(test)]
    pub mod insert_redaction_measure;
    #[cfg(all(test, feature = "full-tests"))]
    pub mod large_db_measure;
    pub mod learnings;
    pub mod page_archive;
    pub mod page_state;
    pub mod quick_exec_runs;
    #[cfg(all(test, feature = "full-tests"))]
    pub mod release_gate_tests;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "tests.rs"]
    pub mod tests;
    pub mod ui_preferences;
    #[cfg(all(test, feature = "full-tests"))]
    pub mod upgrade_fixture_tests;
}
pub use kronn_l3::debug_without_secrets;
pub use kronn_l3::delivery;
pub use kronn_l3::http_transport;
pub use kronn_l3::models;
pub use kronn_l3::state;
pub mod workflows {
    pub use kronn_l3::workflows::*;
    pub mod interrupted_worktrees;
}

/// The hooks a lower crate calls into and whose provider is missing from this
/// binary. Empty in the server: a hook left without its provider would turn a
/// call into an error (or a silent no-op) only when the path is taken.
pub fn missing_uplinks() -> Vec<&'static str> {
    use crate::core::{uplink, uplink_state};
    fn name<T: inventory::Collect>() -> Option<&'static str> {
        uplink::linked::<T>()
            .is_none()
            .then(std::any::type_name::<T>)
    }
    [
        name::<crate::db::discussion_questions::briefing::OnCardAnswered>(),
        name::<uplink::AgentMessageIngest>(),
        name::<uplink::MessageQuestionIngest>(),
        name::<uplink::PageActionIngest>(),
        name::<uplink::AuditsAwaitingValidation>(),
        name::<uplink::TaskExecutionLookup>(),
        name::<uplink::TaskDodAdoption>(),
        name::<uplink::TrustWithdrawal>(),
        name::<uplink::ApiCallSecrets>(),
        name::<uplink::LoadableToolDeclarations>(),
        name::<uplink::PageResources>(),
        name::<uplink::ConfigApplied>(),
        name::<uplink::ConfigMigration>(),
        name::<uplink::MaskedCommand>(),
        name::<uplink_state::DiscussionCreate>(),
        name::<uplink_state::StopValidationAgents>(),
        name::<uplink_state::CompleteReviewedBriefing>(),
        name::<uplink_state::EscalatedFallback>(),
        name::<uplink_state::WorkflowRoomTools>(),
        name::<uplink_state::WorkflowTestTools>(),
        name::<uplink_state::StepRoomAppend>(),
        name::<crate::workflows::trigger_workflow_step::TriggeredRunAdmission>(),
        name::<uplink_state::HttpCatalogRefresh>(),
        name::<crate::db::BootStep>(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod uplink_tests {
    #[test]
    fn every_hook_has_its_provider_in_the_top_crate() {
        assert_eq!(super::missing_uplinks(), Vec::<&str>::new());
    }

    #[test]
    fn documentation_and_briefing_operations_have_exactly_one_provider() {
        use crate::core::uplink_state::{CompleteReviewedBriefing, StopValidationAgents};
        use crate::db::discussion_questions::briefing::OnCardAnswered;
        assert_eq!(
            inventory::iter::<StopValidationAgents>.into_iter().count(),
            1
        );
        assert_eq!(
            inventory::iter::<CompleteReviewedBriefing>
                .into_iter()
                .count(),
            1
        );
        assert_eq!(inventory::iter::<OnCardAnswered>.into_iter().count(), 1);
    }

    /// A hook added to a lower crate is checked at boot too.
    #[test]
    fn missing_uplinks_names_every_declared_hook() {
        let src = std::path::Path::new(crate::BACKEND_DIR).join("src");
        let checked = std::fs::read_to_string(src.join("lib.rs")).unwrap();
        for file in [
            "core/uplink.rs",
            "core/uplink_state.rs",
            "db/mod.rs",
            "db/discussion_questions/briefing.rs",
        ] {
            let text = std::fs::read_to_string(src.join(file)).unwrap();
            for declared in text.split("inventory::collect!(").skip(1) {
                let hook = declared.split(')').next().unwrap();
                assert!(
                    checked.contains(&format!("::{hook}>()")),
                    "{hook} ({file}) is not listed in missing_uplinks"
                );
            }
        }
    }

    #[test]
    fn the_database_boot_steps_are_all_linked_and_ordered_apart() {
        let mut orders: Vec<u16> = inventory::iter::<crate::db::BootStep>
            .into_iter()
            .map(|step| step.order)
            .collect();
        orders.sort_unstable();
        // Windows repairs the separators of saved worktree paths first.
        let first: &[u16] = if cfg!(windows) { &[5] } else { &[] };
        let expected = [first, &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110]].concat();
        assert_eq!(orders, expected);
    }
}

#[cfg(test)]
mod crate_layout_tests {
    use std::path::{Path, PathBuf};

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The lints read `*_up.rs` and `uptests/` as test code without parsing a
    /// `cfg`: that holds only while nothing but a `#[cfg(test)] mod uptests`
    /// reaches them.
    #[test]
    fn up_files_are_reached_only_through_a_test_only_uptests_module() {
        let src = Path::new(crate::BACKEND_DIR).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let test_only = |path: &Path| {
            path.parent().is_some_and(|dir| dir.ends_with("uptests"))
                || path.to_string_lossy().ends_with("_up.rs")
        };
        let texts: Vec<(PathBuf, String)> = files
            .iter()
            .map(|path| (path.clone(), std::fs::read_to_string(path).unwrap()))
            .collect();
        let mut wrappers = 0;
        for (path, _) in texts.iter().filter(|(path, _)| test_only(path)) {
            let name = path.file_name().unwrap().to_string_lossy();
            let wrapper = path.parent().unwrap().ends_with("uptests");
            // A wrapper is declared by its module name, an up file by its path.
            let needle = if wrapper {
                format!("mod {};", name.trim_end_matches(".rs"))
            } else {
                format!("/{name}\"]")
            };
            let users: Vec<&PathBuf> = texts
                .iter()
                .filter(|(other, text)| other != path && text.contains(&needle))
                .map(|(other, _)| other)
                .collect();
            assert!(
                !users.is_empty(),
                "{} is compiled by no crate",
                path.display()
            );
            for user in users {
                if wrapper {
                    wrappers += 1;
                    let root = std::fs::read_to_string(user).unwrap();
                    let (before, inside) =
                        root.split_once("\nmod uptests {").unwrap_or_else(|| {
                            panic!("{} names {name} outside `mod uptests`", user.display())
                        });
                    assert!(
                        inside.contains(&needle),
                        "{} names {name} outside `mod uptests`",
                        user.display()
                    );
                    let gate = before.lines().rev().find(|line| line.starts_with("#[cfg"));
                    assert_eq!(gate, Some("#[cfg(test)]"), "{}", user.display());
                } else {
                    assert!(
                        test_only(user),
                        "{} is included by {}, which is not test-only",
                        path.display(),
                        user.display()
                    );
                }
            }
        }
        assert!(wrappers > 0, "no wrapper was checked");
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod api_tests;
#[cfg(all(test, feature = "full-tests"))]
mod french_register_tests;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    routing::{delete, get, patch, post, put},
    Router,
};
use std::sync::Arc;
use tokio::sync::RwLock;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};

pub use crate::core::task_worker_lane_settings::arm_lane_settings;
pub use crate::db::Database;
pub(crate) use crate::http_transport::{bearer_credential, frontend_origins, logged_uri};
pub use crate::models::AppConfig;

/// The `backend/` folder, the same in every crate of the workspace.
pub const BACKEND_DIR: &str = env!("CARGO_MANIFEST_DIR");
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

/// Loads the config (defaults when none is saved) and arms the process-wide
/// timezone and anti-hallucination mode from it. Every entry point (standalone,
/// desktop) loads its config through this, so no scheduler tick or preview runs
/// in the wrong zone and the first agent run already honours the saved mode.
pub async fn load_startup_config() -> anyhow::Result<AppConfig> {
    load_startup_config_with(
        crate::core::timezone::detect_machine_timezone,
        crate::core::anti_halluc::set_mode,
    )
    .await
}

/// Arm every project's AI doc folder override from the database (KT-263).
/// Both entry points call it once the database is open.
pub async fn arm_docs_locations(database: &Arc<Database>) -> anyhow::Result<()> {
    let rows = database
        .with_read_conn(crate::db::projects::list_docs_dir_overrides)
        .await?;
    crate::core::docs_location::load_project_overrides(rows);
    Ok(())
}

// `arm_mode` is injected so tests observe the arming without touching the
// process-global mode that many other tests set.
async fn load_startup_config_with(
    detect: impl FnOnce() -> chrono_tz::Tz,
    arm_mode: impl FnOnce(&str),
) -> anyhow::Result<AppConfig> {
    let config = match crate::core::config::load().await? {
        Some(cfg) => cfg,
        None => crate::core::config::default_config_without_key(),
    };
    crate::core::timezone::apply_with(config.server.timezone.as_deref(), detect());
    arm_mode(&config.server.anti_hallucination_mode);
    crate::core::anti_halluc::set_citation_lines(config.server.citation_line_numbers);
    // KT-1596 — behind a declared proxy the owner recovers with a proof read from
    // the data directory: have it there before anything can need it.
    crate::core::net_expose::arm_local_proof(&config.server);
    crate::core::build_queue::configure(config.workers.max_concurrent_builds);
    // Whether agents read the machine's personal configuration: published here,
    // by the step both binaries share, so a desktop restart keeps the saved value.
    crate::core::agent_user_config::set_global(config.workers.agents_read_user_config);
    Ok(config)
}

/// Resolve the encryption key and load the stored credentials, right after the
/// database opens. Both startup paths call this; an `Err` must stop the boot:
/// continuing could mint or mirror over the only copy of the key (KT-1007).
/// `env_auth_token` (an operator-set `KRONN_AUTH_TOKEN`, already removed from
/// the environment) becomes the stored token when none exists, and enables auth.
pub async fn resolve_key_and_credentials(
    config: &mut AppConfig,
    database: &Arc<Database>,
    env_auth_token: Option<String>,
) -> anyhow::Result<()> {
    // Every step below needs the key; macOS can ask for a password at each read.
    let _once = crate::core::keyvault::SingleKeychainRead::begin();
    resolve_key_and_credentials_in_mode(
        config,
        database,
        env_auth_token,
        crate::core::credential_store::BootMode::Startup,
    )
    .await
}

/// As [`resolve_key_and_credentials`]; `BootMode::Restore` (a running instance
/// setting up a key again) never changes whether auth is enabled.
pub(crate) async fn resolve_key_and_credentials_in_mode(
    config: &mut AppConfig,
    database: &Arc<Database>,
    env_auth_token: Option<String>,
    mode: crate::core::credential_store::BootMode,
) -> anyhow::Result<()> {
    let key_outcome = match crate::core::keystore::reconcile(config, database).await {
        Ok(outcome) => {
            tracing::info!("Encryption key reconciled: {outcome:?}");
            outcome
        }
        Err(e) => {
            tracing::error!("{e:#}");
            return Err(e);
        }
    };
    let dir = crate::core::config::config_dir()?;
    match crate::core::credential_store::boot(
        config,
        database.clone(),
        &dir,
        &key_outcome,
        env_auth_token.as_deref(),
        mode,
    )
    .await
    {
        Ok(result) => {
            crate::core::credential_store::record_boot_failure(&dir, None);
            tracing::info!("Credential store: {result:?}");
        }
        Err(e) if crate::core::credential_store::is_armed(&dir) => tracing::error!(
            "Credential store armed, but finishing its migration failed (the next start \
             completes it): {e:#}"
        ),
        Err(e) => {
            tracing::error!("Credential store not armed, config.toml left as it is: {e:#}");
            if config.encryption_secret.is_some() {
                // The key is fine: say why the credentials are missing.
                crate::core::credential_store::record_boot_failure(&dir, Some(format!("{e:#}")));
            }
            // A stored token we did not load is "auth locked", never "no auth";
            // neither the token nor its auth flag could be read, so fail closed.
            if config.server.auth_token.is_none()
                && crate::core::credential_store::stored_auth_token_exists(database)
                    .await
                    .unwrap_or(true)
            {
                config.server.auth_locked = true;
                config.server.auth_enabled = true;
            }
            // Auth on with no token loaded is never "open": fail closed.
            if config.server.auth_enabled && config.server.auth_token.is_none() {
                config.server.auth_locked = true;
            }
        }
    }
    // A stored token that cannot be read (row under another key) is never
    // replaced by the env token: that one then serves this session only.
    let stored_token_unreadable = config.server.auth_locked && config.server.auth_token.is_none();
    if crate::core::credential_store::is_armed(&dir) && !stored_token_unreadable {
        // A different stored token wins (with a warning), as config.toml did before.
        crate::core::config::adopt_env_auth_token(&mut config.server, env_auth_token);
    } else if let Some(token) = env_auth_token.filter(|t| !t.is_empty()) {
        // Store not armed (key locked), or its token unreadable: the operator's
        // token serves this session only, never written in plaintext nor
        // replacing the stored one.
        if config.server.auth_token.is_none() {
            config.server.auth_token = Some(token);
            config.server.auth_token_session_only = true;
        }
        config.server.auth_enabled = true;
    }
    if config.server.auth_token.is_some() {
        config.server.auth_locked = false;
    } else if config.server.auth_locked {
        tracing::error!(
            "API auth is LOCKED: the stored auth token cannot be decrypted. Every route except \
             health and the recovery routes is refused until the key is restored (Settings → \
             Recovery, or POST /api/config/recovery/restore)."
        );
    }
    Ok(())
}

/// Persist named connections for legacy provider configuration before runtime
/// state is constructed. Both standalone and embedded startup paths call this
/// shared bootstrap after key reconciliation.
pub async fn bootstrap_external_api_connections(
    database: &Database,
    config: &mut AppConfig,
) -> anyhow::Result<bool> {
    let legacy_connection_config = config.clone();
    let runtime_connections = database
        .with_conn(move |conn| {
            crate::db::external_api_connections::backfill_legacy_config(
                conn,
                &legacy_connection_config,
            )?;
            crate::db::external_api_connections::carry_agent_tools_off(
                conn,
                &legacy_connection_config,
            )?;
            crate::db::external_api_connections::runtime_connections(conn)
        })
        .await?;
    let mut changed = false;
    for connection in runtime_connections {
        changed = crate::db::external_api_connections::sync_runtime_config(&connection, config)
            || changed;
    }
    Ok(changed)
}

/// KT-2103 — once, carry the per-agent "full access" switch of Claude Code and
/// Codex into access-level rows, so no agent gains or loses access before the
/// owner picks a level. Idempotent; returns how many rows it wrote.
pub async fn bootstrap_access_levels(
    database: &Database,
    config: &AppConfig,
) -> anyhow::Result<usize> {
    let switches: Vec<(String, bool)> = [models::AgentType::ClaudeCode, models::AgentType::Codex]
        .into_iter()
        .map(|agent| {
            (
                db::trust::agent_key(&agent),
                config.agents.full_access_for(&agent),
            )
        })
        .collect();
    database
        .with_conn(move |conn| db::trust::migrate_agent_switches(conn, &switches))
        .await
}

// ─── Auth Middleware ─────────────────────────────────────────────────────────

/// Bearer token authentication middleware.
/// - Skips auth for /api/health (Docker healthcheck) and the gateway's frame-src read
/// - Skips auth when no token is configured
/// - Skips auth for localhost requests (self-hosted: the user is always on the same machine)
/// - Requires Bearer token for remote requests (peers, external API calls)
async fn auth_middleware(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut request: axum::extract::Request,
    next: Next,
) -> Result<axum::response::Response, StatusCode> {
    // The MCP bridge marks every request an agent wrote, whatever bearer it
    // carries (KT-1490). The handlers read it as « not a human », and nothing
    // reads its absence as « a human »: it only ever lowers a request.
    if let Some(marker) = crate::core::bridge_token::AgentMarker::from_headers(&headers) {
        request.extensions_mut().insert(marker);
    }
    // Skip auth for health endpoint (Docker healthcheck)
    if request.uri().path() == "/api/health"
        || request.uri().path() == api::live_pages::EMBED_FRAME_SRC_PATH
    {
        return Ok(next.run(request).await);
    }

    // Skip auth for WebSocket endpoint — ws.rs handles authentication
    // via invite code verification in the first Presence message. A credential
    // presented anyway must be the operator token: a bridge token never opens
    // the event bus, and a wrong one never falls back to loopback trust.
    if request.uri().path() == "/api/ws" {
        if carries_bridge_token(&headers) && bearer_credential(&headers).is_none() {
            return Err(StatusCode::FORBIDDEN);
        }
        let query = request.uri().query().map(str::to_owned);
        if let Some(status) = ws_credential_refusal(&state, &headers, query.as_deref()).await {
            return Err(status);
        }
        return Ok(next.run(request).await);
    }

    // Skip the bearer check for the cross-instance "claim by token" endpoint —
    // a remote peer has no bearer token. It self-authenticates via its invite
    // code in the body, validated against our contacts in the handler (same
    // trust model as the WS Presence handshake).
    // `/api/contacts/pair` is the same: a peer completing a pairing has no token
    // yet, and the handler only accepts a live pairing code.
    if request.uri().path() == "/api/disc/claim-by-token"
        || request.uri().path() == "/api/disc/fetch-file"
        || request.uri().path() == "/api/contacts/pair"
    {
        // These answer remote peers; a Kronn-launched agent's token never.
        if carries_bridge_token(&headers) {
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(next.run(request).await);
    }
    // A bridge token in any other Authorization form than a bearer is not a
    // way around the gate.
    if carries_bridge_token(&headers) && bearer_credential(&headers).is_none() {
        return Err(StatusCode::FORBIDDEN);
    }

    let config = state.config.read().await;
    let auth_enabled = config.server.auth_enabled;
    let expected_token = config.server.auth_token.clone();
    // KT-1596 — behind a TLS proxy on this machine every network request arrives
    // from loopback, so the loopback bypass would let the whole network in:
    // the token is then required from loopback too. Docker is no exception: a
    // proxy on the host reaches nginx from the bridge gateway, which counts as
    // local, and `X-Real-IP` then names that gateway, not the remote user.
    let proxy_fronted = !crate::core::net_expose::loopback_peer_is_owner(
        crate::core::net_expose::proxy_declared_for(&config.server),
    );
    let strict_localhost = config.server.auth_strict_localhost || proxy_fronted;
    let auth_locked = config.server.auth_locked && auth_enabled && expected_token.is_none();
    let key_in_use = config.encryption_secret.is_some();
    drop(config);

    // A stored token that cannot be decrypted is not "auth off": only the routes
    // that bring the key or a token back stay open, and only to a local caller.
    // Strict-localhost is ignored here: no token can be checked anyway. A proxy
    // on this machine is not: its loopback peer is the network, not the owner.
    if auth_locked {
        // Behind a declared proxy the peer address is the proxy: the owner at
        // this machine proves themself with the data directory's local proof.
        let proof_matches = proxy_fronted
            && crate::core::config::config_dir().is_ok_and(|dir| {
                crate::core::net_expose::local_proof_matches(
                    &dir,
                    headers
                        .get(crate::core::net_expose::LOCAL_PROOF_HEADER)
                        .and_then(|v| v.to_str().ok()),
                )
            });
        let local = crate::core::net_expose::recovery_caller_is_local(
            proxy_fronted,
            request_is_local_ip(&headers, &request),
            proof_matches,
        );
        let bridge_bearer = carries_bridge_token(&headers);
        // A bridge token never reaches the recovery routes, locked or not.
        if !bridge_bearer && auth_locked_allows(request.uri().path(), local, key_in_use) {
            // The owner's code on a recovery route is checked as theirs (KT-2332).
            request
                .extensions_mut()
                .insert(api::strong_confirm::LocalOrToken(local));
            return Ok(next.run(request).await);
        }
        return Ok(auth_locked_refusal(proxy_fronted));
    }

    // Trust primitives, computed once. `local_trusted` is the self-hosted bypass
    // (a request from a local IP, unless the user opted into strict-localhost);
    // `has_valid_token` is a correct Bearer token. See
    // `net_expose::caller_is_local` for what counts as local.
    let local_trusted = !strict_localhost && request_is_local_ip(&headers, &request);
    let bearer = bearer_credential(&headers);
    let has_valid_token = bearer.is_some_and(|bearer| {
        crate::core::bridge_token::operator_token_matches(expected_token.as_deref(), bearer)
    });
    // A bridge token is a narrower statement than the origin: it never falls
    // back to loopback trust, even when dead (KT-1006).
    if let Some(token) = bearer.filter(|token| {
        !has_valid_token && token.starts_with(crate::core::bridge_token::TOKEN_PREFIX)
    }) {
        let token = token.to_owned();
        return Ok(bridge_gate(&state, &token, request, next).await);
    }
    // A bearer that matches nothing is refused outright: presenting a wrong
    // credential never falls back to loopback trust.
    if bearer.is_some() && !has_valid_token {
        return Err(StatusCode::UNAUTHORIZED);
    }
    // KT-2332: a handler that widens the host only on some answers (a Docker
    // elevation card) asks for the same trust as a destructive route there.
    request
        .extensions_mut()
        .insert(api::strong_confirm::LocalOrToken(destructive_trust(
            local_trusted,
            has_valid_token,
        )));

    // KT-2333: the route pattern, as the bridge gate reads it, so a value in
    // the path never turns one route into another.
    let gate_path = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());
    if auth_allows(
        request.method(),
        &gate_path,
        auth_enabled,
        expected_token.is_some(),
        local_trusted,
        has_valid_token,
    ) {
        return Ok(next.run(request).await);
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Routes reachable while auth is locked: the recovery status and restore,
/// from a local caller (health is answered before the auth check).
const AUTH_LOCKED_ROUTES: &[&str] = &[
    "/api/config/recovery/status",
    "/api/config/recovery/restore",
];

/// With the key in use (only the token row is unreadable), a local caller may
/// also set a new token: the explicit replacement of that row. With an
/// authenticator enrolled the screen buys that call's grant first (KT-2332).
const AUTH_LOCKED_ROUTES_WITH_KEY: &[&str] =
    &["/api/config/auth-token/regenerate", "/api/trust/grants"];

/// With the key lost, a local caller may set the locked secrets aside and
/// start a new key (non-secret data stays).
const AUTH_LOCKED_ROUTES_WITHOUT_KEY: &[&str] = &["/api/config/recovery/start-new-key"];

fn auth_locked_allows(path: &str, local_caller: bool, key_in_use: bool) -> bool {
    local_caller
        && (AUTH_LOCKED_ROUTES.contains(&path)
            || (key_in_use && AUTH_LOCKED_ROUTES_WITH_KEY.contains(&path))
            || (!key_in_use && AUTH_LOCKED_ROUTES_WITHOUT_KEY.contains(&path)))
}

fn auth_locked_refusal(proxy_fronted: bool) -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut error = "API authentication is locked: the stored auth token cannot be decrypted \
                     until the encryption key is restored (Settings → Recovery, or POST \
                     /api/config/recovery/restore with the recovery passphrase)."
        .to_string();
    if proxy_fronted {
        // Every request comes through the declared proxy: recovery is done at
        // the machine, carrying the proof only its owner can read.
        error.push_str(&format!(
            " A TLS proxy is declared, so recovery is only accepted from this machine, \
             with the `{}` header set to the content of the `{}` file in the Kronn data \
             directory.",
            crate::core::net_expose::LOCAL_PROOF_HEADER,
            crate::core::net_expose::LOCAL_PROOF_FILE
        ));
    }
    (
        StatusCode::LOCKED,
        axum::Json(serde_json::json!({
            "success": false,
            "data": null,
            "error_code": "auth_locked",
            "error": error
        })),
    )
        .into_response()
}

/// Whether the Authorization header carries a bridge token, in any form.
fn carries_bridge_token(headers: &HeaderMap) -> bool {
    headers
        .get_all("authorization")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.contains(crate::core::bridge_token::TOKEN_PREFIX))
}

/// The refusal for a WebSocket upgrade presenting a credential (bearer header
/// or `token` query) other than the operator token: 403 for a live bridge
/// token, 401 for anything else. `None` = no credential, or the operator's.
async fn ws_credential_refusal(
    state: &AppState,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Option<StatusCode> {
    let bearer = bearer_credential(headers).map(str::to_owned);
    let query_token = query.and_then(|query| {
        query.split('&').find_map(|pair| {
            pair.strip_prefix("token=")
                .map(crate::core::bridge_token::percent_decode)
        })
    });
    let presented: Vec<String> = bearer
        .into_iter()
        .chain(query_token)
        .chain(crate::api::ws::subprotocol_credential(headers))
        .collect();
    if presented.is_empty() {
        return None;
    }
    let (expected, locked) = {
        let config = state.config.read().await;
        let server = &config.server;
        (
            server.auth_token.clone(),
            server.auth_locked && server.auth_enabled && server.auth_token.is_none(),
        )
    };
    // Locked, no credential can be checked: refused like every other route.
    if locked {
        return Some(StatusCode::LOCKED);
    }
    if presented.iter().all(|credential| {
        crate::core::bridge_token::operator_token_matches(expected.as_deref(), credential)
    }) {
        return None;
    }
    if presented
        .iter()
        .any(|credential| crate::core::bridge_token::lookup(credential).is_some())
    {
        return Some(StatusCode::FORBIDDEN);
    }
    Some(StatusCode::UNAUTHORIZED)
}

/// Largest JSON body a bridge-token request may carry (its ids are read before
/// the handler runs). It also bounds the buffered response, so it holds a Page
/// at its 24 MiB HTML guard, escaped, with its datasets (#252).
const BRIDGE_BODY_LIMIT: usize = 64 * 1024 * 1024;

fn bridge_refusal(status: StatusCode, message: &str) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        status,
        axum::Json(serde_json::json!({ "success": false, "data": null, "error": message })),
    )
        .into_response()
}

/// Largest body a trust write carries: a level and a code.
const TRUST_CONFIRM_BODY_LIMIT: usize = 64 * 1024;

/// A bridge-token request on a trust write: refused unless it carries a code
/// (the `X-Kronn-Confirm` header or a `proof` field), which the handler then
/// verifies. The request reaches the handler marked as the bridge channel.
async fn trust_confirm_gate(
    grant: &std::sync::Arc<crate::core::bridge_token::BridgeGrant>,
    request: axum::extract::Request,
    next: Next,
) -> axum::response::Response {
    let (mut parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, TRUST_CONFIRM_BODY_LIMIT).await else {
        return bridge_refusal(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
    };
    let in_header = parts
        .headers
        .get(crate::api::trust::CONFIRM_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|code| !code.trim().is_empty());
    let in_body = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|json| {
            json.get("proof")
                .and_then(|p| p.as_str().map(str::to_owned))
        })
        .is_some_and(|code| !code.trim().is_empty());
    if !in_header && !in_body {
        return bridge_refusal(
            StatusCode::FORBIDDEN,
            "a trust setting changes only with a strong-confirmation code: send the owner's code in the X-Kronn-Confirm header or a `proof` field",
        );
    }
    parts
        .extensions
        .insert(crate::core::bridge_token::BridgeCaller {
            token_id: grant.id.clone(),
            project: None,
            own_discussions: grant.own_discussions(),
            own_run: grant.scope.workflow_run_id.clone(),
            agent: grant.scope.agent.clone(),
            room_agent_of: grant.scope.room_grant_discussions.clone(),
            own_execution: grant.scope.task_execution_id.clone(),
            own_sessions: grant.own_sessions(),
            full_access: false,
        });
    next.run(axum::extract::Request::from_parts(
        parts,
        axum::body::Body::from(bytes),
    ))
    .await
}

/// KT-1496 — a bridge-token request on a protected route (one that returns a
/// secret or destroys data) outside the bridge list: refused unless it carries
/// a code or a grant, which the strong gate then verifies and spends for that
/// one action. Nothing enrolled, nothing accepted: the gate refuses it there.
async fn strong_code_gate(
    grant: &std::sync::Arc<crate::core::bridge_token::BridgeGrant>,
    request: axum::extract::Request,
    next: Next,
) -> axum::response::Response {
    let (mut parts, body) = request.into_parts();
    let declared_small = parts
        .headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .is_none_or(|size| size <= 1024 * 1024);
    let (presented, body) = if declared_small {
        crate::api::strong_confirm::presented_by(&parts, body).await
    } else {
        (
            crate::api::strong_confirm::Presented::from_headers(&parts.headers),
            body,
        )
    };
    if presented.is_empty() {
        return bridge_refusal(
            StatusCode::FORBIDDEN,
            "this route is not available to a Kronn-launched agent's bridge token without the owner's strong-confirmation code: send it in the X-Kronn-Confirm header or a `kronn_confirm` field",
        );
    }
    parts
        .extensions
        .insert(crate::core::bridge_token::BridgeCaller {
            token_id: grant.id.clone(),
            project: None,
            own_discussions: grant.own_discussions(),
            own_run: grant.scope.workflow_run_id.clone(),
            agent: grant.scope.agent.clone(),
            room_agent_of: grant.scope.room_grant_discussions.clone(),
            own_execution: grant.scope.task_execution_id.clone(),
            own_sessions: grant.own_sessions(),
            full_access: false,
        });
    parts
        .extensions
        .insert(crate::api::strong_confirm::BridgeCodePass);
    parts.extensions.insert(presented);
    next.run(axum::extract::Request::from_parts(parts, body))
        .await
}

/// Admit a bridge-token request only on its positive list and its scope.
async fn bridge_gate(
    state: &AppState,
    token: &str,
    request: axum::extract::Request,
    next: Next,
) -> axum::response::Response {
    use crate::core::bridge_token;
    use axum::extract::FromRequestParts;
    let Some(grant) = bridge_token::lookup(token) else {
        return bridge_refusal(
            StatusCode::UNAUTHORIZED,
            "bridge token is not live (its launch ended or the backend restarted)",
        );
    };
    let method = request.method().as_str().to_owned();
    let pattern = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_default();
    if bridge_token::person_only_route(&method, &pattern) {
        return bridge_refusal(
            StatusCode::FORBIDDEN,
            "this route is not available to a Kronn-launched agent's bridge token, code or not",
        );
    }
    // KT-2342 PERSON_ONLY_ROUTES — a contact grant is a person's act: refused
    // before any code the token carries is checked, so none is spent.
    if bridge_token::contact_grant_route(&method, &pattern) {
        return bridge_refusal(
            StatusCode::FORBIDDEN,
            crate::api::strong_confirm::PERSON_ONLY,
        );
    }
    // KT-1492: the code is the proof, whatever the channel. A trust write is not
    // on the bridge list, but a bridge token carrying a strong-confirmation code
    // reaches it; the handler checks the code (single use, bound to this route
    // and object, journalled as the bridge channel, lockout after 5 failures).
    if bridge_token::trust_confirm_route(&method, &pattern) {
        return trust_confirm_gate(&grant, request, next).await;
    }
    // KT-1496: a route that returns a secret or destroys data is reachable the
    // same way (the code is the proof), for that one action.
    if bridge_token::route_for(&method, &pattern).is_none()
        && crate::core::strong_confirm::protection(&method, &pattern)
            != crate::core::strong_confirm::Protection::Open
    {
        return strong_code_gate(&grant, request, next).await;
    }
    let Some(route) = bridge_token::route_for(&method, &pattern) else {
        tracing::warn!(target: "kronn::bridge_token", token = %grant.id, %method, route = %pattern,
            "bridge token refused on a route outside its list");
        return bridge_refusal(
            StatusCode::FORBIDDEN,
            "this route is not available to a Kronn-launched agent's bridge token",
        );
    };
    let (mut parts, body) = request.into_parts();
    let path_params: Vec<(String, String)> =
        match axum::extract::RawPathParams::from_request_parts(&mut parts, state).await {
            Ok(params) => params
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            // A declared id that cannot be read must not pass unchecked.
            Err(_) if !route.params.is_empty() => {
                return bridge_refusal(StatusCode::BAD_REQUEST, "invalid path parameters")
            }
            Err(_) => Vec::new(),
        };
    let query = parts.uri.query().map(str::to_owned);
    let content_type = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        });
    let is_json = content_type
        .as_deref()
        .is_some_and(|mime| mime == "application/json" || mime.ends_with("+json"));
    // A body the gate cannot read is not a way around its checks: only the
    // context-file and library uploads are multipart; the library's handler decides
    // the space itself.
    let multipart_upload = pattern == "/api/discussions/{id}/context-files"
        || (pattern == "/api/assets" && method == "POST");
    if !is_json && content_type.is_some() && !multipart_upload && method != "GET" {
        return bridge_refusal(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "a bridge-token request body must be JSON",
        );
    }
    let (body, json) = if is_json {
        let Ok(bytes) = axum::body::to_bytes(body, BRIDGE_BODY_LIMIT).await else {
            return bridge_refusal(
                StatusCode::PAYLOAD_TOO_LARGE,
                "bridge request body too large",
            );
        };
        // The bridge labels every request JSON, a body-less GET included.
        if bytes.is_empty() && method == "GET" {
            (axum::body::Body::from(bytes), None)
        } else {
            let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return bridge_refusal(StatusCode::BAD_REQUEST, "invalid JSON body");
            };
            (axum::body::Body::from(bytes), Some(json))
        }
    } else if multipart_upload {
        (body, None)
    } else {
        // Not labelled JSON (a GET included): read, and refused unless empty,
        // so no body reaches a handler unchecked.
        let Ok(bytes) = axum::body::to_bytes(body, BRIDGE_BODY_LIMIT).await else {
            return bridge_refusal(
                StatusCode::PAYLOAD_TOO_LARGE,
                "bridge request body too large",
            );
        };
        if !bytes.is_empty() {
            return bridge_refusal(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "a bridge-token request body must be JSON",
            );
        }
        (axum::body::Body::from(bytes), None)
    };
    let admitted = match crate::core::bridge_admit::admit(
        &state.db,
        grant,
        route,
        path_params,
        query,
        json.clone(),
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(denied) => return bridge_refusal(denied.status, &denied.message),
    };
    // The gate may have prepared the body (project forced or kept).
    let body = if admitted.body != json {
        match admitted.body.as_ref().map(serde_json::to_vec) {
            Some(Ok(bytes)) => axum::body::Body::from(bytes),
            _ => return bridge_refusal(StatusCode::BAD_REQUEST, "invalid JSON body"),
        }
    } else {
        body
    };
    // Handlers that pick a project or a list themselves read the grant's.
    parts.extensions.insert(admitted.caller.clone());
    parts
        .extensions
        .insert(crate::core::bridge_token::ReadScope {
            grant: admitted.grant.clone(),
            reach: admitted.reach.clone(),
        });
    let response = next
        .run(axum::extract::Request::from_parts(parts, body))
        .await;
    if bridge_token::scopes_response(route) && response.status().is_success() {
        return scope_bridge_response(state, &admitted, response).await;
    }
    response
}

/// Every bridge-token response is read back and scoped, whatever the verb
/// (see [`crate::core::bridge_admit::scope_json`]).
async fn scope_bridge_response(
    state: &AppState,
    admitted: &crate::core::bridge_admit::Admitted,
    response: axum::response::Response,
) -> axum::response::Response {
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, BRIDGE_BODY_LIMIT).await else {
        return bridge_refusal(StatusCode::INTERNAL_SERVER_ERROR, "response too large");
    };
    let Ok(mut envelope) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        // Not JSON (raw text such as a convention document): nothing scoped.
        return axum::response::Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let before = envelope.clone();
    if let Err(denied) =
        crate::core::bridge_admit::scope_json(&state.db, admitted, &mut envelope).await
    {
        return bridge_refusal(denied.status, &denied.message);
    }
    if envelope == before {
        return axum::response::Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    let Ok(scoped) = serde_json::to_vec(&envelope) else {
        return bridge_refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response encoding failed",
        );
    };
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    axum::response::Response::from_parts(parts, axum::body::Body::from(scoped))
}

/// POST endpoints that irreversibly destroy user data, change key material or
/// mutate the host system. Gated even when app-wide auth is disabled — see
/// `auth_allows`. DELETE routes don't need listing: the VERB itself is the
/// criterion (passe D) — a hand-maintained path list diverged from the route
/// table as soon as new deletes were added.
const DESTRUCTIVE_POSTS: &[&str] = &[
    "/api/setup/reset",
    "/api/config/import",
    // Replaces the credential every remote caller presents (KT-1495).
    "/api/config/auth-token/regenerate",
    "/api/config/recovery/set",
    "/api/config/recovery/restore",
    "/api/config/recovery/reencrypt",
    "/api/config/recovery/start-new-key",
    "/api/audit-runs/cleanup",
    "/api/api-call-logs/purge",
    "/api/debug/logs/clear",
    "/api/agents/uninstall",
    // KT-2332: an install runs the agent's installer on the host.
    "/api/agents/install",
    "/api/rtk/deactivate",
    "/api/orchestration/provider-quotas/{provider}/rearm",
    // Rewrites the stored transcript of one discussion, irreversibly (KT-1656).
    "/api/maintenance/redact-discussion",
];

/// POSTs that widen what this instance lets in: an allowed embed site, directly
/// or chosen during a Page import, or the network exposure and the TLS proxy
/// declaration (KT-1596: declaring a proxy withdraws the loopback owner trust,
/// exposing opens the instance to the network), or an agent's full-access
/// switch (KT-2332: it lifts the agent's confinement). Gated like
/// `DESTRUCTIVE_POSTS`; their GETs stay open.
const PERMISSION_POSTS: &[&str] = &[
    "/api/config/embed-origins",
    "/api/pages/import",
    "/api/config/network-exposure",
    // KT-2333: links plugin configs, whose secrets land in the new project's files.
    "/api/projects/bootstrap",
    "/api/config/agent-access",
];

/// Passe D — the destructive-request criterion: every DELETE (no benign DELETE
/// exists in this API), the listed POSTs, and the parameterized
/// `/api/mcps/custom/{id}/cleanup-orphan-env`.
pub(crate) fn is_destructive(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::DELETE
        || DESTRUCTIVE_POSTS.contains(&path)
        || (method == axum::http::Method::POST && PERMISSION_POSTS.contains(&path))
        || (method == axum::http::Method::POST
            && path.starts_with("/api/orchestration/provider-quotas/")
            && path.ends_with("/rearm"))
        || path.ends_with("/cleanup-orphan-env")
        || path.ends_with("/context-audit/baseline")
        || path.ends_with("/audit-attestation")
        // KT-1433: opening the host (Docker, or everything) to a project's validations.
        || (method != axum::http::Method::GET && path.ends_with("/validations-access"))
        // KT-1438: a lane seed copies files out of the main checkout to where a worker reads them.
        || (method != axum::http::Method::GET && path.ends_with("/lane-seeds"))
        // KT-1492: a trust level decides what agents are granted without asking.
        || (method != axum::http::Method::GET && path.starts_with("/api/trust"))
        // KT-2729: a graph a person approves runs on their machine, and reading one may
        // call the address it names.
        || (path.starts_with("/api/media/workflows")
            && (method != axum::http::Method::GET || path.ends_with("/history")))
        // KT-2333: a plugin's scope and launch decide where its secret goes.
        || mcp_route_is_gated(method, path)
}

/// KT-2333 — every MCP write, and the scan of the host CLI files, needs local
/// trust or a token even with auth off. Reads, probes and previews stay open.
fn mcp_route_is_gated(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;
    if path != "/api/mcps" && !path.starts_with("/api/mcps/") {
        return false;
    }
    if path == "/api/mcps/host-discovery" {
        return *method != Method::OPTIONS;
    }
    if !matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return false;
    }
    // Route patterns: the middleware passes `MatchedPath`, so no path value
    // (an id that reads `probe`) can open another route.
    let open_post = matches!(
        path,
        "/api/mcps/test-all"
            | "/api/mcps/check-tokens"
            | "/api/mcps/bundles/preview"
            | "/api/mcps/bundles/import-preview"
            | "/api/mcps/configs/{id}/probe"
            | "/api/mcps/configs/{id}/check-token"
    );
    !(*method == Method::POST && open_post)
}

/// Pure auth decision for a request that already cleared the always-open
/// exceptions (health, ws, claim-by-token). `true` = allow.
///
/// The one non-obvious rule (I9): DESTRUCTIVE endpoints require local trust or a
/// valid token EVEN when `auth_enabled` is false. The Docker default is auth-off
/// on 0.0.0.0, so a bare `!auth_enabled` pass would let any LAN/Tailscale peer
/// wipe the instance. Everything else keeps the historical behaviour: auth off →
/// open; no token configured → open; otherwise local-bypass-or-token.
fn auth_allows(
    method: &axum::http::Method,
    path: &str,
    auth_enabled: bool,
    token_configured: bool,
    local_trusted: bool,
    has_valid_token: bool,
) -> bool {
    if is_destructive(method, path) {
        return destructive_trust(local_trusted, has_valid_token);
    }
    if !auth_enabled {
        return true;
    }
    if !token_configured {
        return true;
    }
    local_trusted || has_valid_token
}

/// The trust a destructive request needs, auth on or off: a local caller or the
/// operator token.
fn destructive_trust(local_trusted: bool, has_valid_token: bool) -> bool {
    local_trusted || has_valid_token
}

/// Whether the request comes from this machine: `net_expose::caller_is_local`,
/// with the live Docker marker and publish. Does NOT apply the strict-localhost
/// policy; callers combine it as needed.
fn request_is_local_ip(headers: &HeaderMap, request: &axum::extract::Request) -> bool {
    let in_docker = crate::core::env::is_docker();
    crate::core::net_expose::caller_is_local(
        in_docker,
        in_docker && crate::core::net_expose::docker_publish_is_loopback(),
        crate::core::net_expose::real_ip_header(headers),
        request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip()),
    )
}

// ─── CORS ────────────────────────────────────────────────────────────────────

/// Build CORS layer based on config domain.
/// Request span without the query string: the WS upgrade carries the operator
/// token as `?token=`, and debug logs must never hold it.
fn redacted_request_span<B>(request: &axum::http::Request<B>) -> tracing::Span {
    tracing::debug_span!(
        "request",
        method = %request.method(),
        uri = %logged_uri(request.uri()),
        version = ?request.version(),
    )
}

/// The listed local origins, plus — read from the live config on each request,
/// since the declaration is made from Settings without a restart — the one
/// public origin a declared TLS proxy serves the UI from (KT-1596).
fn build_cors(config: Arc<RwLock<AppConfig>>, domain: &Option<String>, port: u16) -> CorsLayer {
    let origins = frontend_origins(domain, port, crate::core::env::is_docker());
    let parsed: Vec<axum::http::HeaderValue> =
        origins.iter().filter_map(|o| o.parse().ok()).collect();

    CorsLayer::new()
        .allow_origin(AllowOrigin::async_predicate(
            move |origin: axum::http::HeaderValue, _parts: &axum::http::request::Parts| {
                let config = config.clone();
                let parsed = parsed.clone();
                async move {
                    parsed.contains(&origin)
                        || cors_matches_declared_origin(
                            crate::core::net_expose::declared_origin(&config.read().await.server)
                                .as_deref(),
                            &origin,
                        )
                }
            },
        ))
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any)
}

/// Whether a request's `Origin` is exactly the declared proxy origin.
fn cors_matches_declared_origin(declared: Option<&str>, origin: &axum::http::HeaderValue) -> bool {
    declared.is_some_and(|declared| origin.as_bytes() == declared.as_bytes())
}

/// Build the Axum router with all routes and middleware.
/// Extracted for reuse in integration tests.
pub fn build_router(state: AppState) -> Router {
    build_router_with_auth(state, true)
}

/// Build router with optional auth (disabled for tests).
pub fn build_router_with_auth(state: AppState, enable_auth: bool) -> Router {
    let (domain, port) = {
        // We need config synchronously here; use blocking_lock since this runs once at startup
        let config = state.config.try_read().expect("Config lock poisoned at startup — cannot build router. Check for panic in config initialization.");
        (config.server.domain.clone(), config.server.listening_port())
    };

    let mut router = Router::new()
        // ── Health (lightweight, used by Docker healthcheck — no auth) ──
        // `version` + `host_os` are included so the Settings > Debug "Report
        // a bug on GitHub" button can stamp them into the issue template
        // without hitting an authenticated endpoint first. Docker's curl-based
        // healthcheck ignores the body, so adding fields is backwards-safe.
        .route("/api/health", get(api::health::health))
        // ── Setup wizard ──
        .route("/api/open-url", post(api::setup::open_url))
        .route("/api/setup/status", get(api::setup::get_status))
        .route("/api/setup/scan-paths", post(api::setup::set_scan_paths))
        .route("/api/setup/browse", get(api::setup::browse))
        .route("/api/setup/complete", post(api::setup::complete))
        .route("/api/setup/reset", post(api::setup::reset))
        // ── Version check (auto-update banner) ──
        .route("/api/version/check", get(api::version::check))
        // ── Agent CLI usage / cost (via ccusage) ──
        .route("/api/usage", get(api::usage::get_usage))
        .route("/api/usage/http", get(api::usage::get_http_usage))
        // ── Live Pages (v0.10.0) ──
        .route("/api/pages/capability", get(api::live_pages::capability))
        .route(
            "/api/pages/import",
            post(api::artifact_portability::import)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/pages/import/preview",
            post(api::artifact_portability::preview)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/pages",
            get(api::live_pages::list)
                .post(api::live_pages::create)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/pages/{id}",
            api::page_transfer::page_reads(get(api::live_pages::get), &state)
                .patch(api::live_pages::update)
                .delete(api::live_pages::delete),
        )
        .route(
            "/api/pages/{id}/export",
            get(api::artifact_portability::export),
        )
        // KT-2580 — what an export can keep in clear, and the file that does.
        .route("/api/exports/preview", post(api::export_keep::preview))
        .route(
            "/api/exports/formats",
            post(api::export_keep::accept_formats),
        )
        // KT-2202 — the same export as a folder of files to review, and back.
        .route(
            "/api/exports/folder",
            post(api::export_folder::pack)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/exports/open",
            post(api::export_folder::open)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/exports/{approval}/kept",
            post(api::export_keep::export_kept),
        )
        .route(
            "/api/pages/{id}/data",
            api::page_transfer::page_reads(get(api::live_pages::data), &state),
        )
        .route("/api/pages/{id}/revisions", get(api::live_pages::revisions))
        .route(
            "/api/pages/{id}/revisions/{revision_id}",
            api::page_transfer::page_reads(get(api::live_pages::revision), &state),
        )
        .route("/api/pages/{id}/files", get(api::page_files::content))
        .route(
            "/api/pages/{id}/history",
            get(api::page_history::of_page).put(api::page_history::keep_on_page),
        )
        .route(
            "/api/pages/{id}/history/remove",
            post(api::page_history::remove),
        )
        .route(
            "/api/page-history",
            get(api::page_history::of_all).put(api::page_history::keep_on_all),
        )
        .route("/api/pages/{id}/state", post(api::page_state::access))
        .route("/api/pages/{id}/split", post(api::live_pages::split))
        .route("/api/pages/{id}/workflows", get(api::live_pages::workflows))
        .route("/api/pages/{id}/resources", get(api::live_pages::resources))
        .route(
            "/api/workflows/{id}/shadow/promote",
            post(api::workflows::promote_shadow),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/step-shadows",
            get(api::workflows::run_step_shadows),
        )
        // KT-1990 — Artifacts made from a step's executions (human only).
        .route(
            "/api/workflows/{id}/runs/{run_id}/step-artifacts",
            post(api::step_artifacts::make_route),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/step-artifacts/mosaic",
            post(api::step_artifacts::mosaic_route),
        )
        .route(
            "/api/workflows/{id}/step-artifacts/count",
            get(api::step_artifacts::count_route),
        )
        .route("/api/step-artifacts", get(api::step_artifacts::folders))
        .route(
            "/api/workflow-runs/{run_id}/step-artifacts",
            delete(api::step_artifacts::delete_folder),
        )
        .route(
            "/api/pages/{id}/publications",
            get(api::live_pages::publications),
        )
        .route(
            "/api/pages/{id}/discussions",
            get(api::live_pages::discussions).post(api::live_pages::link_discussion),
        )
        .route(
            "/api/pages/{id}/discussions/{discussion_id}",
            delete(api::live_pages::unlink_discussion),
        )
        .route(
            "/api/pages/{id}/html",
            put(api::live_pages::update_html_route)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/pages/{id}/datasets",
            post(api::live_pages::add_dataset),
        )
        .route(
            "/api/pages/{id}/datasets/{name}",
            delete(api::live_pages::delete_dataset).patch(api::live_pages::update_dataset),
        )
        .route(
            "/api/pages/{id}/datasets/{name}/refresh",
            post(api::page_refresh::refresh),
        )
        .route(
            "/api/pages/{id}/gate-decisions",
            post(api::page_gate::decide),
        )
        .route("/api/pages/{id}/approvals", get(api::page_gate::list))
        .route(
            "/api/pages/{id}/approvals/{approval}",
            delete(api::page_gate::revoke),
        )
        .route(
            "/api/pages/{id}/dataset-usage",
            get(api::live_pages::dataset_usage),
        )
        .route("/api/pages/{id}/publish", post(api::live_pages::publish))
        // ── Live Page inline Kronn actions (KT-538) ──
        .route(
            "/api/pages/{id}/actions",
            get(api::live_page_actions::list_for_live_page),
        )
        .route(
            "/api/pages/{id}/action-launches",
            get(api::live_page_actions::latest_launches_for_live_page),
        )
        .route(
            "/api/live-page-actions/{id}",
            get(api::live_page_actions::get),
        )
        .route(
            "/api/live-page-actions/{id}/cancel",
            post(api::live_page_actions::cancel),
        )
        .route(
            "/api/live-page-actions/{id}/launch",
            post(api::live_page_actions::launch),
        )
        .route(
            "/api/live-page-actions/{id}/prefill",
            post(api::live_page_actions::prefill),
        )
        // KT-1030: Kronn's default todo board; reinstalling is a human's call.
        .route(
            "/api/defaults/todo",
            get(api::default_contents::todo_status),
        )
        .route(
            "/api/defaults/todo/install",
            post(api::default_contents::install_todo),
        )
        // KT-1029: human approvals, deliberately absent from the bridge-token list.
        .route(
            "/api/pages/{id}/action-trusts",
            get(api::live_page_actions::trusts_for_live_page),
        )
        .route(
            "/api/live-page-actions/{id}/trust",
            post(api::live_page_actions::trust).delete(api::live_page_actions::revoke_trust),
        )
        // ── OpenAPI / Swagger UI ──
        // Spec served at `/api/openapi.json` by SwaggerUi (its `.url()`
        // mounts the spec route automatically). Interactive UI at
        // `/api/docs`. Hand-curated; new endpoints opt in via the
        // `#[utoipa::path]` macro and a `paths(...)` entry in
        // `api::openapi::ApiDoc`.
        .merge(
            utoipa_swagger_ui::SwaggerUi::new("/api/docs")
                .url("/api/openapi.json", api::openapi::openapi_spec()),
        )
        // ── Config ──
        .route("/api/config/tokens", get(api::setup::get_tokens))
        .route("/api/config/api-keys", post(api::setup::save_api_key))
        .route(
            "/api/config/api-keys/{id}",
            delete(api::setup::delete_api_key),
        )
        .route(
            "/api/config/api-keys/{id}/activate",
            post(api::setup::activate_api_key),
        )
        .route(
            "/api/config/sync-agent-tokens",
            post(api::setup::sync_agent_tokens),
        )
        .route("/api/config/discover-keys", post(api::setup::discover_keys))
        .route(
            "/api/config/toggle-token-override",
            post(api::setup::toggle_token_override),
        )
        .route(
            "/api/config/language",
            get(api::setup::get_language).post(api::setup::save_language),
        )
        .route(
            "/api/config/ui-language",
            get(api::setup::get_ui_language).post(api::setup::save_ui_language),
        )
        .route(
            "/api/config/stt-model",
            get(api::setup::get_stt_model).post(api::setup::save_stt_model),
        )
        .route("/api/config/tts-voices", get(api::setup::get_tts_voices))
        .route("/api/config/tts-voice", post(api::setup::save_tts_voice))
        .route(
            "/api/ui-preferences",
            get(api::ui_preferences::get).put(api::ui_preferences::put),
        )
        .route(
            "/api/assistant-conversations",
            get(api::assistant_conversations::list),
        )
        .route(
            "/api/assistant-conversations/{discussion_id}",
            patch(api::assistant_conversations::update),
        )
        .route(
            "/api/config/global-context",
            get(api::setup::get_global_context).post(api::setup::save_global_context),
        )
        .route(
            "/api/config/global-context-mode",
            get(api::setup::get_global_context_mode).post(api::setup::save_global_context_mode),
        )
        // 0.8.7 anti-hallucination mode (off | warn | enforce).
        .route(
            "/api/config/anti-hallucination-mode",
            get(api::setup::get_anti_hallucination_mode)
                .post(api::setup::save_anti_hallucination_mode),
        )
        .route(
            "/api/config/continual-learning-enabled",
            get(api::setup::get_continual_learning_enabled)
                .post(api::setup::save_continual_learning_enabled),
        )
        // 0.8.7 — spec doc served from include_str! (linked from Settings → Sourcing).
        .route(
            "/api/conventions/agents-md-format-v1",
            get(api::setup::get_agents_md_spec_v1),
        )
        // P2 recovery passphrase (Argon2id-wrapped key). set/restore are
        // auth-gated as destructive-adjacent — see DESTRUCTIVE_PATHS.
        .route(
            "/api/config/recovery/status",
            get(api::setup::recovery_status),
        )
        .route("/api/config/recovery/set", post(api::setup::set_recovery))
        .route(
            "/api/config/recovery/restore",
            post(api::setup::restore_recovery),
        )
        .route(
            "/api/config/embed-origins",
            get(api::live_pages::embed_origins).post(api::live_pages::change_embed_origins),
        )
        .route(
            api::live_pages::EMBED_FRAME_SRC_PATH,
            get(api::live_pages::embed_frame_src),
        )
        .route(
            "/api/config/recovery/reencrypt",
            post(api::setup::reencrypt_imported),
        )
        .route(
            "/api/config/recovery/start-new-key",
            post(api::setup::start_new_key),
        )
        .route(
            "/api/config/recovery/set-aside-files/{name}",
            delete(api::setup::delete_set_aside_file),
        )
        .route(
            "/api/config/scan-paths",
            get(api::setup::get_scan_paths).post(api::setup::set_scan_paths),
        )
        .route(
            "/api/config/scan-ignore",
            get(api::setup::get_scan_ignore).post(api::setup::set_scan_ignore),
        )
        .route(
            "/api/config/default-docs-dir",
            get(api::setup::get_default_docs_dir).post(api::setup::save_default_docs_dir),
        )
        .route(
            "/api/config/workers",
            get(api::setup::get_workers_config).post(api::setup::save_workers_config),
        )
        .route(
            "/api/config/workers/first-build-env-secs",
            get(api::setup::get_first_build_env_secs),
        )
        .route(
            "/api/config/scan-depth",
            get(api::setup::get_scan_depth).post(api::setup::set_scan_depth),
        )
        .route(
            "/api/config/agent-concurrency",
            post(api::setup::set_agent_concurrency),
        )
        .route(
            "/api/discussions/{id}/fallback",
            get(api::discussions::agent_fallback_override::get_discussion_fallback)
                .put(api::discussions::agent_fallback_override::set_discussion_fallback),
        )
        .route(
            "/api/config/agent-fallback",
            get(api::setup::get_agent_fallback).post(api::setup::set_agent_fallback),
        )
        .route(
            "/api/config/agent-fallback/clear-cooldown",
            post(api::setup::clear_agent_cooldown),
        )
        .route(
            "/api/config/connection-fallback",
            axum::routing::post(api::setup::set_connection_fallback),
        )
        .route(
            "/api/config/agent-access",
            get(api::setup::get_agent_access).post(api::setup::set_agent_access),
        )
        .route(
            "/api/config/agent-access/effective",
            get(api::setup::get_agent_access_effective),
        )
        .route("/api/config/agent-tools", post(api::setup::set_agent_tools))
        .route(
            "/api/config/agent-mention-color",
            post(api::setup::set_agent_mention_color),
        )
        .route(
            "/api/config/model-tiers",
            get(api::setup::get_model_tiers)
                .post(api::setup::set_model_tiers)
                .patch(api::setup::change_model_tier),
        )
        .route(
            "/api/config/desktop-port",
            get(api::desktop_port::get).post(api::desktop_port::set),
        )
        .route(
            "/api/config/server",
            get(api::setup::get_server_config).post(api::setup::set_server_config),
        )
        .route(
            "/api/config/network-exposure",
            get(api::setup::get_network_exposure).post(api::setup::set_network_exposure),
        )
        .route(
            "/api/config/auth-token/regenerate",
            post(api::setup::regenerate_auth_token),
        )
        .route("/api/config/db-info", get(api::setup::db_info))
        .route("/api/config/db-usage", get(api::setup::db_usage))
        .route("/api/db/backup", post(api::setup::db_backup))
        .route("/api/db/compact", post(api::setup::db_compact))
        .route("/api/config/export", get(api::setup::export_data))
        // ── Compact opaque-ID resolution (MCP token economy) ──
        .route("/api/resolve/{id}", get(api::id_resolver::resolve))
        // KT-917: symbolic resource reference -> local id, per project.
        .route("/api/resources/resolve", get(api::resource_refs::resolve))
        // KT-1643: can this machine contribute to a repository, and how.
        .route(
            "/api/contribution/preflight",
            get(api::contribution::preflight),
        )
        // Whole-DB restore: exports routinely exceed axum's ~2 MB default body
        // limit (a few hundred discussions ≈ 2 MB ZIP). Without this, any
        // non-trivial export fails the upload with "Error parsing
        // multipart/form-data request" before the data is ever read. No fixed limit:
        // the archive holds the library too, is received on disk, and stops at the
        // free space people asked to keep.
        .route(
            "/api/config/import",
            post(api::setup::import_data).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        // ── Planning / discussion plans ──
        .route(
            "/api/planning/tasks",
            get(api::planning::list_tasks).post(api::planning::create_task),
        )
        .route(
            "/api/planning/tasks/{id}",
            get(api::planning::read_task).patch(api::planning::update_task_as),
        )
        .route(
            "/api/planning/tasks/{id}/dod/{dod_id}",
            patch(api::planning::update_dod_item_as),
        )
        .route(
            "/api/planning/tasks/{id}/discussions",
            post(api::planning::link_discussion).delete(api::planning::unlink_discussion),
        )
        .route(
            "/api/planning/tasks/{id}/assignees",
            post(api::planning::assign_task).delete(api::planning::unassign_task),
        )
        .route(
            "/api/planning/tasks/{id}/ticket",
            post(api::planning_tickets::create_ticket),
        )
        .route(
            "/api/planning/tasks/{id}/take",
            post(api::planning_tickets::take_task),
        )
        .route(
            "/api/planning/tasks/{id}/blockers",
            post(api::planning::add_blocker),
        )
        .route(
            "/api/planning/tasks/{id}/blockers/{blocker_id}",
            delete(api::planning::remove_blocker),
        )
        .route(
            "/api/discussions/{id}/plan",
            get(api::planning::read_discussion_plan),
        )
        .route(
            "/api/discussions/{id}/plan/changes",
            get(api::planning::task_changes),
        )
        // ── Planning proposals (0.9.2-H durable inbox) ──
        .route(
            "/api/planning/proposals",
            get(api::planning::list_proposals),
        )
        .route(
            "/api/planning/proposals/{id}",
            get(api::planning::get_proposal),
        )
        .route(
            "/api/planning/proposals/{id}/items/{item_id}/decision",
            post(api::planning::decide_proposal_item),
        )
        // ── Projects ──
        .route("/api/projects", get(api::projects::list))
        .route("/api/projects", post(api::projects::create))
        .route("/api/projects/scan", post(api::projects::scan))
        .route(
            "/api/projects/scan/hide",
            post(api::projects::hide_scanned_repo),
        )
        .route("/api/projects/add-folder", post(api::projects::add_folder))
        .route("/api/projects/bootstrap", post(api::projects::bootstrap))
        .route("/api/projects/clone", post(api::projects::clone_project))
        .route(
            "/api/projects/discover-repos",
            post(api::discover::discover_repos),
        )
        // KT-921 — the skills each project uses that its attached ones do not
        // tell (referenced native skills, skills Kronn published).
        .route("/api/projects/used-skills", get(api::projects::used_skills))
        // KT-2385 — where the create form says a new project goes.
        .route("/api/projects/new-folder", get(api::projects::new_folder))
        .route(
            "/api/projects/{id}",
            get(api::projects::get).patch(api::projects::update_project),
        )
        .route(
            "/api/projects/{id}/docs-location",
            get(api::projects::docs_location::get).put(api::projects::docs_location::set),
        )
        .route(
            "/api/projects/{id}/agent-files",
            get(api::projects::agent_files::get).put(api::projects::agent_files::set),
        )
        .route(
            "/api/projects/{id}/validations-access",
            get(api::projects::validations_access::get).put(api::projects::validations_access::set),
        )
        .route(
            "/api/projects/{id}/lane-seeds",
            get(api::projects::lane_seeds::get).put(api::projects::lane_seeds::set),
        )
        .route(
            "/api/projects/{id}/lane-seeds/candidates",
            get(api::projects::lane_seeds::candidates),
        )
        // KT-1492: trust levels. None is a bridge route: a bridge token reaches a
        // write only with the owner's confirmation code (`trust_confirm_gate`).
        .route("/api/trust", get(api::trust::overview))
        .route("/api/trust/audit", get(api::trust::audit))
        .route("/api/trust/grants", post(api::strong_confirm::mint_grant))
        .route(
            "/api/trust/code-window",
            delete(api::strong_confirm::close_code_window),
        )
        .route("/api/trust/proof", get(api::trust::get_proof))
        .route("/api/trust/proof/enroll", post(api::trust::enroll_proof))
        .route("/api/trust/proof/confirm", post(api::trust::confirm_proof))
        .route(
            "/api/trust/proof/recovery-codes",
            post(api::trust::renew_recovery_codes),
        )
        .route("/api/trust/proof/disable", post(api::trust::disable_proof))
        .route(
            "/api/trust/quick-exec-blocks",
            get(api::trust::quick_exec_blocks),
        )
        .route(
            "/api/trust/quick-exec-blocks/lift",
            post(api::trust::lift_quick_exec_block),
        )
        .route(
            "/api/trust/instance",
            get(api::trust::get_instance).put(api::trust::put_instance),
        )
        .route(
            "/api/trust/workflows/{id}",
            get(api::trust::get_workflow)
                .put(api::trust::put_workflow)
                .delete(api::trust::delete_workflow),
        )
        .route(
            "/api/trust/rooms/{id}",
            get(api::trust::get_room)
                .put(api::trust::put_room)
                .delete(api::trust::delete_room),
        )
        .route(
            "/api/trust/instance/agents/{agent}",
            put(api::trust::put_instance_agent).delete(api::trust::delete_instance_agent),
        )
        .route(
            "/api/trust/workflows/{id}/agents/{agent}",
            put(api::trust::put_workflow_agent).delete(api::trust::delete_workflow_agent),
        )
        .route(
            "/api/trust/rooms/{id}/agents/{agent}",
            put(api::trust::put_room_agent).delete(api::trust::delete_room_agent),
        )
        .route(
            "/api/projects/{id}/repository-resources",
            get(api::projects::repository_resources),
        )
        .route(
            "/api/projects/{id}/repository-resources/skills/content",
            get(api::projects::used_skill_file),
        )
        .route(
            "/api/projects/{id}/repository-bundles/content",
            get(api::projects::repository_bundle_content),
        )
        .route(
            "/api/projects/{id}/repository-bundles/publish",
            post(api::publish_bundle::publish),
        )
        .route(
            "/api/projects/{id}/repository-resources/comparison",
            get(api::projects::repository_resource_comparison),
        )
        .route(
            "/api/projects/{id}/repository-resources/settings",
            put(api::projects::save_repository_settings),
        )
        .route(
            "/api/projects/{id}/repository-resources/publish",
            post(api::projects::publish_repository_resource),
        )
        .route(
            "/api/projects/{id}/repository-resources/import",
            post(api::projects::import_repository_resource),
        )
        .route(
            "/api/projects/{id}/repository-resources/approve",
            post(api::projects::approve_repository_resource),
        )
        .route(
            "/api/projects/{id}/repository-resources/skills/use",
            post(api::projects::use_native_skill),
        )
        .route(
            "/api/projects/{id}/repository-resources/skills/copy",
            post(api::projects::copy_native_skill),
        )
        .route(
            "/api/projects/{id}/repository-resources/skills/migration",
            get(api::projects::skill_migration_plan),
        )
        .route(
            "/api/projects/{id}/repository-resources/skills/migrate",
            post(api::projects::migrate_skills),
        )
        .route("/api/projects/{id}", delete(api::projects::delete))
        // KT-194 — what each agent actually loads in this project, and which
        // sections could leave the always-loaded tier. Read-only: the audit
        // proposes moves and never rewrites an instruction file.
        .route(
            "/api/projects/{id}/context-audit",
            get(api::context_audit::project_context_audit),
        )
        .route(
            "/api/projects/{id}/context-audit/baseline",
            post(api::context_audit::accept_project_context_baseline),
        )
        .route(
            "/api/projects/{id}/audit-evidence",
            get(api::context_audit::project_audit_evidence),
        )
        .route(
            "/api/projects/{id}/audit-attestation",
            post(api::context_audit::attest_project_documentation),
        )
        .route(
            "/api/projects/{id}/audit-state/restore",
            post(api::context_audit::restore_audit_state),
        )
        .route(
            "/api/projects/{id}/install-template",
            post(api::projects::install_template),
        )
        .route(
            "/api/projects/{id}/template-reinstall/plan",
            get(api::projects::template_reinstall::template_reinstall_plan),
        )
        .route(
            "/api/projects/{id}/template-reinstall",
            post(api::projects::template_reinstall::template_reinstall),
        )
        .route(
            "/api/projects/{id}/template-merge",
            post(api::projects::template_merge::template_merge_start)
                .delete(api::projects::template_merge::template_merge_discard),
        )
        .route(
            "/api/projects/{id}/template-merge/plan",
            get(api::projects::template_merge::template_merge_plan),
        )
        .route(
            "/api/projects/{id}/template-merge/accept",
            post(api::projects::template_merge::template_merge_accept),
        )
        // 0.8.7 anti-hallu migration : inject the canonical section into
        // pre-existing projects + re-sync redirectors. Both idempotent.
        .route(
            "/api/projects/{id}/anti-hallu/status",
            get(api::projects::anti_hallu_inject::status),
        )
        .route(
            "/api/projects/{id}/anti-hallu/inject",
            post(api::projects::anti_hallu_inject::inject),
        )
        .route(
            "/api/projects/{id}/redirectors/sync",
            post(api::projects::anti_hallu_inject::sync_redirectors),
        )
        .route("/api/projects/{id}/audit-info", get(api::audit::audit_info))
        .route("/api/projects/{id}/drift", get(api::audit::check_drift))
        .route(
            "/api/projects/{id}/drift/acknowledge",
            post(api::audit::acknowledge_drift),
        )
        .route(
            "/api/projects/{id}/citation-drift",
            get(api::audit::citation_drift),
        )
        .route(
            "/api/projects/{id}/citation-drift/acknowledge",
            post(api::audit::acknowledge_citations),
        )
        .route(
            "/api/projects/{id}/doc-provenance",
            get(api::audit::doc_provenance_report),
        )
        .route(
            "/api/projects/{id}/doc-provenance/confirm",
            post(api::audit::confirm_doc_provenance),
        )
        .route(
            "/api/projects/{id}/partial-audit",
            post(api::audit::briefing_cards::partial_audit_route),
        )
        .route(
            "/api/projects/{id}/revalidation",
            get(api::audit::revalidation_plan),
        )
        .route(
            "/api/projects/{id}/revalidate-audit",
            post(api::audit::briefing_cards::revalidate_audit_route),
        )
        .route(
            "/api/projects/{id}/validate-audit",
            post(api::audit::validate_audit),
        )
        .route(
            "/api/projects/{id}/validate-current-docs",
            post(api::audit::validate_current_docs),
        )
        .route(
            "/api/projects/{id}/validation-state",
            get(api::audit::get_validation_state),
        )
        .route(
            "/api/projects/{id}/audit-repo-state",
            get(api::audit::run_state::get_repo_audit_state),
        )
        .route(
            "/api/projects/{id}/mark-bootstrapped",
            post(api::audit::mark_bootstrapped),
        )
        .route(
            "/api/projects/{id}/full-audit",
            post(api::audit::briefing_cards::full_audit_route),
        )
        .route(
            "/api/projects/{id}/cancel-audit",
            post(api::audit::cancel_audit),
        )
        .route(
            "/api/projects/{id}/audit-status",
            get(api::audit::audit_status),
        )
        // KT-1658 — the attention center: everything running in Kronn, one list.
        .route("/api/activity", get(api::activity::overview))
        .route(
            "/api/activity/workers/{execution_id}/resume/{dispatch_id}",
            post(api::activity::quota::resume_worker),
        )
        // 0.8.3 (#288) — fleet-wide view of every running audit.
        .route("/api/audit-status", get(api::audit::audit_status_all))
        .route("/api/audit/steps", get(api::audit::audit_steps))
        // 0.8.3 (#311) — last resumable audit run for a project. Drives
        // the "Reprendre Step N/10" button on the ProjectCard when an
        // earlier run was interrupted (rate-limit, crash, network blip).
        .route(
            "/api/projects/{id}/audit-resumable",
            get(api::audit::audit_latest_resumable),
        )
        // 0.8.4 (#298) — last completed audit + per-step metrics for the
        // ProjectCard recap panel. Read-only.
        .route(
            "/api/projects/{id}/audit-latest",
            get(api::audit::audit_latest),
        )
        .route(
            "/api/projects/{id}/audit-history",
            get(api::audit::audit_history),
        )
        .route(
            "/api/projects/{id}/audit-timeline",
            get(api::audit::audit_timeline),
        )
        .route(
            "/api/audit-runs/{run_id}/steps",
            get(api::audit::audit_run_steps),
        )
        .route(
            "/api/audit-runs/{run_id}/cost",
            get(api::audit::audit_run_cost),
        )
        // KT-1131 — a human accepts a failed step as it stands. Kept off the
        // bridge route list: an agent's token is refused.
        .route(
            "/api/projects/{id}/audit-runs/{run_id}/steps/{step}/accept",
            post(api::audit::accept_audit_step),
        )
        // 0.8.4 (#317 / B1) — admin: force-clear all `Running` audit_runs.
        // The boot hook handles the 30-min threshold automatically; this
        // is the manual escape hatch for operators.
        .route(
            "/api/audit-runs/cleanup",
            post(api::audit::audit_runs_cleanup),
        )
        .route(
            "/api/projects/{id}/remap-path",
            post(api::projects::remap_path),
        )
        // Recover a project whose path no longer resolves (cross-machine
        // import): re-clone its repo_url locally + re-point the existing
        // project at the clone. Re-syncs plugins/skills to the new path.
        .route(
            "/api/projects/{id}/clone-and-remap",
            post(api::projects::clone_and_remap),
        )
        // 0.7.1 — `ai/` → `docs/` convention migration. Idempotent, safe
        // to call on already-migrated or never-bootstrapped projects.
        .route(
            "/api/projects/{id}/migrate-docs",
            post(api::projects::migrate_docs),
        )
        // 0.7.1 — User-scoped context CRUD : files in ~/.kronn/user-context/
        // are auto-injected into every agent's prompt. UI-editable so the
        // operator never needs a terminal.
        .route("/api/user-context", get(api::user_context::list))
        .route(
            "/api/user-context/{name}",
            get(api::user_context::get)
                .put(api::user_context::put)
                .delete(api::user_context::delete),
        )
        .route(
            "/api/projects/{id}/default-skills",
            put(api::projects::set_default_skills),
        )
        .route(
            "/api/projects/{id}/default-profile",
            put(api::projects::set_default_profile),
        )
        // Whether this project's agents receive a GitHub token (D2).
        .route(
            "/api/projects/{id}/github",
            get(api::github_connection::get).put(api::github_connection::set),
        )
        .route(
            "/api/projects/{id}/github/scope",
            post(api::github_connection::refresh_scope),
        )
        // 0.8.3 — companion repos. Body = full Vec<LinkedRepo>;
        // atomic replace (no partial CRUD per row).
        .route(
            "/api/projects/{id}/linked-repos",
            put(api::projects::set_linked_repos),
        )
        // how this project's isolated worktrees are prepared,
        // inherited by every workflow of the project that asks for one.
        .route(
            "/api/projects/{id}/workspace",
            get(api::projects::get_project_workspace).put(api::projects::set_project_workspace),
        )
        .route(
            "/api/projects/{id}/lane-warm/rust-roots",
            get(api::projects::get_project_rust_roots),
        )
        // KT-1750 — what the repository says about who commits and whether
        // to sign off, and what Kronn commits with.
        .route(
            "/api/projects/{id}/commit-policy",
            get(api::projects::commit_policy::get),
        )
        // 0.8.6 (#27) — autocomplete picker source for the
        // linked-repos drawer. Returns other Kronn-known projects
        // sorted by proximity.
        .route(
            "/api/projects/{id}/linked-repos/candidates",
            get(api::projects::linked_repos_candidates),
        )
        // KT-999 — which AI doc each linked repo has, for the drawer badges.
        .route(
            "/api/projects/{id}/linked-repos/docs",
            get(api::projects::linked_repos_docs),
        )
        // KT-999 — documentation locations for the briefing form.
        .route(
            "/api/projects/{id}/briefing/docs",
            get(api::audit::detect_briefing_docs),
        )
        .route(
            "/api/projects/{id}/briefing/docs/check",
            post(api::audit::check_briefing_doc),
        )
        // KT-1196 — the saved briefing as answers, to pre-fill the form.
        .route(
            "/api/projects/{id}/briefing/answers",
            get(api::audit::get_saved_briefing),
        )
        .route(
            "/api/projects/{id}/briefing",
            get(api::audit::get_briefing).put(api::audit::set_briefing),
        )
        .route(
            "/api/projects/{id}/briefing-status",
            get(api::audit::briefing_cards::briefing_status),
        )
        .route(
            "/api/projects/{id}/briefing-defaults",
            get(api::audit::get_briefing_defaults),
        )
        .route(
            "/api/projects/{id}/start-briefing",
            post(api::audit::start_briefing),
        )
        // 0.8.4 (#285) — désagentified briefing form. POST the 6 answers
        // directly, server writes docs/briefing.md + persists DB notes,
        // no LLM call. Coexists with the conversational variant above.
        .route(
            "/api/projects/{id}/save-briefing",
            post(api::audit::save_briefing_form),
        )
        .route(
            "/api/projects/{id}/audit/td-tasks",
            post(api::audit::convert_td_tasks),
        )
        .route("/api/projects/{id}/audit/tds", get(api::audit::list_tds))
        .route(
            "/api/projects/{id}/audit/tds/decide",
            post(api::audit::decide_tds),
        )
        .route(
            "/api/projects/{id}/audit/tds/{td_id}/task",
            post(api::audit::create_td_task),
        )
        .route(
            "/api/projects/{id}/audit/tds/{td_id}/talk",
            get(api::audit::td_talk).post(api::audit::start_td_talk),
        )
        .route(
            "/api/projects/{id}/audit/cross-estimate",
            get(api::audit::cross_audit_estimate),
        )
        .route(
            "/api/projects/{id}/ai-files",
            get(api::ai_docs::list_ai_files),
        )
        .route(
            "/api/projects/{id}/ai-file",
            get(api::ai_docs::read_ai_file),
        )
        .route(
            "/api/projects/{id}/ai-search",
            get(api::ai_docs::search_ai_files),
        )
        .route(
            "/api/projects/{id}/source-files",
            get(api::ai_docs::list_source_files),
        )
        .route(
            "/api/projects/{id}/source-file",
            get(api::ai_docs::read_source_file),
        )
        .route(
            "/api/projects/{id}/source-search",
            get(api::ai_docs::search_source_files),
        )
        .route(
            "/api/projects/{id}/source-exclusions",
            get(api::ai_docs::get_source_exclusions).put(api::ai_docs::set_source_exclusions),
        )
        .route(
            "/api/projects/{id}/doc-asset",
            get(api::ai_docs::read_doc_asset),
        )
        .route(
            "/api/projects/{id}/git-status",
            get(api::projects::git_status),
        )
        .route(
            "/api/projects/{id}/dependency-updates",
            get(api::projects::dependency_updates).put(api::projects::set_dependency_monitoring),
        )
        .route(
            "/api/projects/docker-running",
            get(api::projects::docker_running_projects),
        )
        .route(
            "/api/projects/{id}/docker",
            get(api::projects::docker_status).post(api::projects::docker_action),
        )
        .route(
            "/api/projects/{id}/docker/logs",
            get(api::projects::docker_logs),
        )
        .route("/api/projects/{id}/git-diff", get(api::projects::git_diff))
        .route(
            "/api/projects/{id}/git-blame",
            get(api::projects::git_blame),
        )
        // KT-67 — detail behind an annotated line (metadata + message, no patch).
        .route(
            "/api/projects/{id}/git-commit",
            get(api::projects::git_commit_detail),
        )
        // KT-75 — the patch itself, for the temporary commit tab.
        .route(
            "/api/projects/{id}/git-commit-patch",
            get(api::projects::git_commit_patch),
        )
        .route(
            "/api/projects/{id}/git-branches",
            get(api::projects::git_branches),
        )
        .route(
            "/api/projects/{id}/git-switch",
            post(api::projects::git_switch),
        )
        .route(
            "/api/projects/{id}/git-branch",
            post(api::projects::git_branch),
        )
        .route(
            "/api/projects/{id}/git-commit",
            post(api::projects::git_commit),
        )
        .route("/api/projects/{id}/git-push", post(api::projects::git_push))
        .route("/api/projects/{id}/git-pr", post(api::projects::create_pr))
        .route(
            "/api/projects/{id}/pr-template",
            get(api::projects::pr_template),
        )
        .route("/api/projects/{id}/exec", post(api::projects::project_exec))
        .route(
            "/api/projects/{id}/workflow-suggestions",
            get(api::workflows::suggestions),
        )
        // ── Agents ──
        .route("/api/agents", get(api::agents::detect))
        .route(
            "/api/agents/version-check",
            post(api::agents::version_check),
        )
        .route("/api/agents/install", post(api::agents::install))
        .route("/api/agents/uninstall", post(api::agents::uninstall))
        .route("/api/agents/toggle", post(api::agents::toggle))
        .route("/api/agents/readiness", post(api::agents::readiness))
        .route("/api/agents/reachability", post(api::agents::reachability))
        // ── Dynamic model catalogs (KT-531) ──
        .route("/api/model-catalogs", get(api::model_catalog::list))
        .route("/api/models", get(api::model_inventory::list))
        .route(
            "/api/discussions/{id}/reviews",
            post(api::review_request::review),
        )
        .route(
            "/api/discussions/{id}/agent-runs",
            post(api::agent_run::run),
        )
        .route(
            "/api/model-catalogs/refresh",
            post(api::model_catalog::refresh),
        )
        .route(
            "/api/model-catalogs/manual",
            post(api::model_catalog::create_manual).put(api::model_catalog::update_manual),
        )
        .route(
            "/api/model-catalogs/manual/delete",
            post(api::model_catalog::delete_manual),
        )
        // ── RTK (Rust Token Killer) — host-side compression proxy ──
        .route("/api/rtk/activate", post(api::rtk::activate))
        .route("/api/rtk/deactivate", post(api::rtk::deactivate))
        .route("/api/rtk/savings", get(api::rtk::savings))
        .route("/api/rtk/version", get(api::rtk::version))
        // KT-197 — adoption, not just savings. `/savings` says how well RTK works
        // where it is used; this says how often it is used at all, and names every
        // source that could not answer.
        .route("/api/rtk/state", get(api::rtk_state::rtk_state))
        // ── Ollama (local LLM) ──
        .route("/api/comfyui/status", get(api::comfyui::status))
        .route("/api/comfyui/slots", put(api::comfyui::set_slots))
        .route("/api/comfyui/source", get(api::comfyui::source))
        .route("/api/comfyui/pull", post(api::comfyui::pull))
        .route("/api/comfyui/settings", put(api::comfyui::set_settings))
        .route(
            "/api/comfyui/model-family",
            put(api::comfyui::set_model_family),
        )
        .route("/api/ollama/health", get(api::ollama::health))
        .route("/api/ollama/models", get(api::ollama::models))
        .route("/api/ollama/registry", get(api::ollama::registry))
        .route("/api/ollama/pull", post(api::ollama::pull))
        .route(
            "/api/ollama/context-override",
            post(api::ollama::set_context_override),
        )
        // ── LiteLLM (OpenAI-compatible proxy) ──
        .route("/api/nvidia/models", get(api::nvidia::models))
        .route("/api/nvidia/probe", post(api::nvidia::probe))
        .route("/api/lite-llm/health", get(api::lite_llm::health))
        .route("/api/lite-llm/models", get(api::lite_llm::models))
        .route("/api/lite-llm/test", post(api::lite_llm::test))
        .route(
            "/api/lite-llm/model-failures",
            get(api::lite_llm::model_failures).delete(api::lite_llm::forget_model_failure),
        )
        .route(
            "/api/lite-llm/model-failures/retry",
            post(api::lite_llm::retry_model),
        )
        // ── External API connections (unified LiteLLM/NVIDIA/Other zone) ──
        .route(
            "/api/external-api/connections",
            get(api::external_api_connections::list).post(api::external_api_connections::create),
        )
        .route(
            "/api/external-api/connections/{id}",
            put(api::external_api_connections::update)
                .delete(api::external_api_connections::delete),
        )
        .route(
            "/api/external-api/connections/{id}/reveal",
            post(api::external_api_connections::reveal_credential),
        )
        .route(
            "/api/external-api/connections/test",
            post(api::external_api_connections::test),
        )
        .route(
            "/api/external-api/connections/test/progress/{id}",
            get(api::external_api_connections::test_progress),
        )
        // ── Debug (log ringbuffer — backs Settings > Debug viewer) ──
        .route("/api/debug/logs", get(api::debug::get_logs))
        .route("/api/debug/logs/clear", post(api::debug::clear_logs))
        // ── Discussion storage weight (own endpoint: summing message
        // content scans the messages table, and the indicator is opt-in) ──
        .route("/api/discussion-weights", get(api::discussion_weight::list))
        .route(
            "/api/discussion-weights/{id}",
            get(api::discussion_weight::get_one),
        )
        // ── Library (KT-2074) ──
        .route(
            "/api/assets",
            get(api::assets::list)
                .post(api::assets::upload)
                // Its own limit, set by a person, is checked as the file comes.
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/assets/from-file", post(api::assets::from_file))
        .route("/api/assets/usage", get(api::assets::usage))
        .route("/api/assets/tags", get(api::assets::tags))
        .route("/api/assets/selection", post(api::assets::selection_facts))
        .route("/api/assets/delete", post(api::assets::delete_all))
        .route(
            "/api/assets/limits",
            get(api::assets::get_limits).put(api::assets::set_limits),
        )
        .route(
            "/api/assets/{id}",
            get(api::assets::read)
                .patch(api::assets::update)
                .delete(api::assets::delete),
        )
        .route("/api/assets/{id}/content", get(api::assets::content))
        .route("/api/assets/{id}/details", get(api::assets::details))
        .route(
            "/api/assets/older",
            get(api::assets::older).post(api::assets::import_older),
        )
        .route("/api/assets/{id}/exported", post(api::assets::exported))
        .route("/api/assets/{id}/copy", post(api::assets::copy))
        .route(
            "/api/assets/{id}/export",
            post(api::asset_export::export_route),
        )
        // ── Media generation (image / video) ──
        .route(
            "/api/media/generate",
            post(api::media_batch::generate_route),
        )
        .route("/api/media/jobs/{id}", get(api::media_batch::read_route))
        .route(
            "/api/media/jobs/{id}/cancel",
            post(api::media_batch::cancel_route),
        )
        .route(
            "/api/media/local-limit",
            get(api::media_batch::get_local_limit).put(api::media_batch::set_local_limit),
        )
        .route(
            "/api/media/workflows",
            get(api::media_workflows::list).post(api::media_workflows::save),
        )
        .route(
            "/api/media/workflows/inspect",
            post(api::media_workflows::inspect),
        )
        .route(
            "/api/media/workflows/history",
            get(api::media_workflows::history),
        )
        .route(
            "/api/media/workflows/{id}",
            get(api::media_workflows::read).delete(api::media_workflows::delete),
        )
        .route(
            "/api/media/workflows/{id}/approve",
            post(api::media_workflows::approve),
        )
        .route("/api/media/offers/{id}", post(api::media_offer::answer))
        .route("/api/media/costs", get(api::media::spend))
        .route("/api/media/estimate", get(api::media::estimate))
        .route(
            "/api/media/models",
            get(api::media::model_capabilities).put(api::media_reference_settings::set_limit),
        )
        .route(
            "/api/media/usable-models",
            get(api::media_models::list).put(api::media_models::set_allowed),
        )
        // ── Secret themes (hidden palette unlock via code) ──
        .route("/api/themes/unlock", post(api::themes::unlock))
        // ── Document generation (5 formats through the Python sidecar) ──
        .route(
            "/api/docs/pdf",
            post(api::docs::generate_pdf)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/docs/docx",
            post(api::docs::generate_docx)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/docs/xlsx", post(api::docs::generate_xlsx))
        .route("/api/docs/csv", post(api::docs::generate_csv))
        .route("/api/docs/pptx", post(api::docs::generate_pptx))
        .route(
            "/api/docs/file/{discussion_id}/{filename}",
            get(api::docs::download_file),
        )
        // ── MCPs ──
        .route("/api/mcps", get(api::mcps::overview))
        .route(
            "/api/mcps/project-environment-names/{project_id}",
            get(api::mcps::project_environment_names),
        )
        .route("/api/mcps/registry", get(api::mcps::list_registry))
        .route(
            "/api/mcps/playwright/install-browser",
            post(api::mcps::playwright_install::install),
        )
        .route(
            "/api/mcps/registry/missing-runtimes",
            get(api::mcps::missing_runtimes),
        )
        .route("/api/mcps/refresh", post(api::mcps::refresh))
        .route("/api/mcps/test-all", post(api::mcps::test_all_configs))
        .route("/api/mcps/check-tokens", post(api::mcps::check_all_tokens))
        .route(
            "/api/mcps/bundles/preview",
            post(api::plugin_portability::preview_plugin_bundle),
        )
        .route(
            "/api/mcps/bundles/export",
            post(api::plugin_portability::export_plugin_bundle),
        )
        .route(
            "/api/mcps/bundles/import-preview",
            post(api::plugin_portability::preview_plugin_bundle_import)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/mcps/bundles/import",
            post(api::plugin_portability::import_plugin_bundle)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/mcps/configs", post(api::mcps::create_config))
        .route(
            "/api/mcps/configs/{id}",
            patch(api::mcps::update_config).delete(api::mcps::delete_config),
        )
        .route(
            "/api/mcps/configs/{id}/probe",
            post(api::mcps::probe_config),
        )
        .route(
            "/api/mcps/configs/{id}/approve-launch",
            post(api::mcps::approve_config_launch),
        )
        .route(
            "/api/mcps/configs/{id}/check-token",
            post(api::mcps::check_token),
        )
        .route(
            "/api/mcps/servers/{server_id}/access-policy",
            put(api::mcps::set_access_policy),
        )
        // 0.8.6 — Custom API plugin spec edit. Lets the user fix a
        // typo / add endpoints / change docs_url WITHOUT delete+recreate.
        // Server_id is preserved; configs & workflow ApiCall refs stay valid.
        .route(
            "/api/mcps/custom/{server_id}",
            put(api::mcps::update_custom_spec),
        )
        // 0.8.6 (#60) — cleanup orphan env keys left behind by a field
        // rename / removal. Body: { keys: ["OLD_KEY", …] }.
        .route(
            "/api/mcps/custom/{server_id}/cleanup-orphan-env",
            post(api::mcps::cleanup_orphan_env),
        )
        // 0.8.6 (#63) — Path B file-based plugin import/export.
        // GET returns a .kronn-plugin.json attachment ; POST accepts the
        // same JSON shape (frontend reads File → text → POST).
        .route(
            "/api/mcps/custom/{server_id}/export-file",
            get(api::mcps::export_custom_plugin_file),
        )
        .route(
            "/api/mcps/custom/import-file",
            post(api::mcps::import_custom_plugin_file),
        )
        .route(
            "/api/mcps/configs/{id}/projects",
            patch(api::mcps::set_config_projects),
        )
        .route(
            "/api/mcps/configs/{id}/reveal",
            post(api::mcps::reveal_secrets),
        )
        .route("/api/mcps/host-discovery", get(api::mcps::host_discovery))
        .route(
            "/api/mcps/host-discovery/adopt",
            post(api::mcps::adopt_host_mcp),
        )
        .route(
            "/api/mcps/context/{project_id}",
            get(api::mcps::list_contexts),
        )
        .route(
            "/api/mcps/context/{project_id}/{slug}",
            get(api::mcps::get_context).put(api::mcps::update_context),
        )
        // ── Workflows ──
        .route(
            "/api/workflows/step-schema",
            get(api::workflows::step_schema),
        )
        // KT-1657 — every unfinished run, a quota-paused one with its wake time.
        .route(
            "/api/workflows/active-runs",
            get(api::workflows::active_runs),
        )
        .route(
            "/api/workflows",
            get(api::workflows::list).post(api::workflows::create),
        )
        // 0.8.3 — Feasibility-Gated Implementation: one-shot template
        // creation for big tickets. POST `{project_id, ticket_ref?,
        // ticket_body?, agent?, name?}` → returns a 5-step workflow.
        .route(
            "/api/workflows/templates/feasibility-autopilot",
            post(api::workflows::create_feasibility_autopilot),
        )
        // KT-1643 — the autoCode Issue workflows (start the campaign, publish
        // the pull request), shipped with Kronn: same on every instance.
        .route(
            "/api/workflows/templates/autocode-issue",
            post(api::workflows::create_autocode_issue),
        )
        // 0.8.3 — Bundle creator. Atomic creation of (Quick Prompts
        // × N) + (Quick APIs × N) + (Custom API plugins × N) +
        // (1 Workflow) from a single `KRONN:BUNDLE_READY` chat
        // signal. Single SQLite transaction — rollback on any error.
        // See `api::bundle` for the wire shape + ref-resolution
        // protocol (`@bundle:<id>` placeholders).
        .route("/api/workflows/bundle", post(api::bundle::create_bundle))
        // KT-1037 — workflows Kronn disabled on its own, and their human-only
        // re-enable (no bridge-token route: agents never reach these).
        .route(
            "/api/workflows/auto-disabled",
            get(api::workflows::list_auto_disabled),
        )
        .route("/api/workflows/reenable", post(api::workflows::reenable))
        .route(
            "/api/workflows/{id}/changes",
            get(api::workflow_changes::get),
        )
        .route(
            "/api/workflows/{id}/revisions",
            get(api::workflow_revisions::list),
        )
        .route(
            "/api/workflows/{id}/revisions/{revision}",
            get(api::workflow_revisions::get).delete(api::workflow_revisions::delete),
        )
        .route(
            "/api/workflows/{id}/revisions/{revision}/restore",
            post(api::workflow_revisions::restore),
        )
        // KT-2152 — the review's shown lines approved with one code, then enabled.
        .route(
            "/api/workflows/approve-lines",
            post(api::workflows::approve_lines),
        )
        .route(
            "/api/workflows/safety-check",
            post(api::workflows::safety_check),
        )
        .route(
            "/api/workflows/cron-preview",
            post(api::workflows::cron_preview),
        )
        .route(
            "/api/workflows/bundle/human",
            post(api::bundle::create_human_bundle),
        )
        .route(
            "/api/workflows/agent-proposal",
            post(api::workflows::create_agent_proposal),
        )
        // 0.8.3 — Feasibility-Gated traceability surface. Read-only
        // for now; mutation (override / mark resolved) lands once the
        // frontend Decision-log page does.
        .route(
            "/api/agent-decisions",
            get(api::workflows::list_agent_decisions),
        )
        .route(
            "/api/workflows/{id}",
            get(api::workflows::get)
                .put(api::workflows::update)
                .delete(api::workflows::delete),
        )
        .route(
            "/api/workflows/{id}/step",
            patch(api::workflows::update_step),
        )
        .route(
            "/api/workflows/{id}/unsafe-steps",
            get(api::workflows::unsafe_steps),
        )
        .route(
            "/api/workflows/{id}/readiness",
            get(api::workflows::readiness),
        )
        .route(
            "/api/exec/line-check",
            post(api::workflows::exec_line_check),
        )
        .route("/api/workflows/test-step", post(api::workflows::test_step))
        .route(
            "/api/workflows/exec-scripts/status",
            post(api::workflows::exec_script_status),
        )
        .route(
            "/api/workflows/test-batch-step",
            post(api::workflows::test_batch_step),
        )
        // ── ApiCall step wizard endpoints (P0.5 — désagentification) ──
        .route(
            "/api/workflow-steps/test-extract",
            post(api::workflows::test_extract),
        )
        .route(
            "/api/workflow-steps/test-api-call",
            post(api::workflows::test_api_call),
        )
        .route(
            "/api/workflow-steps/test-collect-api-data",
            post(api::workflows::test_collect_api_data),
        )
        .route(
            "/api/workflow-steps/preview-transform-data",
            post(api::workflows::preview_transform_data),
        )
        // 0.8.6 — Agent API broker. Lets the kronn-internal MCP forward
        // an agent-driven HTTP call through the same executor as
        // workflow ApiCall steps. Credentials never leave Kronn DB.
        // Project scope resolved from the parent disc.
        .route("/api/agent-api/call", post(api::agent_api::agent_api_call))
        // 0.8.6 phase 4 — MCP remote control (workflow_trigger / workflow_run_status / qp_run).
        // JSON wrappers around the SSE-based trigger/run/batch routes,
        // enriched with smart-polling `next_check` hints so an MCP-driven
        // agent on mobile can launch + track without burning tokens on
        // SSE chunks it can't easily consume.
        .route(
            "/api/mcp/workflow-trigger",
            post(api::mcp_remote::workflow_trigger),
        )
        .route(
            "/api/mcp/workflow-run-status/{run_id}",
            get(api::mcp_remote::workflow_run_status),
        )
        .route("/api/mcp/qp-run", post(api::mcp_remote::qp_run))
        // 0.8.7 phase 4 — PR2 (batch fan-out + run discussions) + PR3 (long-poll wait).
        .route("/api/mcp/qp-batch-run", post(api::mcp_remote::qp_batch_run))
        .route(
            "/api/mcp/workflow-run-discussions/{run_id}",
            get(api::mcp_remote::workflow_run_discussions),
        )
        .route(
            "/api/mcp/workflow-wait-for-completion",
            post(api::mcp_remote::workflow_wait_for_completion),
        )
        // 0.8.6 (#24) — unified API-call logs read surface. Lists / shows
        // / purges rows from `api_call_logs` (workflow + broker + manual).
        .route(
            "/api/api-call-logs",
            get(api::api_call_logs::list_api_call_logs),
        )
        .route(
            "/api/api-call-logs/drift",
            get(api::api_call_logs::api_call_drift),
        )
        .route(
            "/api/api-call-logs/purge",
            post(api::api_call_logs::purge_api_call_logs),
        )
        .route(
            "/api/api-call-logs/{id}",
            get(api::api_call_logs::get_api_call_log),
        )
        // 0.10.0 — Continual Learning (spec docs/research/continual-learning-0.10.0-spec.md)
        .route(
            "/api/learnings/propose",
            post(api::learnings::propose_learning),
        )
        .route("/api/learnings", get(api::learnings::list_learnings))
        .route("/api/learnings/pending", get(api::learnings::pending_count))
        .route(
            "/api/learnings/{id}/validate",
            post(api::learnings::validate_learning),
        )
        .route(
            "/api/learnings/{id}/reject",
            post(api::learnings::reject_learning),
        )
        .route(
            "/api/discussions/{id}/learnings",
            get(api::learnings::disc_learnings),
        )
        .route(
            "/api/projects/{id}/learnings/sync",
            post(api::learnings::sync_learnings_doc),
        )
        .route("/api/workflows/{id}/trigger", post(api::workflows::trigger))
        .route(
            "/api/workflows/{id}/runs",
            get(api::workflows::list_runs).delete(api::workflows::delete_all_runs),
        )
        .route(
            "/api/workflows/{id}/runs/count",
            get(api::workflows::count_runs),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}",
            get(api::workflows::get_run).delete(api::workflows::delete_run),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/cancel",
            post(api::workflows::cancel_run),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/decide",
            post(api::workflows::decide_run),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/gate-choices",
            get(api::workflows::run_gate_choices),
        )
        .route(
            "/api/workflows/{id}/runs/{run_id}/test-worktree",
            post(api::workflows::test_worktree).delete(api::workflows::delete_test_worktree),
        )
        // 0.7.0 UX pass — per-item export / import (single workflow or QP).
        // Distinct from /api/config/export which exports the whole DB.
        .route(
            "/api/workflows/{id}/export",
            get(api::workflows::export_workflow),
        )
        .route(
            "/api/workflows/import",
            post(api::workflows::import_workflow)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/workflows/import/preview",
            post(api::workflows::import_workflow_preview)
                .layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/api/workflow-runs/batch-summaries",
            get(api::workflows::list_batch_run_summaries),
        )
        .route("/api/comparisons", post(api::compare::create_ad_hoc))
        .route(
            "/api/workflow-runs/{run_id}/compare-details",
            get(api::compare::details),
        )
        .route(
            "/api/workflow-runs/{run_id}/compare-details/{discussion_id}/manual",
            put(api::compare::update_manual_score),
        )
        .route(
            "/api/workflow-runs/{run_id}/compare-judge",
            post(api::compare::start_judge),
        )
        .route(
            "/api/workflow-runs/{run_id}/compare-improve",
            post(api::compare::start_improvement),
        )
        .route(
            "/api/workflow-runs/{run_id}",
            // KT-2209 — also removes the children's own worktrees.
            delete(api::discussions::crud::delete_batch_run_and_worktrees),
        )
        .route(
            "/api/workflow-runs/{run_id}/retry",
            post(api::workflows::retry_batch_run),
        )
        // KT-2209 — « Stop the batch »: no pending child is admitted after it.
        .route(
            "/api/workflow-runs/{run_id}/cancel",
            post(api::workflows::stop_batch_run),
        )
        .route(
            "/api/workflow-runs/{run_id}/resume",
            post(api::workflows::resume_interrupted),
        )
        // KT-2088 — a finished run again from its start: what it had (human
        // only), then the new run.
        .route(
            "/api/workflow-runs/{run_id}/relaunch",
            get(api::run_relaunch::plan).post(api::run_relaunch::relaunch),
        )
        // KT-1657 — human-only: switch the agent of a quota-paused step.
        .route(
            "/api/workflow-runs/{run_id}/quota-agent",
            get(api::workflows::quota_agent_requirements).post(api::workflows::switch_quota_agent),
        )
        // ── Quick Prompts ──
        .route(
            "/api/quick-prompts",
            get(api::quick_prompts::list).post(api::quick_prompts::create),
        )
        .route(
            "/api/quick-prompts/{id}",
            put(api::quick_prompts::update)
                .patch(api::quick_prompts::update_pinned)
                .delete(api::quick_prompts::delete),
        )
        .route(
            "/api/quick-prompts/{id}/batch",
            post(api::quick_prompts::batch_run),
        )
        // Compare-agents mode — fan out the same prompt across N agents.
        .route(
            "/api/quick-prompts/{id}/compare-agents",
            post(api::quick_prompts::compare_agents),
        )
        // 0.8.5 — version history + per-version metrics for the QP
        // history drawer (avg tokens, avg duration, avg cost per
        // version_index).
        .route(
            "/api/quick-prompts/{id}/history",
            get(api::quick_prompts::history),
        )
        // KT-561 — how many workflow steps name it, said before a deletion.
        .route(
            "/api/quick-prompts/{id}/usage",
            get(api::quick_prompts::usage),
        )
        .route(
            "/api/quick-prompts/{id}/metrics",
            get(api::quick_prompts::metrics),
        )
        // 0.8.5 — drop an archived QP version. Refused on the current
        // (highest) version_index; cascades originating_qp_* on discs
        // referencing the deleted version to NULL.
        .route(
            "/api/quick-prompts/{id}/versions/{version_index}",
            delete(api::quick_prompts::delete_version),
        )
        // 0.7.0 UX pass — per-item export / import.
        .route(
            "/api/quick-prompts/{id}/export",
            get(api::quick_prompts::export_qp),
        )
        .route(
            "/api/quick-prompts/import",
            post(api::quick_prompts::import_qp),
        )
        // ── Quick APIs (0.6.0 — reusable HTTP call templates) ──
        .route(
            "/api/quick-apis",
            get(api::quick_apis::list).post(api::quick_apis::create),
        )
        .route(
            "/api/quick-apis/{id}",
            put(api::quick_apis::update)
                .patch(api::quick_apis::update_pinned)
                .delete(api::quick_apis::delete),
        )
        .route("/api/quick-apis/{id}/run", post(api::quick_apis::run_qa))
        .route(
            "/api/quick-apis/{id}/batch",
            post(api::quick_apis::batch_run_qa),
        )
        .route(
            "/api/quick-apis/{id}/export",
            get(api::quick_apis::export_qa),
        )
        .route("/api/quick-apis/{id}/usage", get(api::quick_apis::usage))
        .route("/api/quick-apis/import", post(api::quick_apis::import_qa))
        // ── Quick Execs (reusable shell-free CLI collectors) ──
        .route(
            "/api/quick-execs",
            get(api::quick_execs::list).post(api::quick_execs::create),
        )
        .route(
            "/api/quick-execs/pending-approvals",
            get(api::quick_execs::pending_approvals),
        )
        // KT-1490: a human's activation, deliberately absent from the bridge-token list.
        .route(
            "/api/quick-execs/{id}/activate",
            post(api::quick_execs::activate),
        )
        // KT-2212: « Tout activer », one strong proof for the lines the human read.
        .route(
            "/api/quick-execs/activate-batch",
            post(api::quick_execs::activate_batch),
        )
        .route(
            "/api/quick-execs/{id}/refuse-activation",
            post(api::quick_execs::refuse_activation),
        )
        .route(
            "/api/quick-execs/{id}",
            put(api::quick_execs::update)
                .patch(api::quick_execs::update_pinned)
                .delete(api::quick_execs::delete),
        )
        .route("/api/quick-execs/{id}/run", post(api::quick_execs::run))
        .route("/api/signals/catalog", get(api::signal_catalog::get))
        .route("/api/runs", get(api::shared_runs::list))
        .route("/api/runs/{id}", get(api::shared_runs::get))
        .route("/api/runs/{id}/outcome", get(api::shared_runs::outcome))
        .route(
            "/api/discussions/{id}/outcome",
            get(api::shared_runs::discussion_outcome),
        )
        .route(
            "/api/discussions/{id}/important",
            get(api::discussion_important::list),
        )
        // KT-619 — administering publication credentials. Every one of these
        // authenticates in the same transaction as the mutation it performs.
        .route(
            "/api/human-credentials/list",
            post(api::human_credentials::list),
        )
        .route(
            "/api/human-credentials/enrol",
            post(api::human_credentials::enrol),
        )
        .route(
            "/api/human-credentials/revoke",
            post(api::human_credentials::revoke),
        )
        .route(
            "/api/human-credentials/rotate",
            post(api::human_credentials::rotate),
        )
        // Rotating the bootstrap itself, for an operator who still holds it.
        // The one who lost it uses the `recover-admin-secret` file instead.
        .route(
            "/api/human-credentials/admin/rotate",
            post(api::human_credentials::rotate_admin),
        )
        .route(
            "/api/human-credentials/proof",
            post(api::human_credentials::issue_proof),
        )
        .route(
            "/api/discussions/{id}/scope",
            get(api::discussion_scope::get_scope),
        )
        .route(
            "/api/workflows/{id}/scope",
            get(api::discussion_scope::get_workflow_scope)
                .put(api::discussion_scope::set_workflow_scope),
        )
        .route(
            "/api/workflows/{id}/scope/revoke",
            post(api::discussion_scope::revoke_workflow_scope),
        )
        .route(
            "/api/discussions/{id}/scope/left-out",
            get(api::discussion_scope::left_out),
        )
        .route(
            "/api/discussions/{id}/scope/grants",
            post(api::discussion_scope::grant),
        )
        .route(
            "/api/discussions/{id}/scope/grants/{grant_id}/revoke",
            post(api::discussion_scope::revoke),
        )
        .route(
            "/api/discussions/{id}/scope/requests",
            post(api::discussion_scope::file_request),
        )
        .route(
            "/api/discussions/{id}/scope/requests/{request_id}/approve",
            post(api::discussion_scope::approve),
        )
        .route(
            "/api/discussions/{id}/scope/requests/{request_id}/decline",
            post(api::discussion_scope::decline),
        )
        .route(
            "/api/discussions/{id}/questions",
            get(api::discussion_questions::list),
        )
        .route(
            "/api/discussions/{id}/questions/answers",
            post(api::discussion_questions::answer_together),
        )
        .route(
            "/api/discussions/{id}/questions/{question_id}/answer",
            post(api::discussion_questions::answer),
        )
        .route(
            "/api/discussions/{id}/questions/{question_id}/decline",
            post(api::discussion_questions::decline),
        )
        .route(
            "/api/discussions/{id}/questions/{question_id}/reopen",
            post(api::discussion_questions::reopen),
        )
        .route(
            "/api/discussions/{id}/questions/{question_id}/comment",
            post(api::discussion_questions::comment),
        )
        .route(
            "/api/discussions/{id}/actions",
            get(api::discussion_actions::list_for_discussion),
        )
        .route(
            "/api/discussion-actions/{id}",
            get(api::discussion_actions::get),
        )
        .route(
            "/api/discussion-actions/{id}/cancel",
            post(api::discussion_actions::cancel),
        )
        .route(
            "/api/discussion-actions/{id}/launch",
            post(api::discussion_actions::launch),
        )
        .route(
            "/api/quick-execs/{id}/export",
            get(api::quick_execs::export),
        )
        .route("/api/quick-execs/import", post(api::quick_execs::import))
        .route(
            "/api/execution-context/preview",
            post(api::execution_variables::preview),
        )
        .route(
            "/api/execution-context/{run_kind}/{run_id}",
            get(api::execution_variables::metadata),
        )
        .route(
            "/api/execution-context/{run_kind}/{run_id}/reveal",
            post(api::execution_variables::reveal),
        )
        .route(
            "/api/execution-context/{run_kind}/{run_id}/extend",
            post(api::execution_variables::extend),
        )
        .route(
            "/api/discussions/{id}/agent-resume-jobs",
            get(api::agent_jobs::list_for_discussion),
        )
        .route(
            "/api/discussions/{discussion_id}/agent-resume-jobs/{job_id}/cancel",
            post(api::agent_jobs::cancel),
        )
        // ── Discussions ──
        .route("/api/discussions", get(api::discussions::list))
        .route("/api/discussions", post(api::discussions::create))
        .route(
            "/api/discussions/import",
            post(api::disc_portability::import_discussion)
                .layer(axum::extract::DefaultBodyLimit::max(512 * 1024 * 1024)),
        )
        .route(
            "/api/tour/demo-discussion",
            post(api::disc_portability::ensure_tour_demo_discussion),
        )
        // Static segment BEFORE the `{id}` capture so it isn't swallowed by it.
        .route(
            "/api/discussions/running",
            get(api::discussions::running_discussions),
        )
        .route(
            "/api/discussions/monitor",
            get(api::discussions::monitor::get),
        )
        .route("/api/discussions/{id}", get(api::discussions::get))
        .route("/api/discussions/{id}/poll", get(api::discussions::poll))
        .route(
            "/api/discussions/{id}/run-progress",
            get(api::discussions::run_progress),
        )
        .route(
            "/api/discussions/{id}/native-agent",
            get(api::discussions::native_agent_mode),
        )
        .route(
            "/api/discussions/{id}/agent-handoffs",
            get(api::discussions::agent_handoff_mode),
        )
        .route(
            "/api/discussions/{id}/execution-variable-retention",
            get(api::discussions::execution_variable_retention),
        )
        .route(
            "/api/discussions/{id}/export",
            get(api::disc_portability::export_discussion),
        )
        .route(
            "/api/discussions/{id}",
            delete(api::discussions::delete).patch(api::discussions::update),
        )
        .route(
            "/api/discussions/{id}/messages",
            post(api::discussions::send_message),
        )
        .route(
            "/api/discussions/{id}/messages/revise",
            post(api::discussions::revise_message),
        )
        .route(
            "/api/discussions/{id}/messages/{message_id}",
            delete(api::discussions::delete_message),
        )
        .route(
            "/api/discussions/{id}/run",
            post(api::discussions::run_agent),
        )
        .route(
            "/api/discussions/{id}/agent-dispatches/retry",
            post(api::discussions::retry_agent_dispatch),
        )
        .route(
            "/api/discussions/{id}/agent-dispatches/{dispatch_id}/stop",
            post(api::discussions::stop_agent_dispatch),
        )
        .route(
            "/api/discussions/{id}/stop",
            post(api::discussions::stop_agent),
        )
        .route(
            "/api/discussions/{id}/dismiss-partial",
            post(api::discussions::dismiss_partial),
        )
        .route(
            "/api/discussions/{id}/orchestrate",
            post(api::discussions::orchestrate),
        )
        .route("/api/discussions/{id}/share", post(api::discussions::share))
        .route(
            "/api/discussions/{id}/share/{contact_id}",
            delete(api::discussions::unshare),
        )
        // 0.8.6 phase 2 — cross-agent collab : invite a peer agent.
        .route(
            "/api/discussions/{id}/invite-peer",
            post(api::disc_invite::invite_peer),
        )
        .route(
            "/api/discussions/{id}/cli-tools",
            post(api::disc_invite::cli_tools),
        )
        .route(
            "/api/discussions/{id}/follows",
            get(api::disc_invite::list_follows).post(api::disc_invite::follow_work),
        )
        .route(
            "/api/discussions/{id}/follows/{follow_id}",
            delete(api::disc_invite::stop_follow),
        )
        // List the active participants of a disc — header rendering.
        .route(
            "/api/discussions/{id}/participants",
            get(api::disc_invite::list_participants),
        )
        .route(
            "/api/discussions/{id}/workspaces",
            get(api::disc_workspace::discussion_workspaces),
        )
        // 0.8.6 phase 3 — long-poll for new peer messages.
        .route(
            "/api/discussions/{id}/wait",
            get(api::disc_invite::wait_for_peer),
        )
        // KT-190 — a joined CLI reports its OWN native token counters. The
        // collector must run where the CLI runs: only that machine holds the
        // vendor's transcript.
        .route(
            "/api/discussions/{id}/telemetry",
            post(api::cli_telemetry::report_telemetry),
        )
        .route(
            "/api/telemetry/coverage",
            get(api::cli_telemetry::telemetry_coverage),
        )
        // KT-254 — what one discussion cost, as TWO figures. Separate from
        // /telemetry/coverage because a header asks about one room, not the fleet.
        .route(
            "/api/discussions/{id}/token-cost",
            get(api::cli_telemetry::discussion_token_cost),
        )
        // KT-193 DoD 3 — what a FRESH session needs to carry on, without the
        // transcript. Bounded, assembled from the plan.
        .route(
            "/api/discussions/{id}/resume-bundle",
            get(api::cli_telemetry::resume_bundle),
        )
        // Companion : the bridge calls this from `disc_join({token})`
        // to validate the token and bind itself to the resolved disc.
        // Not scoped by id — the disc identity is what the token resolves to.
        .route(
            "/api/discussions/peer-join",
            post(api::disc_invite::peer_join_as),
        )
        .route(
            "/api/discussions/workflow-step-join",
            post(api::disc_invite::workflow_step_join),
        )
        .route(
            "/api/discussions/peer-resume",
            post(api::disc_invite::peer_resume),
        )
        .route(
            "/api/discussions/orchestrator-return-resume",
            post(api::disc_invite::orchestrator_return_resume),
        )
        // Cross-instance leg of the unified "join by code": a peer asks whether
        // we host the room behind a token; if so we share it back. Auth-exempt
        // (self-auth via invite code in body — see auth_middleware).
        .route(
            "/api/disc/claim-by-token",
            post(api::disc_invite::claim_by_token),
        )
        .route("/api/disc/fetch-file", post(api::disc_invite::fetch_file))
        // 0.8.6 phase 3 — `disc_leave` MCP tool's companion route.
        // Marks the caller's active session as `left` (idempotent).
        .route(
            "/api/discussions/peer-leave",
            post(api::disc_invite::peer_leave),
        )
        // Introspection endpoints — surface the conversation as a queryable
        // resource for the agent (see api::disc_introspection). The
        // `kronn-internal` MCP bridge calls these via HTTP from the
        // agent's process, letting the agent decide at runtime whether
        // it needs metadata, a specific message, or an on-demand summary.
        .route(
            "/api/discussions/{id}/meta",
            get(api::disc_introspection::disc_meta),
        )
        .route(
            "/api/discussions/{id}/turns/settle",
            post(api::disc_turns::settle),
        )
        .route(
            "/api/discussions/{id}/message/{idx}",
            get(api::disc_introspection::disc_get_message),
        )
        .route(
            "/api/discussions/{id}/notes",
            get(api::disc_introspection::disc_note_list),
        )
        .route(
            "/api/discussions/{id}/notes/{message_id}",
            patch(api::discussions::crud::revise_note),
        )
        .route(
            "/api/discussions/{id}/summarize",
            post(api::disc_introspection::disc_summarize),
        )
        // 0.8.4 (#294) — cross-agent memory routes. Each one is a
        // 1:1 mirror of an MCP tool exposed by `disc-introspection-mcp.py`,
        // so a Claude Code (or any compatible) session can push its
        // history into Kronn DB and let a different agent pick it up
        // later. See `project_cross_agent_memory_0_8_4.md`.
        .route("/api/disc/create", post(api::disc_source::disc_create))
        .route("/api/disc/append", post(api::disc_source::disc_append))
        .route("/api/disc/link", post(api::disc_source::disc_link))
        .route(
            "/api/disc/transfer-session",
            post(api::disc_source::disc_transfer_session),
        )
        .route("/api/disc/unlink", post(api::disc_source::disc_unlink))
        .route(
            "/api/disc/session-status",
            get(api::disc_source::disc_session_status),
        )
        .route(
            "/api/disc/workspace",
            get(api::disc_workspace::disc_workspace_get)
                .post(api::disc_workspace::disc_workspace_set),
        )
        .route(
            "/api/disc/workspace/history-lease",
            post(api::disc_workspace::disc_workspace_history_lease),
        )
        // ── Maintenance (KT-373) — see what a disk-full recovery would remove,
        // and remove only what was just shown. No "clean everything" verb.
        .route(
            "/api/maintenance/build-artifacts",
            get(api::maintenance::list_build_artifacts),
        )
        .route(
            "/api/maintenance/build-artifacts/reclaim",
            post(api::maintenance::reclaim_build_artifacts),
        )
        // KT-1256 — the same asymmetry for `target/wt-*`: a dry run that lists
        // what is Kronn's and what is not, and a reclaim of named lanes only.
        .route(
            "/api/maintenance/lane-targets",
            get(api::maintenance::list_lane_targets),
        )
        .route(
            "/api/maintenance/lane-targets/reclaim",
            post(api::maintenance::reclaim_lane_targets),
        )
        // KT-1318 — the disk view (free space, Kronn's usage by kind / task)
        // and its purge (orphans by default; named entries need `confirm`).
        // KT-1656 — the audit redaction of one exposed discussion, by id.
        .route(
            "/api/maintenance/redact-discussion",
            post(api::maintenance::redact_discussion),
        )
        .route("/api/maintenance/disk", get(api::disk::get_disk_report))
        .route(
            "/api/maintenance/disk/worktrees",
            get(api::disk::worktrees::list),
        )
        .route(
            "/api/maintenance/disk/purge",
            post(api::disk::post_disk_purge),
        )
        // KT-2142 — compact the base now; KT-2141 — delete named database copies.
        .route(
            "/api/maintenance/disk/compact",
            get(api::disk::get_compact_progress).post(api::disk::post_compact_now),
        )
        .route(
            "/api/maintenance/disk/backups/purge",
            post(api::disk::post_backup_purge),
        )
        // ── Orchestration (KT-328) — reachable launch + CLI-worker accept surface.
        // Without these the control offer names a tool that resolves to nothing.
        .route(
            "/api/orchestration/provision",
            post(api::orchestration::provision),
        )
        .route(
            "/api/orchestration/provider-quotas",
            get(api::orchestration::provider_quota_states),
        )
        .route(
            "/api/orchestration/provider-quotas/{provider}/rearm",
            post(api::orchestration::rearm_provider_quota),
        )
        .route(
            "/api/orchestration/tool/workers",
            post(api::orchestration::task_worker_catalogue),
        )
        .route(
            "/api/orchestration/tool/prepare",
            post(api::orchestration::task_exec_prepare),
        )
        .route(
            "/api/orchestration/tool/launch",
            post(api::orchestration::task_exec_launch),
        )
        .route(
            "/api/orchestration/tool/executions/{id}/status",
            post(api::orchestration::task_exec_status),
        )
        .route(
            "/api/orchestration/tool/executions/{id}/handover",
            post(api::orchestration::handover::agent_handover),
        )
        .route(
            "/api/orchestration/tool/executions/{id}/resume",
            post(api::orchestration::task_exec_resume),
        )
        .route(
            "/api/orchestration/tool/executions/{id}/cancel",
            post(api::orchestration::task_exec_cancel),
        )
        .route(
            "/api/orchestration/tool/executions/{id}/reassign",
            post(api::orchestration::task_exec_reassign_http),
        )
        .route(
            "/api/orchestration/campaigns",
            post(api::orchestration::create_campaign),
        )
        .route(
            "/api/orchestration/campaigns/{id}",
            get(api::orchestration::get_campaign),
        )
        .route(
            "/api/orchestration/discussions/{id}/campaign",
            get(api::orchestration::get_discussion_campaign),
        )
        .route(
            "/api/orchestration/discussions/{id}/campaigns",
            get(api::orchestration::get_discussion_campaigns),
        )
        .route(
            "/api/orchestration/campaigns/{id}/launch",
            post(api::orchestration::launch_campaign_task),
        )
        .route(
            "/api/orchestration/campaigns/{id}/control",
            post(api::orchestration::control_campaign),
        )
        .route(
            "/api/orchestration/discussion-links",
            get(api::orchestration::list_execution_discussion_links),
        )
        .route(
            "/api/orchestration/executions/{id}",
            get(api::orchestration::get_execution_detail),
        )
        .route(
            "/api/orchestration/executions/{id}/observability",
            get(api::orchestration::get_execution_observability),
        )
        .route(
            "/api/orchestration/executions/{id}/recovery",
            get(api::orchestration::get_execution_recovery),
        )
        .route(
            "/api/orchestration/executions/{id}/resume",
            post(api::orchestration::resume_execution),
        )
        .route(
            "/api/orchestration/executions/{id}/cancel",
            post(api::orchestration::cancel_execution),
        )
        .route(
            "/api/orchestration/executions/{id}/reassign",
            post(api::orchestration::reassign_execution),
        )
        .route(
            "/api/orchestration/executions/{id}/extend-review-rounds",
            post(api::orchestration::extend_review_rounds_http),
        )
        .route(
            "/api/orchestration/executions/{id}/review",
            post(api::orchestration::human_review),
        )
        .route(
            "/api/orchestration/accept-offer",
            post(api::orchestration::accept_offer),
        )
        .route(
            "/api/orchestration/deliver",
            post(api::orchestration::deliver),
        )
        .route(
            "/api/orchestration/worker-commit",
            post(api::orchestration::commit_spawned_worker),
        )
        .route(
            "/api/orchestration/review",
            post(api::orchestration::review),
        )
        .route(
            "/api/disc/find_by_session",
            get(api::disc_source::disc_find_by_session),
        )
        .route("/api/disc/search", get(api::disc_source::disc_search))
        // KT-65 — message-level search: returns the matching turns, not just
        // the rooms, so a result can open the exact message.
        .route(
            "/api/disc/search/messages",
            get(api::disc_source::message_search),
        )
        .route(
            "/api/disc/load_other",
            get(api::disc_source::disc_load_other),
        )
        // 0.8.4 (#294) UI-facing readers — let the frontend decorate
        // the sidebar with "imported from X" badges + drive the
        // source-filter dropdown.
        .route(
            "/api/disc/sources",
            get(api::disc_source::list_source_bindings),
        )
        // Provenance of PORTABLE imports — a different notion from the CLI
        // binding above (KT-74).
        .route(
            "/api/disc/imports",
            get(api::disc_portability::list_discussion_imports),
        )
        .route(
            "/api/discussions/{id}/source",
            get(api::disc_source::disc_source_detail),
        )
        .route(
            "/api/discussions/{id}/git-status",
            get(api::disc_git::disc_git_status),
        )
        .route(
            "/api/discussions/{id}/git-diff",
            get(api::disc_git::disc_git_diff),
        )
        .route(
            "/api/discussions/{id}/git-commit",
            post(api::disc_git::disc_git_commit),
        )
        .route(
            "/api/discussions/{id}/git-push",
            post(api::disc_git::disc_git_push),
        )
        .route(
            "/api/discussions/{id}/git-pr",
            post(api::disc_git::disc_create_pr),
        )
        .route(
            "/api/discussions/{id}/publication",
            get(api::publication::get_publication),
        )
        .route(
            "/api/discussions/{id}/publication/publish",
            post(api::publication::publish),
        )
        .route(
            "/api/discussions/{id}/publication/card",
            post(api::publication::request_card),
        )
        .route(
            "/api/discussions/{id}/pr-template",
            get(api::disc_git::disc_pr_template),
        )
        .route("/api/discussions/{id}/exec", post(api::disc_git::disc_exec))
        .route(
            "/api/discussions/{id}/worktree-unlock",
            post(api::disc_git::worktree_unlock),
        )
        .route(
            "/api/discussions/{id}/worktree-lock",
            post(api::disc_git::worktree_lock),
        )
        .route(
            "/api/discussions/{id}/test-mode/enter",
            post(api::disc_git::test_mode_enter),
        )
        .route(
            "/api/discussions/{id}/test-mode/exit",
            post(api::disc_git::test_mode_exit),
        )
        // ── Context Files ──
        // Upload accepts files up to 64MB (axum's default body limit is ~2MB —
        // far too small for a HAR / log / dataset attached to be read off disk).
        // The handler still routes images (≤10MB) + office docs to their own
        // caps; everything else lands on disk with only a preview inlined.
        .route(
            "/api/discussions/{id}/context-files",
            get(api::discussions::list_context_files)
                .post(api::discussions::upload_context_file)
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/discussions/{id}/context-files/{file_id}",
            delete(api::discussions::delete_context_file),
        )
        .route(
            "/api/discussions/{id}/context-files/{file_id}/content",
            get(api::discussions::get_context_file_content),
        )
        .route(
            "/api/discussions/{id}/context-files/link-pending",
            post(api::discussions::link_pending_context_files),
        )
        .route(
            "/api/discussions/{id}/video-sequence",
            get(api::discussion_video_sequence::get).put(api::discussion_video_sequence::set),
        )
        // ── WebSocket ──
        .route("/api/ws", get(api::ws::ws_handler))
        // ── Contacts ──
        .route(
            "/api/contacts",
            get(api::contacts::list).post(api::contact_grants::add),
        )
        .route("/api/contacts/invite-code", get(api::contacts::invite_code))
        .route(
            "/api/contacts/pairing-offer",
            post(api::contact_grants::pairing_offer),
        )
        // Auth-exempt (see auth_middleware): gated on a live pairing code.
        .route("/api/contacts/pair", post(api::contacts::pair))
        .route(
            "/api/contacts/network-info",
            get(api::contacts::network_info),
        )
        .route("/api/contacts/{id}", delete(api::contacts::delete))
        .route("/api/contacts/{id}/ping", get(api::contacts::ping))
        // KT-2448 — avatars of the user and the contacts, fetched here.
        .route("/api/gravatar/{hash}", get(api::gravatar::get))
        .route(
            "/api/contacts/former-rooms",
            get(api::contacts::former_rooms),
        )
        .route(
            "/api/contacts/{id}/chat",
            post(api::contact_grants::start_chat),
        )
        .route(
            "/api/contacts/{id}/give-back",
            post(api::contact_grants::give_back),
        )
        // ── Skills ──
        .route(
            "/api/skills",
            get(api::skills::list).post(api::skills::create),
        )
        .route(
            "/api/skills/{id}",
            put(api::skills::update).delete(api::skills::delete),
        )
        // KT-2257 — the L0 security status of skills, read-only.
        .route(
            "/api/skills/security",
            get(api::security_scan::skills_security),
        )
        .route(
            "/api/skills/{id}/security",
            get(api::security_scan::skill_security),
        )
        .route("/api/skills/{id}/guide", get(api::skills::guide))
        .route("/api/skills/{id}/history", get(api::skills::history))
        .route(
            "/api/skills/{id}/versions/{version}",
            get(api::skills::version),
        )
        .route(
            "/api/skills/{id}/versions/{version}/restore",
            post(api::skills::restore),
        )
        .route(
            "/api/skills/auto-triggers/disabled",
            get(api::skills::list_disabled_auto),
        )
        .route(
            "/api/skills/{id}/auto-trigger/toggle",
            post(api::skills::toggle_auto_trigger),
        )
        // ── Profiles ──
        .route(
            "/api/profiles",
            get(api::profiles::list).post(api::profiles::create),
        )
        .route(
            "/api/profiles/{id}",
            get(api::profiles::get)
                .put(api::profiles::update)
                .delete(api::profiles::delete),
        )
        .route(
            "/api/profiles/{id}/persona-name",
            put(api::profiles::update_persona_name),
        )
        // ── Directives ──
        .route(
            "/api/directives",
            get(api::directives::list).post(api::directives::create),
        )
        .route(
            "/api/directives/{id}",
            put(api::directives::update).delete(api::directives::delete),
        )
        // ── Stats ──
        .route("/api/stats/tokens", get(api::stats::token_usage))
        .route("/api/stats/agent-usage", get(api::stats::agent_usage))
        // ── Middleware ──
        .layer(build_cors(state.config.clone(), &domain, port))
        .layer(TraceLayer::new_for_http().make_span_with(redacted_request_span));

    // KT-1496: inside the auth layer, so a request reaches it already admitted.
    router = router.route_layer(middleware::from_fn_with_state(
        state.clone(),
        api::strong_confirm::strong_gate,
    ));
    if enable_auth {
        router = router.route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));
    }

    router.with_state(state)
}

#[cfg(all(test, feature = "full-tests"))]
mod audit_tracker_tests {
    use super::AuditTracker;

    #[test]
    fn start_progress_seeds_an_entry_and_overwrites_stale_rows() {
        let mut t = AuditTracker::default();
        // Seed an explicitly stale entry to prove start_progress resets it.
        t.start_progress("proj-a", 3, "full");
        t.advance_step("proj-a", 2, Some("old.md".into()));
        t.start_progress("proj-a", 10, "full_audit");

        let p = t.get_progress("proj-a").unwrap();
        assert_eq!(p.total_steps, 10);
        assert_eq!(p.step_index, 0, "start_progress must reset step_index");
        assert_eq!(
            p.current_file, None,
            "start_progress must clear current_file"
        );
        assert_eq!(p.kind, "full_audit");
        assert_eq!(p.phase, "auditing");
    }

    #[test]
    fn advance_step_updates_counter_and_file_label() {
        let mut t = AuditTracker::default();
        t.start_progress("proj-b", 10, "full");
        t.advance_step("proj-b", 3, Some("repo-map.md".into()));

        let p = t.get_progress("proj-b").unwrap();
        assert_eq!(p.step_index, 3);
        assert_eq!(p.current_file.as_deref(), Some("repo-map.md"));
    }

    #[test]
    fn advance_step_is_noop_when_no_progress_exists() {
        // advance_step must not silently create a progress entry — callers
        // would otherwise see "running" for audits that never started.
        let mut t = AuditTracker::default();
        t.advance_step("ghost", 1, Some("x.md".into()));
        assert!(t.get_progress("ghost").is_none());
    }

    // ─── 0.8.4 (#319 / B3) tool-call counter ────────────────────────

    #[test]
    fn tool_call_count_increments_on_each_tool_update() {
        // The user-facing chip reads `🔧 Tool (N)` — N must reflect
        // how many tool_call events have hit since step_start so the
        // user sees forward motion even when the agent is in a long
        // tool-only phase (Read/Bash/Write loop) without a `Usage`
        // block to refresh the token chip. Counter resets per-step.
        let mut t = AuditTracker::default();
        t.start_progress("p-tc", 10, "full");
        // Step 1 — three tool calls.
        t.advance_step("p-tc", 1, Some("AGENTS.md".into()));
        t.update_chips("p-tc", None, None, Some("Read".into()));
        t.update_chips("p-tc", None, None, Some("Bash".into()));
        t.update_chips("p-tc", None, None, Some("Write".into()));
        {
            let p = t.get_progress("p-tc").unwrap();
            assert_eq!(p.current_tool.as_deref(), Some("Write"), "last-tool wins");
            assert_eq!(
                p.current_tool_call_count,
                Some(3),
                "counter bumps on every tool update"
            );
        }

        // Step 2 — counter resets via `clear_step_chips` (fired by
        // the SSE pipeline at step_start).
        t.clear_step_chips("p-tc");
        t.advance_step("p-tc", 2, Some("repo-map.md".into()));
        {
            let p = t.get_progress("p-tc").unwrap();
            assert_eq!(
                p.current_tool_call_count, None,
                "counter resets at step boundary"
            );
        }
        t.update_chips("p-tc", None, None, Some("Grep".into()));
        {
            let p = t.get_progress("p-tc").unwrap();
            assert_eq!(
                p.current_tool_call_count,
                Some(1),
                "first tool in new step → counter = 1"
            );
        }
    }

    #[test]
    fn a_running_audit_says_who_audits_and_what_an_http_agent_does() {
        // KT-994 — any client polling the progress (a card mounted after the
        // launch, a reloaded page) can show the agent, tier, connection and
        // the HTTP agent's current tool.
        let mut t = AuditTracker::default();
        t.start_progress("p-who", 16, "full_audit");
        let silent = serde_json::to_value(t.get_progress("p-who").unwrap()).unwrap();
        assert!(silent.get("agent").is_none() && silent.get("connection_id").is_none());

        t.set_auditor(
            "p-who",
            crate::models::AgentType::Custom,
            crate::models::ModelTier::Reasoning,
            Some("conn-openrouter".into()),
            Some("lab/exact".into()),
        );
        t.set_tool_activity("p-who", "read_file · package.json".into(), 7);
        let shown = serde_json::to_value(t.get_progress("p-who").unwrap()).unwrap();
        assert_eq!(shown["agent"], "Custom");
        assert_eq!(shown["tier"], "reasoning");
        assert_eq!(shown["connection_id"], "conn-openrouter");
        assert_eq!(shown["model"], "lab/exact");
        assert_eq!(shown["current_tool"], "read_file · package.json");
        assert_eq!(shown["current_tool_call_count"], 7);
    }

    #[test]
    fn token_chip_updates_do_not_bump_tool_counter() {
        // `update_chips` is also called with token updates (no tool).
        // Those must NOT increment the tool counter — otherwise a
        // burst of `Usage` events without a real tool change would
        // produce a misleading "N tool calls" chip.
        let mut t = AuditTracker::default();
        t.start_progress("p-tok", 10, "full");
        t.advance_step("p-tok", 1, Some("AGENTS.md".into()));
        t.update_chips("p-tok", Some(100), Some(100), None);
        t.update_chips("p-tok", Some(250), Some(250), None);
        t.update_chips("p-tok", Some(400), Some(400), None);
        let p = t.get_progress("p-tok").unwrap();
        assert_eq!(p.step_tokens, Some(400));
        assert_eq!(
            p.current_tool_call_count, None,
            "token-only updates must NOT bump the counter"
        );
    }

    #[test]
    fn clear_progress_removes_the_entry() {
        let mut t = AuditTracker::default();
        t.start_progress("proj-c", 5, "partial");
        t.clear_progress("proj-c");
        assert!(t.get_progress("proj-c").is_none());
    }

    #[test]
    fn audit_lease_is_exclusive_per_project() {
        // The single atomic gate for Full/specialized/partial: the first
        // acquire wins, a second is refused until release. Different projects
        // are independent.
        let mut t = AuditTracker::default();
        assert!(t.try_acquire_lease("p1"), "first acquire wins");
        assert!(
            !t.try_acquire_lease("p1"),
            "second acquire refused while held"
        );
        assert!(t.try_acquire_lease("p2"), "other project unaffected");
        t.release_lease("p1");
        assert!(t.try_acquire_lease("p1"), "re-acquirable after release");
        t.release_lease("nonexistent"); // idempotent, no panic
    }

    #[test]
    fn mark_validating_flips_phase_without_touching_counts() {
        let mut t = AuditTracker::default();
        t.start_progress("proj-d", 10, "full_audit");
        t.advance_step("proj-d", 10, Some("Final review".into()));
        t.mark_validating("proj-d");

        let p = t.get_progress("proj-d").unwrap();
        assert_eq!(p.phase, "validating");
        assert_eq!(p.step_index, 10, "mark_validating must not reset counters");
    }

    #[test]
    fn progress_entries_are_isolated_per_project() {
        let mut t = AuditTracker::default();
        t.start_progress("one", 10, "full");
        t.start_progress("two", 5, "partial");
        t.advance_step("one", 7, Some("a.md".into()));

        assert_eq!(t.get_progress("one").unwrap().step_index, 7);
        assert_eq!(t.get_progress("two").unwrap().step_index, 0);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod cancel_guard_tests {
    use super::CancelGuard;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn try_insert_reserves_one_run_per_key_until_guard_drops() {
        let registry = Arc::new(Mutex::new(HashMap::new()));
        let first = CancelGuard::try_insert(&registry, "disc-1").expect("first run claims key");

        assert!(
            CancelGuard::try_insert(&registry, "disc-1").is_none(),
            "a concurrent run for the same discussion is rejected"
        );
        assert!(
            CancelGuard::try_insert(&registry, "disc-2").is_some(),
            "another discussion remains independent"
        );

        drop(first);
        assert!(
            CancelGuard::try_insert(&registry, "disc-1").is_some(),
            "the key becomes available when its run ends"
        );
    }

    /// KT-2118 — an earlier run dropped after a new registration leaves the new token.
    #[test]
    fn a_late_guard_leaves_the_token_of_the_run_that_replaced_it() {
        let registry = Arc::new(Mutex::new(HashMap::new()));
        let old = CancelGuard::insert(&registry, "job-1");
        let new = CancelGuard::insert(&registry, "job-1");
        drop(old);
        assert!(registry.lock().unwrap().contains_key("job-1"));
        drop(new);
        assert!(!registry.lock().unwrap().contains_key("job-1"));
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod auth_tests {
    use super::{auth_allows, auth_locked_allows};
    use axum::http::Method;

    #[test]
    fn locked_auth_opens_only_the_recovery_routes_to_a_local_caller() {
        assert!(auth_locked_allows(
            "/api/config/recovery/status",
            true,
            false
        ));
        assert!(auth_locked_allows(
            "/api/config/recovery/restore",
            true,
            false
        ));
        assert!(!auth_locked_allows(
            "/api/config/recovery/restore",
            false,
            true
        ));
        assert!(!auth_locked_allows("/api/config/recovery/set", true, true));
        assert!(!auth_locked_allows("/api/projects", true, true));
        let regen = "/api/config/auth-token/regenerate";
        assert!(auth_locked_allows(regen, true, true));
        assert!(
            !auth_locked_allows(regen, true, false),
            "no key: no new token"
        );
        assert!(!auth_locked_allows(regen, false, true));
        // Starting a new key: local, and only while the key is locked.
        let fresh = "/api/config/recovery/start-new-key";
        assert!(auth_locked_allows(fresh, true, false));
        assert!(!auth_locked_allows(fresh, false, false));
        assert!(!auth_locked_allows(fresh, true, true));
        // KT-2332: the grant the locked screen buys for the new token.
        let grant = "/api/trust/grants";
        assert!(auth_locked_allows(grant, true, true));
        assert!(!auth_locked_allows(grant, true, false));
        assert!(!auth_locked_allows(grant, false, true));
    }

    // ── auth_allows decision matrix (I9 + passe D: destructive-op gating) ────
    const RESET: &str = "/api/setup/reset";
    const IMPORT: &str = "/api/config/import";
    const NORMAL: &str = "/api/projects";

    /// KT-1433: widening a project's validations (Docker socket, or no sandbox)
    /// is a human's decision: gated like a destructive request, and absent from
    /// every bridge token's routes.
    #[test]
    fn widening_validations_access_is_human_only() {
        const ACCESS: &str = "/api/projects/p1/validations-access";
        assert!(super::is_destructive(&Method::PUT, ACCESS));
        assert!(!super::is_destructive(&Method::GET, ACCESS));
        assert!(!auth_allows(
            &Method::PUT,
            ACCESS,
            false,
            true,
            false,
            false
        ));
        for method in ["GET", "PUT", "POST"] {
            assert!(
                crate::core::bridge_token::route_for(
                    method,
                    "/api/projects/{id}/validations-access"
                )
                .is_none(),
                "{method} must not be a bridge route"
            );
        }
        assert!(
            crate::core::bridge_token::route_for(
                "POST",
                "/api/discussions/{id}/questions/{question_id}/answer"
            )
            .is_none(),
            "an agent token cannot answer the elevation card"
        );
        assert!(
            crate::core::bridge_token::route_for("POST", "/api/discussions/{id}/questions/answers")
                .is_none(),
            "an agent token cannot answer several cards at once"
        );
    }

    /// KT-1438: declaring which gitignored paths are copied into task worktrees
    /// is a human's decision: gated like a destructive request, and absent from
    /// every bridge token's routes.
    #[test]
    fn declaring_lane_seeds_is_human_only() {
        const SEEDS: &str = "/api/projects/p1/lane-seeds";
        assert!(super::is_destructive(&Method::PUT, SEEDS));
        assert!(!super::is_destructive(&Method::GET, SEEDS));
        assert!(!auth_allows(&Method::PUT, SEEDS, false, true, false, false));
        for method in ["GET", "PUT", "POST"] {
            for route in [
                "/api/projects/{id}/lane-seeds",
                "/api/projects/{id}/lane-seeds/candidates",
            ] {
                assert!(
                    crate::core::bridge_token::route_for(method, route).is_none(),
                    "{method} {route} must not be a bridge route"
                );
            }
        }
    }

    /// KT-1492: a trust level decides what agents are granted without asking, so
    /// only a human (or whoever the human gave a one-time code to) sets it: no
    /// trust route is on the bridge list (a bridge token reaches a write only
    /// with a confirmation code), and a change is refused to a remote caller
    /// without a token.
    #[test]
    fn trust_levels_are_human_only() {
        let routes: [(&str, &str); 20] = [
            ("GET", "/api/trust"),
            ("GET", "/api/trust/audit"),
            ("PUT", "/api/trust/instance"),
            ("PUT", "/api/trust/rooms/{id}"),
            ("DELETE", "/api/trust/rooms/{id}"),
            ("PUT", "/api/trust/workflows/{id}"),
            ("DELETE", "/api/trust/workflows/{id}"),
            ("GET", "/api/trust/proof"),
            ("DELETE", "/api/trust/code-window"),
            ("POST", "/api/trust/proof/enroll"),
            ("POST", "/api/trust/proof/confirm"),
            ("POST", "/api/trust/proof/recovery-codes"),
            ("POST", "/api/trust/proof/disable"),
            ("POST", "/api/trust/proof"),
            ("PUT", "/api/trust/instance/agents/{agent}"),
            ("DELETE", "/api/trust/instance/agents/{agent}"),
            ("PUT", "/api/trust/rooms/{id}/agents/{agent}"),
            ("DELETE", "/api/trust/rooms/{id}/agents/{agent}"),
            ("PUT", "/api/trust/workflows/{id}/agents/{agent}"),
            ("DELETE", "/api/trust/workflows/{id}/agents/{agent}"),
        ];
        for (method, pattern) in routes {
            assert!(
                crate::core::bridge_token::route_for(method, pattern).is_none(),
                "{method} {pattern} must not be a bridge route"
            );
        }
        for method in [Method::PUT, Method::POST, Method::DELETE] {
            for path in [
                "/api/trust/instance",
                "/api/trust/rooms/r1",
                "/api/trust/workflows/w1",
                "/api/trust/instance/agents/ClaudeCode",
                "/api/trust/rooms/r1/agents/Codex",
                "/api/trust/workflows/w1/agents/Codex",
                "/api/trust/proof/enroll",
                "/api/trust/proof/confirm",
                "/api/trust/proof/recovery-codes",
                "/api/trust/proof/disable",
            ] {
                assert!(super::is_destructive(&method, path), "{method} {path}");
                assert!(
                    !auth_allows(&method, path, false, true, false, false),
                    "{method} {path} from a remote caller without a token"
                );
                assert!(auth_allows(&method, path, false, true, true, false));
            }
        }
        assert!(!super::is_destructive(&Method::GET, "/api/trust"));
    }

    /// KT-1495: replacing the auth token locks every other caller out and hands
    /// the credential to whoever asked; it is gated like a reset (it was the one
    /// vault route that a remote peer could reach while auth was off).
    #[test]
    fn regenerating_the_auth_token_is_a_destructive_post() {
        const REGENERATE: &str = "/api/config/auth-token/regenerate";
        assert!(super::is_destructive(&Method::POST, REGENERATE));
        assert!(
            !auth_allows(&Method::POST, REGENERATE, false, true, false, false),
            "a remote peer without a token, auth off"
        );
        assert!(
            !auth_allows(&Method::POST, REGENERATE, false, false, false, false),
            "…and with no token configured at all"
        );
        assert!(auth_allows(
            &Method::POST,
            REGENERATE,
            false,
            true,
            true,
            false
        ));
        assert!(auth_allows(
            &Method::POST,
            REGENERATE,
            false,
            true,
            false,
            true
        ));
        assert!(
            crate::core::bridge_token::route_for("POST", REGENERATE).is_none(),
            "no bridge token reaches it"
        );
    }

    /// KT-1596 review: the exposure toggle and the proxy declaration are
    /// owner-only like every other config change that widens access. With auth
    /// off (KRONN_ALLOW_INSECURE_LAN), a LAN client must not declare a proxy.
    #[test]
    fn network_exposure_post_is_owner_only_even_when_auth_is_off() {
        const EXPOSURE: &str = "/api/config/network-exposure";
        assert!(super::is_destructive(&Method::POST, EXPOSURE));
        // Reading the state stays open (the Settings page polls it).
        assert!(!super::is_destructive(&Method::GET, EXPOSURE));
        for token_configured in [false, true] {
            assert!(
                !auth_allows(
                    &Method::POST,
                    EXPOSURE,
                    false,
                    token_configured,
                    false,
                    false
                ),
                "a non-loopback peer, auth off, token_configured={token_configured}"
            );
            assert!(
                !auth_allows(
                    &Method::POST,
                    EXPOSURE,
                    true,
                    token_configured,
                    false,
                    false
                ),
                "a non-loopback peer, auth on, token_configured={token_configured}"
            );
        }
        // The owner on this machine, or anyone with the token, may.
        assert!(auth_allows(
            &Method::POST,
            EXPOSURE,
            false,
            true,
            true,
            false
        ));
        assert!(auth_allows(
            &Method::POST,
            EXPOSURE,
            false,
            true,
            false,
            true
        ));
        assert!(
            crate::core::bridge_token::route_for("POST", EXPOSURE).is_none(),
            "no bridge token reaches it"
        );
    }

    #[test]
    fn a_declared_origin_is_allowed_by_cors_and_nothing_else_is() {
        let declared = Some("https://kronn.example.com");
        let header = |v: &str| axum::http::HeaderValue::from_str(v).unwrap();
        assert!(super::cors_matches_declared_origin(
            declared,
            &header("https://kronn.example.com")
        ));
        for foreign in [
            "https://evil.example.com",
            "http://kronn.example.com",
            "https://kronn.example.com:8443",
            "https://kronn.example.com.evil.example",
            "null",
        ] {
            assert!(
                !super::cors_matches_declared_origin(declared, &header(foreign)),
                "{foreign}"
            );
        }
        assert!(!super::cors_matches_declared_origin(
            None,
            &header("https://kronn.example.com")
        ));
    }

    #[test]
    fn destructive_from_remote_is_denied_even_when_auth_off() {
        // THE fix: Docker default (auth off, 0.0.0.0). A LAN peer — not local,
        // no token — must NOT be able to wipe/overwrite the instance.
        assert!(!auth_allows(
            &Method::POST,
            RESET,
            false,
            true,
            false,
            false
        ));
        assert!(!auth_allows(
            &Method::POST,
            IMPORT,
            false,
            true,
            false,
            false
        ));
        // …and still denied even if no token is configured at all.
        assert!(!auth_allows(
            &Method::POST,
            RESET,
            false,
            false,
            false,
            false
        ));
    }

    #[test]
    fn destructive_allowed_for_local_or_valid_token() {
        assert!(
            auth_allows(&Method::POST, RESET, false, true, true, false),
            "local host may reset"
        );
        assert!(
            auth_allows(&Method::POST, RESET, false, true, false, true),
            "valid token may reset"
        );
        assert!(
            auth_allows(&Method::POST, IMPORT, true, true, true, false),
            "local host may import (auth on)"
        );
    }

    #[test]
    fn recovery_endpoints_are_gated_like_destructive() {
        // recovery/set reads the active key, recovery/restore swaps it — both
        // must be denied to an unauthenticated remote peer even with auth off.
        for p in ["/api/config/recovery/set", "/api/config/recovery/restore"] {
            assert!(
                !auth_allows(&Method::POST, p, false, true, false, false),
                "{p} must deny remote+no-token"
            );
            assert!(
                auth_allows(&Method::POST, p, false, true, true, false),
                "{p} allows local"
            );
            assert!(
                auth_allows(&Method::POST, p, false, true, false, true),
                "{p} allows valid token"
            );
        }
    }

    #[test]
    fn every_delete_is_gated_even_when_auth_off() {
        // Passe D — the VERB is the criterion: a LAN peer on an auth-off bind
        // must not delete projects/discussions/workflows/… whatever the path.
        for p in [
            "/api/projects/p1",
            "/api/discussions/d1",
            "/api/workflow-runs/r1",
            "/api/anything/new",
        ] {
            assert!(
                !auth_allows(&Method::DELETE, p, false, true, false, false),
                "{p} DELETE must deny remote"
            );
            assert!(
                auth_allows(&Method::DELETE, p, false, true, true, false),
                "{p} DELETE allows local"
            );
            assert!(
                auth_allows(&Method::DELETE, p, false, true, false, true),
                "{p} DELETE allows token"
            );
        }
    }

    #[test]
    fn destructive_posts_inventory_is_gated() {
        // Passe D — system mutations + purges reachable by POST.
        for p in [
            "/api/audit-runs/cleanup",
            "/api/api-call-logs/purge",
            "/api/debug/logs/clear",
            "/api/agents/uninstall",
            "/api/rtk/deactivate",
            "/api/orchestration/provider-quotas/Codex/rearm",
            "/api/maintenance/redact-discussion",
            "/api/mcps/custom/srv-1/cleanup-orphan-env",
            "/api/projects/p1/context-audit/baseline",
            "/api/projects/p1/audit-attestation",
        ] {
            assert!(
                !auth_allows(&Method::POST, p, false, true, false, false),
                "{p} must deny remote+no-token"
            );
            assert!(
                auth_allows(&Method::POST, p, false, true, true, false),
                "{p} allows local"
            );
        }
    }

    /// KT-2333 — with auth off, a token-less remote peer can neither change a
    /// plugin nor read the host CLI files; loopback, the Docker gateway and a
    /// token holder still can. Reads, probes and previews stay open.
    #[test]
    fn plugin_writes_are_gated_even_when_auth_off() {
        for (method, p) in [
            (Method::POST, "/api/mcps/configs"),
            (Method::PATCH, "/api/mcps/configs/{id}"),
            (Method::DELETE, "/api/mcps/configs/{id}"),
            (Method::PATCH, "/api/mcps/configs/{id}/projects"),
            (Method::POST, "/api/mcps/configs/{id}/reveal"),
            // Only a route pattern opens a probe, never a raw path's suffix,
            // so a later `{id}/{action}` route with `action=probe` stays gated.
            (Method::POST, "/api/mcps/configs/{id}/{action}"),
            (Method::POST, "/api/mcps/configs/c1/probe"),
            (Method::POST, "/api/mcps/refresh"),
            (Method::POST, "/api/mcps/bundles/import"),
            (Method::POST, "/api/mcps/bundles/export"),
            (Method::POST, "/api/mcps/custom/import-file"),
            (Method::PUT, "/api/mcps/custom/srv-1"),
            (Method::PUT, "/api/mcps/servers/srv-1/access-policy"),
            (Method::PUT, "/api/mcps/context/p1/github"),
            (Method::POST, "/api/mcps/host-discovery/adopt"),
            (Method::GET, "/api/mcps/host-discovery"),
            (Method::HEAD, "/api/mcps/host-discovery"),
            (Method::POST, "/api/projects/bootstrap"),
        ] {
            assert!(
                !auth_allows(&method, p, false, true, false, false),
                "{method} {p} must deny remote+no-token even with auth off"
            );
            assert!(auth_allows(&method, p, false, true, true, false));
            assert!(auth_allows(&method, p, false, true, false, true));
        }
        // The Docker UI reaches nginx from the bridge gateway: local behind a
        // loopback publish only, never from the LAN (KT-2332). The header is
        // believed only from nginx's private address, never from an unknown peer.
        use crate::core::net_expose::caller_is_local;
        let nginx = "172.18.0.2".parse().ok();
        assert!(caller_is_local(true, true, Some("172.18.0.1"), nginx));
        assert!(!caller_is_local(true, true, Some("172.18.0.1"), None));
        assert!(!caller_is_local(true, false, Some("192.168.1.20"), nginx));
        assert!(!caller_is_local(
            false,
            true,
            None,
            "172.18.0.1".parse().ok()
        ));
        for (method, p) in [
            (Method::GET, "/api/mcps"),
            (Method::GET, "/api/mcps/registry/missing-runtimes"),
            (Method::GET, "/api/mcps/context/p1/github"),
            (Method::POST, "/api/mcps/configs/{id}/probe"),
            (Method::POST, "/api/mcps/configs/{id}/check-token"),
            (Method::POST, "/api/mcps/test-all"),
            (Method::POST, "/api/mcps/check-tokens"),
            (Method::POST, "/api/mcps/bundles/preview"),
            (Method::POST, "/api/mcps/bundles/import-preview"),
            (Method::OPTIONS, "/api/mcps/configs"),
            (Method::OPTIONS, "/api/mcps/host-discovery"),
            (Method::GET, "/api/projects"),
        ] {
            assert!(
                auth_allows(&method, p, false, true, false, false),
                "{method} {p}"
            );
        }
    }

    #[test]
    fn permission_posts_are_gated_but_their_reads_stay_open() {
        for p in ["/api/config/embed-origins", "/api/pages/import"] {
            assert!(
                !auth_allows(&Method::POST, p, false, true, false, false),
                "{p} must deny remote+no-token even with auth off"
            );
            assert!(auth_allows(&Method::POST, p, false, true, true, false));
            assert!(auth_allows(&Method::POST, p, false, true, false, true));
        }
        assert!(auth_allows(
            &Method::GET,
            "/api/config/embed-origins",
            false,
            true,
            false,
            false
        ));
        assert!(auth_allows(
            &Method::POST,
            "/api/pages/import/preview",
            false,
            true,
            false,
            false
        ));
    }

    #[test]
    fn non_destructive_keeps_historical_behaviour() {
        // auth off → open (GET and ordinary POST alike).
        assert!(auth_allows(&Method::GET, NORMAL, false, true, false, false));
        assert!(auth_allows(
            &Method::POST,
            NORMAL,
            false,
            true,
            false,
            false
        ));
        // auth on, no token configured → open (first-run/back-compat).
        assert!(auth_allows(&Method::GET, NORMAL, true, false, false, false));
        // auth on, token configured, remote & no token → denied.
        assert!(!auth_allows(&Method::GET, NORMAL, true, true, false, false));
        // auth on, local trusted → open.
        assert!(auth_allows(&Method::GET, NORMAL, true, true, true, false));
        // auth on, valid token → open.
        assert!(auth_allows(&Method::GET, NORMAL, true, true, false, true));
    }

    // The localhost bypass relies on `net_expose::caller_is_local` (its table
    // is tested there). A regression = a remote IP bypasses auth: pin it here.
    fn local(in_docker: bool, loopback_publish: bool, real_ip: Option<&str>, socket: &str) -> bool {
        crate::core::net_expose::caller_is_local(
            in_docker,
            loopback_publish,
            real_ip,
            Some(socket.parse().unwrap()),
        )
    }

    #[test]
    fn tailscale_lan_and_public_are_not_local() {
        for peer in [
            "100.64.0.1",
            "192.168.1.10",
            "10.0.0.5",
            "172.18.0.1",
            "8.8.8.8",
        ] {
            assert!(!local(false, true, None, peer), "{peer} natively");
            assert!(
                !local(true, false, Some(peer), "172.18.0.3"),
                "{peer} behind a LAN publish"
            );
        }
        for peer in ["100.64.0.1", "8.8.8.8", "localhost", "not-an-ip", ""] {
            assert!(
                !local(true, true, Some(peer), "172.18.0.3"),
                "{peer} behind a loopback publish"
            );
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod startup_config_tests {
    use super::*;
    use chrono_tz::Tz;
    use serial_test::serial;

    /// Points the config dir at a fresh directory, returning the previous one.
    fn fresh_config_dir(name: &str) -> Option<std::ffi::OsString> {
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        let base = previous
            .clone()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("startup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);
        previous
    }

    fn restore(previous: Option<std::ffi::OsString>) {
        // Back to UTC, the zone every other test of this binary assumes.
        crate::core::timezone::apply_with(None, Tz::UTC);
        match previous {
            Some(dir) => crate::core::child_env::set_var("KRONN_DATA_DIR", dir),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    fn preview_zone() -> String {
        let req = crate::api::workflows::CronPreviewRequest {
            schedule: "0 7 * * *".into(),
            timezone: None,
        };
        crate::api::workflows::cron_preview_at(
            &req,
            crate::core::timezone::current(),
            chrono::Utc::now(),
        )
        .unwrap()
        .timezone
    }

    // Etc/* aliases render like UTC, so a concurrent test never sees a shift.
    #[tokio::test]
    #[serial]
    async fn startup_applies_the_configured_zone_before_any_tick() {
        let previous = fresh_config_dir("explicit");
        let mut cfg = crate::core::config::default_config();
        cfg.server.timezone = Some("Etc/UTC".into());
        crate::core::config::save(&cfg).await.unwrap();
        crate::core::timezone::apply_with(None, Tz::UTC);

        // The real startup arms the global mode: own it while it does.
        let _mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let loaded = load_startup_config().await.unwrap();
        let (zone, preview) = (crate::core::timezone::current(), preview_zone());
        restore(previous);
        assert_eq!(loaded.server.timezone.as_deref(), Some("Etc/UTC"));
        assert_eq!(zone, Tz::Etc__UTC);
        assert_eq!(preview, "Etc/UTC");
    }

    #[tokio::test]
    #[serial]
    async fn startup_without_a_saved_zone_applies_the_machine_zone() {
        let previous = fresh_config_dir("empty");
        crate::core::timezone::apply_with(None, Tz::UTC);

        let loaded = load_startup_config_with(|| Tz::Etc__UCT, |_| {})
            .await
            .unwrap();
        let (zone, preview) = (crate::core::timezone::current(), preview_zone());
        restore(previous);
        assert_eq!(loaded.server.timezone, None);
        assert_eq!(zone, Tz::Etc__UCT);
        assert_eq!(preview, "Etc/UCT");
    }

    #[tokio::test]
    #[serial]
    async fn startup_arms_the_saved_anti_hallucination_mode() {
        let previous = fresh_config_dir("antihalluc");
        let mut cfg = crate::core::config::default_config();
        cfg.server.anti_hallucination_mode = "enforce".into();
        crate::core::config::save(&cfg).await.unwrap();

        let mut armed = None;
        let loaded = load_startup_config_with(|| Tz::UTC, |mode| armed = Some(mode.to_string()))
            .await
            .unwrap();
        restore(previous);
        assert_eq!(loaded.server.anti_hallucination_mode, "enforce");
        assert_eq!(armed.as_deref(), Some("enforce"));
    }

    /// The desktop never ran the standalone boot's publication: after a restart
    /// the saved "agents read ~/.claude" value was lost until the next save.
    #[tokio::test]
    #[serial]
    #[serial_test::serial(agent_user_config)]
    async fn startup_publishes_the_saved_personal_settings_switch_for_both_binaries() {
        let previous = fresh_config_dir("agent-user-config");
        let mut cfg = crate::core::config::default_config();
        cfg.workers.agents_read_user_config = false;
        crate::core::config::save(&cfg).await.unwrap();
        // A fresh process starts with the default: the save above published
        // the value, so put the default back before the boot under test.
        crate::core::agent_user_config::set_global(true);

        let loaded = load_startup_config_with(|| Tz::UTC, |_| {}).await.unwrap();
        let published = crate::core::agent_user_config::global_reads();
        crate::core::agent_user_config::set_global(true);
        restore(previous);
        assert!(!loaded.workers.agents_read_user_config);
        assert!(!published, "the boot must publish the saved global value");
    }

    #[test]
    fn no_entry_point_publishes_the_personal_settings_switch_alone() {
        let root = std::path::Path::new(crate::BACKEND_DIR).join("..");
        for entry in ["backend/src/main.rs", "desktop/src-tauri/src/main.rs"] {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            assert!(
                !source.contains("agent_user_config::set_global"),
                "{entry} publishes the switch itself: it belongs to the shared startup"
            );
        }
    }

    /// `serial(key)` only waits for tests with the same key: a test that writes the
    /// process-wide personal-settings switch must carry `agent_user_config`, or it
    /// runs beside another one under `cargo test` and reads the other's value. The same
    /// goes for reading it. A test that holds a project's value must also take the lane
    /// snapshot's test guard: a rebuild by a snapshot owner replaces every project value.
    #[test]
    fn every_test_that_writes_the_personal_settings_switch_shares_one_serial_key() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let writes = [
            "set_global(",
            "UserConfigValues",
            "step_arguments(",
            "pipeline_arguments(",
            "global_reads(",
        ];
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(crate::BACKEND_DIR).join("src"),
            &mut files,
        );
        let (mut seen, mut bare, mut unguarded) = (0, Vec::new(), Vec::new());
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let sets_project_values = file.ends_with("core/agent_user_config.rs")
                || source.lines().any(|line| {
                    line.trim_start()
                        .starts_with("use crate::core::agent_user_config::")
                        && line.contains("set_project")
                });
            let lines: Vec<&str> = source.lines().collect();
            for (at, line) in lines.iter().enumerate() {
                let code = line.trim_start();
                if !(code.starts_with("fn ") || code.starts_with("async fn "))
                    || code.contains("shares_one_serial_key")
                {
                    continue;
                }
                let attributes: String = lines[..at]
                    .iter()
                    .rev()
                    .take_while(|above| above.trim_start().starts_with("#["))
                    .copied()
                    .collect();
                let close = format!("{}}}", &line[..line.len() - code.len()]);
                let end = lines[at..]
                    .iter()
                    .position(|l| *l == close)
                    .map_or(lines.len(), |n| at + n);
                let body = lines[at..end]
                    .join("\n")
                    .replace("task_worker_lane_settings::set_global(", "");
                let is_test = attributes.contains("#[test]") || attributes.contains("::test]");
                if is_test && writes.iter().any(|write| body.contains(write)) {
                    seen += 1;
                    if !attributes.contains("agent_user_config") {
                        bare.push(format!("{}:{}", file.display(), at + 1));
                    }
                }
                if is_test
                    && sets_project_values
                    && body.contains("set_project(")
                    && !body.contains("test_guard::")
                {
                    unguarded.push(format!("{}:{}", file.display(), at + 1));
                }
            }
        }
        assert!(
            seen >= 8,
            "the scan found {seen} writers: it no longer reads the tests"
        );
        assert!(
            bare.is_empty(),
            "no `agent_user_config` serial key on: {bare:#?}"
        );
        assert!(
            unguarded.is_empty(),
            "a project's personal-settings value is held without the lane snapshot's \
             `test_guard` (a rebuild would wipe it): {unguarded:#?}"
        );
    }

    #[test]
    fn the_public_startup_arms_the_real_mode_flag_and_no_entry_point_does_it_alone() {
        let root = std::path::Path::new(crate::BACKEND_DIR).join("..");
        let lib = std::fs::read_to_string(root.join("backend/src/lib.rs")).unwrap();
        assert!(
            lib.contains("crate::core::anti_halluc::set_mode,\n    )\n    .await"),
            "load_startup_config must arm the real anti-hallucination flag"
        );
        for entry in ["backend/src/main.rs", "desktop/src-tauri/src/main.rs"] {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            assert!(
                !source.contains("anti_halluc::set_mode"),
                "{entry} arms the mode itself: it belongs to the shared startup"
            );
        }
    }

    #[test]
    fn every_entry_point_loads_its_config_through_the_shared_startup() {
        let root = std::path::Path::new(crate::BACKEND_DIR).join("..");
        for entry in ["backend/src/main.rs", "desktop/src-tauri/src/main.rs"] {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            assert!(
                source.contains("kronn::load_startup_config().await"),
                "{entry} must load its config through kronn::load_startup_config"
            );
            assert!(
                !source.contains("config::load().await"),
                "{entry} loads its config directly and skips the timezone"
            );
        }
    }

    /// KT-2369 — the peer requests' replay guard starts in both binaries, before
    /// they serve: a proof made before this process started is refused.
    #[test]
    fn every_entry_point_starts_the_peer_replay_guard_before_it_serves() {
        let root = std::path::Path::new(crate::BACKEND_DIR).join("..");
        for entry in ["backend/src/main.rs", "desktop/src-tauri/src/main.rs"] {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            let guard = source
                .find("kronn::core::peer_links::start_accepting_requests();")
                .unwrap_or_else(|| panic!("{entry} never starts the peer replay guard"));
            let serve = source
                .find("axum::serve(")
                .unwrap_or_else(|| panic!("{entry} serves no router"));
            assert!(
                guard < serve,
                "{entry} serves before the replay guard starts"
            );
        }
    }

    #[test]
    fn every_entry_point_arms_the_project_docs_locations() {
        let root = std::path::Path::new(crate::BACKEND_DIR).join("..");
        for entry in ["backend/src/main.rs", "desktop/src-tauri/src/main.rs"] {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            assert!(
                source.contains("kronn::arm_docs_locations(&database).await?"),
                "{entry} must arm the AI doc folder overrides at startup"
            );
        }
    }

    #[tokio::test]
    async fn arming_reads_the_saved_overrides_from_the_database() {
        let repo = tempfile::tempdir().unwrap();
        let path = repo.path().join("p").to_string_lossy().into_owned();
        std::fs::create_dir_all(&path).unwrap();
        let database = Arc::new(Database::open_in_memory().unwrap());
        let insert = path.clone();
        database
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at, docs_dir) \
                     VALUES ('p-arm', 'p', ?1, '2026-01-01', '2026-01-01', '.ai')",
                    [&insert],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        arm_docs_locations(&database).await.unwrap();
        let resolved = crate::core::docs_location::docs_dir(std::path::Path::new(&path));
        crate::core::docs_location::set_project_override(&path, None);
        assert_eq!(resolved, std::path::Path::new(&path).join(".ai"));
    }
}

// Tests of lower modules that need this layer.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(test)]
    mod api__audit__run__docs_writer_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__live_page_actions__trust_api_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__live_pages__dataset_api_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__mcps__tests;
    #[cfg(test)]
    mod api__projects__crud__lane_registry_wiring_test;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__projects__docker__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__resource_refs__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__setup__default_docs_dir_tests;
    #[cfg(test)]
    mod api__setup__lane_snapshot_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__setup__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__setup__workers_config_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__trust__trust_gate_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__workflows__readiness_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api_tests__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__audit_validation__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__credential_store__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__rtk_state__rtk_state_test;
    #[cfg(test)]
    mod core__strong_confirm__strong_confirm_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__usage__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__discussions_test__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__external_api_connections__tests;
    #[cfg(all(test, feature = "full-tests"))]
    pub(crate) mod db__live_page_action_trusts__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__live_page_actions__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__live_page_datasets__tests;
}

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
