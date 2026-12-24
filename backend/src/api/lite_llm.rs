//! LiteLLM proxy endpoints.
//!
//! LiteLLM is the second server-shaped agent after Ollama, but unlike Ollama
//! its proxy can live anywhere and may be behind a key, so the endpoint is the
//! user's to declare rather than something to guess. The settings card is
//! therefore two-step: connect (endpoint + key, validated by `test`), then
//! pick models. `test` only persists once the probe succeeds — a saved config
//! that does not answer would strand the card in a broken state.
//!
//! Execution goes through the shared HTTP chat path in `runner.rs` with
//! `OpenAiCodec`; these endpoints serve the card.

use crate::core::config;
use crate::models::*;
use crate::AppState;
use axum::{extract::State, Json};

/// Provider slug under which the proxy key lives in the encrypted token store.
const PROVIDER: &str = crate::db::external_api_connections::LITELLM_CREDENTIAL_SLUG;
const MODEL_NOT_IN_CATALOGUE: &str = "kronn:model-not-in-catalogue";

/// Phrases a LiteLLM proxy uses when it refuses a model for THIS key or team
/// (allow-list, tag routing, entitlements) rather than rejecting the key.
/// Matched case-insensitively, and only on a 401/403 — "Method not allowed" is
/// a 405 and never reaches here.
const MODEL_DENIAL_MARKERS: [&str; 4] = [
    "not allowed",
    "tags configuration",
    "access to model",
    "access to the model",
];

/// What a non-2xx answer to a chat call says about the MODEL, as opposed to the
/// credential, the payload or the network (KT-941).
///
/// A LiteLLM proxy lists every alias it was configured with, whether or not
/// the upstream project can serve it: on 01/10 all 96 listed models were
/// "available" while every `vertex_ai/…` one answered 404, and one answered a
/// 401 "Not allowed … due to tags configuration". Both mean "this alias will
/// never answer for you", which is worth remembering. Deliberately NOT
/// classified: 400/422 (could be the payload), 429, 5xx (transient) and a
/// plain 401/403 (the key itself may be wrong).
pub fn classify_model_failure(status: u16, body: &str) -> Option<ModelUnavailableReason> {
    match status {
        // OpenRouter's 404 about what THIS request asked for (tools, a
        // parameter): the model still answers other requests.
        404 if body
            .to_ascii_lowercase()
            .contains("no endpoints found that support") =>
        {
            None
        }
        404 | 410 => Some(ModelUnavailableReason::NotFound),
        401 | 403 => {
            let body = body.to_ascii_lowercase();
            MODEL_DENIAL_MARKERS
                .iter()
                .any(|marker| body.contains(marker))
                .then_some(ModelUnavailableReason::AccessDenied)
        }
        _ => None,
    }
}

/// Human-readable catalogue detail for a flagged model. Carries the status and
/// the way out, never the provider's body (which can echo account metadata).
pub fn model_failure_detail(reason: ModelUnavailableReason, status: u16) -> String {
    match reason {
        ModelUnavailableReason::AccessDenied => format!(
            "Access denied (HTTP {status}): the proxy lists this model but refuses it for this key or project. Choose another model, or test the connection again once access is fixed."
        ),
        _ => format!(
            "Not found or access denied (HTTP {status}): the proxy lists this model but its upstream deployment does not answer. Choose another model, or test the connection again once the proxy is fixed."
        ),
    }
}

/// Remember, in the model catalogue, that `model` is listed by the proxy but
/// refused a real call. Returns whether the answer was a model-level verdict
/// and an entry was flagged: selectors then show it as unavailable and the
/// catalogue preflight refuses it instead of re-sending a call that cannot
/// succeed, or quietly running another model.
pub async fn flag_unreachable_model(
    db: &crate::db::Database,
    runtime_target_id: &str,
    model: &str,
    status: u16,
    body: &str,
) -> bool {
    let Some(reason) = classify_model_failure(status, body) else {
        return false;
    };
    let target = runtime_target_id.to_string();
    let model = model.to_string();
    let detail = model_failure_detail(reason, status);
    let flagged = db
        .with_conn(move |conn| {
            crate::db::model_catalog::mark_unavailable(conn, &target, &model, reason, Some(&detail))
        })
        .await
        .unwrap_or(false);
    if flagged {
        let _ = crate::core::model_catalog::refresh_runtime_cache(db).await;
    }
    flagged
}

