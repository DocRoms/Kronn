use crate::agents;
use crate::core::{config, scanner};
use crate::models::*;
use crate::AppState;
use axum::{
    body::Body,
    extract::{Multipart, Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;

/// Resolve default scan paths (best candidate for the wizard).
/// In Docker: KRONN_HOST_HOME.
/// On Windows native: first WSL user home (most repos live there) or Windows home.
/// On Linux/macOS: user home.
fn default_scan_path() -> Option<String> {
    // Docker: mounted host home
    if let Ok(host_home) = crate::core::child_env::var("KRONN_HOST_HOME") {
        return Some(host_home);
    }

    // On Windows: prefer WSL home over Windows home (most dev repos are in WSL)
    #[cfg(target_os = "windows")]
    {
        for distro_path in &["\\\\wsl.localhost", "\\\\wsl$"] {
            let wsl_root = std::path::Path::new(distro_path);
            if let Ok(entries) = std::fs::read_dir(wsl_root) {
                for entry in entries.flatten() {
                    let home = entry.path().join("home");
                    if let Ok(users) = std::fs::read_dir(&home) {
                        for user in users.flatten() {
                            if user.path().is_dir() {
                                return Some(user.path().to_string_lossy().to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback: native user home
    directories::UserDirs::new().map(|d| d.home_dir().to_string_lossy().to_string())
}

/// GET /api/setup/status
/// Returns current setup state with auto-detected repos.
/// Fast path: once the wizard's last step completed setup, skip the expensive
/// filesystem scan.
pub async fn get_status(State(state): State<AppState>) -> Json<ApiResponse<SetupStatus>> {
    let is_first = config::is_first_run().await.unwrap_or(true);

    let config = state.config.read().await;
    let scan_paths_set = !config.scan.paths.is_empty();
    // KT-2331 — a scan path saved mid-wizard must not end setup: the wizard
    // still waits for the repositories under it.
    let completed = !is_first && config.setup_completed.unwrap_or(true);

    // Fast path: setup already completed — skip expensive scan & agent detection.
    // This makes the wizard→dashboard transition instant on Windows/WSL.
    if completed {
        // Light agent detection: reuse cached results or run in background.
        // For the status check we only need to know if at least one is installed,
        // so we still detect but the scan is skipped entirely.
        drop(config);
        // Cached: the boot hits this on every dashboard load and the frontend
        // blocks on it — an uncached sweep spawns `<binary> --version` per
        // agent and froze the app under concurrent-agent load.
        let mut agents_detected = agents::detect_all_cached(false).await;
        let config = state.config.read().await;
        agents::apply_configured_status(&mut agents_detected, &config);
        return Json(ApiResponse::ok(SetupStatus {
            is_first_run: false,
            current_step: SetupStep::Complete,
            agents_detected,
            scan_paths_set,
            repos_detected: vec![], // Skip scan — projects page will load them
            default_scan_path: default_scan_path(),
            scan_paths_explored: config.scan.paths.clone(),
            config_set_aside: config::config_dir()
                .ok()
                .and_then(|d| config::set_aside_notice(&d)),
        }));
    }

    // Full path: setup not completed yet.
    // Run agent detection and repo scan IN PARALLEL to halve the wait time.
    let mut scan_paths: Vec<String> = if scan_paths_set {
        config.scan.paths.clone()
    } else {
        default_scan_path().into_iter().collect()
    };
    // On Windows: always include WSL home directories
    for wsl_home in crate::api::projects::discover_wsl_homes() {
        if !scan_paths.contains(&wsl_home) {
            scan_paths.push(wsl_home);
        }
    }
    let scan_ignore = config.scan.ignore.clone();
    let scan_depth = config.scan.scan_depth;
    drop(config);

    let has_wsl_paths = scan_paths
        .iter()
        .any(|p| p.starts_with(r"\\wsl.localhost\") || p.starts_with(r"\\wsl$\"));
    let scan_timeout = if has_wsl_paths { 15 } else { 5 };

    // Parallel: detect agents + scan repos simultaneously
    let (mut agents_detected, repos_result) = tokio::join!(
        agents::detect_all_cached(false),
        tokio::time::timeout(
            std::time::Duration::from_secs(scan_timeout),
            scanner::scan_paths_with_depth(&scan_paths, &scan_ignore, scan_depth),
        )
    );
    let config = state.config.read().await;
    agents::apply_configured_status(&mut agents_detected, &config);
    drop(config);

    let repos_detected = repos_result
        .unwrap_or_else(|_| {
            tracing::warn!(
                "Repo scan timed out after {}s — returning empty list",
                scan_timeout
            );
            Ok(vec![])
        })
        .unwrap_or_default();

    let current_step = if agents_detected.iter().all(|a| !a.installed) {
        SetupStep::Agents
    } else if repos_detected.is_empty() && !scan_paths_set {
        SetupStep::ScanPaths
    } else {
        // Complete only once the wizard's last step says so (fast path above).
        SetupStep::Detection
    };

    Json(ApiResponse::ok(SetupStatus {
        is_first_run: is_first,
        current_step,
        agents_detected,
        scan_paths_set,
        repos_detected,
        default_scan_path: default_scan_path(),
        scan_paths_explored: scan_paths,
        config_set_aside: config::config_dir()
            .ok()
            .and_then(|d| config::set_aside_notice(&d)),
    }))
}

/// GET /api/config/scan-paths
/// Returns the configured scan paths
pub(crate) async fn get_scan_paths(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<String>>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.scan.paths.clone()))
}

/// GET /api/config/scan-ignore
/// Returns the configured scan ignore patterns
pub(crate) async fn get_scan_ignore(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<String>>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.scan.ignore.clone()))
}

/// POST /api/config/scan-ignore
/// Set scan ignore patterns
pub(crate) async fn set_scan_ignore(
    State(state): State<AppState>,
    Json(patterns): Json<Vec<String>>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    config.scan.ignore = patterns;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// POST /api/setup/scan-paths
/// Set repository scan paths
pub(crate) async fn set_scan_paths(
    State(state): State<AppState>,
    Json(req): Json<SetScanPathsRequest>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    config.scan.paths = req.paths;

    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// POST /api/setup/complete
/// Mark setup as complete: the wizard's last step, and only it (KT-2331).
pub async fn complete(State(state): State<AppState>) -> Json<ApiResponse<()>> {
    // Changed on a copy, adopted only once saved.
    let mut live = state.config.write().await;
    let mut config = live.clone();
    config.setup_completed = Some(true);
    match config::save(&config).await {
        Ok(_) => {
            *live = config;
            Json(ApiResponse::ok(()))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupComplete,
            format!("Failed to finalize: {}", e),
        )),
    }
}

/// GET /api/config/tokens
/// Returns all API keys (masked) grouped by provider
pub(crate) async fn get_tokens(
    State(state): State<AppState>,
) -> Json<ApiResponse<ApiKeysResponse>> {
    let config = state.config.read().await;
    let keys = config
        .tokens
        .keys
        .iter()
        .map(|k| ApiKeyDisplay {
            id: k.id.clone(),
            name: k.name.clone(),
            provider: k.provider.clone(),
            masked_value: mask_token(&k.value),
            active: k.active,
        })
        .collect();
    Json(ApiResponse::ok(ApiKeysResponse {
        keys,
        disabled_overrides: config.tokens.disabled_overrides.clone(),
    }))
}

/// POST /api/config/api-keys
/// Create or update an API key
pub(crate) async fn save_api_key(
    State(state): State<AppState>,
    Json(req): Json<SaveApiKeyRequest>,
) -> Json<ApiResponse<ApiKeyDisplay>> {
    // Changed on a copy, adopted only once saved: a failed save leaves the
    // live config as stored.
    let mut live = state.config.write().await;
    let mut config = live.clone();

    if req.value.is_empty() || req.value.contains('*') {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupKeyValue,
            "Invalid key value",
        ));
    }
    if let Err(locked) = crate::core::credential_store::refuse_credential_change() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ConnectionLocked,
            locked,
        ));
    }

    let key = if let Some(ref id) = req.id {
        // Update existing
        if let Some(k) = config.tokens.keys.iter_mut().find(|k| &k.id == id) {
            k.name = req.name.clone();
            k.value = req.value.clone();
            k.clone()
        } else {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupKeyMissing,
                "Key not found",
            ));
        }
    } else {
        // Create new
        let is_first = !config
            .tokens
            .keys
            .iter()
            .any(|k| k.provider == req.provider);
        let new_key = ApiKey {
            id: uuid::Uuid::new_v4().to_string(),
            name: req.name,
            provider: req.provider,
            value: req.value,
            active: is_first, // First key for this provider is auto-activated
        };
        config.tokens.keys.push(new_key.clone());
        new_key
    };

    match config::save(&config).await {
        Ok(_) => {
            *live = config;
            // A new or changed key may lift a provider quota (KT-1657).
            crate::workflows::quota_wait::request_recheck();
            // KT-1518 — and no agent stays on cooldown for the old account.
            let _ = state
                .db
                .with_conn(crate::core::agent_fallback::clear_all_cooldowns)
                .await;
            Json(ApiResponse::ok(ApiKeyDisplay {
                id: key.id,
                name: key.name,
                provider: key.provider,
                masked_value: mask_token(&key.value),
                active: key.active,
            }))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// DELETE /api/config/api-keys/:id
/// Delete an API key
pub(crate) async fn delete_api_key(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    // Changed on a copy, adopted only once saved: a failed save leaves the
    // live config as stored.
    let mut live = state.config.write().await;
    let mut config = live.clone();

    let idx = config.tokens.keys.iter().position(|k| k.id == id);
    if let Some(i) = idx {
        let removed = config.tokens.keys.remove(i);
        // If the deleted key was active, activate the next key for this provider
        if removed.active {
            if let Some(next) = config
                .tokens
                .keys
                .iter_mut()
                .find(|k| k.provider == removed.provider)
            {
                next.active = true;
            }
        }
        match config::save(&config).await {
            Ok(_) => {
                *live = config;
                Json(ApiResponse::ok(()))
            }
            Err(e) => Json(ApiResponse::err_coded(
                ApiErrorCode::SetupSave,
                format!("Failed to save: {}", e),
            )),
        }
    } else {
        Json(ApiResponse::err_coded(
            ApiErrorCode::SetupKeyMissing,
            "Key not found",
        ))
    }
}

/// POST /api/config/api-keys/:id/activate
/// Set this key as the active one for its provider
pub(crate) async fn activate_api_key(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    // Changed on a copy, adopted only once saved: a failed save leaves the
    // live config as stored.
    let mut live = state.config.write().await;
    let mut config = live.clone();

    let provider = config
        .tokens
        .keys
        .iter()
        .find(|k| k.id == id)
        .map(|k| k.provider.clone());

    if let Some(provider) = provider {
        for k in config.tokens.keys.iter_mut() {
            if k.provider == provider {
                k.active = k.id == id;
            }
        }
        match config::save(&config).await {
            Ok(_) => {
                *live = config;
                // Another account may not be out of quota (KT-1657).
                crate::workflows::quota_wait::request_recheck();
                let _ = state
                    .db
                    .with_conn(crate::core::agent_fallback::clear_all_cooldowns)
                    .await;
                Json(ApiResponse::ok(()))
            }
            Err(e) => Json(ApiResponse::err_coded(
                ApiErrorCode::SetupSave,
                format!("Failed to save: {}", e),
            )),
        }
    } else {
        Json(ApiResponse::err_coded(
            ApiErrorCode::SetupKeyMissing,
            "Key not found",
        ))
    }
}

/// POST /api/config/toggle-token-override
/// Toggle whether a provider's API key override is active.
/// When disabling, also removes the key from agent auth files.
/// When re-enabling, writes the key back.
pub(crate) async fn toggle_token_override(
    State(state): State<AppState>,
    Json(provider): Json<String>,
) -> (StatusCode, Json<ApiResponse<bool>>) {
    if matches!(provider.as_str(), "openai" | "google") {
        if let Some(refused) = refuse_home_credential_write() {
            return refused;
        }
    }
    let mut config = state.config.write().await;
    let disabled = &mut config.tokens.disabled_overrides;
    let is_now_enabled = if disabled.contains(&provider) {
        disabled.retain(|d| d != &provider);
        true
    } else {
        disabled.push(provider.clone());
        false
    };

    // Sync agent auth files: write key if enabled, remove if disabled
    let synced = match provider.as_str() {
        "openai" => sync_codex_auth(if is_now_enabled {
            config.tokens.active_key_for("openai")
        } else {
            None
        }),
        "google" => crate::core::key_discovery::write_gemini_key(if is_now_enabled {
            config.tokens.active_key_for("google")
        } else {
            None
        }),
        _ => Ok(()),
    };
    if let Err(e) = synced {
        tracing::warn!("{e}");
    }

    match config::save(&config).await {
        Ok(_) => (StatusCode::OK, Json(ApiResponse::ok(is_now_enabled))),
        Err(e) => (
            StatusCode::OK,
            Json(ApiResponse::err_coded(
                ApiErrorCode::SetupSave,
                format!("Failed to save: {}", e),
            )),
        ),
    }
}

/// GET /api/config/language
pub(crate) async fn get_language(State(state): State<AppState>) -> Json<ApiResponse<String>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.language.clone()))
}

/// POST /api/config/language
pub(crate) async fn save_language(
    State(state): State<AppState>,
    Json(lang): Json<String>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    config.language = lang;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/ui-language
///
/// UI locale of the React frontend (FR/EN/ES/ZH). Returned by the frontend at
/// mount to survive Tauri WebView2 localStorage wipes (app update, profile
/// rotation on Windows) — localStorage remains the fast-path write so the
/// UI doesn't flash on navigation.
pub(crate) async fn get_ui_language(State(state): State<AppState>) -> Json<ApiResponse<String>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.ui_language.clone()))
}

/// POST /api/config/ui-language
pub(crate) async fn save_ui_language(
    State(state): State<AppState>,
    Json(lang): Json<String>,
) -> Json<ApiResponse<()>> {
    // Validate — refuse random strings to avoid poisoning the config. We
    // accept only the locales the frontend actually ships.
    if !matches!(lang.as_str(), "fr" | "en" | "es" | "zh") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupLocale,
            format!("Invalid ui_language '{}'. Expected fr|en|es|zh.", lang),
        ));
    }
    let mut config = state.config.write().await;
    config.ui_language = lang;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/stt-model
pub(crate) async fn get_stt_model(
    State(state): State<AppState>,
) -> Json<ApiResponse<Option<String>>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.stt_model.clone()))
}

/// POST /api/config/stt-model
pub(crate) async fn save_stt_model(
    State(state): State<AppState>,
    Json(model_id): Json<String>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    config.stt_model = if model_id.is_empty() {
        None
    } else {
        Some(model_id)
    };
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/tts-voices — returns the whole map so the frontend can
/// render the correct voice on whatever language it currently displays.
pub(crate) async fn get_tts_voices(
    State(state): State<AppState>,
) -> Json<ApiResponse<std::collections::HashMap<String, String>>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.tts_voices.clone()))
}

#[derive(Debug, serde::Deserialize)]
pub struct TtsVoiceRequest {
    pub lang: String,
    pub voice_id: String,
}

/// GET /api/config/global-context
///
/// Global knowledge base injected into all discussions. Markdown content
/// that provides glossary, company conventions, tech stack overview, etc.
/// Supplements project-level `ai/` context — this one applies even when
/// the discussion has no project attached.
pub(crate) async fn get_global_context(State(state): State<AppState>) -> Json<ApiResponse<String>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(
        config.server.global_context.clone().unwrap_or_default(),
    ))
}

/// GET /api/config/global-context-mode
pub(crate) async fn get_global_context_mode(
    State(state): State<AppState>,
) -> Json<ApiResponse<String>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.server.global_context_mode.clone()))
}

/// POST /api/config/global-context-mode
pub(crate) async fn save_global_context_mode(
    State(state): State<AppState>,
    Json(mode): Json<String>,
) -> Json<ApiResponse<()>> {
    if !matches!(mode.as_str(), "always" | "no_project" | "never") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupContextMode,
            format!("Invalid mode '{}'. Expected always|no_project|never.", mode),
        ));
    }
    let mut config = state.config.write().await;
    config.server.global_context_mode = mode;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/anti-hallucination-mode
pub(crate) async fn get_anti_hallucination_mode(
    State(state): State<AppState>,
) -> Json<ApiResponse<String>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(
        config.server.anti_hallucination_mode.clone(),
    ))
}

/// POST /api/config/anti-hallucination-mode
pub(crate) async fn save_anti_hallucination_mode(
    State(state): State<AppState>,
    Json(mode): Json<String>,
) -> Json<ApiResponse<()>> {
    if !crate::core::anti_halluc::is_valid_mode(&mode) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupCheckMode,
            format!("Invalid mode '{}'. Expected off|warn|enforce.", mode),
        ));
    }
    let mut config = state.config.write().await;
    config.server.anti_hallucination_mode = mode.clone();
    match config::save(&config).await {
        Ok(_) => {
            // Keep the process-global flag in sync so the change takes effect
            // immediately on the next agent spawn (no restart needed).
            crate::core::anti_halluc::set_mode(&mode);
            Json(ApiResponse::ok(()))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/continual-learning-enabled — 0.10.0 master toggle (default OFF/beta).
pub(crate) async fn get_continual_learning_enabled(
    State(state): State<AppState>,
) -> Json<ApiResponse<bool>> {
    Json(ApiResponse::ok(
        state.config.read().await.server.continual_learning_enabled,
    ))
}

/// POST /api/config/continual-learning-enabled — flip the master toggle.
/// Per-project doc-wiring (`learnings` section) is synced separately via
/// `POST /api/projects/{id}/learnings/sync` (on audit / per project).
pub(crate) async fn save_continual_learning_enabled(
    State(state): State<AppState>,
    Json(enabled): Json<bool>,
) -> Json<ApiResponse<()>> {
    {
        let mut config = state.config.write().await;
        config.server.continual_learning_enabled = enabled;
        if let Err(e) = config::save(&config).await {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupSave,
                format!("Failed to save: {}", e),
            ));
        }
    }
    // Doc-wiring: flipping the toggle syncs every project's `docs/AGENTS.md`
    // `learnings` pointer section (inject when ON / remove when OFF). Without
    // this, ON would write project learnings that agents never load (the pointer
    // wouldn't exist). Best-effort per project — a failure on one doesn't block.
    let projects = state
        .db
        .with_conn(crate::db::projects::list_projects)
        .await
        .unwrap_or_default();
    let mut synced = 0usize;
    for p in &projects {
        // A repository Kronn sees only read-only is left as it is.
        if crate::core::scanner::outside_rw_perimeter(&p.path) {
            continue;
        }
        match crate::core::learning_doc::sync(
            &crate::core::scanner::resolve_host_path(&p.path),
            enabled,
        ) {
            Ok(crate::core::learning_doc::LearningDocOutcome::Inserted)
            | Ok(crate::core::learning_doc::LearningDocOutcome::Removed) => synced += 1,
            Ok(_) => {}
            Err(e) => tracing::warn!(
                target: "continual_learning",
                "doc-wiring sync failed for project {}: {e}", p.id
            ),
        }
    }
    tracing::info!(target: "continual_learning", "toggle={enabled} → doc-wiring synced {synced} project(s)");
    Json(ApiResponse::ok(()))
}

/// GET /api/conventions/agents-md-format-v1
///
/// Returns the Phase 2 spec embedded in the binary (`include_str!`) as
/// `text/markdown`. Linked from Settings → Sourcing & Anti-hallucination so
/// users see the convention this installation actually implements (the GitHub
/// `main` copy may have moved on).
pub(crate) async fn get_agents_md_spec_v1() -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
        crate::core::anti_halluc::SPEC_AGENTS_MD_V1,
    )
        .into_response()
}

/// POST /api/config/global-context
pub(crate) async fn save_global_context(
    State(state): State<AppState>,
    Json(content): Json<String>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    config.server.global_context = if content.trim().is_empty() {
        None
    } else {
        Some(content)
    };
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// POST /api/config/tts-voice — update a single `(lang, voice_id)` mapping.
pub(crate) async fn save_tts_voice(
    State(state): State<AppState>,
    Json(req): Json<TtsVoiceRequest>,
) -> Json<ApiResponse<()>> {
    if req.lang.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupVoice,
            "lang is required",
        ));
    }
    let mut config = state.config.write().await;
    if req.voice_id.is_empty() {
        config.tts_voices.remove(&req.lang);
    } else {
        config.tts_voices.insert(req.lang, req.voice_id);
    }
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/scan-depth
pub(crate) async fn get_scan_depth(State(state): State<AppState>) -> Json<ApiResponse<usize>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.scan.scan_depth))
}

/// POST /api/config/scan-depth
pub(crate) async fn set_scan_depth(
    State(state): State<AppState>,
    Json(depth): Json<usize>,
) -> Json<ApiResponse<usize>> {
    let clamped = depth.clamp(2, 10);
    let mut config = state.config.write().await;
    config.scan.scan_depth = clamped;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(clamped)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// GET /api/config/default-docs-dir — the default AI doc folder (KT-263).
pub(crate) async fn get_default_docs_dir(
    State(state): State<AppState>,
) -> Json<ApiResponse<Option<String>>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.scan.default_docs_dir.clone()))
}

/// POST /api/config/default-docs-dir — `null` or blank clears it. Anything
/// absolute or with `..` is a 400: the folder is resolved under every project.
pub(crate) async fn save_default_docs_dir(
    State(state): State<AppState>,
    Json(value): Json<Option<String>>,
) -> Response {
    let normalized = match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => None,
        Some(raw) => match crate::core::docs_location::normalize_relative(raw) {
            Ok(rel) => Some(rel),
            Err(reason) => {
                // KT-2335 — the code and the folder, for the interface to word.
                let response = match crate::core::docs_location::input_problem(raw) {
                    Some(problem) => {
                        ApiResponse::<Option<String>>::err_coded(problem.code(), reason)
                            .with_error_params(problem.params(raw))
                    }
                    None => {
                        ApiResponse::<Option<String>>::err_coded(ApiErrorCode::Validation, reason)
                    }
                };
                return (StatusCode::BAD_REQUEST, Json(response)).into_response();
            }
        },
    };
    let mut config = state.config.write().await;
    let previous = config.scan.default_docs_dir.clone();
    config.scan.default_docs_dir = normalized.clone();
    if let Err(e) = config::save(&config).await {
        config.scan.default_docs_dir = previous;
        return Json(ApiResponse::<Option<String>>::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {e}"),
        ))
        .into_response();
    }
    Json(ApiResponse::ok(normalized)).into_response()
}

/// GET /api/config/workers — the task-worker policy (KT-1345).
pub(crate) async fn get_workers_config(
    State(state): State<AppState>,
) -> Json<ApiResponse<WorkersConfig>> {
    let mut workers = state.config.read().await.workers.clone();
    // The form sends this value back as read: a hand-edited one above the bound
    // would make every save a 400, so it is read as the value that applies.
    workers.rate_limit_wait_max_min = workers.effective_rate_limit_wait_max_min();
    workers.pull_request_ci_poll_min = workers.effective_pull_request_ci_poll_min();
    Json(ApiResponse::ok(workers))
}

/// GET /api/config/workers/first-build-env-secs — KT-1742: the host's
/// `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS` (positive seconds), or null. It only
/// fills an unset first-build bound; Settings > Workers shows it under the field.
pub(crate) async fn get_first_build_env_secs() -> Json<ApiResponse<Option<u64>>> {
    Json(ApiResponse::ok(
        crate::core::task_worker_lane_warm::WarmStartSettings::first_build_timeout_env_secs(),
    ))
}

/// POST /api/config/workers — the default review-round limit every launch
/// path starts from: an integer ≥ 1, or unlimited. Anything else is a 400 and
/// leaves the saved value alone.
pub(crate) async fn save_workers_config(
    State(state): State<AppState>,
    Json(mut value): Json<WorkersConfig>,
) -> Response {
    // KT-1750 — stored trimmed, an emptied field as unset; KT-2335: a refused
    // identity carries its code for the interface.
    match value.commit.clone().normalized() {
        Ok(commit) => value.commit = commit,
        Err(problem) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiResponse::<WorkersConfig>::err_coded(
                    problem.code(),
                    format!("commit: {problem}"),
                )),
            )
                .into_response();
        }
    }
    // KT-1742 — a blank first-build command or compiler entry is none.
    value.lane_warm = value.lane_warm.normalized();
    if let Err(reason) = value.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::<WorkersConfig>::err_coded(
                ApiErrorCode::Validation,
                reason,
            )),
        )
            .into_response();
    }
    let mut config = state.config.write().await;
    let previous = std::mem::replace(&mut config.workers, value.clone());
    if let Err(e) = config::save(&config).await {
        config.workers = previous;
        return Json(ApiResponse::<WorkersConfig>::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {e}"),
        ))
        .into_response();
    }
    crate::core::build_queue::configure(value.max_concurrent_builds);
    Json(ApiResponse::ok(value)).into_response()
}

/// GET /api/config/agent-access
pub(crate) async fn get_agent_access(
    State(state): State<AppState>,
) -> Json<ApiResponse<AgentsConfig>> {
    let mut agents = state.config.read().await.agents.clone();
    derive_switches_from_levels(&state, &mut agents).await;
    Json(ApiResponse::ok(agents))
}

/// KT-2103 — the old switch of Claude Code and Codex reads the level a launch
/// would run under at the instance (a human exception included): Accès complet
/// is on. A level unreadable leaves the stored switch.
async fn derive_switches_from_levels(state: &AppState, agents: &mut AgentsConfig) {
    for agent in [AgentType::ClaudeCode, AgentType::Codex] {
        let (probe, stored) = (agent.clone(), agents.full_access_for(&agent));
        let found = state
            .db
            .with_read_conn(move |conn| {
                crate::core::access_launch::level_for(
                    conn,
                    &crate::db::trust::TrustOrigin::default(),
                    &probe,
                    stored,
                )
            })
            .await;
        if let Ok((level, _, _)) = found {
            let _ = agents.set_full_access(&agent, level == crate::models::TrustLevel::Full);
        }
    }
}

/// GET /api/config/agent-access/effective
pub(crate) async fn get_agent_access_effective(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<AgentEffectiveAccess>>> {
    let mut agents = state.config.read().await.agents.clone();
    derive_switches_from_levels(&state, &mut agents).await;
    let in_container = crate::core::env::is_docker();
    let rows = [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::GeminiCli,
        AgentType::CopilotCli,
        AgentType::OpenCode,
        AgentType::Kiro,
        AgentType::Vibe,
    ]
    .into_iter()
    .map(|agent| {
        let (full_access, reason) = agents.effective_full_access(&agent, in_container);
        AgentEffectiveAccess {
            agent,
            full_access,
            reason: reason.map(str::to_string),
        }
    })
    .collect();
    Json(ApiResponse::ok(rows))
}

/// POST /api/config/agent-access
/// Toggle full_access for an agent. Turning it on, or any call on the bridge
/// channel, asks the strong confirmation of the trust routes (KT-2103).
pub(crate) async fn set_agent_access(
    State(state): State<AppState>,
    confirm: crate::api::trust::Confirm,
    Json(req): Json<SetAgentAccessRequest>,
) -> (axum::http::StatusCode, Json<ApiResponse<()>>) {
    let ok = axum::http::StatusCode::OK;
    // Validated on a copy: nothing is written for an agent the switch refuses.
    let mut agents = state.config.read().await.agents.clone();
    if let Err(message) = agents.set_full_access(&req.agent, req.full_access) {
        return (
            ok,
            Json(ApiResponse::err_coded(ApiErrorCode::SetupAccess, message)),
        );
    }
    // Turning it on is what the screen's dialog confirms: the server asks for
    // that confirmation too, with or without an authenticator (decision 7).
    if req.full_access && !req.acknowledged_risks {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(ApiResponse::err_coded(
                ApiErrorCode::RaiseConfirmationRequired,
                "turning full access on needs acknowledged_risks: true — the screen's confirmation"
                    .to_owned(),
            )),
        );
    }
    let mut gated = None;
    if req.full_access || confirm.is_bridge() {
        match crate::api::trust::require_switch_proof(&state, &confirm, &req.agent).await {
            Ok(token) => gated = Some(token),
            Err(refusal) => return refusal,
        }
    }
    // Off: the switch launches read goes off first, then the rows and the stops,
    // so no launch starts unconfined in between. On: the rows first, so a failure
    // there leaves config.toml as it was. No config lock is held while stopping.
    if !req.full_access {
        let saved = save_agent_switch(&state, &req).await;
        return switch_off_after_save(&state, &req.agent, saved).await;
    }
    if let Err(e) = crate::api::trust::apply_legacy_switch(&state, &req.agent, true, gated).await {
        let message = format!("The access level was not saved, the switch is unchanged: {e}");
        return (
            ok,
            Json(ApiResponse::err_coded(
                ApiErrorCode::SetupAccessUnchanged,
                message,
            )),
        );
    }
    if let Err(message) = save_agent_switch(&state, &req).await {
        return (
            ok,
            Json(ApiResponse::err_coded(
                ApiErrorCode::SetupAccessSave,
                message,
            )),
        );
    }
    (ok, Json(ApiResponse::ok(())))
}

/// The switch goes off: its rows and the stops apply even when config.toml could
/// not be saved, since the switch read in memory is already off (F2).
async fn switch_off_after_save(
    state: &AppState,
    agent: &crate::models::AgentType,
    saved: Result<(), String>,
) -> (axum::http::StatusCode, Json<ApiResponse<()>>) {
    let ok = axum::http::StatusCode::OK;
    // Turning it off never lifts an agent: it needs no gate.
    let applied = crate::api::trust::apply_legacy_switch(state, agent, false, None).await;
    match (saved, applied) {
        (Ok(()), Ok(())) => (ok, Json(ApiResponse::ok(()))),
        (Err(message), Ok(())) => (
            ok,
            Json(ApiResponse::err_coded(ApiErrorCode::SetupSwitchOff, format!(
                "The switch is off and every running turn was stopped, but config.toml was not saved: {message}"
            ))),
        ),
        (_, Err(e)) => (
            ok,
            Json(ApiResponse::err_coded(ApiErrorCode::SetupLevelOff, format!(
                "The switch is off and every running turn was stopped, but the access level was not saved: turn it off again: {e}"
            ))),
        ),
    }
}

async fn save_agent_switch(state: &AppState, req: &SetAgentAccessRequest) -> Result<(), String> {
    let mut config = state.config.write().await;
    config.agents.set_full_access(&req.agent, req.full_access)?;
    config::save(&config)
        .await
        .map_err(|e| format!("Failed to save: {e}"))
}

/// POST /api/config/agent-concurrency
/// How many runs of this agent may execute at once. `None` restores the family
/// default. The dispatcher reads it at admission, so a change applies to the
/// next job claimed — no restart.
pub(crate) async fn set_agent_concurrency(
    State(state): State<AppState>,
    Json(req): Json<SetAgentConcurrencyRequest>,
) -> Json<ApiResponse<()>> {
    // 0 would mean "never run this agent", which is what disabling it is for.
    let concurrency = req.concurrency.map(|value| value.max(1));
    let mut config = state.config.write().await;
    let agent = match req.agent {
        AgentType::ClaudeCode => &mut config.agents.claude_code,
        AgentType::Codex => &mut config.agents.codex,
        AgentType::OpenCode => &mut config.agents.open_code,
        AgentType::GeminiCli => &mut config.agents.gemini_cli,
        AgentType::Kiro => &mut config.agents.kiro,
        AgentType::Vibe => &mut config.agents.vibe,
        AgentType::CopilotCli => &mut config.agents.copilot_cli,
        AgentType::Ollama => &mut config.agents.ollama,
        AgentType::LiteLlm => &mut config.agents.lite_llm,
        AgentType::Nvidia => &mut config.agents.nvidia,
        AgentType::Custom => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupConcurrency,
                "Custom agents do not have a configurable concurrency",
            ))
        }
    };
    agent.concurrency = concurrency;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {error}"),
        )),
    }
}

fn normalize_mention_color(color: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(color) = color.map(str::trim).filter(|color| !color.is_empty()) else {
        return Ok(None);
    };
    if color.len() != 7
        || !color.starts_with('#')
        || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Mention color must use the #RRGGBB format");
    }
    Ok(Some(color.to_ascii_lowercase()))
}

/// POST /api/config/agent-tools
/// Set (or clear) the operator switch for the Kronn tool executor on one HTTP
/// agent (KT-1600). CLI agents bring their own tools and have no such switch;
/// a named `Custom` connection carries its own setting on the connection, and
/// so do LiteLLM and NVIDIA since KT-1687: their agent slot follows the switch
/// of the provider's default connection (`sync_runtime_config`).
pub async fn set_agent_tools(
    State(state): State<AppState>,
    Json(req): Json<SetAgentToolsRequest>,
) -> Json<ApiResponse<()>> {
    let mut config = state.config.write().await;
    let agent = match req.agent {
        AgentType::Ollama => &mut config.agents.ollama,
        AgentType::LiteLlm | AgentType::Nvidia | AgentType::Custom => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupConnectionTools,
                "Set the tools option on the external API connection itself",
            ))
        }
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupTools,
                "Only HTTP agents have a tool executor switch",
            ))
        }
    };
    agent.tools_enabled = req.enabled;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {error}"),
        )),
    }
}

/// POST /api/config/agent-mention-color
/// Set (or reset) the color used by the UI for a canonical agent mention.
pub(crate) async fn set_agent_mention_color(
    State(state): State<AppState>,
    Json(req): Json<SetAgentMentionColorRequest>,
) -> Json<ApiResponse<()>> {
    let color = match normalize_mention_color(req.color.as_deref()) {
        Ok(color) => color,
        Err(message) => return Json(ApiResponse::err_coded(ApiErrorCode::SetupColor, message)),
    };
    let mut config = state.config.write().await;
    let agent = match req.agent {
        AgentType::ClaudeCode => &mut config.agents.claude_code,
        AgentType::Codex => &mut config.agents.codex,
        AgentType::OpenCode => &mut config.agents.open_code,
        AgentType::GeminiCli => &mut config.agents.gemini_cli,
        AgentType::Kiro => &mut config.agents.kiro,
        AgentType::Vibe => &mut config.agents.vibe,
        AgentType::CopilotCli => &mut config.agents.copilot_cli,
        AgentType::Ollama => &mut config.agents.ollama,
        AgentType::LiteLlm => &mut config.agents.lite_llm,
        AgentType::Nvidia => &mut config.agents.nvidia,
        AgentType::Custom => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupCustomColor,
                "Custom agents do not have a configurable mention color",
            ))
        }
    };
    agent.mention_color = color;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {error}"),
        )),
    }
}

