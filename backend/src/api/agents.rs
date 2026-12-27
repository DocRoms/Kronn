use crate::agents;
use crate::models::*;
use crate::AppState;
use axum::{extract::State, Json};

pub(crate) async fn resync_mcp_configs_after_install(state: &AppState) {
    let secret = state.config.read().await.encryption_secret.clone();
    let Some(secret) = secret else {
        tracing::debug!("Skipping post-install MCP sync: no encryption secret configured");
        return;
    };
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            crate::core::mcp_scanner::sync_all_projects(conn, &secret);
            Ok(())
        })
        .await
    {
        tracing::warn!("Post-install MCP config sync failed: {error}");
    }
}

/// GET /api/agents
/// Detect all agents on the system, with enabled/disabled status from config.
/// Non-installed agents that are only runtime_available require a configured
/// API key (or env var) to be considered enabled — this prevents phantom agents
/// from appearing usable when they were never set up (fixes #6, #2, #10).
pub async fn detect(State(state): State<AppState>) -> Json<ApiResponse<Vec<AgentDetection>>> {
    let mut detected = agents::detect_all_cached(false).await;
    let config = state.config.read().await;
    agents::apply_configured_status(&mut detected, &config);
    Json(ApiResponse::ok(detected))
}

/// POST /api/agents/version-check
/// Explicitly rechecks official release sources. The shared cache deduplicates
/// concurrent requests and preserves a prior valid release on failure.
pub(crate) async fn version_check(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<AgentDetection>>> {
    crate::core::versions::refresh_now().await;
    // The agent sweep embeds the release snapshot, so discard its independent
    // process cache after a completed explicit release check.
    agents::invalidate_detect_cache();
    let mut detected = agents::detect_all_cached(false).await;
    let config = state.config.read().await;
    agents::apply_configured_status(&mut detected, &config);
    Json(ApiResponse::ok(detected))
}

/// KT-2332 — what an install checks first: an agent with nothing to
/// install, then a missing prerequisite, is refused before the strong
/// confirmation is asked, so no code is spent on an install that cannot run.
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub(crate) async fn install_gate(
    state: &AppState,
    strong: &crate::api::strong_confirm::Strong,
    agent_type: &AgentType,
    available: impl Fn(&str) -> bool + Send + 'static,
) -> Result<(), axum::response::Response> {
    use axum::response::IntoResponse;
    if agents::install_command(agent_type).is_none() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::Validation,
                "this agent has nothing to install: it is reached over the network or set up as a connection",
            )),
        )
            .into_response());
    }
    // The PATH lookup reads the file system: off the async worker.
    let agent = agent_type.clone();
    let missing = tokio::task::spawn_blocking(move || {
        agents::missing_install_prerequisite(&agent, available)
    })
    .await
    .map_err(|error| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            )),
        )
            .into_response()
    })?;
    if let Some(missing) = missing {
        let params = std::collections::BTreeMap::from([
            ("program".to_owned(), missing.program.to_owned()),
            ("url".to_owned(), missing.url.to_owned()),
        ]);
        return Err((
            axum::http::StatusCode::CONFLICT,
            Json(
                ApiResponse::<()>::err_coded(
                    ApiErrorCode::AgentPrerequisiteMissing,
                    missing.sentence(),
                )
                .with_error_params(params),
            ),
        )
            .into_response());
    }
    strong.require(state).await
}

/// POST /api/agents/install
/// Install a specific agent, and auto-enable it in config
pub async fn install(
    State(state): State<AppState>,
    strong: crate::api::strong_confirm::Strong,
    Json(agent_type): Json<AgentType>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(refused) =
        install_gate(&state, &strong, &agent_type, agents::check_prerequisite).await
    {
        return refused;
    }
    install_checked(state, agent_type).await.into_response()
}

async fn install_checked(state: AppState, agent_type: AgentType) -> Json<ApiResponse<String>> {
    match agents::install_agent(&agent_type).await {
        Ok(output) => {
            // Auto-enable after install: remove from disabled_agents if present
            {
                let mut config = state.config.write().await;
                config.disabled_agents.retain(|a| a != &agent_type);
                if let Err(e) = crate::core::config::save(&config).await {
                    tracing::error!("Failed to save config after agent install: {e}");
                }
            }
            // The detection cache is now stale — the agent just appeared.
            agents::invalidate_detect_cache();
            // Agent-specific config files may not exist yet when the agent was
            // installed after Kronn's startup sync (notably Vibe's
            // project-local .vibe/config.toml). Make the new CLI immediately
            // usable instead of waiting for a backend restart or MCP edit.
            resync_mcp_configs_after_install(&state).await;
            Json(ApiResponse::ok(output))
        }
        Err(error) => Json(install_failed(&error)),
    }
}