/// The HTTP status of an HTTP-agent failure. The runner writes
/// `<backend> error <status>[ after N attempts]: Provider response: …`, so the
/// status is followed by a colon whenever the call was not retried — parsing
/// `404:` as a number failed, and every real provider error then read as "no
/// status", skipping the model diagnostics (KT-941).
pub fn agent_http_status(error: &str) -> Option<u16> {
    error
        .split_once(" error ")
        .and_then(|(_, suffix)| suffix.split_whitespace().next())
        .and_then(|status| status.trim_end_matches(':').parse::<u16>().ok())
}

/// KT-2058 — what a refused launch of an HTTP chat agent says about its model,
/// remembered on the connection it ran on, whatever launched it. Ollama is left
/// out: its catalogue is what is installed, and a pull brings the model back.
pub async fn note_refused_launch(
    db: &crate::db::Database,
    agent: &AgentType,
    connection_id: Option<&str>,
    model: Option<&str>,
    error: &str,
) {
    if *agent == AgentType::Ollama || !crate::agents::runner::is_http_chat_agent(agent) {
        return;
    }
    if let (Some(status), Some(model)) = (agent_http_status(error), model) {
        let target =
            crate::core::model_catalog::launch_runtime_target_id(db, connection_id, agent).await;
        flag_unreachable_model(db, &target, model, status, error).await;
    }
}

/// [`note_refused_launch`] for a turn the provider refused once started: its
/// first answer came, then the model was refused after a tool.
pub async fn note_refused_turn(
    db: &crate::db::Database,
    agent: &AgentType,
    connection_id: Option<&str>,
    model: Option<&str>,
    failure: &crate::agents::runner::HttpTurnFailure,
) {
    if *agent == AgentType::Ollama {
        return;
    }
    if let (Some(status), Some(model)) = (failure.status, model) {
        let target =
            crate::core::model_catalog::launch_runtime_target_id(db, connection_id, agent).await;
        flag_unreachable_model(db, &target, model, status, &failure.detail).await;
    }
}

/// The counterpart of [`note_refused_launch`]: the model answered.
pub async fn note_answered_launch(
    db: &crate::db::Database,
    agent: &AgentType,
    connection_id: Option<&str>,
    model: Option<&str>,
) {
    if !crate::agents::runner::is_http_chat_agent(agent) {
        return;
    }
    if let Some(model) = model {
        let target =
            crate::core::model_catalog::launch_runtime_target_id(db, connection_id, agent).await;
        clear_unreachable_model(db, &target, model).await;
    }
}

/// The counterpart of [`flag_unreachable_model`]: the model just answered.
pub async fn clear_unreachable_model(
    db: &crate::db::Database,
    runtime_target_id: &str,
    model: &str,
) -> bool {
    let target = runtime_target_id.to_string();
    let model = model.to_string();
    let cleared = db
        .with_conn(move |conn| crate::db::model_catalog::clear_model_failure(conn, &target, &model))
        .await
        .unwrap_or(false);
    if cleared {
        let _ = crate::core::model_catalog::refresh_runtime_cache(db).await;
    }
    cleared
}

/// Catalogue namespace of the single, un-named LiteLLM configured in the card.
/// Named connections have their own `http:<id>` namespace.
async fn legacy_runtime_target(db: &crate::db::Database) -> String {
    crate::core::model_catalog::legacy_runtime_target_id(db, &AgentType::LiteLlm)
        .await
        .unwrap_or_else(|| crate::db::model_catalog::agent_runtime_target_id(&AgentType::LiteLlm))
}