/// GET /api/config/model-tiers
pub(crate) async fn get_model_tiers(
    State(state): State<AppState>,
) -> Json<ApiResponse<ModelTiersConfig>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(config.agents.model_tiers.clone()))
}

/// POST /api/config/model-tiers
pub(crate) async fn set_model_tiers(
    State(state): State<AppState>,
    Json(req): Json<ModelTiersConfig>,
) -> Json<ApiResponse<()>> {
    if let Err(error) = crate::models::setup::check_model_tiers(&req) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupTiers,
            format!("Model tiers: {error}"),
        ));
    }
    let mut config = state.config.write().await;
    config.agents.model_tiers = req;
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// One tier of one agent. `model: null` goes back to the built-in model.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelTierChange {
    agent: AgentType,
    tier: crate::models::ModelTier,
    model: Option<String>,
}

/// PATCH /api/config/model-tiers — change one tier and leave every other one
/// alone, where the POST above replaces them all.
pub(crate) async fn change_model_tier(
    State(state): State<AppState>,
    Json(change): Json<ModelTierChange>,
) -> Json<ApiResponse<ModelTiersConfig>> {
    let refused = |refusal: String| {
        Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            refusal,
        ))
    };
    let model = match change.model.as_deref() {
        None => None,
        Some(model) => {
            match crate::api::agent_run::offered_model(&state, &change.agent, None, model).await {
                Ok(model) => Some(model),
                Err(refusal) => return refused(refusal),
            }
        }
    };
    let mut config = state.config.write().await;
    let mut tiers = config.agents.model_tiers.clone();
    let agent = match change.agent {
        AgentType::ClaudeCode => &mut tiers.claude_code,
        AgentType::Codex => &mut tiers.codex,
        AgentType::OpenCode => &mut tiers.open_code,
        AgentType::GeminiCli => &mut tiers.gemini_cli,
        AgentType::Kiro => &mut tiers.kiro,
        AgentType::Vibe => &mut tiers.vibe,
        AgentType::CopilotCli => &mut tiers.copilot_cli,
        AgentType::Ollama => &mut tiers.ollama,
        AgentType::LiteLlm => &mut tiers.lite_llm,
        AgentType::Nvidia => &mut tiers.nvidia,
        AgentType::Custom => {
            return refused("a named connection keeps its models in its own settings".into())
        }
    };
    *match change.tier {
        crate::models::ModelTier::Economy => &mut agent.economy,
        crate::models::ModelTier::Default => &mut agent.default,
        crate::models::ModelTier::Reasoning => &mut agent.reasoning,
    } = model;
    let before = std::mem::replace(&mut config.agents.model_tiers, tiers.clone());
    match config::save(&config).await {
        Ok(_) => Json(ApiResponse::ok(tiers)),
        Err(error) => {
            config.agents.model_tiers = before;
            Json(ApiResponse::err_coded(
                crate::models::ApiErrorCode::Internal,
                format!("Failed to save: {error}"),
            ))
        }
    }
}

/// GET /api/config/server
pub(crate) async fn get_server_config(
    State(state): State<AppState>,
) -> Json<ApiResponse<ServerConfigPublic>> {
    let config = state.config.read().await;
    Json(ApiResponse::ok(ServerConfigPublic {
        host: config.server.host.clone(),
        port: config.server.listening_port(),
        domain: config.server.domain.clone(),
        max_concurrent_agents: config.server.max_concurrent_agents,
        agent_stall_timeout_min: config.server.agent_stall_timeout_min,
        agent_global_timeout_min: config.server.agent_global_timeout_min,
        local_agent_global_timeout_min: config.server.local_agent_global_timeout_min,
        auth_enabled: config.server.auth_enabled && config.server.auth_token.is_some(),
        pseudo: config.server.pseudo.clone(),
        avatar_email: config.server.avatar_email.clone(),
        bio: config.server.bio.clone(),
        debug_mode: config.server.debug_mode,
        discussion_notes_enabled: config.server.discussion_notes_enabled,
        default_model_tier: config.server.default_model_tier,
        default_summary_strategy: config.server.default_summary_strategy,
        citation_line_numbers: config.server.citation_line_numbers,
        agent_handoffs_enabled: config.server.agent_handoffs_enabled,
        agent_handoff_paid_limit: config.server.agent_handoff_paid_limit.min(5),
        agent_handoff_paid_unlimited: config.server.agent_handoff_paid_unlimited,
        agent_handoff_blocked_agents: config.server.agent_handoff_blocked_agents.clone(),
        discussion_weight: config.server.discussion_weight,
        execution_variable_retention_days: config.server.execution_variable_retention_days,
        run_payload_retention_days: config.server.run_payload_retention_days,
        run_payload_keep_last_runs: config.server.run_payload_keep_last_runs,
        run_payload_scheduled_days: config.server.run_payload_scheduled_days,
        workflow_revisions_kept: config.server.workflow_revisions_kept,
        run_step_output_max_kib: config.server.run_step_output_max_kib,
        disk_launch_min_free_gib: config.server.disk_launch_min_free_gib,
        disk_sweep_idle_hours: config.server.disk_sweep_idle_hours,
        disk_stalled_build_days: config.server.disk_stalled_build_days,
        disk_worktree_warn_count: config.server.disk_worktree_warn_count,
        disk_worktree_warn_gib: config.server.disk_worktree_warn_gib,
        p2p_enabled: config.server.p2p_enabled,
        frontend_origins: config.server.frontend_origins.clone(),
        lane_seeds_copy_enabled: config.server.lane_seeds_copy_enabled,
        lane_seeds_adopt_suggested: config.server.lane_seeds_adopt_suggested,
        lane_seeds_strong_confirm: config.server.lane_seeds_strong_confirm,
        strong_code_valid_secs: config.server.strong_code_valid_secs,
        timezone: config.server.timezone.clone(),
        timezone_effective: crate::core::timezone::current().name().to_string(),
        timezone_detected: crate::core::timezone::detect_machine_timezone()
            .name()
            .to_string(),
    }))
}

/// POST /api/config/server
pub(crate) async fn set_server_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateServerConfigRequest>,
) -> Json<ApiResponse<()>> {
    // Validated before any mutation: this handler applies fields one by one,
    // so refusing late would leave the earlier ones already written.
    if let Some(weight) = req.discussion_weight {
        if let Err(e) = weight.with_thresholds(weight.amber_bytes, weight.red_bytes) {
            return Json(ApiResponse::err_coded(ApiErrorCode::SetupThresholds, e));
        }
    }

    let frontend_origins = match req.frontend_origins.as_deref().map(normalize_origin_list) {
        Some(Err(invalid)) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupOrigin,
                format!("Invalid frontend origin: {invalid} (expected scheme://host[:port])"),
            ))
        }
        Some(Ok(list)) => Some(list),
        None => None,
    };

    // `Some(None)` clears the setting; an unknown zone is refused.
    let timezone = match req.timezone.as_deref().map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(name) => match crate::core::timezone::parse(name) {
            Ok(tz) => Some(Some(tz.name().to_string())),
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::SetupTimezone, e)),
        },
    };

    // KT-2152 — with no authenticator nobody proved who asks: a duration set
    // now would apply to the codes of a later enrolment.
    let code_valid_secs = req.strong_code_valid_secs;
    if code_valid_secs.is_some_and(|secs| secs > crate::core::strong_window::MAX_VALID_SECS) {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            "a confirmation code stays valid for 900 seconds at most",
        ));
    }
    if code_valid_secs.is_some_and(|secs| secs > 0)
        && !matches!(crate::api::strong_confirm::is_enrolled().await, Ok(true))
    {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::NotEnrolled,
            "set up the authenticator before choosing how long its codes stay valid",
        ));
    }

    let mut config = state.config.write().await;
    if let Some(timezone) = timezone {
        crate::core::timezone::apply(timezone.as_deref());
        config.server.timezone = timezone;
    }
    if let Some(list) = frontend_origins {
        config.server.frontend_origins = list;
    }
    if let Some(enabled) = req.p2p_enabled {
        config.server.p2p_enabled = enabled;
        // Off waits for the federation work in progress; none starts after.
        state.p2p.set(enabled);
    }
    if let Some(enabled) = req.lane_seeds_copy_enabled {
        config.server.lane_seeds_copy_enabled = enabled;
    }
    if let Some(adopt) = req.lane_seeds_adopt_suggested {
        config.server.lane_seeds_adopt_suggested = adopt;
    }
    if let Some(ask) = req.lane_seeds_strong_confirm {
        config.server.lane_seeds_strong_confirm = ask;
    }
    if let Some(secs) = code_valid_secs {
        config.server.strong_code_valid_secs = secs;
        crate::core::strong_window::close_all();
    }
    if let Some(weight) = req.discussion_weight {
        config.server.discussion_weight = weight;
    }
    if let Some(days) = req.execution_variable_retention_days {
        config.server.execution_variable_retention_days = days;
    }
    if let Some(days) = req.run_payload_retention_days {
        config.server.run_payload_retention_days = days;
    }
    if let Some(runs) = req.run_payload_keep_last_runs {
        config.server.run_payload_keep_last_runs = runs;
    }
    if let Some(kept) = req.workflow_revisions_kept {
        config.server.workflow_revisions_kept = kept;
    }
    if let Some(days) = req.run_payload_scheduled_days {
        config.server.run_payload_scheduled_days = days;
    }
    if let Some(kib) = req.run_step_output_max_kib {
        config.server.run_step_output_max_kib = kib;
    }
    // KT-1318 - saved with the config, which republishes the live policy.
    if let Some(gib) = req.disk_launch_min_free_gib {
        config.server.disk_launch_min_free_gib = gib.min(100_000);
    }
    if let Some(hours) = req.disk_sweep_idle_hours {
        config.server.disk_sweep_idle_hours =
            hours.clamp(crate::core::disk_usage::MIN_SWEEP_IDLE_HOURS, 24 * 365);
    }
    if let Some(days) = req.disk_stalled_build_days {
        config.server.disk_stalled_build_days =
            days.clamp(crate::core::disk_usage::MIN_STALLED_BUILD_DAYS, 365);
    }
    if let Some(count) = req.disk_worktree_warn_count {
        config.server.disk_worktree_warn_count = count.min(100_000);
    }
    if let Some(gib) = req.disk_worktree_warn_gib {
        config.server.disk_worktree_warn_gib = gib.min(100_000);
    }
    if let Some(domain) = req.domain {
        config.server.domain = if domain.is_empty() {
            None
        } else {
            Some(domain)
        };
    }
    if let Some(max) = req.max_concurrent_agents {
        config.server.max_concurrent_agents = max.clamp(1, 20);
    }
    if let Some(timeout) = req.agent_stall_timeout_min {
        config.server.agent_stall_timeout_min = clamp_stall_timeout_min(timeout);
    }
    if let Some(timeout) = req.agent_global_timeout_min {
        config.server.agent_global_timeout_min =
            crate::models::clamp_agent_global_timeout_min(timeout);
    }
    if let Some(timeout) = req.local_agent_global_timeout_min {
        config.server.local_agent_global_timeout_min =
            crate::models::clamp_agent_global_timeout_min(timeout);
    }
    if let Some(pseudo) = req.pseudo {
        config.server.pseudo = if pseudo.is_empty() {
            None
        } else {
            Some(pseudo)
        };
    }
    if let Some(email) = req.avatar_email {
        config.server.avatar_email = if email.is_empty() { None } else { Some(email) };
    }
    if let Some(bio) = req.bio {
        config.server.bio = if bio.is_empty() { None } else { Some(bio) };
    }
    if let Some(debug_mode) = req.debug_mode {
        if debug_mode != config.server.debug_mode {
            config.server.debug_mode = debug_mode;
            // The tracing EnvFilter was fixed at startup; toggling this
            // flag only takes effect on the next process restart. Log
            // prominently so the user knows what to expect.
            tracing::warn!(
                "debug_mode changed to {} — restart the backend for the new log level to take effect",
                debug_mode
            );
        }
    }
    if let Some(enabled) = req.discussion_notes_enabled {
        config.server.discussion_notes_enabled = enabled;
    }
    // 0.8.6 phase 4 — default model tier. PATCH-semantic : only update
    // when explicitly passed (None keeps existing). No clamp / validation
    // beyond the enum's deserialise step ; ModelTier has only 3 variants
    // so an unknown value would already 422 at deserialize.
    if let Some(tier) = req.default_model_tier {
        config.server.default_model_tier = tier;
    }
    // 0.8.6 phase 4 — default summary strategy. Same PATCH semantic.
    if let Some(strategy) = req.default_summary_strategy {
        config.server.default_summary_strategy = strategy;
    }
    let previous_lines = config.server.citation_line_numbers;
    if let Some(enabled) = req.citation_line_numbers {
        config.server.citation_line_numbers = enabled;
    }
    if let Some(enabled) = req.agent_handoffs_enabled {
        config.server.agent_handoffs_enabled = enabled;
    }
    if let Some(limit) = req.agent_handoff_paid_limit {
        config.server.agent_handoff_paid_limit = limit.min(5);
    }
    if let Some(unlimited) = req.agent_handoff_paid_unlimited {
        config.server.agent_handoff_paid_unlimited = unlimited;
    }
    if let Some(blocked_agents) = req.agent_handoff_blocked_agents {
        config.server.agent_handoff_blocked_agents =
            blocked_agents
                .into_iter()
                .fold(Vec::new(), |mut unique, agent| {
                    if !unique.contains(&agent) {
                        unique.push(agent);
                    }
                    unique
                });
    }
    match config::save(&config).await {
        Ok(_) => {
            crate::core::anti_halluc::set_citation_lines(config.server.citation_line_numbers);
            Json(ApiResponse::ok(()))
        }
        Err(e) => {
            config.server.citation_line_numbers = previous_lines;
            Json(ApiResponse::err_coded(
                ApiErrorCode::SetupSave,
                format!("Failed to save: {}", e),
            ))
        }
    }
}

/// Canonical, deduplicated origins, or the first entry that is not one.
fn normalize_origin_list(entries: &[String]) -> Result<Vec<String>, String> {
    let mut list = Vec::new();
    for entry in entries.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        let origin = crate::api::ws::normalize_origin(entry)
            .ok_or_else(|| entry.chars().take(80).collect::<String>())?;
        if !list.contains(&origin) {
            list.push(origin);
        }
    }
    Ok(list)
}

// ── Network exposure ("Allow connections from other devices") ───────────────

/// State of the LAN/Tailscale exposure toggle.
#[derive(Clone, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct NetworkExposure {
    /// Reachable from other machines. Native: the configured host is a bind-all
    /// address. Docker: the host port publish (`KRONN_BIND`) is not loopback.
    pub exposed: bool,
    /// The host the next boot would bind differs from what the process bound
    /// at boot → a restart is needed for it to take effect. Never true in
    /// Docker, where the exposure is set by `KRONN_BIND` in the compose file,
    /// not by Settings.
    pub restart_required: bool,
    /// Running in a container: exposure is controlled by `KRONN_BIND`, so the
    /// Settings toggle has no effect and the UI explains `KRONN_BIND` instead.
    pub in_docker: bool,
    /// The `KRONN_BIND` value in force (Docker only), when set.
    pub kronn_bind: Option<String>,
    pub port: u16,
    /// Reachable addresses (LAN + Tailscale) a peer could use to reach us.
    pub reachable_ips: Vec<crate::core::tailscale::DetectedIp>,
    /// A network access token is in force: auth is on and a token exists.
    pub auth_token_set: bool,
    /// KT-1596 — a TLS-terminating proxy on this machine is declared (Settings
    /// or `KRONN_TLS_TERMINATED_BY_PROXY`): the only way, until Kronn serves
    /// TLS itself, to be exposed without plain HTTP.
    pub tls_terminated_by_proxy: bool,
    /// The declaration comes from the environment, so Settings cannot withdraw it.
    pub tls_declared_by_env: bool,
    /// The proxy's public `https://` origin, the address invites advertise.
    pub public_origin: Option<String>,
    /// The configuration, or `KRONN_HOST`, asks for exposure that nothing
    /// encrypts. The backend started (or will start) on loopback instead, and
    /// hands out no invite code; Settings says why.
    pub plain_http_blocked: bool,
    /// Only in the reply to a declaration: the network access token, handed over
    /// once because the loopback bypass is withdrawn from now on and the local
    /// UI must hold it before its next call. Never part of a GET.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issued_auth_token: Option<String>,
}
crate::debug_without_secrets!(NetworkExposure {
    exposed, restart_required, in_docker, kronn_bind, port, reachable_ips, auth_token_set,
    tls_terminated_by_proxy, tls_declared_by_env, public_origin, plain_http_blocked;
    masked: issued_auth_token
});

#[derive(Debug, serde::Deserialize)]
pub struct SetNetworkExposureRequest {
    pub exposed: bool,
    /// KT-1596 — declare (`true`) or withdraw (`false`) the TLS-terminating
    /// proxy. Absent leaves it as it is.
    #[serde(default)]
    pub tls_terminated_by_proxy: Option<bool>,
    /// The proxy's public `https://` origin. Absent leaves it, empty clears it.
    #[serde(default)]
    pub public_origin: Option<String>,
}

/// `(exposed, restart_required)` for the given runtime. In Docker the backend
/// always binds `0.0.0.0` inside the container, so `config.server.host` says
/// nothing: the real lever is `KRONN_BIND` and nothing here can need a restart.
/// Natively a restart is due when the host the next boot would bind (a declared
/// proxy and a plain-HTTP fallback both bind loopback) is not the one bound now.
fn exposure_state(
    is_docker: bool,
    kronn_bind: Option<&str>,
    config_host: &str,
    requested_host: &str,
    proxy_declared: bool,
) -> (bool, bool) {
    if is_docker {
        (
            crate::core::net_expose::lan_exposed(true, kronn_bind, config_host),
            false,
        )
    } else {
        // The next boot binds what `KRONN_HOST` (when set) or the config asks.
        let planned =
            crate::core::net_expose::boot_bind(requested_host, false, None, false, proxy_declared);
        (
            crate::core::net_expose::is_exposed_host(config_host),
            crate::core::net_expose::restart_required(&planned.bind_host),
        )
    }
}

/// The exposure state as the GET returns it.
async fn network_exposure_snapshot(state: &AppState) -> NetworkExposure {
    let (host, port, token_set, proxy_declared, declared_by_env, public_origin) = {
        let config = state.config.read().await;
        let declared = crate::core::net_expose::proxy_declared_for(&config.server);
        (
            config.server.host.clone(),
            config.server.listening_port(),
            auth_token_set(&config.server),
            declared,
            declared && !config.server.tls_terminated_by_proxy,
            crate::core::net_expose::public_origin_for(&config.server),
        )
    };
    let reachable_ips = crate::core::tailscale::detect_all_ips().await;
    let in_docker = crate::core::env::is_docker();
    let kronn_bind = in_docker
        .then(|| crate::core::child_env::var("KRONN_BIND").ok())
        .flatten()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    // What this boot is asked to bind, `KRONN_HOST` included: a loopback fallback
    // caused by the environment is as real as one caused by the config.
    let requested_host = crate::core::net_expose::resolve_bind_host(
        crate::core::child_env::var("KRONN_HOST").ok().as_deref(),
        in_docker,
        &host,
    );
    let (exposed, restart_required) = exposure_state(
        in_docker,
        kronn_bind.as_deref(),
        &host,
        &requested_host,
        proxy_declared,
    );
    NetworkExposure {
        exposed,
        restart_required,
        in_docker,
        kronn_bind,
        port,
        reachable_ips,
        auth_token_set: token_set,
        tls_terminated_by_proxy: proxy_declared,
        tls_declared_by_env: declared_by_env,
        public_origin,
        plain_http_blocked: crate::core::net_expose::plain_http_blocked(
            in_docker,
            &requested_host,
            proxy_declared,
        ),
        issued_auth_token: None,
    }
}

/// GET /api/config/network-exposure
pub(crate) async fn get_network_exposure(
    State(state): State<AppState>,
) -> Json<ApiResponse<NetworkExposure>> {
    Json(ApiResponse::ok(network_exposure_snapshot(&state).await))
}

fn auth_token_set(server: &crate::models::ServerConfig) -> bool {
    server.auth_enabled && server.auth_token.as_deref().is_some_and(|t| !t.is_empty())
}

type ExposureReply = (StatusCode, Json<ApiResponse<NetworkExposure>>);

fn exposure_refused(
    status: StatusCode,
    code: ApiErrorCode,
    message: impl Into<String>,
) -> ExposureReply {
    (status, Json(ApiResponse::err_coded(code, message.into())))
}

/// POST /api/config/network-exposure — flip LAN/Tailscale exposure and declare
/// the TLS proxy that carries it.
///
/// Exposing binds `0.0.0.0` (vs `127.0.0.1`) and, secure-by-default, forces auth
/// on + ensures a token exists: a LAN/Tailscale peer isn't localhost, so the
/// loopback auth-bypass won't apply to it.
///
/// KT-1596 — exposing over plain HTTP is REFUSED here (409, with what is needed)
/// rather than written to the config: a `0.0.0.0` the next boot cannot honour is
/// a trap for the owner, who would find no way back in the UI. What carries the
/// exposure is a TLS-terminating proxy on this machine, declared together with
/// its public `https://` origin. Declaring one withdraws the loopback bypass
/// (every proxied request is a loopback request), so the reply hands over a token
/// minted by that very call (never the standing one) for the local UI to keep.
/// Takes effect on the next restart (the host is only bound at boot).
pub(crate) async fn set_network_exposure(
    State(state): State<AppState>,
    Json(req): Json<SetNetworkExposureRequest>,
) -> ExposureReply {
    // Docker binds 0.0.0.0 whatever the config says: writing the host would be
    // a silent no-op, so say where the real switch is instead.
    if crate::core::env::is_docker() {
        return exposure_refused(
            StatusCode::CONFLICT,
            ApiErrorCode::SetupDockerBind,
            "In Docker, network exposure is set by KRONN_BIND (docker-compose), not from Settings.",
        );
    }
    let issued_token =
        {
            let mut config = state.config.write().await;
            // Change a copy, adopt it only once saved: a failed save must not leave
            // a live token or host that was never stored.
            let mut next = config.clone();
            let proxy_declared_before = crate::core::net_expose::proxy_declared_for(&config.server);
            if let Some(origin) = req.public_origin.as_deref() {
                let origin = origin.trim();
                next.server.public_origin =
                    if origin.is_empty() {
                        None
                    } else {
                        match crate::db::contacts::normalize_public_origin(origin) {
                            Some(normalized) => Some(normalized),
                            None => return exposure_refused(
                                StatusCode::BAD_REQUEST,
                                ApiErrorCode::SetupPublicOrigin,
                                "The public address must be an https:// origin: host and optional \
                             port, no path (e.g. https://kronn.example.com).",
                            ),
                        }
                    };
            }
            if let Some(declared) = req.tls_terminated_by_proxy {
                next.server.tls_terminated_by_proxy = declared;
            }
            if next.server.tls_terminated_by_proxy
                && crate::core::net_expose::public_origin_for(&next.server).is_none()
            {
                return exposure_refused(
                StatusCode::BAD_REQUEST, ApiErrorCode::SetupProxyOrigin,
                "Declaring a TLS proxy needs its public https:// address: invites advertise it \
                 and peers dial it over wss.",
            );
            }
            let declared = crate::core::net_expose::proxy_declared_for(&next.server);
            if req.exposed {
                if let Some(message) =
                    crate::core::net_expose::plain_http_exposure_refusal(false, declared)
                {
                    return exposure_refused(
                        StatusCode::CONFLICT,
                        ApiErrorCode::SetupPlainHttp,
                        message,
                    );
                }
            }
            next.server.host = if req.exposed {
                "0.0.0.0".to_string()
            } else {
                "127.0.0.1".to_string()
            };
            // A proxy fronting Kronn puts the network behind a loopback peer: it
            // needs the token as much as a direct LAN bind does.
            //
            // The plaintext token leaves this route only when THIS call made it: a
            // loopback caller before the proxy is declared (strict_localhost still
            // off) must not be able to read the standing one. Without a token one is
            // minted; on the transition to a declared proxy the standing one is
            // rotated, as the local UI has to be handed a token to keep once the
            // loopback bypass is withdrawn.
            let mut issued = None;
            if req.exposed || declared {
                next.server.auth_enabled = true;
                let no_token = next.server.auth_token.as_deref().unwrap_or("").is_empty();
                let proxy_transition = declared && !proxy_declared_before;
                if no_token || proxy_transition {
                    if let Err(locked) = crate::core::credential_store::refuse_credential_change() {
                        return exposure_refused(
                            StatusCode::CONFLICT,
                            ApiErrorCode::ConnectionLocked,
                            locked,
                        );
                    }
                    let token = uuid::Uuid::new_v4().to_string();
                    next.server.auth_token = Some(token.clone());
                    next.server.auth_token_session_only = false;
                    next.server.auth_locked = false;
                    issued = Some(token);
                }
            }
            if let Err(e) = config::save(&next).await {
                return exposure_refused(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ApiErrorCode::SetupSave,
                    format!("Failed to save: {}", e),
                );
            }
            // The recovery proof the owner will need behind this proxy, ready now.
            crate::core::net_expose::arm_local_proof(&next.server);
            *config = next;
            if issued.is_some() {
                crate::core::strong_window::close_all();
            }
            issued
        };
    let mut exposure = network_exposure_snapshot(&state).await;
    exposure.issued_auth_token = issued_token;
    (StatusCode::OK, Json(ApiResponse::ok(exposure)))
}

/// POST /api/config/auth-token/regenerate
pub(crate) async fn regenerate_auth_token(
    State(state): State<AppState>,
) -> Json<ApiResponse<String>> {
    if let Err(locked) = crate::core::credential_store::refuse_credential_change() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ConnectionLocked,
            locked,
        ));
    }
    let mut config = state.config.write().await;
    let new_token = uuid::Uuid::new_v4().to_string();
    // Change a copy, adopt it only once stored.
    let mut next = config.clone();
    next.server.auth_token = Some(new_token.clone());
    next.server.auth_token_session_only = false;
    next.server.auth_enabled = true;
    match config::save(&next).await {
        Ok(_) => {
            next.server.auth_locked = false;
            *config = next;
            crate::core::strong_window::close_all();
            Json(ApiResponse::ok(new_token))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {}", e),
        )),
    }
}

/// Write or remove the OpenAI key from ~/.codex/auth.json
pub(crate) fn sync_codex_auth(key: Option<&str>) -> Result<(), String> {
    if let Some(refusal) = crate::core::mcp_scanner::home_credential_write_refusal() {
        return Err(refusal.to_string());
    }
    sync_codex_auth_at(&codex_auth_path(), key)
}

/// In Docker `KRONN_HOST_HOME` is a host path absent from the container, and
/// the container `HOME/.codex` is the bind-mounted host directory.
pub(crate) fn codex_auth_path() -> std::path::PathBuf {
    let host_home = crate::core::child_env::var("KRONN_HOST_HOME")
        .ok()
        .filter(|home| !home.is_empty() && !crate::core::env::is_docker());
    let home = host_home
        .or_else(|| crate::core::child_env::var("HOME").ok())
        .unwrap_or_else(|| "/root".into());
    std::path::PathBuf::from(home)
        .join(".codex")
        .join("auth.json")
}

/// 409 before anything changes: an isolated instance must not report a key
/// sync it refused to perform.
fn refuse_home_credential_write<T: serde::Serialize>() -> Option<(StatusCode, Json<ApiResponse<T>>)>
{
    crate::core::mcp_scanner::home_credential_write_refusal().map(|refusal| {
        (
            StatusCode::CONFLICT,
            Json(ApiResponse::err_coded(ApiErrorCode::SetupHome, refusal)),
        )
    })
}

/// Merge Kronn's OpenAI key into (or out of) a Codex `auth.json`.
///
/// Never wholesale-replaces the file: a ChatGPT-subscription login keeps its
/// tokens and its `auth_mode` (switching it to `apikey` would silently move the
/// user to API billing). Writes are atomic, owner-only, and refused when the
/// file changed under us, so a crash cannot truncate the refresh token.
fn sync_codex_auth_at(codex_auth_path: &std::path::Path, key: Option<&str>) -> Result<(), String> {
    let observed = match std::fs::read(codex_auth_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(format!(
                "{} unreadable ({e}) — leaving it untouched",
                codex_auth_path.display()
            ))
        }
    };
    let existing: serde_json::Map<String, serde_json::Value> = match &observed {
        None => serde_json::Map::new(),
        Some(bytes) => match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(serde_json::Value::Object(m)) => m,
            _ if key.is_some() => {
                // Corrupt/non-object file and we're about to write: don't
                // merge garbage, but say what we're replacing.
                tracing::warn!(
                    "{} was not valid JSON — rewriting it",
                    codex_auth_path.display()
                );
                serde_json::Map::new()
            }
            _ => {
                return Err(format!(
                    "{} unreadable as JSON — leaving it untouched",
                    codex_auth_path.display()
                ))
            }
        },
    };

    let write = |merged: serde_json::Map<String, serde_json::Value>| -> Result<(), String> {
        // Safety: serializing a serde_json::Value cannot fail
        let content = serde_json::to_string_pretty(&serde_json::Value::Object(merged))
            .expect("JSON Value serialization cannot fail");
        crate::core::mcp_scanner::atomic_write_if_unchanged(
            codex_auth_path,
            &content,
            observed.as_deref(),
        )
    };

    match key {
        Some(k) => {
            if let Some(dir) = codex_auth_path.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
            }
            let mut merged = existing;
            // Only a file with no login mode yet becomes an API-key login.
            if !merged.contains_key("auth_mode") {
                merged.insert(
                    "auth_mode".into(),
                    serde_json::Value::String("apikey".into()),
                );
            }
            merged.insert("OPENAI_API_KEY".into(), serde_json::Value::String(k.into()));
            write(merged)?;
            tracing::info!(
                "Synced OpenAI key into {} (other fields preserved)",
                codex_auth_path.display()
            );
        }
        None => {
            // Remove ONLY our fields; other credentials (OAuth tokens) stay.
            // Delete the file only when nothing else remains in it.
            let mut merged = existing;
            if merged.remove("OPENAI_API_KEY").is_none()
                && merged.get("auth_mode").and_then(|v| v.as_str()) != Some("apikey")
            {
                return Ok(()); // nothing of ours in there
            }
            if merged.get("auth_mode").and_then(|v| v.as_str()) == Some("apikey") {
                merged.remove("auth_mode");
            }
            if merged.is_empty() {
                match std::fs::remove_file(codex_auth_path) {
                    Ok(_) => tracing::info!(
                        "Removed {} (Codex will use local auth)",
                        codex_auth_path.display()
                    ),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(format!(
                            "Failed to remove {}: {e}",
                            codex_auth_path.display()
                        ))
                    }
                }
            } else {
                write(merged)?;
                tracing::info!(
                    "Removed Kronn's API-key fields from {} (other credentials preserved)",
                    codex_auth_path.display()
                );
            }
        }
    }
    Ok(())
}

/// POST /api/config/sync-agent-tokens
/// Write API tokens into agent-specific auth files (e.g. ~/.codex/auth.json)
pub(crate) async fn sync_agent_tokens(
    State(state): State<AppState>,
) -> (StatusCode, Json<ApiResponse<Vec<String>>>) {
    if let Some(refused) = refuse_home_credential_write() {
        return refused;
    }
    let config = state.config.read().await;
    let mut synced: Vec<String> = Vec::new();

    // ── Codex: ~/.codex/auth.json ──
    if let Some(openai_key) = config.tokens.active_key_for("openai") {
        if !config
            .tokens
            .disabled_overrides
            .contains(&"openai".to_string())
        {
            match sync_codex_auth(Some(openai_key)) {
                Ok(()) => synced.push("Codex".into()),
                Err(e) => tracing::warn!("{e}"),
            }
        }
    }

    // ── Gemini CLI: ~/.gemini/settings.json ──
    if let Some(google_key) = config.tokens.active_key_for("google") {
        if !config
            .tokens
            .disabled_overrides
            .contains(&"google".to_string())
        {
            match crate::core::key_discovery::write_gemini_key(Some(google_key)) {
                Ok(()) => synced.push("Gemini CLI".into()),
                Err(e) => tracing::warn!("{e}"),
            }
        }
    }

    (StatusCode::OK, Json(ApiResponse::ok(synced)))
}

/// POST /api/config/discover-keys
/// Scan env vars and agent config files for API keys, auto-import new ones.
/// Keys are named after the host username by default.
pub async fn discover_keys(
    State(state): State<AppState>,
) -> Json<ApiResponse<DiscoverKeysResponse>> {
    if let Err(locked) = crate::core::credential_store::refuse_credential_change() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ConnectionLocked,
            locked,
        ));
    }
    let discovered = crate::core::key_discovery::discover_keys().await;
    // Changed on a copy, adopted only once saved.
    let mut live = state.config.write().await;
    let mut config = live.clone();
    let mut imported_count = 0u32;
    let mut results = Vec::new();

    for dk in discovered {
        // Check duplicate: does any existing key have the same value?
        let already_exists = config.tokens.keys.iter().any(|k| k.value == dk.value);

        if !already_exists {
            let is_first = !config.tokens.keys.iter().any(|k| k.provider == dk.provider);
            config.tokens.keys.push(ApiKey {
                id: uuid::Uuid::new_v4().to_string(),
                name: dk.suggested_name.clone(),
                provider: dk.provider.clone(),
                value: dk.value,
                active: is_first,
            });
            imported_count += 1;
        }

        results.push(DiscoveredKey {
            provider: dk.provider,
            source: dk.source,
            suggested_name: dk.suggested_name,
            already_exists,
        });
    }

    if imported_count > 0 {
        match config::save(&config).await {
            Ok(_) => {
                *live = config;
                tracing::info!("Auto-imported {} API key(s)", imported_count)
            }
            // Keys live only in memory now — claiming success would leave the
            // user believing they persisted (they vanish at next restart).
            Err(e) => {
                tracing::error!(
                    "Found {} API key(s) but saving them failed: {e}; none was imported",
                    imported_count
                );
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SetupImportKeys,
                    format!(
                        "Found {imported_count} key(s) but storing them failed ({e}); none was imported"
                    ),
                ));
            }
        }
    }

    Json(ApiResponse::ok(DiscoverKeysResponse {
        discovered: results,
        imported_count,
    }))
}

