//! Executor for `StepType::Notify` (0.3.5).
//!
//! Direct HTTP webhook — zero agent tokens. Typical use cases:
//! - send a Slack/Teams/Discord notification when a workflow completes
//! - trigger a downstream pipeline via a custom webhook
//! - create a ticket in an external tracker from the aggregated output
//!
//! Design:
//! - URL + body are rendered via the template engine just like agent
//!   prompts (so `{{steps.audit.summary}}` etc. work).
//! - Supported methods: POST, PUT, GET. GET skips the body.
//! - 30 s timeout. Status 2xx = Success, else Failed with the response
//!   excerpt (first 512 bytes) as output so the operator can debug.
//! - Structured output: `{data: {http_status, response_excerpt}, status, summary}`.

use std::time::{Duration, Instant};

use crate::models::*;

use super::steps::StepOutcome;
use super::template::TemplateContext;

/// Per-request timeout. Matches the default agent stall ceiling roughly —
/// notification endpoints should answer in seconds, not minutes.
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// Size of the response snippet recorded in the step output (characters).
const RESPONSE_EXCERPT_LIMIT: usize = 512;

/// A webhook's credentials: its header values, its query values and the
/// path segments after the first (Slack-style tokens live there).
/// `path_segments()` yields each segment as serialised (`sec^ret` is
/// `sec%5Eret` since url 2.5.9): the decoded segment, the token a server
/// echoes back, is registered too. So is the user info, both as serialised
/// and decoded: the password always, each form of the user name from
/// [`MIN_ANYWHERE_LEN`](crate::core::secret_scrub::MIN_ANYWHERE_LEN) bytes
/// (gated on its own length: `ab%5E%3A` is 8 bytes, decoded 4). Each query
/// value is registered form-decoded (`query_pairs()`, a `+` read as a space),
/// as written in the query and percent-decoded, the token as a server
/// echoes it (`AbC+dEf/ghIJ==`); a pair with no `=` is a value whole
/// (`?SecretTokenWithoutEquals`), as written, percent-decoded and
/// form-decoded (`AbC+dEf` read as `AbC dEf`), and a value holding `;` adds
/// its pieces (`AbC+dEf/ghIJ==;v=1`: the token, not `v=1`; `v=1;token=…`:
/// the token after the later piece's `=`). A path segment holding `;`
/// (`AbCdEf123456;v=1`) adds its pieces from 8 bytes. An `Authorization:
/// Basic` value adds the password and `user:password` it decodes to.
fn notify_secrets(
    url: &reqwest::Url,
    headers: &std::collections::HashMap<String, String>,
) -> crate::core::secret_scrub::SecretSet {
    use crate::core::secret_scrub::{
        add_basic_authorization, add_semicolon_pieces, bare_query_tokens, literal_query_values,
        percent_decode, MIN_ANYWHERE_LEN,
    };
    let mut set = crate::core::secret_scrub::SecretSet::new();
    if let Some(password) = url.password() {
        set.add(password);
        set.add(&percent_decode(password));
    }
    for user in [url.username().to_string(), percent_decode(url.username())] {
        if user.len() >= MIN_ANYWHERE_LEN {
            set.add(&user);
        }
    }
    for (name, value) in headers {
        if ["content-type", "accept"]
            .iter()
            .any(|plain| name.eq_ignore_ascii_case(plain))
        {
            continue;
        }
        set.add(value);
        if let Some((_, token)) = value.split_once(' ') {
            set.add(token);
        }
        add_basic_authorization(&mut set, value);
    }
    for (_, value) in url.query_pairs() {
        set.add(&value);
        add_semicolon_pieces(&mut set, &value, 0);
    }
    for value in literal_query_values(url) {
        set.add(value);
        set.add(&percent_decode(value));
        add_semicolon_pieces(&mut set, value, 0);
    }
    for token in bare_query_tokens(url) {
        set.add(&token);
    }
    for segment in url.path_segments().into_iter().flatten().skip(1) {
        if segment.len() >= MIN_ANYWHERE_LEN {
            set.add(segment);
            let decoded = percent_decode(segment);
            if decoded.len() >= MIN_ANYWHERE_LEN {
                set.add(&decoded);
            }
        }
        add_semicolon_pieces(&mut set, segment, MIN_ANYWHERE_LEN);
    }
    set
}