/// Public accessor for the runner, which already holds the saved endpoint and
/// only needs the fallback chain applied.
pub fn resolve_base_url_pub(stored: Option<&str>) -> String {
    resolve_base_url(stored)
}

async fn lite_llm_base_url(state: &AppState) -> String {
    let cfg = state.config.read().await;
    resolve_base_url(cfg.agents.lite_llm.base_url.as_deref())
}

async fn lite_llm_api_key(state: &AppState) -> Option<String> {
    let cfg = state.config.read().await;
    cfg.tokens
        .active_key_for(PROVIDER)
        .filter(|k| !k.trim().is_empty())
        .map(str::to_string)
}

/// Normalise a user-typed endpoint: add a scheme, drop a trailing slash.
/// Priority: stored config > `LITELLM_BASE_URL` > Docker heuristic > the
/// documented default proxy port.
fn resolve_base_url(stored: Option<&str>) -> String {
    if let Some(url) = stored.map(str::trim).filter(|u| !u.is_empty()) {
        return normalize_url(url);
    }
    if let Ok(env) = crate::core::child_env::var("LITELLM_BASE_URL") {
        let env = env.trim();
        if !env.is_empty() && !crate::core::net_expose::is_exposed_host(env) {
            return normalize_url(env);
        }
    }
    if crate::core::env::is_docker() {
        "http://host.docker.internal:4000".to_string()
    } else {
        "http://localhost:4000".to_string()
    }
}

fn normalize_url(raw: &str) -> String {
    let raw = raw.trim().trim_end_matches('/');
    if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{}", raw)
    }
}

fn client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        // Bound connect separately so a black-holed host fails fast instead of
        // sitting for the whole request timeout.
        .connect_timeout(std::time::Duration::from_secs(3))
        .build()
        .unwrap_or_default()
}

/// One `GET /v1/models` probe. Returns the declared models, or an error string
/// already phrased for the user.
async fn probe(base: &str, api_key: Option<&str>) -> Result<Vec<LiteLlmModel>, (String, String)> {
    let mut req = client(6).get(format!("{}/v1/models", base));
    if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
        req = req.bearer_auth(key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            let mut models: Vec<LiteLlmModel> = body["data"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            Some(LiteLlmModel {
                                id: m["id"].as_str()?.to_string(),
                                backing_model: None,
                                provider: None,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            // `/v1/models` only gives aliases. `/model/info` discloses what
            // actually serves each one, which is the difference between "you
            // have a model" and "you know which machine answers".
            enrich_with_backing_models(base, api_key, &mut models).await;
            Ok(models)
        }
        // Something IS listening — almost always auth, which is a different
        // fix from "not running". "No key sent" and "key rejected" are also
        // different fixes, and a corporate proxy answers 401 to both: saying
        // "check your key" to someone who has not entered one sends them
        // hunting for a problem that isn't there.
        Ok(resp) if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 => {
            let sent_key = api_key.is_some_and(|k| !k.trim().is_empty());
            let detail = resp
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|b| b["error"]["message"].as_str().map(str::to_string));
            let base_msg = if sent_key {
                "Le proxy a refusé cette clé (401/403). Vérifiez qu'elle est valide et \
                 autorisée sur cet endpoint."
            } else {
                "Ce proxy exige une clé : saisissez-la dans le champ « Clé » ci-dessus. \
                 (Sa page d'accueil reste ouverte sans clé, seules les routes /v1/* sont \
                 protégées.)"
            };
            Err((
                "unauthorized".into(),
                match detail {
                    Some(d) => format!("{base_msg}\n\nRéponse du proxy : {d}"),
                    None => base_msg.to_string(),
                },
            ))
        }
        Ok(resp) => Err((
            "unreachable".into(),
            format!("Le proxy a répondu {} sur /v1/models.", resp.status()),
        )),
        Err(e) if e.is_timeout() || e.is_connect() => Err((
            if which::which("litellm").is_ok() {
                "offline".into()
            } else {
                "not_installed".into()
            },
            if which::which("litellm").is_ok() {
                "Aucune réponse. Le proxy est-il lancé ? litellm --config <config.yaml>".into()
            } else {
                "LiteLLM n'est pas installé. Kronn peut l'installer (Installer ci-dessus).".into()
            },
        )),
        Err(e) => Err(("offline".into(), format!("Connexion impossible : {}", e))),
    }
}

/// Ask the proxy which model backs each alias. Best-effort: `/model/info` is
/// optional and often admin-gated, and an alias list without provenance is
/// still usable.
async fn enrich_with_backing_models(
    base: &str,
    api_key: Option<&str>,
    models: &mut [LiteLlmModel],
) {
    let mut req = client(5).get(format!("{}/model/info", base));
    if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
        req = req.bearer_auth(key);
    }
    let Ok(resp) = req.send().await else { return };
    if !resp.status().is_success() {
        return;
    }
    let Ok(body) = resp.json::<serde_json::Value>().await else {
        return;
    };
    let Some(entries) = body["data"].as_array() else {
        return;
    };
    for m in models.iter_mut() {
        let Some(entry) = entries.iter().find(|e| e["model_name"] == m.id.as_str()) else {
            continue;
        };
        let Some(backing) = entry["litellm_params"]["model"].as_str() else {
            continue;
        };
        // LiteLLM spells the route as `<provider>/<model>`; a bare name means
        // the provider is implicit (OpenAI), so claim nothing.
        m.provider = backing
            .split_once('/')
            .map(|(p, _)| p.trim_end_matches("_chat").to_string());
        m.backing_model = Some(backing.to_string());
    }
}