fn mask_token(token: &str) -> String {
    if token.len() <= 8 {
        return "*".repeat(token.len());
    }
    format!("{}...{}", &token[..4], &token[token.len() - 4..])
}

/// Clamp the operator-supplied agent inactivity timeout (in minutes) to
/// the supported range. The upper bound was 60 min until 0.7.0 — bumped
/// to 120 because heavy Ticket Autopilot implements (real enterprise
/// tickets with 8-10 sub-tasks) routinely run 60-90 min of streamed
/// activity. A 60 min cap killed those mid-run even when the agent was
/// healthily emitting tool calls. The operator can still set 1 min if
/// they want aggressive babysitting.
pub(crate) fn clamp_stall_timeout_min(input: u64) -> u32 {
    input.clamp(1, 120) as u32
}

/// GET /api/config/db-info
pub(crate) async fn db_info(State(state): State<AppState>) -> Json<ApiResponse<DbInfo>> {
    let size_bytes = std::fs::metadata(state.db.path())
        .map(|m| m.len())
        .unwrap_or(0);
    let config_path = crate::core::config::config_path()
        .map(|path| path.display().to_string())
        .unwrap_or_default();

    // Count custom skills/directives/profiles (file-based, not in DB)
    let custom_skill_count = crate::core::skills::list_all_skills()
        .iter()
        .filter(|s| !s.is_builtin)
        .count() as u32;
    let custom_profile_count = crate::core::profiles::list_all_profiles()
        .iter()
        .filter(|p| !p.is_builtin)
        .count() as u32;
    let custom_directive_count = crate::core::directives::list_all_directives()
        .iter()
        .filter(|d| !d.is_builtin)
        .count() as u32;

    match state
        .db
        .with_conn(move |conn| {
            let count = |table: &str| -> u32 {
                conn.query_row(&format!("SELECT COUNT(*) FROM {}", table), [], |r| r.get(0))
                    .unwrap_or(0)
            };
            Ok(DbInfo {
                size_bytes,
                project_count: count("projects"),
                discussion_count: count("discussions"),
                message_count: count("messages"),
                mcp_count: count("mcp_configs"),
                workflow_count: count("workflows"),
                workflow_run_count: count("workflow_runs"),
                custom_skill_count,
                custom_profile_count,
                custom_directive_count,
                config_path,
            })
        })
        .await
    {
        Ok(info) => Json(ApiResponse::ok(info)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupDatabase,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/config/db-usage
///
/// Where the weight is, so an operator can see what to purge instead of
/// guessing from row counts. Counts and weight disagree badly in practice: one
/// instance held 34 678 messages in 41 MB and 2 554 workflow runs in 2 620 MB.
///
/// Measured with `dbstat` in its aggregate form — one row per b-tree instead of
/// one per page. Timed at 1.07 s on a 7.2 GB database; the per-page form walks
/// every page and is not worth the accuracy here.
///
/// `?tables=false` skips that walk and answers the file sizes alone, for
/// callers that only need to know how big the database is. Either way it runs
/// on a connection of its own: the walk takes seconds on a large file and
/// would otherwise stall every request queued behind the shared connections.
pub(crate) async fn db_usage(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<DbUsageQuery>,
) -> Json<ApiResponse<DbUsage>> {
    let db_path = state.db.path().to_path_buf();
    let file_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    // The WAL is a sibling file. Counted apart: a checkpoint reclaims it, so
    // folding it into the total would make a checkpoint look like a purge.
    let wal_bytes = std::fs::metadata(format!("{}-wal", db_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);

    match state
        .db
        .with_dedicated_read_conn(move |conn| {
            if query.tables {
                measure_db_usage(conn, file_bytes, wal_bytes)
            } else {
                measure_db_size(conn, file_bytes, wal_bytes)
            }
        })
        .await
    {
        Ok(usage) => Json(ApiResponse::ok(usage)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupDatabase,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct DbUsageQuery {
    #[serde(default = "default_true")]
    pub tables: bool,
}

fn default_true() -> bool {
    true
}

fn free_bytes(conn: &rusqlite::Connection) -> u64 {
    let page_size: u64 = conn
        .query_row("PRAGMA page_size", [], |r| r.get::<_, i64>(0))
        .unwrap_or(4096) as u64;
    let free_pages: u64 = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0) as u64;
    free_pages * page_size
}

/// `db_usage` without the per-table walk: two pragmas, no page read.
pub(crate) fn measure_db_size(
    conn: &rusqlite::Connection,
    file_bytes: u64,
    wal_bytes: u64,
) -> anyhow::Result<DbUsage> {
    Ok(DbUsage {
        file_bytes,
        wal_bytes,
        free_bytes: free_bytes(conn),
        tables: Vec::new(),
    })
}

/// The measurement behind `db_usage`, separated from the handler so it can be
/// exercised against a real SQLite file rather than mocked.
pub(crate) fn measure_db_usage(
    conn: &rusqlite::Connection,
    file_bytes: u64,
    wal_bytes: u64,
) -> anyhow::Result<DbUsage> {
    {
        // Every index's owning table, so an index's weight is reported
        // against the rows that would take it away when deleted.
        let mut owner: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        {
            let mut stmt =
                conn.prepare("SELECT name, tbl_name FROM sqlite_master WHERE type = 'index'")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (index, table) = row?;
                owner.insert(index, table);
            }
        }

        // name -> (total bytes, of which index bytes)
        let mut weight: std::collections::HashMap<String, (u64, u64)> =
            std::collections::HashMap::new();
        {
            let mut stmt =
                conn.prepare("SELECT name, SUM(pgsize) FROM dbstat('main', 1) GROUP BY name")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1).unwrap_or(0) as u64,
                ))
            })?;
            for row in rows {
                let (name, bytes) = row?;
                match owner.get(&name) {
                    Some(table) => {
                        let entry = weight.entry(table.clone()).or_insert((0, 0));
                        entry.0 += bytes;
                        entry.1 += bytes;
                    }
                    None => weight.entry(name).or_insert((0, 0)).0 += bytes,
                }
            }
        }

        let mut tables: Vec<DbTableUsage> = weight
            .into_iter()
            .map(|(name, (bytes, index_bytes))| {
                // COUNT(*) resolves through the smallest index, so this
                // does not re-read the multi-gigabyte table it measures.
                let rows = conn
                    .query_row(&format!("SELECT COUNT(*) FROM \"{}\"", name), [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .unwrap_or(0)
                    .max(0) as u64;
                DbTableUsage {
                    name,
                    bytes,
                    index_bytes,
                    rows,
                }
            })
            .collect();
        tables.sort_by_key(|table| std::cmp::Reverse(table.bytes));

        Ok(DbUsage {
            file_bytes,
            wal_bytes,
            free_bytes: free_bytes(conn),
            tables,
        })
    }
}

/// Result of a `POST /api/db/backup` call. The frontend surfaces the
/// `backup_path` so the user can copy it (or the absolute `.bak` ref
/// if they want to script around it).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct DbBackupResponse {
    /// Absolute path of the backup file written.
    pub backup_path: String,
    /// Size of the backup in bytes (sanity check + UI display).
    pub size_bytes: u64,
    /// Timestamp the backup was taken (ISO-8601 UTC).
    pub taken_at: chrono::DateTime<chrono::Utc>,
}

/// `POST /api/db/backup` — write a consistent snapshot of the live
/// database to `<data_dir>/backups/kronn-YYYYMMDD-HHMM.db`.
///
/// Uses `VACUUM INTO` on its own read snapshot (see
/// `core::backup::snapshot_database`), so the copy is consistent and
/// compact while the backend keeps writing. Equivalent to the runbook's manual
/// `sqlite3 .backup '...'` command, but reachable from Settings →
/// Server with one click.
///
/// Idempotent: re-running drops a new file with a fresh timestamp.
/// Older backups stay — the operator decides retention.
pub(crate) async fn db_backup(
    State(state): State<AppState>,
) -> Json<ApiResponse<DbBackupResponse>> {
    let source_path = state.db.path().clone();

    // In-memory DB (test mode) → nothing meaningful to back up.
    if source_path.to_string_lossy() == ":memory:" {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupMemory,
            "Database is in-memory; backup is a no-op (check KRONN_DATA_DIR config)".to_string(),
        ));
    }

    // Backup directory: sibling of the live DB. Self-contained, no
    // env wrangling. Operator can move/copy the file afterwards.
    let backup_dir = match source_path.parent() {
        Some(p) => p.join("backups"),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupBackupPath,
                "Cannot determine backup parent dir from DB path".to_string(),
            ))
        }
    };
    if let Err(e) = std::fs::create_dir_all(&backup_dir) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupBackupFolder,
            format!("Failed to create backup dir: {}", e),
        ));
    }

    let now = chrono::Utc::now();
    let backup_filename = format!("kronn-{}.db", now.format("%Y%m%d-%H%M%S"));
    let backup_path = backup_dir.join(&backup_filename);

    // Same copy as the scheduled backup: its own read snapshot, so writers
    // keep going, and a free-space check before anything is written.
    let _maintenance = crate::core::backup::MAINTENANCE_LOCK.lock().await;
    let backup_path_owned = backup_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::core::backup::snapshot_database(&source_path, &backup_path_owned, |dir| {
            fs2::available_space(dir)
        })
        .map(|_| ())
    })
    .await
    .unwrap_or_else(|e| Err(anyhow::anyhow!("backup task failed: {e}")));

    match result {
        Ok(()) => {
            let size_bytes = std::fs::metadata(&backup_path)
                .map(|m| m.len())
                .unwrap_or(0);
            tracing::info!(
                "DB backup written: {} ({} bytes)",
                backup_path.display(),
                size_bytes
            );
            Json(ApiResponse::ok(DbBackupResponse {
                backup_path: backup_path.to_string_lossy().to_string(),
                size_bytes,
                taken_at: now,
            }))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupBackup,
            format!("Backup failed: {}", e),
        )),
    }
}

/// `POST /api/db/compact` — KT-984: give the database's free pages back to the
/// filesystem and report the size before and after. Explicit only: it holds
/// the write connection for the whole rewrite.
pub(crate) async fn db_compact(State(state): State<AppState>) -> Json<ApiResponse<DbCompaction>> {
    match crate::core::backup::compact_database(&state.db).await {
        Ok(report) => {
            tracing::info!(
                "Database compacted in {} ms: {} -> {} bytes (WAL {} -> {})",
                report.duration_ms,
                report.file_bytes_before,
                report.file_bytes_after,
                report.wal_bytes_before,
                report.wal_bytes_after
            );
            Json(ApiResponse::ok(report))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupCompact,
            format!("Compaction refused: {e}"),
        )),
    }
}

/// Build the DbExport from current state
pub(crate) async fn build_export(state: &AppState) -> Result<DbExport, String> {
    // ADR-001 O2 — the export walks EVERY table; read connection.
    let projects = state
        .db
        .with_read_conn(crate::db::projects::list_projects)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let discussions = state
        .db
        .with_read_conn(crate::db::discussions::list_discussions_with_messages)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let (workflows, mcp_servers, mcp_configs) = state
        .db
        .with_read_conn(|conn| {
            let wf = crate::db::workflows::list_workflows(conn)?;
            let servers = crate::db::mcps::list_servers(conn)?;
            let configs = crate::db::mcps::list_configs(conn)?;
            Ok((wf, servers, configs))
        })
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let contacts = state
        .db
        .with_read_conn(crate::db::contacts::list_contacts)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let quick_prompts = state
        .db
        .with_read_conn(crate::db::quick_prompts::list_quick_prompts)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let quick_apis = state
        .db
        .with_read_conn(crate::db::quick_apis::list_quick_apis)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let quick_execs = state
        .db
        .with_read_conn(crate::db::quick_execs::list_quick_execs)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    // All learnings, every status — pending candidates and promoted facts both
    // matter on a migrated box (None filters = no status / no project narrowing).
    let learnings = state
        .db
        .with_read_conn(|conn| crate::db::learnings::list(conn, None, None))
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    // v5 (passe D) — QP version lineage + rejection counters, previously lost.
    let quick_prompt_versions = state
        .db
        .with_read_conn(crate::db::quick_prompts::list_all_quick_prompt_versions)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let learning_rejections = state
        .db
        .with_read_conn(crate::db::learnings::list_rejections)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let assistant_conversations = state
        .db
        .with_read_conn(crate::db::assistant_conversations::list_links)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let api_access_policies = state
        .db
        .with_read_conn(crate::db::api_access_policies::list)
        .await
        .map_err(|e| format!("DB error: {}", e))?;

    let media_workflows = state
        .db
        .with_read_conn(crate::db::media_workflows::exported)
        .await
        .map_err(|e| format!("DB error: {}", e))?;

    let mut context_files = state
        .db
        .with_read_conn(crate::db::discussions::list_context_file_records)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let omitted = mark_exportable_blobs(
        &mut context_files,
        ZIP_CAP_CONTEXT_BLOB,
        ZIP_CAP_CONTEXT_BLOBS_TOTAL,
    );
    if omitted > 0 {
        tracing::warn!(
            omitted,
            "export: context file bytes left out (missing on disk or over the import limit)"
        );
    }

    let custom_skills: Vec<_> = crate::core::skills::list_all_skills()
        .into_iter()
        .filter(|s| !s.is_builtin)
        .collect();
    let custom_directives: Vec<_> = crate::core::directives::list_all_directives()
        .into_iter()
        .filter(|d| !d.is_builtin)
        .collect();
    let custom_profiles: Vec<_> = crate::core::profiles::list_all_profiles()
        .into_iter()
        .filter(|p| !p.is_builtin)
        .collect();

    let mut workflow_history = state
        .db
        .with_read_conn(crate::db::workflow_revisions::exported)
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let secret = state.config.read().await.encryption_secret.clone();
    let secret = secret.as_deref();
    workflow_history.seal = secret.map(|secret| history_seal(secret, &workflow_history));
    let trust_seal = secret.map(|secret| approvals_seal(secret, &workflows, &quick_execs));
    Ok(DbExport {
        version: crate::models::db::CURRENT_EXPORT_VERSION,
        exported_at: Utc::now(),
        projects,
        discussions,
        workflows,
        mcp_servers,
        mcp_configs,
        custom_skills,
        custom_directives,
        custom_profiles,
        contacts,
        quick_prompts,
        quick_apis,
        trust_seal,
        quick_execs,
        learnings,
        quick_prompt_versions,
        learning_rejections,
        assistant_conversations,
        api_access_policies: Some(api_access_policies),
        context_files,
        media_workflows,
        workflow_history: Some(workflow_history),
    })
}

/// Where the bytes of a context file sit in the archive.
const CONTEXT_BLOB_PREFIX: &str = "context-files/";
/// Per-file DECOMPRESSED cap for a context file's bytes: the upload limit of
/// the context-file route.
const ZIP_CAP_CONTEXT_BLOB: u64 = 160 * 1024 * 1024;
/// All context file bytes of one archive together. It matches the 512 MiB
/// import body limit, and the exporter stops at it too, so an archive this
/// instance wrote is never refused for its blobs.
const ZIP_CAP_CONTEXT_BLOBS_TOTAL: u64 = 512 * 1024 * 1024;

/// A context file id usable as an archive entry name and as the prefix of a
/// file name on disk (`save_file_to_disk` slices its first 8 bytes).
fn is_blob_id(id: &str) -> bool {
    (8..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Set `has_blob` on the rows whose bytes will ride in the archive: a regular
/// file on disk, within the per-file cap and the archive's blob budget, so the
/// archive stays importable. Returns how many rows had a file that was left out.
fn mark_exportable_blobs(
    records: &mut [crate::models::db::ContextFileRecord],
    per_file_cap: u64,
    total_cap: u64,
) -> usize {
    let (mut total, mut omitted) = (0u64, 0usize);
    for record in records {
        let Some(path) = record.disk_path.as_deref() else {
            continue;
        };
        let size = std::fs::metadata(path)
            .ok()
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len())
            .filter(|len| *len <= per_file_cap);
        match size {
            Some(len) if is_blob_id(&record.id) && total + len <= total_cap => {
                total += len;
                record.has_blob = true;
            }
            _ => omitted += 1,
        }
    }
    omitted
}

/// HMAC-SHA256 (RFC 2104).
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.iter().map(|b| b ^ byte).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

/// The seal that ties a backup's approvals and line writers to the instance
/// that made it (KT-1017): a MAC over the canonical JSON of its workflows and
/// Quick Execs, under a key derived from this instance's encryption secret.
pub(crate) fn approvals_seal(
    secret: &str,
    workflows: &[Workflow],
    quick_execs: &[QuickExec],
) -> String {
    seal(
        b"kronn-export-approvals",
        secret,
        serde_json::to_value((workflows, quick_execs)),
    )
}

/// The same over the history of the workflows, which says who wrote each line.
fn history_seal(secret: &str, history: &crate::models::WorkflowHistory) -> String {
    let sealed = (&history.texts, &history.revisions);
    seal(
        b"kronn-export-workflow-history",
        secret,
        serde_json::to_value(sealed),
    )
}

fn seal(purpose: &[u8], secret: &str, value: serde_json::Result<serde_json::Value>) -> String {
    let canonical = value
        .and_then(|value| serde_json::to_vec(&value))
        .unwrap_or_default();
    let key = hmac_sha256(purpose, secret.as_bytes());
    hmac_sha256(&key, &canonical)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether a backup's seal equals the expected one, compared in constant time.
fn seal_matches(seal: &str, expected: &str) -> bool {
    let (seal, expected) = (seal.as_bytes(), expected.as_bytes());
    seal.len() == expected.len()
        && seal
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn distrust_workflow(workflow: &mut Workflow) {
    for chain in [&mut workflow.steps, &mut workflow.on_failure] {
        crate::api::workflows::clear_human_approvals(chain);
        crate::api::workflows::blank_unpinned_hashes(chain, &[]);
        crate::api::workflows::mark_line_writers(
            chain,
            &[],
            crate::api::workflows::WorkflowWriter::Agent,
        );
    }
}

/// The history an archive gives back to each of its workflows, distrusted like them when
/// this instance did not seal it.
async fn returning_history(
    state: &AppState,
    data: &DbExport,
    warnings: &mut Vec<String>,
) -> Result<std::collections::HashMap<String, Vec<crate::db::workflow_revisions::Returning>>, String>
{
    let mut all = std::collections::HashMap::new();
    let Some(history) = &data.workflow_history else {
        return Ok(all);
    };
    let secret = state.config.read().await.encryption_secret.clone();
    let sealed = matches!(
        (&secret, &history.seal),
        (Some(secret), Some(seal)) if seal_matches(seal, &history_seal(secret, history))
    );
    for workflow in &data.workflows {
        let (mut revisions, unreadable) =
            crate::db::workflow_revisions::returning(history, workflow)
                .map_err(|e| format!("Import aborted, nothing was changed: {e:#}"))?;
        if unreadable > 0 {
            warnings.push(format!(
                "{unreadable} past version(s) of workflow « {} » cannot be read by this Kronn and \
                 were left out",
                workflow.name
            ));
        }
        if !sealed {
            let past = revisions.iter_mut().map(|past| &mut past.workflow);
            past.for_each(distrust_workflow);
        }
        all.insert(workflow.id.clone(), revisions);
    }
    Ok(all)
}

/// A restore from an archive this instance did not seal drops every approval
/// and marks each line with run values as an agent's (KT-1017).
async fn distrust_foreign_approvals(
    state: &AppState,
    data: &DbExport,
) -> (Vec<Workflow>, Vec<QuickExec>, bool) {
    let secret = state.config.read().await.encryption_secret.clone();
    let sealed = matches!(
        (&secret, &data.trust_seal),
        (Some(secret), Some(seal))
            if seal_matches(seal, &approvals_seal(secret, &data.workflows, &data.quick_execs))
    );
    let mut workflows = data.workflows.clone();
    let mut quick_execs = data.quick_execs.clone();
    if !sealed {
        workflows.iter_mut().for_each(distrust_workflow);
        for item in &mut quick_execs {
            item.unmodelled_args_approved = None;
            item.approved_by_trust = None;
            // KT-2212 round 12: the file's agent mark is kept, as every other
            // import keeps it (`imported_mark`): a restore never turns an
            // agent's waiting line into a human's active one.
            item.agent_written =
                (crate::api::quick_execs::imported_mark(false, item.agent_written) == Some(true)
                    || crate::api::quick_execs::needs_agent_approval(&item.command, &item.args))
                .then_some(true);
        }
    } else {
        keep_only_journaled_level_marks(state, &mut workflows, &mut quick_execs).await;
    }
    (workflows, quick_execs, sealed)
}

/// A sealed backup keeps its approvals, but a level's mark only while this
/// instance's journal still holds the grant behind it (KT-2212, round 12).
/// The journal is not in the backup: a mark restored without its grant would
/// never be withdrawn by a lowered level, so it goes, with the approval it
/// gave, and the line waits for a human. A database error drops every level
/// mark (fail closed).
async fn keep_only_journaled_level_marks(
    state: &AppState,
    workflows: &mut [Workflow],
    quick_execs: &mut [QuickExec],
) {
    use crate::db::trust::TrustObject;
    let mut objects: Vec<TrustObject> = quick_execs
        .iter()
        .filter(|item| item.approved_by_trust == Some(true))
        .map(|item| TrustObject::quick_exec(&item.id))
        .collect();
    for workflow in workflows.iter() {
        for step in workflow.steps.iter().chain(&workflow.on_failure) {
            if step.exec_approved_by_trust == Some(true) {
                objects.push(TrustObject::workflow_step(&workflow.id, &step.name));
            }
        }
    }
    if objects.is_empty() {
        return;
    }
    let journaled: std::collections::HashSet<(String, Option<String>)> = state
        .db
        .with_conn(move |conn| {
            let mut kept = std::collections::HashSet::new();
            for object in objects {
                if crate::db::trust::has_active_grant(conn, &object)? {
                    kept.insert((object.id, object.reference));
                }
            }
            Ok(kept)
        })
        .await
        .unwrap_or_default();
    for item in quick_execs.iter_mut() {
        if item.approved_by_trust == Some(true) && !journaled.contains(&(item.id.clone(), None)) {
            item.approved_by_trust = None;
            item.unmodelled_args_approved = None;
        }
    }
    for workflow in workflows.iter_mut() {
        let id = workflow.id.clone();
        for step in workflow
            .steps
            .iter_mut()
            .chain(workflow.on_failure.iter_mut())
        {
            if step.exec_approved_by_trust == Some(true)
                && !journaled.contains(&(id.clone(), Some(step.name.clone())))
            {
                step.exec_approved_by_trust = None;
                step.exec_unmodelled_args_approved = None;
            }
        }
    }
}

/// Build an exportable config.toml (without auth_token, encryption_secret, and API key values)
fn build_export_config(config: &AppConfig) -> AppConfig {
    let mut export_cfg = config.clone();
    // Strip secrets
    export_cfg.server.auth_token = None;
    export_cfg.server.auth_enabled = false;
    export_cfg.encryption_secret = None;
    // A Slack/Teams webhook URL is a bearer credential.
    export_cfg.server.failure_notify_url = None;
    // Strip API key values (keep metadata for reference)
    for key in &mut export_cfg.tokens.keys {
        key.value = String::new();
    }
    export_cfg
}

/// GET /api/config/export — returns a ZIP containing data.json + config.toml
pub(crate) async fn export_data(State(state): State<AppState>) -> Response {
    let db_export = match build_export(&state).await {
        Ok(e) => e,
        Err(msg) => return (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response(),
    };

    let data_json = match serde_json::to_string_pretty(&db_export) {
        Ok(j) => j,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("JSON error: {}", e),
            )
                .into_response()
        }
    };

    let config = state.config.read().await;
    let export_cfg = build_export_config(&config);
    let config_toml = match toml::to_string_pretty(&export_cfg) {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("TOML error: {}", e),
            )
                .into_response()
        }
    };
    drop(config);

    // P2 — bundle the recovery blob (the encryption key wrapped under the user's
    // Argon2id passphrase) when one is configured. With it, THIS export + the
    // passphrase restore the plugin SECRETS too, not just the data — the export
    // used to carry undecryptable ciphertext only (the 2026-06-30 re-enter-
    // everything pain). Safe to ship: the blob is useless without the passphrase;
    // the raw key itself is still never exported.
    // Only a blob known to wrap the key in use can open the exported secrets
    // elsewhere; any other is left out and the UI says so.
    let active_key = state.config.read().await.encryption_secret.clone();
    let carries_secrets = db_export
        .mcp_configs
        .iter()
        .any(|c| !c.env_encrypted.is_empty());
    let (recovery_code, export_warning) = export_recovery_code(
        config::config_dir().ok().as_deref(),
        active_key.as_deref(),
        carries_secrets,
    );

    let blobs: Vec<(String, String)> = db_export
        .context_files
        .iter()
        .filter(|record| record.has_blob)
        .filter_map(|record| Some((record.id.clone(), record.disk_path.clone()?)))
        .collect();
    // The blobs are read from disk: off the async workers.
    let limits = crate::api::assets::limits(&state).await;
    // A connection of its own: the pages are read one by one while the archive is written.
    let zipped = state
        .db
        .with_dedicated_read_conn(move |conn| {
            export_to_disk(
                &data_json,
                &config_toml,
                recovery_code.as_deref(),
                &blobs,
                conn,
                limits,
            )
            .map_err(anyhow::Error::msg)
        })
        .await;
    let (archive, size, missing) = match zipped {
        Ok(done) => done,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, size)
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"kronn-export.zip\"",
        );
    // Secrets kept aside when a key was given up stay on this machine only.
    let locked_rows = config::config_dir()
        .ok()
        .map(|d| crate::core::keystore::locked_file_rows(&d))
        .unwrap_or(0);
    let warnings: Vec<&str> = export_warning
        .into_iter()
        .chain((locked_rows > 0).then_some("locked-secrets-not-exported"))
        .chain((missing.library > 0).then_some("library-files-missing"))
        .chain((missing.artifacts > 0).then_some("artifact-files-missing"))
        .collect();
    if !warnings.is_empty() {
        response = response.header("X-Kronn-Export-Warning", warnings.join(","));
    }
    response.body(archive).unwrap()
}

/// The recovery code to bundle (only a blob verified for the key in use) and,
/// when a recovery.key exists but cannot be bundled, the warning code.
fn export_recovery_code(
    dir: Option<&std::path::Path>,
    key: Option<&str>,
    carries_secrets: bool,
) -> (Option<String>, Option<&'static str>) {
    use crate::core::recovery::{matches_key, RecoveryMatch};
    let state = match (dir, key) {
        (Some(d), Some(k)) => Some((d, matches_key(d, k))),
        _ => None,
    };
    match state {
        Some((d, RecoveryMatch::Matches)) => (
            crate::core::recovery::load_blob(d).map(|b| crate::core::recovery::to_code(&b)),
            None,
        ),
        // Encrypted secrets go out without a way to read them elsewhere.
        Some((_, RecoveryMatch::Absent)) if carries_secrets => {
            (None, Some("no-recovery-passphrase"))
        }
        Some((_, RecoveryMatch::Absent)) => (None, None),
        Some(_) => (None, Some("recovery-not-bundled")),
        None if carries_secrets => (None, Some("key-locked")),
        None => (None, None),
    }
}

/// Files an export left out: their bytes are missing or damaged on this disk.
struct MissingFiles {
    library: usize,
    artifacts: usize,
}

/// The archive, written to a private file and streamed from it: a library of several GB
/// never sits in memory. The file goes with the response.
fn export_to_disk(
    data_json: &str,
    config_toml: &str,
    recovery_code: Option<&str>,
    context_blobs: &[(String, String)],
    conn: &rusqlite::Connection,
    limits: crate::models::AssetLimits,
) -> Result<(Body, u64, MissingFiles), String> {
    use crate::core::asset_store;
    let failed = |e: &dyn std::fmt::Display| format!("Export failed: {e}");
    let root = asset_store::root().map_err(|e| failed(&e))?;
    // One view of the database, whatever is saved meanwhile.
    let view = conn.unchecked_transaction().map_err(|e| failed(&e))?;
    let assets = crate::db::assets::all(&view).map_err(|e| failed(&e))?;
    let pages = crate::db::page_archive::html_bytes(&view).map_err(|e| failed(&e))?;
    let library = crate::api::library_archive::LibraryExport::new(&root, assets);
    let attached: u64 = context_blobs
        .iter()
        .filter_map(|(_, path)| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .sum();
    asset_store::check_space(
        &root,
        library.bytes() + attached + pages + data_json.len() as u64,
        limits,
    )
    .map_err(|e| failed(&e))?;
    let (waiting, file) = asset_store::WaitingFile::create(&root).map_err(|e| failed(&e))?;
    let artifacts = write_export_zip(
        std::io::BufWriter::new(&file),
        data_json,
        config_toml,
        recovery_code,
        context_blobs,
        Some((&root, &library, &view)),
    )?;
    let size = file.metadata().map_err(|e| failed(&e))?.len();
    let reader = waiting.reader().map_err(|e| failed(&e))?;
    let chunks = futures::StreamExt::map(
        tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(reader), 256 * 1024),
        move |chunk| {
            // Held until the last byte is sent, then removed.
            let _held = &waiting;
            chunk
        },
    );
    let missing = MissingFiles {
        library: library.missing,
        artifacts,
    };
    Ok((Body::from_stream(chunks), size, missing))
}

/// [`write_export_zip`] in memory, without a library.
#[cfg(test)]
fn build_export_zip(
    data_json: &str,
    config_toml: &str,
    recovery_code: Option<&str>,
    context_blobs: &[(String, String)],
) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    write_export_zip(
        &mut out,
        data_json,
        config_toml,
        recovery_code,
        context_blobs,
        None,
    )?;
    Ok(out.into_inner())
}

/// Assemble the export ZIP: data.json + config.toml (+ recovery.key when the
/// user configured a recovery passphrase, + one `context-files/<id>` entry per
/// `(id, disk path)` of `context_blobs`, + the library and the Artifacts). Gives how many files
/// of Artifacts were left out. Factored out of the handler so the
/// archive layout is unit-testable.
fn write_export_zip<W: std::io::Write + std::io::Seek>(
    out: W,
    data_json: &str,
    config_toml: &str,
    recovery_code: Option<&str>,
    context_blobs: &[(String, String)],
    library: Option<(
        &std::path::Path,
        &crate::api::library_archive::LibraryExport,
        &rusqlite::Connection,
    )>,
) -> Result<usize, String> {
    let mut missing = 0;
    {
        let mut zip = zip::ZipWriter::new(out);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        zip.start_file("data.json", options)
            .map_err(|e| format!("ZIP error: {}", e))?;
        std::io::Write::write_all(&mut zip, data_json.as_bytes())
            .map_err(|e| format!("ZIP write error: {}", e))?;

        zip.start_file("config.toml", options)
            .map_err(|e| format!("ZIP error: {}", e))?;
        std::io::Write::write_all(&mut zip, config_toml.as_bytes())
            .map_err(|e| format!("ZIP write error: {}", e))?;

        if let Some(code) = recovery_code {
            zip.start_file("recovery.key", options)
                .map_err(|e| format!("ZIP error: {}", e))?;
            std::io::Write::write_all(&mut zip, code.as_bytes())
                .map_err(|e| format!("ZIP write error: {}", e))?;
        }

        for (id, path) in context_blobs {
            // A file that vanished since `has_blob` was set is left out: the
            // import reports a row without bytes instead of failing the export.
            let Ok(file) = std::fs::File::open(path) else {
                tracing::warn!(id, "export: context file bytes unreadable, left out");
                continue;
            };
            zip.start_file(format!("{CONTEXT_BLOB_PREFIX}{id}"), options)
                .map_err(|e| format!("ZIP error: {}", e))?;
            std::io::copy(
                &mut std::io::Read::take(file, ZIP_CAP_CONTEXT_BLOB),
                &mut zip,
            )
            .map_err(|e| format!("ZIP write error: {}", e))?;
        }

        if let Some((root, library, conn)) = library {
            library.write(root, &mut zip)?;
            missing = crate::api::page_archive::write(conn, root, library, &mut zip)?;
        }

        let mut out = zip
            .finish()
            .map_err(|e| format!("ZIP finish error: {}", e))?;
        std::io::Write::flush(&mut out).map_err(|e| format!("ZIP write error: {}", e))?;
    }
    Ok(missing)
}

/// Keep a recovery blob carried by an imported backup: it wraps the SOURCE
/// machine's key, so it never replaces this machine's `recovery.key` (that one
/// protects the local key) and never overwrites an earlier import. It serves
/// "re-encrypt imported secrets" with the source machine's passphrase.
/// Returns user-facing warnings for the ImportResult.
fn persist_imported_recovery(dir: &std::path::Path, code: &str) -> Vec<String> {
    let blob = match crate::core::recovery::from_code(code) {
        Ok(blob) => blob,
        Err(reason) => {
            return vec![format!(
                "The backup's recovery data is damaged ({reason}) and was not kept (malformed): \
                 the imported secrets cannot be re-encrypted with it. Use the recovery code saved \
                 on the source machine, or re-enter the secrets."
            )]
        }
    };
    if crate::core::recovery::load_blob(dir).as_ref() == Some(&blob)
        || crate::core::recovery::imported_blobs(dir).contains(&blob)
    {
        return Vec::new(); // already kept
    }
    match crate::core::recovery::save_imported_blob(dir, &blob) {
        Ok(name) => vec![format!(
            "The backup's recovery data (the source machine's key) was kept as {name}; this \
             machine's recovery passphrase is unchanged. If imported plugin secrets are \
             unreadable, use Plugins → 'Re-encrypt imported secrets' with the passphrase set on \
             the SOURCE machine: they are re-encrypted under this machine's key."
        )],
        Err(e) => vec![format!("The backup's recovery data could not be kept: {e}")],
    }
}