pub async fn execute_notify_step(step: &WorkflowStep, ctx: &TemplateContext) -> StepOutcome {
    execute_notify_step_with_policy(step, ctx, true).await
}

/// `enforce_public_ip = false` is for tests hitting a local wiremock —
/// mirrors `SecurityPolicy::allow_loopback_for_tests` on the ApiCall side.
pub async fn execute_notify_step_with_policy(
    step: &WorkflowStep,
    ctx: &TemplateContext,
    enforce_public_ip: bool,
) -> StepOutcome {
    let start = Instant::now();

    // ── Validate + extract config ───────────────────────────────────────
    let config = match step.notify_config.as_ref() {
        Some(c) => c,
        None => return fail(step, start, "Notify step missing `notify_config`"),
    };
    if config.url.is_empty() {
        return fail(step, start, "Notify step: `url` is empty");
    }

    let method_upper = config.method.to_uppercase();
    let method = match method_upper.as_str() {
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "GET" => reqwest::Method::GET,
        other => {
            return fail(
                step,
                start,
                format!(
                    "Notify step: unsupported method `{}` (allowed: POST, PUT, GET)",
                    other
                ),
            )
        }
    };

    // ── Render URL + body via the template engine ───────────────────────
    let url = match ctx.render_strict(&config.url) {
        Ok(u) => u,
        Err(e) => return fail(step, start, format!("Template render error on url: {}", e)),
    };
    let body = match ctx.render_strict(&config.body_template) {
        Ok(b) => b,
        Err(e) => return fail(step, start, format!("Template render error on body: {}", e)),
    };

    // ── SSRF guard (2026-06-10 audit P1) ────────────────────────────────
    // The URL is templated — a value coming from an upstream step's output
    // could point the webhook at localhost / private ranges (cloud metadata,
    // the Kronn backend itself, …). ApiCall has had this guard since 0.6;
    // Notify fired unchecked. Same public-IP assertion, same loud failure.
    let parsed_url = match reqwest::Url::parse(&url) {
        Ok(u) => u,
        Err(e) => {
            return fail(
                step,
                start,
                format!("Notify: invalid URL after templating: {e}"),
            )
        }
    };
    // Built as soon as the URL parses, so every text this step returns goes
    // through it: the refusals below carry a host, never a path, query or
    // header value (`assert_public_ip`, `safe_http`'s `Blocked` reasons, a
    // transport error printed `without_url`), so today they read the same;
    // the scrub keeps that true if one ever carries more.
    let secrets = notify_secrets(&parsed_url, &config.headers);
    if enforce_public_ip {
        if let Err(e) = super::api_call_security::assert_public_ip(&parsed_url).await {
            return fail(step, start, secrets.scrub(&format!("Security: {e}")));
        }
    }
    // Redacted form for EVERYTHING we persist (output, summary). Webhook
    // secrets often live in the PATH (hooks.slack.com/services/T…/B…/xxx),
    // so we keep scheme + host + first path segment only.
    let redacted_url = redact_notify_url(&parsed_url);

    // ── Build and fire the request ──────────────────────────────────────
    use crate::core::safe_http::{self, ClientOptions, Outbound, Redirects, SendError};
    let destinations = notify_destinations(enforce_public_ip);
    let client = match safe_http::client(
        destinations,
        ClientOptions::new(Redirects::Manual).timeout(NOTIFY_TIMEOUT),
    ) {
        Ok(c) => c,
        Err(e) => return fail(step, start, e),
    };

    let mut headers = reqwest::header::HeaderMap::new();
    // Every configured header may hold the webhook's credential.
    let mut secret_headers = Vec::new();
    for (k, v) in &config.headers {
        let name = match reqwest::header::HeaderName::from_bytes(k.as_bytes()) {
            Ok(n) => n,
            Err(_) => return fail(step, start, format!("Notify: invalid header name `{k}`")),
        };
        let value = match reqwest::header::HeaderValue::from_str(v) {
            Ok(v) => v,
            Err(_) => {
                return fail(
                    step,
                    start,
                    format!("Notify: invalid value for header `{k}`"),
                )
            }
        };
        secret_headers.push(name.clone());
        headers.append(name, value);
    }
    let send_body = method != reqwest::Method::GET && !body.is_empty();
    let secret_query_keys: Vec<String> = parsed_url
        .query_pairs()
        .map(|(k, _)| k.into_owned())
        .collect();
    let attach_body = |req: safe_http::SafeRequest| {
        if send_body {
            req.body(body.clone())
        } else {
            req
        }
    };
    let response = match safe_http::send_following(
        &client,
        Outbound {
            method: method.clone(),
            url: parsed_url.clone(),
            headers,
            secret_headers: &secret_headers,
            secret_query_keys: &secret_query_keys,
            attach_body: &attach_body,
            has_body: send_body,
            pinned_base: None,
            hop_guard: None,
        },
    )
    .await
    {
        Ok(r) => r,
        Err(SendError::Blocked(reason)) => {
            return fail(step, start, secrets.scrub(&format!("Security: {reason}")))
        }
        // SendError's Display never carries the URL, whose path may hold the
        // webhook's secret.
        Err(error) => {
            return fail(
                step,
                start,
                secrets.scrub(&format!("HTTP request failed: {error}")),
            )
        }
    };

    let status = response.status();
    // Scrubbed before the cut, so a secret straddling the limit cannot leave
    // a readable prefix.
    let excerpt = match response.bytes().await {
        Ok(bytes) => {
            // The whole buffered body: a window cut first could split a
            // secret and let its prefix survive into the excerpt.
            let scrubbed = secrets.scrub(&String::from_utf8_lossy(&bytes));
            scrubbed.chars().take(RESPONSE_EXCERPT_LIMIT).collect()
        }
        Err(_) => String::new(),
    };

    let http_status = status.as_u16();
    let is_success = status.is_success();

    // ── Build structured output so downstream steps can chain on data ───
    // 0.8.5 — canonical envelope via shared formatter. Always emits
    // `[SIGNAL: OK|ERROR]` so `on_result` rules can branch on the
    // delivery success without parsing the JSON. Cf.
    // [[project_step_output_homogenisation_0_9_0]].
    let status_str = if is_success { "OK" } else { "ERROR" };
    // Persist only the REDACTED url (audit P1: full webhook URLs — Slack
    // tokens live in the path — used to land verbatim in run outputs).
    let summary = format!("{} {} → {}", method.as_str(), redacted_url, http_status);
    let output = super::step_output_format::format_step_output(
        serde_json::json!({
            "http_status": http_status,
            "response_excerpt": excerpt,
            "url": redacted_url,
            "method": method.as_str(),
        }),
        status_str,
        &summary,
        None,
        &[status_str],
    );

    // 2026-06-10 audit P1 — the runner only honours `outcome.condition_action`;
    // returning None here meant `on_result` rules on Notify steps were
    // silently dead: a Slack 5xx with a declared `ERROR → Skip` recovery
    // still tipped the whole run into rollback. Evaluate like ApiCall does.
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(condition_label);
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: if is_success {
                RunStatus::Success
            } else {
                RunStatus::Failed
            },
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

/// Public addresses only, except the test-only loopback allowance.
fn notify_destinations(enforce_public_ip: bool) -> crate::core::safe_http::SafeHttpPolicy {
    #[cfg(any(test, feature = "test-support"))]
    if !enforce_public_ip {
        return crate::core::safe_http::SafeHttpPolicy::PublicOrLoopbackForTests;
    }
    let _ = enforce_public_ip;
    crate::core::safe_http::SafeHttpPolicy::Public
}

/// Redact a webhook URL for persistence: scheme + host + FIRST path
/// segment only. Unlike API base URLs, webhook secrets commonly live in
/// the path itself (`hooks.slack.com/services/T…/B…/secret`) — query-only
/// redaction would still leak them into run outputs and logs.
fn redact_notify_url(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or("?");
    let first_seg = url
        .path_segments()
        .and_then(|mut s| s.next())
        .filter(|s| !s.is_empty());
    match first_seg {
        Some(seg) => format!("{}://{}/{}/…", url.scheme(), host, seg),
        None => format!("{}://{}/", url.scheme(), host),
    }
}

/// Human label for a fired condition — same convention as the ApiCall
/// executor (`Stop` / `Skip` / `Goto:<target>`).
fn condition_label(a: &crate::models::ConditionAction) -> String {
    use crate::models::ConditionAction;
    match a {
        ConditionAction::Stop => "Stop".to_string(),
        ConditionAction::Skip => "Skip".to_string(),
        ConditionAction::Goto { step_name, .. } => format!("Goto:{step_name}"),
    }
}

fn fail(step: &WorkflowStep, start: Instant, msg: impl Into<String>) -> StepOutcome {
    let output: String = msg.into();
    // Same fix as the success path: config/transport failures must still
    // honour declared `on_result` recovery rules.
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(condition_label);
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
    use std::collections::HashMap;

    fn make_step(config: NotifyConfig) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            name: "notify".into(),
            step_type: StepType::Notify,
            description: None,
            agent: AgentType::ClaudeCode, // ignored for Notify, default for serialization
            prompt_template: String::new(),
            mode: StepMode::Normal,
            output_format: StepOutputFormat::FreeText,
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
            notify_config: Some(config),
            api_plugin_slug: None,
            api_config_id: None,
            api_endpoint_path: None,
            api_method: None,
            api_path_params: None,
            api_query: None,
            api_headers: None,
            api_body: None,
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: None,
            api_max_retries: None,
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

    #[tokio::test]
    async fn notify_rejects_missing_config() {
        let mut step = make_step(NotifyConfig {
            url: "http://x".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: String::new(),
        });
        step.notify_config = None;
        let ctx = TemplateContext::new();
        let out = execute_notify_step_with_policy(&step, &ctx, false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(out.result.output.contains("missing `notify_config`"));
    }

    #[tokio::test]
    async fn notify_rejects_empty_url() {
        let step = make_step(NotifyConfig {
            url: "".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: String::new(),
        });
        let ctx = TemplateContext::new();
        let out = execute_notify_step_with_policy(&step, &ctx, false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(out.result.output.contains("`url` is empty"));
    }

    #[tokio::test]
    async fn notify_rejects_unsupported_method() {
        let step = make_step(NotifyConfig {
            url: "http://x".into(),
            method: "DELETE".into(),
            headers: HashMap::new(),
            body_template: String::new(),
        });
        let ctx = TemplateContext::new();
        let out = execute_notify_step_with_policy(&step, &ctx, false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(out.result.output.contains("unsupported method"));
    }

    #[tokio::test]
    async fn notify_renders_templates_in_url_and_body() {
        // Spin up a tiny local echo server; capture the request body.
        // 0.8.6 (#58) — bind directly with tokio's TcpListener (no std
        // bind + drop + rebind race). Pre-fix this flaked under
        // `--test-threads=8` because another test could grab the port
        // between the std listener drop and the tokio re-bind.
        let received_body = std::sync::Arc::new(tokio::sync::Mutex::new(String::new()));
        let received_path = std::sync::Arc::new(tokio::sync::Mutex::new(String::new()));
        let body_clone = received_body.clone();
        let path_clone = received_path.clone();

        let app = axum::Router::new().route(
            "/hook/{stage}",
            axum::routing::post(
                move |axum::extract::Path(stage): axum::extract::Path<String>, body: String| {
                    let body_store = body_clone.clone();
                    let path_store = path_clone.clone();
                    async move {
                        *body_store.lock().await = body;
                        *path_store.lock().await = stage;
                        axum::Json(serde_json::json!({"received": true}))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        // Give the server a moment to start listening.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let mut ctx = TemplateContext::new();
        ctx.set_step_output("audit", "plan_ready");
        let step = make_step(NotifyConfig {
            url: format!("http://127.0.0.1:{}/hook/{{{{steps.audit.output}}}}", port),
            method: "POST".into(),
            headers: {
                let mut h = HashMap::new();
                h.insert("Content-Type".into(), "application/json".into());
                h
            },
            body_template: r#"{"stage":"{{steps.audit.output}}"}"#.into(),
        });

        let out = execute_notify_step_with_policy(&step, &ctx, false).await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "unexpected failure: {}",
            out.result.output
        );
        assert_eq!(
            out.result.tokens_used,
            Some(0),
            "Notify must never consume tokens"
        );

        // URL template expanded
        assert_eq!(received_path.lock().await.as_str(), "plan_ready");
        // Body template expanded
        assert!(received_body
            .lock()
            .await
            .contains(r#""stage":"plan_ready""#));

        // Structured output carries http_status + summary for downstream chaining
        let parsed =
            crate::workflows::step_output_format::parse_envelope_for_test(&out.result.output);
        assert_eq!(parsed["status"], "OK");
        assert_eq!(parsed["data"]["http_status"], 200);
        assert!(parsed["summary"].as_str().unwrap().contains("200"));
    }

    #[tokio::test]
    async fn notify_marks_non_2xx_as_failed_with_excerpt() {
        // 0.8.6 (#58) — same race fix as notify_renders_templates_in_url_and_body.
        let app = axum::Router::new().route(
            "/fail",
            axum::routing::post(|| async {
                (axum::http::StatusCode::BAD_REQUEST, "nope, bad payload")
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let step = make_step(NotifyConfig {
            url: format!("http://127.0.0.1:{}/fail", port),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        let parsed =
            crate::workflows::step_output_format::parse_envelope_for_test(&out.result.output);
        assert_eq!(parsed["status"], "ERROR");
        assert_eq!(parsed["data"]["http_status"], 400);
        assert!(parsed["data"]["response_excerpt"]
            .as_str()
            .unwrap()
            .contains("nope, bad payload"));
    }

    /// 2026-06-10 audit P1 — webhook secrets often live in the URL PATH
    /// (Slack: /services/T…/B…/<token>). Persisted outputs carry only
    /// scheme + host + first segment.
    #[test]
    fn redact_notify_url_keeps_only_first_path_segment() {
        let url = reqwest::Url::parse(
            "https://hooks.slack.com/services/T0001/B0002/supersecrettoken?x=1",
        )
        .unwrap();
        let red = redact_notify_url(&url);
        assert_eq!(red, "https://hooks.slack.com/services/…");
        assert!(!red.contains("supersecrettoken"));
        assert!(!red.contains("B0002"));
        // Bare host stays readable.
        let bare = reqwest::Url::parse("https://example.com/").unwrap();
        assert_eq!(redact_notify_url(&bare), "https://example.com/");
    }

    /// 2026-06-10 audit P1 — SSRF guard: a templated URL resolving to
    /// localhost/private ranges must fail the step, like ApiCall does.
    #[tokio::test]
    async fn notify_refuses_private_target() {
        let step = make_step(NotifyConfig {
            url: "http://127.0.0.1:9/hook".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step(&step, &TemplateContext::new()).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("Security"),
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn notify_redirect_to_cloud_metadata_is_refused() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("location", "http://169.254.169.254/latest/meta-data/"),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("Security: redirect refused"),
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn notify_cross_host_redirect_drops_every_configured_header() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let origin = MockServer::start().await;
        let other = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .respond_with(ResponseTemplate::new(303).insert_header(
                "location",
                format!("http://localhost:{}/sink", other.address().port()),
            ))
            .mount(&origin)
            .await;
        Mock::given(method("GET"))
            .and(path("/sink"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&other)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook", origin.uri()),
            method: "POST".into(),
            headers: HashMap::from([
                (
                    "Authorization".to_string(),
                    "Bearer hook-secret".to_string(),
                ),
                ("X-Webhook-Token".to_string(), "hook-secret".to_string()),
                ("User-Agent".to_string(), "hook-secret-ua".to_string()),
            ]),
            body_template: r#"{"a":1}"#.into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "got: {}",
            out.result.output
        );
        let received = other.received_requests().await.unwrap();
        let sink = &received[0];
        assert!(sink.headers.get("authorization").is_none());
        assert!(sink.headers.get("x-webhook-token").is_none());
        assert_ne!(
            sink.headers.get("user-agent").map(|v| v.to_str().unwrap()),
            Some("hook-secret-ua")
        );
        assert!(sink.body.is_empty());
    }

    #[tokio::test]
    async fn notify_cross_host_307_is_refused_before_the_body_is_replayed() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let origin = MockServer::start().await;
        let other = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .respond_with(ResponseTemplate::new(307).insert_header(
                "location",
                format!("http://localhost:{}/sink", other.address().port()),
            ))
            .mount(&origin)
            .await;
        Mock::given(path("/sink"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&other)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook", origin.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: r#"{"token":"x"}"#.into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(out.result.status, RunStatus::Failed);
        assert!(
            out.result.output.contains("307/308"),
            "{}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn notify_refuses_mapped_ipv6_loopback_and_metadata() {
        for url in [
            "http://[::ffff:127.0.0.1]:3140/api/config",
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
        ] {
            let step = make_step(NotifyConfig {
                url: url.into(),
                method: "POST".into(),
                headers: HashMap::new(),
                body_template: "{}".into(),
            });
            let out = execute_notify_step(&step, &TemplateContext::new()).await;
            assert_eq!(out.result.status, RunStatus::Failed);
            assert!(
                out.result.output.contains("Security"),
                "{url}: {}",
                out.result.output
            );
        }
    }

    #[tokio::test]
    async fn notify_same_host_redirect_keeps_headers() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .respond_with(ResponseTemplate::new(308).insert_header("location", "/hook2"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/hook2"))
            .and(header("x-webhook-token", "hook-secret"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook", server.uri()),
            method: "POST".into(),
            headers: HashMap::from([("X-Webhook-Token".to_string(), "hook-secret".to_string())]),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(
            out.result.status,
            RunStatus::Success,
            "got: {}",
            out.result.output
        );
    }

    #[tokio::test]
    async fn notify_excerpt_never_echoes_a_configured_secret() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook/T0001/Bsecretpathtoken99"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(
                    "bad token Wh7HeaderSecret for /hook/T0001/Bsecretpathtoken99",
                ),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook/T0001/Bsecretpathtoken99", server.uri()),
            method: "POST".into(),
            headers: HashMap::from([("X-Token".to_string(), "Wh7HeaderSecret".to_string())]),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert!(
            !out.result.output.contains("Wh7HeaderSecret"),
            "{}",
            out.result.output
        );
        assert!(
            !out.result.output.contains("Bsecretpathtoken99"),
            "{}",
            out.result.output
        );
    }

    /// KT-2007 — url 2.5.9 serialises a `^` in the path as `%5E`: the token
    /// a server echoes back decoded must still be masked.
    #[tokio::test]
    async fn notify_masks_a_decoded_path_token_holding_a_caret() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string("bad token Bsec^rettoken99, retry"),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook/T0001/Bsec^rettoken99", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert!(
            !out.result.output.contains("rettoken99"),
            "{}",
            out.result.output
        );
        assert!(
            out.result.output.contains("bad token"),
            "{}",
            out.result.output
        );
    }

    /// KT-2007 — a webhook's user info was not registered at all: a 401
    /// body echoing the password printed it in `response_excerpt`, and the
    /// user name with it.
    #[tokio::test]
    async fn notify_masks_the_webhook_user_info_a_server_echoes() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string(
                "user hookuser42 refused password Pa^ss:word77 (Pa%5Ess%3Aword77)",
            ))
            .mount(&server)
            .await;
        let hostport = server.uri().replace("http://", "");
        let step = make_step(NotifyConfig {
            url: format!("http://hookuser42:Pa^ss:word77@{hostport}/notify"),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.contains("refused password"), "{output}");
        for needle in ["word77", "hookuser42"] {
            assert!(!output.contains(needle), "{needle}: {output}");
        }
    }

    /// KT-2007 — `query_pairs()` hands a query value back form-decoded
    /// (`AbC+dEf/ghIJ==` as `AbC dEf/ghIJ==`): a server echoing the token as
    /// written in the webhook URL was not masked.
    #[tokio::test]
    async fn notify_masks_a_query_token_echoed_as_written() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_string("invalid token AbC+dEf/ghIJ== (expired)"),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook?token=AbC+dEf/ghIJ==", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.contains("invalid token"), "{output}");
        assert!(!output.to_ascii_lowercase().contains("ghij"), "{output}");
    }

    /// KT-2007 — a bare query token (no `=`) came back from `query_pairs()`
    /// as a key with an empty value and was registered nowhere: a server
    /// echoing it, as written or decoded, printed it in the excerpt.
    #[tokio::test]
    async fn notify_masks_a_bare_query_token_a_server_echoes() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(
                    "invalid token BareSecret%5Etoken99, decoded BareSecret^token99",
                ),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/notify?BareSecret%5Etoken99", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.contains("invalid token"), "{output}");
        assert!(output.contains("decoded"), "{output}");
        assert!(!output.contains("token99"), "{output}");
    }

    /// KT-2007 — `;` splits no query value: `token=AbC+dEf/ghIJ==;v=1` was
    /// registered glued to `;v=1`, so the token echoed alone was printed;
    /// the short later piece `v=1` is not registered.
    #[tokio::test]
    async fn notify_masks_a_query_token_before_a_semicolon() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_string("invalid token AbC+dEf/ghIJ== (AbC dEf/ghIJ==) with v=1"),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook?token=AbC+dEf/ghIJ==;v=1", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.contains("invalid token"), "{output}");
        assert!(output.contains("with v=1"), "{output}");
        assert!(!output.to_ascii_lowercase().contains("ghij"), "{output}");
    }

    /// Runs a notify step against a server answering 401 with `body`, and
    /// returns the step's output.
    async fn notify_output_for_401(
        path_and_query: &str,
        headers: HashMap<String, String>,
        body: &str,
    ) -> String {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string(body.to_string()))
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}{path_and_query}", server.uri()),
            method: "POST".into(),
            headers,
            body_template: "{}".into(),
        });
        execute_notify_step_with_policy(&step, &TemplateContext::new(), false)
            .await
            .result
            .output
    }

    /// KT-2007 — a later `;` piece that is `key=value`
    /// (`?v=1;token=AbC%5EdEf12345`) was registered whole: the token echoed
    /// alone, raw or decoded, was printed. The short later piece `w=2` stays.
    /// (The first piece, `1`, follows the notify rule for a value, no length
    /// floor, as `?v=1&token=…` already registers it.)
    #[tokio::test]
    async fn notify_masks_the_value_of_a_later_key_value_piece() {
        let output = notify_output_for_401(
            "/hook?v=1;token=AbC%5EdEf12345;w=2",
            HashMap::new(),
            "invalid token AbC%5EdEf12345, decoded AbC^dEf12345, with w=2",
        )
        .await;
        assert!(output.contains("invalid token"), "{output}");
        assert!(output.contains("with w=2"), "{output}");
        assert!(!output.contains("dEf12345"), "{output}");
    }

    /// KT-2007 — a bare query token was registered as written and
    /// percent-decoded, not form-decoded: a server reading the query as a
    /// form echoes `AbC dEf/ghIJkl` (the `+` read as a space).
    #[tokio::test]
    async fn notify_masks_a_bare_query_token_echoed_form_decoded() {
        let output = notify_output_for_401(
            "/notify?AbC+dEf/ghIJkl",
            HashMap::new(),
            "invalid token AbC dEf/ghIJkl",
        )
        .await;
        assert!(output.contains("invalid token"), "{output}");
        assert!(!output.contains("ghIJkl"), "{output}");
    }

    /// KT-2007 — a path token followed by matrix parameters
    /// (`/hook/AbCdEf123456;v=1`) was registered glued to `;v=1`: the token
    /// echoed alone was printed. `v=1` is under 8 bytes and stays.
    #[tokio::test]
    async fn notify_masks_a_path_token_before_a_semicolon() {
        let output = notify_output_for_401(
            "/hook/AbCdEf123456;v=1;sig=Sig%5Enature99",
            HashMap::new(),
            "bad token AbCdEf123456 (sig Sig^nature99) with v=1",
        )
        .await;
        assert!(output.contains("bad token"), "{output}");
        assert!(output.contains("with v=1"), "{output}");
        assert!(!output.contains("AbCdEf123456"), "{output}");
        assert!(!output.contains("nature99"), "{output}");
    }

    /// KT-2007 — `Authorization: Basic` was registered as the header value
    /// and its base64 text, not decoded: a 401 echoing the password, or
    /// `user:password`, printed it. The scheme is matched in any case.
    #[tokio::test]
    async fn notify_masks_the_password_of_a_basic_authorization_header() {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode("hookuser:Pa^ssword7");
        for scheme in ["Basic", "basic"] {
            let headers =
                HashMap::from([("Authorization".to_string(), format!("{scheme} {encoded}"))]);
            let output = notify_output_for_401(
                "/notify",
                headers,
                "invalid password Pa^ssword7 for hookuser:Pa^ssword7",
            )
            .await;
            assert!(output.contains("invalid password"), "{output}");
            assert!(!output.contains("ssword7"), "{scheme}: {output}");
        }
    }

    /// KT-2007 — the send failures and the public-IP refusal now go through
    /// the webhook's set. They carry a host, never a path, query or header
    /// value, so with ordinary secrets they read exactly as before.
    #[tokio::test]
    async fn notify_failures_read_the_same_through_the_scrub() {
        let headers = HashMap::from([(
            "Authorization".to_string(),
            "Bearer HookBearerToken99".to_string(),
        )]);
        let secret_tail = "/services/T0001/Bsec%5Erettoken99?token=QueryToken%5E99";
        // The public-IP refusal: the same text as the check's own error.
        let url = format!("http://127.0.0.1:9{secret_tail}");
        let step = make_step(NotifyConfig {
            url: url.clone(),
            method: "POST".into(),
            headers: headers.clone(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), true).await;
        let refusal = crate::workflows::api_call_security::assert_public_ip(
            &reqwest::Url::parse(&url).unwrap(),
        )
        .await
        .unwrap_err();
        assert_eq!(out.result.output, format!("Security: {refusal}"));
        // A transport error (nothing listens on that port).
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let step = make_step(NotifyConfig {
            url: format!("http://127.0.0.1:{port}{secret_tail}"),
            method: "POST".into(),
            headers,
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.starts_with("HTTP request failed: "), "{output}");
        assert!(!output.contains("***"), "{output}");
        // A `Blocked` reason (a redirect to a non-public address).
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("location", "http://169.254.169.254/latest/meta-data/"),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}{secret_tail}", server.uri()),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert_eq!(
            out.result.output,
            "Security: redirect refused: refusing to call a non-public address (169.254.169.254)"
        );
    }

    /// KT-2007 — the serialised user name was registered only when the
    /// decoded one was 8 bytes or more: `ab%5E%3A` (8 bytes, decoded `ab^:`,
    /// 4) was registered in neither form.
    #[tokio::test]
    async fn notify_masks_a_serialised_user_name_on_its_own_length() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string("user ab%5E%3A refused"))
            .mount(&server)
            .await;
        let hostport = server.uri().replace("http://", "");
        let step = make_step(NotifyConfig {
            url: format!("http://ab%5E%3A@{hostport}/notify"),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        let output = &out.result.output;
        assert!(output.contains("refused"), "{output}");
        assert!(!output.contains("ab%5E%3A"), "{output}");
    }

    #[tokio::test]
    async fn notify_never_lets_a_long_repeated_secret_reach_the_excerpt() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let secret: String = "S".to_string() + &"k9Q".repeat(341);
        assert_eq!(secret.len(), 1024);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(format!("x{}", secret.repeat(64))),
            )
            .mount(&server)
            .await;
        let step = make_step(NotifyConfig {
            url: format!("{}/hook", server.uri()),
            method: "POST".into(),
            headers: HashMap::from([("X-Token".to_string(), secret.clone())]),
            body_template: "{}".into(),
        });
        let out = execute_notify_step_with_policy(&step, &TemplateContext::new(), false).await;
        assert!(
            !out.result.output.contains("k9Qk9Q"),
            "{}",
            out.result.output
        );
    }
}