/// A cheap real invocation, unlike `/v1/models`, proves that the proxy's
/// upstream project, region and entitlements can actually serve the alias.
async fn probe_model(base: &str, api_key: Option<&str>, model: &str) -> Result<(), (u16, String)> {
    let body = serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": "Reply only: OK" }],
        "max_tokens": 16,
        "temperature": 0,
        "stream": false,
    });
    let mut request = client(45)
        .post(format!("{base}/v1/chat/completions"))
        .json(&body);
    if let Some(key) = api_key.filter(|key| !key.trim().is_empty()) {
        request = request.bearer_auth(key);
    }
    match request.send().await {
        Ok(response) if response.status().is_success() => Ok(()),
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            Err((status, body))
        }
        Err(error) => Err((503, format!("LiteLLM unreachable: {error}"))),
    }
}

#[derive(Debug, PartialEq)]
enum ModelRetryProbe {
    Healthy,
    NotInCatalogue,
    ModelFailed(u16, String),
    CatalogueUnavailable(String),
}

async fn probe_model_for_retry(base: &str, api_key: Option<&str>, model: &str) -> ModelRetryProbe {
    let catalogue = match probe(base, api_key).await {
        Ok(models) => models,
        Err((status, hint)) => {
            return ModelRetryProbe::CatalogueUnavailable(format!("{status}: {hint}"));
        }
    };
    if !catalogue.iter().any(|candidate| candidate.id == model) {
        return ModelRetryProbe::NotInCatalogue;
    }
    match probe_model(base, api_key, model).await {
        Ok(()) => ModelRetryProbe::Healthy,
        Err((status, error)) => ModelRetryProbe::ModelFailed(status, error),
    }
}