/// The installer ran and failed: the screen words the code, and shows what the
/// installer said under « Details ».
fn install_failed(error: &anyhow::Error) -> ApiResponse<String> {
    ApiResponse::err_coded(ApiErrorCode::AgentInstallFailed, error.to_string())
}

/// POST /api/agents/uninstall
/// Uninstall a specific agent, and auto-disable it in config so that
/// runtime_available (npx/uvx fallback) doesn't keep it appearing as usable.
/// For host-managed agents (installed on host, detected via KRONN_HOST_BIN),
/// we can't uninstall from inside Docker — just disable them instead.
pub async fn uninstall(
    State(state): State<AppState>,
    Json(agent_type): Json<AgentType>,
) -> Json<ApiResponse<String>> {
    // Check if the agent is host-managed (binary found in KRONN_HOST_BIN)
    let is_host_managed = {
        let detected = agents::detect_all_cached(false).await;
        detected
            .iter()
            .find(|a| a.agent_type == agent_type)
            .map(|a| a.host_managed)
            .unwrap_or(false)
    };

    let result = if is_host_managed {
        // Can't uninstall from Docker — just disable instead
        tracing::info!(
            "Agent {:?} is host-managed, disabling instead of uninstalling",
            agent_type
        );
        Ok("Agent is installed on the host system — disabled in Kronn (uninstall manually on host if needed)".to_string())
    } else {
        agents::uninstall_agent(&agent_type).await
    };

    // The detection cache is now stale regardless of outcome (the agent is
    // gone or being disabled) — re-probe on the next status call.
    agents::invalidate_detect_cache();
    match result {
        Ok(output) => {
            // Auto-disable after uninstall so runtime_available doesn't keep it "usable"
            let mut config = state.config.write().await;
            if !config.disabled_agents.contains(&agent_type) {
                config.disabled_agents.push(agent_type);
                if let Err(e) = crate::core::config::save(&config).await {
                    tracing::error!("Failed to save config after agent uninstall: {e}");
                }
            }
            Json(ApiResponse::ok(output))
        }
        Err(e) => {
            // Even if uninstall command failed, disable the agent to match user intent
            let mut config = state.config.write().await;
            if !config.disabled_agents.contains(&agent_type) {
                config.disabled_agents.push(agent_type);
                if let Err(e) = crate::core::config::save(&config).await {
                    tracing::error!("Failed to save config after failed agent uninstall: {e}");
                }
            }
            tracing::warn!("Uninstall command failed (agent disabled anyway): {}", e);
            Json(ApiResponse::ok(format!(
                "Uninstall failed but agent disabled: {}",
                e
            )))
        }
    }
}

/// POST /api/agents/toggle
/// Enable or disable an agent (without uninstalling)
pub async fn toggle(
    State(state): State<AppState>,
    Json(agent_type): Json<AgentType>,
) -> Json<ApiResponse<bool>> {
    let mut config = state.config.write().await;
    let was_disabled = config.disabled_agents.contains(&agent_type);
    if was_disabled {
        config.disabled_agents.retain(|a| a != &agent_type);
    } else {
        config.disabled_agents.push(agent_type);
    }
    let enabled = was_disabled; // toggled: if was disabled, now enabled
    match crate::core::config::save(&config).await {
        Ok(_) => {
            if enabled {
                // An agent back in play may answer where a paused run waits (KT-1657).
                crate::workflows::quota_wait::request_recheck();
            }
            Json(ApiResponse::ok(enabled))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::AgentToggle,
            format!("Failed to save: {}", e),
        )),
    }
}