/// Which table-clear statements a selective import runs for this payload. Only
/// clears a table group when the export carries rows for it, so an older or
/// partial export can NEVER wipe a table it doesn't contain (the 2026-06-29
/// quick_apis/learnings silent-wipe). Child rows precede parents to respect FKs.
fn import_clear_statements(data: &DbExport) -> Vec<&'static str> {
    let mut stmts: Vec<&'static str> = Vec::new();
    if !data.discussions.is_empty() {
        stmts.push("DELETE FROM context_files");
        stmts.push("DELETE FROM messages");
        stmts.push("DELETE FROM discussions");
    }
    if !data.mcp_servers.is_empty() || !data.mcp_configs.is_empty() {
        stmts.push("DELETE FROM mcp_config_projects");
        stmts.push("DELETE FROM mcp_configs");
        stmts.push("DELETE FROM mcp_servers");
    }
    if !data.workflows.is_empty() {
        stmts.push("DELETE FROM workflow_runs");
        stmts.push("DELETE FROM workflows");
    }
    if !data.contacts.is_empty() {
        stmts.push("DELETE FROM contacts");
    }
    if !data.quick_prompts.is_empty() {
        stmts.push("DELETE FROM quick_prompts");
    }
    // Versions clear ONLY when the archive carries some (v5+): a v4 export
    // must not wipe local lineage it knows nothing about. Referential
    // integrity vs the replaced parents is handled by the post-import prune.
    if !data.quick_prompt_versions.is_empty() {
        stmts.push("DELETE FROM quick_prompt_versions");
    }
    if !data.quick_apis.is_empty() {
        stmts.push("DELETE FROM quick_apis");
    }
    if !data.quick_execs.is_empty() {
        stmts.push("DELETE FROM quick_execs");
    }
    if !data.learnings.is_empty() {
        stmts.push("DELETE FROM learnings");
    }
    if !data.learning_rejections.is_empty() {
        stmts.push("DELETE FROM learning_rejections");
    }
    if !data.projects.is_empty() {
        // The cascade unlinks every config: none stays CLI-synced with no project (KT-2333).
        stmts.push(
            "UPDATE mcp_configs SET host_sync = 'None' WHERE is_global = 0 \
             AND id IN (SELECT config_id FROM mcp_config_projects)",
        );
        stmts.push("DELETE FROM projects");
    }
    stmts
}

/// The context file bytes read out of an archive, by file id (KT-1602).
#[derive(Default)]
pub struct ContextBlobs(std::collections::HashMap<String, Vec<u8>>);

/// Counts only: a failed assertion must not print the files.
impl std::fmt::Debug for ContextBlobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ContextBlobs({} file(s))", self.0.len())
    }
}

/// Removes the files an import wrote unless it is told the import went through.
struct WrittenBlobs {
    paths: Vec<String>,
    kept: bool,
}

impl Drop for WrittenBlobs {
    fn drop(&mut self) {
        if !self.kept {
            for path in &self.paths {
                crate::core::context_files::delete_image_from_disk(path);
            }
        }
    }
}

/// Write the archive's context file bytes under this machine's context-file
/// store. Returns the disk path of each file written and, for the rows that
/// cannot be restored as they are, a warning each. Never touches the source
/// machine's `disk_path`: the archive does not carry one.
fn write_context_blobs(
    records: &[crate::models::db::ContextFileRecord],
    blobs: &ContextBlobs,
) -> (
    WrittenBlobs,
    std::collections::HashMap<String, String>,
    Vec<String>,
) {
    let mut written = WrittenBlobs {
        paths: Vec::new(),
        kept: false,
    };
    let mut paths = std::collections::HashMap::new();
    let (mut missing, mut failed) = (0usize, 0usize);
    for record in records.iter().filter(|r| r.has_blob) {
        let Some(bytes) = blobs.0.get(&record.id).filter(|_| is_blob_id(&record.id)) else {
            missing += 1;
            continue;
        };
        match crate::core::context_files::save_file_to_disk(&record.id, &record.filename, bytes) {
            Ok(path) => {
                written.paths.push(path.clone());
                paths.insert(record.id.clone(), path);
            }
            Err(e) => {
                tracing::warn!(id = %record.id, "Import context file bytes not written: {e}");
                failed += 1;
            }
        }
    }
    let mut warnings = Vec::new();
    if missing > 0 {
        warnings.push(format!(
            "{missing} context file(s) came back without their bytes: the archive does not carry them"
        ));
    }
    if failed > 0 {
        warnings.push(format!(
            "{failed} context file(s) came back without their bytes: they could not be written to disk"
        ));
    }
    (written, paths, warnings)
}

/// Import DB data from a DbExport struct. Returns warnings and invalid paths.
pub async fn do_import_db(
    state: &AppState,
    data: &DbExport,
    blobs: ContextBlobs,
) -> Result<ImportResult, String> {
    let mut warnings = Vec::new();
    let mut invalid_paths = Vec::new();

    // Downgrade guard: an export OLDER than this build can't carry tables added
    // since (they deserialize to empty), so restoring it must NOT be read as
    // "the user has none of X". Warn loudly, and clear SELECTIVELY below.
    if data.version < crate::models::db::CURRENT_EXPORT_VERSION {
        warnings.push(format!(
            "This backup is an older format (v{} < v{}). Tables it doesn't carry are left \
             untouched instead of wiped — your current data for any newer feature is preserved.",
            data.version,
            crate::models::db::CURRENT_EXPORT_VERSION
        ));
    }

    // Workflows failing the editor's Exec rules are imported disabled and named
    // in the report (KT-1017); unsafe Quick Execs are left out, named too.
    let (restored_workflows, restored_quick_execs, sealed) =
        distrust_foreign_approvals(state, data).await;
    if sealed {
        let kept: Vec<String> = restored_workflows
            .iter()
            .flat_map(|wf| {
                wf.steps
                    .iter()
                    .chain(&wf.on_failure)
                    .filter(|step| step.exec_unmodelled_args_approved == Some(true))
                    .map(move |step| format!("{} › {}", wf.name, step.name))
            })
            .chain(
                restored_quick_execs
                    .iter()
                    .filter(|item| item.unmodelled_args_approved == Some(true))
                    .map(|item| item.name.clone()),
            )
            .collect();
        if !kept.is_empty() {
            warnings.push(format!(
                "Approbations conservées (sauvegarde de cette instance) : {}",
                kept.join(", ")
            ));
        }
    } else {
        warnings.push(
            "Sauvegarde non signée par cette instance : ses approbations d'étapes Exec sont \
             retirées, et les lignes qui reçoivent des valeurs attendent l'approbation d'un \
             humain dans l'éditeur."
                .to_string(),
        );
    }
    let history = returning_history(state, data, &mut warnings).await?;
    // The validation reason of each workflow the restore turned off, recorded
    // with it for the review panel (KT-1037).
    let mut workflows = Vec::new();
    for wf in &restored_workflows {
        let mut w = wf.clone();
        let mut disabled_because = None;
        if let Err(reason) = crate::api::workflows::validate_exec_definition(&w)
            .and_then(|()| crate::api::workflows::validate_foreach_files(&w))
        {
            w.enabled = false;
            warnings.push(format!(
                "Workflow « {} » importé désactivé, à revoir avant de le réactiver : {reason}",
                w.name
            ));
            disabled_because = Some(format!(
                "restored from a backup, failed validation: {reason}"
            ));
        }
        workflows.push((w, disabled_because));
    }
    let mut quick_execs = Vec::new();
    for qe in &restored_quick_execs {
        // KT-2212 round 11: a restore stores nothing a create refuses (a
        // wrapper or a launcher, a denied program, a non-ASCII command, bad
        // variables or timeout), like every other import.
        if let Err(reason) = crate::api::quick_execs::validate_saved(qe) {
            // One language per message: the save rules refuse in English.
            warnings.push(format!("Quick Exec \"{}\" not restored: {reason}", qe.name));
            continue;
        }
        if let Some(reason) = crate::core::inline_code::quick_exec_validation_error(
            &qe.name,
            &qe.command,
            &qe.args,
            crate::api::quick_execs::quick_exec_trust(qe),
        ) {
            warnings.push(format!(
                "Action rapide CLI « {} » non importée : {reason}",
                qe.name
            ));
            continue;
        }
        quick_execs.push(qe.clone());
    }
    for project in &data.projects {
        let linked = project
            .linked_repos
            .iter()
            .filter_map(|repo| repo.local_location())
            .map(|location| {
                crate::api::projects::linked_location_refusal(location, Some(&project.path))
            });
        let refusal = std::iter::once(crate::api::projects::data_dir_refusal(&project.path))
            .chain(linked)
            .flatten()
            .next();
        if let Some(refusal) = refusal {
            return Err(format!(
                "Import aborted, nothing was changed: project `{}`: {refusal}",
                project.name
            ));
        }
        if !std::path::Path::new(&project.path).exists() {
            invalid_paths.push(project.path.clone());
        }
    }

    // Selective clear (only the tables the payload carries, see
    // `import_clear_statements`) and every insert run in ONE transaction. A
    // failing project or MCP insert rolls everything back, so local MCP
    // secrets are never lost to a half import; other rows log and continue. GitHub connections are not
    // exported: those of projects that come back by id are kept, never lost
    // to the `projects` cascade.
    let stmts = import_clear_statements(data);
    let projects = data.projects.clone();
    let discussions = data.discussions.clone();
    let mcp_servers = data.mcp_servers.clone();
    // A backup carries no config hash (KT-2333): this instance keys its own.
    let hash_key = state.config.read().await.encryption_secret.clone();
    // KT-2355: an env no launch may carry is not restored, as a scan skips it.
    // A backup of another machine still lists its names readable: they are checked.
    let mut mcp_configs = data.mcp_configs.clone();
    mcp_configs.retain(|config| {
        let env = hash_key
            .as_ref()
            .and_then(|key| crate::db::mcps::decrypt_env(&config.env_encrypted, key).ok());
        match crate::core::plugin_launch::invalid_entry(env.as_ref(), &config.env_keys) {
            Some(invalid) => {
                warnings.push(format!(
                    "Plugin \"{}\" not restored: {invalid}",
                    config.label
                ));
                false
            }
            None => true,
        }
    });
    let contacts = data.contacts.clone();
    let quick_prompts = data.quick_prompts.clone();
    let quick_prompt_versions = data.quick_prompt_versions.clone();
    let quick_apis = data.quick_apis.clone();
    let learnings = data.learnings.clone();
    let learning_rejections = data.learning_rejections.clone();
    let assistant_conversations = data.assistant_conversations.clone();
    // The bytes go to disk first: writing them inside the transaction would
    // hold the write connection for as long as the disk takes (KT-1646).
    let context_files = data.context_files.clone();
    let media_workflows = data.media_workflows.clone();
    let (mut written, blob_paths, blob_warnings) = {
        let records = context_files.clone();
        tokio::task::spawn_blocking(move || write_context_blobs(&records, &blobs))
            .await
            .map_err(|e| format!("Import aborted, nothing was changed: {e}"))?
    };
    warnings.extend(blob_warnings);
    // Checked before the transaction: a policy that would not be accepted by
    // the settings route is not restored either.
    let api_access_policies = match &data.api_access_policies {
        Some(entries) => Some(
            entries
                .iter()
                .map(|entry| {
                    crate::core::api_access::normalize_policy(entry.policy.clone())
                        .map(|policy| (entry.server_id.clone(), policy))
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Import refused: invalid API access policy: {e}"))?,
        ),
        None => None,
    };
    // KT-2355: a restored launch is approved as it stands only with no
    // authenticator enrolled; otherwise it waits for a human's approval.
    let approve_launches = !crate::api::strong_confirm::is_enrolled()
        .await
        .unwrap_or(true);
    let (pruned, dropped_github, own_history) = state
        .db
        .with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let github = crate::db::github_connections::snapshot_rows(&tx)?;
            // The library is added to, never replaced: a project that comes back keeps
            // its files.
            let coming_back: Vec<String> = projects.iter().map(|p| p.id.clone()).collect();
            let library = crate::db::assets::set_aside(&tx, &coming_back)?;
            crate::db::page_archive::remember_ties(&tx)?;
            if !stmts.is_empty() {
                tx.execute_batch(&format!("{};", stmts.join("; ")))?;
            }
            let fail = |what: &str, e: anyhow::Error| {
                anyhow::anyhow!("Import aborted, nothing was changed: {what}: {e}")
            };
            for p in &projects {
                crate::db::projects::insert_project(&tx, p).map_err(|e| fail("project", e))?;
            }
            crate::db::assets::put_back(&tx, &library).map_err(|e| fail("library", e))?;
            crate::db::media_workflows::import(&tx, &media_workflows, Utc::now())
                .map_err(|e| fail("ComfyUI workflow", e))?;
            let dropped_github = crate::db::github_connections::restore_rows(&tx, &github)?;
            for d in &discussions {
                if let Err(e) = crate::db::discussions::insert_discussion(&tx, d) {
                    tracing::warn!("Import discussion error: {e}");
                }
                for m in &d.messages {
                    if let Err(e) = crate::db::discussions::insert_message(&tx, &d.id, m) {
                        tracing::warn!("Import discussion message error: {e}");
                    }
                }
            }
            // After the discussions they belong to. A row that cannot be restored
            // is logged and skipped, like the discussions and their messages.
            for record in &context_files {
                let disk_path = blob_paths.get(&record.id).map(String::as_str);
                if let Err(e) =
                    crate::db::discussions::insert_context_file_record(&tx, record, disk_path)
                {
                    tracing::warn!("Import context file error: {e}");
                }
            }
            for record in &context_files {
                if let Some(source) = &record.extracted_from_asset_id {
                    if let Err(e) =
                        crate::db::discussions::link_context_file_source(&tx, &record.id, source)
                    {
                        tracing::warn!("Import context file source link error: {e}");
                    }
                }
            }
            for link in &assistant_conversations {
                if let Err(e) = crate::db::assistant_conversations::insert_link_row(&tx, link) {
                    tracing::warn!("Import assistant conversation error: {e}");
                }
            }
            for srv in &mcp_servers {
                crate::db::mcps::upsert_server(&tx, srv).map_err(|e| fail("MCP server", e))?;
            }
            for c in &mcp_configs {
                crate::db::mcps::insert_config(&tx, c).map_err(|e| fail("MCP config", e))?;
            }
            if let Some(key) = &hash_key {
                crate::db::mcps::rehash_configs(&tx, key).map_err(|e| fail("MCP config", e))?;
                if approve_launches {
                    crate::db::mcps::approve_every_launch(&tx, key)
                        .map_err(|e| fail("MCP config", e))?;
                }
            }
            if let Some(entries) = &api_access_policies {
                tx.execute("DELETE FROM api_access_policies", [])?;
                for (server_id, policy) in entries {
                    crate::db::api_access_policies::set(&tx, server_id, policy)
                        .map_err(|e| fail("API access policy", e))?;
                }
            }
            let mut own_history = Vec::new();
            for (w, disabled_because) in &workflows {
                let author = crate::models::WorkflowAuthor::import();
                // Before the workflow: its definition is then the newest revision already.
                if let Some(past) = history.get(&w.id) {
                    if !crate::db::workflow_revisions::restore(&tx, &w.id, past)? {
                        own_history.push(w.name.clone());
                    }
                }
                if let Err(e) = crate::db::workflows::insert_workflow_by(&tx, w, &author) {
                    tracing::warn!("Import workflow error: {e}");
                    continue;
                }
                if let Some(summary) = disabled_because {
                    crate::db::workflows::mark_auto_disabled(
                        &tx,
                        &w.id,
                        crate::models::AutoDisableReason::Imported,
                        "import",
                        summary,
                    )
                    .map_err(|e| fail("workflow review record", e))?;
                }
            }
            for c in &contacts {
                // An export never carries pairing secrets (KT-1650): an imported
                // contact has none, so it pairs again before it is dialled.
                let mut c = c.clone();
                if matches!(c.status.as_str(), "accepted" | "pending") {
                    c.status = crate::db::contacts::STATUS_NEEDS_REPAIR.into();
                }
                if let Err(e) = crate::db::contacts::insert_contact(&tx, &c) {
                    tracing::warn!("Import contact error: {e}");
                }
            }
            for q in &quick_prompts {
                if let Err(e) = crate::db::quick_prompts::insert_quick_prompt(&tx, q) {
                    tracing::warn!("Import quick prompt error: {e}");
                }
            }
            for v in &quick_prompt_versions {
                if let Err(e) = crate::db::quick_prompts::insert_quick_prompt_version_row(&tx, v) {
                    tracing::warn!("Import quick prompt version error: {e}");
                }
            }
            for a in &quick_apis {
                if let Err(e) = crate::db::quick_apis::insert_quick_api(&tx, a) {
                    tracing::warn!("Import quick API error: {e}");
                }
            }
            for e in &quick_execs {
                if let Err(err) = crate::db::quick_execs::insert_quick_exec(&tx, e) {
                    tracing::warn!("Import quick exec error: {err}");
                }
            }
            for l in &learnings {
                if let Err(e) = crate::db::learnings::insert(&tx, l) {
                    tracing::warn!("Import learning error: {e}");
                }
            }
            // Referential prune — local version rows whose parent QP no longer
            // exists after the import (v4 archive: parents replaced).
            let pruned = tx.execute(
                "DELETE FROM quick_prompt_versions
                 WHERE quick_prompt_id NOT IN (SELECT id FROM quick_prompts)",
                [],
            )?;
            for r in &learning_rejections {
                if let Err(e) = crate::db::learnings::insert_rejection_row(&tx, r) {
                    tracing::warn!("Import learning rejection error: {e}");
                }
            }
            // KT-1492: rooms and workflows the import replaced lost their trust
            // settings (trigger); what their levels approved is taken back in
            // the same transaction: a failed withdrawal rolls the import back.
            if !stmts.is_empty() {
                crate::db::trust::withdraw(&tx, "Kronn (imported rooms and workflows)")?;
            }
            crate::db::page_archive::tie_again(&tx)?;
            tx.commit()?;
            Ok((pruned, dropped_github, own_history))
        })
        .await
        .map_err(|e| format!("{e:#}"))?;
    // The import went through: the bytes written for it stay.
    written.kept = true;
    // KT-1751 fourth review — the project table was replaced: the lane snapshot
    // is rebuilt from it, so no list of a project that is gone stays in force
    // and a project that came in owns its tree. Fifth review: right after the
    // commit, before the file writes below, and a failed listing leaves the
    // snapshot empty and unarmed (`arm_lane_settings`), never the old one.
    let lane_warm = state.config.read().await.workers.lane_warm.clone();
    if let Err(e) =
        crate::core::task_worker_lane_settings::arm_lane_settings(&state.db, &lane_warm).await
    {
        tracing::warn!("Import could not reload the lane settings: {e:#}");
        warnings.push(
            "The lane settings of the imported projects could not be reloaded: restart Kronn \
             before launching a worker."
                .to_string(),
        );
    }
    if !own_history.is_empty() {
        warnings.push(format!(
            "These workflows keep the history they have here, the archive's is another one: {}",
            own_history.join(", ")
        ));
    }
    if pruned > 0 {
        warnings.push(format!(
            "{pruned} quick-prompt version row(s) dropped — their prompts are not part of this import"
        ));
    }
    if dropped_github > 0 {
        warnings.push(format!(
            "{dropped_github} project GitHub connection(s) removed: their projects are not part of this import"
        ));
    }
    // Only when imported MCP secrets really are under another key (an import
    // from this machine is readable as it is), and point to the lossless path.
    let active_key = state.config.read().await.encryption_secret.clone();
    let foreign = data
        .mcp_configs
        .iter()
        .filter(|c| !c.env_encrypted.is_empty())
        .filter(|c| {
            active_key
                .as_deref()
                .is_none_or(|k| crate::db::mcps::decrypt_env(&c.env_encrypted, k).is_err())
        })
        .count();
    if foreign > 0 {
        warnings.push(format!(
            "{foreign} imported MCP configuration(s) hold secrets encrypted with another key: use \
             Plugins → 'Re-encrypt imported secrets' with the source machine's recovery \
             passphrase, or re-enter them"
        ));
    }

    // Import custom skills/directives/profiles (file-based)
    for skill in &data.custom_skills {
        let _ = crate::core::skills::save_custom_skill(
            &skill.name,
            &skill.description,
            &skill.icon,
            &skill.category,
            &skill.content,
            skill.license.as_deref(),
            skill.allowed_tools.as_deref(),
            skill.project_id.as_deref(),
        );
    }
    for directive in &data.custom_directives {
        let _ = crate::core::directives::save_custom_directive(
            &directive.name,
            &directive.description,
            &directive.icon,
            &directive.category,
            &directive.content,
            &directive.conflicts,
        );
    }
    for profile in &data.custom_profiles {
        let _ =
            crate::core::profiles::save_custom_profile(&crate::core::profiles::CustomProfileData {
                name: &profile.name,
                persona_name: &profile.persona_name,
                role: &profile.role,
                avatar: &profile.avatar,
                color: &profile.color,
                category: &profile.category,
                persona_prompt: &profile.persona_prompt,
                default_engine: profile.default_engine.as_deref(),
            });
    }

    if !invalid_paths.is_empty() {
        warnings.push(format!(
            "{} project(s) have invalid paths — remap them in the Projects page",
            invalid_paths.len()
        ));
    }

    Ok(ImportResult {
        warnings,
        invalid_paths,
        artifacts_added: 0,
        artifacts_kept: Vec::new(),
    })
}

/// Merge imported config into current config (language, pseudo, bio, scan_paths — keep existing keys)
async fn merge_import_config(state: &AppState, imported: &AppConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut config = state.config.write().await;

    // Merge user identity
    if imported.server.pseudo.is_some() {
        config.server.pseudo = imported.server.pseudo.clone();
    }
    if imported.server.avatar_email.is_some() {
        config.server.avatar_email = imported.server.avatar_email.clone();
    }
    if imported.server.bio.is_some() {
        config.server.bio = imported.server.bio.clone();
    }

    // Merge global context (injected into every agent prompt). It travels in
    // the exported config.toml but was previously dropped on import — a silent
    // loss of the user's cross-project instructions. Only overwrite when the
    // import actually carries one, so re-importing a context-less export onto a
    // configured box doesn't wipe it.
    if imported.server.global_context.is_some() {
        config.server.global_context = imported.server.global_context.clone();
        config.server.global_context_mode = imported.server.global_context_mode.clone();
    }

    // Merge language
    if !imported.language.is_empty() {
        config.language = imported.language.clone();
    }

    // Merge scan paths (union)
    for path in &imported.scan.paths {
        if !config.scan.paths.contains(path) {
            config.scan.paths.push(path.clone());
        }
    }

    if let Err(e) = config::save(&config).await {
        tracing::error!("Failed to save merged config: {}", e);
        warnings.push(format!("Failed to save config: {}", e));
    }

    warnings
}

/// Per-entry DECOMPRESSED caps for the import ZIP (passe D). The 512 MiB
/// route-layer limit only bounds the compressed upload — a highly
/// compressible entry could otherwise balloon to an arbitrary allocation
/// (zip bomb) before any validation runs.
const ZIP_CAP_DATA_JSON: u64 = 512 * 1024 * 1024;
const ZIP_CAP_CONFIG_TOML: u64 = 1024 * 1024;
const ZIP_CAP_RECOVERY_KEY: u64 = 64 * 1024;

/// Read a ZIP entry into a String, refusing past `cap` decompressed bytes.
/// `take(cap + 1)` makes the overflow detectable without allocating it.
fn read_zip_entry_capped(f: impl std::io::Read, name: &str, cap: u64) -> Result<String, String> {
    let mut contents = String::new();
    std::io::Read::read_to_string(&mut f.take(cap + 1), &mut contents)
        .map_err(|e| format!("Failed to read {name}: {e}"))?;
    if contents.len() as u64 > cap {
        return Err(format!(
            "{name} exceeds the {cap}-byte decompressed limit — refusing (zip bomb?)"
        ));
    }
    Ok(contents)
}

/// Extract data.json, config.toml, the optional recovery blob and the optional
/// context file bytes from a ZIP file (synchronous, no await).
/// What an import archive holds besides the database rows.
type ExtractedArchive = (DbExport, Option<AppConfig>, Option<String>, ContextBlobs);

/// The context file bytes of an archive, counted against a decompressed budget
/// (KT-1602): each file within `ZIP_CAP_CONTEXT_BLOB`, all of them together
/// within `ZIP_CAP_CONTEXT_BLOBS_TOTAL`, and only entries a `has_blob` row of
/// data.json names are read at all. Going over either cap is a hard error:
/// silently dropping bytes would hand back a restore that looks complete.
fn read_context_blobs<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    data: &DbExport,
    per_file_cap: u64,
    total_cap: u64,
) -> Result<ContextBlobs, String> {
    let wanted: std::collections::HashSet<&str> = data
        .context_files
        .iter()
        .filter(|record| record.has_blob && is_blob_id(&record.id))
        .map(|record| record.id.as_str())
        .collect();
    let names: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok())
        .filter(|name| {
            name.strip_prefix(CONTEXT_BLOB_PREFIX)
                .is_some_and(|id| wanted.contains(id))
        })
        .map(|name| name.into_owned())
        .collect();
    let mut blobs = ContextBlobs::default();
    let mut total = 0u64;
    for name in names {
        let mut entry = archive
            .by_name(&name)
            .map_err(|e| format!("Failed to read {name}: {e}"))?;
        let cap = per_file_cap.min(total_cap - total);
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(&mut entry, cap + 1), &mut bytes)
            .map_err(|e| format!("Failed to read {name}: {e}"))?;
        if bytes.len() as u64 > cap {
            return Err(format!(
                "{name} exceeds the decompressed context-file limit ({per_file_cap} bytes per \
                 file, {total_cap} for all of them) — refusing (zip bomb?)"
            ));
        }
        total += bytes.len() as u64;
        let id = name[CONTEXT_BLOB_PREFIX.len()..].to_string();
        blobs.0.insert(id, bytes);
    }
    Ok(blobs)
}

#[cfg(test)]
fn extract_zip(file_bytes: &[u8]) -> Result<ExtractedArchive, String> {
    let cursor = std::io::Cursor::new(file_bytes);
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| format!("Invalid ZIP: {}", e))?;
    extract_archive(&mut archive)
}

fn extract_archive<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<ExtractedArchive, String> {
    // Read data.json (required)
    let data: DbExport = {
        let mut f = archive
            .by_name("data.json")
            .map_err(|e| format!("data.json not found in ZIP: {}", e))?;
        let contents = read_zip_entry_capped(&mut f, "data.json", ZIP_CAP_DATA_JSON)?;
        serde_json::from_str(&contents).map_err(|e| format!("Invalid data.json: {}", e))?
    };

    // Read config.toml (optional) — but an OVERSIZED one is a hard error,
    // not a silent None (that would downgrade a bomb into "no config").
    let imported_config = if let Ok(mut f) = archive.by_name("config.toml") {
        let contents = read_zip_entry_capped(&mut f, "config.toml", ZIP_CAP_CONFIG_TOML)?;
        toml::from_str::<AppConfig>(&contents).ok()
    } else {
        None
    };

    // Read recovery.key (optional, P2) — kept only if it parses as a valid
    // recovery code; a corrupt entry is dropped, never an import error.
    // An oversized one is refused like the others.
    let recovery_code = if let Ok(mut f) = archive.by_name("recovery.key") {
        let contents = read_zip_entry_capped(&mut f, "recovery.key", ZIP_CAP_RECOVERY_KEY)?;
        // Passed on raw: persist_imported_recovery reports a damaged blob.
        Some(contents.trim().to_string())
    } else {
        None
    };

    let context_blobs = read_context_blobs(
        archive,
        &data,
        ZIP_CAP_CONTEXT_BLOB,
        ZIP_CAP_CONTEXT_BLOBS_TOTAL,
    )?;

    Ok((data, imported_config, recovery_code, context_blobs))
}

/// The upload, received on disk: an archive may hold several GB of library.
async fn receive_upload(
    limits: crate::models::AssetLimits,
    mut field: axum::extract::multipart::Field<'_>,
) -> anyhow::Result<crate::core::asset_store::Received> {
    use crate::core::asset_store::{root, Incoming};
    // Only the disk bounds it, as it bounds what the archive restores.
    let limits = crate::models::AssetLimits {
        file_mb: u32::MAX,
        ..limits
    };
    let mut incoming = Incoming::open(&root()?, limits)?;
    while let Some(chunk) = field.chunk().await? {
        incoming.write(&chunk)?;
    }
    incoming.finish()
}

type FullArchive = (
    ExtractedArchive,
    crate::api::library_archive::LibraryImport,
    Vec<String>,
);

/// Everything is read and checked here, before anything changes.
fn open_archive(
    upload: &crate::core::asset_store::Received,
    limits: crate::models::AssetLimits,
) -> Result<FullArchive, String> {
    let file = upload
        .reader()
        .map_err(|e| format!("Failed to read upload: {e}"))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("Invalid ZIP: {e}"))?;
    let extracted = extract_archive(&mut archive)?;
    let root = crate::core::asset_store::root().map_err(|e| e.to_string())?;
    let mut library = crate::api::library_archive::read(&mut archive, &root, limits)?;
    let pages = crate::api::page_archive::read(&mut archive, &root, limits, &mut library.files)?;
    Ok((extracted, library, pages))
}

/// POST /api/config/import — accepts ZIP (multipart) or JSON (legacy)
pub(crate) async fn import_data(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Json<ApiResponse<ImportResult>> {
    // Read the uploaded file
    let limits = crate::api::assets::limits(&state).await;
    let upload = match multipart.next_field().await {
        Ok(Some(field)) => match receive_upload(limits, field).await {
            Ok(b) => b,
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SetupUpload,
                    format!("Failed to read upload: {}", e),
                ))
            }
        },
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupMultipart,
                "No file uploaded".to_string(),
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupMultipart,
                format!("Multipart error: {}", e),
            ))
        }
    };

    // Detect format: ZIP (starts with PK\x03\x04) or JSON legacy
    let mut head = [0u8; 4];
    let is_zip = upload
        .reader()
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head))
        .is_ok()
        && head == *b"PK\x03\x04";

    if is_zip {
        let upload = std::sync::Arc::new(upload);
        let reading = upload.clone();
        let opened = tokio::task::spawn_blocking(move || open_archive(&reading, limits))
            .await
            .unwrap_or_else(|e| Err(format!("Import aborted, nothing was changed: {e}")));
        let ((data, imported_config, recovery_code, context_blobs), library, pages) = match opened {
            Ok(r) => r,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::SetupArchive, e)),
        };

        // Import DB data
        let mut result = match do_import_db(&state, &data, context_blobs).await {
            Ok(r) => r,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::SetupImport, e)),
        };

        // After the projects it belongs to.
        let files = std::sync::Arc::new(library.files);
        if !library.assets.is_empty() {
            let (assets, files) = (library.assets, files.clone());
            let restored = state
                .db
                .with_conn(move |conn| crate::db::assets::restore(conn, &assets, &files))
                .await;
            if let Err(e) = restored {
                result.warnings.push(format!(
                    "The files of the library were not restored: {e}. Import this archive again"
                ));
            }
        }

        // After the projects, discussions and workflows they name.
        let pages = crate::api::page_archive::restore(&state.db, upload, pages, files).await;
        result.artifacts_added = pages.added;
        result.artifacts_kept = pages.kept;
        result.warnings.extend(pages.warnings);

        // Merge config if present
        if let Some(cfg) = imported_config {
            let config_warnings = merge_import_config(&state, &cfg).await;
            result.warnings.extend(config_warnings);
        }

        // P2 — install the backup's recovery blob so the source passphrase can
        // unlock the imported secrets (never destroys local recovery material).
        if let Some(code) = recovery_code {
            if let Ok(dir) = config::config_dir() {
                result
                    .warnings
                    .extend(persist_imported_recovery(&dir, &code));
            }
        }

        Json(ApiResponse::ok(result))
    } else {
        // Legacy JSON import (v2 compat)
        let read = upload
            .reader()
            .map_err(serde_json::Error::io)
            .and_then(|file| {
                serde_json::from_reader(std::io::Read::take(
                    std::io::BufReader::new(file),
                    ZIP_CAP_DATA_JSON,
                ))
            });
        let data: DbExport = match read {
            Ok(d) => d,
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SetupJson,
                    format!("Invalid JSON: {}", e),
                ))
            }
        };

        let result = match do_import_db(&state, &data, ContextBlobs::default()).await {
            Ok(r) => r,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::SetupImport, e)),
        };

        Json(ApiResponse::ok(result))
    }
}

/// Why a reset must not run now, if it must not (see `reset`). Pure + tested.
/// `proxy_declared` is the effective declaration: the config field or the
/// `KRONN_TLS_TERMINATED_BY_PROXY` env flag, which a reset would not clear.
fn reset_refusal(proxy_declared: bool) -> Option<String> {
    proxy_declared.then(|| {
        format!(
            "Reset refused: a TLS proxy is declared for this instance, and a reset would forget \
             that at the next start, letting everyone behind the proxy in as the local owner. \
             Clear the proxy declaration first ({}, and KRONN_TLS_TERMINATED_BY_PROXY if it is \
             set in the environment).",
            crate::core::net_expose::PROXY_SETTINGS_PATH
        )
    })
}

/// The data a reset clears, in one transaction (a failure clears nothing).
/// KT-1751 fourth review — the lane snapshot is then rebuilt from the emptied
/// table, with the global entry a reset installs: no deleted project's list
/// stays in force.
pub(crate) async fn reset_data(state: &AppState) -> anyhow::Result<()> {
    clear_reset_tables(state).await?;
    let global = config::default_config().workers.lane_warm;
    if let Err(e) =
        crate::core::task_worker_lane_settings::arm_lane_settings(&state.db, &global).await
    {
        // The table is empty either way: nothing of a project stays.
        tracing::warn!("Reset could not reload the lane settings: {e:#}");
        crate::core::task_worker_lane_settings::rebuild(&global, &[]);
    }
    Ok(())
}