/// POST /api/lite-llm/test
///
/// Validate an endpoint + key pair and, only on success, persist it. The card
/// gates model selection on `saved`.
pub async fn test(
    State(state): State<AppState>,
    Json(req): Json<LiteLlmTestRequest>,
) -> Json<ApiResponse<LiteLlmTestResponse>> {
    let base = normalize_url(&req.base_url);
    if base == "http://" {
        return Json(ApiResponse::err("Endpoint requis"));
    }
    if req.api_key.is_some() {
        if let Err(locked) = crate::core::credential_store::refuse_credential_change() {
            return Json(ApiResponse::err(locked));
        }
    }

    // An omitted key means "keep what is stored"; an empty one means "clear".
    let effective_key: Option<String> = match req.api_key.as_deref() {
        Some(k) if k.trim().is_empty() => None,
        Some(k) => Some(k.to_string()),
        None => lite_llm_api_key(&state).await,
    };

    match probe(&base, effective_key.as_deref()).await {
        Ok(models) => {
            // Changed on a copy, adopted only once saved.
            let mut live = state.config.write().await;
            let mut cfg = live.clone();
            cfg.agents.lite_llm.base_url = Some(base.clone());
            // Only touch the store when the caller actually sent a key, so a
            // re-test from the card doesn't wipe a working credential.
            if let Some(k) = req.api_key.as_deref() {
                upsert_key(&mut cfg, k);
            }
            let saved = match config::save(&cfg).await {
                Ok(_) => {
                    *live = cfg;
                    true
                }
                Err(e) => {
                    tracing::warn!("LiteLLM config save failed: {}", e);
                    false
                }
            };
            let hint = if models.is_empty() {
                Some(
                    "Le proxy répond mais ne déclare aucun modèle. Ajoutez-en un dans son \
                     config.yaml, puis relancez-le."
                        .to_string(),
                )
            } else if !saved {
                Some("Connexion OK mais l'enregistrement a échoué.".to_string())
            } else {
                None
            };
            Json(ApiResponse::ok(LiteLlmTestResponse {
                ok: true,
                saved,
                status: "online".into(),
                endpoint: base,
                models,
                hint,
            }))
        }
        Err((status, hint)) => Json(ApiResponse::ok(LiteLlmTestResponse {
            ok: false,
            saved: false,
            status,
            endpoint: base,
            models: vec![],
            hint: Some(hint),
        })),
    }
}

/// Replace the active LiteLLM key, or clear it when `value` is blank.
fn upsert_key(cfg: &mut AppConfig, value: &str) {
    cfg.tokens.keys.retain(|k| k.provider != PROVIDER);
    if value.trim().is_empty() {
        return;
    }
    cfg.tokens.keys.push(ApiKey {
        id: uuid::Uuid::new_v4().to_string(),
        name: "LiteLLM proxy".into(),
        provider: PROVIDER.into(),
        value: value.to_string(),
        active: true,
    });
}

/// GET /api/lite-llm/health
pub async fn health(State(state): State<AppState>) -> Json<ApiResponse<LiteLlmHealthResponse>> {
    let base = lite_llm_base_url(&state).await;
    let key = lite_llm_api_key(&state).await;
    let configured = {
        let cfg = state.config.read().await;
        cfg.agents.lite_llm.base_url.is_some()
    };

    match probe(&base, key.as_deref()).await {
        Ok(models) => {
            let hint = if models.is_empty() {
                Some("Le proxy répond mais ne déclare aucun modèle.".into())
            } else {
                None
            };
            Json(ApiResponse::ok(LiteLlmHealthResponse {
                status: "online".into(),
                endpoint: base,
                models_count: models.len() as u32,
                hint,
                configured,
            }))
        }
        Err((status, hint)) => Json(ApiResponse::ok(LiteLlmHealthResponse {
            status,
            endpoint: base,
            models_count: 0,
            hint: Some(hint),
            configured,
        })),
    }
}

/// GET /api/lite-llm/models
///
/// Whatever the operator declared in `config.yaml` is the truth — unlike
/// Ollama there is no local registry to fall back on.
pub async fn models(State(state): State<AppState>) -> Json<ApiResponse<LiteLlmModelsResponse>> {
    let base = lite_llm_base_url(&state).await;
    let key = lite_llm_api_key(&state).await;
    let models = probe(&base, key.as_deref()).await.unwrap_or_default();
    Json(ApiResponse::ok(LiteLlmModelsResponse { models }))
}