/// POST /api/agents/readiness
/// Pre-launch readiness of the selected agents for one project (KT-1107):
/// model-free, bounded, cached. Not on the bridge-token list: it spawns
/// agents, so only the operator may call it.
pub async fn readiness(
    State(state): State<AppState>,
    Json(request): Json<AgentReadinessRequest>,
) -> Json<ApiResponse<Vec<AgentReadiness>>> {
    let project_path = match request.project_id.clone() {
        None => String::new(),
        Some(id) => {
            let project = state
                .db
                .with_conn(move |conn| crate::db::projects::get_project(conn, &id))
                .await;
            match project {
                Ok(Some(project)) => project.path,
                Ok(None) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::ProjectMissing,
                        "Project not found",
                    ))
                }
                Err(error) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::ProjectReadFailed,
                        format!("{error}"),
                    ))
                }
            }
        }
    };
    let mut detections = agents::detect_all_cached(false).await;
    let (tokens, agents_config) = {
        let config = state.config.read().await;
        agents::apply_configured_status(&mut detections, &config);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(
            &serde_json::to_string(&config.agents).unwrap_or_default(),
            &mut hasher,
        );
        (config.tokens.clone(), std::hash::Hasher::finish(&hasher))
    };
    // A forced check is the operator's "I signed in again": quota-paused runs
    // ask their provider on the next engine pass (KT-1657).
    if request.force {
        crate::workflows::quota_wait::request_recheck();
        // KT-1518 — and the agents asked about are tried again, not held back.
        let asked = request.agents.clone();
        if let Err(error) = state
            .db
            .with_conn(move |conn| {
                for agent in &asked {
                    crate::core::agent_fallback::clear_cooldown(conn, agent)?;
                }
                Ok(())
            })
            .await
        {
            tracing::warn!("agent cooldowns could not be cleared: {error}");
        }
    }
    let context = agents::readiness::ProbeContext {
        project_id: request.project_id,
        project_path,
        detections,
        tokens,
        agents_config,
        bounds: agents::runner::AcpProbeBounds::LAUNCH,
        login_timeout: agents::readiness::LOGIN_STATUS_TIMEOUT,
        force: request.force,
    };
    Json(ApiResponse::ok(
        agents::readiness::check_agents(&context, &request.agents).await,
    ))
}

#[derive(Debug, serde::Deserialize)]
pub struct ReachabilityTarget {
    pub agent_type: AgentType,
    #[serde(default)]
    pub connection_id: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ReachabilityRequest {
    pub targets: Vec<ReachabilityTarget>,
}

#[derive(Debug, serde::Serialize)]
pub struct TargetReachability {
    pub agent_type: AgentType,
    pub connection_id: Option<String>,
    /// `None` for a target without an address Kronn probes (CLI agents).
    pub connectivity: Option<WorkerConnectivity>,
}

/// More targets than a composer can name are not probed.
const MAX_REACHABILITY_TARGETS: usize = 16;

/// POST /api/agents/reachability
/// Transport state of the HTTP agents a draft names (KT-1154), from the KT-697
/// probe and its 30 s cache: unauthenticated, bounded, no model called.
pub async fn reachability(
    State(state): State<AppState>,
    Json(request): Json<ReachabilityRequest>,
) -> Json<ApiResponse<Vec<TargetReachability>>> {
    use crate::core::endpoint_reachability::{DEFAULT_BUDGET, SHARED};
    let endpoints =
        crate::models::setup::HttpEndpoints::from_agents(&state.config.read().await.agents);
    let checks = request
        .targets
        .into_iter()
        .take(MAX_REACHABILITY_TARGETS)
        .map(|target| {
            let state = state.clone();
            let endpoints = &endpoints;
            async move {
                let external = match target.connection_id.clone() {
                    Some(id) => state
                        .db
                        .with_read_conn(move |conn| {
                            crate::db::external_api_connections::get(conn, &id)
                        })
                        .await
                        .ok()
                        .flatten()
                        .and_then(|connection| connection.endpoint),
                    None => None,
                };
                let endpoint = agents::runner::is_http_chat_agent(&target.agent_type)
                    .then(|| {
                        crate::api::discussions::start_refusal::launch_endpoint(
                            &target.agent_type,
                            external.as_deref(),
                            endpoints,
                        )
                    })
                    .flatten();
                let connectivity = match endpoint {
                    Some(endpoint) => Some(crate::api::orchestration::connection_connectivity(
                        Some(&SHARED.observe(&endpoint, DEFAULT_BUDGET).await),
                        chrono::Utc::now(),
                    )),
                    None => None,
                };
                TargetReachability {
                    agent_type: target.agent_type,
                    connection_id: target.connection_id,
                    connectivity,
                }
            }
        });
    Json(ApiResponse::ok(futures::future::join_all(checks).await))
}

#[cfg(test)]
mod install_tests {
    #[test]
    fn a_failed_installer_answers_with_a_code_and_what_it_said() {
        let error = anyhow::anyhow!("Installation failed: npm ERR! code EACCES");
        let answer = serde_json::to_value(super::install_failed(&error)).unwrap();
        assert_eq!(answer["success"], false);
        assert_eq!(answer["error_code"], "agent_install_failed");
        assert_eq!(answer["error"], "Installation failed: npm ERR! code EACCES");
    }
}