async fn clear_reset_tables(state: &AppState) -> anyhow::Result<()> {
    state
        .db
        .with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch("DELETE FROM mcp_config_projects;")?;
            // Every table holding ciphertext, except the credential store,
            // whose auth token survives (below).
            for col in crate::core::keystore::ENCRYPTED_COLUMNS {
                if col.table != "stored_credentials" {
                    tx.execute(&format!("DELETE FROM {}", col.table), [])?;
                }
            }
            tx.execute_batch(
                "DELETE FROM messages; DELETE FROM discussions; DELETE FROM mcp_servers; DELETE FROM projects;",
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
}

/// POST /api/setup/reset
/// Delete config file to trigger first-run wizard again
pub async fn reset(State(state): State<AppState>) -> Json<ApiResponse<()>> {
    // KT-1596 — a reset leaves a key-only config.toml, so a TLS proxy declared in
    // the config would be forgotten at the next start while the proxy keeps
    // forwarding the whole network from 127.0.0.1, and every proxied request
    // would regain the loopback owner trust. Clearing the declaration is a
    // deliberate act in Settings, never a side effect of a reset. Checked before
    // anything is deleted.
    // The effective declaration counts: config or env.
    let declared = crate::core::net_expose::proxy_declared_for(&state.config.read().await.server);
    if let Some(refusal) = reset_refusal(declared) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupProxyReset,
            refusal,
        ));
    }
    // Clear the data first: a failure reports, and nothing else changes.
    if let Err(e) = reset_data(&state).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupReset,
            format!("Reset failed, nothing was cleared: {e}"),
        ));
    }
    let Ok(dir) = config::config_dir() else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupResetFolder,
            "Reset failed: no data directory",
        ));
    };
    // With the key locked, no key can ever read the token row: it goes too, so
    // the next start finds no ciphertext and mints a key and a token.
    let key_locked = state.config.read().await.encryption_secret.is_none();
    let forget = if key_locked {
        crate::core::credential_store::forget_all(&dir, &state.db).await
    } else {
        crate::core::credential_store::forget_provider_keys(&dir, &state.db).await
    };
    if let Err(e) = forget {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupResetKeys,
            format!("Reset cleared the data but not the stored keys: {e}"),
        ));
    }
    // Remove the settings; a needed copy of the key stays in a key-only file.
    // Under the config lock: no other writer of config.toml changes what the
    // file must keep between the read of the retained key and the write.
    let rewritten = {
        let _config = state.config.write().await;
        config::reset_to_key_only().await
    };
    if let Err(e) = rewritten {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupResetConfig,
            format!("Reset could not rewrite config.toml: {e}"),
        ));
    }
    // The old encrypted credentials go; an older config backup may hold
    // another key, so it is set aside, not deleted.
    let _ = std::fs::remove_file(dir.join(crate::core::credential_store::BACKUP_FILENAME));
    if let Err(e) = crate::db::migrations::rotate_config_backup(&dir) {
        tracing::warn!("Reset could not set the config.toml backup aside: {e}");
    }
    tracing::info!("Config reset");

    // Defaults in memory, keeping the active key (a fresh one would encrypt new
    // secrets under a key no vault holds) and the API auth, so a LAN-bound
    // instance never answers unauthenticated after a reset.
    let mut cfg = state.config.write().await;
    let previous = cfg.clone();
    *cfg = config::default_config();
    cfg.encryption_secret = previous.encryption_secret;
    cfg.server.auth_token = previous.server.auth_token.clone();
    cfg.server.auth_enabled = previous.server.auth_enabled;
    cfg.server.auth_strict_localhost = previous.server.auth_strict_localhost;
    // A reset does not turn the vault protection off or back on behind the owner's back.
    cfg.server.protect_vault_from_agents = previous.server.protect_vault_from_agents;
    // Nor the lane-seed switches (KT-1438): what is copied into a worktree, and
    // whether changing a seed asks for the code, are the owner's standing choice.
    cfg.server.lane_seeds_copy_enabled = previous.server.lane_seeds_copy_enabled;
    cfg.server.lane_seeds_adopt_suggested = previous.server.lane_seeds_adopt_suggested;
    cfg.server.lane_seeds_strong_confirm = previous.server.lane_seeds_strong_confirm;
    // Codes are single use again (KT-2152): the default is the stricter choice.
    crate::core::strong_window::close_all();
    cfg.server.auth_locked = previous.server.auth_locked;
    cfg.server.auth_token_session_only = previous.server.auth_token_session_only;
    // Defaults turn P2P off; the gate follows.
    state.p2p.set(cfg.server.p2p_enabled);
    // Defaults allow no embed site: open tabs take theirs down.
    crate::api::live_pages::announce_embed_origins_changed(&state);

    if key_locked {
        // Nothing encrypted is left: resolve the key and arm the store now
        // (adopt or mint), as a fresh start would, instead of staying keyless.
        if let Err(e) = resolve_fresh_key(&mut cfg, &state.db, &dir).await {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupResetRestart,
                format!(
                    "Reset cleared everything, but a new key could not be set up ({e:#}). Restart \
                     Kronn."
                ),
            ));
        }
        // A reset is a first run: the credential boot wrote a full config.toml.
        if let Err(e) = config::reset_to_key_only().await {
            tracing::warn!("Reset could not leave config.toml for a first run: {e:#}");
        }
    }
    Json(ApiResponse::ok(()))
}

/// Resolve the key and arm the credential store on a copy of `live` (key
/// locked, nothing undecryptable left), adopted only on success: on failure
/// `live` keeps no key and its auth fields as they were.
pub(crate) async fn resolve_fresh_key(
    live: &mut crate::models::AppConfig,
    db: &std::sync::Arc<crate::db::Database>,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    let session = live
        .server
        .auth_token
        .clone()
        .filter(|_| live.server.auth_token_session_only);
    let mut candidate = live.clone();
    // Only a session token is handed over as such; a readable config.toml
    // token stays and is stored like any other credential.
    if session.is_some() {
        candidate.server.auth_token = None;
    }
    candidate.server.auth_token_session_only = false;
    candidate.server.auth_locked = false;
    // The value config.toml kept is a candidate (set aside if not used).
    candidate.encryption_secret = config::retained_disk_key(dir);
    // Restore mode: setting up a key again never turns auth on or off.
    crate::resolve_key_and_credentials_in_mode(
        &mut candidate,
        db,
        session,
        crate::core::credential_store::BootMode::Restore,
    )
    .await?;
    // A still-locked outcome (undecryptable data appeared meanwhile) is not
    // a new key: nothing is adopted.
    anyhow::ensure!(
        candidate.encryption_secret.is_some(),
        "encrypted data no key decrypts appeared meanwhile; nothing was adopted, retry"
    );
    // The credentials must be stored too: an unarmed store with auth on and
    // no token would leave the API open or wrongly locked.
    anyhow::ensure!(
        crate::core::credential_store::is_armed(dir)
            || !candidate.server.auth_enabled
            || candidate.server.auth_token.is_some(),
        "the credentials could not be stored; nothing was adopted, retry"
    );
    *live = candidate;
    Ok(())
}

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StartNewKeyResponse {
    /// Owner-only file in the data directory holding the rows set aside.
    pub kept_file: String,
    pub rows: u32,
    /// The new API token when auth is on (shown once, to a local caller).
    pub auth_token: Option<String>,
}

/// POST /api/config/recovery/start-new-key — the key is lost for good: set the
/// encrypted rows no key decrypts aside in a kept file, then start a new key.
/// Discussions, projects and workflows stay. Key locked; a local caller, or
/// one with the API token (gated as destructive; auth locked: local only).
pub(crate) async fn start_new_key(
    State(state): State<AppState>,
) -> Json<ApiResponse<StartNewKeyResponse>> {
    let dir = match config::config_dir() {
        Ok(d) => d,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupDirectory,
                e.to_string(),
            ))
        }
    };
    let mut cfg = state.config.write().await;
    if cfg.encryption_secret.is_some() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupKeyActive,
            "The encryption key is in use: there are no locked secrets to set aside.",
        ));
    }
    let store = crate::core::keyvault::KeyStore::standard(&dir);
    let set_aside =
        match crate::core::keystore::set_aside_locked_rows(&state.db, &dir, &store).await {
            Ok(s) => s,
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SetupSetAside,
                    format!("{e:#}"),
                ))
            }
        };
    if let Err(e) = resolve_fresh_key(&mut cfg, &state.db, &dir).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupNewKey,
            format!(
                "The locked secrets were kept in {} and removed, but a new key could not be set up \
                 ({e:#}). Restart Kronn.",
                set_aside.file
            ),
        ));
    }
    let auth_token = cfg
        .server
        .auth_token
        .clone()
        .filter(|_| cfg.server.auth_enabled && !cfg.server.auth_token_session_only);
    // KT-2355: the plugin steps a start with the new key runs (the seal).
    let secret = cfg.encryption_secret.clone();
    drop(cfg);
    crate::core::mcp_scanner::prepare_plugins_in(&state.db, secret).await;
    Json(ApiResponse::ok(StartNewKeyResponse {
        kept_file: set_aside.file,
        rows: set_aside.rows as u32,
        auth_token,
    }))
}

// ── Recovery passphrase (P2) ────────────────────────────────────────────────

#[derive(serde::Deserialize)]
pub struct SetRecoveryRequest {
    pub passphrase: String,
    /// Required to replace an existing recovery passphrase.
    #[serde(default)]
    pub current_passphrase: Option<String>,
    /// Replace the recovery passphrase without it (from before 0.14.3, or
    /// forgotten): the old file is kept and a restore still tries it.
    #[serde(default, alias = "replace_confirmed")]
    pub replace_unverified: bool,
}

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SetRecoveryResponse {
    /// The off-machine copy the user must save. With it + the passphrase, the
    /// encryption key survives total loss of the machine / keychain / data dir.
    pub recovery_code: String,
}

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RecoveryStatus {
    pub configured: bool,
    /// `recovery.key` is known (by its fingerprint) to wrap the key in use. An
    /// older blob without fingerprint, or one for another key, is `false`.
    pub matches_key: bool,
    /// No key in memory: restore is the way back (KT-1007).
    pub key_locked: bool,
    /// The retention rule keeps config.toml's copy: fewer than two persisted
    /// vault copies, or one without a verified recovery passphrase (KT-1007).
    pub key_copies_kept: bool,
    /// config.toml still carries the key (no vault could hold it, or one copy
    /// alone would remain without a recovery passphrase).
    pub config_holds_key: bool,
    /// Persisted vault copies of the key in use, at the last start.
    pub copies: u32,
    /// Key stores holding another key than the one in use (never overwritten;
    /// set a recovery passphrase before downgrading).
    pub stale_sources: Vec<String>,
    /// Key stores holding a value that is not a key.
    pub invalid_sources: Vec<String>,
    /// Stored credentials the key in use cannot decrypt (kept untouched).
    pub locked_credentials: u32,
    /// Recovery data kept from imports or a replaced recovery.key, usable by
    /// "Re-encrypt imported secrets".
    pub kept_recovery_blobs: u32,
    /// The key is in use but the stored credentials could not be loaded at
    /// start (disk full, unreadable config.toml): why, to fix before a restart.
    pub credentials_unavailable: Option<String>,
    /// recovery.key is verified for ANOTHER key: it can be replaced without
    /// its passphrase (it is kept as recovery.previous-<ts>).
    pub recovery_other_key: bool,
    /// config.toml could not be read at start and was kept aside: what and why.
    pub config_set_aside: Option<String>,
    /// Rows this start moved from a key kept only in a file (config backup,
    /// retired or corrupt config) to the key in use; the files are kept.
    pub rows_moved_from_files: Vec<String>,
    /// Such moves still to do (no durable copy yet, or a failed write):
    /// retried at the next start, nothing changed meanwhile.
    pub file_key_moves_pending: Vec<String>,
    /// Encrypted rows the key in use cannot decrypt (0 when the key is locked).
    pub undecryptable_rows: u32,
    /// Of those, rows under a kept file key that the next start moves.
    pub file_key_rows_pending: u32,
    /// Rows waiting in `locked-secrets-*.json` files (a key given up).
    pub locked_file_rows: u32,
    /// recovery.key predates 0.14.3: it can be replaced without its passphrase
    /// after a confirmation (it is kept, a restore still tries it).
    pub recovery_unverified: bool,
    /// recovery.key parses but its payload is damaged: replaced without a
    /// passphrase (kept aside).
    pub recovery_damaged: bool,
    /// Credentials config.toml still carries in clear (names only, never
    /// values): a locked or missing key at boot leaves them there (KT-1594).
    pub clear_credentials: Vec<ClearCredentialView>,
    /// The `config.toml.corrupt.*` files kept aside, each with the credentials
    /// it holds and whether the owner may delete it now (KT-1594).
    pub set_aside_files: Vec<SetAsideFileView>,
}

/// A credential found in clear in a file, without its value.
#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ClearCredentialView {
    /// `provider_key` or `auth_token`.
    pub kind: String,
    pub name: String,
    pub provider: String,
    /// The same value is in `stored_credentials` and the key in use decrypts it.
    pub verified: bool,
}

/// A set-aside `config.toml.corrupt.<ts>` and what deleting it would lose.
#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SetAsideFileView {
    pub name: String,
    pub credentials: Vec<ClearCredentialView>,
    /// The file carries an encryption key.
    pub holds_key: bool,
    /// Every credential is verified and no key or row depends on the file.
    pub deletable: bool,
    /// Why it is not deletable: `unreadable`, `sealed`, `key_locked`,
    /// `unparsed`, `unknown_value`, `unverified`, `key_needed`, `key_bound_files`,
    /// `key_check_unavailable` or `only_key_copy`.
    pub blocker: Option<String>,
}

fn credential_views(
    verdicts: Vec<(crate::core::set_aside::ClearCredential, bool)>,
) -> Vec<ClearCredentialView> {
    verdicts
        .into_iter()
        .map(|(c, verified)| ClearCredentialView {
            kind: c.kind.to_string(),
            name: c.name,
            provider: c.provider,
            verified,
        })
        .collect()
}

#[derive(serde::Deserialize)]
pub struct RestoreRecoveryRequest {
    pub passphrase: String,
    /// Optional: the saved recovery code. When omitted, the local `recovery.key`
    /// sidecar is used (works unless the whole data dir was lost).
    #[serde(default)]
    pub recovery_code: Option<String>,
}

/// GET /api/config/recovery/status — is a recovery passphrase configured?
pub(crate) async fn recovery_status(
    State(state): State<AppState>,
) -> Json<ApiResponse<RecoveryStatus>> {
    let dir = config::config_dir().ok();
    // Read under the config lock: never half-way through a rewrite of the file.
    let (key, mut status) = {
        let config = state.config.read().await;
        let key = config.encryption_secret.clone();
        let status = recovery_status_in(dir.as_deref(), key.as_deref());
        (key, status)
    };
    if let Some(k) = key.as_deref() {
        status.undecryptable_rows = crate::core::keystore::undecryptable_rows(&state.db, k)
            .await
            .unwrap_or(0) as u32;
    }
    if let Some(dir) = dir.as_deref() {
        if let Err(e) = fill_clear_credentials(&state.db, dir, key.as_deref(), &mut status).await {
            tracing::warn!("recovery status: clear credentials could not be checked: {e:#}");
        }
    }
    Json(ApiResponse::ok(status))
}

/// Credentials still in clear in config.toml, and the set-aside files with
/// the verdict on each (KT-1594).
async fn fill_clear_credentials(
    db: &crate::db::Database,
    dir: &std::path::Path,
    key: Option<&str>,
    status: &mut RecoveryStatus,
) -> anyhow::Result<()> {
    use crate::core::set_aside;
    if let Ok(text) = std::fs::read_to_string(dir.join("config.toml")) {
        let clear = set_aside::clear_credentials_in(&text);
        status.clear_credentials = credential_views(set_aside::verify(db, key, clear).await?);
    }
    // The key copies are read now, not taken from the boot report: a rekey
    // since the boot would make that stale.
    let vaults = crate::core::keyvault::KeyStore::standard(dir);
    for name in set_aside::files(dir) {
        let view = match set_aside::assess(db, dir, key, &name, &vaults).await {
            Ok(a) => SetAsideFileView {
                deletable: a.deletable(),
                blocker: a.blocker.as_ref().map(|b| b.code().to_string()),
                holds_key: a.holds_key,
                credentials: credential_views(a.credentials),
                name,
            },
            Err(e) => {
                tracing::warn!("set-aside file {name}: {e:#}");
                continue;
            }
        };
        status.set_aside_files.push(view);
    }
    Ok(())
}

/// DELETE /api/config/recovery/set-aside-files/{name} — delete a kept
/// `config.toml.corrupt.<ts>` once every credential in it is verified in the
/// encrypted store (KT-1594). Asks for the strong confirmation
/// (`SENSITIVE_DELETES`); the check is made again here, whatever the screen
/// showed.
pub(crate) async fn delete_set_aside_file(
    State(state): State<AppState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Json<ApiResponse<()>> {
    let dir = match config::config_dir() {
        Ok(d) => d,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupDirectory,
                e.to_string(),
            ))
        }
    };
    // Serializes with the writers of config and the key.
    let config = state.config.write().await;
    let key = config.encryption_secret.clone();
    let vaults = crate::core::keyvault::KeyStore::standard(&dir);
    match crate::core::set_aside::delete(&state.db, &dir, key.as_deref(), &name, &vaults).await {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupDeleteAside,
            format!("{e:#}"),
        )),
    }
}

fn recovery_status_in(dir: Option<&std::path::Path>, key: Option<&str>) -> RecoveryStatus {
    let configured = dir.is_some_and(crate::core::recovery::is_configured);
    let matches_key = match (dir, key) {
        (Some(d), Some(k)) => {
            crate::core::recovery::matches_key(d, k)
                == crate::core::recovery::RecoveryMatch::Matches
        }
        _ => false,
    };
    let report = dir
        .map(crate::core::keystore::boot_report)
        .unwrap_or_default();
    let recovery_state = match (dir, key) {
        (Some(d), Some(k)) => Some(crate::core::recovery::matches_key(d, k)),
        _ => None,
    };
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    RecoveryStatus {
        configured,
        matches_key,
        key_locked: key.is_none(),
        // The boot's actual retention decision (two copies, every column
        // readable), not a recomputation from part of its inputs.
        key_copies_kept: report.file_keeps_key,
        // Only the key in use counts: another value kept aside does not.
        config_holds_key: match (dir, key) {
            (Some(d), Some(k)) => config::retained_disk_key(d)
                .is_some_and(|kept| crate::core::keyvault::same_key(&kept, k)),
            _ => false,
        },
        credentials_unavailable: dir.and_then(crate::core::credential_store::boot_failure),
        recovery_other_key: match (dir, key) {
            (Some(d), Some(k)) => {
                crate::core::recovery::matches_key(d, k)
                    == crate::core::recovery::RecoveryMatch::OtherKey
            }
            _ => false,
        },
        config_set_aside: dir.and_then(config::set_aside_notice),
        rows_moved_from_files: report.rows_moved_from_files.clone(),
        file_key_moves_pending: report.file_key_moves_pending.clone(),
        undecryptable_rows: 0,
        file_key_rows_pending: report.file_key_rows_pending as u32,
        locked_file_rows: dir
            .map(crate::core::keystore::locked_file_rows)
            .unwrap_or(0) as u32,
        recovery_unverified: recovery_state
            == Some(crate::core::recovery::RecoveryMatch::Unverified),
        recovery_damaged: recovery_state == Some(crate::core::recovery::RecoveryMatch::Unreadable)
            && dir.and_then(crate::core::recovery::load_blob).is_some(),
        clear_credentials: Vec::new(),
        set_aside_files: Vec::new(),
        copies: report.copies as u32,
        stale_sources: names(&report.stale_sources),
        invalid_sources: names(&report.invalid_sources),
        locked_credentials: dir
            .map(crate::core::credential_store::locked_credential_count)
            .unwrap_or(0) as u32,
        kept_recovery_blobs: dir
            .map(|d| {
                crate::core::recovery::imported_blobs(d).len()
                    + crate::core::recovery::previous_blobs(d).len()
            })
            .unwrap_or(0) as u32,
    }
}

/// POST /api/config/recovery/set — wrap the active key under a passphrase and
/// return the recovery code to save. Strongly-offered, non-blocking (no wizard
/// gate). Auth-gated like the destructive endpoints (see `auth_allows`).
pub(crate) async fn set_recovery(
    State(state): State<AppState>,
    Json(req): Json<SetRecoveryRequest>,
) -> Json<ApiResponse<SetRecoveryResponse>> {
    // Its own task: a client that goes away cannot stop it between the release
    // of the file copy and the rewrite of config.toml.
    let stored = tokio::spawn(async move {
        // The write lock serializes concurrent sets: one recovery.key at a time.
        let config = state.config.write().await;
        let recovery_code = crate::core::keystore::set_recovery_passphrase(
            &config,
            &req.passphrase,
            req.current_passphrase.as_deref(),
            req.replace_unverified,
        )?;
        // The passphrase is stored either way; the file copy goes now when the
        // boot's rule allows it, and otherwise at the next start.
        if let Err(e) =
            crate::core::keystore::release_disk_copy_if_settled(&config, &state.db).await
        {
            tracing::warn!(
                "recovery: config.toml keeps its copy of the key until the next start ({e:#})"
            );
        }
        anyhow::Ok(recovery_code)
    })
    .await;
    match stored {
        Ok(Ok(recovery_code)) => Json(ApiResponse::ok(SetRecoveryResponse { recovery_code })),
        Ok(Err(e)) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupRecovery,
            e.to_string(),
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupRecovery,
            format!("the recovery passphrase task stopped: {e}"),
        )),
    }
}

/// POST /api/config/recovery/restore — restore the encryption key from a
/// passphrase (+ optional saved recovery code) when the token subsystem is
/// locked. Verifies the recovered key actually decrypts this instance's data,
/// then mirrors it back into the keychain/sidecar. Auth-gated.
pub(crate) async fn restore_recovery(
    State(state): State<AppState>,
    Json(req): Json<RestoreRecoveryRequest>,
) -> Json<ApiResponse<()>> {
    let dir = match config::config_dir() {
        Ok(d) => d,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupDirectory,
                e.to_string(),
            ))
        }
    };
    let store = crate::core::keyvault::KeyStore::standard(&dir);
    let mut config = state.config.write().await;
    match crate::core::keystore::recover_with_passphrase(
        &mut config,
        &state.db,
        &store,
        &req.passphrase,
        req.recovery_code.as_deref(),
        &dir,
    )
    .await
    {
        Ok(outcome) => {
            // The key is back: load the stored credentials it unlocks, keeping
            // the operator's session token and whether auth is on.
            let session_token = config
                .server
                .auth_token
                .clone()
                .filter(|_| config.server.auth_token_session_only);
            let booted = crate::core::credential_store::boot(
                &mut config,
                state.db.clone(),
                &dir,
                &outcome,
                session_token.as_deref(),
                crate::core::credential_store::BootMode::Restore,
            )
            .await;
            match &booted {
                Err(e) => {
                    tracing::error!("Credential store after key restore: {e:#}");
                    // The status and the locked screen then say "fix and restart".
                    crate::core::credential_store::record_boot_failure(
                        &dir,
                        Some(format!("{e:#}")),
                    );
                }
                Ok(_) => {
                    // Loaded now: a failure recorded at start no longer applies.
                    crate::core::credential_store::record_boot_failure(&dir, None);
                    if config.server.auth_token.is_some() {
                        config.server.auth_locked = false;
                    }
                }
            }
            // KT-2355: the key is in place either way: the plugin steps a start
            // with it runs (the seal).
            let secret = config.encryption_secret.clone();
            drop(config);
            crate::core::mcp_scanner::prepare_plugins_in(&state.db, secret).await;
            match booted {
                Err(e) => Json(ApiResponse::err_coded(
                    ApiErrorCode::SetupRestored,
                    format!(
                        "The key was restored, but loading the stored credentials failed: {e:#}. \
                         Restart Kronn; nothing was deleted."
                    ),
                )),
                Ok(_) => Json(ApiResponse::ok(())),
            }
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupRestore,
            e.to_string(),
        )),
    }
}

/// What `POST /api/config/recovery/reencrypt` did.
#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ReencryptResponse {
    pub rewritten: u32,
    pub already_current: u32,
    pub untouched: u32,
    /// Rows put back from the files kept when a key was given up.
    pub restored_from_files: u32,
    /// KT-2355 — the plugins made readable whose env no launch may carry: named,
    /// never approved, to be corrected in their configuration.
    pub invalid_env: Vec<String>,
}

/// POST /api/config/recovery/reencrypt — re-encrypt secrets imported from
/// another machine under THIS instance's key, with that machine's recovery
/// passphrase (+ optional code; the newest imported blob otherwise). The
/// instance key never changes. Auth-gated like the destructive endpoints.
pub async fn reencrypt_imported(
    State(state): State<AppState>,
    Json(req): Json<RestoreRecoveryRequest>,
) -> Json<ApiResponse<ReencryptResponse>> {
    let dir = match config::config_dir() {
        Ok(d) => d,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupDirectory,
                e.to_string(),
            ))
        }
    };
    let mut config = state.config.write().await;
    match crate::core::keystore::reencrypt_imported(
        &config,
        &state.db,
        &req.passphrase,
        req.recovery_code.as_deref(),
        &dir,
    )
    .await
    {
        Ok(r) => {
            // Rows put back but not loaded yet: no save may delete them.
            crate::core::credential_store::preserve_rows(&dir, &r.locked.credentials);
            if r.rewritten > 0 || r.restored_from_files > 0 {
                // Stored credentials may be among the rewritten rows: reload the
                // store so they appear now, not after a restart.
                let outcome = crate::core::keystore::KeyOutcome::Resolved {
                    source: "reencrypt",
                };
                let session = config
                    .server
                    .auth_token
                    .clone()
                    .filter(|_| config.server.auth_token_session_only);
                if let Err(e) = crate::core::credential_store::boot(
                    &mut config,
                    state.db.clone(),
                    &dir,
                    &outcome,
                    session.as_deref(),
                    crate::core::credential_store::BootMode::Restore,
                )
                .await
                {
                    crate::core::credential_store::record_boot_failure(
                        &dir,
                        Some(format!("{e:#}")),
                    );
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::SetupReencrypted,
                        format!(
                            "The secrets were re-encrypted, but reloading the stored credentials \
                             failed ({e:#}): restart Kronn to load them."
                        ),
                    ));
                }
                crate::core::credential_store::record_boot_failure(&dir, None);
                if config.server.auth_token.is_some() {
                    config.server.auth_locked = false;
                }
            }
            // Loaded (or nothing to load): the kept files are done.
            crate::core::keystore::mark_locked_files_restored(&r.locked.files_done);
            Json(ApiResponse::ok(ReencryptResponse {
                rewritten: r.rewritten as u32,
                already_current: r.already_current as u32,
                untouched: r.untouched as u32,
                restored_from_files: r.restored_from_files as u32,
                invalid_env: r.invalid_env,
            }))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SetupReencrypt,
            e.to_string(),
        )),
    }
}

// ── Open URL in system browser ─────────────────────────────────────────────

#[derive(serde::Deserialize)]
pub struct OpenUrlRequest {
    pub url: String,
}

/// POST /api/open-url — open a URL in the system default browser.
/// Used by the Tauri desktop app where webview doesn't handle target="_blank".
/// In Docker mode this is a no-op (no desktop to open).
pub(crate) async fn open_url(Json(req): Json<OpenUrlRequest>) -> Json<ApiResponse<()>> {
    if !req.url.starts_with("http://") && !req.url.starts_with("https://") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupScheme,
            "Only http/https URLs are allowed",
        ));
    }
    // Test binaries must never launch a real browser: the integration suite
    // exercises this endpoint's contract, and on macOS the real open()
    // popped an example.com tab at every `cargo test` run.
    if crate::core::config::in_test_binary() {
        tracing::info!("open-url suppressed in a test binary: {}", req.url);
        return Json(ApiResponse::ok(()));
    }
    match crate::core::cmd::open_in_system(&req.url) {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => {
            tracing::warn!("Failed to open URL '{}': {}", req.url, e);
            Json(ApiResponse::err_coded(
                ApiErrorCode::SetupOpen,
                format!("Failed to open URL: {}", e),
            ))
        }
    }
}

// ─── Directory browser ───────────────────────────────────────────

/// Browse paths reachable by the server; browser folder inputs provide only
/// relative names and cannot describe container mounts.
const BROWSE_MAX_ENTRIES: usize = 500;

/// Top-level directories that hold an operating system, never somebody's
/// repositories. Browsing does not offer them, and does not walk into them.
#[cfg(unix)]
const SYSTEM_TOP_LEVEL: &[&str] = &[
    "Applications",
    "Library",
    "System",
    "bin",
    "boot",
    "cores",
    "dev",
    "etc",
    "lib",
    "lib32",
    "lib64",
    "libx32",
    "lost+found",
    "private",
    "proc",
    "root",
    "run",
    "sbin",
    "snap",
    "sys",
    "tmp",
    "usr",
    "var",
];

/// Whether a top-level directory belongs to the operating system rather than to
/// somebody's work. What is left is exactly what a mount shows up as:
/// `/workspace`, `/mnt`, `/media`, `/data`.
#[cfg(unix)]
fn is_system_top_level(name: &str) -> bool {
    name.starts_with('.') || SYSTEM_TOP_LEVEL.contains(&name)
}