/// GET /api/lite-llm/model-failures — failures for the currently configured
/// endpoint only. Repointing LiteLLM never leaks stale warnings from the old
/// proxy into the new card.
pub async fn model_failures(
    State(state): State<AppState>,
) -> Json<ApiResponse<LiteLlmModelFailuresResponse>> {
    let endpoint = lite_llm_base_url(&state).await;
    let failures = state
        .db
        .with_read_conn(move |conn| Ok(crate::db::lite_llm_model_failures::list(conn, &endpoint)?))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(LiteLlmModelFailuresResponse { failures }))
}

/// DELETE /api/lite-llm/model-failures — forget one diagnostic for the
/// currently configured endpoint. A future runtime failure records it again.
pub async fn forget_model_failure(
    State(state): State<AppState>,
    Json(request): Json<LiteLlmModelRetryRequest>,
) -> Json<ApiResponse<bool>> {
    let model = request.model.trim().to_string();
    if model.is_empty() {
        return Json(ApiResponse::err("Model required"));
    }
    let endpoint = lite_llm_base_url(&state).await;
    let cleared = state
        .db
        .with_conn(move |conn| {
            Ok(crate::db::lite_llm_model_failures::clear(
                conn, &endpoint, &model,
            )?)
        })
        .await
        .unwrap_or(false);
    Json(ApiResponse::ok(cleared))
}