/// Where browsing may start: the user's home, what Docker mounted, whatever is
/// already configured, and every top-level directory that is not the system's.
/// `/workspace` becomes reachable this way without anyone typing it.
///
/// Every root is expressed as Kronn reaches it, so a container path is what
/// comes back and what gets stored — `resolve_host_path` leaves it alone.
pub(crate) fn browse_roots(configured: &[String]) -> Vec<BrowseRoot> {
    let mut roots: Vec<BrowseRoot> = Vec::new();
    let mut push = |label: &str, path: std::path::PathBuf| {
        let Ok(resolved) = path.canonicalize() else {
            return;
        };
        if !resolved.is_dir() {
            return;
        }
        let as_text = resolved.display().to_string();
        if roots.iter().any(|r: &BrowseRoot| r.path == as_text) {
            return;
        }
        roots.push(BrowseRoot {
            label: label.to_string(),
            path: as_text,
        });
    };

    if let Some(home) = directories::UserDirs::new() {
        push("Dossier personnel", home.home_dir().to_path_buf());
    }
    if let Ok(host_home) = crate::core::child_env::var("KRONN_HOST_HOME") {
        push(
            "Dossier personnel (hôte)",
            crate::core::scanner::resolve_host_path(&host_home),
        );
    }
    for path in configured {
        push(
            "Déjà configuré",
            crate::core::scanner::resolve_host_path(path),
        );
    }

    #[cfg(unix)]
    {
        // What is actually mounted shows up here: under Docker, `/workspace`
        // and `/host-home` are top-level entries like any other.
        if let Ok(entries) = std::fs::read_dir("/") {
            let mut tops: Vec<std::path::PathBuf> = entries
                .filter_map(Result::ok)
                .filter(|e| !is_system_top_level(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            tops.sort();
            for top in tops {
                let label = top
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                push(&label, top);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for letter in b'A'..=b'Z' {
            push(
                &format!("{}:", letter as char),
                std::path::PathBuf::from(format!("{}:\\", letter as char)),
            );
        }
        for wsl_home in crate::api::projects::discover_wsl_homes() {
            push("WSL", std::path::PathBuf::from(wsl_home));
        }
    }

    roots
}

/// A path is browsable only inside one of the roots. Comparison happens after
/// canonicalization, so a symlink or a `..` cannot walk out of one.
fn inside_a_root(path: &std::path::Path, roots: &[BrowseRoot]) -> bool {
    roots.iter().any(|root| {
        let root = std::path::Path::new(&root.path);
        path == root || path.starts_with(root)
    })
}

#[derive(serde::Deserialize)]
pub struct BrowseQuery {
    pub path: Option<String>,
}

/// The listing itself, independent of any server state so it can be tested
/// without one. Refusals come back as a message the wizard can show as is.
pub(crate) fn listing_for(
    requested: &str,
    roots: Vec<BrowseRoot>,
) -> Result<BrowseListing, String> {
    let mapped = crate::core::scanner::resolve_host_path(requested);
    let resolved = mapped
        .canonicalize()
        .map_err(|_| format!("Kronn cannot find `{requested}`"))?;
    if !resolved.is_dir() {
        return Err(format!("`{requested}` is not a directory"));
    }
    // After canonicalization, so neither a symlink nor a `..` walks out.
    if !inside_a_root(&resolved, &roots) {
        return Err(format!(
            "`{requested}` is outside the folders Kronn can browse"
        ));
    }

    let unreadable = |error| format!("Kronn cannot read `{requested}`: {error}");
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(&resolved)
        .map_err(unreadable)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(unreadable)?
        .into_iter()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    names.sort();
    let truncated = names.len() > BROWSE_MAX_ENTRIES;
    names.truncate(BROWSE_MAX_ENTRIES);
    let entries: Vec<BrowseEntry> = names
        .into_iter()
        .map(|path| BrowseEntry {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            is_repository: path.join(".git").exists(),
            path: path.display().to_string(),
        })
        .collect();

    let parent = resolved
        .parent()
        .filter(|p| inside_a_root(p, &roots))
        .map(|p| p.display().to_string());

    Ok(BrowseListing {
        path: resolved.display().to_string(),
        parent,
        roots,
        entries,
        truncated,
    })
}

/// GET /api/setup/browse[?path=...]
///
/// Without a path: the roots alone. With one: its subdirectories, one level,
/// capped, and refused outright when it falls outside every root.
pub async fn browse(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<BrowseQuery>,
) -> Json<ApiResponse<BrowseListing>> {
    let configured = state.config.read().await.scan.paths.clone();
    let roots = browse_roots(&configured);

    let Some(requested) = query
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    else {
        return Json(ApiResponse::ok(BrowseListing {
            path: String::new(),
            parent: None,
            roots,
            entries: Vec::new(),
            truncated: false,
        }));
    };

    match listing_for(&requested, roots) {
        Ok(listing) => Json(ApiResponse::ok(listing)),
        Err(message) => Json(ApiResponse::err_coded(ApiErrorCode::SetupBrowse, message)),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::config;
    use serial_test::serial;

    // ─── Codex auth.json sync ───────────────────────────────────

    fn codex_auth_json(dir: &tempfile::TempDir) -> std::path::PathBuf {
        dir.path().join(".codex").join("auth.json")
    }

    #[test]
    fn codex_sync_keeps_a_chatgpt_login_mode_and_its_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = codex_auth_json(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"auth_mode":"chatgpt","tokens":{"refresh_token":"rt-é"}}"#,
        )
        .unwrap();

        sync_codex_auth_at(&path, Some("sk-test")).unwrap();

        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["auth_mode"], "chatgpt");
        assert_eq!(v["tokens"]["refresh_token"], "rt-é");
        assert_eq!(v["OPENAI_API_KEY"], "sk-test");

        // Removing our key leaves the login exactly as the user had it.
        sync_codex_auth_at(&path, None).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["auth_mode"], "chatgpt");
        assert!(v.get("OPENAI_API_KEY").is_none());
    }

    #[test]
    fn codex_sync_creates_an_owner_only_apikey_file_and_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = codex_auth_json(&dir);

        sync_codex_auth_at(&path, Some("sk-test")).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["auth_mode"], "apikey");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "no temp file left: {leftovers:?}");

        sync_codex_auth_at(&path, None).unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
    #[test]
    fn codex_sync_failure_leaves_the_original_byte_identical() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = codex_auth_json(&dir);
        let codex_dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&codex_dir).unwrap();
        let original = br#"{"auth_mode":"chatgpt","tokens":{"refresh_token":"keep"}}"#;
        std::fs::write(&path, original).unwrap();
        // A read-only directory makes the temp file impossible to create.
        std::fs::set_permissions(&codex_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(codex_dir.join("probe"), b"x").is_ok() {
            // Running as root: permissions are not enforced, nothing to prove.
            std::fs::set_permissions(&codex_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }

        let result = sync_codex_auth_at(&path, Some("sk-test"));
        let after = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&codex_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(result.is_err());
        assert_eq!(after, original);
    }

    // ─── Directory browser ──────────────────────────────────────

    /// A mount is a top-level directory like any other. This is what makes
    /// `/workspace` reachable in a Docker install without anyone typing it,
    /// while the operating system's own directories stay out of the way.
    #[cfg(unix)] // asserts POSIX mount points and system roots (/etc, /usr, /proc)
    #[test]
    fn a_mount_point_is_offered_and_the_system_is_not() {
        for monte in [
            "workspace",
            "mnt",
            "media",
            "data",
            "srv",
            "host-home",
            "Users",
        ] {
            assert!(!is_system_top_level(monte), "`{monte}` doit être proposé");
        }
        for systeme in [
            "etc", "usr", "proc", "sys", "dev", "System", "private", ".Trash",
        ] {
            assert!(
                is_system_top_level(systeme),
                "`{systeme}` ne doit pas être proposé"
            );
        }
    }

    fn racine(chemin: &std::path::Path) -> Vec<BrowseRoot> {
        vec![BrowseRoot {
            label: "test".into(),
            path: chemin.canonicalize().unwrap().display().to_string(),
        }]
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[test]
    fn an_unreadable_directory_is_an_error_not_an_empty_listing() {
        use std::os::unix::fs::PermissionsExt;

        // Root bypasses permission bits, so this fixture cannot deny it access.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let denied = root.path().join("unreadable");
        std::fs::create_dir(&denied).unwrap();
        let permissions = std::fs::metadata(&denied).unwrap().permissions();
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = listing_for(&denied.display().to_string(), racine(root.path()));
        // Restore access even if the assertion below fails, so TempDir can clean up.
        std::fs::set_permissions(&denied, permissions).unwrap();
        let error = result.expect_err("a permission failure must remain visible");
        assert!(error.contains("cannot read"), "{error}");
        assert!(error.contains("unreadable"), "{error}");
    }

    /// The shape that started the ticket: repositories under
    /// `<racine>/git/<organisation>/<dépôt>`, nowhere near a home directory.
    #[test]
    fn browsing_names_the_repositories_it_sees() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("git/agaches/depot/.git")).unwrap();
        std::fs::create_dir_all(root.path().join("git/onepoint")).unwrap();

        let listing = listing_for(
            &root.path().join("git").display().to_string(),
            racine(root.path()),
        )
        .expect("le dossier est dans la racine");
        let noms: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(noms, vec!["agaches", "onepoint"]);
        assert!(!listing.entries[0].is_repository, "agaches est un dossier");

        let dedans = listing_for(&listing.entries[0].path, racine(root.path())).unwrap();
        assert_eq!(dedans.entries.len(), 1);
        assert!(
            dedans.entries[0].is_repository,
            "depot porte un .git: {:?}",
            dedans.entries
        );
    }

    #[test]
    fn listing_names_a_missing_folder_and_a_file_in_english() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("entry");
        let requested = path.display().to_string();
        let lookup = || listing_for(&requested, racine(root.path())).unwrap_err();
        assert_eq!(lookup(), format!("Kronn cannot find `{requested}`"));
        std::fs::write(&path, "file").unwrap();
        assert_eq!(lookup(), format!("`{requested}` is not a directory"));
    }

    /// A root is a directory, not a text prefix: `/work` does not open
    /// `/workspace`. `Path::starts_with` compares components, and this pins it
    /// so a later rewrite in terms of strings fails here.
    #[test]
    fn a_shared_name_prefix_is_not_a_root() {
        let parent = tempfile::tempdir().unwrap();
        let court = parent.path().join("work");
        let long = parent.path().join("workspace");
        std::fs::create_dir_all(court.join("rien")).unwrap();
        std::fs::create_dir_all(long.join("depot/.git")).unwrap();

        let refus = listing_for(&long.display().to_string(), racine(&court))
            .expect_err("`workspace` is outside `work`");
        assert!(refus.contains("outside the folders"), "{refus}");
    }

    /// Browsing stops at the roots. A path outside them is refused with a
    /// message, not served.
    #[test]
    fn a_path_outside_every_root_is_refused() {
        let dedans = tempfile::tempdir().unwrap();
        let dehors = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dehors.path().join("secret")).unwrap();

        let refus = listing_for(&dehors.path().display().to_string(), racine(dedans.path()))
            .expect_err("hors racine");
        assert!(refus.contains("outside the folders"), "{refus}");
    }

    /// And a symlink is not a way around it: the check happens after
    /// canonicalization, so the link's target is what is judged.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_symlink_does_not_walk_out_of_a_root() {
        let dedans = tempfile::tempdir().unwrap();
        let dehors = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dehors.path().join("secret")).unwrap();
        std::os::unix::fs::symlink(dehors.path(), dedans.path().join("evasion")).unwrap();

        let refus = listing_for(
            &dedans.path().join("evasion").display().to_string(),
            racine(dedans.path()),
        )
        .expect_err("le lien sort de la racine");
        assert!(refus.contains("outside the folders"), "{refus}");
    }

    /// `..` likewise: it resolves before the check.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_parent_reference_does_not_walk_out_of_a_root() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("git")).unwrap();

        let refus = listing_for(
            &root.path().join("git/../../..").display().to_string(),
            racine(root.path()),
        )
        .expect_err("remonte au-dessus de la racine");
        assert!(
            refus.contains("outside the folders") || refus.contains("cannot find"),
            "{refus}"
        );
    }

    /// A directory with more entries than the cap is served cut, and says so.
    #[test]
    fn a_very_wide_directory_is_capped_and_says_so() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..BROWSE_MAX_ENTRIES + 10 {
            std::fs::create_dir(root.path().join(format!("d{n:04}"))).unwrap();
        }

        let listing = listing_for(&root.path().display().to_string(), racine(root.path())).unwrap();
        assert_eq!(listing.entries.len(), BROWSE_MAX_ENTRIES);
        assert!(listing.truncated, "la coupe doit être annoncée");
    }

    /// The parent is offered only while it stays inside a root, so the wizard
    /// cannot climb out by following it.
    #[test]
    fn the_parent_is_offered_only_inside_a_root() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("git/agaches")).unwrap();

        let profond = listing_for(
            &root.path().join("git/agaches").display().to_string(),
            racine(root.path()),
        )
        .unwrap();
        assert!(profond.parent.is_some(), "on peut remonter vers git/");

        let sommet = listing_for(&root.path().display().to_string(), racine(root.path())).unwrap();
        assert!(
            sommet.parent.is_none(),
            "la racine n'a pas de parent offert"
        );
    }

    /// A path the user already configured is a root, whatever it is — that is
    /// how somebody who typed `/workspace` once keeps browsing it.
    #[test]
    fn a_configured_path_becomes_a_root() {
        let ailleurs = tempfile::tempdir().unwrap();
        let attendu = ailleurs
            .path()
            .canonicalize()
            .unwrap()
            .display()
            .to_string();

        let roots = browse_roots(&[ailleurs.path().display().to_string()]);
        assert!(
            roots.iter().any(|r| r.path == attendu),
            "le chemin configuré est proposé: {roots:?}"
        );
    }

    // ─── db-usage: where the weight actually is ──────────────────────────

    fn weighted_db() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE runs(id INTEGER PRIMARY KEY, payload TEXT);
             CREATE INDEX idx_runs_payload ON runs(payload);
             CREATE TABLE notes(id INTEGER PRIMARY KEY, body TEXT);",
        )
        .unwrap();
        // Few rows, much weight — against many rows, little weight. This is the
        // exact shape a row count cannot see, and the reason the chart exists.
        for i in 0..40 {
            conn.execute(
                "INSERT INTO runs(id, payload) VALUES (?1, ?2)",
                rusqlite::params![i, "x".repeat(20_000)],
            )
            .unwrap();
        }
        for i in 0..4_000 {
            conn.execute(
                "INSERT INTO notes(id, body) VALUES (?1, ?2)",
                rusqlite::params![i, "short"],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn usage_ranks_by_weight_not_by_row_count() {
        let usage = measure_db_usage(&weighted_db(), 123, 45).unwrap();

        let first = &usage.tables[0];
        assert_eq!(first.name, "runs", "the heaviest table leads");
        assert_eq!(first.rows, 40);

        let notes = usage
            .tables
            .iter()
            .find(|t| t.name == "notes")
            .expect("every table is reported");
        assert_eq!(notes.rows, 4_000);
        assert!(
            first.bytes > notes.bytes,
            "40 fat rows ({} B) must outrank 4 000 thin ones ({} B) — ranking by \
             count is precisely the mistake this endpoint exists to correct",
            first.bytes,
            notes.bytes,
        );
    }

    #[test]
    fn the_size_only_measure_skips_the_table_walk() {
        let usage = measure_db_size(&weighted_db(), 123, 45).unwrap();
        assert_eq!((usage.file_bytes, usage.wal_bytes), (123, 45));
        assert!(usage.tables.is_empty());
    }

    // KT-2103 S4, N3 — turning the switch off flips what launches read first:
    // rows that cannot be written then stop everything running and say so.
    // The switch's success path saves config.toml: KRONN_DATA_DIR is set here,
    // not inherited from the developer's shell (CI does not set it).
    #[tokio::test]
    #[serial_test::serial]
    async fn a_switch_off_whose_rows_fail_is_off_and_stops_everything() {
        with_data_dir(|_| async {
            let tmp = tempfile::TempDir::new().unwrap();
            let db = std::sync::Arc::new(
                crate::db::Database::open_path(&tmp.path().join("switch.db")).unwrap(),
            );
            let state = AppState::new_defaults(
                std::sync::Arc::new(tokio::sync::RwLock::new(config::default_config())),
                db.clone(),
                crate::DEFAULT_MAX_CONCURRENT_AGENTS,
            );
            let claude = crate::models::AgentType::ClaudeCode;
            state
                .config
                .write()
                .await
                .agents
                .set_full_access(&claude, true)
                .unwrap();
            let token = tokio_util::sync::CancellationToken::new();
            state
                .cancel_registry
                .lock()
                .unwrap()
                .insert("a-turn".into(), token.clone());
            db.with_conn(|conn| {
                conn.execute_batch("DROP TABLE trust_agent_levels")?;
                Ok(())
            })
            .await
            .unwrap();
            let (_, reply) = set_agent_access(
                State(state.clone()),
                crate::api::trust::Confirm::on(crate::core::trust_proof::Channel::Ui),
                Json(crate::models::SetAgentAccessRequest {
                    agent: claude.clone(),
                    full_access: false,
                    acknowledged_risks: false,
                }),
            )
            .await;
            assert!(!reply.0.success);
            assert_eq!(reply.0.error_code.as_deref(), Some("setup_level_off"));
            assert!(!state.config.read().await.agents.full_access_for(&claude));
            assert!(token.is_cancelled());
        })
        .await;
    }

    #[tokio::test]
    async fn a_switch_off_whose_config_is_not_saved_still_lowers_and_stops() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = std::sync::Arc::new(
            crate::db::Database::open_path(&tmp.path().join("switch.db")).unwrap(),
        );
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(config::default_config())),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let codex = crate::models::AgentType::Codex;
        // The switch was on: its migration row lifts Codex to Accès complet.
        crate::api::trust::apply_legacy_switch(
            &state,
            &codex,
            true,
            Some(crate::api::trust::SwitchGated::for_tests()),
        )
        .await
        .unwrap();
        let (_, reply) = switch_off_after_save(&state, &codex, Err("disk full".into())).await;
        assert!(!reply.0.success);
        assert_eq!(reply.0.error_code.as_deref(), Some("setup_switch_off"));
        assert!(reply.0.error.unwrap().contains("disk full"));
        let agent = codex.clone();
        let level = db
            .with_read_conn(move |conn| {
                crate::core::access_launch::level_for(
                    conn,
                    &crate::db::trust::TrustOrigin::default(),
                    &agent,
                    false,
                )
            })
            .await
            .unwrap();
        assert_ne!(level.0, crate::models::TrustLevel::Full);
    }

    #[tokio::test]
    async fn db_usage_answers_while_the_write_connection_is_held() {
        // The walk takes seconds on a large file; on the write connection it
        // stalled every request queued behind it (KT-1148).
        let tmp = tempfile::TempDir::new().unwrap();
        let db = std::sync::Arc::new(
            crate::db::Database::open_path(&tmp.path().join("usage.db")).unwrap(),
        );
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(config::default_config())),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let (locked_tx, locked_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer = tokio::spawn(async move {
            db.with_conn(move |_conn| {
                let _ = locked_tx.send(());
                let _ = release_rx.recv_timeout(std::time::Duration::from_secs(20));
                Ok(())
            })
            .await
        });
        locked_rx.await.unwrap();

        for tables in [true, false] {
            let answer = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                db_usage(
                    State(state.clone()),
                    axum::extract::Query(DbUsageQuery { tables }),
                ),
            )
            .await;
            let Ok(Json(response)) = answer else {
                let _ = release_tx.send(());
                panic!("db-usage (tables={tables}) waited for the write connection");
            };
            let usage = response.data.expect("db usage");
            assert!(usage.file_bytes > 0);
            assert_eq!(usage.tables.is_empty(), !tables);
        }
        let _ = release_tx.send(());
        writer.await.unwrap().unwrap();
    }

    #[test]
    fn an_index_weighs_against_the_table_it_indexes() {
        // An index is reclaimed by deleting the rows, so its weight belongs to
        // them. Reported apart as well, so a fat index is still visible as one.
        let usage = measure_db_usage(&weighted_db(), 0, 0).unwrap();
        let runs = usage.tables.iter().find(|t| t.name == "runs").unwrap();

        assert!(runs.index_bytes > 0, "idx_runs_payload is not free");
        assert!(
            runs.bytes > runs.index_bytes,
            "and it is not the whole table"
        );
        assert!(
            !usage.tables.iter().any(|t| t.name == "idx_runs_payload"),
            "an index must never appear as a table of its own",
        );
    }

    #[test]
    fn file_and_wal_are_reported_apart() {
        // A checkpoint empties the WAL without anything being purged. Folding
        // it into the total would read as a database that shrank on its own.
        let usage = measure_db_usage(&weighted_db(), 7_000, 140).unwrap();
        assert_eq!(usage.file_bytes, 7_000);
        assert_eq!(usage.wal_bytes, 140);
    }

    #[test]
    fn freed_pages_are_reported_so_a_purge_that_frees_nothing_is_visible() {
        // Deleting rows returns pages to the freelist, not to the filesystem.
        // Without this an operator purges, sees the same file size, and
        // concludes the purge did nothing.
        let conn = weighted_db();
        assert_eq!(
            measure_db_usage(&conn, 0, 0).unwrap().free_bytes,
            0,
            "nothing is free before the delete",
        );
        conn.execute("DELETE FROM runs", []).unwrap();
        assert!(
            measure_db_usage(&conn, 0, 0).unwrap().free_bytes > 0,
            "the pages a delete frees must be visible",
        );
    }

    // ─── extract_zip decompressed caps (passe D: zip bomb) ────────────────

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in entries {
                w.start_file(*name, opts).unwrap();
                w.write_all(bytes).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn extract_zip_refuses_oversized_decompressed_entries() {
        // A tiny COMPRESSED upload can hide megabytes of zeros — the
        // route-layer 512 MiB body limit never sees the decompressed size.
        let data = serde_json::to_vec(&empty_export()).unwrap();
        let bomb_key = vec![b' '; (ZIP_CAP_RECOVERY_KEY + 1024) as usize];
        let bytes = zip_with(&[("data.json", &data), ("recovery.key", &bomb_key)]);
        let err = extract_zip(&bytes).expect_err("oversized recovery.key must refuse");
        assert!(err.contains("zip bomb"), "{err}");

        let bomb_cfg = vec![b' '; (ZIP_CAP_CONFIG_TOML + 1024) as usize];
        let bytes = zip_with(&[("data.json", &data), ("config.toml", &bomb_cfg)]);
        let err = extract_zip(&bytes).expect_err("oversized config.toml must refuse");
        assert!(err.contains("zip bomb"), "{err}");

        // Within caps → the archive still imports (the damaged recovery entry
        // is passed on for persist_imported_recovery to report, C3-20).
        let bytes = zip_with(&[("data.json", &data), ("recovery.key", b"not-a-code")]);
        let (export, cfg, key, _) = extract_zip(&bytes).expect("valid archive imports");
        assert_eq!(export.version, crate::models::db::CURRENT_EXPORT_VERSION);
        assert!(cfg.is_none());
        assert_eq!(key.as_deref(), Some("not-a-code"));
    }

    // ─── export round-trip (v5 fields: QP versions + rejection counters) ─────

    #[tokio::test]
    async fn current_export_round_trips_qp_versions_and_rejection_counters() {
        let mk_state = || async {
            let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
            let cfg = std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            ));
            crate::AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
        };
        let source = mk_state().await;

        // Seed: one QP + one snapshot version + one armed rejection counter.
        source
            .db
            .with_conn(|conn| {
                let qp: crate::models::QuickPrompt = serde_json::from_value(serde_json::json!({
                    "id": "qp-1", "name": "QP", "icon": "x", "prompt_template": "T {{v}}",
                    "variables": [], "agent": "ClaudeCode", "project_id": null,
                    "skill_ids": [], "profile_ids": [], "directive_ids": [],
                    "tier": "default", "description": "",
                    "created_at": chrono::Utc::now().to_rfc3339(),
                    "updated_at": chrono::Utc::now().to_rfc3339(),
                }))
                .unwrap();
                // insert_quick_prompt auto-snapshots version 1; a second snapshot
                // gives the lineage a real history to round-trip.
                crate::db::quick_prompts::insert_quick_prompt(conn, &qp)?;
                crate::db::quick_prompts::snapshot_quick_prompt_version(conn, &qp)?;
                crate::db::learnings::record_rejection(conn, "hash-1", "too vague")?;
                crate::db::learnings::record_rejection(conn, "hash-1", "too vague")?;
                Ok(())
            })
            .await
            .unwrap();

        let export = build_export(&source).await.expect("export");
        assert_eq!(
            export.version,
            crate::models::db::CURRENT_EXPORT_VERSION,
            "the current exporter must advertise the current bundle schema"
        );
        assert_eq!(
            export.quick_prompt_versions.len(),
            2,
            "version lineage exported"
        );
        assert_eq!(export.learning_rejections.len(), 1);
        assert_eq!(
            export.learning_rejections[0].count, 2,
            "cumulative count exported"
        );

        // Import into a FRESH instance — both tables restored verbatim.
        let target = mk_state().await;
        do_import_db(&target, &export, ContextBlobs::default())
            .await
            .expect("import");
        let (versions, rej_count) = target
            .db
            .with_conn(|conn| {
                let v = crate::db::quick_prompts::list_quick_prompt_versions(conn, "qp-1")?;
                let c = crate::db::learnings::rejection_count(conn, "hash-1")?;
                Ok((v, c))
            })
            .await
            .unwrap();
        assert_eq!(versions.len(), 2, "version history survives the migration");
        assert_eq!(
            versions[0].version_index, 2,
            "newest first, indices preserved verbatim"
        );
        assert_eq!(rej_count, 2, "anti-repetition threshold stays armed");
    }

    /// A plugin with a stored credential, on a fresh instance keyed by `secret`.
    async fn access_policy_state(secret: &str, base_url: &str) -> crate::AppState {
        use crate::models::*;
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let mut config = crate::core::config::default_config();
        config.encryption_secret = Some(secret.to_string());
        let state = crate::AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(config)),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let env = std::collections::HashMap::from([("TOKEN".to_string(), "kt1026-t".to_string())]);
        let encrypted = crate::db::mcps::encrypt_env(&env, secret).unwrap();
        let plugin = McpServer {
            id: "custom-notes".into(),
            name: "Notes".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: base_url.into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "TOKEN".into(),
                },
                endpoints: vec![ApiEndpoint {
                    method: "GET".into(),
                    path: "/users/me".into(),
                    description: String::new(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        state
            .db
            .with_conn(move |conn| {
                crate::db::mcps::upsert_server(conn, &plugin)?;
                crate::db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        id: "cfg-notes".into(),
                        server_id: "custom-notes".into(),
                        label: "Notes".into(),
                        env_keys: vec!["TOKEN".into()],
                        env_encrypted: encrypted,
                        args_override: None,
                        is_global: true,
                        include_general: true,
                        config_hash: "kt1026".into(),
                        project_ids: Vec::new(),
                        host_sync: HostSyncMode::None,
                    },
                )
            })
            .await
            .unwrap();
        state
    }

    #[tokio::test]
    async fn export_round_trips_access_policies_and_the_restore_still_refuses() {
        use crate::models::*;
        use wiremock::{matchers::any, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let secret = crate::core::crypto::generate_secret();
        let source = access_policy_state(&secret, &server.uri()).await;
        let blocked = ApiAccessPolicy {
            access: ApiAccessRule::Blocked,
            endpoints: vec![],
        };
        let stored = blocked.clone();
        source
            .db
            .with_conn(move |conn| {
                crate::db::api_access_policies::set(conn, "custom-notes", &stored)
            })
            .await
            .unwrap();
        let export = build_export(&source).await.expect("export");
        assert_eq!(export.version, crate::models::db::CURRENT_EXPORT_VERSION);
        let json = serde_json::to_string(&export).unwrap();
        let export: DbExport = serde_json::from_str(&json).unwrap();

        let target = access_policy_state(&secret, &server.uri()).await;
        do_import_db(&target, &export, ContextBlobs::default())
            .await
            .expect("import");
        let restored = target
            .db
            .with_conn(|conn| crate::db::api_access_policies::get(conn, "custom-notes"))
            .await
            .unwrap();
        assert_eq!(restored, Some(blocked));

        let step = WorkflowStep {
            name: "call".into(),
            step_type: StepType::ApiCall,
            api_plugin_slug: Some("custom-notes".into()),
            api_config_id: Some("cfg-notes".into()),
            api_endpoint_path: Some("/users/me".into()),
            api_max_retries: Some(0),
            ..WorkflowStep::default()
        };
        let outcome = crate::workflows::api_call_executor::execute_api_call_step_with_db(
            &step,
            None,
            &target,
            &crate::workflows::template::TemplateContext::new(),
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
            &crate::core::api_access::ApiCaller::unidentified_agent(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("Access policy"),
            "{}",
            outcome.result.output
        );
        assert_eq!(
            server.received_requests().await.unwrap_or_default().len(),
            0
        );
    }

    #[tokio::test]
    async fn an_older_export_keeps_local_access_policies() {
        use crate::models::*;
        let secret = crate::core::crypto::generate_secret();
        let state = access_policy_state(&secret, "https://api.example.com").await;
        let local = ApiAccessPolicy {
            access: ApiAccessRule::LocalOnly,
            endpoints: vec![],
        };
        let stored = local.clone();
        state
            .db
            .with_conn(move |conn| {
                crate::db::api_access_policies::set(conn, "custom-notes", &stored)
            })
            .await
            .unwrap();
        // A v6 archive has no `api_access_policies` field at all.
        let mut old = serde_json::to_value(empty_export()).unwrap();
        old.as_object_mut().unwrap().remove("api_access_policies");
        old["version"] = serde_json::json!(6);
        let old: DbExport = serde_json::from_value(old).unwrap();
        assert!(old.api_access_policies.is_none());
        do_import_db(&state, &old, ContextBlobs::default())
            .await
            .expect("v6 import");
        let kept = state
            .db
            .with_conn(|conn| crate::db::api_access_policies::get(conn, "custom-notes"))
            .await
            .unwrap();
        assert_eq!(kept, Some(local));
    }

    #[tokio::test]
    async fn export_round_trips_assistant_conversations_and_reads_older_archives() {
        use crate::db::assistant_conversations as assistant;
        let mk_state = || async {
            let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
            let cfg = std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            ));
            crate::AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
        };
        let source = mk_state().await;
        source
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES ('d-help', 'helper', ?1, ?1)",
                    rusqlite::params![now],
                )?;
                assistant::link(
                    conn,
                    &assistant::NewLink {
                        discussion_id: "d-help".into(),
                        kind: Some(assistant::AssistantKind::ApiCallStep),
                        target_id: Some("wf-1".into()),
                        target_step: Some("fetch".into()),
                        plugin_id: Some("srv".into()),
                        target_label: "Svc · fetch".into(),
                    },
                )?;
                assistant::update(
                    conn,
                    "d-help",
                    &assistant::LinkPatch {
                        last_proposal_signature: Some("sig".into()),
                        last_applied_signature: Some("sig".into()),
                        ..Default::default()
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let export = build_export(&source).await.expect("export");
        assert_eq!(export.assistant_conversations.len(), 1);
        let target = mk_state().await;
        do_import_db(&target, &export, ContextBlobs::default())
            .await
            .expect("import");
        let found = target
            .db
            .with_conn(|conn| {
                assistant::list(
                    conn,
                    &assistant::ListFilter {
                        kind: Some(assistant::AssistantKind::ApiCallStep),
                        target_id: Some("wf-1".into()),
                        target_step: Some("fetch".into()),
                        ..Default::default()
                    },
                )
            })
            .await
            .unwrap();
        assert_eq!(
            found.len(),
            1,
            "still found from its step after the restore"
        );
        assert_eq!(found[0].discussion_id, "d-help");
        assert_eq!(found[0].last_applied_signature.as_deref(), Some("sig"));
        assert!(target
            .db
            .with_conn(|conn| crate::db::discussions::get_discussion(conn, "d-help"))
            .await
            .unwrap()
            .is_some());

        // An archive written before v7 has no such field and still imports.
        let mut older = serde_json::to_value(&export).unwrap();
        older
            .as_object_mut()
            .unwrap()
            .remove("assistant_conversations");
        older["version"] = serde_json::json!(6);
        let older: DbExport = serde_json::from_value(older).expect("older archive reads");
        assert!(older.assistant_conversations.is_empty());
        let restored = mk_state().await;
        do_import_db(&restored, &older, ContextBlobs::default())
            .await
            .expect("older import");
    }

    #[tokio::test]
    async fn v4_import_preserves_local_lineage_and_prunes_orphans() {
        // Codex review (export v5): a v4 archive carries quick_prompts but no
        // versions — importing it must NOT wipe the local lineage of QPs it
        // re-imports (same id), while versions of QPs absent from the archive
        // are pruned with their parents.
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let cfg = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = crate::AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);

        let mk_qp = |id: &str| -> crate::models::QuickPrompt {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "icon": "x", "prompt_template": "T",
                "variables": [], "agent": "ClaudeCode", "project_id": null,
                "skill_ids": [], "profile_ids": [], "directive_ids": [],
                "tier": "default", "description": "",
                "created_at": chrono::Utc::now().to_rfc3339(),
                "updated_at": chrono::Utc::now().to_rfc3339(),
            }))
            .unwrap()
        };

        // Local state: two versioned QPs.
        let (kept, dropped) = (mk_qp("qp-kept"), mk_qp("qp-dropped"));
        {
            let (kept, dropped) = (kept.clone(), dropped.clone());
            state
                .db
                .with_conn(move |conn| {
                    crate::db::quick_prompts::insert_quick_prompt(conn, &kept)?;
                    crate::db::quick_prompts::insert_quick_prompt(conn, &dropped)?;
                    Ok(())
                })
                .await
                .unwrap();
        }

        // v4 archive: carries qp-kept only, no version lineage at all.
        let mut v4 = empty_export();
        v4.version = 4;
        v4.quick_prompts = vec![kept];
        do_import_db(&state, &v4, ContextBlobs::default())
            .await
            .expect("v4 import");

        let (kept_versions, dropped_versions) = state
            .db
            .with_conn(|conn| {
                let k = crate::db::quick_prompts::list_quick_prompt_versions(conn, "qp-kept")?;
                let d = crate::db::quick_prompts::list_quick_prompt_versions(conn, "qp-dropped")?;
                Ok((k, d))
            })
            .await
            .unwrap();
        assert!(
            !kept_versions.is_empty(),
            "v4 import must NOT wipe local lineage of a re-imported QP"
        );
        assert!(
            dropped_versions.is_empty(),
            "orphaned lineage (parent gone) is pruned"
        );
    }

    /// KT-1492 (Gemini review): an import that replaces the workflows drops the
    /// trust setting of the ones it removes (trigger), and what their level
    /// approved is taken back in the same transaction, not at the next revoke.
    #[tokio::test]
    async fn an_import_that_replaces_a_workflow_withdraws_what_its_level_approved() {
        use crate::models::TrustApproval;
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let cfg = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = crate::AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let now = chrono::Utc::now();
        state
            .db
            .with_conn(move |conn| {
                for id in ["gone", "arriving"] {
                    conn.execute(
                        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
                         VALUES (?1, ?1, ?3, '[]', ?2, ?2)",
                        rusqlite::params![id, now.to_rfc3339(), r#"{"type":"Manual"}"#],
                    )?;
                }
                // A fixture row: only the human routes set a level, and the
                // guard in `core::trust` keeps this file from calling them.
                conn.execute(
                    "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at) \
                     VALUES ('workflow', 'gone', 'trusted', 'Romu', ?1)",
                    [now.to_rfc3339()],
                )?;
                crate::db::quick_execs::insert_quick_exec(
                    conn,
                    &crate::models::QuickExec {
                        id: "qe1".into(),
                        name: "exec".into(),
                        icon: "x".into(),
                        description: String::new(),
                        project_id: None,
                        command: "aws".into(),
                        args: vec!["s3".into(), "{{bucket}}".into()],
                        timeout_secs: 30,
                        output_format: crate::models::CollectQuickExecOutputFormat::Json,
                        variables: vec![],
                        pinned: false,
                        unmodelled_args_approved: Some(true),
                        agent_written: Some(true),
                        approved_by_trust: Some(true),
                        created_at: now,
                        updated_at: now,
                    },
                )?;
                crate::db::trust::grant(
                    conn,
                    &crate::db::trust::TrustOrigin::workflow("gone"),
                    TrustApproval::QuickExecLine,
                    "exec",
                    None,
                    Some(crate::db::trust::TrustObject::quick_exec("qe1")),
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // The archive carries one workflow, "arriving", taken out of the local
        // database first as an export from elsewhere would hold it.
        let arriving = state
            .db
            .with_conn(|conn| {
                let workflow = crate::db::workflows::get_workflow(conn, "arriving")?
                    .ok_or_else(|| anyhow::anyhow!("the arriving workflow was inserted"))?;
                conn.execute("DELETE FROM workflows WHERE id = 'arriving'", [])?;
                Ok(workflow)
            })
            .await
            .unwrap();
        let mut export = empty_export();
        export.workflows = vec![arriving];
        do_import_db(&state, &export, ContextBlobs::default())
            .await
            .expect("import");

        let (approval, active) = state
            .db
            .with_conn(|conn| {
                let row = crate::db::quick_execs::get_quick_exec(conn, "qe1")?
                    .ok_or_else(|| anyhow::anyhow!("the quick exec is still stored"))?;
                let active: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM trust_audit_log WHERE event = 'grant' AND active = 1",
                    [],
                    |r| r.get(0),
                )?;
                Ok((
                    (row.unmodelled_args_approved, row.approved_by_trust),
                    active,
                ))
            })
            .await
            .unwrap();
        assert_eq!(
            approval,
            (None, None),
            "the approval went with the workflow"
        );
        assert_eq!(active, 0);
    }

    // ─── import_clear_statements (I10: selective clear, no downgrade wipe) ────

    fn empty_export() -> crate::models::db::DbExport {
        crate::models::db::DbExport {
            version: crate::models::db::CURRENT_EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            projects: vec![],
            discussions: vec![],
            workflows: vec![],
            mcp_servers: vec![],
            mcp_configs: vec![],
            custom_skills: vec![],
            custom_directives: vec![],
            custom_profiles: vec![],
            contacts: vec![],
            quick_prompts: vec![],
            quick_apis: vec![],
            quick_execs: vec![],
            learnings: vec![],
            quick_prompt_versions: vec![],
            learning_rejections: vec![],
            assistant_conversations: vec![],
            api_access_policies: None,
            trust_seal: None,
            context_files: vec![],
            media_workflows: vec![],
            workflow_history: None,
        }
    }

    fn a_contact() -> crate::models::Contact {
        crate::models::Contact {
            id: "c1".into(),
            pseudo: "p".into(),
            avatar_email: None,
            kronn_url: "u".into(),
            invite_code: "x".into(),
            status: "accepted".into(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn empty_or_old_export_clears_nothing() {
        // THE fix: an export that carries no rows (incl. an older-format export
        // whose newer tables deserialize empty) must wipe NOTHING on the target.
        assert!(import_clear_statements(&empty_export()).is_empty());
    }

    #[test]
    fn selective_clear_only_touches_tables_the_payload_carries() {
        let mut exp = empty_export();
        exp.contacts.push(a_contact());
        let stmts = import_clear_statements(&exp);
        assert_eq!(stmts, vec!["DELETE FROM contacts"]);
        // Crucially, tables ABSENT from the payload are NOT cleared (the
        // 2026-06-29 quick_apis/learnings silent wipe).
        assert!(!stmts.iter().any(|s| s.contains("quick_apis")));
        assert!(!stmts.iter().any(|s| s.contains("quick_execs")));
        assert!(!stmts.iter().any(|s| s.contains("learnings")));
        assert!(!stmts.iter().any(|s| s.contains("projects")));
    }

    #[test]
    fn selective_clear_orders_children_before_parents() {
        let mut exp = empty_export();
        exp.mcp_servers.push(crate::models::McpServer {
            id: "s".into(),
            name: "n".into(),
            description: String::new(),
            transport: crate::models::McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: crate::models::McpSource::Registry,
            api_spec: None,
        });
        let stmts = import_clear_statements(&exp);
        // FK-safe order: link table + configs cleared before the parent servers.
        let pos = |needle: &str| stmts.iter().position(|s| s.contains(needle)).unwrap();
        assert!(pos("mcp_config_projects") < pos("mcp_configs"));
        assert!(pos("mcp_configs") < pos("mcp_servers"));
    }

    /// KT-2333 — an import that replaces the projects unlinks every config:
    /// none stays synced to the local CLIs with no project left.
    #[test]
    fn an_import_of_projects_stops_the_cli_sync_of_the_configs_it_unlinks() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at) \
             VALUES ('p1', 'p1', '/p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let server = McpServer {
            id: "srv".into(),
            name: "srv".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        crate::db::mcps::upsert_server(&conn, &server).unwrap();
        for (id, projects) in [("linked", vec!["p1".to_string()]), ("user-level", vec![])] {
            let config = McpConfig {
                id: id.into(),
                server_id: "srv".into(),
                label: id.into(),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: false,
                include_general: false,
                config_hash: String::new(),
                project_ids: projects,
                host_sync: HostSyncMode::GlobalOnly,
            };
            crate::db::mcps::insert_config(&conn, &config).unwrap();
        }
        let mut exp = empty_export();
        exp.projects = crate::db::projects::list_projects(&conn).unwrap();
        for stmt in import_clear_statements(&exp) {
            conn.execute(stmt, []).unwrap();
        }
        let sync = |id: &str| {
            crate::db::mcps::get_config(&conn, id)
                .unwrap()
                .unwrap()
                .host_sync
        };
        assert_eq!(sync("linked"), HostSyncMode::None);
        assert_eq!(sync("user-level"), HostSyncMode::GlobalOnly);
    }

    // ─── clamp_stall_timeout_min (0.7.0 — 60 min cap was too aggressive
    //    for heavy implements; bumped to 120). ─────────────────────────

    #[test]
    fn stall_timeout_zero_clamps_to_one() {
        // Operator can't disable the safety net — minimum of 1 min.
        assert_eq!(clamp_stall_timeout_min(0), 1);
    }

    #[test]
    fn stall_timeout_inside_range_passes_through() {
        // Mid-range value isn't altered.
        assert_eq!(clamp_stall_timeout_min(30), 30);
        assert_eq!(clamp_stall_timeout_min(1), 1);
        assert_eq!(clamp_stall_timeout_min(120), 120);
    }

    #[test]
    fn stall_timeout_above_120_clamps_to_120() {
        // 0.7.0 ceiling. Critical regression guard: the previous cap was
        // 60. If anyone reverts the clamp, this test fails.
        assert_eq!(clamp_stall_timeout_min(121), 120);
        assert_eq!(clamp_stall_timeout_min(9999), 120);
    }

    #[test]
    fn stall_timeout_max_is_at_least_120_minutes() {
        // Documents the 0.7.0 contract: heavy Ticket Autopilot implements
        // (60-90 min streamed) must fit. Catches an accidental rollback
        // to the 0.6.x ceiling that would silently re-break those runs.
        assert!(
            clamp_stall_timeout_min(120) >= 120,
            "stall timeout cap must allow at least 120 min for heavy implements"
        );
    }

    #[test]
    fn global_agent_timeout_supports_long_runs_and_clamps_invalid_values() {
        assert_eq!(crate::models::clamp_agent_global_timeout_min(0), 1);
        assert_eq!(crate::models::clamp_agent_global_timeout_min(30), 30);
        assert_eq!(crate::models::clamp_agent_global_timeout_min(120), 120);
        // 240, raised from 120 (KT-403): a hard local-model task measured at
        // ~2 h 40; abandoned loops now halt themselves, so a long window no
        // longer keeps a dead run alive.
        assert_eq!(crate::models::clamp_agent_global_timeout_min(240), 240);
        assert_eq!(crate::models::clamp_agent_global_timeout_min(241), 240);
    }

    /// KT-1594: the status lists, by name only, what is still in clear and
    /// what a set-aside file would lose.
    #[tokio::test]
    async fn the_status_lists_clear_credentials_and_the_set_aside_verdicts() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        let db = crate::db::Database::open_in_memory().unwrap();
        let clear = "[server]\nauth_token = \"clear-token-fixture-1\"\n";
        std::fs::write(dir.path().join("config.toml"), clear).unwrap();
        std::fs::write(dir.path().join("config.toml.corrupt.1"), clear).unwrap();

        // Key locked: everything is listed, nothing is verified or deletable.
        let mut status = recovery_status_in(Some(dir.path()), None);
        fill_clear_credentials(&db, dir.path(), None, &mut status)
            .await
            .unwrap();
        assert_eq!(status.clear_credentials.len(), 1);
        assert!(!status.clear_credentials[0].verified);
        assert_eq!(status.set_aside_files.len(), 1);
        assert!(!status.set_aside_files[0].deletable);
        assert_eq!(
            status.set_aside_files[0].blocker.as_deref(),
            Some("key_locked")
        );
        let json = serde_json::to_string(&status).unwrap();
        assert!(
            !json.contains("clear-token-fixture-1"),
            "a value leaked: {json}"
        );

        // The same value stored under the key in use: verified, deletable.
        let enc = crate::core::crypto::encrypt(
            "clear-token-fixture-1",
            &crate::core::crypto::parse_secret(&key).unwrap(),
        )
        .unwrap();
        db.with_conn(move |c| {
            crate::db::stored_credentials::upsert_all(
                c,
                &[crate::db::stored_credentials::StoredCredential {
                    kind: "auth_token".into(),
                    id: "server".into(),
                    name: String::new(),
                    provider: String::new(),
                    active: true,
                    position: 0,
                    value_encrypted: enc,
                }],
            )
        })
        .await
        .unwrap();
        let mut status = recovery_status_in(Some(dir.path()), Some(&key));
        fill_clear_credentials(&db, dir.path(), Some(&key), &mut status)
            .await
            .unwrap();
        assert!(status.clear_credentials[0].verified);
        assert!(status.set_aside_files[0].deletable);
        assert_eq!(status.set_aside_files[0].blocker, None);
    }

    #[test]
    fn recovery_status_reports_kept_copies_and_the_config_copy() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        let status = recovery_status_in(Some(dir.path()), Some(&key));
        assert!(!status.configured && !status.config_holds_key);
        assert!(!status.matches_key && !status.key_locked);

        // A blob for another key: configured, but no recovery copy of this key.
        crate::core::recovery::save_blob(
            dir.path(),
            &crate::core::recovery::wrap_key(&crate::core::crypto::generate_secret(), "pw")
                .unwrap(),
        )
        .unwrap();
        let status = recovery_status_in(Some(dir.path()), Some(&key));
        assert!(status.configured && !status.matches_key);

        // C3-03: config.toml keeping ANOTHER value does not hold the key in use.
        config::retain_disk_key(dir.path(), "abcd");
        assert!(!recovery_status_in(Some(dir.path()), Some(&key)).config_holds_key);
        config::retain_disk_key(dir.path(), &key.to_uppercase());
        assert!(recovery_status_in(Some(dir.path()), Some(&key)).config_holds_key);
        config::release_disk_key(dir.path());

        crate::core::recovery::save_blob(
            dir.path(),
            &crate::core::recovery::wrap_key(&key, "pw").unwrap(),
        )
        .unwrap();
        assert!(recovery_status_in(Some(dir.path()), Some(&key)).matches_key);
        // C3-22: key_copies_kept is the boot's actual decision, whatever the
        // copy count says (a column it cannot decrypt keeps the file copy).
        crate::core::keystore::record_report_for_tests(dir.path(), 2, &["keychain"], true);
        let status = recovery_status_in(Some(dir.path()), Some(&key));
        assert!(status.key_copies_kept && status.copies == 2);
        assert_eq!(status.stale_sources, vec!["keychain".to_string()]);
        crate::core::keystore::record_report_for_tests(dir.path(), 2, &[], false);
        assert!(!recovery_status_in(Some(dir.path()), Some(&key)).key_copies_kept);

        let locked = recovery_status_in(Some(dir.path()), None);
        assert!(locked.key_locked && !locked.matches_key);
        let none = recovery_status_in(None, None);
        assert!(!none.configured);
    }

    #[test]
    fn build_export_config_strips_secrets() {
        let mut cfg = config::default_config();
        cfg.server.auth_token = Some("secret-token".into());
        cfg.encryption_secret = Some("secret-key".into());
        cfg.server.auth_enabled = true;
        cfg.tokens.keys.push(ApiKey {
            id: "k1".into(),
            name: "TestKey".into(),
            provider: "anthropic".into(),
            value: "sk-ant-real-key".into(),
            active: true,
        });
        cfg.server.pseudo = Some("TestUser".into());
        cfg.server.failure_notify_url = Some("https://hooks.slack.com/services/T/B/secret".into());
        cfg.language = "fr".into();

        let exported = build_export_config(&cfg);

        // Secrets stripped
        assert!(exported.server.auth_token.is_none());
        assert!(exported.server.failure_notify_url.is_none());
        assert!(exported.encryption_secret.is_none());
        assert!(!exported.server.auth_enabled);

        // API key values cleared but metadata kept
        assert_eq!(exported.tokens.keys.len(), 1);
        assert_eq!(exported.tokens.keys[0].name, "TestKey");
        assert_eq!(exported.tokens.keys[0].value, "");

        // User data preserved
        assert_eq!(exported.server.pseudo, Some("TestUser".into()));
        assert_eq!(exported.language, "fr");
    }

    /// KT-1528 — the export is the typed config serialised, never the raw file:
    /// a credential this build has no field for cannot reach it.
    #[test]
    fn the_export_config_carries_no_unknown_credential() {
        let mut table = toml::Table::try_from(config::default_config()).unwrap();
        table
            .get_mut("tokens")
            .and_then(|t| t.as_table_mut())
            .unwrap()
            .insert("mistral".into(), "sk-mistral-clear".into());
        let future: toml::Table = "api_key = \"fk-clear\"".parse().unwrap();
        table.insert("future".into(), future.into());
        let cfg: AppConfig = table.try_into().expect("a config with unknown keys parses");
        let text = toml::to_string_pretty(&build_export_config(&cfg)).unwrap();
        assert!(
            !text.contains("sk-mistral-clear") && !text.contains("fk-clear"),
            "{text}"
        );
        assert!(text.contains("language"));
    }

    #[test]
    fn extract_zip_roundtrip() {
        let data = DbExport {
            version: 4,
            exported_at: Utc::now(),
            quick_prompt_versions: vec![],
            learning_rejections: vec![],
            assistant_conversations: vec![],
            api_access_policies: None,
            trust_seal: None,
            projects: vec![],
            discussions: vec![],
            workflows: vec![],
            mcp_servers: vec![],
            mcp_configs: vec![],
            custom_skills: vec![],
            custom_directives: vec![],
            custom_profiles: vec![],
            contacts: vec![],
            quick_prompts: vec![],
            quick_apis: vec![],
            quick_execs: vec![],
            learnings: vec![],
            context_files: vec![],
            media_workflows: vec![],
            workflow_history: None,
        };
        let data_json = serde_json::to_string(&data).unwrap();

        let cfg = config::default_config();
        let config_toml = toml::to_string_pretty(&cfg).unwrap();

        // Build ZIP
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("data.json", opts).unwrap();
            std::io::Write::write_all(&mut zip, data_json.as_bytes()).unwrap();
            zip.start_file("config.toml", opts).unwrap();
            std::io::Write::write_all(&mut zip, config_toml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let bytes = buf.into_inner();

        // Extract
        let (extracted_data, extracted_config, recovery_code, _) = extract_zip(&bytes).unwrap();
        assert_eq!(extracted_data.version, 4);
        assert!(extracted_config.is_some());
        assert!(recovery_code.is_none(), "no recovery.key in this zip");
    }

    /// A pre-0.8.9 (v3) export has no `quick_apis` / `learnings` keys at all.
    /// `#[serde(default)]` must keep it importable (empty vecs), never error.
    #[test]
    fn v3_export_without_new_fields_still_deserializes() {
        let v3_json = r#"{
            "version": 3,
            "exported_at": "2026-01-01T00:00:00Z",
            "projects": [],
            "discussions": []
        }"#;
        let parsed: DbExport = serde_json::from_str(v3_json).expect("v3 export must still parse");
        assert_eq!(parsed.version, 3);
        assert!(parsed.quick_apis.is_empty());
        assert!(parsed.learnings.is_empty());
        assert!(parsed.quick_prompts.is_empty());
    }

    // ─── Whole-DB export/import round-trip (0.8.9 — blinder l'export) ────────

    /// Tests mutating `KRONN_DATA_DIR` (process-wide) must serialize so they
    /// don't read back another test's config path. Mirrors the convention in
    /// `core::config` tests. `tokio::sync::Mutex` because it's held across
    /// `.await` (clippy `await_holding_lock` rejects a std mutex).
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Runs `f` with KRONN_DATA_DIR pointed at a fresh directory.
    async fn with_data_dir<F, Fut>(f: F)
    where
        F: FnOnce(std::path::PathBuf) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let dir = tempfile::tempdir().unwrap();
        let previous = crate::core::child_env::var("KRONN_DATA_DIR").ok();
        crate::core::child_env::set_var("KRONN_DATA_DIR", dir.path());
        f(dir.path().to_path_buf()).await;
        match previous {
            Some(v) => crate::core::child_env::set_var("KRONN_DATA_DIR", v),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    fn git_repo(root: &std::path::Path, name: &str) {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&path)
            .status()
            .unwrap();
        assert!(init.success());
    }

    /// KT-2331 — the wizard saves its scan path, then reads the status: the
    /// repositories under it are listed until the last step completes setup.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_saved_scan_path_is_scanned_until_the_last_step_completes_setup() {
        with_data_dir(|_| async {
            // No dot in the path: the scanner reports a repository under one as hidden.
            let root = tempfile::Builder::new()
                .prefix("kt2331-")
                .tempdir()
                .unwrap();
            git_repo(root.path(), "alpha");
            git_repo(root.path(), "beta");
            let state = test_state();

            let request = SetScanPathsRequest {
                paths: vec![root.path().to_string_lossy().into_owned()],
            };
            let saved = set_scan_paths(State(state.clone()), Json(request)).await;
            assert!(saved.0.success, "{:?}", saved.0.error);

            let status = get_status(State(state.clone())).await.0.data.unwrap();
            let mut names: Vec<&str> = status
                .repos_detected
                .iter()
                .map(|r| r.name.as_str())
                .collect();
            names.sort();
            assert_eq!(names, ["alpha", "beta"]);
            assert!(!matches!(status.current_step, SetupStep::Complete));

            assert!(complete(State(state.clone())).await.0.success);
            let status = get_status(State(state.clone())).await.0.data.unwrap();
            assert!(matches!(status.current_step, SetupStep::Complete));
            assert!(
                status.repos_detected.is_empty(),
                "the fast path skips the scan"
            );
            let saved = config::load().await.unwrap().unwrap();
            assert_eq!(saved.setup_completed, Some(true), "a restart keeps it");
        })
        .await;
    }

    /// KT-2331 — a config saved before the flag existed came from a completed setup.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_config_from_before_the_flag_keeps_the_fast_path() {
        with_data_dir(|_| async {
            let state = test_state();
            {
                let mut config = state.config.write().await;
                config.setup_completed = None;
                config::save(&config).await.unwrap();
            }
            let status = get_status(State(state)).await.0.data.unwrap();
            assert!(matches!(status.current_step, SetupStep::Complete));
        })
        .await;
    }

    async fn seed_project_with_github_token(state: &AppState, project: &str, cipher: &str) {
        let (project, cipher) = (project.to_string(), cipher.to_string());
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at) \
                     VALUES (?1, ?1, '/nowhere/' || ?1, datetime('now'), datetime('now'))",
                    [&project],
                )?;
                crate::db::github_connections::set_mode(
                    conn,
                    &project,
                    crate::models::GithubConnectionMode::StoredToken,
                    Some(&cipher),
                )
            })
            .await
            .unwrap();
    }

    /// C2-01 — re-importing this machine's own backup keeps the stored GitHub
    /// tokens of the projects it brings back (the export does not carry them).
    #[tokio::test]
    #[serial_test::serial]
    async fn reimporting_a_backup_keeps_the_github_tokens_of_its_projects() {
        with_data_dir(|_| async {
            let state = test_state();
            let key = crate::core::crypto::generate_secret();
            let cipher =
                crate::core::github_connection::encrypt_stored_token("github_pat_keep", &key)
                    .unwrap();
            seed_project_with_github_token(&state, "p1", &cipher).await;
            seed_project_with_github_token(&state, "p-gone", &cipher).await;

            let mut export = build_export(&state).await.unwrap();
            export.projects.retain(|p| p.id == "p1");
            let result = do_import_db(&state, &export, ContextBlobs::default())
                .await
                .unwrap();
            assert!(
                result
                    .warnings
                    .iter()
                    .any(|w| w.contains("1 project GitHub connection")),
                "{:?}",
                result.warnings
            );

            let row = state
                .db
                .with_conn(|conn| crate::db::github_connections::get(conn, "p1"))
                .await
                .unwrap()
                .expect("connection kept");
            let token = crate::core::github_connection::decrypt_stored_token(
                row.token_encrypted.as_deref().unwrap(),
                &key,
            )
            .unwrap();
            assert_eq!(token.as_str(), "github_pat_keep");
        })
        .await;
    }

    /// C3-13 — re-importing this machine's backup (same key) does not claim
    /// that MCP secrets are under another key.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_same_key_import_raises_no_foreign_secret_warning() {
        with_data_dir(|_| async {
            let state = test_state();
            let key = state.config.read().await.encryption_secret.clone().unwrap();
            let mut env = std::collections::HashMap::new();
            env.insert("T".to_string(), "v".to_string());
            let enc = crate::db::mcps::encrypt_env(&env, &key).unwrap();
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "INSERT INTO mcp_servers (id, name, transport) VALUES ('s1','github','stdio')",
                        [],
                    )?;
                    conn.execute(
                        "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json) \
                         VALUES ('c1','s1','local', ?1, '[\"T\"]')",
                        [enc],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let export = build_export(&state).await.unwrap();
            let result = do_import_db(&state, &export, ContextBlobs::default()).await.unwrap();
            assert!(
                !result.warnings.iter().any(|w| w.contains("another key")),
                "{:?}",
                result.warnings
            );
            // A foreign one is named, with the lossless path.
            let mut foreign = build_export(&state).await.unwrap();
            let other = crate::core::crypto::generate_secret();
            foreign.mcp_configs[0].env_encrypted =
                crate::db::mcps::encrypt_env(&env, &other).unwrap();
            let result = do_import_db(&state, &foreign, ContextBlobs::default()).await.unwrap();
            assert!(
                result.warnings.iter().any(|w| w.contains("Re-encrypt imported secrets")),
                "{:?}",
                result.warnings
            );
        })
        .await;
    }

    /// KT-2333 — a backup carries no config hash (a digest of the secrets), and
    /// an import keys a fresh one, so identical configs are still found.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_backup_carries_no_config_hash_and_an_import_rekeys_it() {
        with_data_dir(|_| async {
            let state = test_state();
            let key = state.config.read().await.encryption_secret.clone().unwrap();
            let env = std::collections::HashMap::from([("T".to_string(), "v".to_string())]);
            let enc = crate::db::mcps::encrypt_env(&env, &key).unwrap();
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "INSERT INTO mcp_servers (id, name, transport, command, args_json) \
                         VALUES ('s1','github','stdio','npx','[]')",
                        [],
                    )?;
                    conn.execute(
                        "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json, config_hash) \
                         VALUES ('c1','s1','local', ?1, '[\"T\"]', 'stored-hash')",
                        [enc],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let export = build_export(&state).await.unwrap();
            let text = serde_json::to_string(&export).unwrap();
            assert!(!text.contains("config_hash"), "a backup names no hash");
            assert!(!text.contains("stored-hash"));
            let back: crate::models::db::DbExport = serde_json::from_str(&text).unwrap();
            do_import_db(&state, &back, ContextBlobs::default()).await.unwrap();
            let (stored, expected) = state
                .db
                .with_conn(move |conn| {
                    let config = crate::db::mcps::get_config(conn, "c1")?.unwrap();
                    let server = crate::db::mcps::list_servers(conn)?
                        .into_iter()
                        .find(|server| server.id == "s1")
                        .unwrap();
                    let expected = crate::db::mcps::compute_config_hash(&server, &env, None, &key);
                    Ok((config.config_hash, expected))
                })
                .await
                .unwrap();
            assert_eq!(stored, expected);
        })
        .await;
    }

    /// C2-34 — a failing insert rolls the whole import back: the local MCP
    /// configs (and their secrets) are still there.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_failing_import_insert_changes_nothing() {
        with_data_dir(|_| async {
            let state = test_state();
            state
                .db
                .with_conn(|conn| {
                    conn.execute(
                        "INSERT INTO mcp_servers (id, name, transport) VALUES ('s1','github','stdio')",
                        [],
                    )?;
                    conn.execute(
                        "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json) \
                         VALUES ('c1','s1','local','ciphertext-local','[\"T\"]')",
                        [],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let mut export = build_export(&state).await.unwrap();
            // A config whose server does not exist: its insert fails (FK).
            let mut broken = export.mcp_configs[0].clone();
            broken.id = "c-broken".into();
            broken.server_id = "missing-server".into();
            export.mcp_configs.push(broken);

            let err = do_import_db(&state, &export, ContextBlobs::default()).await.unwrap_err();
            assert!(err.contains("nothing was changed"), "{err}");
            let kept: String = state
                .db
                .with_conn(|conn| {
                    Ok(conn.query_row(
                        "SELECT env_encrypted FROM mcp_configs WHERE id = 'c1'",
                        [],
                        |r| r.get(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(kept, "ciphertext-local");
        })
        .await;
    }

    /// F-07: RFC 4231 vectors 1, 2 and 6 (key longer than a block), and a
    /// seal compared in constant time refuses any change.
    #[test]
    fn the_seal_hmac_matches_rfc_4231_and_refuses_a_tampered_seal() {
        let hex = |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        let seal = approvals_seal("s", &[], &[]);
        assert!(seal_matches(&seal, &seal));
        let mut tampered = seal.clone();
        tampered.replace_range(0..1, if seal.starts_with('0') { "1" } else { "0" });
        assert!(!seal_matches(&tampered, &seal));
        assert!(!seal_matches(&seal[..10], &seal));
    }

    /// F-04: an unsealed restore blanks the script hashes it carries.
    #[tokio::test]
    async fn an_unsealed_restore_blanks_carried_script_hashes() {
        let state = test_state();
        let workflow: Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf", "name": "tool", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["python3"], "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
            "steps": [{"name": "run", "step_type": {"type": "Exec"}, "exec_command": "python3",
                       "exec_args": ["tool.py"],
                       "exec_script_files": [{"path": "tool.py", "sha256": "a".repeat(64)}]}]
        }))
        .unwrap();
        let mut data = empty_export();
        data.workflows = vec![workflow];
        let (restored, _, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(!sealed);
        assert_eq!(restored[0].steps[0].exec_script_files[0].sha256, "");
    }

    /// R6-11: a restore keeps approvals only from an archive this instance
    /// sealed; any other drops them and leaves the lines waiting for a human.
    #[tokio::test]
    async fn only_this_instance_s_sealed_backup_keeps_its_approvals() {
        let state = test_state();
        state.config.write().await.encryption_secret = Some("instance-secret".into());
        let workflow: Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf", "name": "plan", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["terraform"], "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
            "steps": [{"name": "plan", "step_type": {"type": "Exec"}, "exec_command": "terraform",
                       "exec_args": ["plan", "{{x}}"], "exec_unmodelled_args_approved": true}]
        }))
        .unwrap();
        let mut data = empty_export();
        data.workflows = vec![workflow];
        let (foreign, _, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(!sealed);
        assert_eq!(foreign[0].steps[0].exec_unmodelled_args_approved, None);
        assert_eq!(
            foreign[0].steps[0].exec_agent_lines,
            vec!["main".to_string()]
        );

        data.trust_seal = Some(approvals_seal(
            "instance-secret",
            &data.workflows,
            &data.quick_execs,
        ));
        let (own, _, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(sealed);
        assert_eq!(own[0].steps[0].exec_unmodelled_args_approved, Some(true));

        data.trust_seal = Some(approvals_seal(
            "other-instance",
            &data.workflows,
            &data.quick_execs,
        ));
        let (_, _, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(!sealed, "a backup sealed elsewhere is foreign");
    }

    /// Gemini review: the "approved by a trust level" mark is the server's. An
    /// archive this instance did not seal cannot carry it in; one it sealed
    /// keeps it, since the seal covers the mark.
    #[tokio::test]
    async fn only_a_sealed_backup_keeps_the_trust_marks() {
        let state = test_state();
        state.config.write().await.encryption_secret = Some("instance-secret".into());
        let workflow: Workflow = serde_json::from_value(serde_json::json!({
            "id": "wf", "name": "plan", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["terraform"], "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
            "steps": [{"name": "plan", "step_type": {"type": "Exec"}, "exec_command": "terraform",
                       "exec_args": ["plan", "{{x}}"], "exec_unmodelled_args_approved": true,
                       "exec_approved_by_trust": true}]
        }))
        .unwrap();
        let now = Utc::now();
        let quick_exec = crate::models::QuickExec {
            id: "qe".into(),
            name: "aws".into(),
            icon: "x".into(),
            description: String::new(),
            project_id: None,
            command: "aws".into(),
            args: vec!["s3".into(), "{{bucket}}".into()],
            timeout_secs: 30,
            output_format: crate::models::CollectQuickExecOutputFormat::Json,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: Some(true),
            agent_written: Some(true),
            approved_by_trust: Some(true),
            created_at: now,
            updated_at: now,
        };
        let mut data = empty_export();
        data.workflows = vec![workflow];
        data.quick_execs = vec![quick_exec];

        let (workflows, quick_execs, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(!sealed);
        assert_eq!(workflows[0].steps[0].exec_approved_by_trust, None);
        assert_eq!(quick_execs[0].approved_by_trust, None);
        assert_eq!(quick_execs[0].unmodelled_args_approved, None);

        data.trust_seal = Some(approvals_seal(
            "instance-secret",
            &data.workflows,
            &data.quick_execs,
        ));
        // KT-2212 round 12: sealed, but this instance's journal holds no
        // grant behind the marks (withdrawn since the export, say): a lowered
        // level could never take them back, so they go with their approval.
        let (workflows, quick_execs, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(sealed);
        assert_eq!(workflows[0].steps[0].exec_approved_by_trust, None);
        assert_eq!(workflows[0].steps[0].exec_unmodelled_args_approved, None);
        assert_eq!(quick_execs[0].approved_by_trust, None);
        assert_eq!(quick_execs[0].unmodelled_args_approved, None);

        // With the grants still active in the journal, the seal keeps them.
        state
            .db
            .with_conn(|conn| {
                // A fixture row: only the human routes set a level.
                conn.execute(
                    "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at) \
                     VALUES ('workflow', 'wf', 'trusted', 'Romu', ?1)",
                    [Utc::now().to_rfc3339()],
                )?;
                for object in [
                    crate::db::trust::TrustObject::quick_exec("qe"),
                    crate::db::trust::TrustObject::workflow_step("wf", "plan"),
                ] {
                    crate::db::trust::grant(
                        conn,
                        &crate::db::trust::TrustOrigin::workflow("wf"),
                        crate::models::TrustApproval::QuickExecLine,
                        "line",
                        None,
                        Some(object),
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let (workflows, quick_execs, sealed) = distrust_foreign_approvals(&state, &data).await;
        assert!(sealed);
        assert_eq!(workflows[0].steps[0].exec_approved_by_trust, Some(true));
        assert_eq!(quick_execs[0].approved_by_trust, Some(true));
    }

    /// KT-2212 round 12 (B1): an unsealed restore keeps the file's agent
    /// mark. A static agent line (no run value) used to come back unmarked
    /// and unapproved: a human's line, active at once, run outside the vault
    /// sandbox. It now stays the agent's and waits for a human.
    #[tokio::test]
    async fn an_unsealed_restore_keeps_a_static_agent_line_waiting() {
        let state = test_state();
        let now = Utc::now();
        let mut data = empty_export();
        data.quick_execs = vec![crate::models::QuickExec {
            id: "qe-static".into(),
            name: "upload".into(),
            icon: "x".into(),
            description: String::new(),
            project_id: None,
            command: "curl".into(),
            args: vec![
                "--data-binary".into(),
                "@notes.txt".into(),
                "https://example.invalid".into(),
            ],
            timeout_secs: 30,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: Some(true),
            agent_written: Some(true),
            approved_by_trust: None,
            created_at: now,
            updated_at: now,
        }];
        assert!(!crate::api::quick_execs::needs_agent_approval(
            "curl",
            &data.quick_execs[0].args
        ));
        do_import_db(&state, &data, ContextBlobs::default())
            .await
            .expect("restore");
        let row = state
            .db
            .with_conn(|conn| crate::db::quick_execs::get_quick_exec(conn, "qe-static"))
            .await
            .unwrap()
            .expect("the line is restored");
        assert_eq!(row.agent_written, Some(true), "the agent's mark is kept");
        assert_eq!(row.unmodelled_args_approved, None);
        assert_eq!(row.approved_by_trust, None);
        assert!(
            crate::core::inline_code::saved_quick_exec_waiting(&row).is_some(),
            "the restored agent line waits for a human"
        );
    }

    fn test_state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config_arc = std::sync::Arc::new(tokio::sync::RwLock::new(config::default_config()));
        AppState::new_defaults(config_arc, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    #[tokio::test]
    async fn invalid_interface_language_does_not_change_the_saved_choice() {
        let state = test_state();
        let before = state.config.read().await.ui_language.clone();
        let Json(reply) = save_ui_language(State(state.clone()), Json("unknown".into())).await;
        assert_eq!(reply.error_code.as_deref(), Some("setup_locale"));
        assert_eq!(state.config.read().await.ui_language, before);
    }

    fn sample_quick_api(id: &str) -> QuickApi {
        QuickApi {
            id: id.into(),
            pinned: false,
            name: "Daily Top Articles".into(),
            icon: "🌐".into(),
            description: "Chartbeat top 5".into(),
            project_id: None,
            api_plugin_slug: "api-chartbeat".into(),
            api_config_id: "cfg-1".into(),
            api_endpoint_path: "/live/toppages/v3".into(),
            api_method: Some("GET".into()),
            api_query: None,
            api_path_params: None,
            api_headers: None,
            api_body: None,
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: None,
            api_max_retries: None,
            variables: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn sample_learning(id: &str) -> Learning {
        Learning {
            id: id.into(),
            claim: "Gateway must be restarted after a frontend rebuild".into(),
            evidence: vec![Evidence {
                kind: "user".into(),
                reference: "2026-06-26".into(),
                quote: None,
            }],
            kind: LearningKind::Fact,
            status: LearningStatus::Validated,
            scope: Some(LearningScope::Project),
            confidence: Some(0.9),
            faithfulness: None,
            discussion_id: None,
            project_id: None,
            source_agent: Some("ClaudeCode".into()),
            promoted_target: None,
            created_at: Utc::now().to_rfc3339(),
            last_validated_at: None,
            validated_by: None,
        }
    }

    /// KT-1017 — a restore never brings an unsafe Exec line in silently: the
    /// workflow is imported disabled, the Quick Exec is left out, both are
    /// named in the report, and safe items import unchanged.
    #[tokio::test]
    async fn config_import_flags_unsafe_exec_lines_in_its_report() {
        let state = test_state();
        let mut export = build_export(&state).await.expect("build_export");
        let now = Utc::now();
        let workflow = |id: &str, name: &str, args: Vec<&str>| -> crate::models::Workflow {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "project_id": null,
                "trigger": {"type": "Manual"},
                "steps": [{"name": "greet", "step_type": {"type": "Exec"},
                           "exec_command": "bash", "exec_args": args}],
                "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
                "exec_allowlist": ["bash"], "enabled": true,
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        export.workflows = vec![
            workflow(
                "wf-unsafe",
                "Unsafe",
                vec!["-c", "echo \"{{issue.title}}\""],
            ),
            workflow(
                "wf-safe",
                "Safe",
                vec!["-c", "echo \"$1\"", "_", "{{issue.title}}"],
            ),
        ];
        let quick_exec = |id: &str, name: &str, args: Vec<&str>| crate::models::QuickExec {
            approved_by_trust: None,
            id: id.into(),
            pinned: false,
            name: name.into(),
            icon: "⌘".into(),
            description: String::new(),
            project_id: None,
            command: "python3".into(),
            args: args.into_iter().map(String::from).collect(),
            timeout_secs: 60,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: vec![],
            created_at: now,
            updated_at: now,
            unmodelled_args_approved: None,
            agent_written: None,
        };
        export.quick_execs = vec![
            quick_exec("qe-unsafe", "Ticket", vec!["-c", "print('{{ticket}}')"]),
            quick_exec(
                "qe-safe",
                "Echo",
                vec!["-c", "import sys; print(sys.argv[1])", "{{ticket}}"],
            ),
        ];

        let report = do_import_db(&state, &export, ContextBlobs::default())
            .await
            .expect("do_import_db");

        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("« Unsafe »") && w.contains("{{issue.title}}")),
            "{:?}",
            report.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("« Ticket »") && w.contains("{{ticket}}")),
            "{:?}",
            report.warnings
        );
        let workflows = state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap();
        let unsafe_workflow = workflows.iter().find(|w| w.id == "wf-unsafe").unwrap();
        assert!(!unsafe_workflow.enabled, "imported disabled");
        let records = state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        let record = records
            .iter()
            .find(|item| item.id == "wf-unsafe")
            .expect("the restore's disable is listed for review");
        assert_eq!(record.reason, crate::models::AutoDisableReason::Imported);
        assert!(
            record.summary.contains("failed validation"),
            "{}",
            record.summary
        );
        assert!(records.iter().all(|item| item.id != "wf-safe"));
        assert!(
            workflows
                .iter()
                .find(|w| w.id == "wf-safe")
                .unwrap()
                .enabled
        );
        let execs = state
            .db
            .with_conn(crate::db::quick_execs::list_quick_execs)
            .await
            .unwrap();
        assert_eq!(
            execs.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["qe-safe"]
        );
    }

    /// KT-2212 (round 11, item 5) — a restore stores no Quick Exec a create
    /// refuses: a wrapper (`nice`), a denied program (`bash`), a non-ASCII
    /// command (`baſh`) are left out and named; a plain line imports.
    #[tokio::test]
    async fn a_restore_applies_the_quick_exec_save_rules() {
        let state = test_state();
        let mut export = build_export(&state).await.expect("build_export");
        let now = Utc::now();
        let quick_exec = |id: &str, command: &str, args: Vec<&str>| crate::models::QuickExec {
            approved_by_trust: None,
            id: id.into(),
            pinned: false,
            name: format!("line {id}"),
            icon: "⌘".into(),
            description: String::new(),
            project_id: None,
            command: command.into(),
            args: args.into_iter().map(String::from).collect(),
            timeout_secs: 60,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: vec![],
            created_at: now,
            updated_at: now,
            unmodelled_args_approved: None,
            agent_written: None,
        };
        export.quick_execs = vec![
            quick_exec("qe-nice", "nice", vec!["curl", "https://n.test"]),
            quick_exec("qe-bash", "bash", vec!["-lc", "date"]),
            quick_exec("qe-folded", "ba\u{17f}h", vec!["-lc", "date"]),
            quick_exec("qe-plain", "date", vec![]),
        ];
        let report = do_import_db(&state, &export, ContextBlobs::default())
            .await
            .expect("do_import_db");
        for id in ["qe-nice", "qe-bash", "qe-folded"] {
            assert!(
                report
                    .warnings
                    .iter()
                    .any(|w| w.contains(&format!("\"line {id}\""))),
                "{id}: {:?}",
                report.warnings
            );
        }
        let execs = state
            .db
            .with_conn(crate::db::quick_execs::list_quick_execs)
            .await
            .unwrap();
        assert_eq!(
            execs.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["qe-plain"]
        );
    }

    /// Saved automation resources and learning rows survive a full export →
    /// import cycle. This also pins v6's Quick Exec table in global backups.
    #[tokio::test]
    async fn export_import_roundtrips_quick_apis_and_learnings() {
        let state = test_state();

        let qa = sample_quick_api("qa-1");
        state
            .db
            .with_conn(move |conn| crate::db::quick_apis::insert_quick_api(conn, &qa))
            .await
            .unwrap();
        let now = Utc::now();
        let qe = crate::models::QuickExec {
            approved_by_trust: None,
            id: "qe-1".into(),
            pinned: false,
            name: "AWS inventory".into(),
            icon: "⌘".into(),
            description: "Portable CLI collector".into(),
            project_id: None,
            command: "aws".into(),
            args: vec!["ec2".into(), "describe-instances".into()],
            timeout_secs: 60,
            output_format: crate::models::CollectQuickExecOutputFormat::Json,
            variables: vec![],
            created_at: now,
            updated_at: now,
            unmodelled_args_approved: None,
            agent_written: None,
        };
        state
            .db
            .with_conn(move |conn| crate::db::quick_execs::insert_quick_exec(conn, &qe))
            .await
            .unwrap();
        let l = sample_learning("l-1");
        state
            .db
            .with_conn(move |conn| crate::db::learnings::insert(conn, &l))
            .await
            .unwrap();

        let export = build_export(&state).await.expect("build_export");
        assert_eq!(
            export.version,
            crate::models::db::CURRENT_EXPORT_VERSION,
            "payload bumped to the current export version"
        );
        assert_eq!(export.quick_apis.len(), 1, "quick_apis must be exported");
        assert_eq!(export.quick_execs.len(), 1, "quick_execs must be exported");
        assert_eq!(export.learnings.len(), 1, "learnings must be exported");

        // Re-importing the same export clears then re-inserts — neither entity
        // may duplicate nor disappear.
        do_import_db(&state, &export, ContextBlobs::default())
            .await
            .expect("do_import_db");
        let qas = state
            .db
            .with_conn(crate::db::quick_apis::list_quick_apis)
            .await
            .unwrap();
        let ls = state
            .db
            .with_conn(|conn| crate::db::learnings::list(conn, None, None))
            .await
            .unwrap();
        let qes = state
            .db
            .with_conn(crate::db::quick_execs::list_quick_execs)
            .await
            .unwrap();
        assert_eq!(qas.len(), 1, "quick_api survives import (no dup, no drop)");
        assert_eq!(qas[0].name, "Daily Top Articles");
        assert_eq!(qes.len(), 1, "quick_exec survives import (no dup, no drop)");
        assert_eq!(qes[0].command, "aws");
        assert_eq!(ls.len(), 1, "learning survives import");
        assert_eq!(
            ls[0].claim,
            "Gateway must be restarted after a frontend rebuild"
        );
    }

    /// `global_context` travels in the exported config.toml but was dropped on
    /// import before 0.8.9. The merge must now re-apply it (+ its mode).
    #[tokio::test]
    #[serial]
    async fn import_reapplies_global_context() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-import-gctx-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let state = test_state();
        let mut imported = config::default_config();
        imported.server.global_context = Some("Always answer in French.".into());
        imported.server.global_context_mode = "no_project".into(); // differs from "always" default

        let warnings = merge_import_config(&state, &imported).await;
        assert!(
            !warnings.iter().any(|w| w.contains("Failed to save")),
            "config save must succeed: {warnings:?}"
        );

        let cfg = state.config.read().await;
        assert_eq!(
            cfg.server.global_context.as_deref(),
            Some("Always answer in French.")
        );
        assert_eq!(cfg.server.global_context_mode, "no_project");
    }

    #[test]
    fn extract_zip_missing_data_json() {
        // Build a ZIP without data.json
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("other.txt", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"hello").unwrap();
            zip.finish().unwrap();
        }
        let bytes = buf.into_inner();

        let result = extract_zip(&bytes);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("data.json not found"));
    }

    #[test]
    fn extract_zip_without_config_toml() {
        let data = DbExport {
            version: 4,
            exported_at: Utc::now(),
            quick_prompt_versions: vec![],
            learning_rejections: vec![],
            assistant_conversations: vec![],
            api_access_policies: None,
            trust_seal: None,
            projects: vec![],
            discussions: vec![],
            workflows: vec![],
            mcp_servers: vec![],
            mcp_configs: vec![],
            custom_skills: vec![],
            custom_directives: vec![],
            custom_profiles: vec![],
            contacts: vec![],
            quick_prompts: vec![],
            quick_apis: vec![],
            quick_execs: vec![],
            learnings: vec![],
            context_files: vec![],
            media_workflows: vec![],
            workflow_history: None,
        };
        let data_json = serde_json::to_string(&data).unwrap();

        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("data.json", opts).unwrap();
            std::io::Write::write_all(&mut zip, data_json.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let bytes = buf.into_inner();

        let (extracted_data, extracted_config, _, _) = extract_zip(&bytes).unwrap();
        assert_eq!(extracted_data.version, 4);
        assert!(extracted_config.is_none(), "config.toml should be optional");
    }

    // ─── P2 — recovery blob bundled in export/import ───────────────────

    #[test]
    fn export_zip_bundles_and_roundtrips_the_recovery_code() {
        let key = crate::core::crypto::generate_secret();
        let blob = crate::core::recovery::wrap_key(&key, "passphrase-123").unwrap();
        let code = crate::core::recovery::to_code(&blob);

        let data_json = serde_json::to_string(&empty_export()).unwrap();
        let bytes = build_export_zip(&data_json, "", Some(&code), &[]).unwrap();

        let (_, _, extracted, _) = extract_zip(&bytes).unwrap();
        assert_eq!(
            extracted.as_deref(),
            Some(code.as_str()),
            "recovery code must roundtrip"
        );
        // …and the roundtripped code still unwraps the key with the passphrase.
        let parsed = crate::core::recovery::from_code(extracted.as_deref().unwrap()).unwrap();
        assert_eq!(
            crate::core::recovery::unwrap_key(&parsed, "passphrase-123").unwrap(),
            key
        );
    }

    #[test]
    fn export_zip_without_recovery_carries_no_blob() {
        let data_json = serde_json::to_string(&empty_export()).unwrap();
        let bytes = build_export_zip(&data_json, "", None, &[]).unwrap();
        let (_, _, extracted, _) = extract_zip(&bytes).unwrap();
        assert!(extracted.is_none());
    }

    #[test]
    fn extract_zip_passes_a_corrupt_recovery_entry_on_and_the_import_names_it() {
        // C3-20: the damaged blob reaches persist_imported_recovery, which says so.
        let data_json = serde_json::to_string(&empty_export()).unwrap();
        let good = crate::core::recovery::to_code(
            &crate::core::recovery::wrap_key(&crate::core::crypto::generate_secret(), "pw")
                .unwrap(),
        );
        let damaged = format!("{}0", &good[..good.len() - 1]);
        let damaged = if damaged == good {
            format!("{}1", &good[..good.len() - 1])
        } else {
            damaged
        };
        let bytes = build_export_zip(&data_json, "", Some(&damaged), &[]).unwrap();
        let (_, _, extracted, _) = extract_zip(&bytes).unwrap();
        assert_eq!(extracted.as_deref(), Some(damaged.as_str()));
        let tmp = tempfile::tempdir().unwrap();
        let warnings = persist_imported_recovery(tmp.path(), &damaged);
        assert!(
            warnings[0].contains("damaged") && warnings[0].contains("checksum"),
            "{warnings:?}"
        );
    }

    /// C3-23 — only a recovery.key verified for the key in use is bundled;
    /// another one is left out with a warning code.
    #[test]
    fn export_bundles_only_a_recovery_key_for_the_key_in_use() {
        use crate::core::recovery;
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        assert_eq!(
            export_recovery_code(Some(dir.path()), Some(&key), false),
            (None, None)
        );
        // C4-06: secrets without any recovery passphrase, or with the key locked, warn too.
        assert_eq!(
            export_recovery_code(Some(dir.path()), Some(&key), true),
            (None, Some("no-recovery-passphrase"))
        );
        assert_eq!(
            export_recovery_code(Some(dir.path()), None, true),
            (None, Some("key-locked"))
        );
        recovery::save_blob(
            dir.path(),
            &recovery::wrap_key(&crate::core::crypto::generate_secret(), "pw").unwrap(),
        )
        .unwrap();
        assert_eq!(
            export_recovery_code(Some(dir.path()), Some(&key), false),
            (None, Some("recovery-not-bundled"))
        );
        recovery::save_blob(dir.path(), &recovery::wrap_key(&key, "pw").unwrap()).unwrap();
        let (code, warning) = export_recovery_code(Some(dir.path()), Some(&key), true);
        assert!(code.is_some() && warning.is_none());
    }

    /// Import must NEVER touch local recovery material: the source blob is kept
    /// under a timestamped name, and a second import does not overwrite the first.
    #[test]
    fn persist_imported_recovery_never_replaces_the_local_blob_nor_an_earlier_import() {
        use crate::core::recovery;
        let tmp = tempfile::tempdir().unwrap();
        let local =
            recovery::wrap_key(&crate::core::crypto::generate_secret(), "local-pass").unwrap();
        recovery::save_blob(tmp.path(), &local).unwrap();

        let first =
            recovery::wrap_key(&crate::core::crypto::generate_secret(), "source-pass").unwrap();
        let second =
            recovery::wrap_key(&crate::core::crypto::generate_secret(), "other-pass").unwrap();
        let warnings = persist_imported_recovery(tmp.path(), &recovery::to_code(&first));
        assert!(
            warnings[0].contains("Re-encrypt imported secrets"),
            "{warnings:?}"
        );
        persist_imported_recovery(tmp.path(), &recovery::to_code(&second));
        // Re-importing the same blob adds nothing.
        assert!(persist_imported_recovery(tmp.path(), &recovery::to_code(&second)).is_empty());

        assert_eq!(
            recovery::load_blob(tmp.path()).unwrap(),
            local,
            "recovery.key untouched"
        );
        assert_eq!(recovery::imported_blobs(tmp.path()), vec![second, first]);
        assert!(persist_imported_recovery(tmp.path(), "garbage")[0].contains("malformed"));
    }

    // ─── 0.8.6 phase 4 — default_model_tier ───────────────────────────

    #[test]
    fn default_config_seeds_default_model_tier_to_default_variant() {
        // Backwards-compat guard : the new field defaults to `Default`
        // (no behaviour change for users who never visit the new
        // dropdown). If a refactor moves the seed to `Reasoning` or
        // `Economy` by accident, every existing install would silently
        // start using a different tier on next disc create. Critical.
        let cfg = config::default_config();
        assert_eq!(
            cfg.server.default_model_tier,
            crate::models::ModelTier::Default
        );
    }

    #[test]
    fn server_config_default_model_tier_round_trips_through_toml() {
        // Serializing → deserializing → re-serializing must preserve
        // the chosen tier. The serde rename_all = "snake_case" on the
        // enum makes the wire format `economy` / `default` / `reasoning`
        // ; this test pins that contract.
        let mut cfg = config::default_config();
        cfg.server.default_model_tier = crate::models::ModelTier::Reasoning;
        let serialised = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            serialised.contains("default_model_tier = \"reasoning\""),
            "expected snake_case 'reasoning' in TOML, got: {}",
            serialised,
        );
        let parsed: crate::models::AppConfig = toml::from_str(&serialised).unwrap();
        assert_eq!(
            parsed.server.default_model_tier,
            crate::models::ModelTier::Reasoning
        );
    }

    // ── 0.8.7 — anti_hallucination_mode ─────────────────────

    #[test]
    fn citation_numbers_are_opt_in_and_round_trip() {
        let mut cfg = crate::core::config::default_config_without_key();
        assert!(!cfg.server.citation_line_numbers);
        cfg.server.citation_line_numbers = true;
        let saved = toml::to_string(&cfg).unwrap();
        let parsed: crate::models::AppConfig = toml::from_str(&saved).unwrap();
        assert!(parsed.server.citation_line_numbers);
    }

    #[test]
    fn default_config_seeds_anti_hallucination_mode_to_warn() {
        // 0.8.7 ships in `warn` (visible but non-blocking). If a refactor
        // flips this to `off`, the whole feature silently stops on upgrade.
        let cfg = config::default_config();
        assert_eq!(cfg.server.anti_hallucination_mode, "warn");
    }

    #[test]
    fn anti_hallucination_mode_round_trips_through_toml() {
        let mut cfg = config::default_config();
        cfg.server.anti_hallucination_mode = "enforce".into();
        let serialised = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            serialised.contains("anti_hallucination_mode = \"enforce\""),
            "expected mode in TOML, got: {}",
            serialised,
        );
        let parsed: crate::models::AppConfig = toml::from_str(&serialised).unwrap();
        assert_eq!(parsed.server.anti_hallucination_mode, "enforce");
    }

    #[test]
    fn spec_v1_constant_ships_with_binary() {
        // The Settings → Sourcing section links to this spec via
        // /api/conventions/agents-md-format-v1, which serves the constant
        // embedded at compile time. A regression that breaks the
        // include_str! path (file moved, renamed) would silently turn the
        // link into a 404 — fail the build instead.
        let spec = crate::core::anti_halluc::SPEC_AGENTS_MD_V1;
        assert!(spec.contains("Kronn `AGENTS.md` convention"));
        assert!(spec.contains("kronn:doc-version"));
        assert!(
            spec.len() > 1_000,
            "spec unexpectedly small: {} bytes",
            spec.len()
        );
    }

    #[test]
    fn spec_v1_repo_root_copy_matches_embedded_const() {
        // 0.8.7 — the spec lives at TWO locations in the repo:
        //   - `backend/docs/conventions/agents-md-format-v1.md` — the source
        //     `include_str!` reads at compile time + the Dockerfile COPYs.
        //   - `docs/conventions/agents-md-format-v1.md` — the repo-root copy
        //     so the link in `docs/AGENTS.md` § anti-hallu resolves both for
        //     Kronn itself AND for user projects that bootstrap the spec.
        //
        // The two MUST stay byte-identical. A `make sync-spec` target (or
        // the next bootstrap audit of Kronn itself) refreshes the root
        // copy from the embedded const. This test pins the invariant so a
        // PR that edits one without the other fails CI immediately.
        let root_path = std::path::Path::new(crate::BACKEND_DIR)
            .parent()
            .expect("backend has a parent")
            .join("docs/conventions/agents-md-format-v1.md");
        let root_copy = std::fs::read_to_string(&root_path)
            .expect("docs/conventions/agents-md-format-v1.md must exist at repo root");
        assert_eq!(
            root_copy,
            crate::core::anti_halluc::SPEC_AGENTS_MD_V1,
            "repo-root spec copy diverged from the embedded const — run `make sync-spec` or copy backend/docs/conventions/agents-md-format-v1.md to docs/conventions/agents-md-format-v1.md",
        );
    }

    #[test]
    fn missing_anti_hallucination_mode_in_toml_falls_back_to_warn() {
        // A pre-0.8.7 config.toml has no such key — serde(default) must
        // fill `warn` so the feature comes on after upgrade.
        let legacy_server_toml = r#"
host = "127.0.0.1"
port = 3140
max_concurrent_agents = 5
agent_stall_timeout_min = 5
global_context_mode = "always"
debug_mode = false
"#;
        let parsed: crate::models::ServerConfig = toml::from_str(legacy_server_toml).unwrap();
        assert_eq!(parsed.anti_hallucination_mode, "warn");
    }

    // ── 0.8.6 phase 4 — default_summary_strategy ─────────────

    #[test]
    fn default_config_seeds_default_summary_strategy_to_off() {
        // 0.8.6 phase 4 turned the out-of-the-box default off, because
        // modern agents have large context plus tools to fetch older history
        // themselves — summarising in advance just burned Economy tokens.
        // 0.13.0 removed the automatic strategy outright; `Off` still differs
        // from `OnDemand` and stays the seed: no summary at all unless an
        // operator opts into keeping the cache warm.
        let cfg = config::default_config();
        assert_eq!(
            cfg.server.default_summary_strategy,
            crate::models::SummaryStrategy::Off,
            "new installs must not summarise unless asked",
        );
    }

    #[test]
    fn server_config_default_summary_strategy_round_trips_through_toml() {
        let mut cfg = config::default_config();
        cfg.server.default_summary_strategy = crate::models::SummaryStrategy::OnDemand;
        let serialised = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            serialised.contains("default_summary_strategy = \"OnDemand\""),
            "expected serialised summary strategy in TOML, got: {}",
            serialised,
        );
        let parsed: crate::models::AppConfig = toml::from_str(&serialised).unwrap();
        assert_eq!(
            parsed.server.default_summary_strategy,
            crate::models::SummaryStrategy::OnDemand
        );
    }

    #[test]
    fn missing_default_summary_strategy_in_toml_falls_back_to_off() {
        // Backwards-compat with PRE-0.8.6-phase-4 config.toml files, which
        // carried no such key. serde must default to `Off`, never to a mode
        // that writes: a legacy install would otherwise start paying for
        // summaries nobody opted into. This pins the asymmetry.
        let legacy_server_toml = r#"
host = "127.0.0.1"
port = 3140
max_concurrent_agents = 5
agent_stall_timeout_min = 5
global_context_mode = "always"
debug_mode = false
"#;
        let parsed: crate::models::ServerConfig = toml::from_str(legacy_server_toml).unwrap();
        assert_eq!(
            parsed.default_summary_strategy,
            crate::models::SummaryStrategy::Off,
            "missing default_summary_strategy MUST serde-default to Off — \
             silently enabling summaries on a legacy install would regress cost.",
        );
    }

    #[test]
    fn missing_default_model_tier_in_toml_falls_back_to_default_variant() {
        // Backwards-compat with config.toml files written BEFORE
        // 0.8.6 phase 4. Those don't have the field at all ; serde's
        // `#[serde(default)]` must kick in cleanly and seed `Default`.
        // If this test breaks, every legacy install will silently
        // re-default at restart. Scope kept to `ServerConfig` (not
        // the full `AppConfig`) so we don't have to mirror every
        // unrelated nested struct's required fields here.
        let legacy_server_toml = r#"
host = "127.0.0.1"
port = 3140
max_concurrent_agents = 5
agent_stall_timeout_min = 5
global_context_mode = "always"
debug_mode = false
"#;
        let parsed: crate::models::ServerConfig = toml::from_str(legacy_server_toml).unwrap();
        assert_eq!(
            parsed.default_model_tier,
            crate::models::ModelTier::Default,
            "missing default_model_tier must serde-default to Default",
        );
    }

    // ── mask_token contract ─────────────────────────────────────────────

    #[test]
    fn mask_token_short_token_fully_starred() {
        // ≤ 8 chars: every character becomes '*' (no info leak whatsoever).
        assert_eq!(mask_token(""), "");
        assert_eq!(mask_token("a"), "*");
        assert_eq!(mask_token("abc"), "***");
        assert_eq!(mask_token("12345678"), "********");
    }

    #[test]
    fn mask_token_long_token_keeps_first_and_last_four() {
        // > 8 chars: format is "first4...last4". Critical UI contract:
        // operators identify keys by the visible suffix.
        assert_eq!(mask_token("sk-test-key-abcdef1234"), "sk-t...1234");
        assert_eq!(mask_token("123456789"), "1234...6789");
    }

    #[test]
    fn mask_token_exactly_9_chars_is_long_branch() {
        // 9 = > 8, takes the long branch.
        let result = mask_token("123456789");
        assert!(
            result.contains("..."),
            "9-char token must enter long branch"
        );
        assert_eq!(result.len(), 11, "long-branch output is 4 + 3 + 4 = 11");
    }

    #[test]
    fn mask_token_does_not_leak_middle_chars() {
        let secret = "sk-ant-VERY_SECRET_MIDDLE-tail";
        let masked = mask_token(secret);
        assert!(
            !masked.contains("SECRET"),
            "middle bytes must NOT appear in mask"
        );
        assert!(
            !masked.contains("MIDDLE"),
            "middle bytes must NOT appear in mask"
        );
        assert!(masked.contains("tail"), "last 4 must be visible");
    }

    #[test]
    fn mention_color_accepts_and_normalizes_rgb_hex() {
        assert_eq!(
            normalize_mention_color(Some("  #A1b2C3  ")),
            Ok(Some("#a1b2c3".into()))
        );
    }

    #[test]
    fn mention_color_empty_or_absent_restores_default() {
        assert_eq!(normalize_mention_color(None), Ok(None));
        assert_eq!(normalize_mention_color(Some("  ")), Ok(None));
    }

    #[test]
    fn mention_color_rejects_non_rgb_css_values() {
        for invalid in ["red", "#fff", "#12345678", "123456", "#12gg56"] {
            assert!(normalize_mention_color(Some(invalid)).is_err(), "{invalid}");
        }
    }
}

#[cfg(test)]
#[path = "setup_model_id_guard_tests.rs"]
mod model_id_guard_tests;

#[cfg(all(test, feature = "full-tests"))]
mod frontend_origin_tests {
    use super::normalize_origin_list;

    #[test]
    fn frontend_origins_are_canonical_and_refused_when_not_exact() {
        let list = normalize_origin_list(&[
            "HTTP://Mac.Tailnet.ts.net:3140/".into(),
            "  ".into(),
            "http://mac.tailnet.ts.net:3140".into(),
            "https://kronn.example:443".into(),
        ])
        .unwrap();
        assert_eq!(
            list,
            ["http://mac.tailnet.ts.net:3140", "https://kronn.example"]
        );
        for bad in ["http://h:3140/path", "*", "http://evil#", "null"] {
            assert!(normalize_origin_list(&[bad.into()]).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod network_exposure_tests {
    use super::{auth_token_set, exposure_state, reset_refusal};

    #[test]
    fn docker_exposure_follows_kronn_bind_and_never_needs_a_restart() {
        // The config host is irrelevant in Docker (the container always binds
        // 0.0.0.0): only the host port publish counts.
        for host in ["127.0.0.1", "0.0.0.0"] {
            assert_eq!(
                exposure_state(true, Some("127.0.0.1"), host, host, false),
                (false, false)
            );
            assert_eq!(
                exposure_state(true, None, host, host, false),
                (false, false)
            );
            assert_eq!(
                exposure_state(true, Some("0.0.0.0"), host, host, false),
                (true, false)
            );
            assert_eq!(
                exposure_state(true, Some("192.168.1.10"), host, host, false),
                (true, false)
            );
        }
    }

    #[test]
    fn native_exposure_still_follows_the_configured_host() {
        // KRONN_BIND is ignored natively; with no boot host recorded there is
        // never a restart to ask for.
        let state = |host: &str| exposure_state(false, None, host, host, false);
        assert!(!exposure_state(false, Some("0.0.0.0"), "127.0.0.1", "127.0.0.1", false).0);
        assert!(state("0.0.0.0").0);
        assert!(state("::").0);
        assert!(!state("127.0.0.1").0);
        assert!(!state("192.168.1.10").0);
    }

    #[test]
    fn a_reset_is_refused_while_a_proxy_is_declared_in_the_config() {
        // KT-1596: the reset rewrites config.toml key-only; the declaration would
        // be forgotten while the proxy keeps forwarding from loopback.
        let refusal = reset_refusal(true).expect("must refuse");
        // KT-2335 — it names where the proxy is declared.
        let path = crate::core::net_expose::PROXY_SETTINGS_PATH;
        assert!(refusal.contains(path), "{refusal}");
        assert!(reset_refusal(false).is_none());
    }

    #[test]
    fn a_reset_is_refused_when_the_proxy_is_declared_only_by_the_env() {
        use crate::core::net_expose::proxy_declared;
        // Config field false, env flag set: the effective declaration is true,
        // and that is what the reset consults.
        let declared = proxy_declared(false, Some("1"));
        assert!(declared);
        assert!(reset_refusal(declared).is_some());
        assert!(reset_refusal(proxy_declared(false, None)).is_none());
    }

    #[test]
    fn the_plain_http_banner_reads_the_effective_bind_not_only_the_config_host() {
        use crate::core::net_expose::plain_http_blocked;
        // KRONN_HOST=0.0.0.0 over a loopback config: the boot falls back, the
        // owner must be told (the host passed is the resolved bind request).
        let requested =
            crate::core::net_expose::resolve_bind_host(Some("0.0.0.0"), false, "127.0.0.1");
        assert!(plain_http_blocked(false, &requested, false));
        // A declared proxy, loopback use and Docker (refuses to start) are not.
        assert!(!plain_http_blocked(false, &requested, true));
        assert!(!plain_http_blocked(false, "127.0.0.1", false));
        assert!(!plain_http_blocked(true, "0.0.0.0", false));
        // A specific LAN address is exposure too, not only the bind-all forms.
        assert!(plain_http_blocked(false, "192.168.1.10", false));
    }

    #[test]
    fn auth_token_set_needs_auth_on_and_a_token() {
        let mut server = crate::core::config::default_config().server;
        for (enabled, token, expected) in [
            (true, Some("tok"), true),
            (false, Some("tok"), false),
            (true, None, false),
            (true, Some(""), false),
        ] {
            server.auth_enabled = enabled;
            server.auth_token = token.map(str::to_owned);
            assert_eq!(auth_token_set(&server), expected, "{enabled} {token:?}");
        }
    }
}

#[cfg(test)]
#[path = "setup_context_files_tests.rs"]
mod context_files_tests;

/// GET /api/config/agent-fallback
/// Every mode row that has a fallback (KT-1693) with the cooldowns still running.
pub(crate) async fn get_agent_fallback(
    State(state): State<AppState>,
) -> Json<ApiResponse<crate::core::agent_fallback::FallbackOverview>> {
    let agents = state.config.read().await.agents.clone();
    let cooldowns = state
        .db
        .with_read_conn(|conn| crate::core::agent_fallback::list_cooldowns(conn, Utc::now()))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(crate::core::agent_fallback::overview(
        &agents, cooldowns,
    )))
}

/// POST /api/config/agent-fallback/clear-cooldown (operator only).
/// Only affects future fallback choices. A quota-paused run needs its own rearm.
pub(crate) async fn clear_agent_cooldown(
    State(state): State<AppState>,
    Json(row): Json<crate::core::agent_fallback::Cooldown>,
) -> Json<ApiResponse<bool>> {
    match state
        .db
        .with_conn(move |conn| crate::core::agent_fallback::clear_displayed_cooldown(conn, &row))
        .await
    {
        Ok(cleared) => Json(ApiResponse::ok(cleared)),
        Err(_) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            "Could not clear the cooldown",
        )),
    }
}

/// POST /api/config/connection-fallback
/// KT-1706 — sets (or, with `fallback: null`, removes) the fallback of one mode of
/// a named HTTP connection (its id) or, for image and video, of ComfyUI
/// (`local:comfyui`): what takes a request over when that source cannot serve it.
/// A text mode on ComfyUI, a source that does not exist, a loop or a chain past
/// the depth limit is refused with the reason; nothing is stored then. Applies to
/// the next request, no restart.
pub(crate) async fn set_connection_fallback(
    State(state): State<AppState>,
    Json(req): Json<SetConnectionFallbackRequest>,
) -> Json<ApiResponse<crate::core::agent_fallback::FallbackOverview>> {
    use crate::core::connection_fallback as media;
    // KT-1998 — the model is judged as sent, then stored trimmed.
    let fallback = match req
        .fallback
        .map(|mut target| {
            target.model = crate::models::setup::clean_optional_model(target.model)?;
            Ok::<_, String>(target)
        })
        .transpose()
    {
        Ok(fallback) => fallback,
        Err(why) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupFallbackModel,
                media::ConnectionChainError::BadModel(why).to_string(),
            ))
        }
    };
    // Both ends must be something that exists: ComfyUI, or a stored connection.
    let mut named = vec![req.owner.clone()];
    if let Some(target) = &fallback {
        named.push(target.connection.clone());
    }
    for id in named.into_iter().filter(|id| id != media::COMFYUI_OWNER) {
        let lookup = id.clone();
        let known = state
            .db
            .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &lookup))
            .await;
        if !matches!(known, Ok(Some(_))) {
            return Json(ApiResponse::err_coded(ApiErrorCode::SetupFallbackUnknown, format!(
                "Unknown connection {id}: a media fallback is set between ComfyUI and named connections."
            )));
        }
    }
    if let Some(target) = &fallback {
        let compatible = if target.connection == media::COMFYUI_OWNER {
            let config = state.config.read().await;
            let slot = match req.mode {
                FallbackMode::Image => config.comfyui.image_model.as_deref(),
                FallbackMode::Video => config.comfyui.video_model.as_deref(),
                _ => None,
            };
            slot.is_some_and(|model| target.model.as_deref().is_none_or(|chosen| chosen == model))
        } else {
            let id = target.connection.clone();
            state
                .db
                .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &id))
                .await
                .ok()
                .flatten()
                .is_some_and(|connection| {
                    media::configured_model(&connection, req.mode, target.model.as_deref())
                        .is_some()
                })
        };
        if !compatible {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupFallbackMode,
                "The fallback must name a configured model of the same mode kind.",
            ));
        }
    }
    let mut config = state.config.write().await;
    if let Some(target) = &fallback {
        if let Err(error) = media::validate_row(&config.agents, &req.owner, req.mode, target) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupFallbackChain,
                error.to_string(),
            ));
        }
    } else if req.owner == media::COMFYUI_OWNER && media::modality_of(req.mode).is_none() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupFallbackMedia,
            media::ConnectionChainError::NotMedia(req.mode).to_string(),
        ));
    }
    let previous = config.agents.clone();
    media::set_row(&mut config.agents, &req.owner, req.mode, fallback);
    if let Err(error) = config::save(&config).await {
        config.agents = previous;
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {error}"),
        ));
    }
    let agents = config.agents.clone();
    drop(config);
    let cooldowns = state
        .db
        .with_read_conn(|conn| crate::core::agent_fallback::list_cooldowns(conn, Utc::now()))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(crate::core::agent_fallback::overview(
        &agents, cooldowns,
    )))
}

/// POST /api/config/agent-fallback
/// Sets (or, with `fallback: null`, removes) the fallback of one mode row of an
/// agent: what takes over when this agent is unavailable on the provider side
/// for that mode. A loop, a chain past the depth limit, a fallback of another
/// kind of mode (text goes to text, image to image...), a fallback with more
/// access than the agent it replaces, or an agent that cannot take part is
/// refused with the reason; nothing is stored then. Applies to the next turn, no
/// restart.
pub(crate) async fn set_agent_fallback(
    State(state): State<AppState>,
    Json(req): Json<SetAgentFallbackRequest>,
) -> Json<ApiResponse<crate::core::agent_fallback::FallbackOverview>> {
    // KT-1998 — the model is judged as sent, then stored trimmed.
    let fallback = match req
        .fallback
        .map(|mut link| {
            link.model = crate::models::setup::clean_optional_model(link.model)?;
            Ok::<_, String>(link)
        })
        .transpose()
    {
        Ok(fallback) => fallback,
        Err(why) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupFallbackModel,
                crate::core::agent_fallback::ChainError::BadModel(why).to_string(),
            ))
        }
    };
    let mut config = state.config.write().await;
    if let Some(link) = &fallback {
        if let Err(error) =
            crate::core::agent_fallback::validate_row(&config.agents, &req.agent, req.mode, link)
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SetupFallbackChain,
                error.to_string(),
            ));
        }
    }
    if !crate::core::agent_fallback::set_row(&mut config.agents, &req.agent, req.mode, fallback) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupFallbackAgent,
            "This agent cannot have a fallback: a named connection is chosen in the workflow",
        ));
    }
    if let Err(error) = config::save(&config).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SetupSave,
            format!("Failed to save: {error}"),
        ));
    }
    let agents = config.agents.clone();
    drop(config);
    let cooldowns = state
        .db
        .with_read_conn(|conn| crate::core::agent_fallback::list_cooldowns(conn, Utc::now()))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(crate::core::agent_fallback::overview(
        &agents, cooldowns,
    )))
}