/// POST /api/lite-llm/model-failures/retry — verify the alias is still in the
/// proxy catalogue, then run a real minimal completion. A healthy response
/// clears the warning; a failure refreshes its diagnostic.
pub async fn retry_model(
    State(state): State<AppState>,
    Json(request): Json<LiteLlmModelRetryRequest>,
) -> Json<ApiResponse<LiteLlmModelRetryResponse>> {
    let model = request.model.trim().to_string();
    if model.is_empty() {
        return Json(ApiResponse::err("Model required"));
    }
    let endpoint = lite_llm_base_url(&state).await;
    let key = lite_llm_api_key(&state).await;
    match probe_model_for_retry(&endpoint, key.as_deref(), &model).await {
        ModelRetryProbe::Healthy => {
            let endpoint_for_db = endpoint.clone();
            let model_for_db = model.clone();
            let _ = state
                .db
                .with_conn(move |conn| {
                    Ok(crate::db::lite_llm_model_failures::clear(
                        conn,
                        &endpoint_for_db,
                        &model_for_db,
                    )?)
                })
                .await;
            // The catalogue flag follows the same verdict as the failure memory.
            clear_unreachable_model(&state.db, &legacy_runtime_target(&state.db).await, &model)
                .await;
            Json(ApiResponse::ok(LiteLlmModelRetryResponse {
                healthy: true,
                failure: None,
            }))
        }
        ModelRetryProbe::CatalogueUnavailable(error) => Json(ApiResponse::err(error)),
        outcome => {
            let from_model_call = matches!(outcome, ModelRetryProbe::ModelFailed(..));
            let (status, error) = match outcome {
                ModelRetryProbe::NotInCatalogue => (410, MODEL_NOT_IN_CATALOGUE.to_string()),
                ModelRetryProbe::ModelFailed(status, error) => (status, error),
                ModelRetryProbe::Healthy | ModelRetryProbe::CatalogueUnavailable(_) => {
                    unreachable!()
                }
            };
            let endpoint_for_db = endpoint.clone();
            let model_for_db = model.clone();
            let error_for_db = error.clone();
            let _ = state
                .db
                .with_conn(move |conn| {
                    crate::db::lite_llm_model_failures::record(
                        conn,
                        &endpoint_for_db,
                        &model_for_db,
                        status,
                        &error_for_db,
                    )?;
                    Ok(())
                })
                .await;
            if from_model_call {
                flag_unreachable_model(
                    &state.db,
                    &legacy_runtime_target(&state.db).await,
                    &model,
                    status,
                    &error,
                )
                .await;
            }
            let endpoint_for_db = endpoint.clone();
            let model_for_db = model.clone();
            let failure = state
                .db
                .with_read_conn(move |conn| {
                    Ok(
                        crate::db::lite_llm_model_failures::list(conn, &endpoint_for_db)?
                            .into_iter()
                            .find(|failure| failure.model == model_for_db),
                    )
                })
                .await
                .ok()
                .flatten();
            Json(ApiResponse::ok(LiteLlmModelRetryResponse {
                healthy: false,
                failure,
            }))
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    fn stored_endpoint_wins_and_is_normalised() {
        assert_eq!(
            resolve_base_url(Some("proxy.example.test:4000/")),
            "http://proxy.example.test:4000"
        );
        assert_eq!(
            resolve_base_url(Some("https://proxy.example.test")),
            "https://proxy.example.test"
        );
    }

    #[test]
    #[serial]
    fn blank_stored_endpoint_falls_through_to_the_default_port() {
        let prev = crate::core::child_env::var("LITELLM_BASE_URL").ok();
        crate::core::child_env::remove_var("LITELLM_BASE_URL");
        for stored in [None, Some(""), Some("   ")] {
            assert!(
                resolve_base_url(stored).ends_with(":4000"),
                "unexpected for {stored:?}: {}",
                resolve_base_url(stored)
            );
        }
        if let Some(p) = prev {
            crate::core::child_env::set_var("LITELLM_BASE_URL", p);
        }
    }

    #[test]
    fn upsert_key_replaces_and_clearing_removes() {
        let mut cfg = crate::core::config::default_config();
        upsert_key(&mut cfg, "sk-one");
        assert_eq!(cfg.tokens.active_key_for(PROVIDER), Some("sk-one"));
        // A second write must not leave the first key behind.
        upsert_key(&mut cfg, "sk-two");
        assert_eq!(
            cfg.tokens
                .keys
                .iter()
                .filter(|k| k.provider == PROVIDER)
                .count(),
            1
        );
        assert_eq!(cfg.tokens.active_key_for(PROVIDER), Some("sk-two"));
        upsert_key(&mut cfg, "");
        assert_eq!(cfg.tokens.active_key_for(PROVIDER), None);
    }

    // ── KT-941 — a listed model that cannot be served ────────────────────

    #[test]
    fn a_not_found_or_a_proxy_allow_list_refusal_is_a_verdict_on_the_model() {
        use ModelUnavailableReason::{AccessDenied, NotFound};
        let vertex_404 = "Publisher Model `projects/p/locations/us-east5/publishers/anthropic/models/claude-sonnet-5` was not found or your project does not have access to it.";
        assert_eq!(classify_model_failure(404, vertex_404), Some(NotFound));
        assert_eq!(classify_model_failure(404, ""), Some(NotFound));
        assert_eq!(classify_model_failure(410, "retired"), Some(NotFound));
        // The 01/10 case: `vertex_ai/claude-fable-5` answered 401, not 404.
        assert_eq!(
            classify_model_failure(
                401,
                "Not allowed to access model due to tags configuration. Model=vertex_ai/claude-fable-5"
            ),
            Some(AccessDenied)
        );
        assert_eq!(
            classify_model_failure(
                403,
                "Key not allowed to access model. This key can only access models=['gpt-5.1']"
            ),
            Some(AccessDenied)
        );
    }

    #[test]
    fn a_rejected_key_a_bad_payload_or_a_flaky_upstream_is_not_held_against_the_model() {
        // A wrong key fails every model the same way; flagging them all would
        // empty the catalogue over one typo.
        assert_eq!(
            classify_model_failure(
                401,
                "Authentication Error, Invalid proxy server token passed"
            ),
            None
        );
        assert_eq!(classify_model_failure(403, "Forbidden"), None);
        assert_eq!(classify_model_failure(401, ""), None);
        // Ambiguous or transient: 400/422 may be the payload, 429/5xx pass.
        for status in [400, 408, 422, 429, 500, 502, 503] {
            assert_eq!(
                classify_model_failure(status, "not allowed"),
                None,
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn a_failed_call_flags_the_model_in_the_catalogue_and_a_good_one_clears_it() {
        use crate::models::{AgentType, ModelAvailability};
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            crate::db::model_catalog::reconcile_live(
                conn,
                "http:conn",
                &AgentType::LiteLlm,
                &["vertex_ai/claude-sonnet-5", "claude-sonnet-4-6"].map(|id| {
                    crate::db::model_catalog::DiscoveredModel {
                        model_id: id.into(),
                        display_name: id.into(),
                        resolved_model: None,
                        description: None,
                        capabilities: vec![],
                        reasoning_modes: vec![],
                        default_reasoning_mode: None,
                    }
                }),
            )?;
            Ok(())
        })
        .await
        .unwrap();
        async fn entry(db: &crate::db::Database, id: &str) -> crate::models::CatalogModelEntry {
            let id = id.to_string();
            db.with_read_conn(move |conn| {
                Ok(crate::db::model_catalog::get(conn, "http:conn", &id)?.unwrap())
            })
            .await
            .unwrap()
        }

        // A bad key says nothing about the model.
        assert!(
            !flag_unreachable_model(
                &db,
                "http:conn",
                "vertex_ai/claude-sonnet-5",
                401,
                "Invalid proxy server token"
            )
            .await
        );
        assert_eq!(
            entry(&db, "vertex_ai/claude-sonnet-5").await.availability,
            ModelAvailability::Available
        );

        assert!(
            flag_unreachable_model(
                &db,
                "http:conn",
                "vertex_ai/claude-sonnet-5",
                404,
                "was not found or your project does not have access"
            )
            .await
        );
        let flagged = entry(&db, "vertex_ai/claude-sonnet-5").await;
        assert_eq!(flagged.availability, ModelAvailability::Unavailable);
        assert_eq!(
            flagged.unavailable_reason,
            Some(ModelUnavailableReason::NotFound)
        );
        let detail = flagged.unavailable_detail.unwrap();
        assert!(detail.contains("HTTP 404"), "{detail}");
        assert!(detail.contains("Choose another model"), "{detail}");
        assert!(!detail.contains("project does not have access"), "{detail}");
        assert_eq!(
            entry(&db, "claude-sonnet-4-6").await.availability,
            ModelAvailability::Available
        );

        assert!(clear_unreachable_model(&db, "http:conn", "vertex_ai/claude-sonnet-5").await);
        assert_eq!(
            entry(&db, "vertex_ai/claude-sonnet-5").await.availability,
            ModelAvailability::Available
        );
    }

    #[tokio::test]
    async fn model_probe_is_a_real_minimal_completion_with_auth() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer proxy-key"))
            .and(body_partial_json(serde_json::json!({
                "model": "model-a",
                "stream": false,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": "OK" } }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        assert_eq!(
            probe_model(&server.uri(), Some("proxy-key"), "model-a").await,
            Ok(())
        );
    }

    #[tokio::test]
    async fn model_probe_preserves_upstream_status_and_diagnostic() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(404).set_body_string("publisher model missing"))
            .mount(&server)
            .await;

        let failure = probe_model(&server.uri(), None, "missing-model")
            .await
            .expect_err("404 must stay unhealthy");
        assert_eq!(failure.0, 404);
        assert_eq!(failure.1, "publisher model missing");
    }

    #[tokio::test]
    async fn retry_probe_does_not_invoke_a_model_removed_from_the_catalogue() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "id": "replacement-model" }]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        assert_eq!(
            probe_model_for_retry(&server.uri(), None, "disabled-model").await,
            ModelRetryProbe::NotInCatalogue
        );
    }

    /// OpenRouter answers 404 when no endpoint takes the tools or a parameter of
    /// one request: that says nothing about the model.
    #[test]
    fn a_404_about_the_request_is_no_verdict_on_the_model() {
        assert_eq!(
            classify_model_failure(404, "No endpoints found that support tool use."),
            None
        );
        assert_eq!(
            classify_model_failure(404, "No endpoints found for vendor/model."),
            Some(ModelUnavailableReason::NotFound)
        );
    }
}
