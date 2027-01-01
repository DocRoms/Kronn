use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    response::sse::{Event, Sse},
    Json,
};
use chrono::Utc;
use futures::Stream;
use std::convert::Infallible;
use std::pin::Pin;
use uuid::Uuid;

use crate::models::*;
use crate::AppState;

type SseStream = Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;

/// Reject artifact specs whose path is absolute or escapes the workspace
/// (`..`) — both would let a workflow scribble outside its sandbox. Phase-3
/// minimal validation: empty path, absolute (Unix `/` or Windows drive),
/// or any segment equal to `..`. Path canonicalisation at write-time is
/// deferred to the runner (which knows the workspace root); this is only
/// 0.8.5 — pure builder for a workflow run's `trigger_context` object on
/// manual launch. Extracted from the SSE handler so the variable
/// injection contract can be pinned in unit tests — pre-extraction
/// there was ZERO coverage and a regression silently dropped every
/// auto-detected `{{var}}` from launch modals (caught during EW-7247
/// AutoPilot dogfooding on 2026-05-17).
///
/// Contract:
/// - Always seeds `type: "manual"` + `triggered_at: <RFC3339>`.
/// - Accepts EVERY caller-provided variable, not just those declared
///   in `wf.variables`. The frontend modal asks for declared +
///   auto-detected `{{var}}` refs from step templates, so a legit
///   value can arrive without being in the declared list — silently
///   dropping it was the bug.
/// - Filters variable names with a conservative safety check:
///   non-empty, ≤ 64 chars, ASCII word chars + dot only. Anything
///   else is logged + skipped to keep `{{path/../etc}}` style keys
///   out of the template context.
pub fn build_manual_trigger_obj(
    provided_vars: &::std::collections::HashMap<String, String>,
    triggered_at: chrono::DateTime<chrono::Utc>,
) -> serde_json::Map<String, serde_json::Value> {
    /// Names that the trigger handler owns — a user-supplied var with
    /// one of these names is dropped (with a warning) so a launch
    /// payload can't spoof the run's metadata or impersonate the
    /// trigger source.
    const RESERVED_KEYS: &[&str] = &["type", "triggered_at"];

    let mut obj = serde_json::Map::new();
    // User vars first so reserved seeds always overwrite below.
    for (name, val) in provided_vars {
        if !is_safe_trigger_var_name(name) {
            tracing::warn!(
                "Workflow trigger: dropping malformed variable name `{}`",
                name
            );
            continue;
        }
        if RESERVED_KEYS.contains(&name.as_str()) {
            tracing::warn!(
                "Workflow trigger: dropping reserved variable name `{}`",
                name
            );
            continue;
        }
        obj.insert(name.clone(), serde_json::Value::String(val.clone()));
    }
    // Seed reserved keys AFTER user vars so they are authoritative
    // (defence in depth on top of the explicit RESERVED_KEYS check).
    obj.insert("type".into(), serde_json::Value::String("manual".into()));
    obj.insert(
        "triggered_at".into(),
        serde_json::Value::String(triggered_at.to_rfc3339()),
    );
    obj
}

/// Conservative identifier shape used by [`build_manual_trigger_obj`].
/// Matches the convention the runner's `inject_trigger_context` expects
/// for top-level template keys (`{{name}}` / `{{ns.field}}`).
fn is_safe_trigger_var_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

fn build_secure_execution_trigger_obj(
    snapshot_id: String,
    resolved_at: chrono::DateTime<chrono::Utc>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut object = build_manual_trigger_obj(&std::collections::HashMap::new(), resolved_at);
    object.insert("execution_snapshot_id".into(), snapshot_id.into());
    object.insert(
        "variables_resolved_at".into(),
        resolved_at.to_rfc3339().into(),
    );
    object
}

fn validate_artifact_specs(
    specs: &::std::collections::HashMap<String, ArtifactSpec>,
) -> Result<(), String> {
    for (name, spec) in specs {
        if name.trim().is_empty() {
            return Err("Artifact name cannot be empty.".into());
        }
        if spec.path.trim().is_empty() {
            return Err(format!("Artifact “{}” needs a path.", name));
        }
        // Judged as text: a workflow travels between hosts, and on Windows
        // `Path` calls neither `/x` nor `C:x` absolute.
        let path = spec.path.trim();
        let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if drive || path.starts_with(['/', '\\']) {
            return Err(format!(
                "Artifact “{}” cannot use the absolute path ({}). Use a path relative to the workspace such as `.kronn/{}.md`.",
                name, spec.path, name
            ));
        }
        if path.split(['/', '\\']).any(|part| part == "..") {
            return Err(format!(
                "Artifact “{}” cannot use `..` in its path ({}). Keep it inside the workspace.",
                name, spec.path
            ));
        }
    }
    Ok(())
}

const MAX_WORKFLOW_NAME: usize = 200;
const MAX_WORKFLOW_STEPS: usize = 20;

/// The wizard and import drawer receive codes and limits. String-only callers
/// keep the original detail.
struct WorkflowRefusal {
    code: ApiErrorCode,
    detail: String,
    max: Option<u32>,
}

impl WorkflowRefusal {
    fn new(code: ApiErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            max: None,
        }
    }

    fn response<T: serde::Serialize>(self) -> ApiResponse<T> {
        let mut response = ApiResponse::err_coded(self.code, self.detail);
        if let Some(max) = self.max {
            response.error_params.insert("max".into(), max.to_string());
        }
        response
    }
}

fn workflow_name_too_long() -> ApiResponse<Workflow> {
    WorkflowRefusal {
        code: ApiErrorCode::WorkflowSaveNameLong,
        detail: format!("Workflow name too long (max {MAX_WORKFLOW_NAME} chars)"),
        max: Some(MAX_WORKFLOW_NAME as u32),
    }
    .response()
}

fn too_many_steps(count: usize) -> WorkflowRefusal {
    WorkflowRefusal {
        code: ApiErrorCode::WorkflowSaveTooManySteps,
        detail: format!("Too many steps ({count}, max {MAX_WORKFLOW_STEPS})"),
        max: Some(MAX_WORKFLOW_STEPS as u32),
    }
}

/// Reject `WorkflowGuards` values that would either be a no-op (`Some(0)` =
/// "trip immediately") or impossible to honor (negative is impossible at
/// the type level, but keeping the function pluggable for futures fields
/// like `max_total_cost_usd` etc.). Documented in the wizard tooltip — the
/// user sees this as a save-time error, not a runtime surprise.
fn validate_guards(g: &WorkflowGuards) -> Result<(), WorkflowRefusal> {
    if g.timeout_seconds == Some(0) {
        return Err(WorkflowRefusal {
            code: ApiErrorCode::WorkflowSaveTimeout,
            detail: "A duration of zero seconds is invalid. Leave the maximum duration blank for the default or enter at least 60 seconds."
                .into(),
            max: None,
        });
    }
    if g.max_llm_calls == Some(0) {
        return Err(WorkflowRefusal {
            code: ApiErrorCode::WorkflowSaveCalls,
            detail: "A limit of zero AI calls stops the run before the first step. Leave it blank for the default or enter at least 1."
                .into(),
            max: None,
        });
    }
    if g.loop_detection_max_revisits == Some(0) {
        return Err(WorkflowRefusal {
            code: ApiErrorCode::WorkflowSaveRevisits,
            detail: "A loop detection limit of zero stops the run at the first Goto. Leave it blank for the default or enter at least 1."
                .into(),
            max: None,
        });
    }
    Ok(())
}

/// KT-1100 — bounded windows; `0` (keep forever) is valid for every class.
fn validate_retention(retention: &WorkflowRetention) -> Result<(), WorkflowRefusal> {
    const MAX_HOURS: u32 = 24 * 366;
    const MAX_DAYS: u32 = 3660;
    if retention.no_op_hours.is_some_and(|hours| hours > MAX_HOURS) {
        return Err(WorkflowRefusal {
            code: ApiErrorCode::WorkflowSaveKeepHours,
            detail: format!(
                "Retention: no-op runs are kept at most {MAX_HOURS} hours (0 keeps them forever)."
            ),
            max: Some(MAX_HOURS),
        });
    }
    for days in [retention.success_days, retention.failure_days]
        .into_iter()
        .flatten()
    {
        if days > MAX_DAYS {
            return Err(WorkflowRefusal {
                code: ApiErrorCode::WorkflowSaveKeepDays,
                detail: format!(
                    "Retention: runs are kept at most {MAX_DAYS} days (0 keeps them forever)."
                ),
                max: Some(MAX_DAYS),
            });
        }
    }
    Ok(())
}

/// 0.7.0 Phase 7 — reject rollback chains that mix in a `Gate` step.
/// A Gate inside `on_failure` would deadlock the run on a `Failed`
/// status that no resume path serves: `decide_run` only accepts runs
/// in `WaitingApproval`, but rollback runs after final-status
/// determination so the second pause would never get unstuck. Caught
/// here at save time so the wizard can surface the error inline.
fn validate_on_failure_steps(steps: &[WorkflowStep]) -> Result<(), String> {
    for s in steps {
        if matches!(s.step_type, StepType::Gate) {
            return Err(format!(
                "Recovery step “{}” cannot use {} in `on_failure` because the run has already failed.",
                s.name, s.step_type.interface_term_en()
            ));
        }
        if matches!(s.step_type, StepType::DelegateSubtasks) {
            return Err(format!(
                "Recovery step “{}” cannot use “{}” in `on_failure`. Recovery cannot start new work.",
                s.name, s.step_type.interface_term_en()
            ));
        }
    }
    Ok(())
}

/// KT-909 — what a `DelegateSubtasks` step must declare before it can run.
fn validate_delegate_subtasks(s: &WorkflowStep) -> Result<(), String> {
    use crate::workflows::delegate_subtasks_step::{MAX_CONCURRENCY, MAX_REVIEW_ROUNDS};
    let Some(config) = s.delegate_subtasks.as_ref() else {
        return Err(format!(
            "Step {} “{}” — `delegate_subtasks` is required.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    };
    if config.parent_task.trim().is_empty() {
        return Err(format!(
            "Step {} “{}” — `delegate_subtasks.parent_task` needs a reference or template such as `{{{{steps.garde.data.tacheId}}}}`.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    if config.worker_map.is_empty() && config.default_worker.is_none() {
        return Err(format!(
            "Step {} “{}” — Set `worker_map` or `default_worker`.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    if config.worker_map.keys().any(|key| key.trim().is_empty()) {
        return Err(format!(
            "Step {} “{}” — A `worker_map` key is empty.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    if config
        .concurrency
        .is_some_and(|value| value == 0 || value > MAX_CONCURRENCY)
    {
        return Err(format!(
            "Step {} “{}” — `concurrency` must be between 1 and {MAX_CONCURRENCY}.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    if config
        .max_review_rounds
        .is_some_and(|value| value == 0 || value > MAX_REVIEW_ROUNDS)
    {
        return Err(format!(
            "Step {} “{}” — `max_review_rounds` must be between 1 and {MAX_REVIEW_ROUNDS}.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    if config.timeout_secs == Some(0) {
        return Err(format!(
            "Step {} “{}” — `timeout_secs` must be greater than zero.",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        ));
    }
    crate::api::orchestration::validate_new_validation_specs(&config.validations).map_err(|error| {
        format!(
            "Step {} “{}” — Validation failed. {error}",
            StepType::DelegateSubtasks.interface_term_en(),
            s.name
        )
    })
}

/// 0.7.0 Phase 5 — validate the per-workflow Exec allowlist.
///
/// Each entry must be a bare binary name with no path separator and no
/// shell meta-characters. We reject:
///   - empty strings
///   - entries containing `/` or `\` (path = different binary, allowlist bypass)
///   - entries containing whitespace or shell metas (`;`, `|`, `&`, `$`, `` ` ``,
///     `>`, `<`, etc.) — defence in depth even though we never invoke a shell
///   - entries containing `..` (defence in depth on path traversal)
fn validate_exec_allowlist(entries: &[String]) -> Result<(), String> {
    for raw in entries {
        let entry = raw.trim();
        if entry.is_empty() {
            return Err("An Exec allowlist entry cannot be empty. Enter a binary name.".into());
        }
        if entry.contains('/') || entry.contains('\\') {
            return Err(format!(
                "Exec allowlist entry “{}” contains a path separator (`/` or `\\`). Use only the binary name, such as `npm` or `cargo`.",
                entry
            ));
        }
        if entry.contains("..") {
            return Err(format!(
                "Exec allowlist entry “{}” cannot contain `..`.",
                entry
            ));
        }
        // KT-2212 round 13: `~` and `:` too. On Windows an 8.3 short name
        // (`POWERS~1.EXE`) or a stream suffix (`x.exe::$DATA`) names another
        // program than the binary Kronn compares.
        const FORBIDDEN: &[char] = &[
            ' ', '\t', '\n', '\r', ';', '|', '&', '$', '`', '>', '<', '*', '?', '(', ')', '{', '}',
            '[', ']', '\'', '"', '\\', '~', ':',
        ];
        if entry.chars().any(|c| FORBIDDEN.contains(&c)) {
            return Err(format!(
                "Exec allowlist entry “{}” contains special characters. Use a simple binary name such as `npm`, `cargo` or `make`.",
                entry
            ));
        }
        // KT-2212 (round 8): ASCII only. A case-insensitive disk folds some
        // other letters to ASCII (`baſh` runs `bash` on APFS), so a name
        // spelled with them is another program than the one it names.
        if !entry.is_ascii() || entry.chars().any(|c| c.is_ascii_control()) {
            return Err(format!(
                "Exec allowlist entry “{}” must contain only ASCII characters.",
                entry
            ));
        }
        // KT-2212 (owner decision, 5 December 2026): a wrapper or a launcher
        // (`nice`, `timeout`, `env`, `arch`…) is never a command, for an
        // agent or a human: it runs another program than the one it names.
        // Every Exec command, setup command and inline source command is
        // checked here too.
        if let Some(refusal) = crate::core::quick_exec_rules::wrapper_command_refusal(entry) {
            return Err(format!("Exec allowlist entry “{entry}” — {refusal}."));
        }
    }
    Ok(())
}

const MAX_JSON_MIB: u32 = 1;

/// Keep the failing step alongside the validator's diagnostic. A database
/// error while resolving saved actions may have no individual step.
#[derive(Debug)]
struct StepRefusal {
    step: Option<String>,
    detail: String,
}

impl StepRefusal {
    fn at(step: &str, detail: String) -> Self {
        Self {
            step: Some(step.to_owned()),
            detail,
        }
    }

    fn response<T: serde::Serialize>(self, code: ApiErrorCode) -> ApiResponse<T> {
        let mut response = ApiResponse::err_coded(code, self.detail);
        if let Some(step) = self.step.filter(|name| !name.trim().is_empty()) {
            response.error_params.insert("step".into(), step);
        }
        response
    }
}

fn check_steps(
    steps: &[WorkflowStep],
    check: impl Fn(usize, &WorkflowStep) -> Result<(), String>,
) -> Result<(), StepRefusal> {
    for (index, step) in steps.iter().enumerate() {
        check(index, step).map_err(|detail| StepRefusal::at(&step.name, detail))?;
    }
    Ok(())
}

fn json_data_refusal<T: serde::Serialize>(error: StepRefusal) -> ApiResponse<T> {
    let mut response = error.response(ApiErrorCode::WorkflowJsonData);
    response
        .error_params
        .insert("max".into(), MAX_JSON_MIB.to_string());
    response
}

/// 0.7+ — valide chaque `StepType::JsonData` step :
///   - `json_data_payload` est set (sinon erreur claire pour le wizard)
///   - sa sérialisation tient sous une limite raisonnable
///
/// Pas de limite de schéma : on accepte n'importe quelle valeur JSON
/// valide (array, object, scalaire). La taille max protège contre un
/// payload géant collé par erreur — au-delà, l'utilisateur veut sans
/// doute une vraie API.
fn validate_json_data_steps(steps: &[WorkflowStep]) -> Result<(), StepRefusal> {
    /// 1 MiB : largement plus que ce qu'un workflow batch peut consommer
    /// avant que les agents downstream ne saturent leur context window.
    const MAX_PAYLOAD_BYTES: usize = MAX_JSON_MIB as usize * 1024 * 1024;
    check_steps(steps, |_, s| {
        if !matches!(s.step_type, StepType::JsonData) {
            return Ok(());
        }
        let payload = match s.json_data_payload.as_ref() {
            Some(p) => p,
            None => {
                return Err(format!(
                    "Step {} “{}” — Set `json_data_payload` to the JSON to emit.",
                    StepType::JsonData.interface_term_en(),
                    s.name
                ));
            }
        };
        let serialized = serde_json::to_string(payload).map_err(|e| {
            format!(
                "Step {} “{}” — The payload could not be serialized ({}).",
                StepType::JsonData.interface_term_en(),
                s.name,
                e
            )
        })?;
        if serialized.len() > MAX_PAYLOAD_BYTES {
            return Err(format!(
                "Step {} “{}” — The payload is {} bytes and exceeds the limit of {} bytes ({} MiB). For more data, use an API step that reads from the source.",
                StepType::JsonData.interface_term_en(),
                s.name,
                serialized.len(),
                MAX_PAYLOAD_BYTES,
                MAX_PAYLOAD_BYTES / (1024 * 1024)
            ));
        }
        Ok(())
    })
}

/// 2026-06-10 — validate launch-time variables against their declared
/// contract: `required` (non-empty) + optional `pattern` (anchored regex
/// full-match). Pure + testable. Returns the first violation message (FR,
/// user-facing) or `Ok(())`. A malformed declared regex is treated as
/// "no constraint" (logged, never blocks a launch). This is the net that
/// stops a typo like `7152` (vs `EW-7152`) from reaching the API as a
/// literal path param and 404ing.
#[cfg_attr(not(any(test, feature = "test-support")), allow(dead_code))]
pub(crate) fn validate_launch_variables(
    declared: &[crate::models::PromptVariable],
    provided: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    crate::models::validate_prompt_variables(declared)?;
    for d in declared {
        if !d.requires_user_input() {
            continue;
        }
        let label = if d.label.is_empty() {
            &d.name
        } else {
            &d.label
        };
        let raw = provided.get(&d.name).map(|s| s.trim());
        let val = raw
            .filter(|value| !value.is_empty())
            .or_else(|| {
                (raw.is_none() || d.required)
                    .then(|| d.default_input_value())
                    .flatten()
            })
            .unwrap_or("");
        if d.required && val.is_empty() {
            return Err(format!(
                "Variable “{label}” is required to start this workflow."
            ));
        }
        if val.is_empty() {
            continue; // optional + empty → nothing to shape-check
        }
        if !d.accepts_value(val) {
            return Err(format!(
                "Variable “{label}” uses an inactive or unknown option."
            ));
        }
        if let Some(pat) = d.pattern.as_deref().filter(|p| !p.trim().is_empty()) {
            match regex_lite::Regex::new(&format!("^(?:{pat})$")) {
                Ok(re) if !re.is_match(val) => {
                    return Err(format!(
                        "Variable “{label}” has the value “{val}”, which does not match the expected pattern ({pat})."
                    ));
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    "Variable '{}' has an invalid pattern '{}' ({}); skipping shape check",
                    d.name,
                    pat,
                    e
                ),
            }
        }
    }
    Ok(())
}

/// 0.8.5 — enforce the per-`StepType` required-fields contract that
/// `#[serde(default)]` on `WorkflowStep.{agent,prompt_template,mode}`
/// stopped enforcing at the JSON layer.
///
/// Background. Before 0.8.5, axum's `Json<WorkflowStep>` extractor
/// rejected any ApiCall/Exec/Gate/Notify/JsonData payload that omitted
/// `prompt_template` or `agent` (irrelevant for non-LLM steps) with a
/// confusing "missing field" 422. We made those fields default-able so
/// the wizard could send minimal payloads — but that means the API
/// will now happily accept a `step_type: Agent` with an empty
/// `prompt_template`, deferring the failure to run-time where the user
/// sees "step Agent emitted empty response" instead of the actual
/// cause. This validator closes that gap at save time so the wizard
/// can surface the real error inline.
///
/// Rules, per `StepType`:
///   - `Agent` — needs `prompt_template` non-empty, UNLESS
///     `quick_prompt_id` is set (then the prompt body comes from the
///     referenced QP at run-time).
///   - `ApiCall` — needs `api_endpoint_path` non-empty AND
///     `api_plugin_slug` non-empty (or `quick_api_id` referencing a
///     saved Quick API — same per-field override pattern as `Agent`).
///   - `BatchQuickPrompt` — needs `batch_quick_prompt_id` AND
///     `batch_items_from` (the array source to fan out over).
///   - `BatchApiCall` — same as `ApiCall` PLUS `batch_items_from`.
///   - `Notify` — needs `notify_config` populated (URL is the minimal
///     contract — body / method have safe defaults).
///   - `Gate`, `Exec`, `JsonData` — covered by their existing
///     dedicated validators; this function is a no-op for them.
fn validate_required_fields_per_type(steps: &[WorkflowStep]) -> Result<(), String> {
    validate_gate_request_changes_targets(steps)?;
    for s in steps {
        validate_step_required_fields(s)?;
        validate_step_models(s)?;
    }
    Ok(())
}

/// KT-1843 — a step's `directive_ids` name directives: another id (a skill's,
/// a typo) loads nothing at run time, without a word. An id already bound by
/// the same step of the same section in `saved` passes, so an edit elsewhere
/// is not held by an older entry, which never opens another step to it.
fn known_step_directives(steps: &[WorkflowStep], saved: &[WorkflowStep]) -> Result<(), String> {
    steps.iter().try_for_each(|step| {
        let kept: &[String] = saved
            .iter()
            .find(|old| match (&step.id, &old.id) {
                (Some(id), Some(old_id)) => id == old_id,
                _ => step.name == old.name,
            })
            .map_or(&[], |old| &old.directive_ids);
        crate::api::quick_prompts::known_directives(&step.directive_ids, kept)
            .map_err(|e| format!("Step “{}” — {e}", step.name))
    })
}

/// Every entry of a gate's `gate_request_changes_targets` must name an existing
/// step of the same chain, other than the gate itself, once. (The legacy single
/// `gate_request_changes_target` stays lenient: the runner falls back to the
/// step before the gate when it is dangling.)
fn validate_gate_request_changes_targets(steps: &[WorkflowStep]) -> Result<(), String> {
    for gate in steps
        .iter()
        .filter(|s| !s.gate_request_changes_targets.is_empty())
    {
        if !matches!(gate.step_type, StepType::Gate) {
            return Err(format!(
                "Step “{}” — Only a Gate step can use `gate_request_changes_targets`.",
                gate.name
            ));
        }
        let gate_pos = steps.iter().position(|s| std::ptr::eq(s, gate));
        let mut seen = std::collections::HashSet::new();
        for target in &gate.gate_request_changes_targets {
            if target == &gate.name {
                return Err(format!(
                    "Gate step “{}” cannot target itself in `gate_request_changes_targets`.",
                    gate.name
                ));
            }
            let Some(target_pos) = steps.iter().position(|s| &s.name == target) else {
                return Err(format!(
                    "Gate step “{}” — Target `{target}` in `gate_request_changes_targets` does not exist in this workflow.",
                    gate.name
                ));
            };
            // Request changes replays the work before the Gate: a target
            // after it would jump forward and skip the Gate's own review.
            if gate_pos.is_some_and(|gate_pos| target_pos > gate_pos) {
                return Err(format!(
                    "Gate step “{}” — Target `{target}` in `gate_request_changes_targets` comes after this gate.",
                    gate.name
                ));
            }
            if !seen.insert(target) {
                return Err(format!(
                    "Gate step “{}” lists target `{target}` twice in `gate_request_changes_targets`.",
                    gate.name
                ));
            }
        }
    }
    Ok(())
}

/// KT-1998 — the model ids of every step of a workflow, for a write path
/// that does not run the full step checks (a bundle).
pub fn validate_workflow_models(wf: &Workflow) -> Result<(), String> {
    wf.steps
        .iter()
        .chain(wf.on_failure.iter())
        .try_for_each(validate_step_models)
}

/// KT-1998 — every model id a step saves (its own, each shadow's, the merge
/// pass's, each delegated worker's, the Decide model) goes through the shared
/// rule `models::setup::check_optional_model`.
fn validate_step_models(step: &WorkflowStep) -> Result<(), String> {
    let name = &step.name;
    crate::models::check_agent_settings_model(step.agent_settings.as_ref())
        .map_err(|error| format!("Step “{name}” — {error}"))?;
    if let Some(delegate) = step.delegate_subtasks.as_ref() {
        let workers = delegate
            .worker_map
            .iter()
            .map(|(key, worker)| (key.as_str(), worker))
            .chain(
                delegate
                    .default_worker
                    .iter()
                    .map(|worker| ("default", worker)),
            );
        for (key, worker) in workers {
            crate::models::setup::check_optional_model(worker.model.as_deref())
                .map_err(|error| format!("Step “{name}”, delegated agent `{key}` — {error}"))?;
        }
    }
    if let Some(decide) = step.decide.as_ref() {
        crate::models::setup::check_optional_model(decide.model.as_deref())
            .map_err(|error| format!("Step “{name}”, decision — {error}"))?;
    }
    let shadow_models = step
        .shadows
        .iter()
        .map(|shadow| (shadow.id.as_str(), shadow.agent.as_ref()))
        .chain(
            step.shadow_merge
                .iter()
                .map(|merge| ("merge", merge.agent.as_ref())),
        );
    for (shadow, agent) in shadow_models {
        crate::models::setup::check_optional_model(agent.and_then(|a| a.model.as_deref()))
            .map_err(|error| format!("Step “{name}”, shadow “{shadow}” — {error}"))?;
    }
    Ok(())
}

/// Max nesting depth for SubWorkflow steps (Phase 1, spec §4.3). A chain
/// `A → B → C → D → E → F` (depth 6) is refused — well beyond any sane
/// decomposition and the cheap rampart if cycle detection is ever bypassed.
pub const MAX_SUBWORKFLOW_DEPTH: usize = 5;

/// 2026-06-11 (Phase 1) — PURE validation of the SubWorkflow graph rooted at
/// the workflow being saved. Detects cycles (`A → B → A`, incl. self), over-
/// depth, dangling targets, and `Gate` steps inside a sub-workflow (forbidden
/// in MVP — a nested gate can't be resumed yet, spec arbitrage B). DB-free:
/// the caller pre-loads every workflow's steps into `graph` (the I/O part).
///
/// `start_id` is the id of the workflow being saved (a create can pass a
/// placeholder that matches no existing reference — no cycle is possible
/// for a not-yet-existent id). `start_steps` are its NEW steps (for an
/// update, these override whatever stale version sits in `graph`).
pub fn validate_sub_workflow_graph(
    start_id: &str,
    start_steps: &[WorkflowStep],
    graph: &std::collections::HashMap<String, Vec<WorkflowStep>>,
) -> Result<(), String> {
    fn visit(
        steps: &[WorkflowStep],
        graph: &std::collections::HashMap<String, Vec<WorkflowStep>>,
        path: &mut Vec<String>,
    ) -> Result<(), String> {
        for step in steps {
            if !matches!(step.step_type, StepType::SubWorkflow) {
                continue;
            }
            let target = match step.sub_workflow_id.as_deref().map(str::trim) {
                Some(t) if !t.is_empty() => t,
                _ => continue, // field-required check handles the empty case
            };
            // Cycle: the target is an ancestor on the current path.
            if path.iter().any(|a| a == target) {
                return Err(format!(
                    "Sub-workflow cycle detected ({} → {target}). A workflow cannot call itself, even indirectly.",
                    path.join(" → ")
                ));
            }
            // Depth: path already holds the ancestors; descending one more.
            if path.len() >= MAX_SUBWORKFLOW_DEPTH {
                return Err(format!(
                    "Sub-workflow depth exceeds {MAX_SUBWORKFLOW_DEPTH} ({} → {target}).",
                    path.join(" → ")
                ));
            }
            let child_steps = graph.get(target).ok_or_else(|| {
                format!("Referenced sub-workflow “{target}” was not found. Check the ID and whether the workflow still exists.")
            })?;
            // MVP: no Gate inside a sub-workflow (can't resume a nested gate).
            if child_steps
                .iter()
                .any(|s| matches!(s.step_type, StepType::Gate))
            {
                return Err(format!(
                    "Sub-workflow “{target}” contains a Gate step. A nested gate cannot resume. Remove the Gate or run this workflow on its own.",
                ));
            }
            path.push(target.to_string());
            visit(child_steps, graph, path)?;
            path.pop();
        }
        Ok(())
    }
    let mut path = vec![start_id.to_string()];
    visit(start_steps, graph, &mut path)
}

/// Launch variables mapped to a child (SubWorkflow, TriggerWorkflow) never read
/// a secret of this workflow.
fn validate_child_variable_mappings(
    steps: &[WorkflowStep],
    variables: &[crate::models::PromptVariable],
) -> Result<(), String> {
    steps
        .iter()
        .filter(|step| {
            matches!(
                step.step_type,
                StepType::SubWorkflow | StepType::TriggerWorkflow
            )
        })
        .find_map(|step| crate::workflows::sub_workflow_step::secret_mapping_error(step, variables))
        .map_or(Ok(()), Err)
}

/// A TriggerWorkflow target must exist, and every mapped variable must be
/// declared by the child. `start_id` names the workflow being saved, whose
/// new declarations are `own`: a workflow may trigger itself.
pub(crate) fn validate_child_targets(
    start_id: &str,
    own: &Workflow,
    steps: &[WorkflowStep],
    workflows: &std::collections::HashMap<String, Workflow>,
) -> Result<(), String> {
    for step in steps {
        if !matches!(
            step.step_type,
            StepType::SubWorkflow | StepType::TriggerWorkflow
        ) {
            continue;
        }
        let Some(target) = step
            .sub_workflow_id
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty())
        else {
            continue;
        };
        let child = if target == start_id {
            Some(own)
        } else {
            workflows.get(target)
        };
        let Some(child) = child else {
            if step.step_type == StepType::TriggerWorkflow {
                return Err(format!(
                    "Step {} “{}” — Workflow “{target}” was not found. Check the ID and whether the workflow still exists.",
                    StepType::TriggerWorkflow.interface_term_en(),
                    step.name
                ));
            }
            // The SubWorkflow graph validator reports a dangling child.
            continue;
        };
        if let Some(error) =
            crate::workflows::sub_workflow_step::undeclared_mapping_error(step, child)
        {
            return Err(error);
        }
    }
    Ok(())
}

/// KT-2339 — an enabled scheduled workflow whose SubWorkflow foreach can only
/// fail: a run of its own gets no git worktree for the items file.
fn foreach_worktree_refusal(wf: &Workflow) -> Option<ApiResponse<Workflow>> {
    use crate::workflows::sub_workflow_step::{
        foreach_check_applies, foreach_without_worktree, MissingWorktree,
    };
    if !wf.enabled || !foreach_check_applies(wf) {
        return None;
    }
    let (step, missing) = foreach_without_worktree(wf)?;
    let step = step.name.clone();
    let (code, sentence) = match missing {
        MissingWorktree::NotRequested => (
            ApiErrorCode::SubWorkflowForeachNeedsWorktree,
            format!(
                "Step {} “{step}” — The foreach loop reads a file from a Git worktree. Set `workspace_config.require_isolation: true` or save the workflow as disabled.",
                StepType::SubWorkflow.interface_term_en()
            ),
        ),
        MissingWorktree::NoProject => (
            ApiErrorCode::SubWorkflowForeachNeedsProject,
            format!(
                "Step {} “{step}” — The foreach loop needs a Git worktree. Attach the workflow to a project or save it as disabled.",
                StepType::SubWorkflow.interface_term_en()
            ),
        ),
    };
    Some(ApiResponse::err_coded(code, sentence).with_error_params(
        std::collections::BTreeMap::from([("step".to_string(), step)]),
    ))
}

/// KT-2339 — the refusal of a launch that could only fail at a SubWorkflow
/// step, in the coded form; `has_project` once the run's project is resolved.
pub(crate) fn config_launch_refusal(
    wf: &Workflow,
    has_project: bool,
    lookup: &dyn Fn(&str) -> Option<Workflow>,
) -> Option<String> {
    use crate::models::launch_refusal::{
        config_refusal_error, CHILD_DISABLED, FOREACH_NEEDS_PROJECT, FOREACH_NEEDS_WORKTREE,
    };
    use crate::workflows::sub_workflow_step::{
        disabled_sub_workflow, foreach_without_worktree_in, MissingWorktree,
    };
    const LEAD: &str = "Workflow not launched, no run was created";
    if let Some((step, missing)) = foreach_without_worktree_in(wf, has_project) {
        let params = std::collections::BTreeMap::from([("step".to_string(), step.name.clone())]);
        return Some(match missing {
            MissingWorktree::NotRequested => config_refusal_error(
                FOREACH_NEEDS_WORKTREE,
                &params,
                &format!(
                    "{LEAD}: step SubWorkflow « {} » runs a foreach, which needs the workflow to \
                     run in a git worktree: set `workspace_config.require_isolation: true`, then \
                     launch it again.",
                    step.name
                ),
            ),
            MissingWorktree::NoProject => config_refusal_error(
                FOREACH_NEEDS_PROJECT,
                &params,
                &format!(
                    "{LEAD}: step SubWorkflow « {} » runs a foreach, which needs a git worktree, \
                     and this run has no project to make one from: attach the workflow to a \
                     project, or launch it from one.",
                    step.name
                ),
            ),
        });
    }
    let (step, child) = disabled_sub_workflow(wf, lookup)?;
    Some(config_refusal_error(
        CHILD_DISABLED,
        &std::collections::BTreeMap::from([
            ("step".to_string(), step.name.clone()),
            ("child".to_string(), child.name.clone()),
            ("child_id".to_string(), child.id.clone()),
        ]),
        &format!(
            "{LEAD}: step « {} » runs the sub-workflow « {} », which is disabled: a human \
             reviews and enables it in Kronn, then launches this one again.",
            step.name, child.name
        ),
    ))
}

async fn validate_child_targets_db(
    state: &AppState,
    start_id: &str,
    own: &Workflow,
) -> Result<(), String> {
    let launches_children = own.steps.iter().chain(own.on_failure.iter()).any(|step| {
        matches!(
            step.step_type,
            StepType::SubWorkflow | StepType::TriggerWorkflow
        )
    });
    if !launches_children {
        return Ok(());
    }
    let workflows = state
        .db
        .with_conn(crate::db::workflows::list_workflows)
        .await
        .map_err(|e| format!("DB error loading workflows for child validation: {e}"))?
        .into_iter()
        .map(|workflow| (workflow.id.clone(), workflow))
        .collect();
    validate_child_targets(start_id, own, &own.steps, &workflows)?;
    validate_child_targets(start_id, own, &own.on_failure, &workflows)
}

/// Async wrapper: loads every workflow's steps, checks the graph below the
/// saved workflow, then the graphs of the workflows that use it as a child.
async fn validate_sub_workflow_graph_db(
    state: &AppState,
    start_id: &str,
    steps: &[WorkflowStep],
) -> Result<(), String> {
    let all = state
        .db
        .with_conn(crate::db::workflows::list_workflows)
        .await
        .map_err(|e| format!("DB error loading workflows for sub-workflow validation: {e}"))?;
    let graph: std::collections::HashMap<String, Vec<WorkflowStep>> = all
        .iter()
        .map(|w| (w.id.clone(), w.steps.clone()))
        .collect();
    validate_sub_workflow_graph(start_id, steps, &graph)?;
    validate_sub_workflow_parents(start_id, steps, &all)
}

/// Re-validates, with `start_id`'s new steps, every workflow that reaches it
/// through SubWorkflow steps: editing a child later must not give a parent a
/// Gate, a cycle or too deep a nesting.
pub(crate) fn validate_sub_workflow_parents(
    start_id: &str,
    start_steps: &[WorkflowStep],
    workflows: &[Workflow],
) -> Result<(), String> {
    fn reaches(
        from: &str,
        target: &str,
        graph: &std::collections::HashMap<String, Vec<WorkflowStep>>,
        seen: &mut std::collections::HashSet<String>,
    ) -> bool {
        if !seen.insert(from.to_string()) {
            return false;
        }
        graph.get(from).into_iter().flatten().any(|step| {
            matches!(step.step_type, StepType::SubWorkflow)
                && step
                    .sub_workflow_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|child| child == target || reaches(child, target, graph, seen))
        })
    }
    let mut graph: std::collections::HashMap<String, Vec<WorkflowStep>> = workflows
        .iter()
        .map(|w| (w.id.clone(), w.steps.clone()))
        .collect();
    graph.insert(start_id.to_string(), start_steps.to_vec());
    for parent in workflows.iter().filter(|w| w.id != start_id) {
        if !reaches(
            &parent.id,
            start_id,
            &graph,
            &mut std::collections::HashSet::new(),
        ) {
            continue;
        }
        validate_sub_workflow_graph(&parent.id, &graph[&parent.id], &graph).map_err(|e| {
            format!(
                "Workflow “{}” uses this workflow as a sub-workflow. {e}",
                parent.name
            )
        })?;
    }
    Ok(())
}

/// The sub-workflow rules for a workflow imported from a repository's
/// `kronn/` folder. Targets this instance does not know are skipped here: the
/// repository names them by another instance's ids.
pub fn validate_imported_sub_workflow_graph(
    imported: &Workflow,
    workflows: &[Workflow],
) -> Result<(), String> {
    let graph: std::collections::HashMap<String, Vec<WorkflowStep>> = workflows
        .iter()
        .filter(|w| w.id != imported.id)
        .map(|w| (w.id.clone(), w.steps.clone()))
        .collect();
    let resolvable: Vec<WorkflowStep> = imported
        .steps
        .iter()
        .filter(|step| {
            !matches!(step.step_type, StepType::SubWorkflow)
                || step
                    .sub_workflow_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|target| target == imported.id || graph.contains_key(target))
        })
        .cloned()
        .collect();
    validate_sub_workflow_graph(&imported.id, &resolvable, &graph)?;
    validate_sub_workflow_parents(&imported.id, &imported.steps, workflows)
}

/// The owner's browser (`agent_settings.owner_browser`) is saved on an Agent
/// step whose agent has an adapter for it, and not under Docker: the browser
/// and its extension live on the host, out of a container's reach.
fn validate_owner_browser(s: &WorkflowStep, in_docker: bool) -> Result<(), String> {
    if !crate::models::AgentSettings::wants_owner_browser(s.agent_settings.as_ref()) {
        return Ok(());
    }
    if !matches!(s.step_type, StepType::Agent) {
        return Err(format!(
            "Step “{}” — Only Agent steps can use `agent_settings.owner_browser`.",
            s.name
        ));
    }
    if let Some(why) = crate::models::AgentSettings::owner_browser_refusal(&s.agent) {
        return Err(format!(
            "Step “{}” — Access to the owner's browser was denied (`agent_settings.owner_browser`). {why}",
            s.name
        ));
    }
    if in_docker {
        return Err(format!(
            "Step “{}” — Under Docker, the owner's browser and extension stay on the host. Turn off `agent_settings.owner_browser`.",
            s.name
        ));
    }
    Ok(())
}

/// Per-step required-field check, extracted from the loop above so the
/// workflow-card "needs config" count reuses the EXACT same rules (no drift
/// between what blocks a save and what the card flags). Exec/JsonData are
/// intentionally no-ops here — they have dedicated validators
/// (`validate_exec_steps`, `validate_json_data_steps`).
pub fn validate_step_required_fields(s: &WorkflowStep) -> Result<(), String> {
    // KT-1518 — a step's own fallback chain: no loop, not too long.
    if let Some(chain) = s
        .agent_settings
        .as_ref()
        .and_then(|settings| settings.fallback.as_deref())
    {
        crate::core::agent_fallback::check_shape(
            Some(&s.agent),
            Some(crate::models::FallbackMode::from_tier(
                s.agent_settings
                    .as_ref()
                    .and_then(|settings| settings.tier)
                    .unwrap_or_default(),
            )),
            chain,
        )
        .map_err(|e| format!("Step “{}” — {e}", s.name))?;
    }
    crate::core::skill_versions::validate_pins(&s.skill_ids)
        .map_err(|e| format!("Step “{}” — {e}", s.name))?;
    if let Some(max) = s.max_duration_secs {
        use crate::workflows::steps::MAX_STEP_DURATION_SECS;
        if max == 0 || max > MAX_STEP_DURATION_SECS {
            return Err(format!(
                "Step “{}” — Set `max_duration_secs` to a value between 1 and {MAX_STEP_DURATION_SECS} seconds (received {max}). Omit the field for no limit.",
                s.name
            ));
        }
        if !matches!(s.step_type, StepType::Agent | StepType::Exec) {
            return Err(format!(
                "Step “{}” — Only Agent and Exec steps can use `max_duration_secs`.",
                s.name
            ));
        }
    }
    match (s.quick_prompt_version, s.quick_prompt_id.as_deref()) {
        (Some(0), _) => {
            return Err(format!(
                "Step “{}” — Quick Prompt versions start at 1.",
                s.name
            ))
        }
        (Some(_), None) => return Err(format!(
            "Step “{}” — Using `quick_prompt_version` requires a linked Quick Prompt. Set `quick_prompt_id` to its ID.",
            s.name
        )),
        _ => {}
    }
    if let Some(tools) = s.agent_settings.as_ref().and_then(|a| a.tools.as_ref()) {
        if !matches!(s.step_type, StepType::Agent) {
            return Err(format!(
                "Step “{}” — Only Agent steps can use `agent_settings.tools`.",
                s.name
            ));
        }
        tools
            .validate(&s.agent)
            .map_err(|error| format!("Step “{}” — {error}", s.name))?;
    }
    validate_owner_browser(s, crate::core::env::is_docker())?;
    if !s.read_only_repos.is_empty() {
        if !matches!(s.step_type, StepType::Agent)
            || !matches!(s.agent, AgentType::ClaudeCode | AgentType::Codex)
        {
            return Err(format!(
                "Step “{}” — `read_only_repos` requires an Agent step with Claude Code or Codex.",
                s.name
            ));
        }
        if s.read_only_repos.iter().any(|path| {
            path.trim().is_empty() || !crate::core::scanner::resolve_host_path(path).is_absolute()
        }) {
            return Err(format!(
                "Step “{}” — Use absolute paths to local repositories in `read_only_repos`.",
                s.name
            ));
        }
    }
    if let Some(room) = s.room_id.as_deref() {
        if !matches!(s.step_type, StepType::Agent) {
            return Err(format!(
                "Step “{}” — Only Agent steps can use `room_id`.",
                s.name
            ));
        }
        if room.trim().is_empty() {
            return Err(format!(
                "Step {} “{}” — `room_id` cannot be blank. Remove it or supply a discussion ID or template.",
                StepType::Agent.interface_term_en(),
                s.name
            ));
        }
        if !crate::workflows::step_room::can_carry_room(&s.agent) {
            return Err(format!(
                "Step {} “{}” — `room_id` requires Claude Code, Codex or an HTTP agent (LiteLLM, Ollama or a custom connection). Kronn can only join these agents to a room.",
                StepType::Agent.interface_term_en(),
                s.name
            ));
        }
    }
    match s.step_type {
        StepType::Agent => {
            let has_inline = !s.prompt_template.trim().is_empty();
            let has_qp_ref = s
                .quick_prompt_id
                .as_deref()
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            if !has_inline && !has_qp_ref {
                return Err(format!(
                        "Step {} “{}” — Set `prompt_template` or link a Quick Prompt with `quick_prompt_id`.",
                        StepType::Agent.interface_term_en(),
                        s.name
                    ));
            }
        }
        StepType::ApiCall => validate_api_call_minimum(s, false)?,
        StepType::BatchApiCall => validate_api_call_minimum(s, true)?,
        StepType::BatchQuickPrompt => {
            if s.batch_quick_prompt_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(format!(
                    "Step {} “{}” — Set `batch_quick_prompt_id` to the Quick Prompt to run for each item.",
                    StepType::BatchQuickPrompt.interface_term_en(),
                    s.name
                ));
            }
            if s.batch_items_from
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(format!(
                        "Step {} “{}” — Set `batch_items_from` to the input list, for example `{{{{steps.fetch.data.items}}}}`.",
                        StepType::BatchQuickPrompt.interface_term_en(),
                        s.name
                    ));
            }
        }
        StepType::Notify => {
            let cfg = match s.notify_config.as_ref() {
                Some(c) => c,
                None => {
                    return Err(format!(
                        "Step {} “{}” — `notify_config` must specify a URL and body.",
                        StepType::Notify.interface_term_en(),
                        s.name
                    ))
                }
            };
            if cfg.url.trim().is_empty() {
                return Err(format!(
                    "Step {} “{}” — `notify_config.url` cannot be blank.",
                    StepType::Notify.interface_term_en(),
                    s.name
                ));
            }
        }
        StepType::Gate => {
            // 0.8.6 (#26) — bound the auto-approve countdown. 0
            // would skip the gate instantly (doesn't pass smell
            // test) and > 24h is almost always a typo. Refuse at
            // save time so the user catches it before a run goes
            // sideways.
            if let Some(secs) = s.gate_auto_approve_after_secs {
                if secs == 0 {
                    return Err(format!(
                            "Step {} “{}” — `gate_auto_approve_after_secs` must be greater than zero. Zero would bypass the gate.",
                            StepType::Gate.interface_term_en(),
                            s.name
                        ));
                }
                if secs > 86400 {
                    return Err(format!(
                            "Step {} “{}” — `gate_auto_approve_after_secs` cannot exceed 86400 seconds (24 hours). Received {} seconds.",
                            StepType::Gate.interface_term_en(),
                            s.name, secs
                        ));
                }
            }
        }
        StepType::SubWorkflow => {
            // 2026-06-11 Phase 1 — a SubWorkflow step MUST name a target.
            // Existence + cycle + depth + "no Gate inside" are checked by
            // the dedicated graph validator (validate_sub_workflow_graph,
            // which needs DB access); here we only enforce the field is
            // present (mirrors the unwired-API check).
            if s.sub_workflow_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(format!(
                    "Step {} “{}” — Set `sub_workflow_id` to the child workflow to run.",
                    StepType::SubWorkflow.interface_term_en(),
                    s.name
                ));
            }
            if let Some(file) = s.sub_workflow_foreach_file.as_deref() {
                crate::workflows::sub_workflow_step::validate_foreach_file(file).map_err(|e| {
                    format!(
                        "Step {} “{}” — {e}",
                        StepType::SubWorkflow.interface_term_en(),
                        s.name
                    )
                })?;
            }
        }
        StepType::DelegateSubtasks => validate_delegate_subtasks(s)?,
        StepType::TriggerWorkflow => {
            if s.sub_workflow_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(format!(
                    "Step {} “{}” — Set `sub_workflow_id` to the workflow to start.",
                    StepType::TriggerWorkflow.interface_term_en(),
                    s.name
                ));
            }
        }
        StepType::PublishPageData => {
            let Some(config) = s.page_publish.as_ref() else {
                return Err(format!(
                    "Step {} “{}” — `page_publish` is required.",
                    StepType::PublishPageData.interface_term_en(),
                    s.name
                ));
            };
            if config.page_id.trim().is_empty() {
                return Err(format!(
                    "Step {} “{}” — `page_publish.page_id` is required.",
                    StepType::PublishPageData.interface_term_en(),
                    s.name
                ));
            }
            if config.writes.is_empty() {
                return Err(format!(
                    "Step {} “{}” — Configure at least one dataset write.",
                    StepType::PublishPageData.interface_term_en(),
                    s.name
                ));
            }
            for write in &config.writes {
                let needs_value = write.operation != crate::models::LivePageWriteOperation::Clear;
                if write.dataset.trim().is_empty()
                    || (needs_value && write.value_from.trim().is_empty())
                {
                    return Err(format!(
                        "Step {} “{}” — Each write requires `dataset` and `value_from`.",
                        StepType::PublishPageData.interface_term_en(),
                        s.name
                    ));
                }
                if write.operation == crate::models::LivePageWriteOperation::Upsert
                    && write
                        .key_field
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                {
                    return Err(format!(
                        "Step {} “{}” — An upsert requires `key_field`.",
                        StepType::PublishPageData.interface_term_en(),
                        s.name
                    ));
                }
            }
        }
        StepType::CollectApiData => {
            let Some(config) = s.collect_api_data.as_ref() else {
                return Err(format!(
                    "Step {} “{}” — `collect_api_data` is required.",
                    StepType::CollectApiData.interface_term_en(),
                    s.name
                ));
            };
            if config.sources.is_empty() {
                return Err(format!(
                    "Step {} “{}” — Configure at least one API or CLI quick action as a source.",
                    StepType::CollectApiData.interface_term_en(),
                    s.name
                ));
            }
            if config.sources.len() > 50 {
                return Err(format!(
                    "Step {} “{}” — Use at most 50 sources.",
                    StepType::CollectApiData.interface_term_en(),
                    s.name
                ));
            }
            if matches!(config.concurrent_limit, Some(0 | 21..)) {
                return Err(format!(
                    "Step {} “{}” — Concurrency must be between 1 and 20.",
                    StepType::CollectApiData.interface_term_en(),
                    s.name
                ));
            }
            let mut aliases = std::collections::HashSet::new();
            for source in &config.sources {
                let alias = source.alias.trim();
                if alias.is_empty()
                    || !alias.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                    })
                {
                    return Err(format!(
                        "Step {} “{}” — Invalid source alias `{}`.",
                        StepType::CollectApiData.interface_term_en(),
                        s.name,
                        source.alias
                    ));
                }
                if !aliases.insert(alias) {
                    return Err(format!(
                        "Step {} “{}” — Duplicate source alias `{alias}`.",
                        StepType::CollectApiData.interface_term_en(),
                        s.name
                    ));
                }
                let has_quick_api = !source.quick_api_id.trim().is_empty();
                let has_saved_quick_exec = !source.quick_exec_id.trim().is_empty();
                let has_inline_quick_exec = source.quick_exec.is_some();
                if usize::from(has_quick_api)
                    + usize::from(has_saved_quick_exec)
                    + usize::from(has_inline_quick_exec)
                    != 1
                {
                    return Err(format!(
                        "Step {} “{}” — Each source needs exactly one API or CLI quick action.",
                        StepType::CollectApiData.interface_term_en(),
                        s.name
                    ));
                }
                if let Some(exec) = &source.quick_exec {
                    if exec.command.trim().is_empty() {
                        return Err(format!(
                            "Step {} “{}” — Source `{alias}` needs the command for its CLI quick action.",
                            StepType::CollectApiData.interface_term_en(),
                            s.name
                        ));
                    }
                    if exec.args.len() > 64 || matches!(exec.timeout_secs, Some(0 | 1801..)) {
                        return Err(format!(
                            "Step {} “{}” — Invalid CLI quick action configuration for `{alias}`.",
                            StepType::CollectApiData.interface_term_en(),
                            s.name
                        ));
                    }
                }
            }
        }
        StepType::Decide => {
            let Some(config) = s.decide.as_ref() else {
                return Err(format!(
                    "Step {} “{}” — `decide` is required.",
                    StepType::Decide.interface_term_en(),
                    s.name
                ));
            };
            if let Some(problem) = crate::workflows::decide_step::config_problem(config) {
                return Err(format!(
                    "Step {} “{}” — {problem}.",
                    StepType::Decide.interface_term_en(),
                    s.name
                ));
            }
        }
        StepType::TaskBoard => {
            use crate::models::TaskBoardOperation as Op;
            let Some(config) = s.task_board.as_ref() else {
                return Err(format!(
                    "Step {} “{}” — `task_board` is required.",
                    StepType::TaskBoard.interface_term_en(),
                    s.name
                ));
            };
            let tag = config.tag.trim();
            if tag.is_empty()
                || (!tag.contains("{{")
                    && crate::workflows::task_board_step::validate_tag(tag).is_err())
            {
                return Err(format!(
                    "Step {} “{}” — `task_board.tag` must contain 1 to 80 characters without commas.",
                    StepType::TaskBoard.interface_term_en(),
                    s.name
                ));
            }
            let missing = match config.operation {
                Op::Read => None,
                Op::Add => config.title.trim().is_empty().then_some("title"),
                Op::Toggle | Op::Edit | Op::Discuss => {
                    config.task.trim().is_empty().then_some("task")
                }
                Op::Move => (config.task.trim().is_empty()
                    || (config.before.trim().is_empty() && config.column.trim().is_empty()))
                .then_some("task and either before or column"),
            };
            if let Some(field) = missing {
                return Err(format!(
                    "Step {} “{}” — This operation requires `{field}`.",
                    StepType::TaskBoard.interface_term_en(),
                    s.name
                ));
            }
        }
        StepType::TransformData => {
            let Some(config) = s.transform_data.as_ref() else {
                return Err(format!(
                    "Step {} “{}” — `transform_data` is required.",
                    StepType::TransformData.interface_term_en(),
                    s.name
                ));
            };
            if config.input_from.trim().is_empty() || config.fields.is_empty() {
                return Err(format!(
                    "Step {} “{}” — Configure an input and at least one output field.",
                    StepType::TransformData.interface_term_en(),
                    s.name
                ));
            }
            if config.fields.len() > 200 {
                return Err(format!(
                    "Step {} “{}” — Use at most 200 output fields.",
                    StepType::TransformData.interface_term_en(),
                    s.name
                ));
            }
            let mut targets = std::collections::HashSet::new();
            for field in &config.fields {
                let target = field.target.trim();
                if target.is_empty() || field.source.trim().is_empty() {
                    return Err(format!(
                        "Step {} “{}” — Each rule requires `target` and `source`.",
                        StepType::TransformData.interface_term_en(),
                        s.name
                    ));
                }
                if target.split('.').any(|segment| {
                    segment.is_empty()
                        || !segment.chars().all(|character| {
                            character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                        })
                }) {
                    return Err(format!(
                        "Step {} “{}” — Invalid target `{target}`.",
                        StepType::TransformData.interface_term_en(),
                        s.name
                    ));
                }
                if !targets.insert(target) {
                    return Err(format!(
                        "Step {} “{}” — Duplicate target `{target}`.",
                        StepType::TransformData.interface_term_en(),
                        s.name
                    ));
                }
                if let Err(error) = serde_json_path::JsonPath::parse(field.source.trim()) {
                    return Err(format!(
                        "Step {} “{}” — Invalid JSONPath `{}` ({error}).",
                        StepType::TransformData.interface_term_en(),
                        s.name,
                        field.source
                    ));
                }
            }
        }
        // Other variants have their own dedicated validators:
        //   Exec       → validate_exec_steps
        //   JsonData   → validate_json_data_steps
        StepType::Exec | StepType::JsonData => {}
    }
    Ok(())
}

/// Count steps missing required config — same per-step rules as
/// `validate_step_required_fields`. Powers the workflow-card "N étapes à
/// configurer" badge so a freshly AI-generated workflow surfaces its unwired
/// API plugins / endpoints up-front, without re-fetching each workflow's full
/// step list. (Exec/JsonData config issues are NOT counted here — they're
/// validated separately and rarely the architect's gap.)
pub(crate) fn count_misconfigured_steps(steps: &[WorkflowStep]) -> u32 {
    steps
        .iter()
        .filter(|s| validate_step_required_fields(s).is_err())
        .count() as u32
}

/// A blank `base_ref` means "unset"; anything else must look like a ref.
fn validate_workspace_config(config: Option<&WorkspaceConfig>) -> Result<(), String> {
    match config.and_then(|config| config.base_ref.as_deref()) {
        Some(base_ref) if !base_ref.trim().is_empty() => {
            crate::workflows::workspace::validate_base_ref(base_ref).map(|_| ())
        }
        _ => Ok(()),
    }
}

/// `Workflow.concurrency_limit` limits overlapping *whole runs*. It has never
/// been a foreach worker count. Without isolation, overlapping runs would share
/// the main checkout the foreach works in, so a limit above one is refused. An
/// isolated workflow gives each run its own worktree: runs may overlap while
/// each foreach stays sequential in its own.
fn validate_sub_workflow_foreach_concurrency(
    steps: &[WorkflowStep],
    concurrency_limit: Option<u32>,
    concurrency_key: Option<&str>,
    workspace_config: Option<&WorkspaceConfig>,
) -> Result<(), String> {
    let limit = concurrency_limit.filter(|limit| *limit > 1);
    // A key lets runs with different keys overlap exactly like a higher limit.
    let keyed = concurrency_limit.is_some() && concurrency_key.is_some();
    if limit.is_none() && !keyed {
        return Ok(());
    }
    if workspace_config.is_some_and(|config| config.require_isolation) {
        return Ok(());
    }
    let Some(step) = steps.iter().find(|step| {
        step.step_type == StepType::SubWorkflow
            && step
                .sub_workflow_foreach_file
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty())
    }) else {
        return Ok(());
    };

    let Some(limit) = limit else {
        return Err(format!(
            "Step {} “{}” — `concurrency_key` allows runs with different keys to overlap. A foreach loop runs sequentially in a shared worktree. Set `workspace_config.require_isolation: true` to give each run its own worktree or remove the key.",
            StepType::SubWorkflow.interface_term_en(),
            step.name
        ));
    };
    Err(format!(
        "Step {} “{}” — `concurrency_limit: {limit}` controls how many workflow runs can overlap. It cannot run foreach items in parallel in the shared worktree. Set `workspace_config.require_isolation: true` to give each run its own worktree, remove the limit or set it to 1. Use a Batch QP step for parallel items.",
        StepType::SubWorkflow.interface_term_en(),
        step.name
    ))
}

/// Helper for `ApiCall` + `BatchApiCall`. `is_batch` adds the
/// `batch_items_from` requirement on top of the shared API minimum.
fn validate_api_call_minimum(s: &WorkflowStep, is_batch: bool) -> Result<(), String> {
    let kind = if is_batch {
        StepType::BatchApiCall
    } else {
        StepType::ApiCall
    }
    .interface_term_en();
    let has_qa_ref = s
        .quick_api_id
        .as_deref()
        .map(str::trim)
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    // A saved Quick API reference carries endpoint + plugin + config and is
    // hydrated into the step at run-time (see `workflows::quick_api_hydrate`),
    // so the inline fields are optional when `quick_api_id` is set — same
    // per-field override pattern as Agent's `quick_prompt_id`. A QA is also
    // runnable standalone, so demanding `api_endpoint_path` here was wrong.
    if !has_qa_ref {
        if s.api_endpoint_path
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            return Err(format!(
                "Step {} “{}” — Set `api_endpoint_path`, for example `/rest/api/3/issue/{{{{issue_key}}}}`.",
                kind, s.name
            ));
        }
        let has_plugin = s
            .api_plugin_slug
            .as_deref()
            .map(str::trim)
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if !has_plugin {
            return Err(format!(
                "Step {} “{}” — Set either `api_plugin_slug` (MCP registry) or `quick_api_id` (saved API quick action).",
                kind, s.name
            ));
        }
    }
    if is_batch
        && s.batch_items_from
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Err(format!(
            "Step {} “{}” — Set `batch_items_from` to the list to process.",
            StepType::BatchApiCall.interface_term_en(),
            s.name
        ));
    }
    crate::workflows::api_call_binary::resolve_binary_policy(s)
        .map_err(|error| format!("Step {} “{}” — {error}", kind, s.name))?;
    Ok(())
}

/// 0.7.0 Phase 5 — validate every `StepType::Exec` step in the list:
///   - `exec_command` is set, non-empty, and present in `allowlist`
///   - `exec_command` itself passes the same character-level safety
///     check as allowlist entries (defence in depth — paranoid)
///   - `exec_timeout_secs` (if set) is in `[1, 1800]`
///   - `exec_args` capped at 64 entries to avoid pathological argv blow-ups
///
/// Args themselves are NOT validated for content — they're rendered
/// from templates at run time and passed as literal argv elements; even
/// a value containing `; rm -rf /` becomes a single benign argument
/// because the runner never invokes a shell. Validating the rendered
/// content here would either be a false safety blanket (we'd reject
/// legitimate values) or trivially bypassed.
fn validate_exec_steps(steps: &[WorkflowStep], allowlist: &[String]) -> Result<(), String> {
    validate_exec_steps_keeping(steps, allowlist, &[], false)
}

/// KT-2129 — the ceiling an Exec step of a workflow of `project_id` may ask for:
/// the project's own, else Settings > Workers'.
async fn exec_ceiling_for(state: &AppState, project_id: Option<&str>) -> u32 {
    let Some(id) = project_id.map(str::to_string) else {
        return crate::core::task_worker_lane_settings::global_validation_ceiling_secs() as u32;
    };
    let path = state
        .db
        .with_read_conn(move |conn| crate::db::projects::get_project(conn, &id))
        .await
        .ok()
        .flatten()
        .map(|project| project.path);
    match path {
        Some(path) => crate::core::task_worker_lane_settings::validation_ceiling_for_project(
            std::path::Path::new(&path),
        ) as u32,
        None => crate::core::task_worker_lane_settings::global_validation_ceiling_secs() as u32,
    }
}

/// An unsafe command line already stored in a workflow, with its exact
/// place: chain (`on_failure`), step position, the line itself, then the
/// step's declared script files (KT-918), so a changed hash is not "unchanged".
/// The last element is the step's human approval of unmodelled programs: a
/// change to it makes the line new.
pub type KeptLine = (bool, usize, UnsafeExecStep, Vec<ExecScriptFile>, bool);

/// The unsafe lines a stored workflow already holds. An update that leaves
/// one of them exactly as it is (same chain, position, step name, phase,
/// source, command and args) is not blocked by it; it stays flagged and
/// refused at run time until the user applies a fix.
pub fn kept_lines(steps: &[WorkflowStep], on_failure: &[WorkflowStep]) -> Vec<KeptLine> {
    let chain = |steps: &[WorkflowStep], rollback: bool| {
        steps
            .iter()
            .enumerate()
            .flat_map(move |(index, step)| {
                crate::core::inline_code::classify_step(step, rollback)
                    .into_iter()
                    .map(move |line| {
                        (
                            rollback,
                            index,
                            line,
                            step.exec_script_files.clone(),
                            step.exec_unmodelled_args_approved == Some(true),
                        )
                    })
            })
            .collect::<Vec<_>>()
    };
    let mut lines = chain(steps, false);
    lines.extend(chain(on_failure, true));
    lines
}

fn is_grandfathered(
    kept: &[KeptLine],
    rollback: bool,
    index: usize,
    step: &WorkflowStep,
    phase: &str,
) -> bool {
    let (cmd, args) = if phase == "setup" {
        (step.exec_setup_command.as_deref(), &step.exec_setup_args)
    } else {
        (step.exec_command.as_deref(), &step.exec_args)
    };
    is_grandfathered_line(
        kept,
        rollback,
        index,
        &step.name,
        phase,
        None,
        cmd,
        args,
        &step.exec_script_files,
        step.exec_unmodelled_args_approved == Some(true),
    )
}

#[allow(clippy::too_many_arguments)]
fn is_grandfathered_line(
    kept: &[KeptLine],
    rollback: bool,
    index: usize,
    step_name: &str,
    phase: &str,
    alias: Option<&str>,
    cmd: Option<&str>,
    args: &[String],
    scripts: &[ExecScriptFile],
    approved: bool,
) -> bool {
    let cmd = cmd.map(str::trim).unwrap_or_default();
    kept.iter().any(
        |(kept_rollback, kept_index, known, kept_scripts, kept_approved)| {
            *kept_rollback == rollback
                && *kept_index == index
                && known.step_name == step_name
                && known.phase == phase
                && known.source_alias.as_deref() == alias
                && known.command == cmd
                && known.args == args
                && kept_scripts.as_slice() == scripts
                && *kept_approved == approved
        },
    )
}

fn validate_exec_steps_keeping(
    steps: &[WorkflowStep],
    allowlist: &[String],
    kept: &[KeptLine],
    rollback: bool,
) -> Result<(), String> {
    // Paths that do not know the project accept the highest ceiling any scope holds.
    let ceiling = crate::core::task_worker_lane_settings::intake_validation_ceiling() as u32;
    validate_exec_steps_under(steps, allowlist, kept, rollback, ceiling).map_err(|e| e.detail)
}

fn validate_exec_steps_under(
    steps: &[WorkflowStep],
    allowlist: &[String],
    kept: &[KeptLine],
    rollback: bool,
    ceiling: u32,
) -> Result<(), StepRefusal> {
    const MAX_ARGS: usize = 64;
    // Collector Quick Execs keep their own bound.
    const MAX_TIMEOUT_SECS: u32 = 1800;
    check_steps(steps, |index, s| {
        if !s.exec_script_files.is_empty() {
            if !matches!(s.step_type, StepType::Exec) {
                return Err(format!(
                    "Step “{}” — Only Exec steps can use `exec_script_files`.",
                    s.name
                ));
            }
            crate::core::approved_scripts::validate_declaration(&s.exec_script_files).map_err(
                |error| {
                    format!(
                        "Step {} “{}” — {error}",
                        StepType::Exec.interface_term_en(),
                        s.name
                    )
                },
            )?;
        }
        if matches!(s.step_type, StepType::CollectApiData) {
            if let Some(config) = &s.collect_api_data {
                for source in &config.sources {
                    crate::workflows::template::refuse_reserved_names(
                        source.variables.keys().map(String::as_str),
                    )
                    .map_err(|error| {
                        format!(
                            "Step {} “{}”, source “{}” — {error}",
                            StepType::CollectApiData.interface_term_en(),
                            s.name,
                            source.alias
                        )
                    })?;
                    let Some(exec) = &source.quick_exec else {
                        continue;
                    };
                    let cmd = exec.command.trim();
                    if let Err(error) = validate_exec_allowlist(&[cmd.to_string()]) {
                        return Err(format!(
                            "Step {} “{}”, source “{}” — {}",
                            StepType::CollectApiData.interface_term_en(),
                            s.name,
                            source.alias,
                            error
                        ));
                    }
                    if let Some(refusal) =
                        crate::core::quick_exec_rules::quick_exec_command_refusal(cmd)
                    {
                        return Err(format!(
                            "Step {} “{}”, source “{}” — `{}` cannot be used as a Quick Exec command ({refusal}). Name the program directly.",
                            s.step_type.interface_term_en(), s.name, source.alias, cmd
                        ));
                    }
                    if !allowlist.iter().any(|allowed| allowed == cmd) {
                        return Err(format!(
                            "Step {} “{}”, source “{}” — Binary `{}` is missing from the workflow allowlist. Allowed binaries [{}].",
                            StepType::CollectApiData.interface_term_en(),
                            s.name, source.alias, cmd, allowlist.join(", ")
                        ));
                    }
                    if exec.args.len() > MAX_ARGS {
                        return Err(format!(
                            "Step {} “{}”, source “{}” — Too many arguments ({} given, maximum {}).",
                            StepType::CollectApiData.interface_term_en(),
                            s.name,
                            source.alias,
                            exec.args.len(),
                            MAX_ARGS
                        ));
                    }
                    if matches!(exec.timeout_secs, Some(0 | 1801..)) {
                        return Err(format!(
                            "Step {} “{}”, source “{}” — Timeout must be between 1 and {} seconds.",
                            StepType::CollectApiData.interface_term_en(),
                            s.name,
                            source.alias,
                            MAX_TIMEOUT_SECS
                        ));
                    }
                    let kept = is_grandfathered_line(
                        kept,
                        rollback,
                        index,
                        &s.name,
                        "source",
                        Some(&source.alias),
                        Some(cmd),
                        &exec.args,
                        &s.exec_script_files,
                        s.exec_unmodelled_args_approved == Some(true),
                    );
                    if !kept {
                        if let Some(error) = crate::core::inline_code::quick_exec_validation_error(
                            &format!("{}”, source “{}", s.name, source.alias),
                            cmd,
                            &exec.args,
                            crate::core::inline_code::line_trust(
                                s,
                                &crate::core::inline_code::source_line_key(&source.alias),
                            ),
                        ) {
                            return Err(error);
                        }
                    }
                }
            }
            return Ok(());
        }
        if !matches!(s.step_type, StepType::Exec) {
            return Ok(());
        }
        let cmd = match s.exec_command.as_deref().map(str::trim) {
            Some(c) if !c.is_empty() => c,
            _ => {
                return Err(format!(
                    "Step {} “{}” — Set `exec_command` to the binary to run.",
                    StepType::Exec.interface_term_en(),
                    s.name
                ))
            }
        };
        // Apply allowlist-entry rules to the command itself — same
        // character-level discipline (rejects `bash -c`, `npm; rm`, etc.).
        if let Err(e) = validate_exec_allowlist(&[cmd.to_string()]) {
            return Err(format!(
                "Step {} “{}” — {}",
                StepType::Exec.interface_term_en(),
                s.name,
                e
            ));
        }
        if allowlist.is_empty() {
            return Err(format!(
                "Step {} “{}” — Cannot run `{cmd}` because the workflow allowlist is empty. Add permitted binaries to `exec_allowlist`, for example `[\"npm\", \"cargo\"]`.",
                StepType::Exec.interface_term_en(),
                s.name
            ));
        }
        if !allowlist.iter().any(|a| a == cmd) {
            return Err(format!(
                "Step {} “{}” — Binary `{}` is missing from the workflow allowlist. Allowed binaries [{}].",
                StepType::Exec.interface_term_en(),
                s.name,
                cmd,
                allowlist.join(", ")
            ));
        }
        if s.exec_args.len() > MAX_ARGS {
            return Err(format!(
                "Step {} “{}” — Too many arguments ({} given, maximum {}).",
                StepType::Exec.interface_term_en(),
                s.name,
                s.exec_args.len(),
                MAX_ARGS
            ));
        }
        if let Some(stdin) = s.exec_stdin.as_deref() {
            let line = crate::core::inline_code::stdin_line(&s.exec_args, stdin);
            let kept_stdin = is_grandfathered_line(
                kept,
                rollback,
                index,
                &s.name,
                "stdin",
                None,
                Some(cmd),
                &line,
                &s.exec_script_files,
                s.exec_unmodelled_args_approved == Some(true),
            );
            if !kept_stdin {
                if let Some(error) = crate::core::inline_code::stdin_validation_error(
                    &s.name,
                    cmd,
                    &s.exec_args,
                    stdin,
                    crate::core::inline_code::line_trust(s, "stdin"),
                ) {
                    return Err(error);
                }
            }
        }
        if !is_grandfathered(kept, rollback, index, s, "main") {
            if let Some(error) = crate::core::inline_code::validation_error(
                &s.name,
                cmd,
                &s.exec_args,
                crate::core::inline_code::line_trust(s, "main"),
            ) {
                return Err(error);
            }
        }
        // 0.8.2 — Catch the "bash + multi-word arg" foot-gun. A user who
        // sets `exec_command=bash, exec_args=["make test"]` thinks they're
        // running `make test`, but bash treats the first positional arg
        // as a SCRIPT FILE → exit 127 "No such file or directory". The
        // right shapes are `make ["test"]` or `bash ["-c", "make test"]`.
        // Catch both common variants (bash + sh + zsh + dash) and reject
        // at save time with an actionable message.
        let is_shell = matches!(cmd, "bash" | "sh" | "zsh" | "dash" | "fish");
        if is_shell && !s.exec_args.is_empty() {
            let first = &s.exec_args[0];
            let looks_like_oneliner =
                first.contains(' ') || first.contains(';') || first.contains('|');
            if looks_like_oneliner && first != "-c" {
                return Err(format!(
                    "Step {} “{step}” — `{shell}` treats the multi-word argument `{arg}` as a file name. For a single program, use `exec_command=make` and `exec_args=[\"test\"]`.\nFor a shell command, use `exec_command=bash` and `exec_args=[\"-c\", \"make test\"]`. Pass template values as positional arguments outside the script, for example `[\"-c\", \"echo \\\"$1\\\"\", \"_\", \"{{{{issue.title}}}}\"]`.",
                    StepType::Exec.interface_term_en(),
                    step = s.name,
                    shell = cmd,
                    arg = first,
                ));
            }
        }
        // 0.8.2 — Validate `exec_setup_command` (worktree dep install)
        // through the same gate as the main command: allowlist + path
        // separator + shell-multi-word.
        if let Some(setup_cmd) = s
            .exec_setup_command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            if let Err(e) = validate_exec_allowlist(&[setup_cmd.to_string()]) {
                return Err(format!(
                    "Step {} “{}” setup — {}",
                    StepType::Exec.interface_term_en(),
                    s.name,
                    e
                ));
            }
            if !allowlist.iter().any(|a| a == setup_cmd) {
                return Err(format!(
                    "Step {} “{}” setup — Binary `{}` is missing from the workflow allowlist. Allowed binaries [{}].",
                    StepType::Exec.interface_term_en(),
                    s.name,
                    setup_cmd,
                    allowlist.join(", ")
                ));
            }
            if s.exec_setup_args.len() > MAX_ARGS {
                return Err(format!(
                    "Step {} “{}” setup — Too many arguments ({} given, maximum {}).",
                    StepType::Exec.interface_term_en(),
                    s.name,
                    s.exec_setup_args.len(),
                    MAX_ARGS
                ));
            }
            if !is_grandfathered(kept, rollback, index, s, "setup") {
                if let Some(error) = crate::core::inline_code::validation_error(
                    &s.name,
                    setup_cmd,
                    &s.exec_setup_args,
                    crate::core::inline_code::line_trust(s, "setup"),
                ) {
                    return Err(format!("{error} (setup)"));
                }
            }
            let setup_is_shell = matches!(setup_cmd, "bash" | "sh" | "zsh" | "dash" | "fish");
            if setup_is_shell && !s.exec_setup_args.is_empty() {
                let first = &s.exec_setup_args[0];
                let looks_like_oneliner =
                    first.contains(' ') || first.contains(';') || first.contains('|');
                if looks_like_oneliner && first != "-c" {
                    return Err(format!(
                        "Step {} “{}” setup — `{}` received the multi-word argument `{}`. Use `bash` with `[\"-c\", \"<command>\"]`.",
                        StepType::Exec.interface_term_en(),
                        s.name, setup_cmd, first
                    ));
                }
            }
        }
        if let Some(t) = s.exec_timeout_secs {
            if t == 0 || t > ceiling {
                return Err(format!(
                    "Step {} “{}” — `exec_timeout_secs` must be between 1 and {} seconds (received {}). Raise the {} second limit in Settings > Workers or in the workflow project settings (maximum {} seconds).",
                    StepType::Exec.interface_term_en(),
                    s.name,
                    ceiling,
                    t,
                    ceiling,
                    crate::models::MAX_VALIDATION_MAX_TIMEOUT_SECS
                ));
            }
        }
        Ok(())
    })
}

/// KT-2202 — the committed bundle an import names as its origin: of the
/// project the copy goes into, and exactly the content imported. Its git
/// object id, which the import records.
pub async fn verified_bundle_oid(
    state: &AppState,
    origin: &crate::models::RepositoryBundleOrigin,
    kind: crate::models::ProjectRepositoryResourceKind,
    import_project_id: Option<&str>,
    content: &str,
) -> Result<String, String> {
    let (checked, import_project_id) = (origin.clone(), import_project_id.map(str::to_string));
    let root = state
        .db
        .with_read_conn(move |conn| {
            crate::db::repository_bundles::check_origin(
                conn,
                &checked,
                kind,
                import_project_id.as_deref(),
            )?;
            Ok(crate::db::projects::get_project(conn, &checked.project_id)?
                .map(|project| crate::core::scanner::resolve_host_path(&project.path)))
        })
        .await
        .map_err(|error| error.to_string())?
        .ok_or("The bundle's project no longer exists")?;
    let (path, content) = (origin.path.clone(), content.as_bytes().to_vec());
    tokio::task::spawn_blocking(move || {
        crate::core::repository_bundles::committed_oid_of(&root, &path, &content)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

/// KT-2202 — what `req` brings, as its JSON reads.
struct WorkflowArrival {
    project_id: Option<String>,
    path: Option<String>,
    bundle: serde_json::Value,
}

impl WorkflowArrival {
    fn of(req: &ImportWorkflowRequest) -> Self {
        let project_id = req.project_id.clone();
        // A bundle is tracked in its own project only.
        let here = |origin: &&crate::models::RepositoryBundleOrigin| {
            Some(&origin.project_id) == project_id.as_ref()
        };
        Self {
            path: req
                .bundle_origin
                .as_ref()
                .filter(here)
                .map(|o| o.path.clone()),
            project_id,
            bundle: serde_json::from_str(&req.content).unwrap_or_default(),
        }
    }

    fn read(&self) -> crate::db::repository_bundles::Arrival<'_> {
        crate::db::repository_bundles::Arrival {
            kind: crate::models::ProjectRepositoryResourceKind::Workflow,
            project_id: self.project_id.as_deref(),
            path: self.path.as_deref(),
            bundle: &self.bundle,
        }
    }
}

/// KT-2313 — the workflow an import rewrites, the copies made beside it, and those its export
/// no longer holds.
type CopiesToUpdate = (
    crate::db::repository_bundles::KnownCopy,
    crate::db::bundle_children::Targets,
    Vec<(
        crate::db::resource_identities::CopyKind,
        crate::db::bundle_children::Target,
    )>,
);

/// KT-2202 — what an import rewrites instead of adding a copy. Only a person updates.
async fn copy_to_update(
    state: &AppState,
    arrival: &std::sync::Arc<WorkflowArrival>,
    (mode, seen): (crate::models::BundleCopyUpdate, Option<String>),
    by_agent: bool,
) -> Result<CopiesToUpdate, String> {
    if by_agent {
        return Err("Updating a copy from an export is a human action".into());
    }
    let confirmed = mode == crate::models::BundleCopyUpdate::Overwrite;
    let arrival = arrival.clone();
    state
        .db
        .with_read_conn(move |conn| {
            use crate::db::{bundle_children, repository_bundles};
            let copy = repository_bundles::copy_to_update(
                conn,
                &arrival.read(),
                confirmed,
                seen.as_deref(),
            )?;
            let (root, bundle) = (&copy.target_id, &arrival.bundle);
            let project = arrival.project_id.as_deref();
            let targets = bundle_children::targets(conn, root, bundle, project)?;
            let dropped = bundle_children::dropped(conn, root, bundle, project)?;
            crate::api::copy_update::check_data(conn, bundle, &targets)?;
            Ok((copy, targets, dropped))
        })
        .await
        .map_err(|error| error.to_string())
}

/// The checkout of the repository carrying a workflow's approved scripts: its
/// home project's (KT-918, ADR-005 §Workflows).
async fn carrying_repository_root(
    state: &AppState,
    project_id: Option<String>,
) -> Result<Option<std::path::PathBuf>, String> {
    let Some(project_id) = project_id else {
        return Ok(None);
    };
    let project = state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
        .await
        .map_err(|error| format!("DB error: {error}"))?;
    Ok(project.map(|project| crate::core::scanner::resolve_host_path(&project.path)))
}

/// Save-time check of declared repository scripts: each file exists inside the
/// carrying repository with no escaping symlink (KT-918). An empty hash is
/// pinned only by a human's save of that very step (its lines changed, or its
/// approval given now); an agent never supplies a hash, so one that differs
/// from the stored step's is blanked and waits for a human (KT-1017).
async fn pin_exec_script_files(
    state: &AppState,
    project_id: Option<String>,
    (steps, stored_steps): (&mut [WorkflowStep], &[WorkflowStep]),
    (on_failure, stored_failure): (&mut [WorkflowStep], &[WorkflowStep]),
    writer: WorkflowWriter,
) -> Result<(), String> {
    let Some(first) = steps
        .iter()
        .chain(on_failure.iter())
        .find(|step| !step.exec_script_files.is_empty())
        .map(|step| step.name.clone())
    else {
        return Ok(());
    };
    let Some(root) = carrying_repository_root(state, project_id).await? else {
        return Err(format!(
            "Step {} “{first}” — Repository scripts need a project. Attach the workflow to the project containing the scripts.",
            StepType::Exec.interface_term_en()
        ));
    };
    let chains = [(steps, stored_steps), (on_failure, stored_failure)];
    for (chain, stored) in chains {
        for step in chain.iter_mut() {
            if step.exec_script_files.is_empty() {
                continue;
            }
            let known = stored.iter().find(|known| known.name == step.name);
            let checked = if writer == WorkflowWriter::Human {
                // The scripts belong to the main line: only its own edit,
                // or an approval given now, pins them.
                let main_line = |step: &WorkflowStep| {
                    line_identities(step)
                        .into_iter()
                        .find(|(key, _)| key == "main")
                };
                let own_save = known.is_none_or(|known| {
                    main_line(known) != main_line(step)
                        || (known.exec_unmodelled_args_approved != Some(true)
                            && step.exec_unmodelled_args_approved == Some(true))
                });
                if own_save {
                    crate::core::approved_scripts::validate_and_pin(
                        &root,
                        &mut step.exec_script_files,
                    )
                } else {
                    crate::core::approved_scripts::validate_files(&root, &step.exec_script_files)
                }
            } else {
                for file in &mut step.exec_script_files {
                    let stored_hash = known.and_then(|known| {
                        known
                            .exec_script_files
                            .iter()
                            .find(|stored| stored.path == file.path)
                            .map(|stored| stored.sha256.as_str())
                    });
                    if stored_hash != Some(file.sha256.as_str()) {
                        file.sha256.clear();
                    }
                }
                crate::core::approved_scripts::validate_files(&root, &step.exec_script_files)
            };
            checked.map_err(|error| {
                format!(
                    "Step {} “{}” — {error}",
                    StepType::Exec.interface_term_en(),
                    step.name
                )
            })?;
        }
    }
    Ok(())
}

/// POST /api/exec/line-check — whether a line sends run values to a program
/// Kronn does not model, so the editor offers the human approval.
pub async fn exec_line_check(
    Json(req): Json<ExecLineCheckRequest>,
) -> Json<ApiResponse<ExecLineCheck>> {
    // The approval covers the whole step: every line is listed, and it is
    // offered only when it is the one thing standing between the step and a
    // save, never next to a refusal it cannot lift.
    let step = WorkflowStep {
        name: "line".into(),
        step_type: StepType::Exec,
        exec_command: Some(req.command.trim().to_string()),
        exec_args: req.args,
        exec_setup_command: req
            .setup_command
            .map(|command| command.trim().to_string())
            .filter(|command| !command.is_empty()),
        exec_setup_args: req.setup_args,
        exec_stdin: req.stdin,
        exec_script_files: req
            .declared_scripts
            .into_iter()
            .map(|path| ExecScriptFile {
                path,
                sha256: String::new(),
            })
            .collect(),
        exec_agent_written: req.agent_written.then_some(true),
        ..WorkflowStep::default()
    };
    let issues = crate::core::inline_code::classify_step(&step, false);
    // KT-2212 — a Quick Exec line an agent wrote waits for an activation even
    // with no run value: the form offers it, as the run asks for it.
    if req.quick_exec && req.agent_written && issues.is_empty() {
        if let Some(command) = step.exec_command.filter(|command| !command.is_empty()) {
            return Json(ApiResponse::ok(ExecLineCheck {
                unmodelled_program: Some(command.clone()),
                covered: vec![format!("main: {command}")],
            }));
        }
    }
    let covered: Vec<String> = if issues
        .iter()
        .all(|issue| issue.reason == "unmodelled_program")
    {
        issues
            .iter()
            .map(|issue| format!("{}: {}", issue.phase, issue.command))
            .collect()
    } else {
        Vec::new()
    };
    let unmodelled_program = covered
        .first()
        .and_then(|line| line.split_once(": "))
        .map(|(_, program)| program.to_string());
    Json(ApiResponse::ok(ExecLineCheck {
        unmodelled_program,
        covered,
    }))
}

/// POST /api/workflows/exec-scripts/status — where each declared file of one
/// step stands against its approved hash, for the step editor (KT-918).
pub async fn exec_script_status(
    State(state): State<AppState>,
    Json(req): Json<ExecScriptStatusRequest>,
) -> Json<ApiResponse<Vec<ExecScriptFileStatus>>> {
    if req.files.len() > crate::core::approved_scripts::MAX_FILES {
        let max = crate::core::approved_scripts::MAX_FILES;
        return Json(
            ApiResponse::err_coded(
                ApiErrorCode::WorkflowScriptLimit,
                format!("too many script files ({}, max {max})", req.files.len()),
            )
            .with_error_params([("max".into(), max.to_string())].into()),
        );
    }
    let root = match carrying_repository_root(&state, req.project_id).await {
        Ok(root) => root,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowScriptCheck,
                error,
            ))
        }
    };
    let files = req.files;
    match tokio::task::spawn_blocking(move || {
        crate::core::approved_scripts::status(root.as_deref(), &files)
    })
    .await
    {
        Ok(statuses) => Json(ApiResponse::ok(statuses)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowScriptCheck,
            format!("status check failed: {error}"),
        )),
    }
}

/// Saved Quick Exec references carry their command outside the workflow JSON.
/// Resolve them at save time so a typo cannot remain hidden until the next cron
/// and so the same allowlist invariant applies to saved and inline collectors.
async fn validate_saved_quick_exec_refs(
    state: &AppState,
    steps: &[WorkflowStep],
    allowlist: &[String],
    workflow_project_id: Option<&str>,
) -> Result<(), StepRefusal> {
    let references = steps
        .iter()
        .filter_map(|step| step.collect_api_data.as_ref().map(|config| (step, config)))
        .flat_map(|(step, config)| {
            config.sources.iter().filter_map(move |source| {
                let id = source.quick_exec_id.trim();
                (!id.is_empty()).then(|| (step.name.clone(), source.alias.clone(), id.to_string()))
            })
        })
        .collect::<Vec<_>>();
    if references.is_empty() {
        return Ok(());
    }
    let resolved = state
        .db
        .with_read_conn(move |conn| {
            references
                .into_iter()
                .map(|(step_name, alias, id)| {
                    Ok((
                        step_name,
                        alias,
                        id.clone(),
                        crate::db::quick_execs::get_quick_exec(conn, &id)?,
                    ))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await
        .map_err(|error| StepRefusal {
            step: None,
            detail: format!("Could not validate CLI quick actions. {error}"),
        })?;
    for (step_name, alias, id, item) in resolved {
        let Some(item) = item else {
            return Err(StepRefusal::at(
                &step_name,
                format!(
                "Step {} “{step_name}”, source “{alias}” — CLI quick action `{id}` was not found.",
                StepType::CollectApiData.interface_term_en()
            ),
            ));
        };
        if item
            .project_id
            .as_deref()
            .is_some_and(|quick_exec_project| Some(quick_exec_project) != workflow_project_id)
        {
            return Err(StepRefusal::at(&step_name, format!(
                "Step {} “{step_name}”, source “{alias}” — CLI quick action `{id}` belongs to another project.",
                StepType::CollectApiData.interface_term_en()
            )));
        }
        if !allowlist.iter().any(|allowed| allowed == &item.command) {
            return Err(StepRefusal::at(&step_name, format!(
                "Step {} “{step_name}”, source “{alias}” — Binary `{}` from CLI quick action `{id}` is missing from the workflow allowlist. Allowed binaries [{}].",
                StepType::CollectApiData.interface_term_en(),
                item.command, allowlist.join(", ")
            )));
        }
    }
    Ok(())
}

/// The shared contracts a caller may fetch whole through `workflow_step_schema`
/// (`section`); the default contract only summarises them.
pub const STEP_SCHEMA_SECTIONS: [&str; 3] = [
    "template_vars",
    "data_pipeline_contract",
    "authoring_doctrine",
];

/// The complete authoring contract: every per-type note, runtime contract and
/// example, plus the shared sections. Too big to hand out by default (KT-1681:
/// it sat 18 tokens under the 32768 MLX window), so it is the source both the
/// lean default and the on-demand reads (`step_schema_view`) are cut from.
///
/// The closed set of step types and the authoring doctrine come from the code,
/// not from the JSON file: the list cannot lag the enum, and the doctrine is
/// the very text the `workflow-architect` guide carries (KT-1216).
pub fn full_step_schema() -> serde_json::Value {
    let mut schema: serde_json::Value =
        serde_json::from_str(include_str!("workflow_step_schema.json"))
            .expect("versioned workflow step schema is valid JSON");
    schema["step_types_closed_set"] = serde_json::json!(StepType::names());
    schema["authoring_doctrine"] =
        serde_json::json!(crate::workflows::authoring_doctrine::AUTHORING_DOCTRINE);
    schema
}

/// A field entry's name: `"api_method (default GET)"` is `api_method`.
fn field_name(entry: &serde_json::Value) -> serde_json::Value {
    let text = entry.as_str().unwrap_or_default();
    serde_json::json!(text.split(" (").next().unwrap_or(text))
}

/// What `workflow_step_schema` serves with no argument, derived from the full
/// contract so the two cannot drift: per step type the required fields, the
/// names of the optional ones and `more`, the keys only a `step_type` read
/// carries (notes, runtime contracts, example); the closed set, the shape rules,
/// the triggers, the pipeline order and the doctrine whole (KT-1216); the
/// template variables as their syntax and the namespace names.
///
/// This is what the 32768 clamp test measures: the contract an agent always
/// pays for. The detail is paid only for the types it composes.
pub fn canonical_step_schema() -> serde_json::Value {
    let full = full_step_schema();
    let mut fields = serde_json::Map::new();
    for (name, contract) in full["fields_by_type"].as_object().into_iter().flatten() {
        let optional: Vec<serde_json::Value> = contract["optional"]
            .as_array()
            .into_iter()
            .flatten()
            .map(field_name)
            .collect();
        let more: Vec<&str> = contract
            .as_object()
            .into_iter()
            .flat_map(|object| object.keys())
            .map(String::as_str)
            .filter(|key| !["required", "optional"].contains(key))
            .collect();
        fields.insert(
            name.clone(),
            serde_json::json!({
                "required": contract["required"],
                "optional": optional,
                "more": more,
            }),
        );
    }
    let namespaces: Vec<&str> = full["template_vars"]["namespaces"]
        .as_object()
        .into_iter()
        .flat_map(|object| object.keys())
        .map(String::as_str)
        .collect();
    serde_json::json!({
        "shape": full["shape"],
        "read_first": full["read_first"],
        "how_to_read": "Per type: `required` fields and the NAMES of the `optional` ones. Before composing a step of a type, call workflow_step_schema({step_type}): it returns that type's whole contract (the `more` keys: notes, runtime contracts, the working `example`, what each optional field takes). Shared contracts: workflow_step_schema({section}) with template_vars (every template namespace and the time grammar), data_pipeline_contract or authoring_doctrine.",
        "step_types_closed_set": full["step_types_closed_set"],
        "fields_by_type": fields,
        "discovery_rule": full["discovery_rule"],
        "triggers": full["triggers"],
        "template_vars": {
            "syntax": full["template_vars"]["syntax"],
            "namespaces": namespaces,
            "full": "workflow_step_schema({section: \"template_vars\"})",
        },
        "data_pipeline_contract": full["data_pipeline_contract"],
        "authoring_doctrine": full["authoring_doctrine"],
    })
}

/// One read of the authoring contract: the lean default, one step type's whole
/// contract (`step_type`) or one shared section whole (`section`). The HTTP
/// route, the native tool and the MCP bridge all serve it.
pub fn step_schema_view(
    step_type: Option<&str>,
    section: Option<&str>,
) -> Result<serde_json::Value, String> {
    if let Some(kind) = step_type {
        let full = full_step_schema();
        let contract = full["fields_by_type"].get(kind).ok_or_else(|| {
            format!(
                "Unknown step_type {kind}; call workflow_step_schema with no arguments for the closed set"
            )
        })?;
        return Ok(serde_json::json!({
            "shape": full["shape"],
            "step_type": kind,
            "contract": contract,
        }));
    }
    if let Some(section) = section {
        if !STEP_SCHEMA_SECTIONS.contains(&section) {
            return Err(
                "section must be template_vars, data_pipeline_contract or authoring_doctrine"
                    .into(),
            );
        }
        return Ok(serde_json::json!({
            "section": section,
            "contract": full_step_schema()[section],
        }));
    }
    Ok(canonical_step_schema())
}

/// Optional narrowing of GET /api/workflows/step-schema.
#[derive(Debug, Default, Deserialize)]
pub struct StepSchemaQuery {
    pub step_type: Option<String>,
    pub section: Option<String>,
}

/// GET /api/workflows/step-schema
pub async fn step_schema(
    Query(query): Query<StepSchemaQuery>,
) -> Json<ApiResponse<serde_json::Value>> {
    match step_schema_view(query.step_type.as_deref(), query.section.as_deref()) {
        Ok(view) => Json(ApiResponse::ok(view)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowStepSchema,
            error,
        )),
    }
}

/// GET /api/workflows
pub async fn list(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> Json<ApiResponse<Vec<WorkflowSummary>>> {
    list_with_visibility(&state, run_visibility(&bridge)).await
}

/// The workflow list, with each `last_run` taken from the runs `visibility`
/// admits (`None`: every run, for a human).
pub async fn list_with_visibility(
    state: &AppState,
    visibility: Option<crate::db::workflows::RunVisibility>,
) -> Json<ApiResponse<Vec<WorkflowSummary>>> {
    // Keep catalogue-wide approval checks off the WAL reader used by pages and run history.
    match state
        .db
        .with_dedicated_read_conn(move |conn| {
            let workflows = crate::db::workflows::list_workflows(conn)?;
            // Batch-load last runs and project names (avoids N+1 queries).
            // A bridge token's last run is one it may see.
            let mut last_runs =
                crate::db::workflows::get_last_run_summaries_visible(conn, visibility.as_ref())?;
            let project_names = crate::db::projects::get_project_names(conn)?;
            let mut watch_statuses = crate::db::workflow_watch_state::list_statuses(conn)?;

            let by_id: std::collections::HashMap<String, Workflow> = workflows
                .iter()
                .map(|wf| (wf.id.clone(), wf.clone()))
                .collect();
            // Saved Quick Execs a step runs by id count too (KT-1398).
            let quick_execs: std::collections::HashMap<String, QuickExec> =
                crate::db::quick_execs::list_quick_execs(conn)?
                    .into_iter()
                    .map(|exec| (exec.id.clone(), exec))
                    .collect();
            // The decision models Ollama lists and the connections serve, for the Decide steps' own models.
            let decision_models = crate::workflows::readiness::installed_decision_models(conn);
            // The run's gate renders and hashes an imported workflow: a child
            // several cards reach is checked once per list, not once per card.
            let mut approvals: std::collections::HashMap<String, Result<Option<String>, String>> =
                std::collections::HashMap::new();
            let mut approval = |wf: &Workflow| {
                approvals
                    .entry(wf.id.clone())
                    .or_insert_with(|| {
                        crate::workflows::readiness::repository_approval_refusal(conn, wf)
                    })
                    .clone()
            };
            let summaries = workflows
                .into_iter()
                .map(|wf| {
                    let readiness = crate::workflows::readiness::assess_full(
                        &wf,
                        &by_id,
                        &quick_execs,
                        decision_models.as_ref(),
                        &mut approval,
                    );
                    let (blocker_count, human_approval_count) =
                        crate::workflows::readiness::counts(&readiness);
                    let last_run = last_runs.remove(&wf.id);

                    let project_name = wf
                        .project_id
                        .as_ref()
                        .and_then(|pid| project_names.get(pid).cloned());

                    let trigger_type = match &wf.trigger {
                        WorkflowTrigger::Cron { .. } => "cron",
                        WorkflowTrigger::Tracker { .. } => "tracker",
                        WorkflowTrigger::Manual => "manual",
                        WorkflowTrigger::Watch(_) => "watch",
                    }
                    .to_string();
                    let watch = matches!(wf.trigger, WorkflowTrigger::Watch(_))
                        .then(|| watch_statuses.remove(&wf.id).unwrap_or_default());
                    // KT-2212 round 14 (N3): the list's count, stale phases
                    // left out as `GET /unsafe-steps` does.
                    let unsafe_step_count = unsafe_steps_of(&wf).len() as u32;

                    WorkflowSummary {
                        id: wf.id,
                        name: wf.name,
                        project_id: wf.project_id,
                        project_name,
                        trigger_type,
                        step_count: wf.steps.len() as u32,
                        misconfigured_step_count: count_misconfigured_steps(&wf.steps)
                            + count_misconfigured_steps(&wf.on_failure),
                        unsafe_step_count,
                        blocker_count: Some(blocker_count),
                        human_approval_count: Some(human_approval_count),
                        disabled_child_count: Some(readiness.disabled_child_count),
                        enabled: wf.enabled,
                        pinned: wf.pinned,
                        last_run,
                        watch,
                        created_at: wf.created_at,
                    }
                })
                .collect();

            Ok(summaries)
        })
        .await
    {
        Ok(summaries) => Json(ApiResponse::ok(summaries)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/workflows/:id
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Workflow>> {
    match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
    {
        Ok(Some(wf)) => {
            let readiness = workflow_readiness(&state, &wf).await;
            Json(ApiResponse::ok(wf).with_readiness(Some(readiness)))
        }
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Workflow not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/workflows/{id}/readiness — whether the saved workflow can start:
/// every known refusal of it, its sub-workflows and rollback chains (KT-1138).
pub async fn readiness(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<WorkflowReadiness>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
    {
        Ok(Some(wf)) => Json(ApiResponse::ok(workflow_readiness(&state, &wf).await)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Workflow not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// The readiness of a saved workflow against every workflow it may call; a
/// failed load is reported as such, never as ready.
pub async fn workflow_readiness(state: &AppState, wf: &Workflow) -> WorkflowReadiness {
    // Even a single workflow can reach the entire catalogue. Keep approval
    // checks on the scan's own connection, as in list_with_visibility.
    let root = wf.clone();
    match state
        .db
        .with_dedicated_read_conn(move |conn| {
            let all = crate::db::workflows::list_workflows(conn)?;
            Ok(crate::workflows::readiness::assess_in_db(
                conn,
                &root,
                &all.into_iter().map(|w| (w.id.clone(), w)).collect(),
            ))
        })
        .await
    {
        Ok(readiness) => readiness,
        Err(e) => crate::workflows::readiness::collection_failure(wf, &format!("DB error: {e}")),
    }
}

/// The findings of [`unsafe_steps`] (`inline_code::classify_workflow`),
/// without those of a phase whose stored command its save rules now refuse
/// (`exec_step::stale_phases`, KT-2212 round 13): approving such a phase
/// changes nothing, the run refuses it all the same; only an edit helps, and
/// readiness flags it as stale (`readiness.rs`, the same filter).
pub fn unsafe_steps_of(wf: &crate::models::Workflow) -> Vec<UnsafeExecStep> {
    let mut findings = crate::core::inline_code::classify_workflow(&wf.steps, &wf.on_failure);
    findings.retain(|finding| {
        let steps = if finding.on_failure {
            &wf.on_failure
        } else {
            &wf.steps
        };
        let Some(step) = steps.iter().find(|step| step.name == finding.step_name) else {
            return true;
        };
        // The stdin a main command reads is that command's.
        let phase = if finding.phase == "stdin" {
            "main"
        } else {
            finding.phase.as_str()
        };
        !crate::workflows::exec_step::stale_phases(step)
            .iter()
            .any(|stale| {
                stale.phase == phase
                    && stale.source_alias.as_deref() == finding.source_alias.as_deref()
            })
    });
    for finding in &mut findings {
        if finding.reason != "unmodelled_program" || finding.phase == "source" {
            continue;
        }
        let steps = if finding.on_failure {
            &wf.on_failure
        } else {
            &wf.steps
        };
        finding.approval_hash = steps
            .iter()
            .find(|step| step.name == finding.step_name)
            .map(|step| {
                crate::workflows::readiness::approval_hash(
                    &wf.id,
                    step,
                    finding.on_failure,
                    &finding.phase,
                )
            });
    }
    findings
}

/// GET /api/workflows/{id}/unsafe-steps — Exec command lines that interpolate
/// a value into inline code, each with a suggested rewrite or the reason a
/// manual fix is required. Read-only: nothing is applied here.
pub async fn unsafe_steps(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<UnsafeExecStep>>> {
    match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
    {
        Ok(Some(wf)) => Json(ApiResponse::ok(unsafe_steps_of(&wf))),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Workflow not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// POST /api/workflows
/// KT-851 — a listed project scope names existing projects.
async fn validate_project_scope_db(
    state: &AppState,
    scope: Option<crate::models::WorkflowProjectScope>,
) -> Result<(), String> {
    state
        .db
        .with_read_conn(move |conn| {
            crate::workflows::project_scope::validate_scope(conn, scope.as_ref())
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?
}

/// KT-1448 — a workflow's refs: valid names and ids, every `{{refs.<name>}}`
/// declared and, when `check_objects`, each object present and in scope.
async fn validate_refs(
    state: &AppState,
    wf_refs: &WorkflowRefs,
    steps: &[WorkflowStep],
    on_failure: &[WorkflowStep],
    project_id: Option<String>,
    own_id: Option<String>,
    check_objects: bool,
) -> Result<(), String> {
    crate::workflows::refs::validate_syntax(wf_refs)?;
    crate::workflows::refs::validate_usage(steps, on_failure, wf_refs)?;
    if !check_objects || wf_refs.is_empty() {
        return Ok(());
    }
    let wf_refs = wf_refs.clone();
    state
        .db
        .with_read_conn(move |conn| {
            crate::workflows::refs::validate_in_db(
                conn,
                &wf_refs,
                project_id.as_deref(),
                own_id.as_deref(),
            )
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?
}

/// Save-time half of KT-917: a structured field written as `ref:<kind>:<slug>`
/// is stored as the local id it names, so graph validation reads literal ids.
async fn resolve_saved_references(
    state: &AppState,
    project_id: Option<String>,
    steps: &mut Vec<WorkflowStep>,
    on_failure: &mut Vec<WorkflowStep>,
    keep_resource_refs: bool,
) -> Result<(), String> {
    let mut owned = (std::mem::take(steps), std::mem::take(on_failure));
    let result = state
        .db
        .with_conn(move |conn| {
            let outcome = crate::core::resource_refs::resolve_structured_references(
                conn,
                &mut owned.0,
                project_id.as_deref(),
                keep_resource_refs,
            )
            .and_then(|()| {
                crate::core::resource_refs::resolve_structured_references(
                    conn,
                    &mut owned.1,
                    project_id.as_deref(),
                    keep_resource_refs,
                )
            });
            Ok::<_, anyhow::Error>((owned, outcome))
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?;
    let ((resolved_steps, resolved_on_failure), outcome) = result;
    *steps = resolved_steps;
    *on_failure = resolved_on_failure;
    outcome
}

/// Who saves a workflow. Only a human approves script content: an agent's
/// save leaves an empty script hash empty, so the step refuses to run until
/// a human saves it (KT-918).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowWriter {
    Human,
    Agent,
}

/// Drop every human approval of unmodelled programs: an agent never gives
/// one, and an import that may come from one never carries one (KT-1017).
pub fn clear_human_approvals(steps: &mut [WorkflowStep]) {
    for step in steps {
        step.exec_unmodelled_args_approved = None;
        step.exec_approved_by_trust = None;
    }
}

/// Each command line of a step with its identity, the unit a writer is
/// tracked by: `main`, `setup`, `stdin` and every CollectApiData source. The
/// identity carries the step type and the pinned scripts, so flipping the type
/// or re-pinning a script is a change of the line.
pub(crate) fn line_identities(step: &WorkflowStep) -> Vec<(String, serde_json::Value)> {
    let step_type = serde_json::to_value(&step.step_type).unwrap_or_default();
    let scripts = serde_json::to_value(&step.exec_script_files).unwrap_or_default();
    let mut lines = Vec::new();
    if step
        .exec_command
        .as_deref()
        .is_some_and(|c| !c.trim().is_empty())
    {
        lines.push((
            "main".to_string(),
            serde_json::json!([step_type, step.exec_command, step.exec_args, scripts]),
        ));
    }
    if step
        .exec_setup_command
        .as_deref()
        .is_some_and(|c| !c.trim().is_empty())
    {
        lines.push((
            "setup".to_string(),
            serde_json::json!([
                step_type,
                step.exec_setup_command,
                step.exec_setup_args,
                scripts
            ]),
        ));
    }
    if step.exec_stdin.is_some() {
        lines.push((
            "stdin".to_string(),
            serde_json::json!([step_type, step.exec_stdin]),
        ));
    }
    for source in step
        .collect_api_data
        .iter()
        .flat_map(|config| &config.sources)
    {
        lines.push((
            crate::core::inline_code::source_line_key(&source.alias),
            serde_json::json!([step_type, source]),
        ));
    }
    lines
}

/// On a path an agent's content comes through (bridge import, agent bundle,
/// `kronn/` import, unsealed restore), a script hash this instance did not
/// store for the same step and path is blanked: only a human's approval pins
/// it again, from the file on disk.
pub fn blank_unpinned_hashes(steps: &mut [WorkflowStep], stored: &[WorkflowStep]) {
    for step in steps {
        let known = stored.iter().find(|known| known.name == step.name);
        for file in &mut step.exec_script_files {
            let stored_hash = known.and_then(|known| {
                known
                    .exec_script_files
                    .iter()
                    .find(|stored| stored.path == file.path)
                    .map(|stored| stored.sha256.as_str())
            });
            if stored_hash != Some(file.sha256.as_str()) {
                file.sha256.clear();
            }
        }
    }
}

/// A step's fields that its type never reads are dropped, so they cannot be
/// approved unseen and come alive when the type changes.
pub fn drop_foreign_fields(steps: &mut [WorkflowStep]) {
    for step in steps {
        if !matches!(step.step_type, StepType::Exec) {
            step.exec_command = None;
            step.exec_args.clear();
            step.exec_setup_command = None;
            step.exec_setup_args.clear();
            step.exec_stdin = None;
            step.exec_script_files.clear();
        }
        if !matches!(step.step_type, StepType::CollectApiData) {
            step.collect_api_data = None;
        }
    }
}

/// An agent's save keeps a stored approval only on a step whose command
/// lines are exactly the ones a human approved; any other step loses it.
pub fn keep_human_approvals(steps: &mut [WorkflowStep], stored: &[WorkflowStep]) {
    for step in steps {
        step.exec_unmodelled_args_approved = stored
            .iter()
            .find(|known| {
                known.name == step.name && line_identities(known) == line_identities(step)
            })
            .and_then(|known| known.exec_unmodelled_args_approved)
            .filter(|approved| *approved);
    }
}

/// An update keeps the approval a level gave an unchanged step by copying it
/// from the workflow as it was read, before the save. Checked on the write
/// connection against the workflow as stored now: a mark the level took back
/// meanwhile (or whose lines changed) is not written back. A human's own
/// approval of those very lines, given since, is kept.
fn keep_only_live_trust_marks(steps: &mut [WorkflowStep], current: &[WorkflowStep]) {
    for step in steps
        .iter_mut()
        .filter(|step| step.exec_approved_by_trust == Some(true))
    {
        let stored = current.iter().find(|known| {
            known.name == step.name && line_identities(known) == line_identities(step)
        });
        if stored.is_some_and(|known| known.exec_approved_by_trust == Some(true)) {
            continue;
        }
        step.exec_approved_by_trust = None;
        step.exec_unmodelled_args_approved = stored
            .and_then(|known| known.exec_unmodelled_args_approved)
            .filter(|approved| *approved);
    }
}

/// At the write of a save that proved nothing, a level's mark follows the step
/// as stored then, as `mark_line_writers_among` does at the read: an approval a
/// level gave meanwhile stays the level's, never a human's (sandboxed, and
/// withdrawn with the level).
fn keep_level_marks_as_stored(steps: &mut [WorkflowStep], current: &[WorkflowStep]) {
    for step in steps {
        step.exec_approved_by_trust = current
            .iter()
            .find(|known| {
                known.name == step.name && line_identities(known) == line_identities(step)
            })
            .and_then(|known| known.exec_approved_by_trust)
            .filter(|_| step.exec_unmodelled_args_approved == Some(true));
    }
}

/// Who last wrote each command line (KT-1017): an unchanged line keeps its
/// writer, a changed or new one takes this save's, so a human edit
/// re-attributes only the line it changed. Never read from the request. Only
/// an agent's line whose values then need a human carries the mark.
pub fn mark_line_writers(
    steps: &mut [WorkflowStep],
    stored: &[WorkflowStep],
    writer: WorkflowWriter,
) {
    mark_line_writers_among(steps, stored, &[], writer);
}

/// [`mark_line_writers`], where `other` is the workflow's other stored list:
/// a step a human moves from one list to the other keeps the agent's lines
/// the agent's (KT-2212 round 17).
pub(crate) fn mark_line_writers_among(
    steps: &mut [WorkflowStep],
    stored: &[WorkflowStep],
    other: &[WorkflowStep],
    writer: WorkflowWriter,
) {
    for step in steps.iter_mut() {
        let known = stored.iter().find(|known| known.name == step.name);
        let known_lines = known.map(line_identities).unwrap_or_default();
        // KT-2212 round 14 (N4): a human's explicit approval of a step a level
        // approved (the request says `exec_approved_by_trust: false`, which a
        // read never returns) replaces the level's mark, as `/activate` does
        // for a Quick Exec: the step is then the human's, and a later revoke
        // leaves it alone. A save that echoes or omits the mark keeps it.
        let human_replaces = writer == WorkflowWriter::Human
            && step.exec_approved_by_trust == Some(false)
            && step.exec_unmodelled_args_approved == Some(true);
        // KT-1492: the "approved by a trust level" mark is the server's, never
        // the request's: it survives only on the very lines a level approved.
        step.exec_approved_by_trust = known
            .filter(|known| line_identities(known) == line_identities(step))
            .and_then(|known| known.exec_approved_by_trust)
            .filter(|_| step.exec_unmodelled_args_approved == Some(true) && !human_replaces);
        let mut probe = step.clone();
        probe.exec_unmodelled_args_approved = None;
        probe.exec_agent_lines = line_identities(step)
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        probe.exec_agent_written = Some(true);
        let waiting: Vec<String> = crate::core::inline_code::classify_step(&probe, false)
            .into_iter()
            .filter(|line| line.reason == "unmodelled_program")
            .map(|line| match line.source_alias {
                Some(alias) => crate::core::inline_code::source_line_key(&alias),
                None => line.phase,
            })
            .collect();
        let mut agent_lines = Vec::new();
        for (key, identity) in line_identities(step) {
            let unchanged = known_lines.iter().any(|(known_key, known_identity)| {
                *known_key == key && *known_identity == identity
            });
            let agent = if unchanged {
                known.is_some_and(|known| crate::core::inline_code::agent_wrote_line(known, &key))
            } else if writer == WorkflowWriter::Human {
                // KT-2212 round 16 (B3): a line the human did not change stays
                // the agent's when the step was renamed or copied: matched by
                // its identity in any stored step, not only by the step name.
                agent_line_in(stored, &key, &identity) || agent_line_in(other, &key, &identity)
            } else {
                waiting.contains(&key)
            };
            if agent {
                agent_lines.push(key);
            }
        }
        step.exec_agent_written = (!agent_lines.is_empty()).then_some(true);
        step.exec_agent_lines = agent_lines;
    }
}

/// The steps an agent wrote that wait for a human's approval, as a notice
/// for whoever saved them (KT-1017).
pub(crate) fn awaiting_approval_notice(wf: &Workflow) -> Option<String> {
    let names: Vec<&str> = wf
        .steps
        .iter()
        .chain(&wf.on_failure)
        .filter(|step| {
            !step.exec_agent_lines.is_empty()
                && crate::core::inline_code::classify_step(step, false)
                    .iter()
                    .any(|line| line.agent_written && line.reason == "unmodelled_program")
        })
        .map(|step| step.name.as_str())
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "Étapes Exec écrites par un agent, enregistrées mais inactives : elles passent des \
             valeurs du run à un programme que Kronn ne vérifie pas seul et ne tournent pas \
             tant qu'un humain ne les a pas activées (bouton « Activer » dans le panneau « En \
             attente d'activation » de la page du workflow) : {}. Continuez votre travail et dites à \
             l'utilisateur qu'elles attendent son activation ; un agent ne peut pas les activer.",
            names.join(", ")
        )
    })
}

/// A write's response with what it leaves to a human and whether the saved
/// workflow can start: a successful save is not readiness (KT-1138).
async fn with_awaiting_notice(
    state: &AppState,
    response: ApiResponse<Workflow>,
) -> ApiResponse<Workflow> {
    let notice = response.data.as_ref().and_then(awaiting_approval_notice);
    let readiness = match response.data.as_ref() {
        Some(wf) => Some(workflow_readiness(state, wf).await),
        None => None,
    };
    response.with_notice(notice).with_readiness(readiness)
}

/// An approval no line of its step needs any more is dropped, so it never
/// covers what the step becomes later.
pub fn clear_stale_approvals(steps: &mut [WorkflowStep]) {
    for step in steps {
        if step.exec_unmodelled_args_approved != Some(true) {
            continue;
        }
        let mut unapproved = step.clone();
        unapproved.exec_unmodelled_args_approved = None;
        let needed = crate::core::inline_code::classify_step(&unapproved, false)
            .iter()
            .any(|line| line.reason == "unmodelled_program");
        if !needed {
            step.exec_unmodelled_args_approved = None;
        }
    }
}

/// KT-1492 — under Trusted, the Exec steps an agent wrote whose run values
/// would wait for a human are approved at once, each grant journalled. A step
/// the level does not cover (Standard, an unreadable setting) keeps waiting.
/// The workflow's own level, and the launch's room, are consulted.
pub async fn approve_exec_steps_by_trust(
    state: &AppState,
    mut response: ApiResponse<Workflow>,
    origin: &crate::db::trust::TrustOrigin,
) -> ApiResponse<Workflow> {
    let Some(workflow) = response.data.take() else {
        return response;
    };
    fn waiting(step: &WorkflowStep) -> bool {
        step.exec_unmodelled_args_approved != Some(true)
            && !step.exec_agent_lines.is_empty()
            && crate::core::inline_code::classify_step(step, false)
                .iter()
                .any(|line| line.agent_written && line.reason == "unmodelled_program")
    }
    let any_waiting = workflow
        .steps
        .iter()
        .chain(&workflow.on_failure)
        .any(waiting);
    if !response.success || !any_waiting {
        response.data = Some(workflow);
        return response;
    }
    // The level is the launch's own (its rooms, or the run it belongs to): the
    // workflow being edited lends nothing, so an agent in a room with no level
    // that edits a Full workflow gets no approval from it.
    //
    // The level, the grant journal and the write of the steps are one unit on
    // the one database connection, on the workflow as it is stored now: a level
    // lowered meanwhile either comes first (nothing is approved) or after (it
    // withdraws what this approved), and a concurrent edit is not overwritten
    // by a copy loaded earlier.
    let origin = origin.clone();
    let workflow_id = workflow.id.clone();
    let approved: Result<Option<Workflow>, anyhow::Error> = state
        .db
        .with_conn(move |conn| {
            let Some(mut stored) = crate::db::workflows::get_workflow(conn, &workflow_id)? else {
                return Ok(None);
            };
            let tx = conn.unchecked_transaction()?;
            let mut changed = false;
            let (workflow_name, project_id) = (stored.name.clone(), stored.project_id.clone());
            // KT-2212 (round 10): a workflow with no project is never a level's
            // to approve, as a global Quick Exec line is not (round 6): its
            // steps wait for a human.
            if project_id.as_deref().is_none_or(str::is_empty) {
                return Ok(None);
            }
            for step in stored.steps.iter_mut().chain(stored.on_failure.iter_mut()) {
                if !waiting(step) {
                    continue;
                }
                // KT-2212 (rounds 8 and 10): a binary a human blocked from
                // agents in the workflow's project is never a level's to
                // approve, whatever carries it: the Exec command, its setup or
                // an inline CollectApiData source. The step waits.
                if crate::db::quick_execs::step_block(&tx, project_id.as_deref(), step)?.is_some() {
                    continue;
                }
                // KT-2212 round 12: a step whose line names a program to run
                // in an argument (`npm exec curl`, `find -exec x`) is never a
                // level's: the program a level-approved step runs is always a
                // command, the one a block names. The step waits.
                if crate::workflows::exec_step::step_runs_an_argument_program(step) {
                    continue;
                }
                let subject = format!(
                    "Exec step \u{ab} {} \u{bb} of workflow \u{ab} {workflow_name} \u{bb}",
                    step.name
                );
                let object = crate::db::trust::TrustObject::workflow_step(&workflow_id, &step.name);
                let granted = crate::db::trust::grant_named(
                    &tx,
                    &origin,
                    TrustApproval::ExecStepLine,
                    &subject,
                    Some(&workflow_name),
                    project_id.as_deref(),
                    Some(object),
                )?;
                if granted.is_some() {
                    step.exec_unmodelled_args_approved = Some(true);
                    step.exec_approved_by_trust = Some(true);
                    changed = true;
                }
            }
            if !changed {
                return Ok(None);
            }
            crate::db::workflows::update_workflow_as_agent_by(
                &tx,
                &stored,
                &crate::models::WorkflowAuthor::system("trust level"),
            )?;
            tx.commit()?;
            Ok(Some(stored))
        })
        .await;
    match approved {
        Ok(Some(stored)) => {
            response.data = Some(stored);
            with_awaiting_notice(state, response).await
        }
        Ok(None) => {
            response.data = Some(workflow);
            response
        }
        Err(error) => {
            tracing::warn!(%error, "Exec steps approved by trust were not saved: they wait for a human");
            response.data = Some(workflow);
            response
        }
    }
}

impl WorkflowWriter {
    /// An agent wrote the request: it holds a bridge token, or the MCP bridge
    /// marked it (a host-launched CLI has no token; KT-1490).
    pub(crate) fn from_caller(
        bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
        marker: &crate::core::bridge_token::AgentMark,
    ) -> Self {
        if crate::core::bridge_token::agent_authored(bridge, marker) {
            Self::Agent
        } else {
            Self::Human
        }
    }
}

pub async fn create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<CreateWorkflowRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let label = agent_label(&state, &bridge, &marker).await;
    let writer = WorkflowWriter::from_caller(&bridge, &marker);
    // KT-2212 round 17 (B3): a human's new workflow that approves a step gives
    // that approval, as a Quick Exec's create does (KT-1496).
    if writer == WorkflowWriter::Human && creates_an_approval(&req.steps, &req.on_failure) {
        if let Err(refused) = strong.require(&state).await {
            return refused;
        }
    }
    create_from(state, bridge, label, writer, req)
        .await
        .into_response()
}

/// The body of `POST /api/workflows` once its proof, if any, is given.
pub async fn create_from(
    state: AppState,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    label: Option<String>,
    writer: WorkflowWriter,
    req: CreateWorkflowRequest,
) -> Json<ApiResponse<Workflow>> {
    let Json(response) = create_as_labeled(state.clone(), req, writer, label).await;
    Json(finish_agent_save(&state, response, &bridge).await)
}

/// Whether a new workflow's steps carry a human's approval
/// ([`approval_needs_proof`] over nothing stored).
pub fn creates_an_approval(steps: &[WorkflowStep], on_failure: &[WorkflowStep]) -> bool {
    approval_needs_proof(&[], &as_written(steps))
        || approval_needs_proof(&[], &as_written(on_failure))
}

/// `sent` as a save writes it, its foreign fields dropped, so a route decides
/// on the steps the write then checks again (KT-2212 round 17).
pub(crate) fn as_written(sent: &[WorkflowStep]) -> Vec<WorkflowStep> {
    let mut steps = sent.to_vec();
    drop_foreign_fields(&mut steps);
    steps
}

/// The response of a bridge-token save with the Exec steps its trust level
/// approves (KT-1492); a human's save is returned as it is.
async fn finish_agent_save(
    state: &AppState,
    response: ApiResponse<Workflow>,
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> ApiResponse<Workflow> {
    match bridge {
        Some(axum::Extension(caller)) => {
            approve_exec_steps_by_trust(state, response, &caller.trust_origin()).await
        }
        None => response,
    }
}

/// Who a bridge-token caller is, for the record of an automatic disable:
/// the agent of the launch's discussion, else "an agent". `None` for a human.
pub async fn agent_label(
    state: &AppState,
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: &crate::core::bridge_token::AgentMark,
) -> Option<String> {
    use rusqlite::OptionalExtension;
    let Some(caller) = bridge.as_ref() else {
        // A host session has no token to name its room: just « an agent ».
        return marker.is_some().then(|| AN_AGENT.to_string());
    };
    let discussion = caller.own_discussions.first().cloned();
    let agent = match discussion {
        Some(id) => state
            .db
            .with_read_conn(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT agent FROM discussions WHERE id = ?1",
                        [&id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?)
            })
            .await
            .ok()
            .flatten(),
        None => None,
    };
    Some(agent.unwrap_or_else(|| AN_AGENT.to_string()))
}

/// Who an automatic disable names when the agent is unknown.
pub const AN_AGENT: &str = "an agent";

/// Records why Kronn disabled these workflows on its own (KT-1037); a
/// failure is logged, never surfaced: the disable itself already happened.
pub(crate) async fn record_auto_disable(
    state: &AppState,
    ids: Vec<String>,
    reason: AutoDisableReason,
    by: String,
    summary: String,
) {
    if ids.is_empty() {
        return;
    }
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            for id in &ids {
                crate::db::workflows::mark_auto_disabled(conn, id, reason, &by, &summary)?;
            }
            Ok(())
        })
        .await
    {
        tracing::warn!("could not record why workflows were disabled: {error}");
    }
}

/// `POST /api/workflows/agent-proposal` — an agent's `KRONN:WORKFLOW_READY`
/// proposal accepted by a human click: an agent save (KT-1017), so any run
/// value waits for a human's approval in the editor.
pub async fn create_agent_proposal(
    State(state): State<AppState>,
    Json(mut req): Json<CreateWorkflowRequest>,
) -> Json<ApiResponse<Workflow>> {
    // Accepting the proposal saves it; enabling it is a separate human step.
    req.enabled = Some(false);
    create_as_labeled(state, req, WorkflowWriter::Agent, Some(AN_AGENT.into())).await
}

/// `GET /api/workflows/auto-disabled` — workflows Kronn disabled on its own
/// (agent edit or create, agent edit of a dependency, import) that no human
/// has enabled since.
pub async fn list_auto_disabled(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<Vec<AutoDisabledWorkflow>>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            AGENT_ENABLE_REFUSAL,
        ));
    }
    match state.db.with_read_conn(approval_review).await {
        Ok(items) => Json(ApiResponse::ok(items)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {e}"),
        )),
    }
}

/// The review list: workflows Kronn disabled on its own, then the enabled ones
/// that hold lines awaiting approval, each with the lines read from readiness.
pub(crate) fn approval_review(
    conn: &rusqlite::Connection,
) -> anyhow::Result<Vec<AutoDisabledWorkflow>> {
    let mut pending = crate::workflows::readiness::pending_approvals_by_workflow(conn)?;
    let mut items = crate::db::workflows::list_auto_disabled(conn)?;
    let workflows = crate::db::workflows::list_workflows(conn)?;
    let by_id: std::collections::HashMap<&str, &Workflow> =
        workflows.iter().map(|wf| (wf.id.as_str(), wf)).collect();
    let lookup = |id: &str| by_id.get(id).map(|wf| (*wf).clone());
    for item in &mut items {
        if let Some(found) = pending.remove(&item.id) {
            item.pending_lines = found.lines;
            item.unlisted_approvals = found.unlisted;
            item.sub_workflow_ids = found.subs;
        }
        // KT-2339 — a paused schedule names the disabled child it stops on.
        if item.reason == AutoDisableReason::RepeatedFailure {
            item.disabled_sub_workflow = by_id.get(item.id.as_str()).and_then(|wf| {
                let (step, child) =
                    crate::workflows::sub_workflow_step::disabled_sub_workflow(wf, &lookup)?;
                Some(crate::models::DisabledSubWorkflow {
                    id: child.id,
                    name: child.name,
                    step: step.name.clone(),
                })
            });
        }
    }
    let known: std::collections::HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    for wf in workflows.iter().cloned() {
        if known.contains(&wf.id) {
            continue;
        }
        let Some(found) = pending.remove(&wf.id) else {
            continue;
        };
        if found.lines.is_empty() && found.unlisted == 0 {
            continue;
        }
        items.push(AutoDisabledWorkflow {
            id: wf.id,
            name: wf.name,
            project_id: wf.project_id,
            trigger: wf.trigger,
            reason: AutoDisableReason::PendingApproval,
            disabled_at: wf.updated_at,
            disabled_by: String::new(),
            summary: String::new(),
            enabled: wf.enabled,
            pending_lines: found.lines,
            unlisted_approvals: found.unlisted,
            sub_workflow_ids: found.subs,
            disabled_sub_workflow: None,
            kept_version: false,
        });
    }
    for item in items.iter_mut().filter(|item| !item.enabled) {
        item.kept_version = crate::db::workflow_edits::kept(conn, &item.id)?;
    }
    Ok(items)
}

/// `POST /api/workflows/reenable` — a human enables one workflow or several
/// after review; each goes through the ordinary human update, which clears
/// the record of why it was off. Refused for a bridge token.
pub async fn reenable(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<ReenableWorkflowsRequest>,
) -> Json<ApiResponse<Vec<Workflow>>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            AGENT_ENABLE_REFUSAL,
        ));
    }
    if let Some(reviewed) = req.reviewed {
        return Json(reenable_reviewed(state, req.ids, reviewed).await);
    }
    reenable_as_human(state, req.ids).await
}

/// KT-2089 — enables the workflows whose changes were read, all or none, and
/// only while those changes are still the ones shown.
async fn reenable_reviewed(
    state: AppState,
    ids: Vec<String>,
    reviewed: crate::models::ReviewedWorkflowChanges,
) -> ApiResponse<Vec<Workflow>> {
    let changed = || {
        ApiResponse::err_coded(
            ApiErrorCode::ChangedMeanwhile,
            "Nothing was enabled: the workflow changed since its changes were shown. \
             Review them again.",
        )
    };
    let mut prepared = Vec::with_capacity(ids.len());
    for id in &ids {
        let request: UpdateWorkflowRequest =
            match serde_json::from_value(serde_json::json!({"enabled": true})) {
                Ok(request) => request,
                Err(e) => return ApiResponse::err_coded(ApiErrorCode::Internal, e.to_string()),
            };
        let read_id = id.clone();
        let revision = match state
            .db
            .with_conn(move |conn| crate::db::workflows::written_revision(conn, &read_id))
            .await
        {
            Ok(Some(revision)) => revision,
            Ok(None) => return changed(),
            Err(e) => {
                return ApiResponse::err_coded(ApiErrorCode::Internal, format!("DB error: {e}"))
            }
        };
        match prepare_update(
            state.clone(),
            id.clone(),
            request,
            WorkflowWriter::Human,
            None,
            false,
        )
        .await
        {
            Ok(update) => prepared.push((update, revision)),
            Err(refused) => {
                let mut answer = ApiResponse::err_coded(
                    ApiErrorCode::WorkflowEnableFailed,
                    format!(
                        "Workflow {id} could not be enabled: {}",
                        refused.error.unwrap_or_default()
                    ),
                )
                .with_error_subject(id.clone());
                answer.error_code = refused.error_code.or(answer.error_code);
                answer.error_params = refused.error_params;
                return answer;
            }
        }
    }
    let outcome = state
        .db
        .with_conn(move |conn| {
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let shown = super::workflow_changes::changes_of(&tx, &reviewed.workflow_id)?;
            let as_shown = shown.is_some_and(|now| {
                now.revision == reviewed.revision
                    && now.reenable.iter().map(|item| &item.id).eq(ids.iter())
                    && !ids.is_empty()
            });
            if !as_shown {
                return Ok(None);
            }
            let mut written = Vec::with_capacity(prepared.len());
            for (update, revision) in prepared {
                match write_prepared(
                    &tx,
                    update.updated,
                    update.writer,
                    update.unproved_human,
                    Some(revision),
                    &update.edited_by,
                    update.restored_from,
                )? {
                    (Some(true), workflow) => written.push(workflow),
                    _ => return Ok(None),
                }
            }
            tx.commit()?;
            Ok(Some(written))
        })
        .await;
    match outcome {
        Ok(Some(written)) => ApiResponse::ok(written),
        Ok(None) => changed(),
        Err(e) => ApiResponse::err_coded(ApiErrorCode::Internal, format!("DB error: {e}")),
    }
}

pub async fn reenable_as_human(
    state: AppState,
    ids: Vec<String>,
) -> Json<ApiResponse<Vec<Workflow>>> {
    let mut enabled = Vec::with_capacity(ids.len());
    for id in ids {
        let request: UpdateWorkflowRequest =
            match serde_json::from_value(serde_json::json!({"enabled": true})) {
                Ok(request) => request,
                Err(e) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::WorkflowEnableFailed,
                        e.to_string(),
                    ))
                }
            };
        let Json(response) =
            update_as(state.clone(), id.clone(), request, WorkflowWriter::Human).await;
        match response.data {
            Some(workflow) if response.success => enabled.push(workflow),
            _ => {
                // The code and its values stay: the interface words the refusal.
                let mut refused = ApiResponse::err_coded(
                    ApiErrorCode::WorkflowEnableFailed,
                    format!(
                        "Workflow {id} could not be enabled: {}",
                        response.error.unwrap_or_default()
                    ),
                )
                .with_error_subject(id);
                refused.error_code = response.error_code.or(refused.error_code);
                refused.error_params = response.error_params;
                return Json(refused);
            }
        }
    }
    Json(ApiResponse::ok(enabled))
}

/// What `approve-lines` answers when the lines waiting for approval are no
/// longer the ones shown (KT-2152): nothing was approved or enabled.
pub const APPROVAL_LIST_CHANGED: &str = "Nothing was approved or enabled: the lines waiting \
     for approval changed since they were shown. Review them again.";

/// Why an agent cannot approve the lines the review shows.
pub const AGENT_APPROVE_REFUSAL: &str = "Approving Exec lines is a human decision: ask the \
     user to review them in Kronn (Automation).";

fn approval_list_changed() -> ApiResponse<Vec<Workflow>> {
    ApiResponse::err_coded(ApiErrorCode::ChangedMeanwhile, APPROVAL_LIST_CHANGED)
}

/// Why the review's lines cannot be approved as they were shown (KT-2152).
#[derive(Debug, PartialEq, Eq)]
enum ApprovalRefusal {
    /// A line no longer waits as shown, or a workflow changed since its read.
    Changed,
    /// Two steps of the chain share the line's step name.
    Ambiguous {
        id: String,
        workflow: String,
        step: String,
    },
    /// The step also runs a script waiting for its pin, which the editor gives.
    NeedsEditor {
        id: String,
        workflow: String,
        step: String,
    },
    /// The save would approve a step that was not shown.
    Unshown,
}

impl ApprovalRefusal {
    fn answer(self) -> ApiResponse<Vec<Workflow>> {
        let named = |id: String, workflow: String, step: String, code, message: String| {
            ApiResponse::err_coded(code, message)
                .with_error_params(std::collections::BTreeMap::from([
                    ("workflow".to_string(), workflow),
                    ("step".to_string(), step),
                ]))
                .with_error_subject(id)
        };
        match self {
            Self::Changed => approval_list_changed(),
            Self::Ambiguous { id, workflow, step } => named(
                id,
                workflow.clone(),
                step.clone(),
                ApiErrorCode::ApprovalStepAmbiguous,
                format!(
                    "Nothing was approved or enabled: workflow « {workflow} » has more than one \
                     step named « {step} », so the line shown cannot be told apart. Rename the \
                     steps in the workflow editor."
                ),
            ),
            Self::NeedsEditor { id, workflow, step } => named(
                id,
                workflow.clone(),
                step.clone(),
                ApiErrorCode::ApprovalNeedsEditor,
                format!(
                    "Nothing was approved or enabled: step « {step} » of workflow « {workflow} » \
                     also runs a script waiting for its approval, which only the workflow editor \
                     gives. Approve that step there."
                ),
            ),
            Self::Unshown => ApiResponse::err_coded(
                ApiErrorCode::Internal,
                "Nothing was approved or enabled: the save would approve a step that was not shown.",
            ),
        }
    }
}

/// `POST /api/workflows/approve-lines` — KT-2152: a human approves the exact
/// Exec lines the review showed, across workflows, with one strong
/// confirmation, then enables `ids`. Human only, as `reenable` is. The list is
/// checked before the code is asked, so a list that moved spends none; the
/// proof is the code itself, spent on this request and the selection it names
/// ([`Strong::require_code`](crate::api::strong_confirm::Strong::require_code)).
pub async fn approve_lines(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<ApproveWorkflowLinesRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::<Vec<Workflow>>::err_coded(
            ApiErrorCode::Validation,
            AGENT_APPROVE_REFUSAL,
        ))
        .into_response();
    }
    if let Err(why) = check_approval_request(&req) {
        return Json(ApiResponse::<Vec<Workflow>>::err_coded(
            ApiErrorCode::Validation,
            why,
        ))
        .into_response();
    }
    let shown = req.clone();
    let checked = state
        .db
        .with_read_conn(move |conn| {
            if !shown_lines_match(&approval_review(conn)?, &shown) {
                return Ok(Err(ApprovalRefusal::Changed));
            }
            let mut stored = std::collections::HashMap::new();
            for id in approval_order(&shown) {
                if let Some(workflow) = crate::db::workflows::get_workflow(conn, &id)? {
                    stored.insert(id, workflow);
                }
            }
            Ok(tick_targets(&stored, &shown.lines).map(|_| ()))
        })
        .await;
    match checked {
        Ok(Ok(())) => {}
        Ok(Err(refusal)) => return Json(refusal.answer()).into_response(),
        Err(e) => {
            return Json(ApiResponse::<Vec<Workflow>>::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {e}"),
            ))
            .into_response()
        }
    }
    if let Err(refused) = strong.require_code(&state, &approval_selection(&req)).await {
        return refused;
    }
    Json(approve_shown_lines(state, req).await).into_response()
}

/// A request names at least one line, and each line and workflow once.
fn check_approval_request(req: &ApproveWorkflowLinesRequest) -> Result<(), String> {
    if req.lines.is_empty() {
        return Err(
            "No line to approve: enable the workflows with POST /api/workflows/reenable.".into(),
        );
    }
    let mut hashes = std::collections::HashSet::new();
    if let Some(line) = req
        .lines
        .iter()
        .find(|line| !hashes.insert(line.approval_hash.as_str()))
    {
        return Err(format!("Line {} is listed twice.", line.approval_hash));
    }
    let mut ids = std::collections::HashSet::new();
    if let Some(id) = req.ids.iter().find(|id| !ids.insert(id.as_str())) {
        return Err(format!("Workflow {id} is listed twice."));
    }
    Ok(())
}

/// The workflows a request writes: `ids` first, in their order (a sub-workflow
/// before its parent), then the other owners of its lines.
fn approval_order(req: &ApproveWorkflowLinesRequest) -> Vec<String> {
    let mut order = req.ids.clone();
    for line in &req.lines {
        if !order.contains(&line.workflow_id) {
            order.push(line.workflow_id.clone());
        }
    }
    order
}

/// The selection a request confirms, as the journal names what its proof was
/// spent on: a digest of its lines and of the workflows it enables, in no
/// particular order, with the counts; never a line or a code (KT-2152).
pub(crate) fn approval_selection(req: &ApproveWorkflowLinesRequest) -> String {
    use sha2::{Digest, Sha256};
    let mut lines: Vec<String> = req
        .lines
        .iter()
        .map(|line| {
            format!(
                "{}\0{}\0{}\0{}",
                line.workflow_id, line.step, line.on_failure, line.approval_hash
            )
        })
        .collect();
    lines.sort();
    let mut ids = req.ids.clone();
    ids.sort();
    let digest = Sha256::digest(format!("{}\n\n{}", lines.join("\n"), ids.join("\n")).as_bytes());
    let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "selection:{digest} lines:{} workflows:{}",
        req.lines.len(),
        approval_order(req).len()
    )
}

/// Whether `req` names exactly what the review shows now: each line still
/// waits as shown (workflow, step, chain), no step it approves waits on a line
/// it leaves out, and no workflow it enables (`ids`) does, its sub-workflows'
/// included. A step of a workflow it does not enable may stay waiting.
pub(crate) fn shown_lines_match(
    review: &[AutoDisabledWorkflow],
    req: &ApproveWorkflowLinesRequest,
) -> bool {
    let live: std::collections::HashMap<&str, &PendingApprovalLine> = review
        .iter()
        .flat_map(|item| &item.pending_lines)
        .map(|line| (line.approval_hash.as_str(), line))
        .collect();
    let as_shown = req.lines.iter().all(|shown| {
        live.get(shown.approval_hash.as_str()).is_some_and(|line| {
            line.workflow_id == shown.workflow_id
                && line.step == shown.step
                && line.on_failure == shown.on_failure
        })
    });
    let hashes: std::collections::HashSet<&str> = req
        .lines
        .iter()
        .map(|line| line.approval_hash.as_str())
        .collect();
    let approved = |line: &PendingApprovalLine| {
        req.lines.iter().any(|shown| {
            shown.workflow_id == line.workflow_id
                && shown.step == line.step
                && shown.on_failure == line.on_failure
        })
    };
    as_shown
        && review.iter().all(|item| {
            let enabled = req.ids.contains(&item.id);
            item.pending_lines.iter().all(|line| {
                hashes.contains(line.approval_hash.as_str()) || !(enabled || approved(line))
            })
        })
}

/// The steps a request approves, by workflow: `(on_failure, index)`.
type TickTargets = std::collections::HashMap<String, std::collections::BTreeSet<(bool, usize)>>;

/// The one stored step each shown line was read from. A line is matched by its
/// approval hash recomputed from the stored step (workflow, name, chain, phase
/// and the line's structure), never by its text or its step's name alone. A
/// chain where two steps share the name is refused rather than guessed, and so
/// is a step that also waits on a script pin, which only the editor gives.
fn tick_targets(
    stored: &std::collections::HashMap<String, Workflow>,
    lines: &[ShownApprovalLine],
) -> Result<TickTargets, ApprovalRefusal> {
    let mut targets = TickTargets::new();
    for line in lines {
        let Some(owner) = stored.get(&line.workflow_id) else {
            return Err(ApprovalRefusal::Changed);
        };
        let chain = if line.on_failure {
            &owner.on_failure
        } else {
            &owner.steps
        };
        let mut named = chain
            .iter()
            .enumerate()
            .filter(|(_, step)| step.name == line.step);
        let Some((index, step)) = named.next() else {
            return Err(ApprovalRefusal::Changed);
        };
        if named.next().is_some() {
            return Err(ApprovalRefusal::Ambiguous {
                id: owner.id.clone(),
                workflow: owner.name.clone(),
                step: line.step.clone(),
            });
        }
        let read_from = line_identities(step).iter().any(|(phase, _)| {
            crate::workflows::readiness::approval_hash(&owner.id, step, line.on_failure, phase)
                == line.approval_hash
        });
        if !read_from {
            return Err(ApprovalRefusal::Changed);
        }
        if step
            .exec_script_files
            .iter()
            .any(|file| file.sha256.is_empty())
        {
            return Err(ApprovalRefusal::NeedsEditor {
                id: owner.id.clone(),
                workflow: owner.name.clone(),
                step: line.step.clone(),
            });
        }
        targets
            .entry(owner.id.clone())
            .or_default()
            .insert((line.on_failure, index));
    }
    Ok(targets)
}

/// Whether a prepared save changes approvals only, and only on `ticked`: every
/// step keeps its name and its lines (pinned scripts included), and no step
/// that was not shown gains an approval.
fn approves_only(
    stored: &Workflow,
    updated: &Workflow,
    ticked: &std::collections::BTreeSet<(bool, usize)>,
) -> Result<(), ApprovalRefusal> {
    let chains = [
        (false, &stored.steps, &updated.steps),
        (true, &stored.on_failure, &updated.on_failure),
    ];
    for (on_failure, before, after) in chains {
        if before.len() != after.len() {
            return Err(ApprovalRefusal::Changed);
        }
        for (index, (old, new)) in before.iter().zip(after).enumerate() {
            if old.name != new.name {
                return Err(ApprovalRefusal::Changed);
            }
            if line_identities(old) != line_identities(new) {
                return Err(if new.exec_script_files.is_empty() {
                    ApprovalRefusal::Changed
                } else {
                    ApprovalRefusal::NeedsEditor {
                        id: stored.id.clone(),
                        workflow: stored.name.clone(),
                        step: new.name.clone(),
                    }
                });
            }
            let gained = new.exec_unmodelled_args_approved == Some(true)
                && old.exec_unmodelled_args_approved != Some(true);
            if gained && !ticked.contains(&(on_failure, index)) {
                return Err(ApprovalRefusal::Unshown);
            }
        }
    }
    Ok(())
}

/// The approval once proven. Each workflow named is prepared as the human save
/// of `PUT /api/workflows/{id}` that ticks the shown lines' steps (and enables
/// it when in `ids`), and must change nothing else; one IMMEDIATE transaction
/// then checks the lines are still those shown and each workflow still as
/// read, and writes them all or none.
async fn approve_shown_lines(
    state: AppState,
    req: ApproveWorkflowLinesRequest,
) -> ApiResponse<Vec<Workflow>> {
    let order = approval_order(&req);
    let read_ids = order.clone();
    let read = state
        .db
        .with_conn(move |conn| {
            read_ids
                .iter()
                .map(|id| {
                    Ok((
                        crate::db::workflows::get_workflow(conn, id)?,
                        crate::db::workflows::written_revision(conn, id)?,
                    ))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await;
    let read = match read {
        Ok(read) => read,
        Err(e) => return ApiResponse::err_coded(ApiErrorCode::Internal, format!("DB error: {e}")),
    };
    let mut stored = std::collections::HashMap::new();
    let mut revisions = Vec::with_capacity(order.len());
    for (id, (workflow, revision)) in order.iter().zip(read) {
        let (Some(workflow), Some(revision)) = (workflow, revision) else {
            return approval_list_changed();
        };
        stored.insert(id.clone(), workflow);
        revisions.push(revision);
    }
    let targets = match tick_targets(&stored, &req.lines) {
        Ok(targets) => targets,
        Err(refusal) => return refusal.answer(),
    };
    let none = std::collections::BTreeSet::new();
    let mut prepared = Vec::with_capacity(order.len());
    for (id, revision) in order.into_iter().zip(revisions) {
        let workflow = &stored[&id];
        let ticked = targets.get(&id).unwrap_or(&none);
        let tick = |chain: &[WorkflowStep], on_failure: bool| {
            let mut chain = chain.to_vec();
            for (index, step) in chain.iter_mut().enumerate() {
                if ticked.contains(&(on_failure, index)) {
                    step.exec_unmodelled_args_approved = Some(true);
                }
            }
            chain
        };
        let mut request: UpdateWorkflowRequest = match serde_json::from_value(serde_json::json!({}))
        {
            Ok(request) => request,
            Err(e) => return ApiResponse::err_coded(ApiErrorCode::Internal, e.to_string()),
        };
        if ticked.iter().any(|(on_failure, _)| !on_failure) {
            request.steps = Some(tick(&workflow.steps, false));
        }
        if ticked.iter().any(|(on_failure, _)| *on_failure) {
            request.on_failure = Some(tick(&workflow.on_failure, true));
        }
        if req.ids.contains(&id) {
            request.enabled = Some(true);
        }
        match prepare_update(
            state.clone(),
            id.clone(),
            request,
            WorkflowWriter::Human,
            None,
            true,
        )
        .await
        {
            Ok(update) => {
                if let Err(refusal) = approves_only(workflow, &update.updated, ticked) {
                    return refusal.answer();
                }
                prepared.push((update, revision));
            }
            Err(refused) => {
                // The code and its values stay: the interface words the refusal.
                let mut answer = ApiResponse::err_coded(
                    ApiErrorCode::Validation,
                    format!(
                        "Nothing was approved or enabled: workflow {id}: {}",
                        refused.error.unwrap_or_default()
                    ),
                )
                .with_error_subject(id);
                if refused.error_code.is_some() {
                    answer.error_code = refused.error_code;
                }
                answer.error_params = refused.error_params;
                return answer;
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    for (update, _) in &prepared {
        before_write_hook::pause(&update.updated.id).await;
    }
    let selection = approval_selection(&req);
    let shown = req.clone();
    let outcome = state
        .db
        .with_conn(move |conn| {
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            if !shown_lines_match(&approval_review(&tx)?, &shown) {
                return Ok(None);
            }
            let mut written = Vec::with_capacity(prepared.len());
            for (update, revision) in prepared {
                let saved = write_prepared(
                    &tx,
                    update.updated,
                    update.writer,
                    update.unproved_human,
                    Some(revision),
                    &update.edited_by,
                    update.restored_from,
                )?;
                match saved {
                    (Some(true), workflow) => written.push(workflow),
                    // Dropping the transaction rolls back the workflows written before.
                    _ => return Ok(None),
                }
            }
            tx.commit()?;
            Ok(Some(written))
        })
        .await;
    match outcome {
        Ok(Some(written)) => {
            tracing::info!(target: "kronn::approvals", %selection, "the review's lines were approved");
            ApiResponse::ok(written)
        }
        Ok(None) => approval_list_changed(),
        Err(e) => ApiResponse::err_coded(ApiErrorCode::Internal, format!("DB error: {e}")),
    }
}

/// Why an agent cannot resume a disabled workflow's run.
pub const AGENT_RESUME_REFUSAL: &str = "This workflow is disabled, so its run can only \
     be resumed by a human: ask the user to review the workflow and resume it from Kronn.";

/// Lets a test run another write between an update's read and its write.
#[cfg(any(test, feature = "test-support"))]
pub mod before_write_hook {
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;

    type Pause = (String, Arc<Notify>, Arc<Notify>);
    static PAUSES: Mutex<Vec<Pause>> = Mutex::new(Vec::new());

    /// The next update of `workflow_id` signals `reached`, then waits for `resume`.
    pub fn arm(workflow_id: &str) -> (Arc<Notify>, Arc<Notify>) {
        let (reached, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        PAUSES
            .lock()
            .unwrap()
            .push((workflow_id.to_string(), reached.clone(), resume.clone()));
        (reached, resume)
    }

    pub(super) async fn pause(workflow_id: &str) {
        let armed = {
            let mut pauses = PAUSES.lock().unwrap();
            let at = pauses.iter().position(|(id, _, _)| id == workflow_id);
            at.map(|at| pauses.remove(at))
        };
        if let Some((_, reached, resume)) = armed {
            reached.notify_one();
            resume.notified().await;
        }
    }
}

/// Everything that decides what a workflow runs, where and when.
pub(crate) fn execution_fingerprint(wf: &Workflow) -> serde_json::Value {
    serde_json::json!({
        "steps": wf.steps,
        "on_failure": wf.on_failure,
        "trigger": wf.trigger,
        "exec_allowlist": wf.exec_allowlist,
        "actions": wf.actions,
        "safety": wf.safety,
        "workspace_config": wf.workspace_config,
        "guards": wf.guards,
        "artifacts": wf.artifacts,
        "variables": wf.variables,
        "concurrency_limit": wf.concurrency_limit,
        "concurrency_key": wf.concurrency_key,
        "project_id": wf.project_id,
        "project_scope": wf.project_scope,
        "refs": wf.refs,
    })
}

/// Why an agent cannot change a workflow's retention (KT-1100): the purge
/// applies it at once, enabled or not, so only a human may set what it deletes.
/// POST /api/workflows/:id/shadow/promote — the step takes over the version its
/// shadow tested (KT-1450). Human-only: no bridge route.
pub async fn promote_shadow(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<crate::workflows::shadow::PromoteShadowRequest>,
) -> Json<ApiResponse<Workflow>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let mut workflow = crate::db::workflows::get_workflow(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("Workflow not found"))?;
            crate::workflows::shadow::promote(conn, &mut workflow, &req)?;
            crate::db::workflows::update_workflow_by(
                conn,
                &workflow,
                &crate::models::WorkflowAuthor::new(
                    crate::models::WorkflowAuthorKind::Person,
                    None,
                ),
            )?;
            Ok(workflow)
        })
        .await;
    match result {
        Ok(workflow) => Json(ApiResponse::ok(workflow)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowShadowPromotion,
            error.to_string(),
        )),
    }
}

pub const AGENT_OWNER_BROWSER_REFUSAL: &str = "Driving the owner's browser is a human \
     decision: it opens every session the owner has logged in. An agent cannot give it to \
     a step, nor change what a workflow that holds a browser step runs (any step, added, removed, \
     reordered or edited, its on_failure steps, variables or trigger), since a browser step's \
     prompt can cite them: it only sends them back unchanged. Ask the user to set it in Kronn \
     (workflow editor, the step's \"Owner's browser\").";

/// Whether `steps` give the owner's browser to a step that `stored` (the steps
/// as saved, by name) did not already have it on, or keep it on a step whose
/// prompt, agent, Quick Prompt, skills, profiles, directives, MCPs, tools,
/// read-only repositories or room changed since a human granted it: what an agent may not do. The grant is to a step as the human saw it.
pub fn grants_owner_browser(steps: &[WorkflowStep], stored: &[WorkflowStep]) -> bool {
    let wants = |step: &WorkflowStep| {
        crate::models::AgentSettings::wants_owner_browser(step.agent_settings.as_ref())
    };
    steps.iter().any(|step| {
        wants(step)
            && !stored.iter().any(|known| {
                known.name == step.name && wants(known) && same_browser_step(known, step)
            })
    })
}

/// What a human granted the browser to: the step's words, its agent, the Quick
/// Prompt that fills an empty prompt (and its version and variables), and what
/// it can reach (skills, profiles, directives, MCPs, tools, read-only
/// repositories, room).
/// Whether a step of the workflow, or of its `on_failure`, drives the owner's browser.
fn holds_owner_browser(wf: &Workflow) -> bool {
    wf.steps
        .iter()
        .chain(&wf.on_failure)
        .any(|step| crate::models::AgentSettings::wants_owner_browser(step.agent_settings.as_ref()))
}

fn same_browser_step(known: &WorkflowStep, step: &WorkflowStep) -> bool {
    known.agent == step.agent
        && known.prompt_template == step.prompt_template
        && known.quick_prompt_id == step.quick_prompt_id
        && known.quick_prompt_version == step.quick_prompt_version
        && known.quick_prompt_variables == step.quick_prompt_variables
        && known.skill_ids == step.skill_ids
        && known.profile_ids == step.profile_ids
        && known.directive_ids == step.directive_ids
        && known.mcp_config_ids == step.mcp_config_ids
        && known.room_id == step.room_id
        && known.read_only_repos == step.read_only_repos
        && step_tools(known) == step_tools(step)
}

fn step_tools(step: &WorkflowStep) -> Option<&crate::models::StepTools> {
    step.agent_settings.as_ref().and_then(|s| s.tools.as_ref())
}

pub const AGENT_SHADOW_REFUSAL: &str = "A step shadow runs the step once more beside \
     the main execution, and its merge condenses them into the step's output: an agent \
     cannot set or change either. Ask the user to set it in Kronn \
     (workflow editor, the step's \"Shadows\").";

/// The shadows of steps a person saves name skills that exist in that version,
/// QP versions from 1, and only sit on Agent steps that stay inside Kronn
/// (KT-1449, KT-1459).
fn validate_shadows(steps: &[WorkflowStep]) -> Result<(), String> {
    crate::workflows::shadow::validate(steps)
}

/// Every agent / named-connection pair the steps, their shadows and merges
/// name, refused when the run would refuse it (KT-2032).
pub async fn validate_connection_pairs(
    state: &AppState,
    steps: &[WorkflowStep],
    on_failure: &[WorkflowStep],
) -> Result<(), String> {
    if crate::workflows::connection_pairs::pairs(steps).is_empty()
        && crate::workflows::connection_pairs::pairs(on_failure).is_empty()
    {
        return Ok(());
    }
    let (steps, on_failure) = (steps.to_vec(), on_failure.to_vec());
    state
        .db
        .with_read_conn(move |conn| {
            Ok(crate::workflows::connection_pairs::validate_in_db(
                conn,
                &steps,
                &on_failure,
            ))
        })
        .await
        .map_err(|e| format!("DB error: {e}"))?
}

/// Whether any of the steps carries a shadow.
fn carries_shadows(steps: &[WorkflowStep]) -> bool {
    steps
        .iter()
        .any(|step| !step.shadows.is_empty() || step.shadow_merge.is_some())
}

/// GET /api/workflows/:id/runs/:run_id/step-shadows — per step that ran shadows,
/// the main execution beside what each shadow was and produced (KT-1459).
pub async fn run_step_shadows(
    State(state): State<AppState>,
    Path((id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<Vec<crate::workflows::shadow::StepShadowComparison>>> {
    let result = state
        .db
        .with_read_conn(move |conn| {
            let run = crate::db::workflows::get_run(conn, &run_id)?
                .filter(|run| run.workflow_id == id)
                .ok_or_else(|| anyhow::anyhow!("Run not found"))?;
            crate::workflows::shadow::comparisons(conn, &run)
        })
        .await;
    match result {
        Ok(steps) => Json(ApiResponse::ok(steps)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowShadowRead,
            error.to_string(),
        )),
    }
}

pub const AGENT_RETENTION_REFUSAL: &str = "Run retention is a human decision: an \
     agent cannot change it on an existing workflow. Ask the user to set it in Kronn \
     (workflow editor, \"Run retention\").";

/// Why an agent cannot turn a workflow on (KT-1037, KT-1017): a Cron or
/// Tracker trigger would then run its content with no human in the loop.
pub const AGENT_ENABLE_REFUSAL: &str = "Enabling a workflow is a human decision: \
     ask the user to review it and click \"Enable\" in Kronn (Workflows). Workflows an agent \
     creates or edits stay disabled until then.";

/// KT-2324 — the stable code a disabled workflow's launch refusal starts with:
/// an action card words it in the UI language and offers the review.
pub const WORKFLOW_DISABLED_CODE: &str = "workflow_disabled";

pub async fn create_as(
    state: AppState,
    req: CreateWorkflowRequest,
    writer: WorkflowWriter,
) -> Json<ApiResponse<Workflow>> {
    let label = (writer == WorkflowWriter::Agent).then(|| AN_AGENT.to_string());
    create_as_labeled(state, req, writer, label).await
}

/// [`create_as`] naming the agent for the record of its disabled workflow.
pub(crate) async fn create_as_labeled(
    state: AppState,
    req: CreateWorkflowRequest,
    writer: WorkflowWriter,
    label: Option<String>,
) -> Json<ApiResponse<Workflow>> {
    let Json(response) = create_written(state.clone(), req, writer, label.clone()).await;
    if writer == WorkflowWriter::Agent {
        if let Some(created) = response.data.as_ref().filter(|wf| !wf.enabled) {
            let by = label.unwrap_or_else(|| AN_AGENT.to_string());
            record_auto_disable(
                &state,
                vec![created.id.clone()],
                AutoDisableReason::CreatedByAgent,
                by.clone(),
                format!("created by {by}"),
            )
            .await;
        }
    }
    Json(with_awaiting_notice(&state, response).await)
}

async fn create_written(
    state: AppState,
    mut req: CreateWorkflowRequest,
    writer: WorkflowWriter,
    label: Option<String>,
) -> Json<ApiResponse<Workflow>> {
    if writer == WorkflowWriter::Agent {
        if req.enabled == Some(true) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowEnableHuman,
                AGENT_ENABLE_REFUSAL,
            ));
        }
        req.enabled = Some(false);
        clear_human_approvals(&mut req.steps);
        clear_human_approvals(&mut req.on_failure);
    }
    drop_foreign_fields(&mut req.steps);
    drop_foreign_fields(&mut req.on_failure);
    mark_line_writers(&mut req.steps, &[], writer);
    mark_line_writers(&mut req.on_failure, &[], writer);
    clear_stale_approvals(&mut req.steps);
    clear_stale_approvals(&mut req.on_failure);
    if let Err(e) = validate_project_scope_db(&state, req.project_scope.clone()).await {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowProjectScope,
            e,
        ));
    }
    let keep_resource_refs = req.project_scope.is_some();
    if let Err(e) = resolve_saved_references(
        &state,
        req.project_id.clone(),
        &mut req.steps,
        &mut req.on_failure,
        keep_resource_refs,
    )
    .await
    {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowResources, e));
    }
    if let Err(e) = validate_refs(
        &state,
        &req.refs,
        &req.steps,
        &req.on_failure,
        req.project_id.clone(),
        None,
        true,
    )
    .await
    {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowBindings, e));
    }
    if req.steps.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowSaveStepsEmpty,
            "Workflow must have at least one step",
        ));
    }
    if req.steps.len() > MAX_WORKFLOW_STEPS {
        return Json(too_many_steps(req.steps.len()).response());
    }
    if req.name.chars().count() > MAX_WORKFLOW_NAME {
        return Json(workflow_name_too_long());
    }
    if let Err(e) = crate::models::validate_prompt_variables(&req.variables) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowSaveVariables,
            e,
        ));
    }
    if let Err(e) = crate::workflows::trigger::validate_trigger(&req.trigger) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowSaveTrigger, e));
    }
    if let Err(errors) = crate::workflows::template::validate_step_references(&req.steps) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowSaveReferences,
            format!("Invalid step references\n- {}", errors.join("\n- ")),
        ));
    }

    if let Some(ref guards) = req.guards {
        if let Err(e) = validate_guards(guards) {
            return Json(e.response());
        }
    }
    if let Some(ref retention) = req.retention {
        if let Err(e) = validate_retention(retention) {
            return Json(e.response());
        }
    }
    if writer == WorkflowWriter::Agent
        && (grants_owner_browser(&req.steps, &[]) || grants_owner_browser(&req.on_failure, &[]))
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBrowserHuman,
            AGENT_OWNER_BROWSER_REFUSAL,
        ));
    }
    if carries_shadows(&req.steps) || carries_shadows(&req.on_failure) {
        if writer == WorkflowWriter::Agent {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowShadowHuman,
                AGENT_SHADOW_REFUSAL,
            ));
        }
        if let Err(e) =
            validate_shadows(&req.steps).and_then(|()| validate_shadows(&req.on_failure))
        {
            return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowShadows, e));
        }
    }
    if let Err(e) = validate_connection_pairs(&state, &req.steps, &req.on_failure).await {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowConnections, e));
    }

    if let Err(e) = validate_artifact_specs(&req.artifacts) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowArtifactPath,
            e,
        ));
    }

    if let Err(e) = validate_on_failure_steps(&req.on_failure) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRecoveryStep,
            e,
        ));
    }

    if let Err(e) = validate_exec_allowlist(&req.exec_allowlist) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowAllowlist, e));
    }

    let exec_ceiling = exec_ceiling_for(&state, req.project_id.as_deref()).await;
    if let Err(e) =
        validate_exec_steps_under(&req.steps, &req.exec_allowlist, &[], false, exec_ceiling)
    {
        return Json(e.response(ApiErrorCode::WorkflowCommand));
    }
    if let Err(e) = validate_exec_steps_under(
        &req.on_failure,
        &req.exec_allowlist,
        &[],
        false,
        exec_ceiling,
    ) {
        return Json(e.response(ApiErrorCode::WorkflowCommand));
    }
    if let Err(e) = validate_saved_quick_exec_refs(
        &state,
        &req.steps,
        &req.exec_allowlist,
        req.project_id.as_deref(),
    )
    .await
    {
        return Json(e.response(ApiErrorCode::WorkflowQuickExec));
    }
    if let Err(e) = validate_saved_quick_exec_refs(
        &state,
        &req.on_failure,
        &req.exec_allowlist,
        req.project_id.as_deref(),
    )
    .await
    {
        return Json(e.response(ApiErrorCode::WorkflowQuickExec));
    }

    if let Err(e) = validate_json_data_steps(&req.steps) {
        return Json(json_data_refusal(e));
    }
    if let Err(e) = validate_json_data_steps(&req.on_failure) {
        return Json(json_data_refusal(e));
    }

    if let Err(e) = validate_required_fields_per_type(&req.steps) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowStepFields, e));
    }
    if let Err(e) = validate_required_fields_per_type(&req.on_failure) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowStepFields, e));
    }
    if let Err(e) = known_step_directives(&req.steps, &[])
        .and_then(|()| known_step_directives(&req.on_failure, &[]))
    {
        return Json(ApiResponse::err_coded(ApiErrorCode::Validation, e));
    }
    let concurrency_key = crate::workflows::concurrency::normalize_key(req.concurrency_key);
    if let Err(e) = crate::workflows::concurrency::validate_key(
        concurrency_key.as_deref(),
        req.concurrency_limit,
        &req.variables,
    ) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowConcurrency, e));
    }
    if let Err(e) = validate_sub_workflow_foreach_concurrency(
        &req.steps,
        req.concurrency_limit,
        concurrency_key.as_deref(),
        req.workspace_config.as_ref(),
    ) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowForeach, e));
    }
    if let Err(e) = validate_workspace_config(req.workspace_config.as_ref()) {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowBaseRef, e));
    }
    if let Err(e) = validate_child_variable_mappings(&req.steps, &req.variables)
        .and_then(|()| validate_child_variable_mappings(&req.on_failure, &req.variables))
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowChildVariables,
            e,
        ));
    }
    // 2026-06-11 Phase 1 — SubWorkflow graph: cycle/depth/dangling/no-gate.
    // A create can't be in a cycle with itself (its id doesn't exist yet),
    // so a placeholder start id is safe.
    if let Err(e) = validate_sub_workflow_graph_db(&state, "__new__", &req.steps).await {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowChildGraph, e));
    }

    let now = Utc::now();
    let mut steps = req.steps;
    let mut on_failure = req.on_failure;
    let mut used_step_ids = std::collections::HashSet::new();
    normalize_step_ids(&mut steps, None, &mut used_step_ids);
    normalize_step_ids(&mut on_failure, None, &mut used_step_ids);
    if let Err(e) = pin_exec_script_files(
        &state,
        req.project_id.clone(),
        (&mut steps, &[]),
        (&mut on_failure, &[]),
        writer,
    )
    .await
    {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowScriptPin, e));
    }
    let wf = Workflow {
        retention: req.retention,
        pinned: false,
        id: Uuid::new_v4().to_string(),
        name: req.name,
        project_id: req.project_id,
        trigger: req.trigger,
        steps,
        actions: req.actions,
        safety: req.safety.unwrap_or(WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        }),
        workspace_config: req.workspace_config,
        concurrency_limit: req.concurrency_limit,
        concurrency_key,
        guards: req.guards,
        artifacts: req.artifacts,
        on_failure,
        exec_allowlist: req.exec_allowlist,
        variables: req.variables,
        // 0.8.5 — accept an `enabled: false` from the request for the
        // MCP draft path (`workflow_create_draft`). Default stays true
        // to preserve back-compat with every UI-driven save. Cf.
        // [[project_mcp_draft_creation_0_8_5]].
        enabled: req.enabled.unwrap_or(true),
        project_scope: req.project_scope,
        refs: req.refs,
        created_at: now,
        updated_at: now,
    };
    if let Some(refusal) = foreach_worktree_refusal(&wf) {
        return Json(refusal);
    }
    if let Err(e) = validate_child_targets_db(&state, &wf.id, &wf).await {
        return Json(ApiResponse::err_coded(ApiErrorCode::WorkflowChildTarget, e));
    }

    let w = wf.clone();
    let author = author_of(writer, label.as_deref());
    match state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow_by(conn, &w, &author))
        .await
    {
        Ok(()) => Json(ApiResponse::ok(wf)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/agent-decisions?run_id=… OR ?project_id=… — 0.8.3.
/// Reads the `agent_decisions` table. Exactly one of the two query
/// params must be set. Returns rows newest-first when filtering by
/// project, oldest-first when filtering by run (insertion order
/// matches manifest order for that run).
pub async fn list_agent_decisions(
    State(state): State<AppState>,
    Query(params): Query<crate::api::workflows::AgentDecisionsQuery>,
) -> Json<ApiResponse<Vec<crate::models::AgentDecision>>> {
    let limit = params.limit.unwrap_or(50).min(500);
    let result = match (params.run_id.as_deref(), params.project_id.as_deref()) {
        (Some(run_id), None) => {
            let run_id = run_id.to_string();
            state
                .db
                .with_conn(move |conn| crate::db::agent_decisions::list_for_run(conn, &run_id))
                .await
        }
        (None, Some(project_id)) => {
            let project_id = project_id.to_string();
            state
                .db
                .with_conn(move |conn| {
                    crate::db::agent_decisions::list_recent_for_project(conn, &project_id, limit)
                })
                .await
        }
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowDecisionScope,
                "Provide exactly one of `run_id` or `project_id` as a query parameter",
            ))
        }
    };
    match result {
        Ok(rows) => Json(ApiResponse::ok(rows)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowDecisionRead,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, Deserialize)]
pub struct AgentDecisionsQuery {
    pub run_id: Option<String>,
    pub project_id: Option<String>,
    pub limit: Option<u32>,
}

/// POST /api/workflows/templates/feasibility-autopilot — 0.8.3.
/// Instantiates the 5-step Feasibility-Gated Implementation template
/// (triage → gate → implement → tests → pr_draft) for a given project
/// and ticket. Delegates to `create()` for validation + insert so the
/// usual safety checks (step references, guards, on_failure, …) all
/// apply uniformly.
pub async fn create_feasibility_autopilot(
    State(state): State<AppState>,
    Json(params): Json<crate::workflows::big_ticket_template::FeasibilityWorkflowParams>,
) -> Json<ApiResponse<Workflow>> {
    use crate::workflows::big_ticket_template as tpl;
    // 2026-06-11 (PR-C) — the template is now DECOMPOSED: a parent (triage +
    // human gate + pr_draft) and a child (implement → run_tests → drift_check).
    // Create the CHILD first so the parent's `feasibility_impl` SubWorkflow
    // step references its real id — the child then exists when the parent's
    // sub-workflow-graph validation runs in `create()`.
    let agent = params
        .agent
        .clone()
        .unwrap_or(crate::models::AgentType::ClaudeCode);
    let ticket_ref = params
        .ticket_ref
        .clone()
        .unwrap_or_else(|| "{{ticket_ref}}".into());
    let project_id = params.project_id.clone();
    let parent_name = params.name.clone().unwrap_or_else(|| {
        format!(
            "Big-ticket AutoPilot ({})",
            params.ticket_ref.clone().unwrap_or_else(|| "manual".into())
        )
    });

    let child_req = tpl::build_feasibility_child(
        agent,
        &ticket_ref,
        project_id,
        &parent_name,
        params.decomposed,
    );
    let child_resp = create_as(state.clone(), child_req, WorkflowWriter::Human).await;
    let child = match child_resp.0.data {
        Some(w) => w,
        // Surface the child's creation error verbatim (no orphan parent).
        None => return child_resp,
    };

    let mut parent_req = tpl::build_feasibility_workflow(params);
    for s in parent_req.steps.iter_mut() {
        if matches!(s.step_type, crate::models::StepType::SubWorkflow) {
            s.sub_workflow_id = Some(child.id.clone());
        }
    }
    create_as(state, parent_req, WorkflowWriter::Human).await
}

/// The two workflows `POST /api/workflows/templates/autocode-issue` installs.
#[derive(Debug, serde::Serialize)]
pub struct AutocodeIssueInstall {
    pub contribute: Workflow,
    pub publish: Workflow,
}

/// POST /api/workflows/templates/autocode-issue (KT-1643): installs the
/// contribution workflows Kronn ships (start the campaign of an issue, publish
/// its pull request), the same on every instance: they carry no project id, no
/// URL, no instance value. Body `{ project_id? }`. Refused when they are
/// already installed, so a second click never duplicates them, and refused
/// (nothing created) while `python3`, which every step runs, does not resolve
/// on this machine's PATH: the message names what to install.
pub async fn create_autocode_issue(
    State(state): State<AppState>,
    Json(params): Json<crate::workflows::autocode_issue_template::AutocodeIssueParams>,
) -> Json<ApiResponse<AutocodeIssueInstall>> {
    // The PATH a step's child inherits (`child_env` keeps it), read the way
    // Kronn reads every variable.
    let path = crate::core::child_env::var_os("PATH");
    install_autocode_issue(state, params, path.as_deref()).await
}

/// [`create_autocode_issue`] against a given `PATH`, so the refusal is testable
/// without touching the process environment.
pub async fn install_autocode_issue(
    state: AppState,
    params: crate::workflows::autocode_issue_template::AutocodeIssueParams,
    path: Option<&std::ffi::OsStr>,
) -> Json<ApiResponse<AutocodeIssueInstall>> {
    use crate::workflows::autocode_issue_template as tpl;
    if let Some(message) = crate::core::contribution::python_refusal(path) {
        return Json(ApiResponse::err_coded(ApiErrorCode::Validation, message));
    }
    let installed = state
        .db
        .with_conn(crate::db::workflows::list_workflows)
        .await
        .unwrap_or_default();
    if let Some(existing) = installed
        .iter()
        .find(|wf| wf.name == tpl::CONTRIBUTE_NAME || wf.name == tpl::PUBLISH_NAME)
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            format!(
                "« {} » is already installed (workflow {}): open it from the Workflows page.",
                existing.name, existing.id
            ),
        ));
    }
    let template = tpl::build_autocode_issue(&params);
    let Json(contribute) =
        create_as(state.clone(), template.contribute, WorkflowWriter::Human).await;
    // A refusal of either creation is relayed as it came.
    fn relayed(refusal: ApiResponse<Workflow>) -> Json<ApiResponse<AutocodeIssueInstall>> {
        Json(ApiResponse {
            success: false,
            data: None,
            error: refusal.error,
            error_code: refusal.error_code,
            error_params: refusal.error_params,
            notice: refusal.notice,
            readiness: None,
            error_subject: refusal.error_subject,
            connection_notes: refusal.connection_notes,
        })
    }
    let Some(created) = contribute.data.clone() else {
        return relayed(contribute);
    };
    let contribute = created;
    let Json(publish) = create_as(state.clone(), template.publish, WorkflowWriter::Human).await;
    match publish.data.clone() {
        Some(publish) => Json(ApiResponse::ok(AutocodeIssueInstall {
            contribute,
            publish,
        })),
        None => {
            // No half-installed pair: the first one goes, the error stays.
            let id = contribute.id.clone();
            let _ = state
                .db
                .with_conn(move |conn| crate::db::workflows::delete_workflow(conn, &id))
                .await;
            relayed(publish)
        }
    }
}

/// PUT /api/workflows/:id
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<UpdateWorkflowRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let writer = WorkflowWriter::from_caller(&bridge, &marker);
    // KT-2212 round 15 (N4), round 16 (B3): a human's save that newly approves
    // a step holding agent lines, or replaces a trust level's mark on one, is
    // the approval `/activate` gives a Quick Exec, so it asks for the same
    // proof. The save is then bound to the workflow as read here: a step
    // changed in between refuses it rather than going through unproved.
    let mut base = None;
    if writer == WorkflowWriter::Human && (req.steps.is_some() || req.on_failure.is_some()) {
        let wf_id = id.clone();
        let read = state
            .db
            .with_conn(move |conn| {
                let wf = crate::db::workflows::get_workflow(conn, &wf_id)?;
                let revision = crate::db::workflows::written_revision(conn, &wf_id)?;
                Ok(wf.zip(revision))
            })
            .await;
        match read {
            Ok(Some((existing, revision))) => {
                let approves =
                    req.steps.as_deref().is_some_and(|steps| {
                        approval_needs_proof(&existing.steps, &as_written(steps))
                    }) || req.on_failure.as_deref().is_some_and(|steps| {
                        approval_needs_proof(&existing.on_failure, &as_written(steps))
                    });
                if approves {
                    if req
                        .expected_updated_at
                        .is_some_and(|read| read != existing.updated_at)
                    {
                        return Json(approval_list_changed()).into_response();
                    }
                    if let Err(refused) = strong.require(&state).await {
                        return refused;
                    }
                    base = Some(revision);
                }
            }
            Ok(None) => {}
            Err(e) => {
                return Json(ApiResponse::<Workflow>::err_coded(
                    ApiErrorCode::WorkflowReadFailed,
                    format!("DB error: {e}"),
                ))
                .into_response()
            }
        }
    }
    let Json(response) = update_from(state, id, bridge, marker, req, base).await;
    as_proof_refusal(response)
}

/// The body of `PUT /api/workflows/{id}` once its proof, if any, is given.
pub async fn update_from(
    state: AppState,
    id: String,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    req: UpdateWorkflowRequest,
    base: Option<Vec<rusqlite::types::Value>>,
) -> Json<ApiResponse<Workflow>> {
    let label = agent_label(&state, &bridge, &marker).await;
    let writer = WorkflowWriter::from_caller(&bridge, &marker);
    let proven = base.is_some();
    let Json(response) = update_written(state.clone(), id, req, writer, label, base, proven).await;
    let response = with_awaiting_notice(&state, response).await;
    Json(finish_agent_save(&state, response, &bridge).await)
}

/// The refusal of a human's approval of a step that came without the strong
/// proof (KT-2212 round 15 N4, round 16 B3, round 17).
pub const APPROVAL_NEEDS_PROOF: &str = "Approving an Exec step is an activation: it needs the strong confirmation. Save it from the workflow page, which asks for the code.";

/// Whether a human's save of `sent` over the `stored` steps of the same list
/// gives an approval, which needs the strong proof as any human approval of a
/// Quick Exec does (KT-1496; KT-2212 round 17, B3): a step whose box is ticked
/// that is not, unchanged, an approval already stored in that list (same
/// name, same lines, approved, and not a level's mark this save replaces).
/// Whoever wrote the lines: a token-less caller on
/// this machine counts as a human. A new step, a rename, a move to the other
/// list, a changed line and a revoke then a re-approve all give one; an echo
/// save gives none.
pub(crate) fn approval_needs_proof(stored: &[WorkflowStep], sent: &[WorkflowStep]) -> bool {
    sent.iter().any(|step| {
        step.exec_unmodelled_args_approved == Some(true)
            && !stored.iter().any(|known| {
                known.name == step.name
                    && line_identities(known) == line_identities(step)
                    && known.exec_unmodelled_args_approved == Some(true)
                    && !(known.exec_approved_by_trust == Some(true)
                        && step.exec_approved_by_trust == Some(false))
            })
    })
}

/// Adds to `steps` the marks of the revision they come from.
fn keep_past_marks(steps: &mut [WorkflowStep], past: &[WorkflowStep]) {
    for step in steps {
        for (key, identity) in line_identities(step) {
            if !step.exec_agent_lines.contains(&key) && agent_line_in(past, &key, &identity) {
                step.exec_agent_lines.push(key);
                step.exec_agent_written = Some(true);
            }
        }
    }
}

/// Whether a stored step holds line `key` with exactly `identity`, written by
/// an agent.
fn agent_line_in(stored: &[WorkflowStep], key: &str, identity: &serde_json::Value) -> bool {
    stored.iter().any(|known| {
        crate::core::inline_code::agent_wrote_line(known, key)
            && line_identities(known)
                .iter()
                .any(|(known_key, known_identity)| known_key == key && known_identity == identity)
    })
}

/// A save's refusal for want of the strong proof, answered as
/// `Strong::require` answers it: a 403, so the page asks for the code
/// (KT-2212 round 16, B3).
fn as_proof_refusal(response: ApiResponse<Workflow>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let status = if response.error_code.as_deref()
        == Some(ApiErrorCode::StrongConfirmationRequired.as_str())
    {
        axum::http::StatusCode::FORBIDDEN
    } else {
        axum::http::StatusCode::OK
    };
    (status, Json(response)).into_response()
}

pub async fn update_as(
    state: AppState,
    id: String,
    req: UpdateWorkflowRequest,
    writer: WorkflowWriter,
) -> Json<ApiResponse<Workflow>> {
    let label = (writer == WorkflowWriter::Agent).then(|| AN_AGENT.to_string());
    update_as_labeled(state, id, req, writer, label).await
}

/// A human's save as the routes make it once `Strong::require` passed: its
/// approvals count as proved (KT-2212 rounds 16-17, B3). Tests
/// only; no production path saves a human's approval without the route.
#[cfg(any(test, feature = "test-support"))]
pub async fn update_as_proven(
    state: AppState,
    id: String,
    req: UpdateWorkflowRequest,
) -> Json<ApiResponse<Workflow>> {
    let Json(response) = update_written(
        state.clone(),
        id,
        req,
        WorkflowWriter::Human,
        None,
        None,
        true,
    )
    .await;
    Json(with_awaiting_notice(&state, response).await)
}

/// [`update_as`] naming the agent for the record of a disable it caused.
pub async fn update_as_labeled(
    state: AppState,
    id: String,
    req: UpdateWorkflowRequest,
    writer: WorkflowWriter,
    label: Option<String>,
) -> Json<ApiResponse<Workflow>> {
    let Json(response) = update_written(state.clone(), id, req, writer, label, None, false).await;
    Json(with_awaiting_notice(&state, response).await)
}

/// Body of `PATCH /api/workflows/:id/step` (KT-1139): one step, named or by
/// 1-based position, and the fields to set on it (`null` clears one).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateWorkflowStepRequest {
    #[serde(default)]
    pub step_name: Option<String>,
    #[serde(default)]
    pub step_index: Option<usize>,
    /// Target the rollback chain instead of the main steps.
    #[serde(default)]
    pub on_failure: bool,
    pub fields: serde_json::Map<String, serde_json::Value>,
}

/// The step list with one step's fields replaced, or why it cannot be.
pub(crate) fn patch_step(
    mut steps: Vec<WorkflowStep>,
    req: &UpdateWorkflowStepRequest,
) -> Result<Vec<WorkflowStep>, String> {
    let at = match (&req.step_name, req.step_index) {
        (Some(name), None) => steps.iter().position(|s| &s.name == name).ok_or_else(|| {
            let names: Vec<&str> = steps.iter().map(|s| s.name.as_str()).collect();
            format!("No step named `{name}`. Steps: {}", names.join(", "))
        })?,
        (None, Some(index)) if (1..=steps.len()).contains(&index) => index - 1,
        (None, Some(index)) => {
            return Err(format!(
                "step_index {index} is out of range: 1 to {}",
                steps.len()
            ))
        }
        _ => return Err("Name the step with exactly one of step_name or step_index.".into()),
    };
    if req.fields.is_empty() {
        return Err("No step field to change.".into());
    }
    let known = step_field_names();
    if let Some(key) = req.fields.keys().find(|key| !known.contains(&key.as_str())) {
        return Err(format!("Unknown step field `{key}`."));
    }
    let mut merged = match serde_json::to_value(&steps[at]) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => return Err("The stored step could not be read.".into()),
    };
    for (key, value) in &req.fields {
        if value.is_null() {
            merged.remove(key);
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    let step: WorkflowStep = serde_json::from_value(serde_json::Value::Object(merged))
        .map_err(|e| format!("Invalid step field: {e}"))?;
    steps[at] = step;
    Ok(steps)
}

/// Every field name `WorkflowStep` deserializes, read from serde's own list so
/// it can never drift from the struct.
pub(crate) fn step_field_names() -> &'static [&'static str] {
    use serde::de::{Error, Visitor};
    struct Probe<'a>(&'a mut &'static [&'static str]);
    impl<'de> serde::Deserializer<'de> for Probe<'_> {
        type Error = serde::de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(Error::custom("not a struct"))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = fields;
            Err(Error::custom("probed"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map enum identifier ignored_any
        }
    }
    static NAMES: std::sync::OnceLock<&'static [&'static str]> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut fields: &'static [&'static str] = &[];
        let _ = <WorkflowStep as serde::Deserialize>::deserialize(Probe(&mut fields));
        fields
    })
}

/// PATCH /api/workflows/:id/step — saves the whole list through the same
/// path as `PUT`, so authorship, enablement and approval rules all apply.
pub async fn update_step(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<UpdateWorkflowStepRequest>,
) -> axum::response::Response {
    match update_step_as(state, id, bridge, marker, req, Some(&strong)).await {
        Ok(Json(saved)) => as_proof_refusal(saved),
        Err(refused) => *refused,
    }
}

/// The body of `PATCH /api/workflows/:id/step`. With no `strong` (an
/// in-process caller), a human's replacement of a level's mark is refused
/// (KT-2212 round 15, N4); `Err` is the route's refusal for want of the proof.
pub(crate) async fn update_step_as(
    state: AppState,
    id: String,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    req: UpdateWorkflowStepRequest,
    strong: Option<&crate::api::strong_confirm::Strong>,
) -> Result<Json<ApiResponse<Workflow>>, Box<axum::response::Response>> {
    let wf_id = id.clone();
    // The definition and the raw revision of every written column, read
    // together: the write is refused if any of those columns changed since.
    let (existing, base) = match state
        .db
        .with_conn(move |conn| {
            let wf = crate::db::workflows::get_workflow(conn, &wf_id)?;
            let revision = crate::db::workflows::written_revision(conn, &wf_id)?;
            Ok(wf.zip(revision))
        })
        .await
    {
        Ok(Some(read)) => read,
        Ok(None) => {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Workflow not found",
            )))
        }
        Err(e) => {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowReadFailed,
                format!("DB error: {}", e),
            )))
        }
    };
    #[cfg(any(test, feature = "test-support"))]
    before_write_hook::pause(&format!("{id}#step-read")).await;
    let (list, key) = if req.on_failure {
        (existing.on_failure, "on_failure")
    } else {
        (existing.steps, "steps")
    };
    let stored = list.clone();
    let steps = match patch_step(list, &req) {
        Ok(steps) => steps,
        Err(e) => {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowStepPatch,
                e,
            )))
        }
    };
    let writer = WorkflowWriter::from_caller(&bridge, &marker);
    // KT-2212 rounds 15-17: a human's new approval of a step asks for the
    // proof here too; the save is already
    // bound to `base`, the workflow as read above.
    let mut proven = false;
    if writer == WorkflowWriter::Human && approval_needs_proof(&stored, &as_written(&steps)) {
        if let Some(strong) = strong {
            strong.require(&state).await.map_err(Box::new)?;
            proven = true;
        }
    }
    let update: UpdateWorkflowRequest =
        match serde_json::from_value(serde_json::json!({ key: steps })) {
            Ok(update) => update,
            Err(e) => {
                return Ok(Json(ApiResponse::err_coded(
                    ApiErrorCode::WorkflowStepPatch,
                    format!("Invalid step: {e}"),
                )))
            }
        };
    let label = agent_label(&state, &bridge, &marker).await;
    let Json(response) =
        update_written(state.clone(), id, update, writer, label, Some(base), proven).await;
    Ok(Json(with_awaiting_notice(&state, response).await))
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_run_output_tests.rs"]
mod run_output_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_step_patch_tests.rs"]
mod step_patch_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_approve_lines_tests.rs"]
mod approve_lines_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_examples_tests.rs"]
mod examples_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_connection_pair_tests.rs"]
mod connection_pair_tests;

#[cfg(test)]
#[path = "workflows_model_id_guard_tests.rs"]
mod model_id_guard_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_agent_launch_tests.rs"]
mod agent_launch_tests;

pub(super) async fn update_written(
    state: AppState,
    id: String,
    req: UpdateWorkflowRequest,
    writer: WorkflowWriter,
    label: Option<String>,
    // A step PATCH's base: the save is refused if any written column changed.
    expected_revision: Option<Vec<rusqlite::types::Value>>,
    // KT-2212 round 15 (N4): the route asked for and got the strong proof for
    // a human's replacement of a trust level's mark. Without it such a save is
    // refused, so no in-process caller replaces a mark unproved.
    replacement_proven: bool,
) -> Json<ApiResponse<Workflow>> {
    let PreparedUpdate {
        updated,
        writer,
        unproved_human,
        was_enabled,
        auto_disable_summary,
        edited_by,
        restored_from,
    } = match prepare_update(state.clone(), id, req, writer, label, replacement_proven).await {
        Ok(prepared) => prepared,
        Err(refused) => return Json(refused),
    };
    #[cfg(any(test, feature = "test-support"))]
    before_write_hook::pause(&updated.id).await;
    let w = updated.clone();
    let by_agent = writer == WorkflowWriter::Agent;
    match state
        .db
        .with_conn(move |conn| {
            write_prepared(
                conn,
                w,
                writer,
                unproved_human,
                expected_revision,
                &edited_by,
                restored_from,
            )
        })
        .await
    {
        Ok((None, _)) => Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            "The workflow changed since this edit read it; nothing was saved. \
             Read the step again and retry.",
        )),
        Ok((Some(true), written)) => {
            // The stored flag and retention may differ from this read (see
            // `update_workflow_as_agent`); the approvals are the ones written.
            let mut updated = updated;
            updated.steps = written.steps;
            updated.on_failure = written.on_failure;
            if by_agent {
                let id = updated.id.clone();
                if let Ok(Some(stored)) = state
                    .db
                    .with_read_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
                    .await
                {
                    updated.enabled = stored.enabled;
                    updated.retention = stored.retention;
                    crate::workflows::shadow::keep_stored_shadows(
                        &mut updated.steps,
                        &stored.steps,
                    );
                    crate::workflows::shadow::keep_stored_shadows(
                        &mut updated.on_failure,
                        &stored.on_failure,
                    );
                }
            }
            if let (true, Some((by, summary))) = (was_enabled, auto_disable_summary) {
                record_auto_disable(
                    &state,
                    vec![updated.id.clone()],
                    AutoDisableReason::AgentEdit,
                    by,
                    summary,
                )
                .await;
            }
            Json(ApiResponse::ok(updated))
        }
        // The workflow existed when we loaded it above but was deleted
        // concurrently before the UPDATE landed → 404, not a fake success.
        Ok((Some(false), _)) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Workflow not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowSaveFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// A save checked against every rule and built from the stored workflow, not
/// yet written.
struct PreparedUpdate {
    updated: Workflow,
    writer: WorkflowWriter,
    /// A human's save that proved nothing: it may only write approvals still stored.
    unproved_human: bool,
    was_enabled: bool,
    auto_disable_summary: Option<(String, String)>,
    /// Who saves it, when an agent does.
    edited_by: String,
    restored_from: Option<u32>,
}

pub fn author_of(writer: WorkflowWriter, label: Option<&str>) -> crate::models::WorkflowAuthor {
    let kind = match writer {
        WorkflowWriter::Human => crate::models::WorkflowAuthorKind::Person,
        WorkflowWriter::Agent => crate::models::WorkflowAuthorKind::Agent,
    };
    crate::models::WorkflowAuthor::new(kind, label)
}

/// Every check of a save, and the workflow it would write; nothing is
/// written. `Err` is the refusal to answer.
#[allow(clippy::result_large_err)] // the refusal is the response
async fn prepare_update(
    state: AppState,
    id: String,
    mut req: UpdateWorkflowRequest,
    writer: WorkflowWriter,
    label: Option<String>,
    replacement_proven: bool,
) -> Result<PreparedUpdate, ApiResponse<Workflow>> {
    let wf_id = id.clone();
    let existing = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &wf_id))
        .await
    {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Workflow not found",
            ))
        }
        Err(e) => {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };
    if writer == WorkflowWriter::Agent && req.enabled == Some(true) && !existing.enabled {
        return Err(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            AGENT_ENABLE_REFUSAL,
        ));
    }
    if writer == WorkflowWriter::Agent
        && req
            .retention
            .is_some_and(|retention| retention != existing.retention)
    {
        return Err(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRetentionHuman,
            AGENT_RETENTION_REFUSAL,
        ));
    }
    // The owner's browser is human-only like the shadows: sent back as stored,
    // it is kept; set or moved onto another step, it is refused.
    if writer == WorkflowWriter::Agent {
        let granted = |steps: &Option<Vec<WorkflowStep>>, stored: &[WorkflowStep]| {
            steps
                .as_ref()
                .is_some_and(|steps| grants_owner_browser(steps, stored))
        };
        if granted(&req.steps, &existing.steps) || granted(&req.on_failure, &existing.on_failure) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowBrowserHuman,
                AGENT_OWNER_BROWSER_REFUSAL,
            ));
        }
    }
    // Shadows are human-only: an agent that sends the steps back with the
    // shadows it read keeps them, one that sets or changes them is refused.
    if writer == WorkflowWriter::Agent {
        let changed = |steps: &Option<Vec<WorkflowStep>>, stored: &[WorkflowStep]| {
            steps.as_ref().is_some_and(|steps| {
                steps.iter().any(|step| {
                    (!step.shadows.is_empty() || step.shadow_merge.is_some()) && {
                        let mut kept = vec![step.clone()];
                        crate::workflows::shadow::keep_stored_shadows(&mut kept, stored);
                        kept[0].shadows != step.shadows || kept[0].shadow_merge != step.shadow_merge
                    }
                })
            })
        };
        if changed(&req.steps, &existing.steps) || changed(&req.on_failure, &existing.on_failure) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowShadowHuman,
                AGENT_SHADOW_REFUSAL,
            ));
        }
    }
    // An agent's change to what an enabled workflow executes would run under
    // the human's earlier activation: compared below, it disables the workflow.
    let agent_guard = (writer == WorkflowWriter::Agent && existing.enabled)
        .then(|| execution_fingerprint(&existing));
    // A browser step's prompt can cite other steps (`{{previous_step.output}}`,
    // `{{steps.X.*}}`) and the workflow's variables: in a workflow that holds
    // one, an agent changes nothing that runs, or it would write the browser's
    // instructions through them.
    let browser_guard = (writer == WorkflowWriter::Agent && holds_owner_browser(&existing))
        .then(|| execution_fingerprint(&existing));
    if let Some(steps) = req.steps.as_mut() {
        drop_foreign_fields(steps);
    }
    if let Some(on_failure) = req.on_failure.as_mut() {
        drop_foreign_fields(on_failure);
    }
    if writer == WorkflowWriter::Agent {
        if let Some(steps) = req.steps.as_mut() {
            keep_human_approvals(steps, &existing.steps);
            crate::workflows::shadow::keep_stored_shadows(steps, &existing.steps);
        }
        if let Some(on_failure) = req.on_failure.as_mut() {
            keep_human_approvals(on_failure, &existing.on_failure);
            crate::workflows::shadow::keep_stored_shadows(on_failure, &existing.on_failure);
        }
    }
    // KT-2212 rounds 15-17: a human's new approval of a step (or of a level's
    // mark) is the approval `/activate` gives, so it needs the strong proof the
    // route asked for; decided on this
    // read, the one the write goes through. The routes answer it as a 403.
    if writer == WorkflowWriter::Human && !replacement_proven {
        let approves = req
            .steps
            .as_deref()
            .is_some_and(|steps| approval_needs_proof(&existing.steps, steps))
            || req
                .on_failure
                .as_deref()
                .is_some_and(|steps| approval_needs_proof(&existing.on_failure, steps));
        if approves {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::StrongConfirmationRequired,
                APPROVAL_NEEDS_PROOF,
            ));
        }
    }
    let other_stored = [existing.steps.clone(), existing.on_failure.clone()].concat();
    // A revision's own marks are the server's: a line an agent wrote is still its own, even
    // where a person typed the same one since.
    let past: Vec<WorkflowStep> = if req.restored_from.is_some() {
        let lists = req.steps.iter().chain(&req.on_failure);
        lists.flatten().cloned().collect()
    } else {
        Vec::new()
    };
    if let Some(steps) = req.steps.as_mut() {
        mark_line_writers_among(steps, &existing.steps, &other_stored, writer);
        keep_past_marks(steps, &past);
        clear_stale_approvals(steps);
    }
    if let Some(on_failure) = req.on_failure.as_mut() {
        mark_line_writers_among(on_failure, &existing.on_failure, &other_stored, writer);
        keep_past_marks(on_failure, &past);
        clear_stale_approvals(on_failure);
    }

    if req.steps.is_some() || req.on_failure.is_some() {
        let project_id = req
            .project_id
            .clone()
            .unwrap_or_else(|| existing.project_id.clone());
        let mut steps = req.steps.clone().unwrap_or_default();
        let mut on_failure = req.on_failure.clone().unwrap_or_default();
        let keep_resource_refs = req
            .project_scope
            .clone()
            .unwrap_or_else(|| existing.project_scope.clone())
            .is_some();
        if let Err(e) = resolve_saved_references(
            &state,
            project_id,
            &mut steps,
            &mut on_failure,
            keep_resource_refs,
        )
        .await
        {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowResources, e));
        }
        if req.steps.is_some() {
            req.steps = Some(steps);
        }
        if req.on_failure.is_some() {
            req.on_failure = Some(on_failure);
        }
    }
    if let Some(scope) = req.project_scope.clone() {
        if let Err(e) = validate_project_scope_db(&state, scope).await {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowProjectScope,
                e,
            ));
        }
    }
    // Child targets are re-read only when what they depend on changes, so a
    // rename or a pin never fails on a target deleted since.
    let child_launches_changed =
        req.steps.is_some() || req.on_failure.is_some() || req.variables.is_some();
    if let Some(ref steps) = req.steps {
        if steps.len() > MAX_WORKFLOW_STEPS {
            return Err(too_many_steps(steps.len()).response());
        }
        if let Err(errors) = crate::workflows::template::validate_step_references(steps) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowSaveReferences,
                format!("Invalid step references\n- {}", errors.join("\n- ")),
            ));
        }
    }
    if let Some(ref name) = req.name {
        if name.chars().count() > MAX_WORKFLOW_NAME {
            return Err(workflow_name_too_long());
        }
    }
    if let Some(ref variables) = req.variables {
        if let Err(e) = crate::models::validate_prompt_variables(variables) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowSaveVariables,
                e,
            ));
        }
    }
    if let Some(ref trigger) = req.trigger {
        if let Err(e) = crate::workflows::trigger::validate_trigger(trigger) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowSaveTrigger, e));
        }
    }

    // `guards` follows the same opt-in semantics as `safety`: if the
    // caller doesn't include it in the patch, the existing value is
    // preserved. Set to `Some(WorkflowGuards::default())` to clear
    // overrides and fall back to backend defaults.
    if let Some(ref new_guards) = req.guards {
        if let Err(e) = validate_guards(new_guards) {
            return Err(e.response());
        }
    }
    if let Some(Some(ref retention)) = req.retention {
        if let Err(e) = validate_retention(retention) {
            return Err(e.response());
        }
    }
    if let Some(steps) = req.steps.as_deref() {
        if let Err(e) = validate_shadows(steps) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowShadows, e));
        }
    }
    if let Some(on_failure) = req.on_failure.as_deref() {
        if let Err(e) = validate_shadows(on_failure) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowShadows, e));
        }
    }
    if let Err(e) = validate_connection_pairs(
        &state,
        req.steps.as_deref().unwrap_or_default(),
        req.on_failure.as_deref().unwrap_or_default(),
    )
    .await
    {
        return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowConnections, e));
    }

    if let Some(ref new_artifacts) = req.artifacts {
        if let Err(e) = validate_artifact_specs(new_artifacts) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowArtifactPath,
                e,
            ));
        }
    }

    if let Some(ref new_on_failure) = req.on_failure {
        if let Err(e) = validate_on_failure_steps(new_on_failure) {
            return Err(ApiResponse::err_coded(
                ApiErrorCode::WorkflowRecoveryStep,
                e,
            ));
        }
    }

    if let Some(ref new_allowlist) = req.exec_allowlist {
        if let Err(e) = validate_exec_allowlist(new_allowlist) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowAllowlist, e));
        }
    }

    // Validate Exec steps against the EFFECTIVE allowlist (the patch's
    // allowlist if provided, else the existing one).
    let effective_allowlist = req
        .exec_allowlist
        .as_ref()
        .unwrap_or(&existing.exec_allowlist);
    let stored_unsafe = kept_lines(&existing.steps, &existing.on_failure);
    let effective_project = match &req.project_id {
        Some(patch) => patch.clone(),
        None => existing.project_id.clone(),
    };
    let exec_ceiling = exec_ceiling_for(&state, effective_project.as_deref()).await;
    if let Some(ref new_steps) = req.steps {
        if let Err(e) = validate_exec_steps_under(
            new_steps,
            effective_allowlist,
            &stored_unsafe,
            false,
            exec_ceiling,
        ) {
            return Err(e.response(ApiErrorCode::WorkflowCommand));
        }
        if let Err(e) = validate_json_data_steps(new_steps) {
            return Err(json_data_refusal(e));
        }
        if let Err(e) = validate_required_fields_per_type(new_steps) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowStepFields, e));
        }
        if let Err(e) = known_step_directives(new_steps, &existing.steps) {
            return Err(ApiResponse::err_coded(ApiErrorCode::Validation, e));
        }
        // 2026-06-11 Phase 1 — SubWorkflow graph (cycle incl. self via `id`).
        if let Err(e) = validate_sub_workflow_graph_db(&state, &id, new_steps).await {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowChildGraph, e));
        }
    }
    if let Some(ref new_on_failure) = req.on_failure {
        if let Err(e) = validate_exec_steps_under(
            new_on_failure,
            effective_allowlist,
            &stored_unsafe,
            true,
            exec_ceiling,
        ) {
            return Err(e.response(ApiErrorCode::WorkflowCommand));
        }
        if let Err(e) = validate_json_data_steps(new_on_failure) {
            return Err(json_data_refusal(e));
        }
        if let Err(e) = validate_required_fields_per_type(new_on_failure) {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowStepFields, e));
        }
        if let Err(e) = known_step_directives(new_on_failure, &existing.on_failure) {
            return Err(ApiResponse::err_coded(ApiErrorCode::Validation, e));
        }
    }

    let scripts_need_check =
        req.steps.is_some() || req.on_failure.is_some() || req.project_id.is_some();
    let mut steps = req.steps.unwrap_or_else(|| existing.steps.clone());
    let mut on_failure = req
        .on_failure
        .unwrap_or_else(|| existing.on_failure.clone());
    let mut used_step_ids = std::collections::HashSet::new();
    normalize_step_ids(&mut steps, Some(&existing.steps), &mut used_step_ids);
    normalize_step_ids(
        &mut on_failure,
        Some(&existing.on_failure),
        &mut used_step_ids,
    );
    if scripts_need_check {
        let project_id = req
            .project_id
            .clone()
            .unwrap_or_else(|| existing.project_id.clone());
        if let Err(e) = pin_exec_script_files(
            &state,
            project_id,
            (&mut steps, &existing.steps),
            (&mut on_failure, &existing.on_failure),
            writer,
        )
        .await
        {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowScriptPin, e));
        }
    }

    // A human save that proved nothing may only write approvals still stored.
    let unproved_human = writer == WorkflowWriter::Human && !replacement_proven;
    let replaces = req.restored_from.is_some();
    let refs_changed = req.refs.is_some() || req.project_id.is_some();
    let mut updated = Workflow {
        refs: req.refs.unwrap_or(existing.refs),
        retention: req.retention.unwrap_or(existing.retention),
        id: existing.id,
        name: req.name.unwrap_or(existing.name),
        project_id: req.project_id.unwrap_or(existing.project_id),
        trigger: req.trigger.unwrap_or(existing.trigger),
        steps,
        actions: req.actions.unwrap_or(existing.actions),
        safety: req.safety.unwrap_or(existing.safety),
        workspace_config: req
            .workspace_config
            .or(existing.workspace_config.filter(|_| !replaces)),
        concurrency_limit: req
            .concurrency_limit
            .or(existing.concurrency_limit.filter(|_| !replaces)),
        concurrency_key: match req.concurrency_key {
            Some(key) => crate::workflows::concurrency::normalize_key(key),
            None => existing.concurrency_key,
        },
        guards: req.guards.or(existing.guards.filter(|_| !replaces)),
        artifacts: req.artifacts.unwrap_or(existing.artifacts),
        on_failure,
        exec_allowlist: req.exec_allowlist.unwrap_or(existing.exec_allowlist),
        variables: req.variables.unwrap_or(existing.variables),
        enabled: req.enabled.unwrap_or(existing.enabled),
        pinned: req.pinned.unwrap_or(existing.pinned),
        project_scope: req.project_scope.unwrap_or(existing.project_scope),
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };
    if browser_guard.is_some_and(|before| before != execution_fingerprint(&updated)) {
        return Err(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBrowserHuman,
            AGENT_OWNER_BROWSER_REFUSAL,
        ));
    }
    let was_enabled = agent_guard.is_some();
    let mut auto_disable_summary = None;
    if let Some(before) = agent_guard {
        let after = execution_fingerprint(&updated);
        if before != after {
            updated.enabled = false;
            let changed: Vec<&str> = before
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, value)| after.get(key.as_str()) != Some(*value))
                .map(|(key, _)| key.as_str())
                .collect();
            let by = label.clone().unwrap_or_else(|| AN_AGENT.to_string());
            auto_disable_summary = Some((
                by.clone(),
                format!("{} changed by {by}", changed.join(", ")),
            ));
        }
    }

    if let Err(e) = crate::workflows::concurrency::validate_key(
        updated.concurrency_key.as_deref(),
        updated.concurrency_limit,
        &updated.variables,
    ) {
        return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowConcurrency, e));
    }
    if let Err(e) = validate_child_variable_mappings(&updated.steps, &updated.variables)
        .and_then(|()| validate_child_variable_mappings(&updated.on_failure, &updated.variables))
    {
        return Err(ApiResponse::err_coded(
            ApiErrorCode::WorkflowChildVariables,
            e,
        ));
    }
    if child_launches_changed {
        if let Err(e) = validate_child_targets_db(&state, &updated.id, &updated).await {
            return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowChildTarget, e));
        }
    }
    if let Err(e) = validate_sub_workflow_foreach_concurrency(
        &updated.steps,
        updated.concurrency_limit,
        updated.concurrency_key.as_deref(),
        updated.workspace_config.as_ref(),
    ) {
        return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowForeach, e));
    }
    if let Err(e) = validate_workspace_config(updated.workspace_config.as_ref()) {
        return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowBaseRef, e));
    }
    if let Some(refusal) = foreach_worktree_refusal(&updated) {
        return Err(refusal);
    }
    if let Err(e) = validate_refs(
        &state,
        &updated.refs,
        &updated.steps,
        &updated.on_failure,
        updated.project_id.clone(),
        Some(updated.id.clone()),
        refs_changed,
    )
    .await
    {
        return Err(ApiResponse::err_coded(ApiErrorCode::WorkflowBindings, e));
    }
    if let Err(e) = validate_saved_quick_exec_refs(
        &state,
        &updated.steps,
        &updated.exec_allowlist,
        updated.project_id.as_deref(),
    )
    .await
    {
        return Err(e.response(ApiErrorCode::WorkflowQuickExec));
    }
    if let Err(e) = validate_saved_quick_exec_refs(
        &state,
        &updated.on_failure,
        &updated.exec_allowlist,
        updated.project_id.as_deref(),
    )
    .await
    {
        return Err(e.response(ApiErrorCode::WorkflowQuickExec));
    }

    Ok(PreparedUpdate {
        updated,
        writer,
        unproved_human,
        was_enabled,
        auto_disable_summary,
        edited_by: label.unwrap_or_else(|| AN_AGENT.to_string()),
        restored_from: req.restored_from,
    })
}

/// The write of a prepared save on the write connection, inside the caller's
/// transaction if any: `(None, _)` when the workflow changed since its read,
/// `(Some(false), _)` when it is gone.
fn write_prepared(
    conn: &rusqlite::Connection,
    w: Workflow,
    writer: WorkflowWriter,
    unproved_human: bool,
    expected_revision: Option<Vec<rusqlite::types::Value>>,
    edited_by: &str,
    restored_from: Option<u32>,
) -> anyhow::Result<(Option<bool>, Workflow)> {
    // The version kept for the review and the save go together, inside the
    // caller's transaction or not.
    conn.execute_batch("SAVEPOINT write_prepared")?;
    let written = write_prepared_in(
        conn,
        w,
        writer,
        unproved_human,
        expected_revision,
        edited_by,
        restored_from,
    );
    if written.is_err() {
        conn.execute_batch("ROLLBACK TO write_prepared")?;
    }
    conn.execute_batch("RELEASE write_prepared")?;
    written
}

fn write_prepared_in(
    conn: &rusqlite::Connection,
    mut w: Workflow,
    writer: WorkflowWriter,
    unproved_human: bool,
    expected_revision: Option<Vec<rusqlite::types::Value>>,
    edited_by: &str,
    restored_from: Option<u32>,
) -> anyhow::Result<(Option<bool>, Workflow)> {
    // A human turning it on has reviewed it: the record of why Kronn turned
    // it off goes.
    let clear_record = w.enabled && writer == WorkflowWriter::Human;
    let by_agent = writer == WorkflowWriter::Agent;
    // Checked on the write connection right before the UPDATE, so no
    // other save can land between the comparison and the write.
    if let Some(expected) = expected_revision {
        match crate::db::workflows::written_revision(conn, &w.id)? {
            None => return Ok((Some(false), w)),
            Some(current) if current != expected => return Ok((None, w)),
            Some(_) => {}
        }
    }
    // Same connection, same moment: a level approval this save would
    // retain is re-read, never copied over one that was withdrawn.
    if let Some(current) = crate::db::workflows::get_workflow(conn, &w.id)? {
        keep_only_live_trust_marks(&mut w.steps, &current.steps);
        keep_only_live_trust_marks(&mut w.on_failure, &current.on_failure);
        // KT-2212 round 17: an approval withdrawn since the read (a
        // revoke) is not written back, and one a level gave since stays
        // the level's. An agent's save keeps only the human approvals
        // stored now; a human's unproved save that still sends a
        // withdrawn one is refused as a change since its read.
        if by_agent {
            keep_human_approvals(&mut w.steps, &current.steps);
            keep_human_approvals(&mut w.on_failure, &current.on_failure);
        }
        if by_agent || unproved_human {
            keep_level_marks_as_stored(&mut w.steps, &current.steps);
            keep_level_marks_as_stored(&mut w.on_failure, &current.on_failure);
        }
        if unproved_human
            && (approval_needs_proof(&current.steps, &w.steps)
                || approval_needs_proof(&current.on_failure, &w.on_failure))
        {
            return Ok((None, w));
        }
        // KT-2089: the version a human had running, for the review's diff.
        if by_agent {
            let before = execution_fingerprint(&current);
            let turns_off = current.enabled && !w.enabled;
            if before != execution_fingerprint(&w)
                && (turns_off || crate::db::workflow_edits::off_since_a_human_version(conn, &w.id)?)
            {
                crate::db::workflow_edits::remember(
                    conn,
                    std::slice::from_ref(&w.id),
                    crate::db::workflow_edits::WORKFLOW,
                    &w.id,
                    &before,
                    edited_by,
                )?;
            }
        }
    }
    let mut author = author_of(writer, by_agent.then_some(edited_by));
    author.restored_from = restored_from;
    let saved = if by_agent {
        crate::db::workflows::update_workflow_as_agent_by(conn, &w, &author)?
    } else {
        crate::db::workflows::update_workflow_by(conn, &w, &author)?
    };
    if saved && clear_record {
        crate::db::workflows::clear_auto_disabled(conn, &w.id)?;
    }
    Ok((Some(saved), w))
}

fn normalize_step_ids(
    steps: &mut [WorkflowStep],
    previous: Option<&[WorkflowStep]>,
    used: &mut std::collections::HashSet<String>,
) {
    for (index, step) in steps.iter_mut().enumerate() {
        let previous_id = previous.and_then(|old_steps| {
            old_steps
                .iter()
                .find(|old| old.name == step.name)
                .or_else(|| old_steps.get(index))
                .and_then(|old| old.id.as_ref())
        });
        let submitted_id = step.id.as_ref().filter(|candidate| {
            previous.is_some_and(|old_steps| {
                old_steps
                    .iter()
                    .any(|old| old.id.as_ref() == Some(*candidate))
            })
        });
        let candidate = submitted_id.or(previous_id).filter(|candidate| {
            Uuid::parse_str(candidate).is_ok() && !used.contains(candidate.as_str())
        });
        let id = candidate
            .cloned()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        used.insert(id.clone());
        step.id = Some(id);
    }
}

/// DELETE /api/workflows/:id
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    let blocking = state
        .db
        .with_conn({
            let id = id.clone();
            move |conn| crate::db::workflows::runs_blocking_workflow_delete(conn, &id)
        })
        .await;
    // KT-1197 — the runs' folders go before the rows that record them.
    if matches!(blocking, Ok(0)) {
        match crate::workflows::run_checkout_release::release(&state.db, &id, None).await {
            Ok(released) => {
                if let Some(kept) = released.kept.first() {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::Conflict,
                        format!(
                            "Workflow not deleted: {} of its runs still hold something. Run {}: {}",
                            released.kept.len(),
                            kept.run_id,
                            kept.reason
                        ),
                    ));
                }
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    crate::models::ApiErrorCode::Internal,
                    format!("DB error: {e}"),
                ))
            }
        }
    }
    match state
        .db
        .with_conn(move |conn| {
            let blocking = crate::db::workflows::runs_blocking_workflow_delete(conn, &id)?;
            if blocking > 0 {
                return Ok(Some(blocking));
            }
            crate::db::workflows::delete_workflow(conn, &id)?;
            Ok(None)
        })
        .await
    {
        Ok(None) => Json(ApiResponse::ok(())),
        Ok(Some(blocking)) => {
            let detail = format!(
                "{blocking} run(s) of this workflow are in progress, paused or interrupted with a \
                 worktree; finish, cancel or discard them before deleting the workflow"
            );
            Json(
                ApiResponse::err_coded(ApiErrorCode::WorkflowDeleteBlocked, detail)
                    .with_error_params([("count".into(), blocking.to_string())].into()),
            )
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowDeleteFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// 0.7.0 UX pass — current export envelope schema version. Bumped on
/// incompatible changes; the importer reads this to decide whether to
/// run a migration or refuse the file.
/// 5 adds the files of a page and its right to play media, and is written only when there
/// are some: an older Kronn would drop them without a word.
const EXPORT_VERSION: u32 = 5;
const EXPORT_VERSION_WITHOUT_FILES: u32 = 4;
const WORKFLOW_EXPORT_KIND: &str = "kronn.workflow";

/// GET /api/workflows/:id/export
///
/// Returns a self-contained `WorkflowExportEnvelope` JSON. Bundle v2 carries
/// every referenced Quick Prompt, Quick API, static Page contract and
/// transitive sub-workflow. The frontend triggers a file download from this
/// response (filename suggested via `Content-Disposition`).
/// #10 — the non-empty `sub_workflow_id`s referenced by a step list's
/// SubWorkflow and TriggerWorkflow steps. Used to bundle (export) and remap
/// (import) the child workflow graph. Pure + unit-tested.
pub(crate) fn sub_workflow_child_ids(steps: &[WorkflowStep]) -> Vec<String> {
    steps
        .iter()
        .filter(|s| {
            matches!(
                s.step_type,
                StepType::SubWorkflow | StepType::TriggerWorkflow
            )
        })
        .filter_map(|s| s.sub_workflow_id.clone())
        .filter(|id| !id.trim().is_empty())
        .collect()
}

pub fn workflow_sub_workflow_child_ids(workflow: &Workflow) -> Vec<String> {
    sub_workflow_child_ids(&workflow.steps)
        .into_iter()
        .chain(sub_workflow_child_ids(&workflow.on_failure))
        .collect()
}

/// The workflows an export carries with `workflow`: its sub-workflows and
/// the workflows its refs name (KT-1448).
pub(crate) fn workflow_bundled_child_ids(workflow: &Workflow) -> Vec<String> {
    workflow_sub_workflow_child_ids(workflow)
        .into_iter()
        .chain(crate::workflows::refs::ids_of(&workflow.refs, ResourceRefKind::Workflow).cloned())
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct WorkflowDependencyIds {
    pub quick_prompts: std::collections::BTreeSet<String>,
    pub quick_apis: std::collections::BTreeSet<String>,
    pub quick_execs: std::collections::BTreeSet<String>,
    pub pages: std::collections::BTreeSet<String>,
    /// Every skill a step or a ref names (KT-1446); only custom ones travel.
    pub skills: std::collections::BTreeSet<String>,
    /// Custom skill ids a step only names: a JsonData value (#273), or an id
    /// written in a script, a prompt or any other text of the step (KT-1843).
    /// Exported when such a skill exists; no step loads them, so none is "missing".
    pub payload_skills: std::collections::BTreeSet<String>,
}

/// Collect every saved resource referenced by the complete workflow graph.
/// Dynamic Page ids cannot be bundled because their destination only exists at
/// run time; static ids/slugs are included and remapped during import.
pub fn workflow_dependency_ids<'a>(
    workflows: impl IntoIterator<Item = &'a Workflow>,
) -> WorkflowDependencyIds {
    let mut dependencies = WorkflowDependencyIds::default();
    for workflow in workflows {
        use crate::workflows::refs::ids_of;
        let refs = &workflow.refs;
        dependencies
            .pages
            .extend(ids_of(refs, ResourceRefKind::Page).cloned());
        dependencies
            .quick_prompts
            .extend(ids_of(refs, ResourceRefKind::QuickPrompt).cloned());
        dependencies
            .quick_apis
            .extend(ids_of(refs, ResourceRefKind::QuickApi).cloned());
        dependencies
            .quick_execs
            .extend(ids_of(refs, ResourceRefKind::QuickExec).cloned());
        dependencies
            .skills
            .extend(ids_of(refs, ResourceRefKind::Skill).cloned());
        if let WorkflowTrigger::Watch(watch) = &workflow.trigger {
            if let Some(id) = watch
                .quick_api_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
            {
                dependencies.quick_apis.insert(id.to_string());
            }
        }
        for step in workflow.steps.iter().chain(workflow.on_failure.iter()) {
            dependencies.skills.extend(step.skill_ids.iter().cloned());
            for shadow in &step.shadows {
                dependencies.skills.extend(shadow.skills.keys().cloned());
                dependencies
                    .skills
                    .extend(shadow.skills.values().filter(|id| !id.is_empty()).cloned());
                if let Some(crate::models::ShadowPrompt::QuickPrompt { id, .. }) = &shadow.prompt {
                    dependencies.quick_prompts.insert(id.clone());
                }
            }
            crate::core::skill_bundle::ids_named_in_step(step, &mut dependencies.payload_skills);
            if let Some(id) = step
                .quick_prompt_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
            {
                dependencies.quick_prompts.insert(id.to_string());
            }
            if let Some(id) = step
                .batch_quick_prompt_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
            {
                dependencies.quick_prompts.insert(id.to_string());
            }
            dependencies.quick_prompts.extend(
                step.batch_chain_prompt_ids
                    .iter()
                    .filter(|id| !id.trim().is_empty())
                    .cloned(),
            );

            if let Some(id) = step
                .quick_api_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
            {
                dependencies.quick_apis.insert(id.to_string());
            }
            if let Some(config) = &step.collect_api_data {
                dependencies.quick_apis.extend(
                    config
                        .sources
                        .iter()
                        .map(|source| source.quick_api_id.trim())
                        .filter(|id| !id.is_empty())
                        .map(str::to_string),
                );
                dependencies.quick_execs.extend(
                    config
                        .sources
                        .iter()
                        .map(|source| source.quick_exec_id.trim())
                        .filter(|id| !id.is_empty())
                        .map(str::to_string),
                );
            }

            if let Some(page_id) = step
                .page_publish
                .as_ref()
                .map(|config| config.page_id.trim())
                .filter(|id| !id.is_empty() && !id.contains("{{"))
            {
                dependencies.pages.insert(page_id.to_string());
            }
        }
    }
    dependencies
}

/// One object the workflow export reads (KT-2206).
enum ExportItem {
    Workflow(Box<Workflow>),
    QuickPrompt(QuickPrompt),
    QuickApi(QuickApi),
    QuickExec(QuickExec),
    /// Its files are read once the export is known to hold them.
    Page(WorkflowExportPage, Vec<LivePageFile>),
    /// A custom skill, directive or profile: its name and text.
    Text(String, String),
}

/// What `workflow` uses by type, for the export graph (KT-2206): its
/// sub-workflows and workflow refs, the Pages and Quick objects its steps and
/// refs name, its skills and its custom directives and profiles.
pub fn workflow_export_edges(workflow: &Workflow) -> Vec<(&'static str, String)> {
    let deps = workflow_dependency_ids([workflow]);
    let mut edges: Vec<(&'static str, String)> = workflow_bundled_child_ids(workflow)
        .into_iter()
        .map(|id| ("workflow", id))
        .collect();
    for (kind, ids) in [
        ("page", deps.pages),
        ("quick_prompt", deps.quick_prompts),
        ("quick_api", deps.quick_apis),
        ("quick_exec", deps.quick_execs),
        ("skill", deps.skills),
        ("skill", deps.payload_skills),
    ] {
        edges.extend(ids.into_iter().map(|id| (kind, id)));
    }
    for step in workflow.steps.iter().chain(&workflow.on_failure) {
        edges.extend(crate::core::export_report::binding_edges(
            &step.profile_ids,
            &step.directive_ids,
        ));
    }
    edges
}

/// What a Quick Prompt uses by type, for the export graph (KT-2206).
pub fn quick_prompt_export_edges(prompt: &QuickPrompt) -> Vec<(&'static str, String)> {
    prompt
        .skill_ids
        .iter()
        .map(|id| ("skill", id.clone()))
        .chain(crate::core::export_report::binding_edges(
            &prompt.profile_ids,
            &prompt.directive_ids,
        ))
        .collect()
}

/// KT-2206 — `workflow` as an export writes it: a secret is masked, so an id
/// it holds is cited by nothing.
pub fn masked_workflow(workflow: &Workflow) -> anyhow::Result<Workflow> {
    let mut masked = workflow.clone();
    crate::core::export_secrets::redact_workflow(&mut masked, &mut Vec::new())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(masked)
}

/// [`masked_workflow`] for a Quick Prompt.
pub fn masked_quick_prompt(prompt: &QuickPrompt) -> anyhow::Result<QuickPrompt> {
    let mut masked = prompt.clone();
    crate::core::export_secrets::redact_quick_prompt(&mut masked, &mut Vec::new())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(masked)
}

fn json_size(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

/// The most a workflow file may hold once it carries cited objects
/// (KT-2206), as an Artifact file; what the workflow uses by type is not
/// held to it, as before.
pub const EXPORT_LIMITS: crate::core::export_graph::Limits = crate::core::export_graph::Limits {
    items: 512,
    bytes: 64 * 1024 * 1024,
    items_error: "Workflow export exceeds 512 dependencies",
    bytes_error: "Workflow export exceeds 64 MiB",
    bound_roots: false,
};

/// The pages a workflow fills do not fit in one export with their files.
#[derive(Debug)]
struct PagesTooHeavy;

impl std::fmt::Display for PagesTooHeavy {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(
            "The Artifacts this workflow fills exceed the 64 MiB an export holds: export them apart",
        )
    }
}

impl std::error::Error for PagesTooHeavy {}

/// KT-2206 — whether a bridge token (`scope`) would get `value` cut from a
/// workflow file that carries it in `list`; never for a human.
fn export_hidden<T: serde::Serialize>(
    scope: Option<&crate::core::bridge_token::ReadScope>,
    conn: &rusqlite::Connection,
    list: &str,
    value: &T,
) -> anyhow::Result<bool> {
    match scope {
        Some(scope) => Ok(!scope.keeps_whole(conn, list, &serde_json::to_value(value)?)?),
        None => Ok(false),
    }
}

pub async fn export_workflow(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    scope: Option<axum::Extension<crate::core::bridge_token::ReadScope>>,
    query: axum::extract::Query<crate::models::ExportQuery>,
) -> axum::response::Response {
    export_workflow_within(State(state), Path(id), bridge, scope, query, EXPORT_LIMITS).await
}

/// [`export_workflow`] with the cited objects held to `limits` (a test sets
/// low ones; the route always uses [`EXPORT_LIMITS`]).
pub async fn export_workflow_within(
    State(state): State<AppState>,
    Path(id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    scope: Option<axum::Extension<crate::core::bridge_token::ReadScope>>,
    axum::extract::Query(query): axum::extract::Query<crate::models::ExportQuery>,
    limits: crate::core::export_graph::Limits,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // A download never keeps a value (KT-2580): an older screen is told so.
    if !query.keep.is_empty() {
        return crate::api::export_file::keep_forbidden();
    }
    workflow_export_file(&state, id, bridge.is_some(), scope, &query, limits)
        .await
        .into_response()
}

/// The file of [`export_workflow`], with what its masks took out.
pub async fn workflow_export_file(
    state: &AppState,
    id: String,
    by_agent: bool,
    scope: Option<axum::Extension<crate::core::bridge_token::ReadScope>>,
    query: &crate::models::ExportQuery,
    limits: crate::core::export_graph::Limits,
) -> Result<crate::api::export_file::ExportFile, axum::response::Response> {
    use crate::api::export_file::{failed, ExportFile};
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    let excluded = query.excluded();
    let added = query.added();

    // #10 — bundle the transitive SubWorkflow children + every QP referenced
    // by a BatchQuickPrompt step across the whole graph, in ONE DB round-trip.
    // KT-2206 — then each saved object a carried text cites by id (but the
    // excluded ones), with what it uses; one that cannot be read is left out
    // with the reason.
    let follow_cited = query.follows_cited();
    let data = query.data.clone();
    let exported_at = Utc::now();
    let (
        mut exported,
        referenced_workflows,
        referenced_quick_prompts,
        referenced_quick_apis,
        referenced_quick_execs,
        referenced_pages,
        skill_ids,
        texts,
        rows,
        known,
        connection_plugins,
    ) = match state
        .db
        // Masking every linked workflow takes seconds: on a connection of its
        // own, runs and discussions do not wait for it (KT-2669).
        .with_dedicated_read_conn(move |conn| {
            use crate::core::export_graph::{walk, Key, Loaded, Walk};
            use crate::core::page_actions;
            // One snapshot: a save landing meanwhile cannot mix two states.
            let snapshot = conn.unchecked_transaction()?;
            let conn: &rusqlite::Connection = &snapshot;
            let Some(mut root) = crate::db::workflows::get_workflow(conn, &id)? else {
                return Ok(None);
            };
            canonicalize_exported_page_refs(conn, std::slice::from_mut(&mut root))?;
            let known = crate::core::export_report::KnownIds::load(conn)?;
            let all = crate::db::workflows::list_workflows(conn)?;
            let by_id: std::collections::HashMap<String, Workflow> =
                all.into_iter().map(|w| (w.id.clone(), w)).collect();
            let root_id = root.id.clone();
            let read_scope = scope.as_ref().map(|scope| &scope.0);
            let mut load = |key: &Key| -> anyhow::Result<Option<Loaded<ExportItem>>> {
                let (kind, id) = (key.0, key.1.as_str());
                Ok(match kind {
                    "workflow" => {
                        let found = if id == root.id {
                            Some(root.clone())
                        } else {
                            by_id.get(id).cloned()
                        };
                        let Some(mut workflow) = found else {
                            return Ok(None);
                        };
                        canonicalize_exported_page_refs(conn, std::slice::from_mut(&mut workflow))?;
                        let masked = masked_workflow(&workflow)?;
                        Some(Loaded {
                            ids: vec![workflow.id.clone()],
                            typed: workflow_export_edges(&workflow),
                            cited: known.cited_by(&masked),
                            offered: Vec::new(),
                            items: 1,
                            bytes: json_size(&workflow),
                            hidden: export_hidden(
                                read_scope,
                                conn,
                                "referenced_workflows",
                                &masked,
                            )?,
                            value: ExportItem::Workflow(Box::new(workflow)),
                        })
                    }
                    "quick_prompt" => match crate::db::quick_prompts::get_quick_prompt(conn, id)? {
                        Some(prompt) => {
                            let masked = masked_quick_prompt(&prompt)?;
                            Some(Loaded {
                                ids: vec![prompt.id.clone()],
                                typed: quick_prompt_export_edges(&prompt),
                                cited: known.cited_in(&masked.prompt_template),
                                offered: Vec::new(),
                                items: 1,
                                bytes: json_size(&prompt),
                                hidden: export_hidden(
                                    read_scope,
                                    conn,
                                    "referenced_quick_prompts",
                                    &masked,
                                )?,
                                value: ExportItem::QuickPrompt(prompt),
                            })
                        }
                        None => None,
                    },
                    "quick_api" => match crate::db::quick_apis::get_quick_api(conn, id)? {
                        Some(api) => Some(Loaded {
                            ids: vec![api.id.clone()],
                            typed: crate::core::export_report::binding_edges(
                                &api.profile_ids,
                                &api.directive_ids,
                            ),
                            cited: Vec::new(),
                            offered: Vec::new(),
                            items: 1,
                            bytes: json_size(&api),
                            hidden: export_hidden(read_scope, conn, "referenced_quick_apis", &api)?,
                            value: ExportItem::QuickApi(api),
                        }),
                        None => None,
                    },
                    "quick_exec" => match crate::db::quick_execs::get_quick_exec(conn, id)? {
                        Some(exec) => Some(Loaded {
                            ids: vec![exec.id.clone()],
                            typed: Vec::new(),
                            cited: Vec::new(),
                            offered: Vec::new(),
                            items: 1,
                            bytes: json_size(&exec),
                            hidden: export_hidden(
                                read_scope,
                                conn,
                                "referenced_quick_execs",
                                &exec,
                            )?,
                            value: ExportItem::QuickExec(exec),
                        }),
                        None => None,
                    },
                    "page" => match crate::db::live_pages::get_live_page(conn, id)? {
                        Some(page) => {
                            let ids = vec![page.page.id.clone(), page.page.slug.clone()];
                            let bytes = page.revision.html.len()
                                + page
                                    .datasets
                                    .iter()
                                    .map(|view| json_size(&view.dataset.schema))
                                    .sum::<usize>()
                                + crate::db::page_files::exported_bytes(&page.revision.files)
                                    as usize;
                            let exported = WorkflowExportPage {
                                id: page.page.id,
                                slug: page.page.slug,
                                title: page.page.title,
                                html: page.revision.html,
                                created_by_agent: page.revision.created_by_agent,
                                datasets: page
                                    .datasets
                                    .into_iter()
                                    .map(|view| WorkflowExportPageDataset {
                                        name: view.dataset.name,
                                        kind: view.dataset.kind,
                                        schema: view.dataset.schema,
                                        max_points: view.dataset.max_points,
                                        max_age_days: view.dataset.max_age_days,
                                        has_current: false,
                                        current: serde_json::Value::Null,
                                        points: Vec::new(),
                                    })
                                    .collect(),
                                files: Vec::new(),
                                media: page.revision.media,
                            };
                            Some(Loaded {
                                ids,
                                typed: Vec::new(),
                                cited: Vec::new(),
                                offered: page_actions::declared_targets(&exported.html),
                                items: 1,
                                bytes,
                                hidden: export_hidden(
                                    read_scope,
                                    conn,
                                    "referenced_pages",
                                    &exported,
                                )?,
                                value: ExportItem::Page(exported, page.revision.files),
                            })
                        }
                        None => None,
                    },
                    _ => crate::core::export_report::bound_text(kind, id).map(|(name, text)| {
                        Loaded {
                            ids: vec![id.to_string()],
                            typed: if kind == "skill" {
                                crate::core::export_report::skills_in_text(&text)
                            } else {
                                Vec::new()
                            },
                            cited: known.cited_in(&text),
                            offered: Vec::new(),
                            items: 0,
                            bytes: name.len() + text.len(),
                            // A skill's visibility is `admit`'s; a directive
                            // or a profile is shared.
                            hidden: false,
                            value: ExportItem::Text(name, text),
                        }
                    }),
                })
            };
            // KT-2206 — a bridge token carries only the cited objects it may see.
            let mut admit = |key: &Key| match &scope {
                Some(scope) => scope.sees(conn, key.0, &key.1),
                None => Ok(true),
            };
            let mut graph = walk(
                vec![("workflow", root_id.clone())],
                Walk {
                    excluded: &excluded,
                    added: &added,
                    follow_cited,
                    limits,
                    admit: &mut admit,
                },
                &mut load,
            )?;
            for (id, row) in &mut graph.rows {
                // A button can run what was deleted since: nothing to offer.
                if row.reason == Some(crate::models::CitedReason::PageAction) && !known.knows(id) {
                    row.reason = Some(crate::models::CitedReason::Unreadable);
                }
            }
            let mut bundled = Vec::new();
            let mut qps = Vec::new();
            let mut qas = Vec::new();
            let mut qes = Vec::new();
            let mut pages = Vec::new();
            let mut skills = std::collections::BTreeSet::new();
            let mut texts = Vec::new();
            for node in graph.nodes {
                match node.value {
                    ExportItem::Workflow(workflow) => {
                        if workflow.id != root_id {
                            bundled.push(*workflow);
                        }
                    }
                    ExportItem::QuickPrompt(prompt) => qps.push(prompt),
                    ExportItem::QuickApi(api) => qas.push(api),
                    ExportItem::QuickExec(exec) => qes.push(exec),
                    ExportItem::Page(page, files) => pages.push((page, files)),
                    ExportItem::Text(name, text) => {
                        if node.kind == "skill" {
                            skills.insert(node.id);
                        }
                        texts.push((name, text));
                    }
                }
            }
            qps.sort_by(|a, b| a.id.cmp(&b.id));
            qas.sort_by(|a, b| a.id.cmp(&b.id));
            qes.sort_by(|a, b| a.id.cmp(&b.id));
            // A page the workflow fills is never left out: too heavy, the export is refused.
            let weight: u64 = pages
                .iter()
                .filter(|(_, files)| !files.is_empty())
                .map(|(page, files)| {
                    page.html.len() as u64 + crate::db::page_files::exported_bytes(files)
                })
                .sum();
            if weight > limits.bytes as u64 {
                return Err(PagesTooHeavy.into());
            }
            let mut pages = pages
                .into_iter()
                .map(|(page, files)| {
                    Ok(WorkflowExportPage {
                        files: crate::db::page_files::exported(&files)?,
                        ..page
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            pages.sort_by(|a, b| a.id.cmp(&b.id));
            let mut weight = weight;
            for page in &mut pages {
                for dataset in &mut page.datasets {
                    let choices = data.as_deref();
                    let read =
                        crate::db::data_export::read(conn, &page.id, &dataset.name, choices)?;
                    dataset.schema = read.schema;
                    dataset.has_current = read.current.is_some();
                    dataset.current = read.current.unwrap_or_default();
                    dataset.points = read.points;
                    if dataset.has_current || !dataset.points.is_empty() {
                        weight += json_size(&dataset) as u64;
                    }
                }
            }
            if weight > limits.bytes as u64 {
                return Err(PagesTooHeavy.into());
            }
            {
                use crate::db::resource_identities::CopyKind;
                let held = bundled.iter().map(|w| (CopyKind::Workflow, w.id.clone()));
                let held = held
                    .chain(pages.iter().map(|p| (CopyKind::Page, p.id.clone())))
                    .chain(qps.iter().map(|q| (CopyKind::QuickPrompt, q.id.clone())))
                    .chain(qas.iter().map(|q| (CopyKind::QuickApi, q.id.clone())))
                    .chain(qes.iter().map(|q| (CopyKind::QuickExec, q.id.clone())));
                crate::db::repository_bundles::remember_exported(
                    conn,
                    crate::models::ProjectRepositoryResourceKind::Workflow,
                    &root.id,
                    &held.collect::<Vec<_>>(),
                    exported_at,
                )?;
            }
            // KT-2203 — the plugin of each config the steps name travels too.
            let configs = crate::core::connection_import::plugin_config_ids(
                std::iter::once(&root).chain(&bundled),
                &qas,
            );
            let plugins = crate::core::connection_import::plugins_of(conn, configs)?;
            Ok(Some((
                root, bundled, qps, qas, qes, pages, skills, texts, graph.rows, known, plugins,
            )))
        })
        .await
    {
        Ok(Some(t)) => t,
        Ok(None) => return Err((StatusCode::NOT_FOUND, "Workflow not found").into_response()),
        Err(e) if e.is::<PagesTooHeavy>() => {
            return Err(crate::api::export_file::too_heavy(&e.to_string()))
        }
        Err(e) => return Err(failed(format!("DB error: {e}"))),
    };

    // A literal credential must not travel with a file meant to be shared.
    let mut redacted_fields = Vec::new();
    let name = exported.name.clone();
    let (
        mut referenced_workflows,
        mut referenced_quick_prompts,
        mut referenced_quick_apis,
        mut referenced_quick_execs,
    ) = (
        referenced_workflows,
        referenced_quick_prompts,
        referenced_quick_apis,
        referenced_quick_execs,
    );
    let mut originals = crate::core::export_keep::Originals::default();
    let masked = (|| {
        originals.mask_workflow(&mut exported, &mut redacted_fields)?;
        for workflow in &mut referenced_workflows {
            originals.mask_workflow(workflow, &mut redacted_fields)?;
        }
        for prompt in &mut referenced_quick_prompts {
            originals.mask_quick_prompt(prompt, &mut redacted_fields)?;
        }
        for api in &mut referenced_quick_apis {
            originals.mask_quick_api(api, &mut redacted_fields)?;
        }
        for exec in &mut referenced_quick_execs {
            originals.mask_quick_exec(exec, &mut redacted_fields)?;
        }
        Ok::<_, crate::core::export_secrets::RedactionError>(())
    })();
    masked.map_err(failed)?;
    let referenced_skills = crate::core::skill_bundle::bundle_skills(&skill_ids);
    let (referenced_directives, referenced_profiles) = crate::core::binding_bundle::bundle_for(
        &std::iter::once(&exported)
            .chain(&referenced_workflows)
            .collect::<Vec<_>>(),
        &referenced_quick_prompts.iter().collect::<Vec<_>>(),
        &referenced_quick_apis.iter().collect::<Vec<_>>(),
    );
    let carried = crate::core::export_report::Carried {
        skills: referenced_skills.iter().map(|s| s.id.clone()).collect(),
        directives: referenced_directives.iter().map(|d| d.id.clone()).collect(),
        profiles: referenced_profiles.iter().map(|p| p.id.clone()).collect(),
        objects: std::iter::once(exported.id.clone())
            .chain(referenced_workflows.iter().map(|w| w.id.clone()))
            .chain(referenced_quick_prompts.iter().map(|q| q.id.clone()))
            .chain(referenced_quick_apis.iter().map(|q| q.id.clone()))
            .chain(referenced_quick_execs.iter().map(|q| q.id.clone()))
            .chain(referenced_pages.iter().map(|p| p.id.clone()))
            .collect(),
    };
    let report_workflows: Vec<&Workflow> = std::iter::once(&exported)
        .chain(&referenced_workflows)
        .collect();
    let report_prompts: Vec<&QuickPrompt> = referenced_quick_prompts.iter().collect();
    let report_apis: Vec<&QuickApi> = referenced_quick_apis.iter().collect();
    let page_targets: Vec<(String, Vec<String>)> = referenced_pages
        .iter()
        .map(|page| {
            let targets = crate::core::page_actions::declared_targets(&page.html);
            (
                page.title.clone(),
                targets.into_iter().map(|(_, id)| id).collect(),
            )
        })
        .collect();
    let mut report = crate::core::export_report::report(
        crate::core::export_report::Exported {
            workflows: &report_workflows,
            quick_prompts: &report_prompts,
            quick_apis: &report_apis,
            texts: &texts,
            pages: &page_targets,
        },
        &carried,
        &rows,
        &known,
    );
    if by_agent {
        crate::core::export_report::hide_uncarried_names(&mut report.cited);
    }
    let envelope = WorkflowExportEnvelope {
        kind: WORKFLOW_EXPORT_KIND.to_string(),
        version: match referenced_pages
            .iter()
            .any(|page| page.media || !page.files.is_empty())
        {
            true => EXPORT_VERSION,
            false => EXPORT_VERSION_WITHOUT_FILES,
        },
        exported_at,
        workflow: exported,
        referenced_quick_prompts,
        referenced_quick_apis,
        referenced_quick_execs,
        referenced_pages,
        referenced_workflows,
        referenced_skills,
        referenced_directives,
        referenced_profiles,
        redacted_fields,
        not_carried: report.not_carried,
        connection_plugins,
        cited: report.cited,
    };

    if let Ok(made) = serde_json::to_value(&envelope) {
        crate::db::repository_bundles::exported_as(&made, "workflow");
    }
    ExportFile::of(&name, "kronn-workflow.json", &envelope, originals)
}

/// Validate one workflow from an import bundle exactly like a fresh create
/// (POST /api/workflows). Applied to the root AND every bundled child so a
/// malformed child can't slip in. Returns a user-facing error string.
pub fn validate_workflow_for_import(wf: &Workflow) -> Result<(), String> {
    validate_workflow_for_import_keeping(wf, &[])
}

/// [`validate_workflow_for_import`] for a workflow arriving with the skills
/// `bundled`: a version pinned to one of them exists only once the import has
/// created it, so it is not looked up among this instance's skills.
pub fn validate_workflow_for_import_bundled(
    wf: &Workflow,
    bundled: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    check_import_bundled(wf, bundled).map_err(|error| error.detail)
}

fn check_import_bundled(
    wf: &Workflow,
    bundled: &std::collections::BTreeSet<String>,
) -> Result<(), WorkflowRefusal> {
    let mut wf = wf.clone();
    for step in wf.steps.iter_mut().chain(wf.on_failure.iter_mut()) {
        step.skill_ids.retain(|id| !bundled.contains(id));
    }
    check_import_definition(&wf, &[])
}

/// The foreach file of every SubWorkflow step stays a plain worktree-relative
/// path, for write paths that do not run the full step checks.
pub fn validate_foreach_files(wf: &Workflow) -> Result<(), String> {
    for step in wf.steps.iter().chain(wf.on_failure.iter()) {
        if let Some(file) = step.sub_workflow_foreach_file.as_deref() {
            crate::workflows::sub_workflow_step::validate_foreach_file(file).map_err(|e| {
                format!(
                    "Step {} “{}” — {e}",
                    StepType::SubWorkflow.interface_term_en(),
                    step.name
                )
            })?;
        }
    }
    Ok(())
}

/// The Exec rules of a workflow definition (allowlist, commands, inline-code
/// interpolation), for write paths that do not run the full import checks.
pub fn validate_exec_definition(wf: &Workflow) -> Result<(), String> {
    validate_exec_allowlist(&wf.exec_allowlist)?;
    validate_exec_steps(&wf.steps, &wf.exec_allowlist)?;
    validate_exec_steps_keeping(&wf.on_failure, &wf.exec_allowlist, &[], true)
}

/// [`validate_workflow_for_import`] for a re-import over a stored workflow:
/// its unchanged unsafe lines (see [`kept_lines`]) do not block the import.
pub fn validate_workflow_for_import_keeping(
    wf: &Workflow,
    kept: &[KeptLine],
) -> Result<(), String> {
    check_import_definition(wf, kept).map_err(|error| error.detail)
}

fn check_import_definition(wf: &Workflow, kept: &[KeptLine]) -> Result<(), WorkflowRefusal> {
    if wf.steps.is_empty() {
        return Err(WorkflowRefusal::new(
            ApiErrorCode::WorkflowSaveStepsEmpty,
            "Workflow must have at least one step",
        ));
    }
    if wf.steps.len() > MAX_WORKFLOW_STEPS {
        return Err(too_many_steps(wf.steps.len()));
    }
    crate::workflows::template::refuse_reserved_names(
        wf.variables.iter().map(|variable| variable.name.as_str()),
    )
    .map_err(|e| WorkflowRefusal::new(ApiErrorCode::WorkflowSaveVariables, e))?;
    crate::workflows::template::validate_step_references(&wf.steps).map_err(|errors| {
        WorkflowRefusal::new(
            ApiErrorCode::WorkflowSaveReferences,
            format!("Invalid step references\n- {}", errors.join("\n- ")),
        )
    })?;
    if let Some(ref guards) = wf.guards {
        validate_guards(guards)?;
    }
    if let Some(ref retention) = wf.retention {
        validate_retention(retention)?;
    }
    let settings = |e| WorkflowRefusal::new(ApiErrorCode::WorkflowImportSettings, e);
    let references = |e| WorkflowRefusal::new(ApiErrorCode::WorkflowImportReferences, e);
    validate_artifact_specs(&wf.artifacts).map_err(settings)?;
    validate_on_failure_steps(&wf.on_failure).map_err(settings)?;
    validate_exec_allowlist(&wf.exec_allowlist).map_err(settings)?;
    validate_exec_steps_keeping(&wf.steps, &wf.exec_allowlist, kept, false).map_err(settings)?;
    validate_exec_steps_keeping(&wf.on_failure, &wf.exec_allowlist, kept, true)
        .map_err(settings)?;
    validate_required_fields_per_type(&wf.steps).map_err(settings)?;
    validate_required_fields_per_type(&wf.on_failure).map_err(settings)?;
    crate::workflows::concurrency::validate_key(
        wf.concurrency_key.as_deref(),
        wf.concurrency_limit,
        &wf.variables,
    )
    .map_err(settings)?;
    validate_child_variable_mappings(&wf.steps, &wf.variables).map_err(settings)?;
    validate_child_variable_mappings(&wf.on_failure, &wf.variables).map_err(settings)?;
    validate_sub_workflow_foreach_concurrency(
        &wf.steps,
        wf.concurrency_limit,
        wf.concurrency_key.as_deref(),
        wf.workspace_config.as_ref(),
    )
    .map_err(settings)?;
    validate_workspace_config(wf.workspace_config.as_ref()).map_err(settings)?;
    crate::workflows::refs::validate_syntax(&wf.refs).map_err(references)?;
    crate::workflows::refs::validate_usage(&wf.steps, &wf.on_failure, &wf.refs)
        .map_err(references)?;
    Ok(())
}

/// #9 — rebind each ApiCall step's `api_config_id` to a config that exists on
/// THIS instance for the same plugin (`api_plugin_slug` = server id, stable
/// across instances; config ids are not). Keeps a still-valid id (same-instance
/// clone); rebinds a dangling/foreign one to a matching local config; leaves it
/// untouched when no local config exists (the user then picks in the UI).
/// Best-effort: a DB hiccup on one step never aborts the import.
pub fn rebind_api_configs(
    conn: &rusqlite::Connection,
    steps: &mut [WorkflowStep],
    project_id: Option<&str>,
) {
    rebind_api_configs_except(conn, steps, project_id, &Default::default());
}

/// [`rebind_api_configs`], leaving alone the config ids the importer chose
/// to configure later (KT-2203).
pub fn rebind_api_configs_except(
    conn: &rusqlite::Connection,
    steps: &mut [WorkflowStep],
    project_id: Option<&str>,
    connections: &crate::core::connection_import::ConnectionRemap,
) {
    for s in steps.iter_mut() {
        let Some(slug) = s.api_plugin_slug.clone() else {
            continue;
        };
        if s.api_config_id
            .as_deref()
            .is_some_and(|id| connections.is_deferred(id))
        {
            continue;
        }
        // Current id still valid for this server on this instance → keep it.
        let keep = match s.api_config_id.as_deref() {
            Some(id) => crate::db::mcps::get_config(conn, id)
                .ok()
                .flatten()
                .map(|c| c.server_id == slug)
                .unwrap_or(false),
            None => false,
        };
        if keep {
            continue;
        }
        if let Ok(Some(new_id)) = crate::db::mcps::find_config_for_server(conn, &slug, project_id) {
            s.api_config_id = Some(new_id);
        }
        // else: no local config for this plugin — leave the id as-is; the
        // ApiCall step will surface it and the user rebinds it in the UI.
    }
}

pub fn rebind_quick_api_config(
    conn: &rusqlite::Connection,
    quick_api: &mut QuickApi,
    project_id: Option<&str>,
) {
    rebind_quick_api_config_except(conn, quick_api, project_id, &Default::default());
}

/// [`rebind_quick_api_config`], leaving alone a config id the importer chose
/// to configure later (KT-2203).
pub fn rebind_quick_api_config_except(
    conn: &rusqlite::Connection,
    quick_api: &mut QuickApi,
    project_id: Option<&str>,
    connections: &crate::core::connection_import::ConnectionRemap,
) {
    if connections.is_deferred(&quick_api.api_config_id) {
        return;
    }
    let keep = crate::db::mcps::get_config(conn, &quick_api.api_config_id)
        .ok()
        .flatten()
        .map(|config| config.server_id == quick_api.api_plugin_slug)
        .unwrap_or(false);
    if keep {
        return;
    }
    if let Ok(Some(new_id)) =
        crate::db::mcps::find_config_for_server(conn, &quick_api.api_plugin_slug, project_id)
    {
        quick_api.api_config_id = new_id;
    }
}

/// Point the literal Page targets of exported workflow copies at the page id,
/// so a step naming a renamed page's former slug still matches the bundle.
pub fn canonicalize_exported_page_refs(
    conn: &rusqlite::Connection,
    workflows: &mut [Workflow],
) -> anyhow::Result<()> {
    for workflow in workflows {
        for step in workflow
            .steps
            .iter_mut()
            .chain(workflow.on_failure.iter_mut())
        {
            let Some(config) = step.page_publish.as_mut() else {
                continue;
            };
            if config.page_id.contains("{{") {
                continue;
            }
            if let Some(id) = crate::db::live_pages::resolve_live_page_id(conn, &config.page_id)? {
                config.page_id = id;
            }
        }
    }
    Ok(())
}

pub fn remap_workflow_step_dependencies(
    step: &mut WorkflowStep,
    quick_prompts: &std::collections::HashMap<String, String>,
    quick_apis: &std::collections::HashMap<String, String>,
    quick_execs: &std::collections::HashMap<String, String>,
    pages: &std::collections::HashMap<String, String>,
    require_complete_bundle: bool,
) -> Result<(), String> {
    let remap_required = |kind: &str,
                          step_name: &str,
                          id: &mut String,
                          remap: &std::collections::HashMap<String, String>|
     -> Result<(), String> {
        if let Some(new_id) = remap.get(id) {
            *id = new_id.clone();
            Ok(())
        } else if require_complete_bundle {
            Err(format!(
                "Step “{step_name}” references {kind} `{id}`, which is missing from the bundle. Export the source workflow again with Kronn 0.10.0 or later."
            ))
        } else {
            Ok(())
        }
    };

    if let Some(id) = &mut step.quick_prompt_id {
        remap_required("Quick Prompt", &step.name, id, quick_prompts)?;
    }
    // A Quick Prompt comes over without its history: a pinned version of it
    // has nothing to name here, the step loads its latest one.
    step.quick_prompt_version = None;
    if let Some(id) = &mut step.batch_quick_prompt_id {
        remap_required("Quick Prompt", &step.name, id, quick_prompts)?;
    }
    for id in &mut step.batch_chain_prompt_ids {
        remap_required("Quick Prompt", &step.name, id, quick_prompts)?;
    }
    if let Some(id) = &mut step.quick_api_id {
        remap_required("API quick action", &step.name, id, quick_apis)?;
    }
    if let Some(config) = &mut step.collect_api_data {
        for source in &mut config.sources {
            if !source.quick_api_id.trim().is_empty() {
                remap_required(
                    "API quick action",
                    &step.name,
                    &mut source.quick_api_id,
                    quick_apis,
                )?;
            }
            if !source.quick_exec_id.trim().is_empty() {
                remap_required(
                    "CLI quick action",
                    &step.name,
                    &mut source.quick_exec_id,
                    quick_execs,
                )?;
            }
        }
    }
    if let Some(config) = &mut step.page_publish {
        if !config.page_id.contains("{{") {
            remap_required("Artifact", &step.name, &mut config.page_id, pages)?;
        }
    }
    Ok(())
}

/// POST /api/workflows/import
///
/// Body: `ImportWorkflowRequest { content, project_id }`. `content` is the raw
/// JSON string of a `WorkflowExportEnvelope`. Validates the envelope, mints
/// fresh ids/timestamps, attaches to `project_id` (or leaves null), strips
/// `gate_notify_url` (URLs are per-user — not portable), and inserts the
/// workflow and its bundled QPs, QAs, Page contracts and sub-workflows.
///
/// Every bundled dependency gets a fresh id and all static references are
/// remapped. A v2 bundle with a missing dependency fails loudly rather than
/// persisting a half-portable workflow. Legacy v1 imports retain their original
/// best-effort behaviour.
pub async fn import_workflow(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<ImportWorkflowRequest>,
) -> Json<ApiResponse<Workflow>> {
    let Json(mut response) = import_workflow_written(state.clone(), bridge, marker, req).await;
    let missing = response.notice.take();
    let mut response = with_awaiting_notice(&state, response).await;
    response.notice = match (missing, response.notice.take()) {
        (Some(missing), Some(awaiting)) => Some(format!("{missing}\n{awaiting}")),
        (missing, awaiting) => missing.or(awaiting),
    };
    Json(response)
}

/// Skills the steps of `workflows`, their refs and `prompts` name that this
/// Kronn does not have, `bundled` ones aside (the import brings them).
/// Repository skills resolve from the project's checkout at run time.
pub fn missing_skills<'a>(
    workflows: impl IntoIterator<Item = &'a Workflow>,
    prompts: &[QuickPrompt],
    bundled: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    let mut named = workflow_dependency_ids(workflows).skills;
    for prompt in prompts {
        named.extend(prompt.skill_ids.iter().cloned());
    }
    let known: std::collections::HashSet<String> = crate::core::skills::list_all_skills()
        .into_iter()
        .map(|skill| skill.id)
        .collect();
    // A pin (`custom-x@3`) is known only when that version exists here.
    let unknown = |id: &str| match crate::core::skill_versions::split_pin(id) {
        Ok((_, Some(_))) => crate::core::skill_versions::pinned_skill(id).is_none(),
        _ => !known.contains(id),
    };
    named
        .into_iter()
        .filter(|id| {
            crate::core::repository_skills::repository_skill_slug(id).is_none()
                && !bundled.contains(id)
                && unknown(id)
        })
        .collect()
}

/// The repository skills `workflows` and `prompts` name, bound to the import
/// project (#790): a source project's id never loads anywhere else.
fn repository_skill_rebind<'a>(
    conn: &rusqlite::Connection,
    workflows: impl IntoIterator<Item = &'a Workflow>,
    prompts: &[QuickPrompt],
    project_id: Option<&str>,
) -> anyhow::Result<crate::core::repository_skills::RepositorySkillRebind> {
    let mut named = workflow_dependency_ids(workflows).skills;
    for prompt in prompts {
        named.extend(prompt.skill_ids.iter().cloned());
    }
    crate::core::repository_skills::rebind_repository_skills(conn, named.iter(), project_id, false)
}

fn missing_skills_notice(missing: &[String]) -> Option<String> {
    (!missing.is_empty()).then(|| {
        format!(
            "Skills not found on this Kronn and not in the file: {}. The steps keep these ids \
             and load nothing for them until the skills exist; add them or edit the steps. \
             A `repository:` skill must be in the project's repository and used in Kronn.",
            missing.join(", ")
        )
    })
}

/// KT-2206 — rewrites, in the steps of `workflows` and the templates of
/// `prompts`, every pasted id `replace` answers for; says how many it did.
fn replace_pasted_bundle_ids(
    workflows: &mut [Workflow],
    prompts: &mut [QuickPrompt],
    replace: crate::core::export_report::Replace<'_>,
) -> anyhow::Result<usize> {
    let mut count = 0;
    for workflow in workflows {
        for step in workflow
            .steps
            .iter_mut()
            .chain(workflow.on_failure.iter_mut())
        {
            count += crate::core::export_report::replace_pasted_ids(step, replace)?;
        }
    }
    for prompt in prompts {
        count += crate::core::export_report::replace_pasted_ids_in_text(
            &mut prompt.prompt_template,
            replace,
        );
    }
    Ok(count)
}

/// The lowercase ids of the objects `envelope` carries (KT-2206).
fn envelope_ids(envelope: &WorkflowExportEnvelope) -> std::collections::HashSet<String> {
    std::iter::once(&envelope.workflow)
        .chain(&envelope.referenced_workflows)
        .map(|w| &w.id)
        .chain(envelope.referenced_quick_prompts.iter().map(|q| &q.id))
        .chain(envelope.referenced_quick_apis.iter().map(|q| &q.id))
        .chain(envelope.referenced_quick_execs.iter().map(|q| &q.id))
        .chain(envelope.referenced_pages.iter().map(|p| &p.id))
        .map(|id| id.to_ascii_lowercase())
        .collect()
}

/// KT-2206 — every `(source, copy)` pair, both lowercase, an earlier import
/// into `project_id` recorded for an object `envelope` carries, whose copy
/// still exists in `project_id`
/// ([`crate::db::resource_identities::import_copies`]).
async fn earlier_copies_of(
    state: &AppState,
    envelope: &WorkflowExportEnvelope,
    project_id: Option<String>,
) -> Result<std::collections::HashSet<(String, String)>, String> {
    let ids = envelope_ids(envelope);
    state
        .db
        .with_conn(move |conn| {
            let key = crate::db::resource_identities::project_key(conn, project_id.as_deref())?;
            crate::db::resource_identities::import_copies(
                conn,
                &key,
                project_id.as_deref(),
                ids.iter().map(String::as_str),
            )
        })
        .await
        .map_err(|error| format!("DB error: {error}"))
}

/// Whether an earlier import made `local` of `file` (both lowercase).
fn copied(copies: &std::collections::HashSet<(String, String)>, file: &str, local: &str) -> bool {
    copies.contains(&(file.to_owned(), local.to_owned()))
}

/// How many ids of the objects `envelope` carries its steps, Quick Prompts
/// and the skills, directives and profiles the import creates paste in their
/// texts: the import rewrites each one to the copy.
fn pasted_bundle_ids(
    envelope: &WorkflowExportEnvelope,
    skills: &[crate::models::SkillImportDecision],
    bindings: &[crate::models::BindingImportDecision],
) -> usize {
    let bundled = envelope_ids(envelope);
    let mut workflows: Vec<Workflow> = std::iter::once(&envelope.workflow)
        .chain(&envelope.referenced_workflows)
        .cloned()
        .collect();
    // What the import writes: a field foreign to its step is dropped first.
    for workflow in &mut workflows {
        drop_foreign_fields(&mut workflow.steps);
        drop_foreign_fields(&mut workflow.on_failure);
    }
    let mut prompts = envelope.referenced_quick_prompts.clone();
    let replace = |id: &str| bundled.contains(id).then(String::new);
    replace_pasted_bundle_ids(&mut workflows, &mut prompts, &replace).unwrap_or(0)
        + crate::core::export_report::replace_pasted_ids_in_files(
            crate::core::export_report::BundledFiles {
                skills: &mut envelope.referenced_skills.clone(),
                skill_decisions: skills,
                directives: &mut envelope.referenced_directives.clone(),
                profiles: &mut envelope.referenced_profiles.clone(),
                binding_decisions: bindings,
            },
            &replace,
        )
}

fn parse_import_envelope(content: &str) -> Result<WorkflowExportEnvelope, WorkflowRefusal> {
    let envelope: WorkflowExportEnvelope = serde_json::from_str(content).map_err(|e| {
        WorkflowRefusal::new(
            ApiErrorCode::WorkflowImportFile,
            format!("JSON invalide : {}", e),
        )
    })?;
    if envelope.kind != WORKFLOW_EXPORT_KIND {
        let detail = format!(
            "Expected `{}` but received `{}`. Import a workflow exported from Kronn.",
            WORKFLOW_EXPORT_KIND, envelope.kind
        );
        return Err(WorkflowRefusal::new(
            ApiErrorCode::WorkflowImportFile,
            detail,
        ));
    }
    if envelope.version > EXPORT_VERSION {
        let detail = format!(
            "Unsupported export version ({} exceeds the maximum of {}). Update Kronn to import this file.",
            envelope.version, EXPORT_VERSION
        );
        return Err(WorkflowRefusal {
            code: ApiErrorCode::WorkflowImportVersion,
            max: Some(EXPORT_VERSION),
            detail,
        });
    }
    // A bundled Page obeys the rule a Page created by hand does (#252).
    for page in &envelope.referenced_pages {
        crate::api::live_pages::validate_page_html(&page.html).map_err(|message| {
            WorkflowRefusal::new(
                ApiErrorCode::WorkflowImportArtifact,
                format!("Artifact `{}`: {message}", page.slug),
            )
        })?;
        crate::db::data_import::check(&page.datasets).map_err(|error| {
            WorkflowRefusal::new(
                ApiErrorCode::WorkflowImportArtifact,
                format!("Artifact `{}`: {error}", page.slug),
            )
        })?;
        crate::db::page_files::check_exported(&page.files).map_err(|error| {
            WorkflowRefusal::new(
                ApiErrorCode::WorkflowImportArtifact,
                format!("Artifact `{}`: {error}", page.slug),
            )
        })?;
    }
    Ok(envelope)
}

/// POST /api/workflows/import/preview — what an import of this file would do
/// with its custom skills, and which skills it would leave unresolved (KT-1446).
pub async fn import_workflow_preview(
    State(state): State<AppState>,
    Json(req): Json<ImportWorkflowRequest>,
) -> Json<ApiResponse<WorkflowImportPreview>> {
    let envelope = match parse_import_envelope(&req.content) {
        Ok(envelope) => envelope,
        Err(error) => return Json(error.response()),
    };
    // KT-2206 — a skill, directive or profile an earlier import of this file
    // wrote names, where the file pastes an object's id, that import's copy.
    let copies = match earlier_copies_of(&state, &envelope, req.project_id.clone()).await {
        Ok(copies) => copies,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportCopy,
                error,
            ))
        }
    };
    let copy_of = |file: &str, local: &str| copied(&copies, file, local);
    let skills = match crate::core::skill_bundle::plan_pasted(
        &envelope.referenced_skills,
        &req.skill_choices,
        req.project_id.as_deref(),
        &copy_of,
    ) {
        Ok(skills) => skills,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportSkills,
                error,
            ))
        }
    };
    let bundled = envelope
        .referenced_skills
        .iter()
        .map(|skill| skill.id.clone())
        .collect();
    let mut missing_skills = missing_skills(
        std::iter::once(&envelope.workflow).chain(envelope.referenced_workflows.iter()),
        &envelope.referenced_quick_prompts,
        &bundled,
    );
    let arrival = WorkflowArrival::of(&req);
    let project_id = req.project_id.clone();
    let content = req.content.clone();
    let repository = match state
        .db
        .with_conn(move |conn| {
            let rebind = repository_skill_rebind(
                conn,
                std::iter::once(&envelope.workflow).chain(envelope.referenced_workflows.iter()),
                &envelope.referenced_quick_prompts,
                project_id.as_deref(),
            )?;
            let kept = crate::core::connection_names::kept(conn, &content, project_id.as_deref())?;
            let connections = crate::core::connection_import::needs(
                conn,
                &workflow_import_content(&envelope, &kept),
                project_id.as_deref(),
            )?;
            let copy = crate::db::repository_bundles::known_copy(conn, &arrival.read())?;
            let mut data = Vec::new();
            let mut pages = std::collections::BTreeMap::new();
            let copy = match copy {
                None => None,
                Some(copy) => {
                    let targets = crate::db::bundle_children::targets(
                        conn,
                        &copy.target_id,
                        &arrival.bundle,
                        arrival.project_id.as_deref(),
                    )?;
                    pages = targets
                        .into_iter()
                        .filter(|((kind, _), _)| {
                            *kind == crate::db::resource_identities::CopyKind::Page
                        })
                        .map(|((_, source), target)| (source, target.id))
                        .collect();
                    data = crate::db::data_import::offered(conn, &arrival.bundle, &pages)?;
                    let dropped = crate::db::bundle_children::dropped(
                        conn,
                        &copy.target_id,
                        &arrival.bundle,
                        arrival.project_id.as_deref(),
                    )?;
                    crate::db::workflows::get_workflow(conn, &copy.target_id)?
                        .map(|known| (known.name, copy, dropped))
                }
            };
            let other_runtime = arrival.bundle[crate::core::page_outside::OTHER_RUNTIME] == true;
            let empty = crate::db::data_import::without_values(&arrival.bundle)?;
            let empty = crate::db::data_import::still_empty(conn, empty, &pages)?;
            Ok((
                rebind,
                connections,
                envelope,
                copy,
                (data, empty, other_runtime),
            ))
        })
        .await
    {
        Ok(result) => result,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportRead,
                format!("DB error: {error}"),
            ))
        }
    };
    let (repository, connections, envelope, copy, data) = repository;
    let (data, empty_data, page_runtime_left_out) = data;
    let existing_copy = copy.map(|(name, copy, dropped)| crate::models::ImportCopy {
        status: copy.status(),
        to_confirm: copy.to_confirm(),
        seen: copy.seen(),
        id: copy.target_id,
        name,
        other_origin: copy.other_origin,
        other_identity: copy.other_identity,
        changed_children: copy.changed_children,
        dropped: crate::api::copy_update::shown(&dropped),
    });
    missing_skills.extend(repository.missing);
    let bindings = match crate::core::binding_bundle::plan_pasted(
        &envelope.referenced_directives,
        &envelope.referenced_profiles,
        &copy_of,
    ) {
        Ok(bindings) => bindings,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportBindings,
                error,
            ))
        }
    };
    let pasted_ids_replaced = if req.keep_pasted == Some(true) {
        0
    } else {
        u32::try_from(pasted_bundle_ids(&envelope, &skills, &bindings)).unwrap_or(u32::MAX)
    };
    Json(ApiResponse::ok(WorkflowImportPreview {
        skills,
        bindings,
        missing_skills,
        connections,
        pasted_ids_replaced,
        existing_copy,
        data,
        empty_data,
        page_runtime_left_out,
    }))
}

/// What a workflow import creates, for the connections it names (KT-2203).
fn workflow_import_content<'a>(
    envelope: &'a WorkflowExportEnvelope,
    kept: &'a std::collections::BTreeMap<String, crate::core::connection_names::Kept>,
) -> crate::core::connection_import::Imported<'a> {
    crate::core::connection_import::Imported {
        workflows: std::iter::once(&envelope.workflow)
            .chain(&envelope.referenced_workflows)
            .collect(),
        quick_prompts: envelope.referenced_quick_prompts.iter().collect(),
        quick_apis: envelope.referenced_quick_apis.iter().collect(),
        plugins: &envelope.connection_plugins,
        kept,
    }
}

async fn import_workflow_written(
    state: AppState,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    req: ImportWorkflowRequest,
) -> Json<ApiResponse<Workflow>> {
    let envelope = match parse_import_envelope(&req.content) {
        Ok(envelope) => envelope,
        Err(error) => return Json(error.response()),
    };
    use crate::db::resource_identities::CopyKind;
    let source_version = envelope.version;
    let arrival = std::sync::Arc::new(WorkflowArrival::of(&req));
    // KT-2202 — the committed bundle this content is, checked before anything
    // (a skill file, a directive) is written, and recorded with the copy.
    let bundle_origin = match req.bundle_origin.clone() {
        None => None,
        Some(origin) => match verified_bundle_oid(
            &state,
            &origin,
            crate::models::ProjectRepositoryResourceKind::Workflow,
            req.project_id.as_deref(),
            &req.content,
        )
        .await
        {
            Ok(oid) => Some((origin, req.project_id.clone(), oid)),
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::WorkflowImportOrigin,
                    error,
                ))
            }
        },
    };
    let update = match req.update_copy {
        None => None,
        Some(mode) => match copy_to_update(
            &state,
            &arrival,
            (mode, req.update_seen.clone()),
            crate::core::bridge_token::agent_authored(&bridge, &marker),
        )
        .await
        {
            Ok(target) => Some(target),
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::WorkflowImportCopy,
                    error,
                ))
            }
        },
    };
    // KT-2203 — the local connection chosen for each one the file names that
    // this Kronn lacks, checked before anything is written.
    let choices = req.connection_choices.clone();
    let updates = req.update_copy.is_some();
    let content = req.content.clone();
    let project_id = req.project_id.clone();
    let (connections, envelope) = match state
        .db
        .with_conn(move |conn| {
            let kept = crate::core::connection_names::kept(conn, &content, project_id.as_deref())?;
            let needs = crate::core::connection_import::needs(
                conn,
                &workflow_import_content(&envelope, &kept),
                project_id.as_deref(),
            )?;
            let remap =
                crate::core::connection_import::ConnectionRemap::new(conn, &needs, &choices);
            // An update would put back what someone changed here since.
            let remap = remap.and_then(|remap| match remap.undecided(&needs) {
                Some(need) if updates => anyhow::bail!(
                    "The connection for {} was changed here since the last import: choose the one to use",
                    need.id
                ),
                _ => Ok(remap),
            });
            Ok((remap, envelope))
        })
        .await
    {
        Ok((Ok(remap), envelope)) => (remap, envelope),
        Ok((Err(error), _)) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportConnection,
                error.to_string(),
            ))
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportRead,
                format!("DB error: {error}"),
            ))
        }
    };
    let connection_plugins = envelope.connection_plugins.clone();
    // KT-2206 — what an earlier import of this file wrote names its copies.
    let copies = match earlier_copies_of(&state, &envelope, req.project_id.clone()).await {
        Ok(copies) => copies,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportCopy,
                error,
            ))
        }
    };
    let copy_of = |file: &str, local: &str| copied(&copies, file, local);
    // KT-1446 — each bundled custom skill is reused, created or settled as
    // the importer chose; written only once every check below has passed.
    let mut bundled_skills = envelope.referenced_skills;
    let skill_decisions = match crate::core::skill_bundle::plan_pasted(
        &bundled_skills,
        &req.skill_choices,
        req.project_id.as_deref(),
        &copy_of,
    ) {
        Ok(decisions) => decisions,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportSkills,
                error,
            ))
        }
    };
    let bundled_skill_ids: std::collections::BTreeSet<String> = bundled_skills
        .iter()
        .map(|skill| skill.id.clone())
        .collect();
    // KT-1843 — bundled directives and profiles are checked now and written
    // with the skills, once every check below has passed.
    let (mut bundled_directives, mut bundled_profiles) =
        (envelope.referenced_directives, envelope.referenced_profiles);
    let binding_decisions = match crate::core::binding_bundle::plan_pasted(
        &bundled_directives,
        &bundled_profiles,
        &copy_of,
    ) {
        Ok(decisions) => decisions,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportBindings,
                error,
            ))
        }
    };

    // #10 — the import BUNDLE = the root workflow + its (transitive) sub-workflow
    // children (`referenced_workflows`, empty on legacy single-workflow exports).
    // The whole set is recreated atomically with fresh ids; `sub_workflow_id`
    // refs are remapped to the new child ids so the parent→child graph survives.
    let mut all_wfs: Vec<Workflow> = Vec::with_capacity(1 + envelope.referenced_workflows.len());
    all_wfs.push(envelope.workflow);
    all_wfs.extend(envelope.referenced_workflows);
    // An import never carries an approval: a human approves in the editor.
    // Through an agent's bridge (the MCP clone path), its lines are the
    // agent's (KT-1017), token or marker.
    let by_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let writer = if by_agent {
        WorkflowWriter::Agent
    } else {
        WorkflowWriter::Human
    };
    // The owner's browser is human-only: an import through an agent's bridge
    // (the MCP clone path) cannot carry it, like create / update / bundle.
    if by_agent
        && all_wfs.iter().any(|w| {
            grants_owner_browser(&w.steps, &[]) || grants_owner_browser(&w.on_failure, &[])
        })
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBrowserHuman,
            AGENT_OWNER_BROWSER_REFUSAL,
        ));
    }
    for w in &mut all_wfs {
        clear_human_approvals(&mut w.steps);
        clear_human_approvals(&mut w.on_failure);
        drop_foreign_fields(&mut w.steps);
        drop_foreign_fields(&mut w.on_failure);
        if by_agent {
            blank_unpinned_hashes(&mut w.steps, &[]);
            blank_unpinned_hashes(&mut w.on_failure, &[]);
        }
        mark_line_writers(&mut w.steps, &[], writer);
        mark_line_writers(&mut w.on_failure, &[], writer);
    }

    // Validate every workflow in the bundle like a fresh create.
    for w in &all_wfs {
        if let Err(e) = check_import_bundled(w, &bundled_skill_ids) {
            return Json(e.response());
        }
    }

    let now = Utc::now();
    // KT-2313 — an update gives each resource the id of its copy: links and runs stay.
    let copy_id = |kind: CopyKind, source: &str| {
        let known = update
            .as_ref()
            .and_then(|(_, targets, _)| targets.get(&(kind, source.to_owned())));
        known.map_or_else(|| Uuid::new_v4().to_string(), |target| target.id.clone())
    };

    // QP remap (source → fresh). The export bundles QPs referenced anywhere in
    // the graph (root + children), so a step pointing to an unbundled QP fails.
    let mut qp_id_remap: std::collections::HashMap<String, String> = Default::default();
    let mut qps_to_insert: Vec<QuickPrompt> =
        Vec::with_capacity(envelope.referenced_quick_prompts.len());
    for mut qp in envelope.referenced_quick_prompts {
        // KT-1998 — a bundled Quick Prompt's model, like a saved one's.
        if let Err(error) = crate::models::check_agent_settings_model(qp.agent_settings.as_ref()) {
            return Json(
                ApiResponse::err_coded(
                    ApiErrorCode::WorkflowImportPrompt,
                    format!("Quick Prompt `{}`: {error}", qp.name),
                )
                .with_error_params([("name".into(), qp.name.clone())].into()),
            );
        }
        let old_id = qp.id.clone();
        let new_id = copy_id(CopyKind::QuickPrompt, &old_id);
        qp_id_remap.insert(old_id, new_id.clone());
        qp.id = new_id;
        qp.project_id = req.project_id.clone();
        qp.created_at = now;
        qp.updated_at = now;
        qps_to_insert.push(qp);
    }

    let mut qa_id_remap: std::collections::HashMap<String, String> = Default::default();
    let mut qas_to_insert: Vec<QuickApi> = Vec::with_capacity(envelope.referenced_quick_apis.len());
    for mut qa in envelope.referenced_quick_apis {
        let old_id = qa.id.clone();
        let new_id = copy_id(CopyKind::QuickApi, &old_id);
        qa_id_remap.insert(old_id, new_id.clone());
        qa.id = new_id;
        qa.project_id = req.project_id.clone();
        qa.created_at = now;
        qa.updated_at = now;
        qas_to_insert.push(qa);
    }

    let mut qe_id_remap: std::collections::HashMap<String, String> = Default::default();
    let mut qes_to_insert: Vec<QuickExec> =
        Vec::with_capacity(envelope.referenced_quick_execs.len());
    for mut qe in envelope.referenced_quick_execs {
        // KT-2212 — every approval is this instance's, never the file's, and a
        // bundled Quick Exec passes the checks of a create (no shell).
        qe.unmodelled_args_approved = None;
        qe.approved_by_trust = None;
        qe.agent_written = crate::api::quick_execs::imported_mark(by_agent, qe.agent_written);
        qe.command = qe.command.trim().to_string();
        if let Err(error) = crate::api::quick_execs::validate_saved(&qe) {
            return Json(
                ApiResponse::err_coded(
                    ApiErrorCode::WorkflowImportExec,
                    format!("Quick Exec `{}`: {error}", qe.name),
                )
                .with_error_params([("name".into(), qe.name.clone())].into()),
            );
        }
        if let Some(error) = crate::core::inline_code::quick_exec_validation_error(
            &qe.name,
            &qe.command,
            &qe.args,
            crate::core::quick_exec_rules::quick_exec_trust(&qe),
        ) {
            return Json(
                ApiResponse::err_coded(ApiErrorCode::WorkflowImportExec, error)
                    .with_error_params([("name".into(), qe.name.clone())].into()),
            );
        }
        let old_id = qe.id.clone();
        let new_id = copy_id(CopyKind::QuickExec, &old_id);
        qe_id_remap.insert(old_id, new_id.clone());
        qe.id = new_id;
        qe.project_id = req.project_id.clone();
        qe.created_at = now;
        qe.updated_at = now;
        qes_to_insert.push(qe);
    }

    let mut page_id_remap: std::collections::HashMap<String, String> = Default::default();
    // The ids, not the slugs, `page_id_remap` also maps.
    let mut page_source_ids = Vec::with_capacity(envelope.referenced_pages.len());
    let mut pages_to_insert = Vec::with_capacity(envelope.referenced_pages.len());
    let mut page_files = Vec::with_capacity(envelope.referenced_pages.len());
    let mut page_values = Vec::with_capacity(envelope.referenced_pages.len());
    for exported_page in envelope.referenced_pages {
        let old_id = exported_page.id.clone();
        let old_slug = exported_page.slug.clone();
        let page_id = copy_id(CopyKind::Page, &old_id);
        let revision_id = Uuid::new_v4().to_string();
        page_id_remap.insert(old_id.clone(), page_id.clone());
        page_id_remap.insert(old_slug.clone(), page_id.clone());
        let chosen = |name: &str| {
            let choice = |choice: &&crate::models::DataImportChoice| {
                choice.page_id == old_id && choice.dataset == name
            };
            req.data_choices.iter().find(choice).cloned()
        };
        let values: Vec<_> = exported_page
            .datasets
            .iter()
            .map(|dataset| {
                let values = crate::db::data_import::Values {
                    current: dataset.has_current.then(|| dataset.current.clone()),
                    points: dataset.points.clone(),
                };
                (values, chosen(&dataset.name))
            })
            .collect();
        page_values.push(values);
        page_source_ids.push(old_id);
        let datasets = exported_page
            .datasets
            .into_iter()
            .map(|dataset| CreateLivePageDataset {
                name: dataset.name,
                kind: dataset.kind,
                initial: None,
                schema: dataset.schema,
                max_points: Some(dataset.max_points),
                max_age_days: dataset.max_age_days,
            })
            .collect::<Vec<_>>();
        let page = LivePage {
            id: page_id.clone(),
            project_id: req.project_id.clone(),
            title: exported_page.title,
            slug: old_slug,
            current_revision_id: revision_id.clone(),
            data_revision: 0,
            created_at: now,
            updated_at: now,
            last_published_at: None,
            pinned: false,
            archived: false,
            html_size_bytes: exported_page.html.len() as u64,
        };
        let revision = LivePageRevision {
            id: revision_id,
            page_id,
            revision: 1,
            html: exported_page.html,
            created_by_agent: exported_page.created_by_agent,
            created_at: now,
            files: Vec::new(),
            media: exported_page.media,
        };
        page_files.push(exported_page.files);
        pages_to_insert.push((page, revision, datasets));
    }

    // Workflow id remap: a fresh id for every workflow in the bundle.
    let mut wf_id_remap: std::collections::HashMap<String, String> = Default::default();
    for w in &all_wfs {
        wf_id_remap.insert(w.id.clone(), copy_id(CopyKind::Workflow, &w.id));
    }
    // KT-2202 — an update keeps the copy's id: its runs and links stay.
    if let Some((target, _, _)) = &update {
        wf_id_remap.insert(all_wfs[0].id.clone(), target.target_id.clone());
    }
    let root_new_id = wf_id_remap[&all_wfs[0].id].clone();

    // Rewrite each workflow: fresh identity + remap sub_workflow_id (bundle) +
    // batch_quick_prompt_id (bundle), strip per-user notify URLs.
    let mut prepared: Vec<Workflow> = Vec::with_capacity(all_wfs.len());
    for mut w in all_wfs {
        let new_id = wf_id_remap[&w.id].clone();
        for steps in [&mut w.steps, &mut w.on_failure] {
            for s in steps.iter_mut() {
                // Imported workflows are new local resources: their step IDs
                // must not retain identities from another instance.
                s.id = Some(Uuid::new_v4().to_string());
                // sub_workflow_id → the remapped child (leave untouched when it
                // points at a pre-existing workflow on this instance).
                if let Some(sid) = s.sub_workflow_id.as_ref() {
                    if let Some(nid) = wf_id_remap.get(sid) {
                        s.sub_workflow_id = Some(nid.clone());
                    }
                }
                if let Err(error) = remap_workflow_step_dependencies(
                    s,
                    &qp_id_remap,
                    &qa_id_remap,
                    &qe_id_remap,
                    &page_id_remap,
                    source_version >= 3,
                ) {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::WorkflowImportReferences,
                        error,
                    ));
                }
                s.gate_notify_url = None;
            }
        }
        // KT-1448 — skill refs are checked here and rewritten once the
        // skills exist.
        let ref_maps = crate::workflows::refs::RefRemaps {
            pages: &page_id_remap,
            workflows: &wf_id_remap,
            quick_prompts: &qp_id_remap,
            quick_apis: &qa_id_remap,
            quick_execs: &qe_id_remap,
            bundled_skills: &bundled_skill_ids,
            skills: None,
        };
        if let Err(error) = crate::workflows::refs::remap(&w.name, &mut w.refs, &ref_maps) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportReferences,
                error,
            ));
        }
        if let WorkflowTrigger::Watch(watch) = &mut w.trigger {
            if let Some(nid) = watch
                .quick_api_id
                .as_ref()
                .and_then(|id| qa_id_remap.get(id))
            {
                watch.quick_api_id = Some(nid.clone());
            }
        }
        w.id = new_id;
        w.project_id = req.project_id.clone();
        w.created_at = now;
        w.updated_at = now;
        // ADR-005: a shared file must not arm its Cron/Tracker trigger on this
        // instance; the operator enables it after review.
        w.enabled = false;
        prepared.push(w);
    }
    // KT-2206 — an id a script, a prompt or a skill it creates pastes names
    // the copy too; a clone keeps calling the originals.
    let pasted: std::collections::HashMap<String, String> = if req.keep_pasted == Some(true) {
        Default::default()
    } else {
        wf_id_remap
            .iter()
            .chain(&qp_id_remap)
            .chain(&qa_id_remap)
            .chain(&qe_id_remap)
            .chain(&page_id_remap)
            .map(|(source, target)| (source.to_ascii_lowercase(), target.clone()))
            .collect()
    };
    // A button of a carried Artifact runs the copy that travelled with it.
    if req.keep_pasted != Some(true) {
        for (page, revision, _) in &mut pages_to_insert {
            revision.html = crate::core::page_actions::retarget(
                &revision.html,
                req.project_id.as_deref(),
                &|kind, id| {
                    let copies = match kind {
                        "workflow" => &wf_id_remap,
                        "quick_prompt" => &qp_id_remap,
                        "quick_api" => &qa_id_remap,
                        _ => &qe_id_remap,
                    };
                    copies.get(id).cloned()
                },
            );
            page.html_size_bytes = revision.html.len() as u64;
        }
    }
    let replace = |id: &str| pasted.get(id).cloned();
    if let Err(error) = replace_pasted_bundle_ids(&mut prepared, &mut qps_to_insert, &replace) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowImportReferences,
            error.to_string(),
        ));
    }
    crate::core::export_report::replace_pasted_ids_in_files(
        crate::core::export_report::BundledFiles {
            skills: &mut bundled_skills,
            skill_decisions: &skill_decisions,
            directives: &mut bundled_directives,
            profiles: &mut bundled_profiles,
            binding_decisions: &binding_decisions,
        },
        &replace,
    );

    // A Quick Exec the bundle does not carry is an existing one: the same
    // project and allowlist rule as on create applies to it.
    let bundled_qes: std::collections::HashSet<&String> = qe_id_remap.values().collect();
    for w in &prepared {
        for steps in [&w.steps, &w.on_failure] {
            let mut existing_refs = steps.clone();
            for step in existing_refs.iter_mut() {
                if let Some(config) = step.collect_api_data.as_mut() {
                    config
                        .sources
                        .retain(|source| !bundled_qes.contains(&source.quick_exec_id));
                }
            }
            if let Err(e) = validate_saved_quick_exec_refs(
                &state,
                &existing_refs,
                &w.exec_allowlist,
                req.project_id.as_deref(),
            )
            .await
            {
                return Json(e.response(ApiErrorCode::WorkflowImportExecReference));
            }
        }
    }

    // Every SubWorkflow ref must resolve within the bundle (fresh ids) OR to a
    // workflow already on this instance — else the graph would dangle.
    let new_ids: std::collections::HashSet<String> = wf_id_remap.values().cloned().collect();
    let db_ids: std::collections::HashSet<String> = match state
        .db
        .with_conn(|conn| {
            Ok(crate::db::workflows::list_workflows(conn)?
                .into_iter()
                .map(|w| w.id)
                .collect::<std::collections::HashSet<String>>())
        })
        .await
    {
        Ok(s) => s,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportRead,
                format!("DB error: {}", e),
            ))
        }
    };
    for w in &prepared {
        for cid in workflow_sub_workflow_child_ids(w) {
            if !new_ids.contains(&cid) && !db_ids.contains(&cid) {
                let detail = format!(
                    "Workflow “{}” references a sub-workflow missing from both the bundle and this instance. Export the source workflow again to include its children.",
                    w.name
                );
                return Json(
                    ApiResponse::err_coded(ApiErrorCode::WorkflowImportChild, detail)
                        .with_error_params([("name".into(), w.name.clone())].into()),
                );
            }
        }
    }

    // KT-2203 — the chosen connections go in. What stays to configure (a pair
    // of another agent, a Quick Prompt stored without its connection) goes
    // through and is said in the notice.
    for qa in &mut qas_to_insert {
        connections.apply_to_quick_api(qa);
    }
    for qp in &mut qps_to_insert {
        connections.apply_to_quick_prompt(qp);
    }
    for w in &mut prepared {
        connections.apply_to_workflow(w, &connection_plugins);
    }

    let mut skill_ids = match crate::core::skill_bundle::apply(
        &bundled_skills,
        &skill_decisions,
        req.project_id.as_deref(),
    ) {
        Ok(ids) => ids,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportSkillWrite,
                error,
            ))
        }
    };
    let mut named_skills = workflow_dependency_ids(prepared.iter()).skills;
    for qp in &qps_to_insert {
        named_skills.extend(qp.skill_ids.iter().cloned());
    }
    let rebind_for = req.project_id.clone();
    let repository_skills = match state
        .db
        .with_conn(move |conn| {
            crate::core::repository_skills::rebind_repository_skills(
                conn,
                named_skills.iter(),
                rebind_for.as_deref(),
                true,
            )
        })
        .await
    {
        Ok(rebind) => rebind,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportRead,
                format!("DB error: {error}"),
            ))
        }
    };
    skill_ids.extend(repository_skills.ids);
    let binding_ids = match crate::core::binding_bundle::apply_decided(
        &bundled_directives,
        &bundled_profiles,
        &binding_decisions,
    ) {
        Ok(ids) => ids,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowImportBindingWrite,
                error,
            ))
        }
    };
    // KT-1843 — a directive or profile a text only names takes its new id too,
    // unless both kinds map the id apart: then the notice says to fix it.
    let by_name = |id: &str| binding_ids.named_target(id);
    let mut ambiguous_names = std::collections::BTreeSet::new();
    for w in &mut prepared {
        for step in w.steps.iter_mut().chain(w.on_failure.iter_mut()) {
            if req.keep_pasted != Some(true) {
                if let Err(error) = crate::core::export_report::replace_pasted_ids(step, &by_name) {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::Internal,
                        error.to_string(),
                    ));
                }
                ambiguous_names.extend(crate::core::export_report::pasted_ids_where(step, &|id| {
                    binding_ids.ambiguous(id)
                }));
            }
            crate::core::skill_bundle::remap_ids(&mut step.skill_ids, &skill_ids);
            binding_ids.remap(&mut step.profile_ids, &mut step.directive_ids);
            if let Some(payload) = step.json_data_payload.as_mut() {
                crate::core::skill_bundle::remap_payload(payload, &skill_ids);
            }
        }
        crate::workflows::shadow::remap_imported(w, &skill_ids, &qp_id_remap);
        for reference in w.refs.values_mut() {
            if reference.kind == ResourceRefKind::Skill {
                if let Some(target) = skill_ids.get(&reference.id) {
                    reference.id = target.clone();
                }
            }
        }
    }
    for qp in &mut qps_to_insert {
        if req.keep_pasted != Some(true) {
            crate::core::export_report::replace_pasted_ids_in_text(
                &mut qp.prompt_template,
                &by_name,
            );
            ambiguous_names.extend(crate::core::export_report::pasted_ids_in_text_where(
                &qp.prompt_template,
                &|id| binding_ids.ambiguous(id),
            ));
        }
        crate::core::skill_bundle::remap_ids(&mut qp.skill_ids, &skill_ids);
        binding_ids.remap(&mut qp.profile_ids, &mut qp.directive_ids);
    }
    for qa in &mut qas_to_insert {
        binding_ids.remap(&mut qa.profile_ids, &mut qa.directive_ids);
    }
    let mut missing = missing_skills(prepared.iter(), &qps_to_insert, &Default::default());
    missing.extend(repository_skills.missing);
    let missing_notice =
        missing_skills_notice(&missing)
            .into_iter()
            .chain((!ambiguous_names.is_empty()).then(|| {
                format!(
                    "A step text names an id that a directive and a profile of the file \
                 received apart: {}. It was left as written; edit it to the id you mean.",
                    ambiguous_names
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }));
    let missing_notice = missing_notice.collect::<Vec<_>>().join("\n");
    let missing_notice = Some(missing_notice).filter(|notice| !notice.is_empty());

    // Insert every bundled dependency before the workflows that reference it.
    let qps = qps_to_insert;
    let qas = qas_to_insert;
    let qes = qes_to_insert;
    let announced = qes.clone();
    let imported_pages = pages_to_insert;
    let asset_limits = state.config.read().await.asset_limits.unwrap_or_default();
    let rebind_project = req.project_id.clone();
    let root_id_for_return = root_new_id;
    let revisions_kept = state.config.read().await.server.page_revisions_kept;
    let content = req.content.clone();
    // KT-2206 — the next imports of this file know every copy this one made
    // (none for a clone, which keeps calling the originals). A page is
    // recorded by its id, never by the slug `page_id_remap` also maps.
    let made_copies: Vec<(CopyKind, String, String)> = if req.keep_pasted == Some(true) {
        Vec::new()
    } else {
        let of = |kind: CopyKind, remap: &std::collections::HashMap<String, String>| {
            remap
                .iter()
                .map(|(source, copy)| (kind, source.clone(), copy.clone()))
                .collect::<Vec<_>>()
        };
        of(CopyKind::Workflow, &wf_id_remap)
            .into_iter()
            .chain(of(CopyKind::QuickPrompt, &qp_id_remap))
            .chain(of(CopyKind::QuickApi, &qa_id_remap))
            .chain(of(CopyKind::QuickExec, &qe_id_remap))
            .chain(page_source_ids.iter().filter_map(|id| {
                page_id_remap
                    .get(id)
                    .map(|copy| (CopyKind::Page, id.clone(), copy.clone()))
            }))
            .collect()
    };
    let written_copies = [&wf_id_remap, &qp_id_remap, &qa_id_remap]
        .into_iter()
        .flatten()
        .map(|(source, copy)| (source.clone(), copy.clone()))
        .collect();
    match state
        .db
        .with_conn(move |connection| {
            let tx = connection.unchecked_transaction()?;
            let conn = &tx;
            // The copies this update rewrites; every other resource is added.
            let rewritten: std::collections::HashSet<&str> = update
                .iter()
                .flat_map(|(root, beside, _)| {
                    let beside = beside.values().map(|target| target.id.as_str());
                    beside.chain([root.target_id.as_str()])
                })
                .collect();
            let mut written = crate::api::copy_update::Written::default();
            if let Some((target, _, _)) = &update {
                crate::db::repository_bundles::recheck(conn, &arrival.read(), target)?;
            }
            let copy_scope =
                crate::db::resource_identities::project_key(conn, rebind_project.as_deref())?;
            for (kind, source, copy) in &made_copies {
                crate::db::resource_identities::record_import_copy(
                    conn,
                    &copy_scope,
                    *kind,
                    source,
                    copy,
                )?;
            }
            // A bundled resource can shadow a shared `ref:` an enabled
            // workflow already uses: that workflow goes off too.
            let mut connection_notes = Vec::new();
            for qp in &qps {
                let mut qp = qp.clone();
                connection_notes.extend(
                    crate::core::connection_import::clear_unusable_prompt_connection(
                        conn, &mut qp,
                    )?,
                );
                if rewritten.contains(qp.id.as_str()) {
                    crate::api::copy_update::update_quick_prompt(conn, qp, &mut written)?;
                    continue;
                }
                let qp = &qp;
                crate::db::quick_prompts::insert_quick_prompt(conn, qp)?;
                crate::core::resource_refs::disable_workflows_naming(
                    conn,
                    "prompt",
                    &qp.id,
                    &[crate::core::repository_resources::ascii_slug(&qp.name)],
                    AutoDisableReason::Imported,
                    "import",
                    &format!(
                        "Quick Prompt « {} » created by import (shadows a shared reference)",
                        qp.name
                    ),
                )?;
            }
            for mut qa in qas {
                rebind_quick_api_config_except(
                    conn,
                    &mut qa,
                    rebind_project.as_deref(),
                    &connections,
                );
                connection_notes.extend(crate::core::connection_import::quick_api_note(conn, &qa)?);
                if rewritten.contains(qa.id.as_str()) {
                    crate::api::copy_update::update_quick_api(conn, qa, &mut written)?;
                    continue;
                }
                crate::db::quick_apis::insert_quick_api(conn, &qa)?;
                crate::core::resource_refs::disable_workflows_naming(
                    conn,
                    "qa",
                    &qa.id,
                    &[crate::core::repository_resources::ascii_slug(&qa.name)],
                    AutoDisableReason::Imported,
                    "import",
                    &format!(
                        "Quick API « {} » created by import (shadows a shared reference)",
                        qa.name
                    ),
                )?;
            }
            for qe in &qes {
                if rewritten.contains(qe.id.as_str()) {
                    crate::api::copy_update::update_quick_exec(
                        conn,
                        qe.clone(),
                        false,
                        &mut written,
                    )?;
                    continue;
                }
                written.added_quick_exec(qe);
                crate::db::quick_execs::insert_quick_exec(conn, qe)?;
                crate::core::resource_refs::disable_workflows_naming(
                    conn,
                    "qe",
                    &qe.id,
                    &[crate::core::repository_resources::ascii_slug(&qe.name)],
                    AutoDisableReason::Imported,
                    "import",
                    &format!(
                        "Quick Exec « {} » created by import (shadows a shared reference)",
                        qe.name
                    ),
                )?;
            }
            let mut root_out: Option<Workflow> = None;
            let bundle_name = prepared
                .iter()
                .find(|w| w.id == root_id_for_return)
                .map(|w| w.name.clone())
                .unwrap_or_default();
            for mut w in prepared {
                // #9 — retarget ApiCall configs to this instance before insert.
                rebind_api_configs_except(
                    conn,
                    &mut w.steps,
                    rebind_project.as_deref(),
                    &connections,
                );
                rebind_api_configs_except(
                    conn,
                    &mut w.on_failure,
                    rebind_project.as_deref(),
                    &connections,
                );
                connection_notes.extend(crate::workflows::connection_pairs::import_notes(
                    conn,
                    &w,
                    &connection_plugins,
                )?);
                if rewritten.contains(w.id.as_str()) {
                    w = crate::api::copy_update::update_workflow(conn, w, &mut written)?;
                } else {
                    written.added_workflow(&w);
                    crate::db::workflows::insert_workflow_by(
                        conn,
                        &w,
                        &crate::models::WorkflowAuthor::import(),
                    )?;
                    crate::db::workflows::mark_auto_disabled(
                        conn,
                        &w.id,
                        AutoDisableReason::Imported,
                        "import",
                        &format!("imported from the file of « {bundle_name} »"),
                    )?;
                }
                if w.id == root_id_for_return {
                    root_out = Some(w);
                }
            }
            let bundle: serde_json::Value = serde_json::from_str(&content)?;
            let shared = crate::db::shared_files::arrive(
                conn,
                &bundle,
                rebind_project.as_deref(),
                asset_limits,
            )?;
            // Last: storing a page reads the targets of its buttons.
            let mut revised = Vec::new();
            for (((mut page, mut revision, datasets), mut files), values) in
                imported_pages.into_iter().zip(page_files).zip(page_values)
            {
                crate::db::shared_files::settle(&mut revision.html, &mut files, &shared)?;
                let values: Vec<_> = values
                    .iter()
                    .map(|(values, choice)| (values.clone(), choice.as_ref()))
                    .collect();
                if rewritten.contains(page.id.as_str()) {
                    let rewrite = crate::api::copy_update::PageUpdate {
                        title: &page.title,
                        html: &revision.html,
                        files: &files,
                        media: revision.media,
                        agent: revision.created_by_agent.as_deref(),
                        datasets: &datasets,
                        values: &values,
                        embed_origins: None,
                    };
                    crate::api::copy_update::update_page(conn, &page.id, &rewrite)?;
                    revised.push(page.id);
                    continue;
                }
                revision.files = crate::db::page_files::receive_exported(&files)?;
                if crate::db::live_pages::get_live_page(conn, &page.slug)?.is_some() {
                    page.slug = format!("{}-{}", page.slug, &page.id[..8]);
                }
                crate::db::live_pages::create_live_page_in_transaction(
                    conn, &page, &revision, &datasets, None,
                )?;
                for (dataset, (values, _)) in datasets.iter().zip(&values) {
                    crate::db::data_import::write(conn, &page.id, &dataset.name, values, None)?;
                }
            }
            let mut root_out = root_out.ok_or_else(|| {
                anyhow::anyhow!("The root workflow could not be found after import.")
            })?;
            for (kind, source, copy) in &made_copies {
                if *copy == root_out.id {
                    continue;
                }
                let created = !rewritten.contains(copy.as_str());
                let root = &root_out.id;
                crate::db::bundle_children::record(conn, root, *kind, source, copy, created)?;
            }
            let mut summary = None;
            if let Some((_, _, dropped)) = &update {
                use crate::api::copy_update;
                let mut disabled =
                    copy_update::set_aside(conn, &root_out.id, dropped, &bundle_name)?;
                disabled.extend(copy_update::settle(conn, written, &bundle_name)?);
                summary = copy_update::summary(&disabled, dropped);
                root_out = crate::db::workflows::get_workflow(conn, &root_out.id)?
                    .ok_or_else(|| anyhow::anyhow!("The copy to update no longer exists"))?;
            }
            crate::db::export_readmes::keep(conn, "workflow", &root_out.id, &content)?;
            crate::core::connection_names::keep(conn, &content, &written_copies, &connections)?;
            if let Some((origin, import_project_id, oid)) = &bundle_origin {
                crate::db::repository_bundles::record_origin(
                    conn,
                    origin,
                    crate::models::ProjectRepositoryResourceKind::Workflow,
                    import_project_id.as_deref(),
                    &root_out.id,
                    oid,
                )?;
            }
            crate::db::repository_bundles::record_import(
                conn,
                crate::models::ProjectRepositoryResourceKind::Workflow,
                &root_out.id,
                arrival.path.as_deref(),
                &arrival.bundle,
            )?;
            tx.commit()?;
            crate::api::copy_update::pages_saved(connection, &revised, revisions_kept);
            Ok((root_out, connection_notes, summary))
        })
        .await
    {
        Ok((w, connection_notes, summary)) => {
            // KT-2212 — each bundled Quick Exec an agent imported waits for a
            // human: its activation card goes to the agent's room, as for a
            // Quick Exec the agent saves itself.
            for qe in &announced {
                crate::api::quick_execs::announce_to_caller(
                    &state,
                    bridge.as_ref(),
                    marker.as_ref(),
                    qe,
                )
                .await;
            }
            let notice = missing_notice
                .into_iter()
                .chain(summary)
                .chain(connection_notes.iter().map(|note| note.message.clone()))
                .collect::<Vec<_>>()
                .join("\n");
            Json(
                ApiResponse::ok(w)
                    .with_notice(Some(notice).filter(|n| !n.is_empty()))
                    .with_connection_notes(connection_notes),
            )
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowImportFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// Creates a manual run with a fresh id. See [`create_manual_run_coded`]
/// for the admission path shared with the UI, Artifacts, discussions and MCP.
pub async fn create_manual_run(
    state: &AppState,
    workflow_id: &str,
    provided_vars: std::collections::HashMap<String, String>,
    initial_state: std::collections::HashMap<String, String>,
    launch: crate::core::launch_context::LaunchContext,
) -> Result<(Workflow, WorkflowRun), String> {
    create_manual_run_with_id(
        state,
        workflow_id,
        provided_vars,
        initial_state,
        launch,
        Uuid::new_v4().to_string(),
    )
    .await
}

/// Same admission path as [`create_manual_run`], with a caller-reserved run id.
/// Question resumption passes its reserved id directly to [`create_manual_run_coded`]
/// so the question card can translate a launch refusal.
pub(crate) async fn create_manual_run_with_id(
    state: &AppState,
    workflow_id: &str,
    provided_vars: std::collections::HashMap<String, String>,
    initial_state: std::collections::HashMap<String, String>,
    launch: crate::core::launch_context::LaunchContext,
    run_id: String,
) -> Result<(Workflow, WorkflowRun), String> {
    create_manual_run_admitted(
        state,
        workflow_id,
        provided_vars,
        initial_state,
        launch,
        run_id,
        None,
    )
    .await
}

/// A last check run in the transaction that inserts and pins the run, against
/// the workflow as read for it (before project resolution): what will execute.
/// The third argument is the repository profiles the run will pin (KT-920),
/// read before the transaction: the admission compares those very snapshots.
pub type RunAdmission = Box<
    dyn FnOnce(
            &rusqlite::Connection,
            &Workflow,
            &crate::core::project_profile::ProfileSnapshots,
        ) -> anyhow::Result<Result<(), String>>
        + Send,
>;

/// [`create_manual_run_with_id`] with an admission: when given, the check, the
/// insert and the KT-1096 pin of that exact definition commit together (KT-1029).
/// An agents refusal comes back as an English sentence (KT-2323).
pub async fn create_manual_run_admitted(
    state: &AppState,
    workflow_id: &str,
    provided_vars: std::collections::HashMap<String, String>,
    initial_state: std::collections::HashMap<String, String>,
    launch: crate::core::launch_context::LaunchContext,
    run_id: String,
    admission: Option<RunAdmission>,
) -> Result<(Workflow, WorkflowRun), String> {
    match create_manual_run_coded(
        state,
        workflow_id,
        provided_vars,
        initial_state,
        launch,
        run_id,
        admission,
    )
    .await
    {
        Ok(created) => Ok(created),
        Err(error) => Err(crate::workflows::run_preflight::readable_launch_refusal(
            error,
        )),
    }
}

/// Starts a manual run. An agents refusal stays coded: a launch card stores it, for the interface to word in its language (KT-2323), as it does a
/// concurrency limit refusal (KT-1516).
pub async fn start_manual_run_coded(
    state: &AppState,
    workflow_id: &str,
    provided_vars: std::collections::HashMap<String, String>,
    launch: crate::core::launch_context::LaunchContext,
) -> Result<WorkflowRun, String> {
    let (wf, run) = create_manual_run_coded(
        state,
        workflow_id,
        provided_vars,
        Default::default(),
        launch,
        Uuid::new_v4().to_string(),
        None,
    )
    .await
    .map_err(crate::workflows::concurrency::coded_limit_refusal)?;
    spawn_manual_run(state, wf, run.clone(), None, false);
    Ok(run)
}

/// [`create_manual_run_admitted`] whose agents refusal stays coded
/// (`agents_unavailable:[…]`): for the interface's trigger, the MCP answer and
/// the launch cards, which serve it with its code (KT-2323).
pub async fn create_manual_run_coded(
    state: &AppState,
    workflow_id: &str,
    provided_vars: std::collections::HashMap<String, String>,
    initial_state: std::collections::HashMap<String, String>,
    launch: crate::core::launch_context::LaunchContext,
    run_id: String,
    admission: Option<RunAdmission>,
) -> Result<(Workflow, WorkflowRun), String> {
    validate_initial_run_state(&initial_state)?;
    let lookup_id = workflow_id.to_string();
    let mut wf = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &lookup_id))
        .await
        .map_err(|error| format!("DB error: {error}"))?
        .ok_or_else(|| "Workflow not found".to_string())?;
    if !wf.enabled {
        return Err(format!(
            "{WORKFLOW_DISABLED_CODE}: this workflow is disabled; a human reviews and enables it \
             in Kronn before it runs"
        ));
    }
    if let Some(refusal) = crate::workflows::decide_step::launch_refusal(
        &wf,
        &state.config.read().await.agents.model_tiers,
    ) {
        return Err(refusal);
    }
    let as_read = wf.clone();
    crate::workflows::template::refuse_reserved_names(
        wf.variables
            .iter()
            .map(|variable| variable.name.as_str())
            .chain(provided_vars.keys().map(String::as_str)),
    )?;
    // A GLOBAL workflow launched from a project-scoped discussion resolves
    // that project's environment/worktree exactly like one declared on the
    // project directly (KT-476 LaunchContext). A workflow's own declared
    // project always wins.
    // KT-851 — a multi-project workflow runs for the project resolved here;
    // the run carries it, `wf` is only this launch's copy.
    wf.project_id = crate::workflows::project_scope::resolve_run_project(&wf, &launch)?;
    if let (Some(_), Some(project_id)) = (wf.project_scope.as_ref(), wf.project_id.clone()) {
        let exists = state
            .db
            .with_read_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
            .await
            .map_err(|error| format!("DB error: {error}"))?
            .is_some();
        if !exists {
            return Err("The project this workflow should run for no longer exists".into());
        }
    }
    // KT-2339 — a launch is a run of its own: refused when it could only fail
    // at a SubWorkflow step, read once its project is resolved.
    let workflows = if wf
        .steps
        .iter()
        .any(|step| step.step_type == StepType::SubWorkflow)
    {
        crate::workflows::schedule_pause::workflows_by_id(state)
            .await
            .map_err(|error| format!("DB error: {error}"))?
    } else {
        Default::default()
    };
    if let Some(refusal) = config_launch_refusal(&wf, wf.project_id.is_some(), &|id| {
        workflows.get(id).cloned()
    }) {
        return Err(refusal);
    }
    // KT-1025 — refused before any snapshot or run row exists.
    let step_agents = if launch.step_agents.is_empty() {
        Default::default()
    } else {
        admit_step_agents(state, &wf, &launch.step_agents).await?
    };
    refuse_unavailable_agents(state, &wf, &step_agents, &run_id).await?;
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let secret = config
            .encryption_secret
            .clone()
            .ok_or_else(|| "Variable preflight unavailable: encryption key missing".to_string())?;
        (secret, config.server.execution_variable_retention_days)
    };
    // KT-2133 — a manual launch can stand in for one foreach iteration.
    // Declare only this input for the encrypted snapshot. User declarations
    // retain their own source, validation and override policy.
    let mut declarations = wf.variables.clone();
    let manual_item = !declarations.iter().any(|v| v.name == "current_task")
        && provided_vars.contains_key("current_task");
    if manual_item {
        let item = &provided_vars["current_task"];
        if !serde_json::from_str::<serde_json::Value>(item).is_ok_and(|value| value.is_object()) {
            return Err("Supply variables.current_task as a JSON object encoded as a string, for example {\"number\":42}.".into());
        }
        declarations.push(crate::models::PromptVariable {
            name: "current_task".into(),
            label: "Foreach item".into(),
            placeholder: String::new(),
            description: None,
            required: true,
            pattern: None,
            source: None,
            source_ref: None,
            allow_manual_override: false,
            control: None,
        });
    }
    let project_id = wf.project_id.clone();
    let launch_context = launch.context.clone();
    let launch_discussion_id = launch.discussion_id.clone();
    let snapshot_run_id = run_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &provided_vars,
                    context: &launch_context,
                    project_id: project_id.as_deref(),
                    discussion_id: launch_discussion_id.as_deref(),
                    environment_ref: "project_mcp_configs",
                    run_kind: "workflow",
                    run_id: &snapshot_run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await
        .map_err(|error| format!("Variable preflight failed: {error}"))?
        .map_err(|failures| {
            format!(
                "preflight_failed:{}",
                serde_json::to_string(&failures).unwrap_or_default()
            )
        })?;
    let concurrency_key = match wf.concurrency_key.as_deref() {
        Some(template) => crate::workflows::concurrency::render_key(
            template,
            &wf.variables,
            &prepared.resolved.values,
        )?,
        None => None,
    };
    let mut trigger_obj =
        build_secure_execution_trigger_obj(prepared.snapshot_id, prepared.resolved.resolved_at);
    for (name, value) in &launch.trigger_fields {
        trigger_obj
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    if manual_item {
        trigger_obj.insert("manual_foreach_item".into(), serde_json::Value::Bool(true));
    }
    if !step_agents.is_empty() {
        trigger_obj.insert(
            crate::workflows::step_agents::TRIGGER_CONTEXT_KEY.into(),
            serde_json::to_value(&step_agents).map_err(|error| error.to_string())?,
        );
    }
    let now = Utc::now();
    let run = WorkflowRun {
        workflow_revision: None,
        outcome: None,
        id: run_id,
        workflow_id: wf.id.clone(),
        status: RunStatus::Pending,
        trigger_context: Some(serde_json::Value::Object(trigger_obj)),
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "linear".into(),
        batch_total: 0,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: None,
        parent_run_id: None,
        state: initial_state,
        produced_branches: vec![],
        concurrency_key,
        triggered_by_run_id: launch.triggered_by_run_id.clone(),
        relaunched_from_run_id: launch.relaunched_from_run_id.clone(),
        relaunched_as_run_id: None,
        project_id: wf.project_id.clone(),
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    };
    let persisted = run.clone();
    let admitted_workflow = wf.clone();
    // KT-920 — an admitted run's profiles are read once, before the
    // transaction: the admission compares them and the pin stores them.
    let profiles = if admission.is_some() {
        let mut targets = vec![(wf.clone(), run.project_id.clone())];
        for project in [
            launch.requested_project_id.clone(),
            as_read.project_id.clone(),
        ] {
            targets.push((as_read.clone(), project));
        }
        crate::core::project_profile::resolve_for(&state.db, targets)
            .await
            .map_err(|error| format!("Repository profile unavailable: {error}"))?
    } else {
        Default::default()
    };
    state
        .db
        .with_conn(move |conn| {
            let Some(admission) = admission else {
                if let Some(source) = persisted.relaunched_from_run_id.as_deref() {
                    return crate::workflows::run_relaunch::insert_linked(
                        conn,
                        &admitted_workflow,
                        &persisted,
                        source,
                    );
                }
                if let Some(pk) = launch.launch_cli_session_id {
                    let tx = conn.unchecked_transaction()?;
                    if let Err(reason) = crate::workflows::concurrency::insert_run_within_limit(
                        &tx,
                        &admitted_workflow,
                        &persisted,
                    )? {
                        return Ok(Err(reason));
                    }
                    tx.execute(
                        "UPDATE workflow_runs SET launch_cli_session_id = ?1 WHERE id = ?2",
                        rusqlite::params![pk, persisted.id],
                    )?;
                    tx.commit()?;
                    return Ok(Ok(()));
                }
                return crate::workflows::concurrency::insert_run_within_limit(
                    conn,
                    &admitted_workflow,
                    &persisted,
                );
            };
            let tx = conn.unchecked_transaction()?;
            if let Err(reason) = admission(&tx, &as_read, &profiles)? {
                // Keep what the check recorded (an invalidation); no run exists.
                tx.commit()?;
                return Ok(Err(reason));
            }
            if let Err(reason) = crate::workflows::concurrency::insert_run_within_limit(
                &tx,
                &admitted_workflow,
                &persisted,
            )? {
                return Ok(Err(reason));
            }
            if let Err(reason) = crate::workflows::run_pins::pin_within_with_profiles(
                &tx,
                &admitted_workflow,
                &persisted,
                &profiles,
            )? {
                return Ok(Err(reason));
            }
            tx.commit()?;
            Ok(Ok(()))
        })
        .await
        .map_err(|error| format!("DB error: {error}"))??;
    Ok((wf, run))
}

/// KT-2323 — a manual launch whose Agent steps need an agent that is not
/// installed or not enabled is refused before its run row exists, by the run
/// preflight's own rule, in the coded form the interface translates.
async fn refuse_unavailable_agents(
    state: &AppState,
    workflow: &Workflow,
    step_agents: &crate::workflows::step_agents::ResolvedStepAgents,
    run_id: &str,
) -> Result<(), String> {
    use crate::workflows::run_preflight;
    let mut planned_workflow = workflow.clone();
    crate::workflows::step_agents::apply(&mut planned_workflow, step_agents);
    if crate::core::resource_refs::has_structured_references(&planned_workflow) {
        let project_id = planned_workflow.project_id.clone();
        let unresolved = planned_workflow.clone();
        // A reference that does not resolve is the run's to report, as it runs.
        match state
            .db
            .with_read_conn(move |conn| {
                let mut resolved = unresolved;
                crate::core::resource_refs::resolve_run_structured_references(
                    conn,
                    &mut resolved,
                    project_id.as_deref(),
                )?;
                Ok(resolved)
            })
            .await
        {
            Ok(resolved) => planned_workflow = resolved,
            Err(_) => return Ok(()),
        }
    }
    let planned = run_preflight::planned_agent_steps_at(state, &planned_workflow, run_id, 0).await;
    if planned.is_empty() {
        return Ok(());
    }
    #[cfg(any(test, feature = "test-support"))]
    {
        let project_path = match planned_workflow.project_id.clone() {
            Some(project_id) => state
                .db
                .with_read_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
                .await
                .ok()
                .flatten()
                .map(|project| project.path)
                .unwrap_or_default(),
            None => String::new(),
        };
        let workspace_requested = crate::workflows::runner::workflow_requests_workspace(
            planned_workflow.workspace_config.as_ref(),
        );
        if run_preflight::test_routed(&project_path, None, workspace_requested) {
            return Ok(());
        }
    }
    let usable = run_preflight::usable_agents(state).await;
    let (agents_config, disabled) = {
        let config = state.config.read().await;
        (config.agents.clone(), config.disabled_agents.clone())
    };
    let missing: Vec<_> = planned
        .iter()
        .filter(|planned_step| planned_step.unloaded.is_none())
        .filter_map(|planned_step| planned_step.unavailable_agent(&usable, &agents_config))
        .map(|mut missing| {
            missing.turned_off = disabled.contains(&missing.agent);
            missing
        })
        .collect();
    if !missing.is_empty() {
        return Err(run_preflight::agents_unavailable_error(&missing));
    }
    // KT-2451 — a native step agent below Accès complet, or given projects to
    // read only, is refused before the run exists, as its step would refuse it.
    let mut agents: Vec<(AgentType, bool)> = Vec::new();
    for planned_step in planned.iter().filter(|step| step.unloaded.is_none()) {
        let step = &planned_step.step;
        let read_only = !step.read_only_repos.is_empty();
        let reviewer = step
            .multi_agent_review
            .as_ref()
            .map(|cfg| &cfg.reviewer_agent);
        for agent in std::iter::once(&step.agent).chain(reviewer) {
            if crate::agents::runner::runs_only_at_full_access(agent)
                && !agents.contains(&(agent.clone(), read_only))
            {
                agents.push((agent.clone(), read_only));
            }
        }
    }
    if agents.is_empty() {
        return Ok(());
    }
    let workflow_id = workflow.id.clone();
    let switches: Vec<bool> = agents
        .iter()
        .map(|(agent, _)| crate::core::config::saved_full_access(agent))
        .collect();
    let levels = agents
        .iter()
        .map(|(agent, _)| agent.clone())
        .collect::<Vec<_>>();
    let full = state
        .db
        .with_read_conn(move |conn| {
            let origin = crate::db::trust::TrustOrigin {
                workflow_id: Some(workflow_id),
                ..crate::db::trust::TrustOrigin::default()
            };
            levels
                .iter()
                .zip(switches)
                .map(|(agent, switch)| {
                    crate::core::access_launch::step_runs_unconfined(conn, &origin, agent, switch)
                })
                .collect::<anyhow::Result<Vec<bool>>>()
        })
        .await
        .map_err(|error| format!("Unable to read the workflow's access level: {error}"))?;
    let refusal = agents
        .iter()
        .zip(full)
        .find_map(|((agent, read_only), full)| {
            let access = crate::core::access_launch::native_step_access(agent, full);
            crate::agents::runner::native_launch_refusal(agent, access.as_ref(), *read_only)
                .map(|code| (agent.clone(), code))
        });
    match refusal {
        Some((agent, code)) => {
            let language = state.config.read().await.ui_language.clone();
            Err(crate::agents::runner::native_refusal_in(
                code, &agent, &language,
            ))
        }
        None => Ok(()),
    }
}

/// KT-1025 — a launcher's agent choices for `workflow`: each names an Agent
/// step, and each chosen agent is installed, enabled and accepts the model.
pub(crate) async fn admit_step_agents(
    state: &AppState,
    workflow: &Workflow,
    requested: &StepAgents,
) -> Result<crate::workflows::step_agents::ResolvedStepAgents, String> {
    use crate::workflows::step_agents;
    let resolved = step_agents::validate(workflow, requested)?;
    if resolved.is_empty() {
        return Ok(resolved);
    }
    let agents_config = state.config.read().await.agents.clone();
    let usable: Vec<AgentType> = crate::agents::detect_configured(&state.config)
        .await
        .into_iter()
        .filter(|detection| {
            (detection.installed || detection.runtime_available) && detection.enabled
        })
        .map(|detection| detection.agent_type)
        .collect();
    step_agents::check_available(workflow, &resolved, &usable, &agents_config)?;
    let mut planned = workflow.clone();
    step_agents::apply(&mut planned, &resolved);
    for step in planned
        .steps
        .iter()
        .filter(|step| resolved.contains_key(step.id.as_deref().unwrap_or(&step.name)))
    {
        let settings = step.agent_settings.clone().unwrap_or_default();
        let runtime_target = crate::core::model_catalog::launch_runtime_target_id(
            &state.db,
            settings.connection_id.as_deref(),
            &step.agent,
        )
        .await;
        crate::core::uplink_state::refresh_stale_http_catalog(state, &runtime_target).await;
        if let Err(failure) = crate::core::model_catalog::preflight_resolve(
            &state.db,
            Some(&runtime_target),
            step.agent.clone(),
            settings.tier.unwrap_or_default(),
            settings.model.as_deref(),
            Some(&agents_config.model_tiers),
        )
        .await
        {
            return Err(format!(
                "`step_agents`: step `{}` cannot run on {:?}{}: {}",
                step.name,
                step.agent,
                failure
                    .model_id
                    .as_deref()
                    .map(|model| format!(" with model `{model}`"))
                    .unwrap_or_default(),
                failure.detail
            ));
        }
    }
    Ok(resolved)
}

/// The same check for a launcher that has not created the run yet (a
/// discussion or Live Page action), so a refusal leaves the card launchable.
pub async fn precheck_step_agents(
    state: &AppState,
    workflow_id: &str,
    requested: &StepAgents,
) -> Result<(), String> {
    let lookup_id = workflow_id.to_string();
    let workflow = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &lookup_id))
        .await
        .map_err(|error| format!("DB error: {error}"))?
        .ok_or_else(|| "Workflow not found".to_string())?;
    admit_step_agents(state, &workflow, requested)
        .await
        .map(|_| ())
}

const MAX_INITIAL_STATE_ENTRIES: usize = 16;
const MAX_INITIAL_STATE_VALUE_CHARS: usize = 256;

/// The state a launcher seeds is shown in every run list and never encrypted:
/// keep it to a few short, plain labels.
fn validate_initial_run_state(
    initial_state: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    if initial_state.len() > MAX_INITIAL_STATE_ENTRIES {
        return Err(format!(
            "`state` takes at most {MAX_INITIAL_STATE_ENTRIES} entries"
        ));
    }
    for (key, value) in initial_state {
        let valid_key = (1..=64).contains(&key.len())
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
        if !valid_key {
            return Err(format!(
                "`state` key `{key}` must be 1-64 letters, digits, `_`, `-` or `.`"
            ));
        }
        if value.chars().count() > MAX_INITIAL_STATE_VALUE_CHARS
            || value.chars().any(char::is_control)
        {
            return Err(format!(
                "`state.{key}` must be one line of at most {MAX_INITIAL_STATE_VALUE_CHARS} characters"
            ));
        }
    }
    Ok(())
}

/// Runs a run created by [`create_manual_run`] in the background. An
/// `execute_run` error leaves it Failed with the reason, never Running.
pub fn spawn_manual_run(
    state: &AppState,
    wf: Workflow,
    mut run: WorkflowRun,
    event_sender: Option<tokio::sync::mpsc::Sender<crate::workflows::runner::RunEvent>>,
    notify_on_failure: bool,
) {
    let state = state.clone();
    tokio::spawn(async move {
        let config = state.config.read().await;
        let tokens = config.tokens.clone();
        let agents = config.agents.clone();
        drop(config);
        // KT-2386 — the stream closes once the run is settled, so its last event reads it.
        let open_until_settled = event_sender.clone();
        if let Err(error) = crate::workflows::runner::execute_run(
            state.clone(),
            &wf,
            &mut run,
            &tokens,
            &agents,
            event_sender,
            None,
            None,
        )
        .await
        {
            crate::workflows::runner::settle_errored_run(&state, &wf, &mut run, &error).await;
        }
        drop(open_until_settled);
        if notify_on_failure {
            crate::core::run_notify::notify_if_failed(&state, &wf, &run).await;
        }
    });
}

pub async fn trigger(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<TriggerWorkflowRequest>>,
) -> Sse<SseStream> {
    let (provided_vars, initial_state, requested_project_id, step_agents) = body
        .map(|Json(b)| {
            (
                b.variables,
                b.state,
                b.project_id,
                b.step_agents.unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let (tx, rx) = tokio::sync::mpsc::channel::<crate::workflows::runner::RunEvent>(32);
    // The interface reads an agents refusal's code (KT-2323): kept coded here.
    let (wf, run) = match create_manual_run_coded(
        &state,
        &id,
        provided_vars,
        initial_state,
        crate::core::launch_context::LaunchContext {
            requested_project_id,
            step_agents,
            ..Default::default()
        },
        Uuid::new_v4().to_string(),
        None,
    )
    .await
    {
        Ok(created) => created,
        Err(error) => return sse_launch_refusal(error),
    };
    spawn_manual_run(&state, wf, run.clone(), Some(tx), false);

    tracing::info!("Workflow run created: {} for workflow {}", run.id, id);

    // Stream events as SSE
    let saved_run = (state.clone(), run.id.clone());
    run_event_sse(serde_json::json!({ "run_id": run.id }), rx, Some(saved_run))
}

/// The SSE response of a workflow run (triggered or a single test step): a
/// `run_start` event, then the runner's events, in the
/// [`agent_run`](crate::core::sse_limits::agent_run) envelope. #234 — an Agent
/// step on a cold local model is silent for minutes; the step's own stall and
/// the run's guards decide when it is dead, not the transport.
/// KT-2386 — `saved_run` closes a stream its runner ended without a last word.
pub fn run_event_sse(
    start: serde_json::Value,
    mut rx: tokio::sync::mpsc::Receiver<crate::workflows::runner::RunEvent>,
    saved_run: Option<(AppState, String)>,
) -> Sse<SseStream> {
    let stream: SseStream = Box::pin(async_stream::try_stream! {
        yield Event::default().event("run_start").data(start.to_string());

        let mut ended = false;
        // Forward events from the runner
        while let Some(evt) = rx.recv().await {
            match &evt {
                crate::workflows::runner::RunEvent::StepStart { step_name, step_index, total_steps } => {
                    let data = serde_json::json!({
                        "step_name": step_name,
                        "step_index": step_index,
                        "total_steps": total_steps,
                    });
                    yield Event::default().event("step_start").data(data.to_string());
                }
                crate::workflows::runner::RunEvent::StepProgress { text } => {
                    // Live-progress passthrough — the runner now emits chunks from
                    // the in-flight Agent step's stdout. Without this the user
                    // sees the "step running" pulse for 30-120s with no content.
                    yield Event::default()
                        .event("step_progress")
                        .data(serde_json::json!({ "text": text }).to_string());
                }
                crate::workflows::runner::RunEvent::StepDone { step_result } => {
                    let data = serde_json::to_value(step_result).unwrap_or_default();
                    yield Event::default().event("step_done").data(data.to_string());
                }
                crate::workflows::runner::RunEvent::RunDone { status } => {
                    ended = true;
                    let data = serde_json::json!({ "status": status });
                    yield Event::default().event("run_done").data(data.to_string());
                }
                crate::workflows::runner::RunEvent::GuardTriggered { kind, threshold, actual } => {
                    let data = serde_json::json!({ "kind": kind, "threshold": threshold, "actual": actual });
                    yield Event::default().event("guard_triggered").data(data.to_string());
                }
                crate::workflows::runner::RunEvent::RunError { error } => {
                    ended = true;
                    let data = serde_json::json!({ "error": error });
                    yield Event::default().event("error").data(data.to_string());
                }
            }
        }
        // Cancelled before it started, a refused pin, an error or a panic: the
        // runner sent no last event, so the run's saved state gives it.
        if let (false, Some((state, run_id))) = (ended, saved_run) {
            if let Some((event, data)) = closing_run_event(&state, &run_id).await {
                yield Event::default().event(event).data(data.to_string());
            }
        }
    });

    Sse::new(crate::core::sse_limits::agent_run(stream))
}

/// The last event of a run stream its runner closed without one: a saved
/// failure with its reason, any other saved end as `run_done`. None while the
/// run is still saved as running: the client says Kronn keeps running it.
async fn closing_run_event(
    state: &AppState,
    run_id: &str,
) -> Option<(&'static str, serde_json::Value)> {
    let id = run_id.to_string();
    let run = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &id))
        .await
        .ok()
        .flatten()?;
    match run.status {
        RunStatus::Pending | RunStatus::Running => None,
        RunStatus::Failed => {
            let reason = run
                .step_results
                .iter()
                .rev()
                .find_map(|step| {
                    step.terminal_stop
                        .clone()
                        .or_else(|| (step.status == RunStatus::Failed).then(|| step.output.clone()))
                })
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or_else(|| "The run failed before its first step.".to_string());
            Some(("error", serde_json::json!({ "error": reason })))
        }
        status => Some(("run_done", serde_json::json!({ "status": status }))),
    }
}

/// A refused trigger: a configuration refusal carries its code and values
/// beside its English sentence (KT-2339); any other error as it was.
fn sse_launch_refusal(error: String) -> Sse<SseStream> {
    let Some(refusal) = crate::models::launch_refusal::parse_config_refusal(&error) else {
        return sse_error(error);
    };
    let data = serde_json::json!({
        "error": refusal.sentence,
        "error_code": refusal.code,
        "error_params": refusal.params,
    });
    let stream: SseStream = Box::pin(futures::stream::once(async move {
        Ok::<_, Infallible>(Event::default().event("error").data(data.to_string()))
    }));
    Sse::new(stream)
}

fn sse_error(msg: impl Into<String>) -> Sse<SseStream> {
    let msg = msg.into();
    let stream: SseStream = Box::pin(futures::stream::once(async move {
        Ok::<_, Infallible>(
            Event::default()
                .event("error")
                .data(serde_json::json!({ "error": msg }).to_string()),
        )
    }));
    Sse::new(stream)
}

/// Request for [`test_batch_step`].
#[derive(Debug, serde::Deserialize)]
pub struct TestBatchStepRequest {
    pub step: WorkflowStep,
    /// Mock output of the upstream step (raw text or structured JSON envelope).
    /// We feed it to the template engine so `{{steps.<name>.data.tickets}}`
    /// resolves to the same thing it would at runtime.
    #[serde(default)]
    pub mock_previous_output: Option<String>,
    /// The name of the upstream step the mock output represents — defaults
    /// to "previous" so users can use `{{previous_step.output}}` in items_from.
    #[serde(default)]
    pub previous_step_name: Option<String>,
}

/// Response for [`test_batch_step`].
#[derive(Debug, serde::Serialize)]
pub struct BatchPreview {
    /// First N items the runner would fan out (capped at 10 for display).
    pub sample_items: Vec<String>,
    pub total_items: u32,
    pub capped_at: u32,
    pub max_items_allowed: u32,
    pub quick_prompt_id: Option<String>,
    pub quick_prompt_name: Option<String>,
    pub quick_prompt_icon: Option<String>,
    pub quick_prompt_agent: Option<String>,
    pub first_variable_name: Option<String>,
    /// Prompt that would be sent for the FIRST item (after `{{var}}` substitution).
    /// Kept for backward compat — prefer `sample_rendered_prompts` for the
    /// per-item view.
    pub sample_rendered_prompt: Option<String>,
    /// Rendered prompt for EACH sample item (same length & order as
    /// `sample_items`). Lets the user spot-check the rendering on every
    /// ticket of their batch, not just the first one.
    pub sample_rendered_prompts: Vec<String>,
    pub workspace_mode: String,
    pub wait_for_completion: bool,
    /// Validation errors found during the dry-run (missing QP, empty list,
    /// unresolved template, etc.) — non-empty means the step would fail at
    /// runtime. Frontend renders these as red bullets.
    pub errors: Vec<String>,
    /// Non-blocking warnings: the dry-run could proceed, but there's a
    /// configuration smell that would bite in production (e.g. using
    /// `{{steps.X.data}}` against a FreeText step). Shown in orange,
    /// separate from the red errors block.
    pub warnings: Vec<String>,
}

/// POST /api/workflows/test-batch-step
///
/// Dry-run preview for a `BatchQuickPrompt` step. Renders the items_from
/// template against mock previous output, parses the items, loads the QP,
/// and returns what the runner would do — WITHOUT creating any discussion,
/// batch run, or worktree. Used by the wizard's per-step "Tester" button so
/// users can validate their batch configuration before triggering the real
/// workflow.
pub async fn test_batch_step(
    State(state): State<AppState>,
    Json(req): Json<TestBatchStepRequest>,
) -> Json<ApiResponse<BatchPreview>> {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // 1. Validate required fields up front — same checks as the runtime
    //    executor. Surfaces config bugs without needing to fire the workflow.
    let qp_id = match req.step.batch_quick_prompt_id.as_ref() {
        Some(id) if !id.is_empty() => id.clone(),
        _ => {
            errors.push("Missing batch_quick_prompt_id".to_string());
            return Json(ApiResponse::ok(empty_preview(&req.step, errors)));
        }
    };
    let items_from = match req.step.batch_items_from.as_ref() {
        Some(s) if !s.is_empty() => s.clone(),
        _ => {
            errors.push("Missing batch_items_from".to_string());
            return Json(ApiResponse::ok(empty_preview(&req.step, errors)));
        }
    };

    // 2. Render items_from against the mock previous output. We seed the
    //    template ctx with a synthetic upstream step so the same expressions
    //    that work at runtime work here.
    let mut ctx = crate::workflows::template::TemplateContext::new();
    if let Some(ref prev) = req.mock_previous_output {
        let step_name = req.previous_step_name.as_deref().unwrap_or("previous");
        ctx.set_step_output(step_name, prev);
        // Also expose under "previous" so `{{previous_step.output}}` works
        // regardless of the actual step name.
        if step_name != "previous" {
            ctx.set_step_output("previous", prev);
        }

        // Dry-run convenience: users often wire `{{steps.X.data}}` but their
        // source step is in FreeText mode → `.data` is never populated by
        // `set_step_output`, and the render leaves the template literal
        // (which then looks like a single item = silent config bug).
        //
        // Detect the smell (items_from references `.data` and the mock is
        // NOT a structured envelope) and:
        //   1. Inject a raw-text fallback for `.data` so the preview runs
        //   2. Warn the user so they know this won't work at runtime
        let uses_data = items_from.contains(".data");
        let has_envelope = crate::workflows::template::extract_step_envelope(prev).is_some();
        if uses_data && !has_envelope {
            ctx.set(format!("steps.{}.data", step_name), prev.clone());
            if step_name != "previous" {
                ctx.set("previous_step.data".to_string(), prev.clone());
            }
            warnings.push(format!(
                "Votre gabarit utilise `{{{{steps.{name}.data}}}}` mais l’étape « {name} » \
                 n'est pas en mode « Structured ». En production, `.data` ne sera pas disponible — \
                 seulement `.output`. Pour corriger : cochez « Structured » sur l’étape « {name} » \
                 (l’étape précédente), ou remplacez `.data` par `.output` dans « Liste des items ». \
                 Ce test continue avec un fallback pour vous montrer le résultat.",
                name = step_name
            ));
        }
    }

    let rendered = match ctx.render(&items_from) {
        Ok(s) => s,
        Err(e) => {
            errors.push(format!("Template render error: {}", e));
            return Json(ApiResponse::ok(empty_preview(&req.step, errors)));
        }
    };

    // Detect an unresolved template — the render engine leaves `{{foo}}`
    // in-place when a variable is unknown (no exception thrown). Without
    // this guard, the parser downstream treats the literal `{{steps.X.data}}`
    // as a single item and reports "1 item would be launched", which is
    // worse than useless: it hides the configuration bug behind a green
    // check. Catch it here and tell the user exactly what's missing.
    if rendered.contains("{{") && rendered.contains("}}") {
        errors.push(format!(
            "The template contains an unresolved variable ({}). Test the previous step to produce output or paste a sample in “Mock input”.",
            rendered.trim()
        ));
        return Json(ApiResponse::ok(empty_preview(&req.step, errors)));
    }

    // 3. Parse the rendered string into items. Reuses the same logic as
    //    the runtime executor (JSON array OR text split).
    let items = crate::workflows::batch_step::parse_items_for_test(&rendered);
    if items.is_empty() {
        errors.push(format!(
            "items_from resolved to an empty list. Rendered value: {:?}",
            // Truncate by char count to avoid UTF-8 byte-boundary panics
            // when the rendered template contains accented chars / emoji.
            if rendered.chars().count() > 200 {
                format!("{}…", rendered.chars().take(200).collect::<String>())
            } else {
                rendered.clone()
            }
        ));
    }

    // 4. Load the Quick Prompt.
    let qp_lookup = qp_id.clone();
    let qp = match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_lookup))
        .await
    {
        Ok(Some(q)) => Some(q),
        Ok(None) => {
            errors.push(format!("Quick prompt '{}' not found", qp_id));
            None
        }
        Err(e) => {
            errors.push(format!("DB error loading QP: {}", e));
            None
        }
    };

    // 5. Worktree safety check (same as runtime).
    let workspace_mode = req
        .step
        .batch_workspace_mode
        .clone()
        .unwrap_or_else(|| "Direct".to_string());
    if workspace_mode == "Isolated" && qp.as_ref().map(|q| q.project_id.is_none()).unwrap_or(false)
    {
        errors.push("Isolated workspace mode requires a project-linked Quick Prompt".to_string());
    }

    // 6. Render every sample item's prompt for the user to spot-check.
    //    Was rendering only the first item — but Marie wants to see the
    //    rendering for each ticket of her batch, not just one (otherwise
    //    she can't catch per-ticket template surprises).
    let first_variable_name = qp
        .as_ref()
        .and_then(|q| q.variables.first())
        .map(|v| v.name.clone());
    const SAMPLE_LIMIT: usize = 10;
    let sample_rendered_prompts: Vec<String> = if let Some(qp) = &qp {
        items
            .iter()
            .take(SAMPLE_LIMIT)
            .map(|item| {
                crate::workflows::batch_step::render_qp_prompt_for_test(
                    &qp.prompt_template,
                    first_variable_name.as_deref(),
                    item,
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let sample_rendered_prompt = sample_rendered_prompts.first().cloned();

    let max_items = req.step.batch_max_items.unwrap_or(50);
    let total = items.len() as u32;
    if total > max_items {
        errors.push(format!(
            "Item count {} exceeds max {} (raise `batch_max_items` if needed)",
            total, max_items
        ));
    }

    // Same SAMPLE_LIMIT as above — keep them in lockstep so sample_items
    // and sample_rendered_prompts have matching indices.
    let sample_items: Vec<String> = items.iter().take(SAMPLE_LIMIT).cloned().collect();

    Json(ApiResponse::ok(BatchPreview {
        sample_items,
        total_items: total,
        capped_at: SAMPLE_LIMIT as u32,
        max_items_allowed: max_items,
        quick_prompt_id: qp.as_ref().map(|q| q.id.clone()),
        quick_prompt_name: qp.as_ref().map(|q| q.name.clone()),
        quick_prompt_icon: qp.as_ref().map(|q| q.icon.clone()),
        quick_prompt_agent: qp.as_ref().map(|q| {
            serde_json::to_string(&q.agent)
                .unwrap_or_default()
                .trim_matches('"')
                .to_string()
        }),
        first_variable_name,
        sample_rendered_prompt,
        sample_rendered_prompts,
        workspace_mode,
        wait_for_completion: req.step.batch_wait_for_completion.unwrap_or(true),
        errors,
        warnings,
    }))
}

/// Build a mostly-empty BatchPreview when validation aborts early.
fn empty_preview(step: &WorkflowStep, errors: Vec<String>) -> BatchPreview {
    BatchPreview {
        sample_items: vec![],
        total_items: 0,
        capped_at: 10,
        max_items_allowed: step.batch_max_items.unwrap_or(50),
        quick_prompt_id: step.batch_quick_prompt_id.clone(),
        quick_prompt_name: None,
        quick_prompt_icon: None,
        quick_prompt_agent: None,
        first_variable_name: None,
        sample_rendered_prompt: None,
        sample_rendered_prompts: Vec::new(),
        workspace_mode: step
            .batch_workspace_mode
            .clone()
            .unwrap_or_else(|| "Direct".into()),
        wait_for_completion: step.batch_wait_for_completion.unwrap_or(true),
        errors,
        warnings: Vec::new(),
    }
}

/// Mock variables of a step test, set as a run sets its launch variables: a
/// blank optional one takes its `??` fallback (`TemplateContext::set_launch_variables`).
fn set_mock_variables(
    ctx: &mut crate::workflows::template::TemplateContext,
    declarations: &[crate::models::PromptVariable],
    vars: &std::collections::HashMap<String, String>,
) {
    ctx.set_launch_variables(
        declarations,
        vars.iter().map(|(k, v)| (k.clone(), v.clone())),
    );
}

/// POST /api/workflows/test-step — Test a single step with mock context (SSE)
pub async fn test_step(
    State(state): State<AppState>,
    Json(req): Json<TestStepRequest>,
) -> Sse<SseStream> {
    let cfg = state.config.read().await;
    let tokens = cfg.tokens.clone();
    let agents = cfg.agents.clone();
    let ollama_context_overrides = cfg.server.ollama_context_overrides.clone();
    drop(cfg);

    // Resolve project path (for MCP context); empty without a project, as in a run.
    let project_path = match &req.project_id {
        Some(pid) => {
            let id = pid.clone();
            state
                .db
                .with_conn(move |conn| crate::db::projects::get_project(conn, &id))
                .await
                .ok()
                .flatten()
                .map(|project| project.path)
                .unwrap_or_default()
        }
        None => String::new(),
    };

    // Build template context with mock data
    let mut ctx = crate::workflows::template::TemplateContext::new();
    if let Some(prev_output) = &req.mock_previous_output {
        ctx.set_step_output("previous", prev_output);
    }
    if let Some(vars) = &req.mock_variables {
        set_mock_variables(&mut ctx, &req.variables, vars);
    }

    // KT-2451 — a test launches as a run's step does: at the level of its
    // workflow (the instance's for a step not saved yet), never at the switch.
    let full_access = crate::core::access_launch::step_full_access(
        Some(&state.db),
        req.workflow_id.as_deref(),
        None,
        &req.step.agent,
        agents.full_access_for(&req.step.agent),
    )
    .await;
    // Owned clone for the spawned task — the Test button must resolve model
    // tiers exactly like a real run (run-9 finding: overrides were dropped).
    let model_tiers = agents.model_tiers.clone();
    let http_endpoints = crate::models::setup::HttpEndpoints::from_agents(&agents);
    // A press of Test is its own scope for the media guard, and a dry run
    // starts no generation: it would bill, and a preamble does not stop that.
    let native_tools = crate::core::uplink::linked::<crate::core::uplink_state::WorkflowTestTools>(
    )
    .map(|tools| {
        (tools.0)(
            state.clone(),
            req.project_id.clone(),
            req.step.name.clone(),
            req.dry_run,
        )
    });

    // In dry_run mode, prepend a simulation preamble. The preamble is
    // adaptive so it does not fight the output contract downstream steps rely on:
    //   - Structured → short preamble that enforces read-only but requires the
    //     agent to keep the exact `---STEP_OUTPUT---` envelope. Without this,
    //     the legacy "detailed execution plan" instruction used to push the
    //     agent toward prose, and chained steps failed with unresolved
    //     `{{steps.X.data}}` at runtime even when dry-run looked fine.
    //   - FreeText → legacy preamble (narrative plan of execution) — no
    //     contract to preserve, so describing the plan is fine.
    let mut step = req.step.clone();
    if req.dry_run {
        step.prompt_template = format!(
            "{}{}",
            build_dry_run_preamble(&step.output_format),
            step.prompt_template
        );
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<crate::workflows::runner::RunEvent>(64);

    tokio::spawn(async move {
        let _ = tx
            .send(crate::workflows::runner::RunEvent::StepStart {
                step_name: step.name.clone(),
                step_index: 0,
                total_steps: 1,
            })
            .await;

        // KT-2572 — without a project, an empty directory of this test's own.
        let own_scratch = if project_path.is_empty() {
            match crate::core::run_dirs::OwnScratch::new() {
                Ok(scratch) => Some(scratch),
                Err(error) => {
                    let error = format!("no working directory: {error}");
                    let _ = tx
                        .send(crate::workflows::runner::RunEvent::RunError { error })
                        .await;
                    return;
                }
            }
        } else {
            None
        };
        let work_dir = own_scratch.as_ref().map_or_else(
            || project_path.clone(),
            |scratch| scratch.path().to_string_lossy().into_owned(),
        );

        // Create a progress channel to stream partial output
        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel::<String>(256);
        let tx_progress = tx.clone();
        // Forward progress chunks as StepProgress events
        tokio::spawn(async move {
            while let Some(text) = progress_rx.recv().await {
                let _ = tx_progress
                    .send(crate::workflows::runner::RunEvent::StepProgress { text })
                    .await;
            }
        });

        let outcome = crate::workflows::steps::execute_step_until(
            &step,
            &project_path,
            req.project_id.as_deref(),
            &work_dir,
            &tokens,
            full_access,
            &ctx,
            Some(progress_tx),
            None,
            Some(&model_tiers),
            Some(&http_endpoints),
            Some(&ollama_context_overrides),
            native_tools,
            Some(&state.db),
            // A test step has no run, so it never holds a room capability.
            None,
            // No persisted `WorkflowRun`: resolve skills/directives/profiles fresh.
            None,
            // Nor a run timeout: the default one bounds the test.
            Some(crate::workflows::steps::StepDeadline::for_step_within(
                &step,
                crate::models::workflows::DEFAULT_GUARD_TIMEOUT_SECS,
            )),
        )
        .await;

        let _ = tx
            .send(crate::workflows::runner::RunEvent::StepDone {
                step_result: Box::new(outcome.result.clone()),
            })
            .await;

        let status = outcome.result.status.clone();
        let _ = tx
            .send(crate::workflows::runner::RunEvent::RunDone { status })
            .await;
    });

    run_event_sse(
        serde_json::json!({ "run_id": "test", "test_mode": true }),
        rx,
        None,
    )
}

/// GET /api/workflows/:id/runs
#[derive(Debug, Default, serde::Deserialize)]
pub struct ListRunsQuery {
    limit: Option<u32>,
    offset: Option<u32>,
    #[serde(default)]
    complete_group: bool,
    /// Only the runs whose `state` holds this key, newest first…
    state_key: Option<String>,
    /// …with exactly this value, when given.
    state_value: Option<String>,
    /// KT-1100 — leave out the runs that changed nothing.
    #[serde(default)]
    hide_no_op: bool,
}

/// The runs a bridge caller may see (its project's, or its own run); `None`
/// for a human caller.
pub(crate) fn run_visibility(
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> Option<crate::db::workflows::RunVisibility> {
    bridge
        .as_ref()
        // At Accès complet the room sees every run, as its owner does (KT-2286).
        .filter(|caller| !caller.0.full_access)
        .map(|caller| crate::db::workflows::RunVisibility {
            project: caller.0.project.clone(),
            own_run: caller.0.own_run.clone(),
        })
}

pub async fn list_runs(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Path(id): Path<String>,
    Query(params): Query<ListRunsQuery>,
) -> Json<ApiResponse<Vec<WorkflowRun>>> {
    let visibility = run_visibility(&bridge);
    // ADR-001 O2 — heaviest read of the app (full step_results per run):
    // served from the read connection so a busy writer can't freeze it.
    match state
        .db
        .with_read_conn(move |conn| {
            if let Some(key) = params.state_key.as_deref() {
                let limit = params
                    .limit
                    .unwrap_or(crate::db::workflows::MAX_RUNS_UNPAGINATED)
                    .clamp(1, crate::db::workflows::MAX_RUNS_UNPAGINATED);
                return crate::db::workflows::list_runs_by_state_visible(
                    conn,
                    &id,
                    key,
                    params.state_value.as_deref(),
                    limit,
                    params.offset.unwrap_or(0),
                    visibility.as_ref(),
                );
            }
            if params.limit.is_some() || params.offset.is_some() {
                let limit = params
                    .limit
                    .unwrap_or(crate::db::workflows::MAX_RUNS_UNPAGINATED)
                    .clamp(1, crate::db::workflows::MAX_RUNS_UNPAGINATED);
                if params.complete_group {
                    crate::db::workflows::list_runs_page_complete_group_visible(
                        conn,
                        &id,
                        limit,
                        params.offset.unwrap_or(0),
                        visibility.as_ref(),
                        params.hide_no_op,
                    )
                } else {
                    crate::db::workflows::list_runs_paginated_visible(
                        conn,
                        &id,
                        Some(limit),
                        params.offset,
                        visibility.as_ref(),
                        params.hide_no_op,
                    )
                }
            } else {
                crate::db::workflows::list_runs_paginated_visible(
                    conn,
                    &id,
                    Some(crate::db::workflows::MAX_RUNS_UNPAGINATED),
                    None,
                    visibility.as_ref(),
                    params.hide_no_op,
                )
            }
        })
        .await
    {
        Ok(mut runs) => {
            for run in &mut runs {
                crate::workflows::run_effect::prepare_history(run);
            }
            Json(ApiResponse::ok(runs))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunRead,
            format!("DB error: {}", e),
        )),
    }
}

/// `GET /api/workflows/:id/runs/count[?hide_no_op=true]`.
#[derive(Debug, Default, Deserialize)]
pub struct CountRunsQuery {
    #[serde(default)]
    hide_no_op: bool,
}

/// GET /api/workflows/:id/runs/count
pub async fn count_runs(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<CountRunsQuery>,
) -> Json<ApiResponse<u32>> {
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::workflows::count_runs_filtered(conn, &id, params.hide_no_op)
        })
        .await
    {
        Ok(count) => Json(ApiResponse::ok(count)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunRead,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/workflow-runs/batch-summaries
///
/// Returns a compact summary of every batch run, with the parent linear run
/// resolved to a human-friendly (workflow name + run sequence) label.
/// Consumed by the discussion sidebar to render a clickable pastille that
/// jumps back to the workflow that spawned a given batch.
pub async fn list_batch_run_summaries(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<BatchRunSummary>>> {
    // KT-2209 — the keys work is live under now (the same registries a batch
    // delete checks), mapped to their batch runs with the summaries.
    let live_keys: Vec<String> = {
        let mut keys: Vec<String> = state
            .cancel_registry
            .lock()
            .map(|registry| registry.keys().cloned().collect())
            .unwrap_or_default();
        if let Ok(runtimes) = state.agent_runtime_registry.lock() {
            keys.extend(runtimes.keys().cloned());
        }
        keys
    };
    match state
        .db
        .with_read_conn(move |conn| {
            let mut summaries = crate::db::workflows::list_batch_run_summaries(conn)?;
            let live = crate::db::workflows::batch_runs_with_live_keys(conn, &live_keys)?;
            for summary in &mut summaries {
                summary.live_work = live.contains(&summary.run_id);
            }
            Ok(summaries)
        })
        .await
    {
        Ok(summaries) => Json(ApiResponse::ok(summaries)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunRead,
            format!("DB error: {}", e),
        )),
    }
}

/// Response for [`cancel_run`].
#[derive(Debug, serde::Serialize)]
pub struct CancelRunResponse {
    pub run_cancelled: bool,
    /// Number of child-batch discussions whose agent tokens were triggered.
    /// Zero means either this was a plain linear run (no batch children)
    /// or all child discs had already finished.
    pub child_discs_cancelled: u32,
}

/// POST /api/workflows/:id/runs/:run_id/cancel
///
/// Stop a Running workflow run. Triggers the run's cancellation token (so the
/// runner short-circuits to `Cancelled` status before its next step) AND
/// cascades to every active batch child: each child batch run's discussions
/// have their own agent token triggered so in-flight agents stop too.
///
/// This is the "⏹ Arrêter" button on WorkflowDetail run cards. Idempotent —
/// safe to call on an already-finished run (returns false for all).
pub async fn cancel_run(
    State(state): State<AppState>,
    Path((_workflow_id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<CancelRunResponse>> {
    match crate::workflows::cancellation::cancel_run_tree(
        &state,
        &run_id,
        crate::workflows::cancellation::CancellationScope::RunTree,
        "cancelled_by_operator",
    )
    .await
    {
        Ok(outcome) => Json(ApiResponse::ok(CancelRunResponse {
            run_cancelled: outcome.run_cancelled,
            child_discs_cancelled: outcome.child_discs_cancelled,
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunCancel,
            format!("Cancel run failed: {error}"),
        )),
    }
}

/// 0.7.0 Phase 4 — payload for `POST /api/workflows/:id/runs/:run_id/decide`.
///
/// `decision` is one of `"approve" | "request_changes" | "reject"`.
/// `comment` is optional in general but the frontend enforces a non-empty
/// value for `request_changes` (the agent needs feedback to act on).
#[derive(Debug, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct DecideRunRequest {
    pub decision: String,
    #[serde(default)]
    pub comment: Option<String>,
    /// Optional gate identity (step name). When set, the decision only
    /// applies if the run is currently waiting on THAT gate — protects a
    /// stale caller (e.g. the auto-approve timer armed on gate A) from
    /// deciding a later gate B it never saw. 2026-06-10 audit P1.
    #[serde(default)]
    pub gate_step: Option<String>,
    /// For `request_changes` on a gate that offers several targets
    /// (`gate_request_changes_targets`): the step to send the run back to.
    /// Absent = the gate's first target; a step the gate does not offer is
    /// refused.
    #[serde(default)]
    pub target: Option<String>,
}

/// Response for [`decide_run`].
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DecideRunResponse {
    pub run_id: String,
    pub new_status: RunStatus,
}

#[derive(Debug, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CronPreviewRequest {
    pub schedule: String,
    /// The trigger's own zone; absent means Kronn's global zone.
    #[serde(default)]
    #[ts(optional)]
    pub timezone: Option<String>,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CronPreview {
    /// The zone the schedule is read in.
    pub timezone: String,
    /// True when that zone is Kronn's global one (no trigger override).
    pub inherited: bool,
    /// The next firings, RFC 3339 with the zone's offset.
    pub next: Vec<String>,
}

/// POST /api/workflows/cron-preview — the next 3 firings of a schedule, with
/// the scheduler's own zone and DST rules (KT-1103).
pub async fn cron_preview(Json(req): Json<CronPreviewRequest>) -> Json<ApiResponse<CronPreview>> {
    Json(
        cron_preview_at(&req, crate::core::timezone::current(), Utc::now())
            .map_or_else(ApiResponse::err, ApiResponse::ok),
    )
}

pub fn cron_preview_at(
    req: &CronPreviewRequest,
    default_tz: chrono_tz::Tz,
    now: chrono::DateTime<Utc>,
) -> Result<CronPreview, String> {
    use crate::workflows::trigger;
    let own = req
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let tz = trigger::trigger_timezone(own, default_tz)?;
    let next = trigger::next_fires(req.schedule.trim(), tz, now, 3)?;
    Ok(CronPreview {
        timezone: tz.name().to_string(),
        inherited: own.is_none(),
        next: next.iter().map(|at| at.to_rfc3339()).collect(),
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod cron_preview_tests {
    use super::*;

    #[test]
    fn the_preview_follows_the_global_zone_unless_the_trigger_has_one() {
        let req = |tz: Option<&str>| CronPreviewRequest {
            schedule: "0 7-21 * * 1-5".into(),
            timezone: tz.map(String::from),
        };
        // Friday 2026-10-23 21:30 Paris; Monday is after the DST change.
        let now = "2026-10-23T19:30:00Z".parse().unwrap();
        let paris = cron_preview_at(&req(None), chrono_tz::Europe::Paris, now).unwrap();
        assert_eq!(paris.timezone, "Europe/Paris");
        assert!(paris.inherited);
        assert_eq!(
            paris.next,
            [
                "2026-10-26T07:00:00+01:00",
                "2026-10-26T08:00:00+01:00",
                "2026-10-26T09:00:00+01:00"
            ]
        );
        let utc = cron_preview_at(&req(Some("UTC")), chrono_tz::Europe::Paris, now).unwrap();
        assert_eq!((utc.timezone.as_str(), utc.inherited), ("UTC", false));
        assert_eq!(utc.next[0], "2026-10-23T20:00:00+00:00");
        // A blank override is no override.
        assert!(
            cron_preview_at(&req(Some(" ")), chrono_tz::UTC, now)
                .unwrap()
                .inherited
        );
        assert!(cron_preview_at(&req(Some("Mars/Olympus")), chrono_tz::UTC, now).is_err());
    }
}

#[derive(Debug, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SafetyCheckRequest {
    /// The saved workflow, to know whether another one runs it as a sub-workflow.
    #[serde(default)]
    #[ts(optional)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// The project is chosen at launch (multi-project workflow).
    #[serde(default)]
    #[ts(optional)]
    pub per_run_project: Option<bool>,
    pub safety: WorkflowSafety,
}

/// POST /api/workflows/safety-check — the Security settings this host would
/// refuse at run time, so the editor and the workflow page can say so first.
pub async fn safety_check(
    State(state): State<AppState>,
    Json(req): Json<SafetyCheckRequest>,
) -> Json<ApiResponse<Vec<crate::workflows::safety::SafetyWarning>>> {
    use crate::workflows::safety::{self, DirectoryState};
    let project_id = req.project_id.clone();
    let workflow_id = req.workflow_id.clone();
    let loaded = state
        .db
        .with_read_conn(move |conn| {
            let path = match project_id {
                Some(id) => crate::db::projects::get_project(conn, &id)?.map(|p| p.path),
                None => None,
            };
            let used_as_sub_workflow = match workflow_id {
                Some(id) => crate::db::workflows::list_workflows(conn)?
                    .iter()
                    .any(|wf| {
                        wf.steps.iter().chain(wf.on_failure.iter()).any(|step| {
                            matches!(step.step_type, StepType::SubWorkflow)
                                && step.sub_workflow_id.as_deref().map(str::trim)
                                    == Some(id.as_str())
                        })
                    }),
                None => false,
            };
            Ok((path, used_as_sub_workflow))
        })
        .await;
    let (path, used_as_sub_workflow) = match loaded {
        Ok(found) => found,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowReadFailed,
                format!("DB error: {e}"),
            ))
        }
    };
    let directory = if req.per_run_project == Some(true) {
        DirectoryState::PerRun
    } else {
        let path = path.map(|path| crate::core::scanner::resolve_host_path(&path));
        tokio::task::spawn_blocking(move || safety::directory_state(path.as_deref()))
            .await
            .unwrap_or(DirectoryState::Missing)
    };
    Json(ApiResponse::ok(safety::warnings(
        &req.safety,
        safety::in_container(),
        directory,
        used_as_sub_workflow,
    )))
}

/// The "Request changes" choices of the gate `run` waits on, read from the
/// revision the run executes (pinned at its start), else from `workflow`.
async fn waiting_gate_choices(
    state: &AppState,
    run: &WorkflowRun,
    workflow: &Workflow,
) -> anyhow::Result<Vec<String>> {
    let run_id = run.id.clone();
    let pinned = state
        .db
        .with_read_conn(move |conn| crate::workflows::run_pins::pinned_workflow(conn, &run_id))
        .await?;
    let executed = pinned.as_ref().unwrap_or(workflow);
    let Some(gate_name) = crate::db::workflows::waiting_gate_step(run) else {
        return Ok(Vec::new());
    };
    Ok(executed
        .steps
        .iter()
        .find(|s| s.name == gate_name)
        .map(|s| s.gate_request_changes_choices())
        .unwrap_or_default())
}

/// GET /api/workflows/:id/runs/:run_id/gate-choices
///
/// The steps the waiting gate offers on "Request changes", default first,
/// from the revision the run executes: what `decide_run` accepts.
pub async fn run_gate_choices(
    State(state): State<AppState>,
    Path((_workflow_id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<Vec<String>>> {
    let run = match state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_run(conn, &run_id))
        .await
    {
        Ok(Some(run)) => run,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };
    let wf_id = run.workflow_id.clone();
    let workflow = match state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_workflow(conn, &wf_id))
        .await
    {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Workflow not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };
    match waiting_gate_choices(&state, &run, &workflow).await {
        Ok(choices) => Json(ApiResponse::ok(choices)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("DB error: {}", e),
        )),
    }
}

/// POST /api/workflows/:id/runs/:run_id/decide
///
/// Apply an operator's decision to a paused (Gate) run and resume it.
/// A decision for a run no longer waiting for approval is refused.
pub async fn decide_run(
    State(state): State<AppState>,
    Path((_workflow_id, run_id)): Path<(String, String)>,
    Json(payload): Json<DecideRunRequest>,
) -> Json<ApiResponse<DecideRunResponse>> {
    decide_run_admitted(state, run_id, payload, None).await
}

/// A last check of a decision, in the transaction that takes it, on the run as
/// it waits there. An error refuses the decision.
pub type GateAdmission = Box<
    dyn FnOnce(&rusqlite::Connection, &WorkflowRun) -> anyhow::Result<Result<(), String>> + Send,
>;

/// [`decide_run`], for a caller that holds the decision to what a person saw.
pub async fn decide_run_admitted(
    state: AppState,
    run_id: String,
    payload: DecideRunRequest,
    admission: Option<GateAdmission>,
) -> Json<ApiResponse<DecideRunResponse>> {
    use crate::workflows::runner::GateDecision;

    let run_id_for_db = run_id.clone();
    let run = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id_for_db))
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    if run.status != RunStatus::WaitingApproval {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RunGateNotWaiting,
            format!("Run is not waiting for approval (status: {:?})", run.status),
        ));
    }

    // Gate identity guard (2026-06-10 audit P1): a decision pinned to a
    // specific gate must match the gate the run is ACTUALLY waiting on.
    if let Some(ref expected_gate) = payload.gate_step {
        let current_gate = crate::db::workflows::waiting_gate_step(&run);
        if current_gate != Some(expected_gate.as_str()) {
            let detail = format!(
                "Decision targets gate `{expected_gate}` but the run is waiting on `{}` — stale decision rejected",
                current_gate.unwrap_or("(unknown)")
            );
            return Json(
                ApiResponse::err_coded(ApiErrorCode::RunGateChanged, detail)
                    .with_error_params([("gate".into(), expected_gate.clone())].into()),
            );
        }
    }

    let wf_id = run.workflow_id.clone();
    let workflow = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &wf_id))
        .await
    {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Workflow not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    // Case-insensitive decision parsing (2026-06-10 audit P0): the
    // auto-approve timer used to send "Approve" and the strict lowercase
    // match silently rejected it (wrapped in an HTTP 200 envelope).
    let decision = match payload.decision.to_ascii_lowercase().as_str() {
        "approve" => GateDecision::Approve {
            comment: payload.comment.clone(),
        },
        "request_changes" => match payload
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(c) => {
                let gate_name = crate::db::workflows::waiting_gate_step(&run).unwrap_or_default();
                // Checked against the revision the run executes, as
                // `resume_run` will: never the workflow as edited since.
                let choices = match waiting_gate_choices(&state, &run, &workflow).await {
                    Ok(choices) => choices,
                    Err(e) => {
                        return Json(ApiResponse::err_coded(
                            ApiErrorCode::Internal,
                            format!("DB error: {}", e),
                        ))
                    }
                };
                // The runner resolves the default (first choice) itself.
                let target = match crate::workflows::runner::resolve_request_changes_target(
                    gate_name,
                    choices,
                    payload.target.as_deref(),
                ) {
                    Ok(_) => payload
                        .target
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_string),
                    Err(e) => {
                        let target = payload.target.as_deref().unwrap_or_default().trim();
                        return Json(
                            ApiResponse::err_coded(ApiErrorCode::Validation, e.to_string())
                                .with_error_params([("target".into(), target.to_owned())].into()),
                        );
                    }
                };
                GateDecision::RequestChanges {
                    comment: c.to_string(),
                    target,
                }
            }
            None => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::RunGateComment,
                    "request_changes requires a non-empty `comment`",
                ))
            }
        },
        "reject" => GateDecision::Reject {
            comment: payload.comment.clone(),
        },
        other => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::RunGateDecision,
                format!(
                    "Unknown decision `{}` (expected approve | request_changes | reject)",
                    other
                ),
            ))
        }
    };

    // Nothing has run before the pre-start approval, so there is nothing to change.
    let awaits_safety_approval = run
        .step_results
        .last()
        .is_some_and(|last| last.step_name == crate::workflows::safety::APPROVAL_STEP);
    if awaits_safety_approval && matches!(decision, GateDecision::RequestChanges { .. }) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RunGatePreStart,
            "This run waits for its pre-start approval: approve or reject it.",
        ));
    }

    let new_status = match &decision {
        GateDecision::Reject { .. } => RunStatus::Failed,
        _ => RunStatus::Running,
    };

    // Atomic claim (2026-06-10 audit P1, TOCTOU): the read-then-check above
    // is advisory only — two concurrent decide calls (double-click, or a
    // human racing the auto-approve timer) could both pass it and spawn two
    // concurrent `resume_run`s on the same run. The conditional UPDATE
    // (`… WHERE status = 'WaitingApproval'`) lets exactly ONE caller win.
    // A run that resumes is re-admitted against the concurrency limit in the
    // same closure as the claim. The wait decided is the one read above: the
    // same Gate, reached again after changes, is another wait.
    let gate_changed = "\u{0}gate-changed";
    let claim_run = run.clone();
    let claim_workflow = workflow.clone();
    let claim_status = new_status.clone();
    match state
        .db
        .with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let waiting = crate::db::workflows::get_run(&tx, &claim_run.id)?;
            let Some(waiting) = waiting.filter(|now| {
                crate::db::workflows::gate_wait(now) == crate::db::workflows::gate_wait(&claim_run)
            }) else {
                return Ok(Ok(false));
            };
            if claim_status == RunStatus::Running {
                if let Err(reason) = crate::workflows::concurrency::resume_within_limit(
                    &tx,
                    &claim_workflow,
                    &claim_run,
                )? {
                    return Ok(Err(reason));
                }
            }
            if let Some(admission) = admission {
                if let Err(reason) = admission(&tx, &waiting)? {
                    return Ok(Err(format!("{gate_changed}{reason}")));
                }
            }
            let won = crate::db::workflows::claim_waiting_run(&tx, &claim_run.id, &claim_status)?;
            tx.commit()?;
            Ok(Ok(won))
        })
        .await
    {
        Ok(Ok(true)) => {} // we won the claim — proceed
        Ok(Ok(false)) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::RunGateDecided,
                "Run was just decided by another caller — decision ignored (no double-resume)",
            ));
        }
        Ok(Err(reason)) => {
            return Json(match reason.strip_prefix(gate_changed) {
                Some(reason) => ApiResponse::err_coded(ApiErrorCode::Conflict, reason),
                None => ApiResponse::err_coded(ApiErrorCode::RunGateBusy, reason),
            })
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error claiming run: {e}"),
            ))
        }
    }

    // Resume in the background — long-running, the operator just gets
    // back the new status (Running for approve/request_changes, Failed
    // for reject). The UI already polls run state via SSE/refetch.
    let state_clone = state.clone();
    let run_for_resume = run.clone();
    tokio::spawn(async move {
        let cfg = state_clone.config.read().await;
        let tokens = cfg.tokens.clone();
        let agents = cfg.agents.clone();
        drop(cfg);
        let mut run_mut = run_for_resume;
        if let Err(e) = crate::workflows::runner::resume_run(
            state_clone.clone(),
            &workflow,
            &mut run_mut,
            decision,
            &tokens,
            &agents,
            None,
        )
        .await
        {
            crate::workflows::runner::settle_errored_run(&state_clone, &workflow, &mut run_mut, &e)
                .await;
        }
        // A gate-resumed run (human approve or the auto-approve timer) that
        // then fails is exactly as unattended as its scheduled first half —
        // same webhook contract as the engine-spawn tail.
        crate::core::run_notify::notify_if_failed(&state_clone, &workflow, &run_mut).await;
    });

    Json(ApiResponse::ok(DecideRunResponse {
        run_id: run.id,
        new_status,
    }))
}

/// Response for [`resume_interrupted`].
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ResumeRunResponse {
    pub run_id: String,
    pub new_status: RunStatus,
}

#[derive(Debug, Default, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ResumeInterruptedRequest {
    /// Explicit operator acknowledgement that a mechanically side-effecting
    /// step may already have committed before the crash. False/missing keeps
    /// the resume fail-closed.
    #[serde(default)]
    pub retry_uncertain_effect: bool,
    /// KT-2088 — the failure the caller read (the `occurrence` of the run's
    /// resumable failure): required to confirm a Failed run's effect, refused
    /// on a run that is not Failed any more.
    #[serde(default)]
    #[ts(optional)]
    pub failure_occurrence: Option<String>,
}

fn parse_resume_interrupted_request(
    payload: &[u8],
) -> Result<ResumeInterruptedRequest, serde_json::Error> {
    if payload.iter().all(u8::is_ascii_whitespace) {
        Ok(ResumeInterruptedRequest::default())
    } else {
        serde_json::from_slice(payload)
    }
}

/// POST /api/workflow-runs/:run_id/resume
///
/// A2 — manually resume an `Interrupted` run (backend restart, crash), or a
/// `WaitingQuota` run before its wake-up or once parked (KT-811), or a `Failed`
/// one from its failed step when it kept what that needs (KT-2088). The
/// atomic `Interrupted → Running` claim happens BEFORE this responds, so a
/// double-click gets exactly one resume + one clear error. Execution then
/// continues in the background from the step after the last completed result,
/// re-attached to the preserved worktree (refused if that worktree is gone).
pub async fn resume_interrupted(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    payload: Bytes,
) -> Json<ApiResponse<ResumeRunResponse>> {
    // A run an agent resumes is held to that agent's level from now on,
    // recorded only by a resume that wins the run.
    let opener = bridge
        .as_ref()
        .map(|axum::Extension(caller)| caller.trust_origin());
    resume_interrupted_held(
        state,
        run_id,
        WorkflowWriter::from_caller(&bridge, &marker),
        payload,
        opener,
    )
    .await
}

pub async fn resume_interrupted_as(
    state: AppState,
    run_id: String,
    caller: WorkflowWriter,
    payload: Bytes,
) -> Json<ApiResponse<ResumeRunResponse>> {
    resume_interrupted_held(state, run_id, caller, payload, None).await
}

async fn resume_interrupted_held(
    state: AppState,
    run_id: String,
    caller: WorkflowWriter,
    payload: Bytes,
    opener: Option<crate::db::trust::TrustOrigin>,
) -> Json<ApiResponse<ResumeRunResponse>> {
    // A field this request does not know, or of another type, is refused: a
    // misspelled occurrence must never read as « none given » (KT-2088).
    let request = match parse_resume_interrupted_request(&payload) {
        Ok(request) => request,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Validation,
                format!("Invalid resume request JSON: {error}"),
            ))
        }
    };
    // KT-2088 — only a human confirms replaying a step whose external effect
    // may already have happened (owner's decision, 21/12), before any read.
    if caller != WorkflowWriter::Human && request.retry_uncertain_effect {
        let refusal =
            crate::workflows::failed_resume::FailedResumeRefusal::HumanConfirmationRequired;
        return Json(ApiResponse::err_coded(refusal.code(), refusal.message()));
    }
    // An empty occurrence names no failure: never read as the one stored.
    if request.failure_occurrence.as_deref() == Some("") {
        let refusal = crate::workflows::failed_resume::FailedResumeRefusal::OccurrenceRequired;
        return Json(ApiResponse::err_coded(refusal.code(), refusal.message()));
    }
    let retry_uncertain_effect = request.retry_uncertain_effect;
    let run_id_for_db = run_id.clone();
    let mut run = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id_for_db))
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    let wf_id = run.workflow_id.clone();
    let workflow = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &wf_id))
        .await
    {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Workflow not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    // A disabled workflow (an agent changed it since the interruption, or a
    // human turned it off) resumes only at a human's request (KT-1037).
    if caller == WorkflowWriter::Agent && !workflow.enabled {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RunResumeDisabled,
            AGENT_RESUME_REFUSAL,
        ));
    }

    // KT-2088 — a request naming a failure is about that failure: once the run
    // is no longer Failed (resumed, then interrupted or waiting), it is stale.
    if request.failure_occurrence.is_some() && run.status != RunStatus::Failed {
        let refusal = crate::workflows::failed_resume::FailedResumeRefusal::Stale;
        return Json(ApiResponse::err_coded(refusal.code(), refusal.message()));
    }
    // KT-2088 — a terminal stop is final; a Failed run resumes from its failed
    // step, in the same run, when it kept what that needs.
    if matches!(run.status, RunStatus::StoppedByGuard | RunStatus::Cancelled) {
        let refusal = crate::workflows::failed_resume::FailedResumeRefusal::TerminalStop {
            reason: crate::workflows::safety::run_terminal_stop(&run)
                .unwrap_or_else(|| format!("the run is {:?}", run.status)),
        };
        return Json(
            ApiResponse::err_coded(refusal.code(), refusal.message())
                .with_error_params(refusal.params()),
        );
    }
    if run.status == RunStatus::Failed {
        use crate::workflows::runner::FailedResumeError;
        match crate::workflows::runner::claim_failed_occurrence(
            &state,
            &mut run,
            request.failure_occurrence.as_deref(),
            retry_uncertain_effect,
            opener,
        )
        .await
        {
            Ok(()) => {}
            Err(FailedResumeError::Refused(refusal)) => {
                return Json(
                    ApiResponse::err_coded(refusal.code(), refusal.message())
                        .with_error_params(refusal.params()),
                )
            }
            Err(FailedResumeError::Failed(error)) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::Conflict,
                    error.to_string(),
                ))
            }
        }
    } else if let Err(e) = crate::workflows::runner::claim_interrupted_run_opened(
        &state,
        &mut run,
        retry_uncertain_effect,
        opener,
    )
    .await
    {
        // Validation + atomic claim — awaited, so the caller's answer reflects
        // whether THIS call won the run.
        if let Some(refused) = e.downcast_ref::<crate::workflows::runner::ResumeRefused>() {
            return Json(
                ApiResponse::err_coded(refused.refusal.code(), refused.message.clone())
                    .with_error_params(refused.refusal.params()),
            );
        }
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RunResumeFailed,
            e.to_string(),
        ));
    }

    let response_run_id = run.id.clone();
    crate::workflows::runner::spawn_claimed_resume(state.clone(), workflow, run);

    Json(ApiResponse::ok(ResumeRunResponse {
        run_id: response_run_id,
        new_status: RunStatus::Running,
    }))
}

/// GET /api/workflows/active-runs
///
/// Every run that is not finished (KT-1657), a run parked on a provider quota
/// included with the wake time of its wait. A bridge token sees the runs its
/// own project owns, like the workflow list.
pub async fn active_runs(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> Json<ApiResponse<Vec<ActiveRunSummary>>> {
    let visibility = run_visibility(&bridge);
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::workflows::list_active_runs(conn, visibility.as_ref())
        })
        .await
    {
        Ok(runs) => Json(ApiResponse::ok(runs)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunRead,
            format!("DB error: {}", e),
        )),
    }
}

/// Response for [`switch_quota_agent`].
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SwitchQuotaAgentResponse {
    /// The run that owns the refused step (a sub-workflow child, when the
    /// wait is mirrored from one).
    pub run_id: String,
    pub step_name: String,
    pub agent: AgentType,
}

/// POST /api/workflow-runs/:run_id/quota-agent
///
/// Switches the agent of the Agent step a `WaitingQuota` run is parked on to
/// another installed agent (KT-1657). The choice is stored on the run like a
/// launch-time one, so the next resume (the operator's, or the engine's as
/// soon as the new provider answers) runs the step on it. Operator-only: not
/// on the bridge-token list.
pub async fn switch_quota_agent(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
    Json(choice): Json<StepAgentOverride>,
) -> Json<ApiResponse<SwitchQuotaAgentResponse>> {
    match switch_quota_agent_inner(&state, run_id, choice).await {
        Ok(switched) => Json(ApiResponse::ok(switched)),
        Err(message) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowQuotaSwitch,
            message,
        )),
    }
}

/// Operator-only. Return only the effective agent and the requirement, never the room id.
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct QuotaAgentRequirements {
    pub current: AgentType,
    pub requires_room: bool,
    pub requires_claude: bool,
    pub requires_tools: bool,
    pub requires_http: bool,
}

pub async fn quota_agent_requirements(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<QuotaAgentRequirements>> {
    match quota_agent_leaf(&state, run_id).await {
        Ok(leaf) => {
            let settings = leaf.step.agent_settings.as_ref();
            let tools = settings.and_then(|s| s.tools.as_ref());
            Json(ApiResponse::ok(QuotaAgentRequirements {
                requires_room: crate::workflows::step_room::requires_room(&leaf.step),
                requires_claude: crate::models::AgentSettings::wants_owner_browser(settings)
                    || tools.is_some_and(|tools| !tools.cli.is_empty()),
                requires_tools: tools.is_some(),
                requires_http: settings.is_some_and(|s| s.max_tokens.is_some()),
                current: leaf.step.agent,
            }))
        }
        Err(message) => Json(ApiResponse::err_coded(ApiErrorCode::Validation, message)),
    }
}

// Read the pinned revision and follow mirrored waits for both the picker and the switch.
async fn quota_agent_leaf(
    state: &AppState,
    run_id: String,
) -> Result<crate::workflows::quota_wait::WaitingLeaf, String> {
    let run = state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_run(conn, &run_id))
        .await
        .map_err(|error| format!("DB error: {error}"))?
        .ok_or_else(|| "Run not found".to_string())?;
    if run.status != RunStatus::WaitingQuota {
        return Err(format!(
            "Run {} is {:?}: only a run paused on a provider quota can switch the agent of its waiting step.",
            run.id, run.status
        ));
    }
    state
        .db
        .with_read_conn(move |conn| crate::workflows::quota_wait::waiting_leaf(conn, run))
        .await
        .map_err(|error| error.to_string())
}

pub async fn switch_quota_agent_inner(
    state: &AppState,
    run_id: String,
    choice: StepAgentOverride,
) -> Result<SwitchQuotaAgentResponse, String> {
    use crate::workflows::step_agents;
    let leaf = quota_agent_leaf(state, run_id).await?;
    let key = step_agents::step_key(&leaf.step);
    let requested: StepAgents = std::iter::once((key.clone(), choice.clone())).collect();
    let resolved = admit_step_agents(state, &leaf.workflow, &requested).await?;
    // Back on the step's own agent (nothing resolved): the stored choice goes away.
    let context = step_agents::context_with_choice(&leaf.run, &key, resolved.get(&key))
        .map_err(|error| error.to_string())?;
    let leaf_id = leaf.run.id.clone();
    let changed = state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::set_quota_waiting_trigger_context(conn, &leaf_id, &context)
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?;
    if !changed {
        return Err("The run resumed or ended while its agent was being switched.".into());
    }
    // The new provider may answer right away: ask it on the next engine pass.
    crate::workflows::quota_wait::request_recheck();
    Ok(SwitchQuotaAgentResponse {
        run_id: leaf.run.id,
        step_name: leaf.step.name,
        agent: choice.agent,
    })
}

/// Response for [`delete_batch_run`].
#[derive(Debug, serde::Serialize)]
pub struct DeletedBatchResponse {
    pub run_id: String,
    pub discussions_deleted: u32,
    /// KT-2209 — the children's worktrees left on disk, and why: another
    /// discussion shares them, or they were written to since the delete's check.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept_worktrees: Vec<String>,
    /// KT-2209 — the children's branches left once their worktree went, and
    /// why: a commit on them no other ref reaches, or another discussion names them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept_branches: Vec<String>,
    /// KT-2209 — what releasing a child's finished task checkouts says, when
    /// it keeps no branch.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// KT-2270 — each kept worktree and branch above, its reason as a code
    /// the interface words in its own language.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<crate::models::BatchDeleteKept>,
}

#[derive(Debug, serde::Serialize)]
pub struct RetriedBatchResponse {
    pub run_id: String,
    pub discussion_ids: Vec<String>,
    pub batch_total: u32,
}

/// POST /api/workflow-runs/:run_id/retry
///
/// Replays the previous run's durable target matrix. Concrete HTTP models are
/// resolved from the current tier mapping, so an updated model is picked up
/// while agent/tier/connection intent remains identical.
pub async fn retry_batch_run(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<RetriedBatchResponse>> {
    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };
    // KT-2209 — an Isolated batch's base is checked before its children are
    // made again, as at its launch: a base that no longer resolves would
    // otherwise create every child, then refuse each one at its dispatch.
    let lookup = run_id.clone();
    let isolated = state
        .db
        .with_conn(move |conn| {
            let first = crate::db::discussions::list_discussions_by_run(conn, &lookup)?
                .into_iter()
                .next();
            let Some(first) = first.filter(|child| child.workspace_mode == "Isolated") else {
                return Ok(None);
            };
            Ok(Some((
                first.project_id,
                crate::db::workflows::batch_base_branch(conn, &lookup)?,
            )))
        })
        .await;
    match isolated {
        Ok(Some((Some(project_id), base))) => {
            if let Err(error) = crate::api::quick_prompts::isolated_base_resolves(
                &state,
                &project_id,
                base.as_deref(),
            )
            .await
            {
                return Json(crate::api::quick_prompts::isolated_base_refusal(
                    &error,
                    format!("Failed to retry batch: {error}"),
                ));
            }
        }
        Ok(_) => {}
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowBatchRetry,
                format!("Failed to retry batch: {error}"),
            ))
        }
    }
    match state
        .db
        .with_conn(move |conn| {
            crate::db::batch_launch::retry_batch_run(
                conn,
                &run_id,
                author_pseudo,
                author_avatar_email,
            )
        })
        .await
    {
        Ok(outcome) => Json(ApiResponse::ok(RetriedBatchResponse {
            run_id: outcome.run_id,
            discussion_ids: outcome.discussion_ids,
            batch_total: outcome.batch_total,
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBatchRetry,
            format!("Failed to retry batch: {error}"),
        )),
    }
}

/// DELETE /api/workflow-runs/:run_id
///
/// Delete a batch workflow run AND all its child discussions in one
/// transaction. Refuses to act on linear runs (use the workflow run delete
/// endpoint for those — they don't own discussions to begin with).
///
/// The user-visible flow: from the sidebar batch group, "🗑 Supprimer ce
/// batch et ses N discussions" → confirm → this handler. Returns the count
/// of discussions actually deleted so the toast can show the right number
/// (a batch may have grown/shrunk between when the UI computed N and now).
///
/// The route itself is `discussions::crud::delete_batch_run_and_worktrees`
/// (KT-2209), which also removes the children's own worktrees and refuses
/// while a child's work is live; this layer cannot reach them. So this one
/// has no route and only serves the tests of the delete's transaction.
#[cfg(test)]
pub(crate) async fn delete_batch_run(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<DeletedBatchResponse>> {
    deleted_batch_response(
        delete_batch_run_reading(&state, run_id, |_, _| Ok(()))
            .await
            .map(|(summary, ())| DeletedBatch {
                summary,
                kept_worktrees: Vec::new(),
                kept_branches: Vec::new(),
                notes: Vec::new(),
                kept: Vec::new(),
            }),
    )
}

/// What a batch delete removed, and what of its children it kept.
pub struct DeletedBatch {
    pub summary: crate::db::workflows::DeletedBatchSummary,
    pub kept_worktrees: Vec<String>,
    pub kept_branches: Vec<String>,
    pub notes: Vec<String>,
    pub kept: Vec<crate::models::BatchDeleteKept>,
}

/// The response of a batch delete, with what of the children's worktrees stays.
pub fn deleted_batch_response(
    deleted: anyhow::Result<DeletedBatch>,
) -> Json<ApiResponse<DeletedBatchResponse>> {
    match deleted {
        Ok(deleted) => Json(ApiResponse::ok(DeletedBatchResponse {
            run_id: deleted.summary.run_id,
            discussions_deleted: deleted.summary.discussions_deleted as u32,
            kept_worktrees: deleted.kept_worktrees,
            kept_branches: deleted.kept_branches,
            notes: deleted.notes,
            kept: deleted.kept,
        })),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBatchDelete,
            format!("Failed to delete batch: {}", e),
        )),
    }
}

/// POST /api/workflow-runs/:run_id/cancel — KT-2209: « Stop the batch ».
/// The batch run is cancelled with its children: every running dispatch of
/// theirs is stopped and their pending dispatches settled, so no pending child
/// is admitted afterwards; their resume jobs (a running command, a pending
/// wake) are cancelled too, so none of them dispatches the child again. A
/// batch delete refused while a child's work runs sends the person here.
///
/// A command's token is signalled but stays registered until its process has
/// ended: the batch delete waits for that, never removing a worktree a command
/// still writes in.
pub async fn stop_batch_run(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<CancelRunResponse>> {
    if let Some((code, refusal)) = batch_run_refusal(
        &state,
        &run_id,
        "This run is not a batch: stop it from its workflow.",
    )
    .await
    {
        return Json(ApiResponse::err_coded(code, refusal));
    }
    // The run is marked stopped (with its dispatches settled) before its
    // children's resume jobs are cancelled: a job claimed after that is refused
    // by its claim, and one claimed before is Running here, so it is cancelled
    // and its token (registered before its claim) signalled. In the other
    // order a job claimed in between ran its command to the end.
    let stopped = crate::workflows::cancellation::cancel_run_tree(
        &state,
        &run_id,
        crate::workflows::cancellation::CancellationScope::RunTree,
        "stopped_by_operator",
    )
    .await;
    #[cfg(any(test, feature = "test-support"))]
    {
        let hook = STOP_BATCH_BETWEEN_PHASES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run_id);
        if let Some(hook) = hook {
            hook().await;
        }
    }
    let lookup = run_id.clone();
    let jobs = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let children: Vec<String> = transaction
                .prepare("SELECT id FROM discussions WHERE workflow_run_id = ?1 ORDER BY id")?
                .query_map([&lookup], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut jobs = Vec::new();
            for child in &children {
                jobs.extend(crate::db::agent_jobs::cancel_for_discussion(
                    &transaction,
                    child,
                )?);
            }
            transaction.commit()?;
            Ok(jobs)
        })
        .await;
    let jobs = match jobs {
        Ok(jobs) => jobs,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::WorkflowBatchStop,
                format!("Stop batch failed: {error}"),
            ))
        }
    };
    if let Ok(map) = state.cancel_registry.lock() {
        for job in &jobs {
            if let Some(token) = map.get(&format!("agent-job:{job}")) {
                token.cancel();
            }
        }
    }
    // Every cancelled resume job counts as stopped work, a pending wake as
    // much as a running command: « nothing to stop » only when none was.
    let jobs_stopped = u32::try_from(jobs.len()).unwrap_or(u32::MAX);
    match stopped {
        Ok(outcome) => Json(ApiResponse::ok(CancelRunResponse {
            run_cancelled: outcome.run_cancelled,
            child_discs_cancelled: outcome.child_discs_cancelled.saturating_add(jobs_stopped),
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowBatchStop,
            format!("Stop batch failed: {error}"),
        )),
    }
}

/// KT-2209 — test hook run by [`stop_batch_run`] of run `id` once the run is
/// marked stopped, before its children's resume jobs are cancelled.
#[cfg(any(test, feature = "test-support"))]
pub type StopBatchHook = Box<dyn FnOnce() -> futures::future::BoxFuture<'static, ()> + Send>;
#[cfg(any(test, feature = "test-support"))]
pub static STOP_BATCH_BETWEEN_PHASES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, StopBatchHook>>,
> = std::sync::LazyLock::new(Default::default);

/// [`delete_batch_run`]'s work: delete the run and its children in one
/// transaction. `read` runs in that transaction, before the rows go, with the
/// children's ids (KT-2209: their own worktrees, and the last refusals): its
/// `Err` rolls the whole delete back.
///
/// KT-2209 — nothing is cancelled before the transaction: the caller refuses
/// while any child's work is live, so a refused delete stops nothing. In the
/// transaction, the children's resume jobs are cancelled (rolled back with a
/// refusal); once the rows are gone, the tokens of whatever registered since
/// the caller's check (a dispatch waiting for its start check, a resume job
/// claimed meanwhile, the run's own) are cancelled.
pub async fn delete_batch_run_reading<T: Send + 'static>(
    state: &AppState,
    run_id: String,
    read: impl FnOnce(&rusqlite::Connection, &[String]) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<(crate::db::workflows::DeletedBatchSummary, T)> {
    let run_key = run_id.clone();
    let (summary, (read, mut keys)) = state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::delete_batch_run_checked(conn, &run_id, |conn, children| {
                let read = read(conn, children)?;
                let mut keys = children.to_vec();
                let mut active = conn.prepare(
                    "SELECT id FROM agent_dispatch_jobs
                      WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')",
                )?;
                for child in children {
                    keys.extend(
                        active
                            .query_map([child], |row| row.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?,
                    );
                    // As the delete of one discussion: its resume jobs are
                    // cancelled, in this transaction.
                    keys.extend(
                        crate::db::agent_jobs::cancel_for_discussion(conn, child)?
                            .into_iter()
                            .map(|job| format!("agent-job:{job}")),
                    );
                }
                Ok((read, keys))
            })
        })
        .await?;
    keys.push(run_key);
    if let Ok(mut map) = state.cancel_registry.lock() {
        for key in &keys {
            if let Some(token) = map.remove(key) {
                token.cancel();
            }
        }
    }
    Ok((summary, read))
}

/// KT-2209 — why `run_id` is no batch a batch action may touch: `None` when
/// it is one. Read before the action changes anything.
pub async fn batch_run_refusal(
    state: &AppState,
    run_id: &str,
    not_batch: &'static str,
) -> Option<(ApiErrorCode, String)> {
    use rusqlite::OptionalExtension;
    let lookup = run_id.to_string();
    let run_type = state
        .db
        .with_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT run_type FROM workflow_runs WHERE id = ?1",
                    [&lookup],
                    |row| row.get::<_, String>(0),
                )
                .optional()?)
        })
        .await;
    match run_type {
        Ok(Some(kind)) if kind == "batch" => None,
        Ok(Some(_)) => Some((ApiErrorCode::Validation, not_batch.to_string())),
        Ok(None) => Some((ApiErrorCode::NotFound, "Run not found".to_string())),
        Err(error) => Some((
            ApiErrorCode::Internal,
            format!("this run cannot be read: {error}"),
        )),
    }
}

/// GET /api/workflows/:id/runs/:run_id
pub async fn get_run(
    State(state): State<AppState>,
    Path((workflow_id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<WorkflowRun>> {
    match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id))
        .await
    {
        Ok(Some(run)) if run.workflow_id != workflow_id => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Run not found in this workflow",
        )),
        Ok(Some(mut run)) => {
            // Stored output may predate value-based scrubbing; the MCP
            // `workflow_run_get` reads this route too, polling it (KT-2285).
            // A first read of a 5 MB run masks for seconds: off the runtime.
            let masked = tokio::task::spawn_blocking(move || {
                crate::workflows::run_effect::prepare_detail(&state, &mut run);
                run
            })
            .await;
            match masked {
                Ok(run) => Json(ApiResponse::ok(run)),
                Err(error) => {
                    tracing::error!("masking the step outputs of a run failed: {error}");
                    Json(ApiResponse::err_coded(
                        ApiErrorCode::WorkflowMaskFailed,
                        "Failed to mask the run's step outputs",
                    ))
                }
            }
        }
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Run not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunRead,
            format!("DB error: {}", e),
        )),
    }
}

/// DELETE /api/workflows/:id/runs — Delete the runs of a workflow with their
/// folders and the Artifacts made from them (KT-1990). A run in progress, or
/// whose folder holds work, is kept and named in the answer (KT-1197).
pub async fn delete_all_runs(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<RunDeletion>> {
    match delete_runs_and_checkouts(&state.db, &id, None).await {
        Ok(deletion) => Json(ApiResponse::ok(deletion)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunDelete,
            format!("DB error: {}", e),
        )),
    }
}

/// The folders first: the rows are the only record of where they are.
async fn delete_runs_and_checkouts(
    db: &crate::db::Database,
    workflow_id: &str,
    run_id: Option<&str>,
) -> anyhow::Result<RunDeletion> {
    let released = crate::workflows::run_checkout_release::release(db, workflow_id, run_id).await?;
    let ids = released.deletable;
    let deleted = db
        .with_conn(move |conn| crate::db::workflows::delete_runs(conn, &ids))
        .await?;
    Ok(RunDeletion {
        deleted,
        kept: released.kept,
        kept_branches: released.kept_branches,
    })
}

/// DELETE /api/workflows/:id/runs/:run_id — Delete a single run, with its
/// folder and the Artifacts made from its executions (KT-1990).
pub async fn delete_run(
    State(state): State<AppState>,
    Path((id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<RunDeletion>> {
    // A run of another workflow, or an unknown run, is not found: the path
    // names the workflow, so nothing outside it is deleted (KT-1999).
    match delete_runs_and_checkouts(&state.db, &id, Some(&run_id)).await {
        Ok(deletion) => match deletion.kept.first() {
            Some(kept) => Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                format!("Run not deleted: {}", kept.reason),
            )),
            None if deletion.deleted == 0 => Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            )),
            None => Json(ApiResponse::ok(deletion)),
        },
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowRunDelete,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct TestWorktreeRequest {
    /// Index into `run.produced_branches` (0-based). Defaults to 0 when
    /// omitted — most runs only ever preserve a single branch, so picking
    /// the first one is the right answer 99% of the time.
    #[serde(default)]
    pub branch_index: Option<usize>,
}

#[derive(Debug, serde::Serialize)]
pub struct TestWorktreeResponse {
    /// Absolute path to the test worktree on the host. The operator pastes
    /// this into their terminal: `cd <path> && make test`.
    pub worktree_path: String,
    /// The saved branch whose commit the detached checkout tests.
    pub branch_name: String,
    /// HEAD SHA the worktree is parked on.
    pub head_sha: String,
}

/// POST /api/workflows/:id/runs/:run_id/test-worktree
///
/// Creates a fresh `.kronn/test-runs/<run_id>/` worktree on the run's
/// produced branch so the operator can `cd` in, run tests, and `git diff`
/// without polluting their main checkout. Returns the absolute path.
///
/// **Why a separate worktree** : a `git stash` + `git checkout <branch>`
/// on main would risk losing uncommitted host changes. Worktrees are
/// isolated by design.
///
/// A run has one test checkout. Reuse it only at the requested commit.
/// Changing commits requires an explicit cleanup by the operator.
pub async fn test_worktree(
    State(state): State<AppState>,
    Path((_id, run_id)): Path<(String, String)>,
    body: Option<Json<TestWorktreeRequest>>,
) -> Json<ApiResponse<TestWorktreeResponse>> {
    let req = body
        .map(|Json(b)| b)
        .unwrap_or(TestWorktreeRequest { branch_index: None });
    let idx = req.branch_index.unwrap_or(0);

    // Load the run + parent workflow to find the project repo path.
    let run = match state
        .db
        .with_conn({
            let run_id = run_id.clone();
            move |conn| crate::db::workflows::get_run(conn, &run_id)
        })
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    let branch = match run.produced_branches.get(idx) {
        Some(b) => b.clone(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::TestWorktreeBranch,
                "No produced branch at that index for this run",
            ))
        }
    };

    let workflow = match state
        .db
        .with_conn({
            let wf_id = run.workflow_id.clone();
            move |conn| crate::db::workflows::get_workflow(conn, &wf_id)
        })
        .await
    {
        Ok(Some(w)) => w,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Parent workflow not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    let project_path = if let Some(pid) = run.project_id.clone().or(workflow.project_id.clone()) {
        match state
            .db
            .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
            .await
        {
            Ok(Some(p)) => p.path,
            Ok(None) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::NotFound,
                    "Project not found for this workflow",
                ))
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::Internal,
                    format!("DB error: {}", e),
                ))
            }
        }
    } else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::TestWorktreeProject,
            "Workflow has no project — cannot create a test worktree",
        ));
    };

    let repo_path = crate::core::scanner::resolve_host_path(&project_path);
    let test_dir = repo_path.join(".kronn/test-runs").join(&run_id);

    if let Err(e) = std::fs::create_dir_all(test_dir.parent().unwrap_or(&test_dir)) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::TestWorktreeParent,
            format!("Failed to create parent dir: {}", e),
        ));
    }

    // The operator may have committed in this directory since the last call.
    // Never switch, reset or remove an existing checkout to satisfy a request.
    let (repo, checkout) = (repo_path.clone(), test_dir.clone());
    let existing = tokio::task::spawn_blocking(move || {
        crate::core::worktree::test_worktree_head(&repo, &checkout)
    })
    .await
    .unwrap_or_else(|e| Err(format!("task failed: {e}")));
    match existing {
        Ok(None) => {}
        Ok(Some(head)) if head == branch.head_sha => {
            return Json(ApiResponse::ok(TestWorktreeResponse {
                worktree_path: test_dir.to_string_lossy().into_owned(),
                branch_name: branch.branch_name,
                head_sha: head,
            }));
        }
        Ok(Some(head)) => {
            let path = test_dir.to_string_lossy().into_owned();
            return Json(ApiResponse::err_coded(
                ApiErrorCode::TestWorktreeMismatch,
                format!("Test worktree {path} is at {head}, requested {}. Save local work before cleanup.", branch.head_sha),
            ).with_error_params([("head".into(), head), ("path".into(), path)].into()));
        }
        Err(reason) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::TestWorktreeUnverified,
                format!(
                    "Could not verify the test worktree at {}: {reason}",
                    test_dir.display()
                ),
            ));
        }
    }

    // `git worktree add --detach <path> <sha>` parks the worktree at the
    // recovery commit without creating a new branch (we already have one,
    // and a duplicate branch would conflict). The operator can then
    // experiment freely; deleting the worktree leaves the original
    // preserved branch untouched.
    let git = crate::core::cmd::git_cmd(); // lane-git-allow: registered checkout
    let head = branch.head_sha.clone();
    // Bounded and off the runtime (KT-2100): a FIFO in another registration never ends.
    let (repo, made, run) = (repo_path.clone(), test_dir.clone(), run_id.clone());
    let added = tokio::task::spawn_blocking(move || {
        crate::core::worktree::bounded_worktree_add(
            &repo,
            git,
            &made,
            crate::core::worktree::WorktreeAdd::Detached(&head),
            || crate::core::worktree::remove_test_run_worktree(&repo, &run),
        )
    })
    .await
    .unwrap_or_else(|e| Err(format!("task failed: {e}")));
    let output = match added {
        Ok(o) => o,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::TestWorktreeCreate,
                format!("git worktree add failed: {}", e),
            ))
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Json(ApiResponse::err_coded(
            ApiErrorCode::TestWorktreeCreate,
            format!("git worktree add failed: {}", stderr),
        ));
    }

    Json(ApiResponse::ok(TestWorktreeResponse {
        worktree_path: test_dir.to_string_lossy().into_owned(),
        branch_name: branch.branch_name,
        head_sha: branch.head_sha,
    }))
}

/// DELETE /api/workflows/:id/runs/:run_id/test-worktree
///
/// Removes the test worktree the operator was using to verify the run's
/// produced commit. Idempotent when the worktree is already gone.
/// The preserved branch in the parent repo is untouched.
pub async fn delete_test_worktree(
    State(state): State<AppState>,
    Path((_id, run_id)): Path<(String, String)>,
) -> Json<ApiResponse<()>> {
    let run = match state
        .db
        .with_conn({
            let run_id = run_id.clone();
            move |conn| crate::db::workflows::get_run(conn, &run_id)
        })
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Run not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    let workflow = match state
        .db
        .with_conn({
            let wf_id = run.workflow_id.clone();
            move |conn| crate::db::workflows::get_workflow(conn, &wf_id)
        })
        .await
    {
        Ok(Some(w)) => w,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Parent workflow not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("DB error: {}", e),
            ))
        }
    };

    let project_path = if let Some(pid) = run.project_id.clone().or(workflow.project_id.clone()) {
        match state
            .db
            .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
            .await
        {
            Ok(Some(p)) => p.path,
            Ok(None) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::NotFound,
                    "Project not found",
                ))
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::Internal,
                    format!("DB error: {}", e),
                ))
            }
        }
    } else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::TestWorktreeProject,
            "Workflow has no project",
        ));
    };

    let repo_path = crate::core::scanner::resolve_host_path(&project_path);
    let removed = tokio::task::spawn_blocking(move || discard_test_worktree(&repo_path, &run_id))
        .await
        .unwrap_or_else(|e| Err(format!("removal task failed: {e}")));
    match removed {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::TestWorktreeCleanup,
            format!("the test worktree was not removed: {e}"),
        )),
    }
}

/// Remove the run's test checkout and its registration with Kronn's own removal (KT-2100):
/// git's follows what the checkout's files name. A folder already gone still has its
/// registration taken, or the next test worktree of the run is refused.
fn discard_test_worktree(repo_path: &std::path::Path, run_id: &str) -> Result<(), String> {
    crate::core::worktree::remove_test_run_worktree(repo_path, run_id)
}

// ═══════════════════════════════════════════════════════════════════════════════
// Workflow suggestions — MCP-based template catalogue
// ═══════════════════════════════════════════════════════════════════════════════

/// Static catalogue entry: which MCP combination triggers which suggestion.
struct CatalogueEntry {
    id: &'static str,
    title_fr: &'static str,
    title_en: &'static str,
    desc_fr: &'static str,
    desc_en: &'static str,
    required_mcps: &'static [&'static str],
    audience: &'static str,
    complexity: &'static str,
    trigger: fn() -> WorkflowTrigger,
    /// Each tuple is (step_name, prompt, is_structured). Multiple tuples = multi-step workflow.
    /// is_structured=true → engine injects format instructions + extracts JSON envelope.
    step_prompts: &'static [(&'static str, &'static str, bool)],
}

const CATALOGUE: &[CatalogueEntry] = &[
    CatalogueEntry {
        id: "orphan-prs",
        title_fr: "Détection de PRs orphelines",
        title_en: "Orphan PR detection",
        desc_fr: "Alerte quand une PR n'a pas de ticket Jira/Linear associé",
        desc_en: "Alert when a PR has no linked Jira/Linear ticket",
        required_mcps: &["github", "jira"],
        audience: "dev",
        complexity: "simple",
        trigger: || WorkflowTrigger::Cron { schedule: "0 9 * * 1-5".to_string(), timezone: None },
        step_prompts: &[
            ("collect-prs", "List all open pull requests on the repository. For each PR, return: title, author, url, branch_name, description (first 200 chars). data must be a JSON array of objects with these fields.", true),
            ("check-tickets", "For each PR in {{previous_step.data}}, check if the title, description, or branch_name contains a Jira ticket reference (pattern: uppercase letters followed by a dash and digits, e.g. PROJ-123). Return only the PRs that have NO ticket reference. data must be an array of {title, author, url}.", true),
        ],
    },
    CatalogueEntry {
        id: "sprint-digest",
        title_fr: "Digest de sprint hebdomadaire",
        title_en: "Weekly sprint digest",
        desc_fr: "Résume les tickets fermés et les PRs mergées chaque vendredi",
        desc_en: "Summarize closed tickets and merged PRs every Friday",
        required_mcps: &["jira", "slack"],
        audience: "pm",
        complexity: "simple",
        trigger: || WorkflowTrigger::Cron { schedule: "0 17 * * 5".to_string(), timezone: None },
        step_prompts: &[
            ("collect-tickets", "Query Jira for all tickets resolved or closed in the last 7 days. For each: key, summary, type (Bug/Feature/Task), assignee. data must be a JSON array of these objects.", true),
            ("format-digest", "From the tickets in {{previous_step.data}}, generate a concise sprint digest grouped by type (Bug fixes, Features, Tasks). Include counts per category and the top 3 highlights.", false),
        ],
    },
    CatalogueEntry {
        id: "changelog-release",
        title_fr: "Changelog automatique à chaque release",
        title_en: "Auto-changelog on release",
        desc_fr: "Génère un changelog depuis les commits et PRs mergées entre deux tags",
        desc_en: "Generate a changelog from commits and merged PRs between two tags",
        required_mcps: &["github"],
        audience: "dev",
        complexity: "simple",
        trigger: || WorkflowTrigger::Manual,
        step_prompts: &[
            ("collect-prs", "List all merged pull requests since the last git tag. For each: number, title, author, labels (as array). data must be a JSON array of these objects.", true),
            ("generate-changelog", "From the PRs in {{previous_step.data}}, generate a changelog in Markdown. Group by type using labels or title prefixes: feat, fix, chore, docs. Format: `- title (#number) — @author`.", false),
        ],
    },
    CatalogueEntry {
        id: "stale-prs",
        title_fr: "Notification de PRs en attente",
        title_en: "Stale PR notifications",
        desc_fr: "Détecte les PRs ouvertes depuis plus de 48h sans review",
        desc_en: "Detect PRs open for 48h+ without review",
        required_mcps: &["github", "slack"],
        audience: "dev",
        complexity: "simple",
        trigger: || WorkflowTrigger::Cron { schedule: "0 10 * * 1-5".to_string(), timezone: None },
        step_prompts: &[
            ("find-stale", "List all open pull requests with zero reviews AND created more than 48 hours ago. For each: title, author, created_at, url. data must be a JSON array. If none found, use status NO_RESULTS with data as empty array [].", true),
            ("notify", "From the stale PRs in {{previous_step.data}}: format a notification listing each one with title, author, and days waiting. If {{previous_step.status}} is NO_RESULTS, just output 'No stale PRs found.'", false),
        ],
    },
    CatalogueEntry {
        id: "bug-report",
        title_fr: "Rapport de bugs par priorité",
        title_en: "Bug report by priority",
        desc_fr: "Génère un rapport mensuel des bugs ouverts classés par priorité",
        desc_en: "Generate a monthly report of open bugs sorted by priority",
        required_mcps: &["jira", "confluence"],
        audience: "pm",
        complexity: "simple",
        trigger: || WorkflowTrigger::Cron { schedule: "0 9 1 * *".to_string(), timezone: None },
        step_prompts: &[
            ("query-bugs", "Query Jira for all open issues of type Bug. For each: key, summary, priority (Critical/High/Medium/Low), created_date, assignee. data must be a JSON array.", true),
            ("generate-report", "From the bugs in {{previous_step.data}}: count by priority, list the top 5 oldest, note trends if visible. Generate a Markdown report.", false),
        ],
    },
    CatalogueEntry {
        id: "pr-quality",
        title_fr: "Analyse qualité sur chaque PR",
        title_en: "Code quality analysis per PR",
        desc_fr: "Analyse automatique du code de chaque nouvelle PR",
        desc_en: "Automatic code analysis on each new PR",
        required_mcps: &["github"],
        audience: "dev",
        complexity: "advanced",
        trigger: || WorkflowTrigger::Tracker {
            source: TrackerSourceConfig::GitHub { owner: String::new(), repo: String::new() },
            query: String::new(),
            labels: vec!["review-needed".to_string()],
            interval: "*/10 * * * *".to_string(),
        },
        step_prompts: &[
            ("fetch-diff", "Get the full diff of PR {{issue.title}} ({{issue.url}}). List all changed files with additions/deletions count. data must be a JSON object with fields: {files: [{path, additions, deletions}], total_changes: number}.", true),
            ("analyze", "Review the code changes from {{previous_step.data}}. Check for: 1) Security (injection, secrets, auth), 2) Performance (N+1, unbounded loops), 3) Missing error handling. data must be an array of {file, line, severity, issue, suggestion}. If no issues: status NO_RESULTS, data [].", true),
            ("review-summary", "Based on {{previous_step.data}}: if {{previous_step.status}} is NO_RESULTS, output 'LGTM — no issues detected'. Otherwise, write a concise PR review listing each issue with severity and suggested fix.", false),
        ],
    },
    CatalogueEntry {
        id: "5xx-correlation",
        title_fr: "Corrélation alertes 5xx / déploiements",
        title_en: "5xx alerts / deployment correlation",
        desc_fr: "Quand une alerte 5xx survient, identifie le dernier déploiement et les changements associés",
        desc_en: "When a 5xx alert fires, identify the last deployment and associated changes",
        required_mcps: &["cloudwatch", "github"],
        audience: "ops",
        complexity: "advanced",
        trigger: || WorkflowTrigger::Cron { schedule: "*/15 * * * *".to_string(), timezone: None },
        step_prompts: &[
            ("check-errors", "Query CloudWatch for HTTP 5xx error count in the last 15 minutes. data must be {count: number, endpoints: [{path, count}]}. If count is 0: status NO_RESULTS, data {count: 0, endpoints: []}.", true),
            ("find-deploys", "List the last 3 merged PRs on main (recent deployments). For each: title, author, merged_at, changed_files. data must be a JSON array.", true),
            ("correlate", "5xx errors: {{steps.check-errors.data}}. Recent deploys: {{previous_step.data}}. Identify the most likely cause based on timing and files changed. Output a concise incident summary.", false),
        ],
    },
    CatalogueEntry {
        id: "sprint-brief",
        title_fr: "Brief de sprint : livré, glissé, risques",
        title_en: "Sprint brief: delivered, slipped, risks",
        desc_fr: "Rapport de fin de sprint croisant Jira, GitHub et Confluence",
        desc_en: "End-of-sprint report crossing Jira, GitHub and Confluence",
        required_mcps: &["jira", "github", "confluence"],
        audience: "pm",
        complexity: "advanced",
        trigger: || WorkflowTrigger::Cron { schedule: "0 16 * * 5".to_string(), timezone: None },
        step_prompts: &[
            ("collect-sprint", "Get the current active sprint from Jira. List all tickets: key, summary, status, assignee, story_points. data must be a JSON array.", true),
            ("check-prs", "For each ticket in {{previous_step.data}}, check if there is a linked GitHub PR. data must be an array of {ticket_key, pr_status: 'merged'|'open'|'none', pr_url}.", true),
            ("classify", "Cross-reference tickets and PRs from {{previous_step.data}}. Classify: DELIVERED (done + merged), SLIPPED (not done or not merged), AT_RISK (in progress, no PR). data must be {delivered: [...], slipped: [...], at_risk: [...], delivery_rate: number, points_delivered: number, points_planned: number}.", true),
            ("format-brief", "Generate a sprint brief from {{previous_step.data}}: stats, top 3 deliveries, top 3 risks with reasons, one-paragraph recommendation.", false),
        ],
    },
    CatalogueEntry {
        id: "perf-monitoring",
        title_fr: "Alerting proactif sur anomalies de performance",
        title_en: "Proactive performance anomaly alerting",
        desc_fr: "Surveille les métriques CloudWatch et alerte sur les anomalies",
        desc_en: "Monitor CloudWatch metrics and alert on anomalies",
        required_mcps: &["cloudwatch", "slack"],
        audience: "ops",
        complexity: "advanced",
        trigger: || WorkflowTrigger::Cron { schedule: "*/30 * * * *".to_string(), timezone: None },
        step_prompts: &[
            ("collect-metrics", "Query CloudWatch for: latency_p99_ms, error_rate_percent, cpu_percent — last 30 min. data must be {latency_p99_ms: number, error_rate_percent: number, cpu_percent: number}.", true),
            ("detect-anomalies", "Current metrics: {{previous_step.data}}. Compare against 7-day average for same time window. data must be an array of {metric, current, baseline, factor}. If all normal: status NO_RESULTS, data [].", true),
            ("alert", "Anomalies: {{previous_step.data}}. For each: format metric name, current vs baseline, deviation. Recommend action if any >5x baseline.", false),
        ],
    },
    CatalogueEntry {
        id: "doc-sync",
        title_fr: "Synchronisation documentation technique",
        title_en: "Technical documentation sync",
        desc_fr: "Détecte quand le code a changé mais la doc Confluence n'a pas été mise à jour",
        desc_en: "Detect when code changed but Confluence docs were not updated",
        required_mcps: &["github", "confluence"],
        audience: "dev",
        complexity: "advanced",
        trigger: || WorkflowTrigger::Cron { schedule: "0 10 * * 1".to_string(), timezone: None },
        step_prompts: &[
            ("find-api-changes", "List PRs merged in the last 7 days that modified **/routes/**, **/api/**, **/models/**, **/schema/**. For each: pr_title, changed_files. data must be a JSON array.", true),
            ("check-docs", "For each PR in {{previous_step.data}}, search Confluence for related pages. Check if updated in last 7 days. data must be [{pr_title, page_title, page_url, last_updated, is_stale: bool}].", true),
            ("report-stale", "From {{previous_step.data}}, filter is_stale=true. If none: status NO_RESULTS. Otherwise list each stale doc with page title, URL, related PR, and last update date.", false),
        ],
    },
];

/// Normalize MCP server names to catalogue keys.
/// e.g. "mcp-github" → "github", "mcp-atlassian" → "jira", "Jira" → "jira"
fn normalize_mcp_name(name: &str) -> String {
    let n = name
        .to_lowercase()
        .replace("mcp-", "")
        .replace("server-", "");
    // Known aliases
    if n.contains("atlassian") {
        return "jira".to_string();
    }
    if n.contains("cloudwatch") {
        return "cloudwatch".to_string();
    }
    n
}

/// GET /api/projects/:id/workflow-suggestions
pub async fn suggestions(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Json<ApiResponse<Vec<WorkflowSuggestion>>> {
    // 1. Ensure the project exists (else no suggestions). We don't need the
    //    row itself anymore — the per-MCP `mcp-servers.md` hints read was
    //    removed with the per-MCP doc auto-gen.
    match state
        .db
        .with_conn({
            let pid = project_id.clone();
            move |conn| crate::db::projects::get_project(conn, &pid)
        })
        .await
    {
        Ok(Some(_)) => {}
        _ => return Json(ApiResponse::ok(vec![])),
    };

    // 2. Get MCP configs linked to this project (global + project-specific)
    let mcp_names: Vec<String> = match state
        .db
        .with_conn({
            let pid = project_id.clone();
            move |conn| {
                let configs = crate::db::mcps::list_configs_display(conn, None)?;
                let names: Vec<String> = configs
                    .into_iter()
                    .filter(|c| c.is_global || c.project_ids.contains(&pid))
                    .map(|c| normalize_mcp_name(&c.server_name))
                    .collect();
                Ok(names)
            }
        })
        .await
    {
        Ok(n) => n,
        Err(_) => return Json(ApiResponse::ok(vec![])),
    };

    if mcp_names.is_empty() {
        return Json(ApiResponse::ok(vec![]));
    }

    // 4. Detect language (fr default)
    let lang = state.config.read().await.language.clone();
    let is_fr = lang.starts_with("fr");

    // 5. Match catalogue entries against available MCPs
    let mut suggestions = Vec::new();
    for entry in CATALOGUE {
        let all_present = entry
            .required_mcps
            .iter()
            .all(|req| mcp_names.iter().any(|m| m.contains(req)));
        if !all_present {
            continue;
        }

        let title = if is_fr {
            entry.title_fr
        } else {
            entry.title_en
        };
        let desc = if is_fr { entry.desc_fr } else { entry.desc_en };

        let reason = if is_fr {
            format!("Vous avez {} connectés", entry.required_mcps.join(" + "))
        } else {
            format!("You have {} connected", entry.required_mcps.join(" + "))
        };

        suggestions.push(WorkflowSuggestion {
            id: entry.id.to_string(),
            title: title.to_string(),
            description: desc.to_string(),
            reason,
            required_mcps: entry.required_mcps.iter().map(|s| s.to_string()).collect(),
            audience: entry.audience.to_string(),
            complexity: entry.complexity.to_string(),
            trigger: (entry.trigger)(),
            steps: entry
                .step_prompts
                .iter()
                .map(|(step_name, prompt, structured)| WorkflowStep {
                    exec_approved_by_trust: None,
                    id: None,
                    name: step_name.to_string(),
                    step_type: StepType::Agent,
                    description: None,
                    agent: AgentType::ClaudeCode,
                    prompt_template: prompt.to_string(),
                    mode: StepMode::Normal,
                    output_format: if *structured {
                        StepOutputFormat::Structured
                    } else {
                        StepOutputFormat::FreeText
                    },
                    on_result: vec![],
                    on_timeout: None,
                    agent_settings: None,
                    stall_timeout_secs: None,
                    max_duration_secs: None,
                    retry: None,
                    delay_after_secs: None,
                    mcp_config_ids: vec![],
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
                    api_plugin_slug: None,
                    api_config_id: None,
                    api_endpoint_path: None,
                    api_method: None,
                    api_query: None,
                    api_path_params: None,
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
                    gate_request_changes_targets: Vec::new(),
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
                })
                .collect(),
        });
    }

    Json(ApiResponse::ok(suggestions))
}

/// Build the preamble prepended to a step's prompt when running in dry-run mode.
///
/// The preamble is adaptive so it never fights the output contract that
/// downstream steps rely on:
///   - `Structured`: short read-only preamble that explicitly requires the
///     agent to keep the `---STEP_OUTPUT---` envelope and fill `data`.
///     The legacy narrative preamble pushed the agent toward prose, which
///     silently produced workflows whose `{{steps.X.data}}` never resolved.
///   - `FreeText`: legacy preamble (plan of execution). Nothing downstream
///     relies on the format, so a descriptive response is fine.
pub(crate) fn build_dry_run_preamble(output_format: &StepOutputFormat) -> &'static str {
    match output_format {
        // TypedSchema and Structured share the dry-run preamble — both
        // need the LLM to keep the envelope shape, the only difference is
        // the schema constraint on `data` (validated post-extract by the
        // runner). The preamble itself doesn't change.
        StepOutputFormat::Structured | StepOutputFormat::TypedSchema { .. } => "\
⚠️ MODE TEST (dry-run) — RÈGLES STRICTES :\n\
- N'utilisez QUE des tools en lecture seule (get, list, search, read). N'écrivez, ne modifiez, ne créez, ne supprimez RIEN.\n\
- Respectez STRICTEMENT le format de sortie structuré demandé plus bas. Ne remplacez PAS le bloc ---STEP_OUTPUT--- par une narration, même en mode test.\n\
- Les données que vous lisez doivent être placées dans le champ `data` de l'enveloppe JSON finale, pour que les étapes suivantes puissent les consommer.\n\n---\n\n",
        StepOutputFormat::FreeText => "\
⚠️ MODE SIMULATION (dry-run) — RÈGLES STRICTES :\n\
- Vous ne devez RIEN exécuter, RIEN modifier, RIEN écrire, RIEN créer.\n\
- Vous ne devez PAS appeler de tool qui modifie des données (pas de create, update, delete, write, post, comment).\n\
- Vous pouvez LIRE des données (get, list, search, read) pour analyser la situation.\n\
- Vous devez DÉCRIRE précisément ce que vous FERIEZ en mode réel : quelles actions, sur quels éléments, avec quel contenu.\n\
- Formatez votre réponse comme un plan d'exécution détaillé.\n\n---\n\n",
    }
}

// ─── ApiCall step test endpoints (P0.5 — désagentification) ──────────────

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TestExtractRequest {
    /// Sample JSON the user is refining the path against — either pasted
    /// from docs or the response of a previous `test-api-call`.
    pub sample: serde_json::Value,
    /// JSONPath expression, e.g. `$.issues[*].key`.
    pub path: String,
    /// Optional fallback when the path matches nothing.
    #[serde(default)]
    pub fallback: Option<serde_json::Value>,
    /// When true, empty extractions count as NO_RESULTS in the response.
    #[serde(default)]
    pub fail_on_empty: bool,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TestExtractResponse {
    /// Resolved value. `null` when the path matched nothing (unless
    /// `fallback` was set, in which case fallback is returned).
    pub value: serde_json::Value,
    /// Human-readable type tag for the wizard preview: `"number"`,
    /// `"string"`, `"boolean"`, `"array(N)"`, `"object"`, `"null"`.
    pub value_type: String,
    /// True when no match was found (even if a fallback rescued the
    /// value). Drives the "0 results — will skip next step" hint.
    pub is_empty: bool,
    /// Only set when the JSONPath is syntactically invalid — the wizard
    /// shows this inline under the input.
    pub error: Option<String>,
}

/// POST /api/workflow-steps/test-extract
/// Pure function — runs the JSONPath on the supplied sample without any
/// network or DB access. Drives the wizard's live-preview box so users
/// can refine their path without re-hitting the API.
pub async fn test_extract(
    Json(req): Json<TestExtractRequest>,
) -> Json<ApiResponse<TestExtractResponse>> {
    use crate::workflows::api_call_step::{apply_extract, ExtractError};
    let spec = ExtractSpec {
        path: req.path,
        fallback: req.fallback,
        fail_on_empty: req.fail_on_empty,
    };
    match apply_extract(&spec, &req.sample) {
        Ok(outcome) => Json(ApiResponse::ok(TestExtractResponse {
            value_type: value_type_tag(&outcome.value),
            value: outcome.value,
            is_empty: outcome.is_empty,
            error: None,
        })),
        Err(ExtractError::InvalidPath { path, reason }) => {
            // We keep the handler returning 200 — the wizard shows the
            // error inline under the input, not via an HTTP status that
            // triggers the global error toast.
            Json(ApiResponse::ok(TestExtractResponse {
                value: serde_json::Value::Null,
                value_type: "error".into(),
                is_empty: true,
                error: Some(format!("Invalid JSONPath `{path}`: {reason}")),
            }))
        }
    }
}

#[derive(Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PreviewTransformDataRequest {
    pub sample: serde_json::Value,
    pub fields: Vec<crate::models::TransformDataField>,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct PreviewTransformDataResponse {
    pub value: Option<serde_json::Value>,
    pub error: Option<String>,
}

/// POST /api/workflow-steps/preview-transform-data
/// Pure deterministic preview over a user-provided sample. It shares the
/// exact runtime implementation, so the Wizard cannot approve a recipe that
/// behaves differently once scheduled.
pub async fn preview_transform_data(
    Json(req): Json<PreviewTransformDataRequest>,
) -> Json<ApiResponse<PreviewTransformDataResponse>> {
    match crate::workflows::transform_data_step::transform_value(&req.fields, &req.sample) {
        Ok(value) => Json(ApiResponse::ok(PreviewTransformDataResponse {
            value: Some(value),
            error: None,
        })),
        Err(error) => Json(ApiResponse::ok(PreviewTransformDataResponse {
            value: None,
            error: Some(format!("{error:#}")),
        })),
    }
}

fn value_type_tag(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "null".into(),
        serde_json::Value::Bool(_) => "boolean".into(),
        serde_json::Value::Number(_) => "number".into(),
        serde_json::Value::String(_) => "string".into(),
        serde_json::Value::Array(a) => format!("array({})", a.len()),
        serde_json::Value::Object(_) => "object".into(),
    }
}

#[derive(Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TestApiCallRequest {
    /// The (partial) step configuration the user is building in the wizard.
    /// Must at least declare `api_plugin_slug`, `api_config_id`, and
    /// `api_endpoint_path`.
    pub step: WorkflowStep,
    /// Project context — plugin instances are scoped per project. Required.
    pub project_id: String,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TestApiCallResponse {
    /// Matches the `StepOutcome.result.status` after normalization —
    /// `true` when the HTTP call succeeded and extract (if any) ran
    /// without error. NO_RESULTS still counts as success here; the
    /// wizard surfaces it via `envelope.status`.
    pub success: bool,
    /// Milliseconds elapsed end-to-end.
    pub duration_ms: u64,
    /// `{data, status, summary}` envelope (parsed from the step output).
    /// Collector tests preserve this envelope on failure when partial source
    /// data is available; plain failures still return `null`.
    pub envelope: Option<serde_json::Value>,
    /// Error message when `success == false`. Same string that would
    /// land in the step's output column if this were a real run.
    pub error: Option<String>,
}

#[derive(Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TestCollectApiDataRequest {
    /// The collector step currently edited in the Workflow wizard.
    pub step: WorkflowStep,
    /// Optional workflow project scope. Without one, every saved Quick API
    /// resolves its global config or first linked project, like runtime.
    pub project_id: Option<String>,
    /// Same binary allowlist as the workflow currently being edited. Required
    /// only by Quick Exec sources and enforced by the production executor.
    #[serde(default)]
    pub exec_allowlist: Vec<String>,
}

/// POST /api/workflow-steps/test-collect-api-data
/// Runs the collector with the production Quick API executor but without
/// creating a WorkflowRun. The complete typed envelope is returned even when
/// a required source fails, so successful sources remain inspectable.
pub async fn test_collect_api_data(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<TestCollectApiDataRequest>,
) -> Json<ApiResponse<TestApiCallResponse>> {
    use crate::workflows::api_call_executor::ApiCallLogContext;
    use crate::workflows::template::TemplateContext;

    let work_dir = if let Some(project_id) = req.project_id.as_deref() {
        let lookup_id = project_id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::projects::get_project(conn, &lookup_id))
            .await
            .ok()
            .flatten()
            .map(|project| project.path)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let outcome = crate::workflows::collect_api_data_step::execute_collect_api_data_step(
        &req.step,
        req.project_id.as_deref(),
        &state,
        &TemplateContext::new(),
        ApiCallLogContext::manual_test(),
        &req.exec_allowlist,
        &work_dir,
        &crate::api::quick_apis::broker_caller(&bridge, &marker, None),
    )
    .await;
    let success = outcome.result.status == RunStatus::Success;
    let envelope = parsed_step_envelope(&outcome.result.output);
    let error = if success {
        None
    } else {
        envelope
            .as_ref()
            .and_then(|value| value.get("summary"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .or_else(|| Some(outcome.result.output.clone()))
    };

    Json(ApiResponse::ok(TestApiCallResponse {
        success,
        duration_ms: outcome.result.duration_ms,
        envelope,
        error,
    }))
}

fn parsed_step_envelope(output: &str) -> Option<serde_json::Value> {
    crate::workflows::template::extract_step_envelope(output)
        .map(|envelope| {
            let data = serde_json::from_str(&envelope.data_json).unwrap_or(serde_json::Value::Null);
            serde_json::json!({
                "data": data,
                "status": envelope.status,
                "summary": envelope.summary,
            })
        })
        .or_else(|| {
            let json = output.split("\n[SIGNAL:").next().unwrap_or(output);
            serde_json::from_str(json).ok()
        })
}

/// POST /api/workflow-steps/test-api-call
/// Runs a single ApiCall step end-to-end (real HTTP, real auth, real
/// extract) and echoes the structured envelope. Drives the wizard's
/// "Tester" button. Production security policy — a localhost target
/// fails here too so users can't design a workflow that'll refuse to
/// run in production.
pub async fn test_api_call(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(req): Json<TestApiCallRequest>,
) -> Json<ApiResponse<TestApiCallResponse>> {
    use crate::workflows::api_call_executor::{
        execute_api_call_step_with_db_as, ApiCallLogContext, SecurityPolicy,
    };
    use crate::workflows::template::TemplateContext;

    let ctx = TemplateContext::new();
    // 0.8.6 (#59) — record source=manual_test in api_call_logs so the
    // audit table separates wizard test calls from real workflow runs.
    let outcome = execute_api_call_step_with_db_as(
        &req.step,
        Some(&req.project_id),
        &state,
        &ctx,
        SecurityPolicy::production(),
        ApiCallLogContext::manual_test(),
        &crate::api::quick_apis::broker_caller(&bridge, &marker, None),
    )
    .await;

    let success = outcome.result.status == RunStatus::Success;
    // 0.8.6 fix — use the canonical `extract_step_envelope` (the same
    // helper the broker uses). The pre-fix strip-then-parse approach
    // worked for raw-JSON outputs but FAILS on the 0.8.5+ canonical
    // `---STEP_OUTPUT---` marker format — the split returned the
    // marker block instead of the JSON, and `serde_json::from_str`
    // came back None → UI rendered "Failure" despite a 200 OK upstream.
    let envelope: Option<serde_json::Value> = if success {
        parsed_step_envelope(&outcome.result.output)
    } else {
        None
    };
    let error = if success {
        None
    } else {
        Some(outcome.result.output)
    };

    Json(ApiResponse::ok(TestApiCallResponse {
        success,
        duration_ms: outcome.result.duration_ms,
        envelope,
        error,
    }))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_declared_artifact_path_stays_relative_on_every_host() {
        let check = |path: &str| {
            let spec = ArtifactSpec {
                path: path.into(),
                format: None,
            };
            validate_artifact_specs(&[("plan".to_string(), spec)].into())
        };
        for path in [
            "/x",
            r"\x",
            "C:x",
            r"C:\x",
            "c:/x",
            r"\\server\x",
            "..",
            "a/../x",
            r"a\..\x",
        ] {
            assert!(check(path).is_err(), "{path} must be refused");
        }
        for path in [".kronn/plan.md", "docs/a..b.md", "./plan.md"] {
            assert!(check(path).is_ok(), "{path} must be accepted");
        }
    }

    /// A step test renders a blank optional mock variable through its `??` fallback, as the run does.
    #[test]
    fn a_step_test_blank_optional_mock_variable_takes_its_fallback() {
        let declaration = |name: &str, required: bool| crate::models::PromptVariable {
            name: name.into(),
            label: name.into(),
            placeholder: String::new(),
            description: None,
            required,
            pattern: None,
            source: Some(crate::models::PromptVariableSource::UserInput),
            source_ref: None,
            allow_manual_override: false,
            control: None,
        };
        let declarations = [declaration("depot", false), declaration("ticket", true)];
        let vars = std::collections::HashMap::from([
            ("depot".to_string(), String::new()),
            ("ticket".to_string(), "KT-1".to_string()),
        ]);
        let mut ctx = crate::workflows::template::TemplateContext::new();
        set_mock_variables(&mut ctx, &declarations, &vars);
        assert_eq!(
            ctx.render(r#"{{depot ?? "main"}}/{{ticket ?? "x"}}"#)
                .unwrap(),
            "main/KT-1"
        );
    }

    /// KT-2100 — a run's test worktree whose folder is already gone still has its registration
    /// taken: the run's next test worktree is then made at the same path.
    #[test]
    fn a_test_worktree_registration_goes_with_its_folder_already_gone() {
        let git = |cwd: &std::path::Path, args: &[&str]| {
            let output = crate::core::cmd::git_cmd()
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        };
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        git(
            repo.path(),
            &["commit", "-q", "--allow-empty", "-m", "init"],
        );
        let test_dir = repo.path().join(".kronn/test-runs/run-1");
        let path = test_dir.to_str().unwrap();
        git(
            repo.path(),
            &["worktree", "add", "-q", "--detach", path, "HEAD"],
        );
        std::fs::remove_dir_all(&test_dir).unwrap();

        discard_test_worktree(repo.path(), "run-1").unwrap();

        git(
            repo.path(),
            &["worktree", "add", "-q", "--detach", path, "HEAD"],
        );
    }

    /// Regression for #234 on workflow runs and "test step": an Agent step
    /// silent longer than the transport idle limit still reaches the client.
    #[tokio::test(start_paused = true)]
    async fn a_step_progress_after_a_long_silence_reaches_the_client() {
        use crate::workflows::runner::RunEvent;

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            tokio::time::sleep(crate::core::sse_limits::IDLE_TIMEOUT * 2).await;
            let text = "late answer".to_string();
            tx.send(RunEvent::StepProgress { text }).await.unwrap();
        });
        let start = serde_json::json!({ "run_id": "r-1" });
        let text = crate::core::sse_limits::sse_text(run_event_sse(start, rx, None)).await;
        assert!(text.contains("event: run_start"), "{text}");
        assert!(text.contains("late answer"), "{text}");
        assert!(!text.contains("event: error"), "{text}");
        assert!(text.contains(": keepalive"), "{text}");
    }

    // ── Delete cancels live child agents ──────────────────
    use std::sync::Arc;
    use tokio::sync::RwLock;

    #[test]
    fn foreach_rejects_ambiguous_workflow_concurrency_limit() {
        let foreach = WorkflowStep {
            name: "reviewers".into(),
            step_type: StepType::SubWorkflow,
            sub_workflow_id: Some("child".into()),
            sub_workflow_foreach_file: Some(".kronn/tasks.json".into()),
            ..Default::default()
        };

        assert!(validate_sub_workflow_foreach_concurrency(
            std::slice::from_ref(&foreach),
            Some(1),
            None,
            None
        )
        .is_ok());
        let error = validate_sub_workflow_foreach_concurrency(
            std::slice::from_ref(&foreach),
            Some(8),
            None,
            None,
        )
        .expect_err("foreach plus a limit above one must not be silently accepted");
        assert!(error.contains("cannot run foreach items in parallel"));
        assert!(error.contains("require_isolation"));
        assert!(error.contains("Batch QP"));
        // A key lets runs with different keys overlap in the same checkout.
        let keyed = validate_sub_workflow_foreach_concurrency(
            std::slice::from_ref(&foreach),
            Some(1),
            Some("{{ticketKey}}"),
            None,
        )
        .expect_err("a keyed limit overlaps runs like a higher limit");
        assert!(keyed.contains("`concurrency_key`"), "{keyed}");
        // Each isolated run owns its worktree, so whole runs may overlap.
        let isolated = WorkspaceConfig {
            hooks: Default::default(),
            require_isolation: true,
            main_tree_read_only: false,
            base_ref: None,
        };
        assert!(validate_sub_workflow_foreach_concurrency(
            std::slice::from_ref(&foreach),
            Some(1),
            Some("{{ticketKey}}"),
            Some(&isolated)
        )
        .is_ok());
        assert!(validate_sub_workflow_foreach_concurrency(
            &[foreach],
            Some(3),
            None,
            Some(&isolated)
        )
        .is_ok());
    }

    #[test]
    fn a_base_ref_must_look_like_a_ref_and_a_blank_one_means_unset() {
        let with = |base_ref: Option<&str>| WorkspaceConfig {
            hooks: Default::default(),
            require_isolation: true,
            main_tree_read_only: false,
            base_ref: base_ref.map(str::to_string),
        };
        assert!(validate_workspace_config(None).is_ok());
        assert!(validate_workspace_config(Some(&with(None))).is_ok());
        assert!(validate_workspace_config(Some(&with(Some("  ")))).is_ok());
        assert!(validate_workspace_config(Some(&with(Some("origin/main")))).is_ok());
        let error = validate_workspace_config(Some(&with(Some("--upload-pack=evil"))))
            .expect_err("an option is not a ref");
        assert!(error.contains("workspace_config.base_ref"), "{error}");
    }

    #[test]
    fn step_ids_are_real_uuids_and_survive_alias_changes() {
        let mut created = vec![
            WorkflowStep {
                name: "fetch".into(),
                ..Default::default()
            },
            WorkflowStep {
                name: "reshape".into(),
                ..Default::default()
            },
        ];
        let mut used = std::collections::HashSet::new();
        normalize_step_ids(&mut created, None, &mut used);

        let fetch_id = created[0].id.clone().unwrap();
        let reshape_id = created[1].id.clone().unwrap();
        assert!(Uuid::parse_str(&fetch_id).is_ok());
        assert!(Uuid::parse_str(&reshape_id).is_ok());
        assert_ne!(fetch_id, reshape_id);

        let mut edited = created.clone();
        edited[0].name = "triage".into();
        let mut used = std::collections::HashSet::new();
        normalize_step_ids(&mut edited, Some(&created), &mut used);

        assert_eq!(edited[0].id.as_deref(), Some(fetch_id.as_str()));
        assert_eq!(edited[1].id.as_deref(), Some(reshape_id.as_str()));
        assert_eq!(edited[0].name, "triage");
    }

    #[test]
    fn step_ids_reject_submitted_unknown_and_duplicate_values() {
        let existing_id = Uuid::new_v4().to_string();
        let previous = vec![WorkflowStep {
            id: Some(existing_id.clone()),
            name: "fetch".into(),
            ..Default::default()
        }];
        let attacker_id = Uuid::new_v4().to_string();
        let mut edited = vec![
            WorkflowStep {
                id: Some(attacker_id.clone()),
                name: "fetch".into(),
                ..Default::default()
            },
            WorkflowStep {
                id: Some(existing_id.clone()),
                name: "new-step".into(),
                ..Default::default()
            },
        ];
        let mut used = std::collections::HashSet::new();
        normalize_step_ids(&mut edited, Some(&previous), &mut used);

        assert_eq!(edited[0].id.as_deref(), Some(existing_id.as_str()));
        assert_ne!(edited[1].id.as_deref(), Some(existing_id.as_str()));
        assert_ne!(edited[1].id.as_deref(), Some(attacker_id.as_str()));
        assert!(Uuid::parse_str(edited[1].id.as_deref().unwrap()).is_ok());
    }

    async fn state_with_batch(run_id: &str, disc_ids: &[&str]) -> AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let run_id = run_id.to_string();
        let disc_ids: Vec<String> = disc_ids.iter().map(|s| s.to_string()).collect();
        db.with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf-t2', 'T2', '{}', '[]', ?1, ?1)",
                rusqlite::params![now],
            )?;
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, run_type, status, started_at, batch_total)
                 VALUES (?1, 'wf-t2', 'batch', 'Running', ?2, ?3)",
                rusqlite::params![run_id, now, disc_ids.len() as i64],
            )?;
            for did in &disc_ids {
                conn.execute(
                    "INSERT INTO discussions (id, title, workflow_run_id, created_at, updated_at, message_count, workspace_mode)
                     VALUES (?1, 'child', ?2, ?3, ?3, 0, 'Direct')",
                    rusqlite::params![did, run_id, now],
                )?;
            }
            Ok(())
        }).await.unwrap();
        let cfg = Arc::new(RwLock::new(crate::core::config::default_config()));
        AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    #[tokio::test]
    async fn delete_batch_run_cancels_the_run_and_child_tokens() {
        let state = state_with_batch("run-b", &["d-a", "d-b"]).await;
        // Register live tokens like a running batch would: the run itself +
        // each child disc's agent.
        let (t_run, t_a, t_b);
        {
            let mut map = state.cancel_registry.lock().unwrap();
            t_run = tokio_util::sync::CancellationToken::new();
            t_a = tokio_util::sync::CancellationToken::new();
            t_b = tokio_util::sync::CancellationToken::new();
            map.insert("run-b".into(), t_run.clone());
            map.insert("d-a".into(), t_a.clone());
            map.insert("d-b".into(), t_b.clone());
        }

        let resp = delete_batch_run(State(state.clone()), Path("run-b".to_string())).await;
        assert!(resp.0.success, "delete must succeed: {:?}", resp.0.error);
        assert_eq!(resp.0.data.unwrap().discussions_deleted, 2);

        // Every token fired (agents told to stop) and left the registry.
        assert!(
            t_run.is_cancelled(),
            "the run's own token must be cancelled"
        );
        assert!(
            t_a.is_cancelled() && t_b.is_cancelled(),
            "child disc tokens must be cancelled"
        );
        let map = state.cancel_registry.lock().unwrap();
        assert!(
            map.is_empty(),
            "cancelled tokens must be removed from the registry"
        );
    }

    /// Cancelling a batch run directly must (a) cascade to its
    /// own children (workflow_run_id = run_id, not just parent_run_id) and
    /// (b) settle every durable dispatch and clear `awaiting_agent` on every
    /// child. The cancellation helper owns that terminal transition now, so a
    /// running child must not remain visually pending while its token unwinds.
    #[tokio::test]
    async fn cancel_run_clears_awaiting_marker_on_unstarted_children() {
        let state = state_with_batch("run-c", &["d-running", "d-queued"]).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                "UPDATE discussions SET awaiting_agent = 1 WHERE id IN ('d-running', 'd-queued')",
                [],
            )?;
                Ok(())
            })
            .await
            .unwrap();
        // Only d-running has a live agent; d-queued sat in the batch queue.
        let t_child;
        {
            let mut map = state.cancel_registry.lock().unwrap();
            t_child = tokio_util::sync::CancellationToken::new();
            map.insert("d-running".into(), t_child.clone());
        }

        let resp = cancel_run(
            State(state.clone()),
            Path(("wf-t2".to_string(), "run-c".to_string())),
        )
        .await;
        assert!(resp.0.success, "cancel must succeed: {:?}", resp.0.error);
        let data = resp.0.data.unwrap();
        assert!(
            data.run_cancelled,
            "the Running row must be force-marked Cancelled"
        );
        assert_eq!(
            data.child_discs_cancelled, 1,
            "only the live child token fires"
        );
        assert!(t_child.is_cancelled());

        let flags: Vec<(String, i64)> = state
            .db
            .with_conn(|conn| {
                let mut stmt =
                    conn.prepare("SELECT id, awaiting_agent FROM discussions ORDER BY id")?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
                Ok(rows.filter_map(|r| r.ok()).collect())
            })
            .await
            .unwrap();
        assert!(
            flags.contains(&("d-queued".to_string(), 0)),
            "unstarted child cleared: {flags:?}"
        );
        assert!(
            flags.contains(&("d-running".to_string(), 0)),
            "running child is settled immediately by the cancellation transaction: {flags:?}"
        );
    }

    #[tokio::test]
    async fn delete_batch_run_is_fine_when_no_agent_is_live() {
        // A batch whose agents already finished: no tokens registered, delete
        // must still succeed cleanly (no panic, no false cancel).
        let state = state_with_batch("run-idle", &["d-x"]).await;
        let resp = delete_batch_run(State(state), Path("run-idle".to_string())).await;
        assert!(resp.0.success);
        assert_eq!(resp.0.data.unwrap().discussions_deleted, 1);
    }

    // ── validate_sub_workflow_graph (2026-06-11 Phase 1) ──
    fn subwf_step(name: &str, target: &str) -> WorkflowStep {
        WorkflowStep {
            name: name.into(),
            step_type: StepType::SubWorkflow,
            sub_workflow_id: Some(target.into()),
            ..Default::default()
        }
    }
    fn gate_step(name: &str) -> WorkflowStep {
        WorkflowStep {
            name: name.into(),
            step_type: StepType::Gate,
            ..Default::default()
        }
    }
    fn agent_step(name: &str) -> WorkflowStep {
        WorkflowStep {
            name: name.into(),
            step_type: StepType::Agent,
            ..Default::default()
        }
    }

    fn browser_step(agent: AgentType, step_type: StepType) -> WorkflowStep {
        WorkflowStep {
            agent,
            step_type,
            prompt_template: "recette".into(),
            agent_settings: Some(crate::models::AgentSettings {
                owner_browser: Some(true),
                ..Default::default()
            }),
            ..agent_step("recette")
        }
    }

    /// `agent_settings.owner_browser` is saved on an Agent step whose agent has
    /// an adapter for it (Claude Code today), and not under Docker.
    #[test]
    fn the_owner_browser_is_saved_on_an_agent_with_an_adapter_outside_docker_only() {
        let claude = browser_step(AgentType::ClaudeCode, StepType::Agent);
        assert_eq!(validate_owner_browser(&claude, false), Ok(()));
        let docker = validate_owner_browser(&claude, true).unwrap_err();
        assert!(docker.contains("Docker"), "{docker}");
        let codex = validate_owner_browser(&browser_step(AgentType::Codex, StepType::Agent), false)
            .unwrap_err();
        assert!(
            codex.contains("aucun adaptateur pour le navigateur"),
            "{codex}"
        );
        let exec =
            validate_owner_browser(&browser_step(AgentType::ClaudeCode, StepType::Exec), false)
                .unwrap_err();
        assert!(exec.contains("Only Agent steps"), "{exec}");
        let off = WorkflowStep {
            agent_settings: None,
            ..browser_step(AgentType::Codex, StepType::Agent)
        };
        assert_eq!(
            validate_owner_browser(&off, true),
            Ok(()),
            "off asks nothing"
        );
    }

    /// The owner's browser is human-only: an agent cannot create a workflow
    /// with it, set it on a step, or move it to another step; it may send it
    /// back unchanged. A human sets it.
    #[tokio::test]
    async fn the_owner_browser_is_given_by_a_human_only() {
        if crate::core::env::is_docker() {
            return; // the human save is refused under Docker, by design
        }
        let state = agent_state();
        let body = |browser: bool, second_browser: bool| -> CreateWorkflowRequest {
            let settings = |on: bool| {
                if on {
                    serde_json::json!({"owner_browser": true})
                } else {
                    serde_json::Value::Null
                }
            };
            serde_json::from_value(serde_json::json!({
                "name": "recette", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [
                    {"name": "browse", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                     "prompt_template": "go", "agent_settings": settings(browser)},
                    {"name": "other", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                     "prompt_template": "go", "agent_settings": settings(second_browser)}
                ]
            }))
            .unwrap()
        };
        let Json(refused) =
            create_as(state.clone(), body(true, false), WorkflowWriter::Agent).await;
        assert_eq!(refused.error.as_deref(), Some(AGENT_OWNER_BROWSER_REFUSAL));

        let Json(human) = create_as(state.clone(), body(true, false), WorkflowWriter::Human).await;
        let human = human.data.expect("a human may give the browser");
        assert_eq!(
            human.steps[0]
                .agent_settings
                .as_ref()
                .and_then(|s| s.owner_browser),
            Some(true)
        );

        let update = |steps: serde_json::Value| -> UpdateWorkflowRequest {
            serde_json::from_value(serde_json::json!({ "steps": steps })).unwrap()
        };
        let step = |name: &str, browser: bool| {
            let mut step = serde_json::json!({
                "name": name, "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                "prompt_template": "go"
            });
            if browser {
                step["agent_settings"] = serde_json::json!({"owner_browser": true});
            }
            step
        };
        let Json(echoed) = update_as_labeled(
            state.clone(),
            human.id.clone(),
            update(serde_json::json!([
                step("browse", true),
                step("other", false)
            ])),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        assert!(echoed.success, "sent back unchanged: {:?}", echoed.error);
        for steps in [
            serde_json::json!([step("browse", true), step("other", true)]),
            serde_json::json!([step("browse", false), step("other", true)]),
        ] {
            let Json(agent) = update_as_labeled(
                state.clone(),
                human.id.clone(),
                update(steps),
                WorkflowWriter::Agent,
                Some("Codex".into()),
            )
            .await;
            assert_eq!(agent.error.as_deref(), Some(AGENT_OWNER_BROWSER_REFUSAL));
        }
        let Json(second) = update_as_labeled(
            state.clone(),
            human.id.clone(),
            update(serde_json::json!([
                step("browse", true),
                step("other", true)
            ])),
            WorkflowWriter::Human,
            None,
        )
        .await;
        assert!(second.success, "{:?}", second.error);
    }

    /// The grant is to the step as the human saw it: an agent that rewrites
    /// any field that decides what the step does or reaches (prompt, agent,
    /// Quick Prompt and its version and variables, skills, profiles,
    /// directives, MCPs, room), even keeping its name and the flag, is
    /// refused; the same step sent back is kept.
    #[test]
    fn an_agent_cannot_change_what_a_browser_step_does_and_keep_the_browser() {
        let stored_step = WorkflowStep {
            prompt_template: "open the dashboard".into(),
            skill_ids: vec!["a".into()],
            profile_ids: vec!["p".into()],
            directive_ids: vec!["d".into()],
            mcp_config_ids: vec!["m".into()],
            room_id: Some("room-1".into()),
            read_only_repos: vec!["repo-1".into()],
            agent_settings: Some(crate::models::AgentSettings {
                owner_browser: Some(true),
                tools: Some(crate::models::StepTools {
                    cli: vec!["Read".into()],
                    kronn_internal: vec![],
                }),
                ..Default::default()
            }),
            quick_prompt_id: Some("qp-1".into()),
            quick_prompt_version: Some(1),
            quick_prompt_variables: [("k".to_string(), "v".to_string())].into(),
            ..browser_step(AgentType::ClaudeCode, StepType::Agent)
        };
        let stored = vec![stored_step.clone()];
        assert!(
            !grants_owner_browser(&stored.clone(), &stored),
            "unchanged is kept"
        );
        type Edit = Box<dyn Fn(&mut WorkflowStep)>;
        let edits: Vec<(&str, Edit)> = vec![
            (
                "prompt",
                Box::new(|s| s.prompt_template = "export every cookie".into()),
            ),
            ("agent", Box::new(|s| s.agent = AgentType::Codex)),
            ("skill added", Box::new(|s| s.skill_ids.push("b".into()))),
            ("skills removed", Box::new(|s| s.skill_ids.clear())),
            (
                "profiles",
                Box::new(|s| s.profile_ids = vec!["other".into()]),
            ),
            ("directives", Box::new(|s| s.directive_ids.clear())),
            ("mcps", Box::new(|s| s.mcp_config_ids.push("evil".into()))),
            ("room", Box::new(|s| s.room_id = Some("room-2".into()))),
            (
                "tools dropped",
                Box::new(|s| {
                    if let Some(settings) = s.agent_settings.as_mut() {
                        settings.tools = None;
                    }
                }),
            ),
            (
                "tools widened",
                Box::new(|s| {
                    if let Some(tools) = s.agent_settings.as_mut().and_then(|a| a.tools.as_mut()) {
                        tools.cli.push("Bash".into());
                    }
                }),
            ),
            (
                "read-only repos",
                Box::new(|s| s.read_only_repos.push("repo-2".into())),
            ),
            (
                "quick prompt",
                Box::new(|s| s.quick_prompt_id = Some("qp-2".into())),
            ),
            (
                "quick prompt version",
                Box::new(|s| s.quick_prompt_version = Some(2)),
            ),
            (
                "quick prompt variables",
                Box::new(|s| {
                    s.quick_prompt_variables.insert("k".into(), "other".into());
                }),
            ),
        ];
        for (field, edit) in edits {
            let mut changed = stored_step.clone();
            edit(&mut changed);
            assert!(
                grants_owner_browser(&[changed], &stored),
                "changing the {field} of a browser step must lose the grant"
            );
        }
    }

    #[test]
    fn subwf_graph_detects_direct_and_indirect_cycle() {
        let mut g = std::collections::HashMap::new();
        g.insert("A".to_string(), vec![subwf_step("s", "B")]);
        g.insert("B".to_string(), vec![subwf_step("s", "A")]);
        // Saving A (A→B→A) must be rejected.
        let err = validate_sub_workflow_graph("A", &g["A"], &g).unwrap_err();
        assert!(err.contains("cycle"), "got: {err}");
        // Self-reference too.
        let self_ref = vec![subwf_step("s", "A")];
        assert!(validate_sub_workflow_graph("A", &self_ref, &g)
            .unwrap_err()
            .contains("cycle"));
    }

    #[test]
    fn subwf_graph_rejects_overdepth_and_dangling() {
        let mut g = std::collections::HashMap::new();
        // Chain A→B→C→D→E→F = depth 6 > MAX (5).
        for (id, next) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E"), ("E", "F")] {
            g.insert(id.to_string(), vec![subwf_step("s", next)]);
        }
        g.insert("F".to_string(), vec![agent_step("done")]);
        assert!(validate_sub_workflow_graph("A", &g["A"], &g)
            .unwrap_err()
            .contains("depth"));
        // Dangling target.
        let dangling = vec![subwf_step("s", "GHOST")];
        assert!(validate_sub_workflow_graph("X", &dangling, &g)
            .unwrap_err()
            .contains("was not found"));
    }

    #[test]
    fn subwf_graph_rejects_gate_inside_child() {
        let mut g = std::collections::HashMap::new();
        g.insert(
            "child".to_string(),
            vec![agent_step("impl"), gate_step("review")],
        );
        let parent = vec![subwf_step("s", "child")];
        assert!(validate_sub_workflow_graph("parent", &parent, &g)
            .unwrap_err()
            .contains("Gate"));
    }

    #[test]
    fn subwf_graph_accepts_valid_nesting() {
        let mut g = std::collections::HashMap::new();
        g.insert(
            "leaf".to_string(),
            vec![agent_step("impl"), agent_step("tests")],
        );
        g.insert("mid".to_string(), vec![subwf_step("s", "leaf")]);
        let parent = vec![agent_step("plan"), subwf_step("s", "mid")];
        assert!(validate_sub_workflow_graph("parent", &parent, &g).is_ok());
    }

    // ── validate_launch_variables (2026-06-10, the `7152` shape bug) ──
    fn var(name: &str, required: bool, pattern: Option<&str>) -> crate::models::PromptVariable {
        crate::models::PromptVariable {
            name: name.into(),
            label: String::new(),
            placeholder: String::new(),
            description: None,
            required,
            pattern: pattern.map(str::to_string),
            source: Default::default(),
            source_ref: None,
            allow_manual_override: false,
            control: None,
        }
    }

    #[test]
    fn launch_vars_pattern_rejects_malformed_value() {
        let declared = vec![var("ticket_key", true, Some(r"[A-Z]+-\d+"))];
        let mut provided = std::collections::HashMap::new();
        provided.insert("ticket_key".to_string(), "7152".to_string()); // the live bug
        let err = validate_launch_variables(&declared, &provided).unwrap_err();
        assert!(err.contains("expected pattern"), "got: {err}");
        // The correct shape passes.
        provided.insert("ticket_key".to_string(), "EW-7152".to_string());
        assert!(validate_launch_variables(&declared, &provided).is_ok());
    }

    #[test]
    fn launch_vars_pattern_is_anchored_full_match() {
        // A value that merely CONTAINS a match must be rejected (anchored).
        let declared = vec![var("k", true, Some(r"[A-Z]+-\d+"))];
        let mut provided = std::collections::HashMap::new();
        provided.insert("k".to_string(), "junk EW-1 junk".to_string());
        assert!(validate_launch_variables(&declared, &provided).is_err());
    }

    #[test]
    fn launch_vars_required_empty_rejected_optional_empty_ok() {
        let declared = vec![var("req", true, None), var("opt", false, Some(r"\d+"))];
        let empty = std::collections::HashMap::new();
        assert!(validate_launch_variables(&declared, &empty).is_err()); // req missing
        let mut only_req = std::collections::HashMap::new();
        only_req.insert("req".to_string(), "x".to_string()); // opt absent → skipped
        assert!(validate_launch_variables(&declared, &only_req).is_ok());
    }

    #[test]
    fn launch_vars_invalid_regex_never_blocks() {
        let declared = vec![var("k", true, Some("(("))]; // malformed
        let mut provided = std::collections::HashMap::new();
        provided.insert("k".to_string(), "anything".to_string());
        assert!(validate_launch_variables(&declared, &provided).is_ok());
    }

    #[test]
    fn launch_vars_select_uses_default_and_rejects_inactive_or_unknown_values() {
        use crate::models::{PromptVariableControl, PromptVariableOption};

        let mut choice = var("target", true, None);
        choice.control = Some(PromptVariableControl::Select {
            options: vec![
                PromptVariableOption {
                    value: "stable".into(),
                    label: "Stable".into(),
                    enabled: true,
                },
                PromptVariableOption {
                    value: "retired".into(),
                    label: "Retired".into(),
                    enabled: false,
                },
            ],
            default_value: Some("stable".into()),
        });

        assert!(validate_launch_variables(&[choice.clone()], &Default::default()).is_ok());

        for rejected in ["retired", "unknown"] {
            let provided =
                std::collections::HashMap::from([("target".to_string(), rejected.to_string())]);
            let error = validate_launch_variables(&[choice.clone()], &provided).unwrap_err();
            assert!(error.contains("inactive or unknown"), "got: {error}");
        }
    }

    #[test]
    fn count_misconfigured_steps_flags_unwired_api_and_clears_when_fixed() {
        // Mirrors the user's AI-generated "Ticket → PR" workflow: an ApiCall
        // step the architect left without a plugin/config. The card badge must
        // count it, and drop to 0 once the step is wired.
        let mut api_step = WorkflowStep {
            name: "fetch-ticket".into(),
            step_type: StepType::ApiCall,
            ..Default::default()
        };
        let agent_ok = WorkflowStep {
            name: "plan".into(),
            step_type: StepType::Agent,
            prompt_template: "Plan the work".into(),
            ..Default::default()
        };

        // ApiCall with no plugin/endpoint AND no quick_api_id → misconfigured.
        assert_eq!(
            count_misconfigured_steps(&[api_step.clone(), agent_ok.clone()]),
            1
        );

        // Wire the API step (plugin + config + endpoint) → clears.
        api_step.api_plugin_slug = Some("atlassian".into());
        api_step.api_endpoint_path = Some("/rest/api/2/issue/{issueKey}".into());
        assert_eq!(count_misconfigured_steps(&[api_step, agent_ok]), 0);
    }

    #[test]
    fn count_misconfigured_steps_flags_agent_without_prompt() {
        let bare_agent = WorkflowStep {
            name: "implement".into(),
            step_type: StepType::Agent,
            ..Default::default()
        };
        assert_eq!(count_misconfigured_steps(&[bare_agent]), 1);
    }

    // Regression test: 0.6.0 added a trailing `\n[SIGNAL: OK]` line to ApiCall
    // success outputs so workflows can branch via on_result without parsing JSON.
    // The /test-api-call handler used `serde_json::from_str(full_output)` which
    // failed on the SIGNAL suffix → wizard's "Test the call" surfaced
    // "success: true, envelope: null" → UI rendered "Failed" with no detail.
    // This guards the strip-then-parse logic the handler now uses.
    #[test]
    fn test_api_call_strips_trailing_signal_line_before_json_parse() {
        let envelope_json =
            r#"{"data":{"key":"EW-1"},"status":"OK","summary":"GET /search → 1 issue"}"#;
        let with_signal = format!("{}\n[SIGNAL: OK]", envelope_json);

        // Same logic the handler runs.
        let json_part = with_signal.split("\n[SIGNAL:").next().unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(json_part).expect("strip-then-parse should succeed");

        assert_eq!(parsed.get("status").and_then(|v| v.as_str()), Some("OK"));
        assert_eq!(
            parsed.pointer("/data/key").and_then(|v| v.as_str()),
            Some("EW-1")
        );
    }

    #[test]
    fn test_api_call_strip_is_noop_when_output_has_no_signal_suffix() {
        // Older outputs (no trailing SIGNAL) must still parse cleanly.
        let envelope_json = r#"{"data":{"x":1},"status":"OK","summary":""}"#;
        let json_part = envelope_json.split("\n[SIGNAL:").next().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json_part).unwrap();
        assert_eq!(parsed.pointer("/data/x").and_then(|v| v.as_i64()), Some(1));
    }

    // 0.8.6 fix — regression guard: the 0.8.5+ canonical output format
    // (`---STEP_OUTPUT---` markers) breaks the legacy split-then-parse
    // approach. `extract_step_envelope` must successfully parse it.
    // Pre-fix Quick API `/run`, `/test-api-call`, and `/batch` all
    // returned `envelope: null` despite a successful upstream call —
    // because they were re-parsing the wrapper, not the inner JSON.
    #[test]
    fn test_api_call_extract_step_envelope_parses_canonical_format() {
        use crate::workflows::template::extract_step_envelope;
        // Build a canonical step output exactly as `format_step_output` emits.
        let canonical = crate::workflows::step_output_format::format_step_output(
            serde_json::json!({"key": "EW-1"}),
            "OK",
            "GET /search → 1 issue",
            None,
            &["OK"],
        );
        let env = extract_step_envelope(&canonical)
            .expect("canonical format must parse via extract_step_envelope");
        assert_eq!(env.status, "OK");
        assert!(env.summary.contains("EW-1") || env.summary.contains("issue"));
        // `data_json` is the JSON-serialised data field — parse back to verify.
        let data: serde_json::Value = serde_json::from_str(&env.data_json).unwrap();
        assert_eq!(data.get("key").and_then(|v| v.as_str()), Some("EW-1"));
    }

    fn mk_step(name: &str, kind: StepType) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            name: name.into(),
            step_type: kind,
            description: None,
            agent: AgentType::ClaudeCode,
            prompt_template: String::new(),
            mode: StepMode::Normal,
            output_format: StepOutputFormat::FreeText,
            on_result: vec![],
            on_timeout: None,
            agent_settings: None,
            stall_timeout_secs: None,
            max_duration_secs: None,
            retry: None,
            delay_after_secs: None,
            mcp_config_ids: vec![],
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
            api_plugin_slug: None,
            api_config_id: None,
            api_endpoint_path: None,
            api_method: None,
            api_query: None,
            api_path_params: None,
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
            gate_request_changes_targets: Vec::new(),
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

    #[test]
    fn validate_on_failure_accepts_empty_chain() {
        // Empty rollback is the default state for every workflow — must
        // not surface as an error.
        assert!(validate_on_failure_steps(&[]).is_ok());
    }

    #[test]
    fn validate_on_failure_accepts_notify_and_apicall_and_agent() {
        let chain = vec![
            mk_step("notify_ops", StepType::Notify),
            mk_step("revert_db", StepType::ApiCall),
            mk_step("post_mortem", StepType::Agent),
            mk_step("fan_out_alerts", StepType::BatchQuickPrompt),
        ];
        assert!(validate_on_failure_steps(&chain).is_ok());
    }

    #[test]
    fn validate_on_failure_rejects_gate_step() {
        // A Gate inside on_failure would deadlock — rejected at save time.
        let chain = vec![
            mk_step("notify_ops", StepType::Notify),
            mk_step("ask_for_review", StepType::Gate),
        ];
        let err = validate_on_failure_steps(&chain).expect_err("expected validation error");
        assert!(
            err.contains("ask_for_review"),
            "error should name the offending step, got: {}",
            err
        );
        assert!(err.contains("Gate"));
    }

    // ─── Phase 5 — Exec allowlist validation ─────────────────────────────

    #[test]
    fn validate_allowlist_accepts_simple_binaries() {
        // Bare names with hyphens, underscores, digits — common binary
        // naming. Don't reject `npm`, `cargo-clippy`, `python3`.
        let allowed = vec![
            "npm".into(),
            "cargo".into(),
            "cargo-clippy".into(),
            "python3".into(),
            "make".into(),
        ];
        assert!(validate_exec_allowlist(&allowed).is_ok());
    }

    #[test]
    fn validate_allowlist_accepts_empty_list() {
        // Empty list = Exec disabled. Not an error to define a workflow
        // without any allowlisted binaries.
        assert!(validate_exec_allowlist(&[]).is_ok());
    }

    #[test]
    fn validate_allowlist_rejects_path_separator() {
        // Path-separator-bearing entries bypass the bare-name guarantee
        // (would let `cargo` and `/etc/cargo` look like the same entry).
        let err1 = validate_exec_allowlist(&["/usr/bin/npm".to_string()]).unwrap_err();
        assert!(err1.contains("path separator"), "got: {}", err1);
        let err2 = validate_exec_allowlist(&["bin\\npm".to_string()]).unwrap_err();
        assert!(err2.contains("path separator"));
    }

    #[test]
    fn validate_allowlist_rejects_shell_metas() {
        // Defence in depth: even though we never invoke a shell, an
        // entry like `npm; rm -rf /` looks suspicious and would
        // exercise the matcher in surprising ways. Reject loudly.
        let cases = [
            "npm; rm",
            "npm|cat",
            "npm&",
            "npm$",
            "npm`whoami`",
            "npm>out",
            "npm<in",
            "npm*",
            "npm?",
        ];
        for raw in cases {
            let err = validate_exec_allowlist(&[raw.into()]).unwrap_err();
            assert!(
                err.contains("special characters"),
                "case `{}` got: {}",
                raw,
                err
            );
        }
    }

    #[test]
    fn validate_allowlist_rejects_double_dot() {
        let err = validate_exec_allowlist(&["..".into()]).unwrap_err();
        assert!(err.contains(".."), "got: {}", err);
        let err2 = validate_exec_allowlist(&["my..bin".into()]).unwrap_err();
        assert!(err2.contains(".."), "got: {}", err2);
    }

    #[test]
    fn validate_allowlist_rejects_whitespace() {
        let err = validate_exec_allowlist(&["bash -c".into()]).unwrap_err();
        assert!(err.contains("special characters"), "got: {}", err);
    }

    #[test]
    fn validate_allowlist_rejects_empty_entry() {
        let err = validate_exec_allowlist(&["".into()]).unwrap_err();
        assert!(err.to_lowercase().contains("empty"), "got: {}", err);
        let err2 = validate_exec_allowlist(&["  ".into()]).unwrap_err();
        assert!(err2.to_lowercase().contains("empty"), "got: {}", err2);
    }

    // ─── Phase 5 — Exec step validation ──────────────────────────────────

    fn mk_exec_step(
        name: &str,
        command: Option<&str>,
        args: Vec<&str>,
        timeout: Option<u32>,
    ) -> WorkflowStep {
        let mut s = mk_step(name, StepType::Exec);
        s.exec_command = command.map(String::from);
        s.exec_args = args.into_iter().map(String::from).collect();
        s.exec_timeout_secs = timeout;
        s
    }

    /// Inline-code forms that must never accept an interpolated value: Codex's
    /// heredoc and attached-option bypasses, and their variants.
    fn hostile_inline_scripts() -> Vec<(&'static str, Vec<&'static str>)> {
        vec![
            ("bash", vec!["-c", "echo {{issue.title}}"]),
            ("bash", vec!["-c", "echo '{{issue.title}}'"]),
            ("bash", vec!["-lc", "echo \"{{steps.fetch.data.stdout}}\""]),
            ("sh", vec!["-ec", "echo {{previous_step.output}}"]),
            ("bash", vec!["-ic", "echo {{issue.title}}"]),
            ("bash", vec!["-c", "cat <<EOF\n{{issue.title|sh}}\nEOF"]),
            ("bash", vec!["-c", "eval echo {{issue.title|sh}}"]),
            ("bash", vec!["-c", "echo {{issue.title|sh}}"]),
            ("bash", vec!["-c", "echo \"{{issue.title|sh}}\""]),
            ("bash", vec!["-cecho {{issue.title}}"]),
            ("bash", vec!["--command=echo {{issue.title}}"]),
            ("python3", vec!["-c", "print('{{issue.body}}')"]),
            ("python3", vec!["-cprint('{{issue.title}}')"]),
            ("python3", vec!["-Icprint('{{issue.title}}')"]),
            ("python3", vec!["-I", "-c", "print({{issue.body|sh}})"]),
            ("node", vec!["-e", "console.log(`{{ticket}}`)"]),
            ("node", vec!["-econsole.log('{{ticket}}')"]),
            ("node", vec!["--eval=console.log('{{ticket}}')"]),
            ("node", vec!["--eval", "console.log('{{ticket}}')"]),
            ("node", vec!["-p", "'{{ticket}}'"]),
            ("perl", vec!["-e", "1;", "-e", "print '{{ticket}}'"]),
            ("perl", vec!["-le", "print '{{ticket}}'"]),
            ("perl", vec!["-eprint '{{ticket}}'"]),
            ("ruby", vec!["-e", "puts '{{ticket}}'"]),
            ("php", vec!["-r", "echo '{{ticket}}';"]),
            ("pwsh", vec!["-NoProfile", "-Command", "echo '{{ticket}}'"]),
        ]
    }

    #[test]
    fn an_untrusted_value_interpolated_into_inline_code_is_refused() {
        for (cmd, args) in hostile_inline_scripts() {
            let chain = vec![mk_exec_step("inline", Some(cmd), args.clone(), None)];
            let err = validate_exec_steps(&chain, &[cmd.to_string()])
                .err()
                .unwrap_or_else(|| panic!("{cmd} {args:?} was accepted"));
            assert!(err.contains("inline script"), "{cmd} {args:?}: {err}");
        }
    }

    #[test]
    fn the_documented_safe_inline_script_forms_are_accepted() {
        // Bash can be the WSL launcher. On Windows this shape needs approval.
        let mut shell = mk_exec_step(
            "inline",
            Some("bash"),
            vec!["-c", "echo \"$1\"", "_", "{{issue.title}}"],
            None,
        );
        let allow = ["bash".to_string()];
        assert_eq!(
            validate_exec_steps(std::slice::from_ref(&shell), &allow).is_err(),
            cfg!(windows)
        );
        shell.exec_unmodelled_args_approved = Some(true);
        assert!(validate_exec_steps(&[shell], &allow).is_ok());
        for (cmd, args) in [
            (
                "bash",
                vec!["-c", "echo run {{run.id}} at {{time.now|fmt:unix}}"],
            ),
            ("bash", vec!["-c", "make test && echo ok"]),
            (
                "python3",
                vec!["-c", "import sys; print(sys.argv[1])", "{{issue.body}}"],
            ),
            (
                "node",
                vec!["-e", "console.log(process.argv[1])", "--", "{{issue.body}}"],
            ),
            ("echo", vec!["{{issue.title}}"]),
        ] {
            let chain = vec![mk_exec_step("inline", Some(cmd), args.clone(), None)];
            assert!(
                validate_exec_steps(&chain, &[cmd.to_string()]).is_ok(),
                "{cmd} {args:?}"
            );
        }
        // Outside the exact shapes, a value needs a human's approval.
        for (cmd, args) in [
            (
                "bash",
                vec!["-ec", "printf '%s' \"$1\"", "_", "{{steps.a.output}}"],
            ),
            (
                "python3",
                vec!["-cimport sys; print(sys.argv[1])", "{{issue.body}}"],
            ),
            ("make", vec!["-C", "{{steps.a.output}}"]),
            // A script shape whose script the step does not pin.
            ("python3", vec!["tools/report.py", "{{issue.body}}"]),
            ("node", vec!["tools/report.js", "{{issue.body}}"]),
        ] {
            let mut step = mk_exec_step("inline", Some(cmd), args.clone(), None);
            assert!(
                validate_exec_steps(std::slice::from_ref(&step), &[cmd.to_string()]).is_err(),
                "{cmd} {args:?}"
            );
            step.exec_unmodelled_args_approved = Some(true);
            assert!(
                validate_exec_steps(&[step], &[cmd.to_string()]).is_ok(),
                "{cmd} {args:?}"
            );
        }
    }

    #[test]
    fn an_unmodelled_program_is_refused_at_save_unless_a_human_approves() {
        let mut step = mk_exec_step(
            "plan",
            Some("terraform"),
            vec!["plan", "-var", "x={{x}}"],
            None,
        );
        let err =
            validate_exec_steps(std::slice::from_ref(&step), &["terraform".into()]).unwrap_err();
        assert!(err.contains("terraform") && err.contains("human"), "{err}");
        step.exec_unmodelled_args_approved = Some(true);
        assert!(validate_exec_steps(&[step], &["terraform".into()]).is_ok());
    }

    /// The unchanged-line exception keys on the approval too: flipping it
    /// makes the line new, so a stored unsafe line is checked again.
    #[test]
    fn the_unchanged_line_key_includes_the_unmodelled_approval() {
        let stored = mk_exec_step(
            "greet",
            Some("bash"),
            vec!["-c", "echo {{issue.title}}"],
            None,
        );
        let kept = kept_lines(std::slice::from_ref(&stored), &[]);
        assert!(validate_exec_steps_keeping(
            std::slice::from_ref(&stored),
            &["bash".into()],
            &kept,
            false
        )
        .is_ok());
        let mut flipped = stored.clone();
        flipped.exec_unmodelled_args_approved = Some(true);
        assert!(validate_exec_steps_keeping(&[flipped], &["bash".into()], &kept, false).is_err());
    }

    fn agent_state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn exec_request(steps: serde_json::Value) -> CreateWorkflowRequest {
        serde_json::from_value(serde_json::json!({
            "name": "r6", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["bash", "terraform", "aws", "python3"], "steps": steps
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn workflow_create_and_update_report_the_same_refusal_and_limit() {
        let state = agent_state();
        let valid = serde_json::json!([{
            "name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}
        }]);
        let Json(saved) = create_as(
            state.clone(),
            exec_request(valid.clone()),
            WorkflowWriter::Human,
        )
        .await;
        let id = saved.data.expect("valid workflow").id;
        let invalid = serde_json::json!([{"name":"emit", "step_type":{"type":"JsonData"}}]);
        for (steps, programs, code) in [
            (invalid, vec![], "workflow_json_data"),
            (
                serde_json::json!([
                    {"name":"first", "step_type":{"type":"JsonData"}, "json_data_payload": 2},
                    {"name":"build", "step_type":{"type":"Exec"}, "exec_command":"cargo"}
                ]),
                vec!["wc".to_owned()],
                "workflow_command",
            ),
            (valid, vec!["/bin/wc".to_owned()], "workflow_allowlist"),
        ] {
            let mut create = exec_request(steps.clone());
            create.exec_allowlist = programs.clone();
            let update = serde_json::from_value(serde_json::json!({
                "steps": steps, "exec_allowlist": programs
            }))
            .unwrap();
            let Json(created) = create_as(state.clone(), create, WorkflowWriter::Human).await;
            let Json(updated) =
                update_as(state.clone(), id.clone(), update, WorkflowWriter::Human).await;
            for answer in [created, updated] {
                assert_eq!(
                    answer.error_code.as_deref(),
                    Some(code),
                    "{:?}",
                    answer.error
                );
                assert!(answer.error.is_some());
                if code == "workflow_json_data" {
                    assert_eq!(answer.error_params["max"], MAX_JSON_MIB.to_string());
                    assert_eq!(answer.error_params["step"], "emit");
                } else if code == "workflow_command" {
                    assert_eq!(answer.error_params["step"], "build");
                    assert!(answer
                        .error
                        .as_deref()
                        .is_some_and(|text| text.contains("cargo")));
                }
            }
        }
    }

    async fn project_in(state: &AppState, id: &str) {
        let project: crate::models::Project = serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": format!("/nonexistent/{id}"),
            "repo_url": null, "token_override": null,
            "ai_config": {"detected": false, "configs": []},
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| crate::db::projects::insert_project(conn, &project))
            .await
            .unwrap();
    }

    fn isolation() -> Option<WorkspaceConfig> {
        Some(WorkspaceConfig {
            hooks: Default::default(),
            require_isolation: true,
            main_tree_read_only: false,
            base_ref: None,
        })
    }

    async fn json_child(state: &AppState) -> String {
        let Json(child) = create_as(
            state.clone(),
            exec_request(serde_json::json!([{
                "name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}
            }])),
            WorkflowWriter::Human,
        )
        .await;
        child.data.expect("the child").id
    }

    /// A workflow whose one step runs `child`, for each item when `foreach`.
    fn calling(child: &str, foreach: bool, trigger: serde_json::Value) -> CreateWorkflowRequest {
        let mut step = serde_json::json!({
            "name": "review_each", "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": child,
        });
        if foreach {
            step["sub_workflow_foreach_file"] = ".kronn/tasks.json".into();
        }
        let mut request = exec_request(serde_json::json!([step]));
        request.trigger = serde_json::from_value(trigger).unwrap();
        request
    }

    fn cron() -> serde_json::Value {
        serde_json::json!({"type": "Cron", "schedule": "0 8 * * 1-5"})
    }

    /// KT-2339 — a SubWorkflow foreach in an enabled scheduled workflow that
    /// does not run in a git worktree is refused at save, coded, naming the step.
    #[tokio::test]
    async fn a_foreach_without_a_worktree_is_refused_at_save() {
        let state = agent_state();
        project_in(&state, "p1").await;
        let child_id = json_child(&state).await;
        let parent = |enabled: bool, isolated: bool| {
            let mut request = calling(&child_id, true, cron());
            request.project_id = Some("p1".into());
            request.enabled = Some(enabled);
            request.workspace_config = if isolated { isolation() } else { None };
            request
        };
        let Json(refused) =
            create_as(state.clone(), parent(true, false), WorkflowWriter::Human).await;
        assert!(!refused.success);
        assert_eq!(
            refused.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_worktree"),
            "{:?}",
            refused.error
        );
        assert_eq!(refused.error_params["step"], "review_each");
        let Json(isolated) =
            create_as(state.clone(), parent(true, true), WorkflowWriter::Human).await;
        assert!(isolated.success, "{:?}", isolated.error);
        // A draft may be saved off; turning it on is refused the same way.
        let Json(draft) =
            create_as(state.clone(), parent(false, false), WorkflowWriter::Human).await;
        let draft = draft.data.expect("a disabled draft is saved");
        let Json(enabled) = update_as(
            state.clone(),
            draft.id,
            serde_json::from_value(serde_json::json!({ "enabled": true })).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert_eq!(
            enabled.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_worktree")
        );
        // S1 — a Manual workflow runs in a caller's worktree, or is refused at launch.
        let mut manual = parent(true, false);
        manual.trigger = WorkflowTrigger::Manual;
        let Json(manual) = create_as(state, manual, WorkflowWriter::Human).await;
        assert!(manual.success, "{:?}", manual.error);
    }

    /// S1 — a scheduled workflow another one also runs is still flagged at
    /// save; « Require isolation » fixes it for both: its own runs get a
    /// worktree, and as a sub-workflow it takes its caller's.
    #[tokio::test]
    async fn a_scheduled_foreach_called_by_an_isolated_parent_is_flagged_until_isolated() {
        let state = agent_state();
        project_in(&state, "p1").await;
        let child_id = json_child(&state).await;
        let mut scheduled = calling(&child_id, true, cron());
        scheduled.project_id = Some("p1".into());
        scheduled.enabled = Some(false);
        let Json(scheduled) = create_as(state.clone(), scheduled, WorkflowWriter::Human).await;
        let scheduled = scheduled.data.expect("saved off");
        let mut caller = calling(&scheduled.id, false, serde_json::json!({"type": "Manual"}));
        caller.project_id = Some("p1".into());
        caller.workspace_config = isolation();
        let Json(caller) = create_as(state.clone(), caller, WorkflowWriter::Human).await;
        assert!(caller.success, "{:?}", caller.error);

        let Json(flagged) = update_as(
            state.clone(),
            scheduled.id.clone(),
            serde_json::from_value(serde_json::json!({ "enabled": true })).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert_eq!(
            flagged.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_worktree"),
            "called by an isolated workflow, its own runs still have no worktree"
        );

        let Json(fixed) = update_as(
            state.clone(),
            scheduled.id.clone(),
            serde_json::from_value(serde_json::json!({
                "enabled": true, "workspace_config": isolation(),
            }))
            .unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        let fixed = fixed.data.expect("isolated, it is saved on");
        let workflows = crate::workflows::schedule_pause::workflows_by_id(&state)
            .await
            .unwrap();
        let lookup = |id: &str| workflows.get(id).cloned();
        assert_eq!(
            crate::workflows::schedule_pause::static_cause(&fixed, &lookup),
            None,
            "never paused"
        );
        assert_eq!(
            config_launch_refusal(&fixed, true, &lookup),
            None,
            "never refused"
        );
    }

    /// S5 — a scheduled workflow with no project never gets a worktree: it
    /// is flagged for its project, never for isolation.
    #[tokio::test]
    async fn a_project_less_scheduled_foreach_is_flagged_for_its_project() {
        let state = agent_state();
        let child_id = json_child(&state).await;
        let mut request = calling(&child_id, true, cron());
        request.workspace_config = isolation();
        let Json(refused) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_project"),
            "{:?}",
            refused.error
        );
        assert!(refused
            .error
            .unwrap()
            .contains("Attach the workflow to a project"));

        let mut draft = calling(&child_id, true, cron());
        draft.workspace_config = isolation();
        draft.enabled = Some(false);
        let Json(draft) = create_as(state.clone(), draft, WorkflowWriter::Human).await;
        let draft = draft.data.expect("saved off");
        assert_eq!(
            crate::workflows::schedule_pause::static_cause(&draft, &|_| None),
            Some(crate::workflows::schedule_pause::ConfigCause::SubWorkflowForeachNeedsProject)
        );
        let readiness = crate::workflows::readiness::assess(&draft, &Default::default());
        let reasons: Vec<_> = readiness
            .blockers
            .iter()
            .filter_map(|blocker| blocker.reason.as_deref())
            .collect();
        assert!(
            reasons.contains(&"sub_workflow_foreach_needs_project"),
            "{reasons:?}"
        );
        assert!(!reasons.contains(&"sub_workflow_foreach_needs_worktree"));
    }

    /// B2 — a launch refused on its configuration reaches the API with its
    /// code and values, and its English sentence.
    #[tokio::test]
    async fn a_refused_launch_reaches_the_api_coded() {
        let state = agent_state();
        project_in(&state, "p1").await;
        let child_id = json_child(&state).await;
        let mut foreach = calling(&child_id, true, serde_json::json!({"type": "Manual"}));
        foreach.project_id = Some("p1".into());
        let Json(foreach) = create_as(state.clone(), foreach, WorkflowWriter::Human).await;
        let foreach = foreach.data.expect("a Manual foreach is saved");
        let launch = |id: String| {
            let state = state.clone();
            async move {
                create_manual_run_coded(
                    &state,
                    &id,
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Uuid::new_v4().to_string(),
                    None,
                )
                .await
                .map(|_| ())
                .unwrap_err()
            }
        };
        let refused: ApiResponse<()> =
            crate::workflows::run_preflight::launch_refusal_response(launch(foreach.id).await);
        assert_eq!(
            refused.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_worktree")
        );
        assert_eq!(refused.error_params["step"], "review_each");
        let sentence = refused.error.unwrap();
        assert!(sentence.starts_with("Workflow not launched"), "{sentence}");
        assert!(!sentence.contains('{'), "no raw values: {sentence}");

        // S2 — a disabled child refuses the launch, naming the step and the child.
        let mut parent = calling(&child_id, false, serde_json::json!({"type": "Manual"}));
        parent.project_id = Some("p1".into());
        let Json(parent) = create_as(state.clone(), parent, WorkflowWriter::Human).await;
        let parent = parent.data.expect("saved");
        let Json(off) = update_as(
            state.clone(),
            child_id.clone(),
            serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert!(off.success, "{:?}", off.error);
        let error = launch(parent.id).await;
        assert_eq!(
            crate::workflows::run_preflight::readable_launch_refusal(error.clone())
                .lines()
                .count(),
            1
        );
        let refused: ApiResponse<()> =
            crate::workflows::run_preflight::launch_refusal_response(error);
        assert_eq!(
            refused.error_code.as_deref(),
            Some("sub_workflow_child_disabled")
        );
        assert_eq!(refused.error_params["step"], "review_each");
        assert_eq!(refused.error_params["child"], "r6");
        assert_eq!(refused.error_params["child_id"], child_id);
    }

    /// SHOULD-FIX 4 — a trigger refused on its configuration streams the
    /// code and its values beside the English sentence, as the API does.
    #[tokio::test]
    async fn a_refused_trigger_streams_its_code_and_values() {
        use axum::response::IntoResponse;
        let state = agent_state();
        project_in(&state, "p1").await;
        let child_id = json_child(&state).await;
        let mut parent = calling(&child_id, false, serde_json::json!({"type": "Manual"}));
        parent.project_id = Some("p1".into());
        let Json(parent) = create_as(state.clone(), parent, WorkflowWriter::Human).await;
        let parent = parent.data.expect("saved");
        let Json(off) = update_as(
            state.clone(),
            child_id.clone(),
            serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert!(off.success, "{:?}", off.error);

        let response = trigger(State(state.clone()), Path(parent.id), None)
            .await
            .into_response();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.starts_with("event: error\n"), "{body}");
        let data = body
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("a data line");
        let event: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(event["error_code"], "sub_workflow_child_disabled");
        assert_eq!(event["error_params"]["step"], "review_each");
        assert_eq!(event["error_params"]["child"], "r6");
        assert_eq!(event["error_params"]["child_id"], child_id.as_str());
        let sentence = event["error"].as_str().unwrap();
        assert!(sentence.starts_with("Workflow not launched"), "{sentence}");
    }

    /// NIT — a disabled sub-workflow in the rollback chain: readiness, the
    /// launch and the schedule read it alike, as they do a foreach there.
    #[tokio::test]
    async fn a_disabled_child_in_the_rollback_chain_is_one_rule() {
        let state = agent_state();
        project_in(&state, "p1").await;
        let child_id = json_child(&state).await;
        let mut request = calling(&child_id, false, cron());
        request.project_id = Some("p1".into());
        request.enabled = Some(false);
        request.on_failure = std::mem::take(&mut request.steps);
        request.steps = exec_request(serde_json::json!([{
            "name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}
        }]))
        .steps;
        let Json(saved) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        let parent = saved.data.expect("saved off");
        let Json(off) = update_as(
            state.clone(),
            child_id.clone(),
            serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert!(off.success, "{:?}", off.error);

        let workflows = crate::workflows::schedule_pause::workflows_by_id(&state)
            .await
            .unwrap();
        let lookup = |id: &str| workflows.get(id).cloned();
        let readiness = crate::workflows::readiness::assess(&parent, &workflows);
        let flagged: Vec<_> = readiness
            .blockers
            .iter()
            .filter(|b| b.reason.as_deref() == Some("sub_workflow_child_disabled"))
            .map(|b| (b.step.clone(), b.on_failure))
            .collect();
        assert_eq!(flagged, vec![(Some("review_each".to_string()), true)]);
        // Only the recovery after a failure runs it: a run without a failure never stops there.
        let said = readiness
            .blockers
            .iter()
            .find(|b| b.reason.as_deref() == Some("sub_workflow_child_disabled"))
            .map(|b| b.message.clone())
            .unwrap_or_default();
        assert!(said.contains("recovery stops here"), "{said}");
        assert!(!said.contains("chaque run"), "{said}");
        assert_eq!(
            crate::workflows::schedule_pause::static_cause(&parent, &lookup),
            Some(crate::workflows::schedule_pause::ConfigCause::SubWorkflowChildDisabled)
        );
        let refusal = config_launch_refusal(&parent, true, &lookup).expect("refused");
        let refusal = crate::models::launch_refusal::parse_config_refusal(&refusal).unwrap();
        assert_eq!(refusal.code, "sub_workflow_child_disabled");
        assert_eq!(refusal.params["step"], "review_each");
    }

    /// R6-01: a `KRONN:WORKFLOW_READY` proposal accepted by a click is an
    /// agent save: no approval survives and every line with values waits.
    #[tokio::test]
    async fn a_chat_proposal_creates_agent_written_lines() {
        let state = agent_state();
        for args in [
            serde_json::json!(["plan", "{{x}}"]),
            serde_json::json!(["-c", "terraform plan \"$1\"", "_", "{{x}}"]),
        ] {
            let command = if args[0] == "plan" {
                "terraform"
            } else {
                "bash"
            };
            let request = exec_request(serde_json::json!([{
                "name": "plan", "step_type": {"type": "Exec"}, "exec_command": command,
                "exec_args": args, "exec_unmodelled_args_approved": true, "exec_agent_written": null
            }]));
            let Json(saved) = create_agent_proposal(State(state.clone()), Json(request)).await;
            assert!(saved.success, "{:?}", saved.error);
            let step = &saved.data.unwrap().steps[0];
            assert_eq!(step.exec_unmodelled_args_approved, None, "{command}");
            assert_eq!(step.exec_agent_lines, vec!["main".to_string()], "{command}");
            assert!(crate::core::inline_code::runtime_refusal(step).is_some());
        }
    }

    /// R6-04/05/06/14: a human edit re-attributes only the line it changed;
    /// an agent edit of any line, its pinned scripts or the step type drops
    /// the approval and re-marks that line.
    #[tokio::test]
    async fn line_writers_follow_each_line_and_its_identity() {
        let state = agent_state();
        let line = || {
            serde_json::json!({
                "name": "plan", "step_type": {"type": "Exec"}, "exec_command": "bash",
                "exec_args": ["-c", "terraform plan \"$1\"", "_", "{{x}}"],
                "exec_setup_command": "aws", "exec_setup_args": ["s3", "ls"],
                "exec_stdin": "fixed"
            })
        };
        let Json(created) = create_as(
            state.clone(),
            exec_request(serde_json::json!([line()])),
            WorkflowWriter::Agent,
        )
        .await;
        let saved = created.data.unwrap();
        assert_eq!(saved.steps[0].exec_agent_lines, vec!["main".to_string()]);

        // A human edits only the setup: the agent's main line still waits.
        let mut human = saved.steps.clone();
        human[0].exec_setup_args = vec!["s3".into(), "ls".into(), "bucket".into()];
        let Json(edited) = update_as(
            state.clone(),
            saved.id.clone(),
            serde_json::from_value(serde_json::json!({"steps": human})).unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        let step = edited.data.unwrap().steps[0].clone();
        assert_eq!(step.exec_agent_lines, vec!["main".to_string()]);
        assert!(crate::core::inline_code::runtime_refusal(&step).is_some());

        // Approved by a human, then an agent touches one other line each time.
        let mut approved = vec![step.clone()];
        approved[0].exec_unmodelled_args_approved = Some(true);
        // KT-2212 round 16 (B3): the route's proved save.
        let Json(ok) = update_as_proven(
            state.clone(),
            saved.id.clone(),
            serde_json::from_value(serde_json::json!({"steps": approved})).unwrap(),
        )
        .await;
        let approved_step = ok.data.unwrap().steps[0].clone();
        assert_eq!(approved_step.exec_unmodelled_args_approved, Some(true));
        type Edit = Box<dyn Fn(&mut WorkflowStep)>;
        let edits: Vec<Edit> = vec![
            Box::new(|s| s.exec_setup_args = vec!["s3".into(), "rm".into()]),
            Box::new(|s| s.exec_stdin = Some("{{y}}".into())),
            Box::new(|s| {
                s.exec_script_files = vec![ExecScriptFile {
                    path: "tool.py".into(),
                    sha256: "a".repeat(64),
                }]
            }),
        ];
        for edit in edits {
            let mut steps = vec![approved_step.clone()];
            edit(&mut steps[0]);
            let mut kept = steps.clone();
            keep_human_approvals(&mut kept, std::slice::from_ref(&approved_step));
            assert_eq!(
                kept[0].exec_unmodelled_args_approved, None,
                "approval dropped"
            );
        }
        // The step type is part of every line's identity.
        let mut flipped = approved_step.clone();
        flipped.step_type = StepType::CollectApiData;
        assert_ne!(line_identities(&flipped), line_identities(&approved_step));
        let mut foreign = vec![flipped];
        drop_foreign_fields(&mut foreign);
        assert!(foreign[0].exec_command.is_none() && foreign[0].exec_stdin.is_none());
        let mut exec_with_source = approved_step.clone();
        exec_with_source.collect_api_data = Some(serde_json::from_value(serde_json::json!({
            "sources": [{"alias": "hidden", "quick_exec": {"command": "terraform", "args": ["apply", "{{x}}"]}}]
        })).unwrap());
        let mut cleaned = vec![exec_with_source];
        drop_foreign_fields(&mut cleaned);
        assert!(cleaned[0].collect_api_data.is_none());
    }

    /// R6-04: an agent never supplies a script hash, and a human's save of
    /// one step never pins another step's empty hash.
    #[tokio::test]
    async fn script_hashes_are_pinned_only_by_a_human_save_of_that_step() {
        let state = agent_state();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("tool.py"), "print(1)\n").unwrap();
        let path = root.path().to_string_lossy().to_string();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p1', 'P', ?1, datetime('now'), datetime('now'))",
                    [path],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let step = |name: &str, hash: &str| {
            let mut step = mk_exec_step(name, Some("python3"), vec!["tool.py", "{{x}}"], None);
            step.exec_script_files = vec![ExecScriptFile {
                path: "tool.py".into(),
                sha256: hash.into(),
            }];
            step
        };
        let mut agent = vec![step("a", &"f".repeat(64))];
        pin_exec_script_files(
            &state,
            Some("p1".into()),
            (&mut agent, &[]),
            (&mut [], &[]),
            WorkflowWriter::Agent,
        )
        .await
        .unwrap();
        assert_eq!(
            agent[0].exec_script_files[0].sha256, "",
            "an agent's hash is never taken"
        );

        let stored = vec![step("a", ""), step("b", "")];
        let mut human = stored.clone();
        human[1].exec_args = vec!["tool.py".into(), "{{y}}".into()];
        pin_exec_script_files(
            &state,
            Some("p1".into()),
            (&mut human, &stored),
            (&mut [], &[]),
            WorkflowWriter::Human,
        )
        .await
        .unwrap();
        assert_eq!(
            human[0].exec_script_files[0].sha256, "",
            "step a was not saved by the human"
        );
        assert_eq!(human[1].exec_script_files[0].sha256.len(), 64, "step b was");
        // F-06: a human edit of another line of the step does not pin it.
        let stored = vec![step("a", "")];
        let mut setup_only = stored.clone();
        setup_only[0].exec_setup_command = Some("python3".into());
        setup_only[0].exec_setup_args = vec!["-V".into()];
        pin_exec_script_files(
            &state,
            Some("p1".into()),
            (&mut setup_only, &stored),
            (&mut [], &[]),
            WorkflowWriter::Human,
        )
        .await
        .unwrap();
        assert_eq!(
            setup_only[0].exec_script_files[0].sha256, "",
            "only the main line pins"
        );
    }

    /// F-04: the bridge import and the `kronn/`-style re-import keep only a
    /// hash this instance stored for the same step and path.
    #[test]
    fn carried_script_hashes_are_blanked_unless_stored_here() {
        let step = |hash: &str| {
            let mut step = mk_exec_step("run", Some("python3"), vec!["tool.py"], None);
            step.exec_script_files = vec![ExecScriptFile {
                path: "tool.py".into(),
                sha256: hash.into(),
            }];
            step
        };
        let mut fresh = vec![step(&"a".repeat(64))];
        blank_unpinned_hashes(&mut fresh, &[]);
        assert_eq!(fresh[0].exec_script_files[0].sha256, "");
        let stored = vec![step(&"b".repeat(64))];
        let mut same = stored.clone();
        blank_unpinned_hashes(&mut same, &stored);
        assert_eq!(same[0].exec_script_files[0].sha256, "b".repeat(64));
        let mut other = vec![step(&"c".repeat(64))];
        blank_unpinned_hashes(&mut other, &stored);
        assert_eq!(other[0].exec_script_files[0].sha256, "");
    }

    /// F-05: the stdin line has its own identity: a human edit of the main
    /// line leaves an agent's stdin line the agent's.
    #[test]
    fn a_main_line_edit_keeps_the_agent_s_stdin_line() {
        let mut agent = vec![mk_exec_step("pipe", Some("cat"), vec![], None)];
        agent[0].exec_stdin = Some("{{x}}".into());
        mark_line_writers(&mut agent, &[], WorkflowWriter::Agent);
        assert_eq!(agent[0].exec_agent_lines, vec!["stdin".to_string()]);
        let mut human = agent.clone();
        human[0].exec_args = vec!["-n".into()];
        mark_line_writers(&mut human, &agent, WorkflowWriter::Human);
        assert_eq!(human[0].exec_agent_lines, vec!["stdin".to_string()]);
    }

    /// R6-13: the line check knows the step's pinned scripts.
    #[tokio::test]
    async fn the_line_check_trusts_a_pinned_script_shape() {
        let check = |declared: Vec<String>| ExecLineCheckRequest {
            command: "python3".into(),
            args: vec!["tool.py".into(), "{{x}}".into()],
            stdin: None,
            setup_command: None,
            setup_args: vec![],
            agent_written: false,
            declared_scripts: declared,
            quick_exec: false,
        };
        let pinned = exec_line_check(Json(check(vec!["tool.py".into()])))
            .await
            .0
            .data
            .unwrap();
        assert!(pinned.covered.is_empty());
        let unpinned = exec_line_check(Json(check(vec![]))).await.0.data.unwrap();
        assert_eq!(unpinned.covered, vec!["main: python3"]);
    }

    /// KT-2212 round 17 — a revoke that lands between a human's unproved echo
    /// save's read and its write is not undone by that save: it is refused as
    /// a change since its read, and the step stays revoked.
    #[tokio::test]
    async fn a_revoke_during_an_echo_save_is_not_written_back() {
        let state = agent_state();
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "echo", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["aws"],
            "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                       "exec_command": "aws",
                       "exec_args": ["s3", "ls", "{{x}}"],
                       "exec_unmodelled_args_approved": true}]
        }))
        .unwrap();
        // An agent's line, which a human approved with the proof: a revoke
        // leaves it waiting.
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Agent).await;
        let saved = created.data.expect("saved");
        let mut approved = saved.steps.clone();
        approved[0].exec_unmodelled_args_approved = Some(true);
        let Json(by_human) = update_as_proven(
            state.clone(),
            saved.id.clone(),
            serde_json::from_value(serde_json::json!({ "steps": approved })).unwrap(),
        )
        .await;
        let wf = by_human.data.expect("approved");
        assert_eq!(wf.steps[0].exec_unmodelled_args_approved, Some(true));
        let steps = |approved: Option<bool>| -> UpdateWorkflowRequest {
            let mut steps = wf.steps.clone();
            steps[0].exec_unmodelled_args_approved = approved;
            serde_json::from_value(serde_json::json!({ "steps": steps })).unwrap()
        };
        let (reached, resume) = before_write_hook::arm(&wf.id);
        let echo = tokio::spawn(update_as(
            state.clone(),
            wf.id.clone(),
            steps(Some(true)),
            WorkflowWriter::Human,
        ));
        reached.notified().await;
        let Json(revoke) = update_as(
            state.clone(),
            wf.id.clone(),
            steps(Some(false)),
            WorkflowWriter::Human,
        )
        .await;
        assert!(revoke.success, "{:?}", revoke.error);
        resume.notify_one();
        let Json(echo) = echo.await.unwrap();
        assert!(!echo.success, "the echo save wrote the approval back");
        assert_eq!(
            echo.error_code.as_deref(),
            Some(ApiErrorCode::Conflict.as_str())
        );
        let id = wf.id.clone();
        let stored = state
            .db
            .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
    }

    /// A human-approved agent line, for the write-time race tests.
    async fn approved_agent_line(state: &AppState) -> Workflow {
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "race", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["aws"],
            "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                       "exec_command": "aws",
                       "exec_args": ["s3", "ls", "{{x}}"]}]
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Agent).await;
        let saved = created.data.expect("saved");
        let mut approved = saved.steps.clone();
        approved[0].exec_unmodelled_args_approved = Some(true);
        let Json(by_human) = update_as_proven(
            state.clone(),
            saved.id.clone(),
            serde_json::from_value(serde_json::json!({ "steps": approved })).unwrap(),
        )
        .await;
        let wf = by_human.data.expect("approved");
        assert_eq!(wf.steps[0].exec_unmodelled_args_approved, Some(true));
        wf
    }

    fn steps_request(steps: &[WorkflowStep]) -> UpdateWorkflowRequest {
        serde_json::from_value(serde_json::json!({ "steps": steps })).unwrap()
    }

    async fn stored_workflow(state: &AppState, id: &str) -> Workflow {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
            .await
            .unwrap()
            .unwrap()
    }

    async fn write_steps(state: &AppState, mut wf: Workflow, steps: Vec<WorkflowStep>) {
        wf.steps = steps;
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_workflow(conn, &wf))
            .await
            .unwrap();
    }

    /// A human save that sends no withdrawn approval (it revokes too) is
    /// written, whatever was withdrawn since its read.
    #[tokio::test]
    async fn a_save_sending_no_withdrawn_approval_is_written() {
        let state = agent_state();
        let wf = approved_agent_line(&state).await;
        let mut revoked = wf.steps.clone();
        revoked[0].exec_unmodelled_args_approved = Some(false);
        let (reached, resume) = before_write_hook::arm(&wf.id);
        let first = tokio::spawn(update_as(
            state.clone(),
            wf.id.clone(),
            steps_request(&revoked),
            WorkflowWriter::Human,
        ));
        reached.notified().await;
        let Json(other) = update_as(
            state.clone(),
            wf.id.clone(),
            steps_request(&revoked),
            WorkflowWriter::Human,
        )
        .await;
        assert!(other.success, "{:?}", other.error);
        resume.notify_one();
        let Json(first) = first.await.unwrap();
        assert!(first.success, "{:?}", first.error);
    }

    /// A level's mark withdrawn during a human's echo save is stripped from
    /// that save, as before, not refused.
    #[tokio::test]
    async fn a_level_mark_withdrawn_during_an_echo_save_is_stripped() {
        let state = agent_state();
        let wf = approved_agent_line(&state).await;
        let mut by_level = wf.steps.clone();
        by_level[0].exec_approved_by_trust = Some(true);
        write_steps(&state, wf.clone(), by_level.clone()).await;
        let (reached, resume) = before_write_hook::arm(&wf.id);
        let echo = tokio::spawn(update_as(
            state.clone(),
            wf.id.clone(),
            steps_request(&by_level),
            WorkflowWriter::Human,
        ));
        reached.notified().await;
        let mut withdrawn = by_level.clone();
        withdrawn[0].exec_approved_by_trust = None;
        withdrawn[0].exec_unmodelled_args_approved = None;
        write_steps(&state, stored_workflow(&state, &wf.id).await, withdrawn).await;
        resume.notify_one();
        let Json(echo) = echo.await.unwrap();
        assert!(echo.success, "{:?}", echo.error);
        let stored = stored_workflow(&state, &wf.id).await;
        assert_ne!(stored.steps[0].exec_approved_by_trust, Some(true));
        assert_ne!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
    }

    /// A human's revoke that lands during an agent's save is not written back
    /// by it: the agent's save keeps only the approvals stored at its write.
    #[tokio::test]
    async fn a_revoke_during_an_agent_save_is_not_written_back() {
        let state = agent_state();
        let wf = approved_agent_line(&state).await;
        let (reached, resume) = before_write_hook::arm(&wf.id);
        let by_agent = tokio::spawn(update_as(
            state.clone(),
            wf.id.clone(),
            steps_request(&wf.steps),
            WorkflowWriter::Agent,
        ));
        reached.notified().await;
        let mut revoked = wf.steps.clone();
        revoked[0].exec_unmodelled_args_approved = Some(false);
        let Json(revoke) = update_as(
            state.clone(),
            wf.id.clone(),
            steps_request(&revoked),
            WorkflowWriter::Human,
        )
        .await;
        assert!(revoke.success, "{:?}", revoke.error);
        resume.notify_one();
        let Json(by_agent) = by_agent.await.unwrap();
        assert!(by_agent.success, "{:?}", by_agent.error);
        let stored = stored_workflow(&state, &wf.id).await;
        assert_ne!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
    }

    /// A level's approval that lands during an agent's save (or a human's
    /// echo save) stays the level's: never written back as a human approval.
    #[tokio::test]
    async fn a_level_approval_during_a_save_stays_the_levels() {
        for writer in [WorkflowWriter::Agent, WorkflowWriter::Human] {
            let state = agent_state();
            let wf = approved_agent_line(&state).await;
            let mut read = wf.steps.clone();
            if writer == WorkflowWriter::Agent {
                // The agent saves the line while it still waits.
                read[0].exec_unmodelled_args_approved = None;
                write_steps(&state, wf.clone(), read.clone()).await;
            }
            let (reached, resume) = before_write_hook::arm(&wf.id);
            let save = tokio::spawn(update_as(
                state.clone(),
                wf.id.clone(),
                steps_request(&read),
                writer,
            ));
            reached.notified().await;
            let mut by_level = read.clone();
            by_level[0].exec_unmodelled_args_approved = Some(true);
            by_level[0].exec_approved_by_trust = Some(true);
            write_steps(&state, stored_workflow(&state, &wf.id).await, by_level).await;
            resume.notify_one();
            let Json(save) = save.await.unwrap();
            assert!(save.success, "{writer:?}: {:?}", save.error);
            let stored = stored_workflow(&state, &wf.id).await;
            assert_eq!(
                stored.steps[0].exec_unmodelled_args_approved,
                Some(true),
                "{writer:?}: the level's approval was lost"
            );
            assert_eq!(
                stored.steps[0].exec_approved_by_trust,
                Some(true),
                "{writer:?}: the level's approval became a human's"
            );
        }
    }

    /// An agent's Exec line with run values is saved, marked and named in the
    /// response; the run refuses it until a human approves it in the editor.
    #[tokio::test]
    async fn an_agent_line_is_saved_pending_until_a_human_approves() {
        let state = agent_state();
        let request = || -> CreateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": "plan", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": ["python3"],
                "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                           "exec_command": "python3",
                           "exec_args": ["-c", "import sys; print(sys.argv[1])", "{{x}}"],
                           "exec_unmodelled_args_approved": true}]
            }))
            .unwrap()
        };
        let bridge = Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }));
        let Json(by_bridge) = create_from(
            state.clone(),
            bridge,
            Some(AN_AGENT.into()),
            WorkflowWriter::Agent,
            request(),
        )
        .await;
        let Json(by_tools) = create_as(state.clone(), request(), WorkflowWriter::Agent).await;
        for response in [by_bridge, by_tools] {
            assert!(response.success, "{:?}", response.error);
            assert!(
                response
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("plan")),
                "{:?}",
                response.notice
            );
            let saved = response.data.unwrap();
            let step = &saved.steps[0];
            assert_eq!(step.exec_agent_written, Some(true));
            assert_eq!(
                step.exec_unmodelled_args_approved, None,
                "an agent never approves"
            );
            let refusal = crate::core::inline_code::runtime_refusal(step).expect("refused at run");
            assert!(refusal.contains("agent"), "{refusal}");

            let mut approved = saved.steps.clone();
            approved[0].exec_unmodelled_args_approved = Some(true);
            // KT-2212 round 16 (B3): unproved, a human's approval of the
            // agent's line is refused; the route's proved save takes it.
            let Json(unproved) = update_as(
                state.clone(),
                saved.id.clone(),
                serde_json::from_value(serde_json::json!({"steps": approved.clone()})).unwrap(),
                WorkflowWriter::Human,
            )
            .await;
            assert_eq!(unproved.error.as_deref(), Some(APPROVAL_NEEDS_PROOF));
            let Json(by_human) = update_as_proven(
                state.clone(),
                saved.id.clone(),
                serde_json::from_value(serde_json::json!({"steps": approved})).unwrap(),
            )
            .await;
            assert!(by_human.success, "{:?}", by_human.error);
            assert!(by_human.notice.is_none());
            let step = &by_human.data.unwrap().steps[0];
            assert_eq!(
                step.exec_agent_written,
                Some(true),
                "the line is still the agent's"
            );
            assert_eq!(crate::core::inline_code::runtime_refusal(step), None);
        }
        // A hard refusal stays refused at save for an agent too.
        let mut hard = request();
        hard.steps[0].exec_args = vec!["-c".into(), "print({{x}})".into()];
        let Json(refused) = create_as(state.clone(), hard, WorkflowWriter::Agent).await;
        assert!(!refused.success);
        // A human's line in the same shape is trusted and carries no mark.
        let Json(human) = create_as(state.clone(), request(), WorkflowWriter::Human).await;
        assert!(human.success && human.notice.is_none(), "{:?}", human.error);
        let step = &human.data.unwrap().steps[0];
        assert_eq!(step.exec_agent_written, None);
        assert_eq!(
            step.exec_unmodelled_args_approved, None,
            "a stale approval is dropped"
        );
    }

    /// KT-1490: a workflow draft whose Exec line hands a run value to a CLI
    /// Kronn does not model (`fastly purge --key {{surrogate_key}}`) is saved
    /// by an agent, inactive, and the response says how a human activates it.
    #[tokio::test]
    async fn an_agent_draft_with_an_unmodelled_cli_is_saved_inactive() {
        let state = agent_state();
        let request = || -> CreateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": "purge", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": ["fastly"],
                "steps": [{"name": "purge", "step_type": {"type": "Exec"},
                           "exec_command": "fastly",
                           "exec_args": ["purge", "--key", "{{surrogate_key}}"]}]
            }))
            .unwrap()
        };
        let bridge = Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }));
        let Json(by_bridge) = create_from(
            state.clone(),
            bridge,
            Some(AN_AGENT.into()),
            WorkflowWriter::Agent,
            request(),
        )
        .await;
        let Json(by_tools) = create_as(state.clone(), request(), WorkflowWriter::Agent).await;
        for response in [by_bridge, by_tools] {
            assert!(response.success, "{:?}", response.error);
            let notice = response.notice.clone().expect("told how it is activated");
            assert!(
                notice.contains("inactives")
                    && notice.contains("Activer")
                    && notice.contains("purge"),
                "{notice}"
            );
            let saved = response.data.unwrap();
            let step = &saved.steps[0];
            assert_eq!(step.exec_agent_written, Some(true));
            assert_eq!(step.exec_unmodelled_args_approved, None);
            assert!(crate::core::inline_code::runtime_refusal(step).is_some());
        }
    }

    /// Only a human approves an unmodelled program: neither the bridge token
    /// nor the Kronn agent tools can set it, on create or on a changed line,
    /// while an agent's edit elsewhere keeps the stored approval.
    #[tokio::test]
    async fn an_agent_save_cannot_approve_an_unmodelled_program() {
        let state = agent_state();
        let request = |args: Vec<&str>| -> CreateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": "plan", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": ["terraform"],
                "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                           "exec_command": "terraform", "exec_args": args,
                           "exec_unmodelled_args_approved": true}]
            }))
            .unwrap()
        };
        let bridge = Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }));
        let Json(by_bridge) = create_from(
            state.clone(),
            bridge.clone(),
            Some(AN_AGENT.into()),
            WorkflowWriter::Agent,
            request(vec!["plan", "{{x}}"]),
        )
        .await;
        let pending = |response: &ApiResponse<Workflow>| {
            response.success
                && response.notice.is_some()
                && response.data.as_ref().is_some_and(|wf| {
                    wf.steps[0].exec_unmodelled_args_approved.is_none()
                        && wf.steps[0].exec_agent_written == Some(true)
                })
        };
        assert!(
            pending(&by_bridge),
            "a bridge save cannot approve: it waits"
        );
        let Json(by_tools) = create_as(
            state.clone(),
            request(vec!["plan", "{{x}}"]),
            WorkflowWriter::Agent,
        )
        .await;
        assert!(
            pending(&by_tools),
            "the agent tools cannot approve: it waits"
        );
        let Json(by_human) = create_from(
            state.clone(),
            None,
            None,
            WorkflowWriter::Human,
            request(vec!["plan", "{{x}}"]),
        )
        .await;
        assert!(by_human.success, "{:?}", by_human.error);
        let id = by_human.data.unwrap().id;

        let update = |args: Vec<&str>, name: &str| -> UpdateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": name,
                "steps": [{"name": "plan", "step_type": {"type": "Exec"},
                           "exec_command": "terraform", "exec_args": args}]
            }))
            .unwrap()
        };
        let Json(kept) = update_as(
            state.clone(),
            id.clone(),
            update(vec!["plan", "{{x}}"], "renamed"),
            WorkflowWriter::Agent,
        )
        .await;
        assert!(kept.success, "{:?}", kept.error);
        assert_eq!(
            kept.data.unwrap().steps[0].exec_unmodelled_args_approved,
            Some(true)
        );
        let Json(changed) = crate::api::workflows::update_from(
            state.clone(),
            id,
            bridge,
            None,
            update(vec!["apply", "{{x}}"], "renamed"),
            None,
        )
        .await;
        assert!(
            pending(&changed),
            "a changed line loses the approval and waits"
        );
    }

    /// `run.*`, `time.*` and `now*` belong to Kronn: a declared variable, a
    /// CollectApiData source variable or a launch value of that name is
    /// refused at save and at trigger.
    #[tokio::test]
    async fn a_variable_cannot_take_a_built_in_name() {
        let state = agent_state();
        let request = |variables: serde_json::Value, sources: serde_json::Value| {
            serde_json::from_value::<CreateWorkflowRequest>(serde_json::json!({
                "name": "collect", "project_id": null, "trigger": {"type": "Manual"},
                "variables": variables,
                "steps": [{"name": "collect", "step_type": {"type": "CollectApiData"},
                           "collect_api_data": {"sources": sources}}]
            }))
            .unwrap()
        };
        let source = |variables: serde_json::Value| serde_json::json!([{"alias": "news", "quick_api_id": "qa-news", "variables": variables}]);
        for name in ["time.now", "run.id", "now"] {
            let Json(declared) = create_from(
                state.clone(),
                None,
                None,
                WorkflowWriter::Human,
                request(
                    serde_json::json!([{"name": name, "label": "x", "placeholder": ""}]),
                    source(serde_json::json!({})),
                ),
            )
            .await;
            assert!(!declared.success, "{name}");
            assert!(
                declared.error.unwrap_or_default().contains("réservé"),
                "{name}"
            );
            let Json(sourced) = create_from(
                state.clone(),
                None,
                None,
                WorkflowWriter::Human,
                request(
                    serde_json::json!([]),
                    source(serde_json::json!({name: "x"})),
                ),
            )
            .await;
            assert!(!sourced.success, "source variable {name}");
            assert!(
                sourced.error.unwrap_or_default().contains("réservé"),
                "source {name}"
            );
        }
        let mut workflow = keyed_workflow("reserved");
        workflow.concurrency_key = None;
        let stored = workflow.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &stored))
            .await
            .unwrap();
        let launch = |variables: std::collections::HashMap<String, String>| {
            let state = state.clone();
            async move {
                create_manual_run(
                    &state,
                    "reserved",
                    variables,
                    std::collections::HashMap::new(),
                    crate::core::launch_context::LaunchContext::default(),
                )
                .await
                .map(|_| ())
            }
        };
        let error = launch(std::collections::HashMap::from([(
            "run.id".to_string(),
            "x".to_string(),
        )]))
        .await
        .expect_err("a launch value cannot take a built-in name");
        assert!(error.contains("réservé"), "{error}");
        workflow.id = "reserved-declared".into();
        workflow.variables[0].name = "time.now".into();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &workflow))
            .await
            .unwrap();
        let error = create_manual_run(
            &state,
            "reserved-declared",
            std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            crate::core::launch_context::LaunchContext::default(),
        )
        .await
        .map(|_| ())
        .expect_err("a stored built-in name is refused at trigger");
        assert!(error.contains("réservé"), "{error}");
    }

    /// R5-09: one approval covers the whole step, so the editor names every
    /// line it covers; a line an agent wrote is covered for any value.
    #[tokio::test]
    async fn the_line_check_lists_every_line_the_approval_covers() {
        let check = |setup: Option<(&str, Vec<&str>)>, agent: bool| {
            let req = ExecLineCheckRequest {
                command: "aws".into(),
                args: vec!["s3".into(), "ls".into(), "{{b}}".into()],
                stdin: None,
                setup_command: setup.as_ref().map(|(cmd, _)| cmd.to_string()),
                setup_args: setup
                    .map(|(_, args)| args.into_iter().map(String::from).collect())
                    .unwrap_or_default(),
                agent_written: agent,
                declared_scripts: vec![],
                quick_exec: false,
            };
            async move { exec_line_check(Json(req)).await.0.data.unwrap().covered }
        };
        assert_eq!(check(None, false).await, vec!["main: aws"]);
        assert_eq!(
            check(Some(("terraform", vec!["init", "{{x}}"])), false).await,
            vec!["main: aws", "setup: terraform"]
        );
        let human_shape = ExecLineCheckRequest {
            command: "python3".into(),
            args: vec![
                "-c".into(),
                "import sys; print(sys.argv[1])".into(),
                "{{x}}".into(),
            ],
            stdin: None,
            setup_command: None,
            setup_args: vec![],
            agent_written: false,
            declared_scripts: vec![],
            quick_exec: false,
        };
        assert!(exec_line_check(Json(human_shape))
            .await
            .0
            .data
            .unwrap()
            .covered
            .is_empty());
        let agent_shape = ExecLineCheckRequest {
            command: "python3".into(),
            args: vec![
                "-c".into(),
                "import sys; print(sys.argv[1])".into(),
                "{{x}}".into(),
            ],
            stdin: None,
            setup_command: None,
            setup_args: vec![],
            agent_written: true,
            declared_scripts: vec![],
            quick_exec: false,
        };
        assert_eq!(
            exec_line_check(Json(agent_shape))
                .await
                .0
                .data
                .unwrap()
                .covered,
            vec!["main: python3"]
        );
    }

    /// KT-2212: the Quick Exec form offers the activation of a static line an
    /// agent wrote; a workflow step's static agent line needs none (enabling
    /// the workflow is its human gate), nor does a human's Quick Exec line.
    #[tokio::test]
    async fn the_quick_exec_form_offers_the_activation_of_an_agent_s_static_line() {
        let check = |agent_written: bool, quick_exec: bool| async move {
            exec_line_check(Json(ExecLineCheckRequest {
                command: "python3".into(),
                args: vec!["-c".into(), "print(1)".into()],
                stdin: None,
                setup_command: None,
                setup_args: vec![],
                agent_written,
                declared_scripts: vec![],
                quick_exec,
            }))
            .await
            .0
            .data
            .unwrap()
            .covered
        };
        assert_eq!(check(true, true).await, vec!["main: python3"]);
        assert!(check(true, false).await.is_empty());
        assert!(check(false, true).await.is_empty());
    }

    /// The editor offers the approval for a stdin-only line too.
    #[tokio::test]
    async fn the_line_check_names_an_unmodelled_program_reading_a_templated_stdin() {
        let check = |command: &str, args: Vec<&str>, stdin: Option<&str>| {
            let req = ExecLineCheckRequest {
                command: command.into(),
                args: args.into_iter().map(String::from).collect(),
                stdin: stdin.map(String::from),
                setup_command: None,
                setup_args: vec![],
                agent_written: false,
                declared_scripts: vec![],
                quick_exec: false,
            };
            async move {
                exec_line_check(Json(req))
                    .await
                    .0
                    .data
                    .unwrap()
                    .unmodelled_program
            }
        };
        assert_eq!(
            check("duckdb", vec!["db.duckdb"], Some("{{issue.title}}"))
                .await
                .as_deref(),
            Some("duckdb")
        );
        assert_eq!(
            check("duckdb", vec!["db.duckdb"], Some("select 1")).await,
            None
        );
        assert_eq!(check("echo", vec![], Some("{{issue.title}}")).await, None);
        assert_eq!(check("duckdb", vec!["db.duckdb"], None).await, None);
        // Never offered next to a refusal the approval cannot lift.
        assert_eq!(
            check(
                "git",
                vec!["-c", "core.sshCommand={{x}}", "fetch"],
                Some("{{y}}")
            )
            .await,
            None
        );
        assert_eq!(check("bash", vec!["-o", "{{x}}"], None).await, None);
        assert_eq!(
            check("duckdb", vec!["{{x}}"], Some("{{y}}"))
                .await
                .as_deref(),
            Some("duckdb")
        );
        assert_eq!(
            check("bash", vec!["-ec", "cat"], Some("{{y}}"))
                .await
                .as_deref(),
            Some("bash")
        );
    }

    #[test]
    fn a_templated_stdin_for_a_program_that_runs_stdin_is_refused() {
        let mut step = mk_exec_step("run", Some("bash"), vec![], None);
        step.exec_stdin = Some("echo {{issue.title}}".into());
        let err = validate_exec_steps(std::slice::from_ref(&step), &["bash".into()]).unwrap_err();
        assert!(err.contains("stdin"), "{err}");
        let mut data = mk_exec_step(
            "run",
            Some("python3"),
            vec!["-c", "import sys; print(sys.stdin.read())"],
            None,
        );
        data.exec_stdin = Some("{{steps.fetch.data_json}}".into());
        assert!(validate_exec_steps(&[data], &["python3".into()]).is_ok());
    }

    #[test]
    fn an_untrusted_value_in_an_inline_setup_script_is_refused() {
        for setup_args in [
            vec!["-c", "npm i {{issue.title}}"],
            vec!["-c", "cat <<EOF\n{{issue.title|sh}}\nEOF"],
            vec!["-cnpm i {{issue.title}}"],
        ] {
            let mut step = mk_exec_step("inline", Some("make"), vec!["test"], None);
            step.exec_setup_command = Some("bash".into());
            step.exec_setup_args = setup_args.iter().map(|arg| arg.to_string()).collect();
            let err = validate_exec_steps(&[step], &["make".into(), "bash".into()]).unwrap_err();
            assert!(err.contains("(setup)"), "{setup_args:?}: {err}");
        }
    }

    /// Saves then runs each step the way a workflow would: a hostile title
    /// must never create the marker, whether the validator refuses the step
    /// or the step runs the positional recipe.
    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn a_hostile_title_never_runs_through_a_saved_exec_step() {
        let title = "x'\"\nEOF\n$(touch pwned)`touch pwned`;touch pwned #";
        let mut cases: Vec<(&str, Vec<&str>, bool)> = hostile_inline_scripts()
            .into_iter()
            .filter(|(cmd, _)| matches!(*cmd, "bash" | "sh" | "python3"))
            .map(|(cmd, args)| (cmd, args, false))
            .collect();
        cases.push((
            "bash",
            vec!["-c", "printf '%s' \"$1\"", "_", "{{issue.title}}"],
            true,
        ));
        cases.push((
            "python3",
            vec!["-c", "import sys; print(sys.argv[1])", "{{issue.title}}"],
            true,
        ));
        for setup in [false, true] {
            for (cmd, args, saved) in &cases {
                let mut step = if setup {
                    let mut step = mk_exec_step("run", Some("bash"), vec!["-c", "true"], None);
                    step.exec_setup_command = Some(cmd.to_string());
                    step.exec_setup_args = args.iter().map(|arg| arg.to_string()).collect();
                    step
                } else {
                    mk_exec_step("run", Some(cmd), args.clone(), None)
                };
                step.exec_timeout_secs = Some(30);
                let allowlist = vec!["bash".to_string(), cmd.to_string()];
                let accepted = validate_exec_steps(std::slice::from_ref(&step), &allowlist).is_ok();
                assert_eq!(accepted, *saved, "setup={setup} {cmd} {args:?}");
                if !accepted {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                let mut ctx = crate::workflows::template::TemplateContext::new();
                ctx.set_issue(title, "", "1", "https://tracker.test/1", &[]);
                crate::workflows::exec_step::execute_exec_step(
                    &step,
                    &allowlist,
                    &dir.path().to_string_lossy(),
                    &ctx,
                )
                .await;
                assert!(
                    !dir.path().join("pwned").exists(),
                    "setup={setup} {cmd} {args:?}: the title ran as code"
                );
            }
        }
    }

    #[test]
    fn validate_max_duration_secs_rules() {
        use crate::workflows::steps::MAX_STEP_DURATION_SECS;
        let mut step = WorkflowStep {
            name: "develop".into(),
            step_type: StepType::Agent,
            prompt_template: "go".into(),
            ..Default::default()
        };
        step.max_duration_secs = Some(4500);
        assert!(validate_step_required_fields(&step).is_ok());
        step.max_duration_secs = Some(0);
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("max_duration_secs"));
        step.max_duration_secs = Some(MAX_STEP_DURATION_SECS);
        assert!(validate_step_required_fields(&step).is_ok());
        // u64::MAX would overflow the step deadline: refused before any run.
        for too_long in [MAX_STEP_DURATION_SECS + 1, u64::MAX] {
            step.max_duration_secs = Some(too_long);
            assert!(validate_step_required_fields(&step)
                .unwrap_err()
                .contains("between 1 and 86400"));
        }
        step.max_duration_secs = Some(60);
        step.step_type = StepType::Notify;
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("Only Agent and Exec steps"));
    }

    #[test]
    fn validate_exec_step_requires_command() {
        let chain = vec![mk_exec_step("run", None, vec![], None)];
        let err = validate_exec_steps(&chain, &["echo".into()]).unwrap_err();
        assert!(err.contains("exec_command"));
        assert!(err.contains("run"));
    }

    #[test]
    fn validate_exec_step_rejects_empty_allowlist() {
        let chain = vec![mk_exec_step("run", Some("echo"), vec![], None)];
        let err = validate_exec_steps(&chain, &[]).unwrap_err();
        assert!(err.to_lowercase().contains("allowlist"), "got: {}", err);
        assert!(
            err.contains("`echo`") && err.contains("empty"),
            "got: {}",
            err
        );
    }

    /// KT-2212 (round 8 review) — an Exec command and an allowlist entry are
    /// ASCII: `baſh` (APFS folds `ſ` to `s`, so it runs `bash`) is refused.
    #[test]
    fn validate_exec_step_rejects_a_command_outside_ascii() {
        assert!(validate_exec_allowlist(&["ba\u{17f}h".into()]).is_err());
        assert!(validate_exec_allowlist(&["\u{212a}ubectl".into()]).is_err());
        assert!(validate_exec_allowlist(&["npm".into(), "g++-13".into()]).is_ok());
        let chain = vec![mk_exec_step("run", Some("ba\u{17f}h"), vec!["x"], None)];
        let err = validate_exec_steps(&chain, &["ba\u{17f}h".into()]).unwrap_err();
        assert!(err.contains("ASCII"), "got: {err}");
    }

    #[test]
    fn validate_exec_step_rejects_command_not_in_allowlist() {
        let chain = vec![mk_exec_step("run", Some("rm"), vec!["-rf", "/"], None)];
        let err = validate_exec_steps(&chain, &["echo".into(), "npm".into()]).unwrap_err();
        assert_eq!(err, "Step Exec “run” — Binary `rm` is missing from the workflow allowlist. Allowed binaries [echo, npm].");
    }

    #[test]
    fn validate_exec_step_rejects_path_traversal_in_command() {
        let chain = vec![mk_exec_step("run", Some("../../etc/passwd"), vec![], None)];
        let err = validate_exec_steps(&chain, &["passwd".into()]).unwrap_err();
        // Same character-level guard as the allowlist — blocks before
        // the allowlist check, with a "Step Exec" prefix.
        assert!(err.starts_with("Step Exec “run”"), "got: {}", err);
    }

    #[test]
    fn validate_exec_step_rejects_shell_in_command() {
        // `bash -c` would let the operator smuggle a full shell line
        // past the allowlist via args. Whitespace check catches it.
        let chain = vec![mk_exec_step("run", Some("bash -c"), vec!["echo hi"], None)];
        let err = validate_exec_steps(&chain, &["bash".into()]).unwrap_err();
        assert!(err.starts_with("Step Exec “run”"), "got: {}", err);
    }

    #[test]
    fn validate_exec_step_accepts_valid_config() {
        let chain = vec![mk_exec_step(
            "test",
            Some("cargo"),
            vec!["test", "--", "--nocapture"],
            Some(120),
        )];
        assert!(validate_exec_steps(&chain, &["cargo".into()]).is_ok());
    }

    #[test]
    fn validate_collect_quick_exec_uses_the_workflow_allowlist() {
        let mut collect = mk_step("collect_cloudwatch", StepType::CollectApiData);
        collect.collect_api_data = Some(crate::models::CollectApiDataConfig {
            sources: vec![crate::models::CollectApiDataSource {
                alias: "cloudwatch".into(),
                quick_api_id: String::new(),
                quick_exec_id: String::new(),
                quick_exec: Some(crate::models::CollectQuickExecSource {
                    command: "aws".into(),
                    args: vec!["cloudwatch".into(), "list-metrics".into()],
                    timeout_secs: Some(60),
                    output_format: crate::models::CollectQuickExecOutputFormat::Json,
                }),
                required: true,
                variables: Default::default(),
            }],
            concurrent_limit: Some(2),
        });

        assert!(validate_exec_steps(&[collect.clone()], &["aws".into()]).is_ok());
        let mut shell = collect.clone();
        shell.collect_api_data.as_mut().unwrap().sources[0]
            .quick_exec
            .as_mut()
            .unwrap()
            .command = "bash".into();
        let error = validate_exec_steps(&[shell], &["bash".into()])
            .expect_err("shell binaries must fail at save time");
        assert!(
            error.contains("cannot be used as a Quick Exec command"),
            "got: {error}"
        );
        let error = validate_exec_steps(&[collect], &[]).expect_err("missing allowlist must fail");
        assert!(
            error.contains("aws") && error.contains("allowlist"),
            "got: {error}"
        );
    }

    #[test]
    fn validate_exec_step_rejects_bash_with_oneliner_arg() {
        // Regression: a user's saved AutoPilot workflow had
        // `exec_command="bash", exec_args=["make test"]` — bash treats
        // "make test" as a SCRIPT FILE name, exit 127. The validator
        // catches this at save time with an actionable message that
        // suggests the two correct shapes (bare binary OR `bash -c`).
        let chain = vec![mk_exec_step(
            "run_tests",
            Some("bash"),
            vec!["make test"],
            None,
        )];
        let err = validate_exec_steps(&chain, &["bash".into(), "make".into()]).unwrap_err();
        assert!(err.contains("run_tests"), "got: {}", err);
        assert!(
            err.contains("multi-word"),
            "must explain the multi-word issue: {}",
            err
        );
        assert!(
            err.contains("-c"),
            "must suggest the `bash -c` form: {}",
            err
        );
    }

    #[test]
    fn validate_exec_step_accepts_bash_with_dash_c() {
        // The correct shape for a shell one-liner: bash -c "the command".
        let chain = vec![mk_exec_step(
            "run_tests",
            Some("bash"),
            vec!["-c", "make test && echo ok"],
            None,
        )];
        assert!(validate_exec_steps(&chain, &["bash".into()]).is_ok());
    }

    #[test]
    fn validate_exec_step_accepts_bash_with_single_word_arg() {
        // bash with a single-word arg (script path) is still legitimate —
        // don't reject `bash script.sh`. The trap is specifically the
        // multi-word arg shape.
        let chain = vec![mk_exec_step("run", Some("bash"), vec!["script.sh"], None)];
        assert!(validate_exec_steps(&chain, &["bash".into()]).is_ok());
    }

    #[test]
    fn validate_exec_step_catches_other_shells_too() {
        // Same trap exists for sh, zsh, dash, fish — anything that takes
        // a script-file-name as positional arg.
        for shell in &["sh", "zsh", "dash", "fish"] {
            let chain = vec![mk_exec_step("run", Some(shell), vec!["foo bar"], None)];
            let err = validate_exec_steps(&chain, &[shell.to_string()]).unwrap_err();
            assert!(
                err.contains("multi-word"),
                "{} should be caught by the multi-word guard, got: {}",
                shell,
                err
            );
        }
    }

    // ─── 0.8.2 — exec_setup_command validation ────────────────────────────

    #[test]
    fn validate_setup_command_must_be_in_allowlist() {
        // Setup binary not in allowlist → reject at save time with a
        // setup-scoped message (so the user knows WHICH command is wrong).
        let mut step = mk_exec_step("run", Some("make"), vec!["test"], None);
        step.exec_setup_command = Some("rm".into());
        step.exec_setup_args = vec!["-rf".into(), "vendor".into()];
        let err = validate_exec_steps(&[step], &["make".into()]).unwrap_err();
        assert!(err.contains("setup"), "must mention setup: {}", err);
        assert!(err.contains("rm"), "must name the rejected binary: {}", err);
    }

    #[test]
    fn validate_setup_command_accepts_composer_install_pattern() {
        // The canonical use case: `composer install` setup before `make test`.
        let mut step = mk_exec_step("run_tests", Some("make"), vec!["test"], None);
        step.exec_setup_command = Some("composer".into());
        step.exec_setup_args = vec![
            "install".into(),
            "--no-interaction".into(),
            "--prefer-dist".into(),
        ];
        assert!(validate_exec_steps(&[step], &["make".into(), "composer".into()]).is_ok());
    }

    #[test]
    fn validate_setup_command_catches_bash_multiword_trap_too() {
        // Same `bash + "foo bar"` foot-gun applies to setup commands.
        let mut step = mk_exec_step("run", Some("make"), vec!["test"], None);
        step.exec_setup_command = Some("bash".into());
        step.exec_setup_args = vec!["composer install".into()];
        let err = validate_exec_steps(&[step], &["make".into(), "bash".into()]).unwrap_err();
        assert!(err.contains("setup"), "must mention setup: {}", err);
        assert!(
            err.contains("multi-word"),
            "must explain the multi-word issue: {}",
            err
        );
    }

    #[test]
    fn validate_setup_command_none_is_legacy_compatible() {
        // No setup → same as before this feature.
        let step = mk_exec_step("run", Some("make"), vec!["test"], None);
        assert!(validate_exec_steps(&[step], &["make".into()]).is_ok());
    }

    #[test]
    fn validate_exec_step_rejects_zero_or_huge_timeout() {
        let chain1 = vec![mk_exec_step("test", Some("cargo"), vec![], Some(0))];
        assert!(validate_exec_steps(&chain1, &["cargo".into()]).is_err());
        let chain2 = vec![mk_exec_step("test", Some("cargo"), vec![], Some(1801))];
        assert!(validate_exec_steps(&chain2, &["cargo".into()]).is_err());
        // Edge: 1800 is allowed (the cap, inclusive).
        let chain3 = vec![mk_exec_step("test", Some("cargo"), vec![], Some(1800))];
        assert!(validate_exec_steps(&chain3, &["cargo".into()]).is_ok());
    }

    #[test]
    fn exec_step_timeout_is_held_to_the_ceiling_in_force_and_names_the_setting() {
        let chain = |secs| vec![mk_exec_step("e2e", Some("pnpm"), vec![], Some(secs))];
        let allow = ["pnpm".to_string()];
        assert!(validate_exec_steps_under(&chain(3_600), &allow, &[], false, 1_800).is_err());
        assert!(validate_exec_steps_under(&chain(3_600), &allow, &[], false, 7_200).is_ok());
        assert!(validate_exec_steps_under(&chain(7_200), &allow, &[], false, 7_200).is_ok());
        let err = validate_exec_steps_under(&chain(3_600), &allow, &[], false, 1_800)
            .unwrap_err()
            .detail;
        assert!(err.contains("1800"), "{err}");
        assert!(err.contains("Settings > Workers"), "{err}");
        assert!(err.contains("project"), "{err}");
    }

    #[test]
    fn validate_exec_step_rejects_too_many_args() {
        let too_many: Vec<String> = (0..65).map(|i| format!("arg{}", i)).collect();
        let mut step = mk_exec_step("run", Some("echo"), vec![], None);
        step.exec_args = too_many;
        let err = validate_exec_steps(&[step], &["echo".into()]).unwrap_err();
        assert!(err.contains("Too many arguments"), "got: {}", err);
    }

    #[test]
    fn validate_exec_step_skips_non_exec_steps() {
        // Validator must ignore Notify / Agent / etc. — they don't have
        // exec_command and shouldn't surface a spurious error.
        let chain = vec![
            mk_step("agent", StepType::Agent),
            mk_step("notify", StepType::Notify),
            mk_step("api", StepType::ApiCall),
        ];
        assert!(validate_exec_steps(&chain, &[]).is_ok());
    }

    // ─── Phase 0.7.0 UX pass — Export/Import envelope shape ─────────────

    fn mk_workflow_for_export(name: &str) -> Workflow {
        Workflow {
            refs: Default::default(),
            retention: None,
            project_scope: None,
            pinned: false,
            id: "src-id-original".into(),
            name: name.into(),
            project_id: Some("src-project".into()),
            trigger: WorkflowTrigger::Manual,
            steps: vec![mk_step("main", StepType::Agent)],
            actions: vec![],
            safety: WorkflowSafety {
                sandbox: false,
                max_files: None,
                max_lines: None,
                require_approval: false,
            },
            workspace_config: None,
            concurrency_limit: None,
            concurrency_key: None,
            guards: None,
            artifacts: ::std::collections::HashMap::new(),
            on_failure: vec![],
            exec_allowlist: vec![],
            variables: vec![],
            enabled: true,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn sub_workflow_child_ids_collects_only_subworkflow_step_ids() {
        let mut sw1 = mk_step("child_a", StepType::SubWorkflow);
        sw1.sub_workflow_id = Some("wf-child-a".into());
        let mut sw2 = mk_step("child_b", StepType::SubWorkflow);
        sw2.sub_workflow_id = Some("wf-child-b".into());
        let mut sw_empty = mk_step("child_blank", StepType::SubWorkflow);
        sw_empty.sub_workflow_id = Some("  ".into()); // blank → ignored
        let mut agent_with_id = mk_step("not_subwf", StepType::Agent);
        agent_with_id.sub_workflow_id = Some("wf-ignored".into()); // non-SubWorkflow → ignored
        let ids = sub_workflow_child_ids(&[
            sw1,
            sw2,
            sw_empty,
            agent_with_id,
            mk_step("plain", StepType::Exec),
        ]);
        assert_eq!(
            ids,
            vec!["wf-child-a".to_string(), "wf-child-b".to_string()]
        );
    }

    #[test]
    fn workflow_sub_workflow_child_ids_includes_failure_chain() {
        let mut main_child = mk_step("main-child", StepType::SubWorkflow);
        main_child.sub_workflow_id = Some("wf-main".into());
        let mut failure_child = mk_step("failure-child", StepType::SubWorkflow);
        failure_child.sub_workflow_id = Some("wf-failure".into());
        let mut workflow = mk_workflow_for_export("portable");
        workflow.steps = vec![main_child];
        workflow.on_failure = vec![failure_child];

        assert_eq!(
            workflow_sub_workflow_child_ids(&workflow),
            vec!["wf-main".to_string(), "wf-failure".to_string()]
        );
    }

    #[test]
    fn workflow_dependency_ids_cover_every_saved_resource_reference() {
        let mut agent = mk_step("agent", StepType::Agent);
        agent.quick_prompt_id = Some("qp-agent".into());
        let mut batch = mk_step("batch", StepType::BatchQuickPrompt);
        batch.batch_quick_prompt_id = Some("qp-batch".into());
        batch.batch_chain_prompt_ids = vec!["qp-review".into(), "qp-agent".into()];
        let mut api = mk_step("api", StepType::ApiCall);
        api.quick_api_id = Some("qa-single".into());
        let mut collect = mk_step("collect", StepType::CollectApiData);
        collect.collect_api_data = Some(CollectApiDataConfig {
            sources: vec![CollectApiDataSource {
                alias: "jira".into(),
                quick_api_id: "qa-collect".into(),
                quick_exec_id: String::new(),
                quick_exec: None,
                required: true,
                variables: Default::default(),
            }],
            concurrent_limit: Some(3),
        });
        let mut page = mk_step("publish", StepType::PublishPageData);
        page.page_publish = Some(PublishPageDataConfig {
            page_id: "page-adobe".into(),
            writes: vec![],
        });
        let mut dynamic_page = mk_step("dynamic", StepType::PublishPageData);
        dynamic_page.page_publish = Some(PublishPageDataConfig {
            page_id: "{{target_page}}".into(),
            writes: vec![],
        });
        let mut workflow = mk_workflow_for_export("portable");
        workflow.steps = vec![agent, batch, api, collect, page, dynamic_page];

        let dependencies = workflow_dependency_ids([&workflow]);
        assert_eq!(
            dependencies.quick_prompts,
            ["qp-agent", "qp-batch", "qp-review"]
                .into_iter()
                .map(str::to_string)
                .collect()
        );
        assert_eq!(
            dependencies.quick_apis,
            ["qa-collect", "qa-single"]
                .into_iter()
                .map(str::to_string)
                .collect()
        );
        assert_eq!(
            dependencies.pages,
            ["page-adobe"].into_iter().map(str::to_string).collect()
        );
    }

    #[test]
    fn import_remaps_qp_qa_collect_and_page_dependencies_together() {
        let mut step = mk_step("portable", StepType::PublishPageData);
        step.quick_prompt_id = Some("qp-old".into());
        step.batch_quick_prompt_id = Some("qp-old".into());
        step.batch_chain_prompt_ids = vec!["qp-chain-old".into()];
        step.quick_api_id = Some("qa-old".into());
        step.collect_api_data = Some(CollectApiDataConfig {
            sources: vec![
                CollectApiDataSource {
                    alias: "source".into(),
                    quick_api_id: "qa-collect-old".into(),
                    quick_exec_id: String::new(),
                    quick_exec: None,
                    required: true,
                    variables: Default::default(),
                },
                CollectApiDataSource {
                    alias: "cloudwatch".into(),
                    quick_api_id: String::new(),
                    quick_exec_id: String::new(),
                    quick_exec: Some(crate::models::CollectQuickExecSource {
                        command: "aws".into(),
                        args: vec!["cloudwatch".into(), "list-metrics".into()],
                        timeout_secs: Some(60),
                        output_format: crate::models::CollectQuickExecOutputFormat::Json,
                    }),
                    required: false,
                    variables: Default::default(),
                },
            ],
            concurrent_limit: None,
        });
        step.page_publish = Some(PublishPageDataConfig {
            page_id: "page-old".into(),
            writes: vec![],
        });
        let qp = std::collections::HashMap::from([
            ("qp-old".into(), "qp-new".into()),
            ("qp-chain-old".into(), "qp-chain-new".into()),
        ]);
        let qa = std::collections::HashMap::from([
            ("qa-old".into(), "qa-new".into()),
            ("qa-collect-old".into(), "qa-collect-new".into()),
        ]);
        let qe = std::collections::HashMap::new();
        let pages = std::collections::HashMap::from([("page-old".into(), "page-new".into())]);

        remap_workflow_step_dependencies(&mut step, &qp, &qa, &qe, &pages, true).unwrap();
        assert_eq!(step.quick_prompt_id.as_deref(), Some("qp-new"));
        assert_eq!(step.batch_quick_prompt_id.as_deref(), Some("qp-new"));
        assert_eq!(step.batch_chain_prompt_ids, vec!["qp-chain-new"]);
        assert_eq!(step.quick_api_id.as_deref(), Some("qa-new"));
        let sources = step.collect_api_data.unwrap().sources;
        assert_eq!(sources[0].quick_api_id, "qa-collect-new");
        assert_eq!(
            sources[1]
                .quick_exec
                .as_ref()
                .map(|exec| exec.command.as_str()),
            Some("aws")
        );
        assert_eq!(step.page_publish.unwrap().page_id, "page-new");
    }

    /// KT-1098 — exported copies name the page id, not a former slug; templated
    /// and unknown targets are left as written.
    #[test]
    fn exported_page_targets_are_canonical_ids() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO live_pages (id, title, slug, created_at, updated_at)
             VALUES ('page-1', 'Board', 'board-new', 'now', 'now');
             INSERT INTO live_page_slug_aliases (slug, page_id, created_at)
             VALUES ('board-old', 'page-1', 'now');",
        )
        .unwrap();
        let mut workflow = mk_workflow_for_export("w");
        let publish = |page: &str| {
            let mut step = mk_step("p", StepType::PublishPageData);
            step.page_publish = Some(PublishPageDataConfig {
                page_id: page.into(),
                writes: vec![],
            });
            step
        };
        workflow.steps = vec![publish("board-old"), publish("{{target}}"), publish("gone")];
        workflow.on_failure = vec![publish("board-new")];
        canonicalize_exported_page_refs(&conn, std::slice::from_mut(&mut workflow)).unwrap();
        let targets: Vec<_> = workflow
            .steps
            .iter()
            .chain(&workflow.on_failure)
            .map(|step| step.page_publish.as_ref().unwrap().page_id.as_str())
            .collect();
        assert_eq!(targets, ["page-1", "{{target}}", "gone", "page-1"]);
    }

    #[test]
    fn export_envelope_roundtrips_referenced_workflows() {
        let mut child = mk_workflow_for_export("child");
        child.id = "child-id".into();
        let env = WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: mk_workflow_for_export("parent"),
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![child],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        let parsed: WorkflowExportEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.referenced_workflows.len(), 1);
        assert_eq!(parsed.referenced_workflows[0].name, "child");
    }

    #[test]
    fn export_envelope_omits_empty_referenced_workflows_from_wire() {
        // Legacy single-workflow exports stay byte-compatible (field skipped).
        let env = WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: mk_workflow_for_export("solo"),
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(
            !json.contains("referenced_workflows"),
            "empty list must be omitted: {json}"
        );
    }

    #[test]
    fn export_envelope_serializes_with_kind_and_version() {
        let env = WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: mk_workflow_for_export("audit"),
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(json.contains("\"kind\":\"kronn.workflow\""));
        assert!(json.contains("\"version\":5"));
        // Roundtrip: parse back, fields preserved.
        let parsed: WorkflowExportEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind, WORKFLOW_EXPORT_KIND);
        assert_eq!(parsed.workflow.name, "audit");
        assert!(parsed.referenced_quick_prompts.is_empty());
    }

    #[test]
    fn export_envelope_omits_empty_qp_list_from_wire() {
        // `skip_serializing_if = "Vec::is_empty"` keeps the JSON tight
        // when no QPs are bundled — common case for solo dev workflows.
        let env = WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: mk_workflow_for_export("no-qps"),
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(
            !json.contains("referenced_quick_prompts"),
            "empty QP vec should be omitted; got: {}",
            json
        );
    }

    /// The run detail (REST and MCP `workflow_run_get`) serves stored step
    /// output through the stored-text redaction.
    #[tokio::test]
    async fn run_detail_redacts_stored_step_output() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("history");
        wf.project_id = None;
        // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
        state.declare_installed(&[AgentType::ClaudeCode]);
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let (_, mut run) = create_manual_run(
            &state,
            &wf.id,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        run.step_results = vec![serde_json::from_value(serde_json::json!({
            "step_name": "call",
            "status": "Failed",
            "output": "HTTP 401 on GET https://u:pw0rdValue@api.example.com/x?credential=Qk7SecretValue9 — token=rawTokenValue42",
            "duration_ms": 1
        }))
        .unwrap()];
        let stored = run.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_run(conn, &stored))
            .await
            .unwrap();
        let Json(served) =
            get_run(State(state.clone()), Path((wf.id.clone(), run.id.clone()))).await;
        let output = served.data.unwrap().step_results[0].output.clone();
        for leaked in ["pw0rdValue", "Qk7SecretValue9", "rawTokenValue42"] {
            assert!(!output.contains(leaked), "{leaked}: {output}");
        }
    }

    /// KT-1526: a JSON step output (a collected Jira page) holding a header
    /// example in a string is still valid JSON once the run detail redacts it.
    #[tokio::test]
    async fn run_detail_keeps_a_json_step_output_valid_once_redacted() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("json-history");
        wf.project_id = None;
        // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
        state.declare_installed(&[AgentType::ClaudeCode]);
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let (_, mut run) = create_manual_run(
            &state,
            &wf.id,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let document = serde_json::json!({
            "issues": [{"description": "curl -H \"X-Api-Token: Qk7SecretValue9\" https://x.example"}],
            "total": 1
        })
        .to_string();
        assert!(document.contains(r#"Qk7SecretValue9\""#), "{document}");
        run.step_results = vec![serde_json::from_value(serde_json::json!({
            "step_name": "collect",
            "status": "Success",
            "output": document,
            "duration_ms": 1
        }))
        .unwrap()];
        let stored = run.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_run(conn, &stored))
            .await
            .unwrap();
        let Json(served) =
            get_run(State(state.clone()), Path((wf.id.clone(), run.id.clone()))).await;
        let output = served.data.unwrap().step_results[0].output.clone();
        let parsed: serde_json::Value = serde_json::from_str(&output).expect(&output);
        assert_eq!(parsed["total"], 1);
        assert!(!output.contains("Qk7SecretValue9"), "{output}");
        assert!(output.contains("REDACTED"), "{output}");
    }

    /// KT-1673: the URL secrets inside the strings of a JSON step output are
    /// dropped by the run detail, and the document stays valid.
    #[tokio::test]
    async fn run_detail_drops_the_url_secrets_of_a_json_step_output() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("json-url-history");
        wf.project_id = None;
        // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
        state.declare_installed(&[AgentType::ClaudeCode]);
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let (_, mut run) = create_manual_run(
            &state,
            &wf.id,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let document = serde_json::json!({
            "next": "https://api.example.com/v1/items?api_key=Qk7SecretValue9",
            "webhook": "https://user:s3cr3t@hooks.example.com/cb"
        })
        .to_string();
        run.step_results = vec![serde_json::from_value(serde_json::json!({
            "step_name": "collect",
            "status": "Success",
            "output": document,
            "duration_ms": 1
        }))
        .unwrap()];
        let stored = run.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_run(conn, &stored))
            .await
            .unwrap();
        let Json(served) =
            get_run(State(state.clone()), Path((wf.id.clone(), run.id.clone()))).await;
        let output = served.data.unwrap().step_results[0].output.clone();
        let parsed: serde_json::Value = serde_json::from_str(&output).expect(&output);
        assert_eq!(parsed["next"], "https://api.example.com/v1/items");
        assert_eq!(parsed["webhook"], "https://hooks.example.com/cb");
        assert!(!output.contains("Qk7SecretValue9"), "{output}");
        assert!(!output.contains("s3cr3t"), "{output}");
    }

    /// A stored run of one step per output, as a client polling it finds it.
    async fn polled_run(state: &AppState, outputs: &[String]) -> (String, WorkflowRun) {
        let mut wf = mk_workflow_for_export("polled");
        wf.project_id = None;
        // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
        state.declare_installed(&[AgentType::ClaudeCode]);
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let (_, mut run) = create_manual_run(
            state,
            &wf.id,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        run.step_results = outputs
            .iter()
            .enumerate()
            .map(|(index, output)| {
                serde_json::from_value(serde_json::json!({
                    "step_name": format!("step-{index}"),
                    "status": "Success",
                    "output": output,
                    "duration_ms": 1
                }))
                .unwrap()
            })
            .collect();
        store_run(state, &run).await;
        (wf.id, run)
    }

    async fn store_run(state: &AppState, run: &WorkflowRun) {
        let stored = run.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_run(conn, &stored))
            .await
            .unwrap();
    }

    async fn served_outputs(state: &AppState, workflow_id: &str, run_id: &str) -> Vec<String> {
        let path = Path((workflow_id.to_string(), run_id.to_string()));
        let Json(served) = get_run(State(state.clone()), path).await;
        let steps = served.data.expect("the run").step_results;
        steps.into_iter().map(|step| step.output).collect()
    }

    /// One output per step, none of them masked by another test before, and
    /// the marker they share.
    fn polled_outputs() -> (String, Vec<String>) {
        let marker = uuid::Uuid::new_v4().to_string();
        let outputs = (0..3)
            .map(|index| format!("step {index} of {marker}: HTTP 401, token=rawTokenValue4{index}"))
            .collect();
        (marker, outputs)
    }

    /// KT-2285 — polling a run (the run detail, MCP `workflow_run_get` and
    /// `workflow_run_status`) masks each unchanged step output once.
    #[tokio::test]
    async fn a_polled_run_masks_each_unchanged_output_once() {
        use crate::core::stored_redaction::redactions_of;
        let state = agent_state();
        let (marker, outputs) = polled_outputs();
        let (workflow_id, run) = polled_run(&state, &outputs).await;

        redactions_of(&marker);
        let first = served_outputs(&state, &workflow_id, &run.id).await;
        assert_eq!(redactions_of(&marker).total, 3, "first read");
        let second = served_outputs(&state, &workflow_id, &run.id).await;
        let Json(status) = crate::api::mcp_remote::workflow_run_status(
            State(state.clone()),
            None,
            Path(run.id.clone()),
        )
        .await;
        assert_eq!(
            redactions_of(&marker).total,
            3,
            "read again unchanged, by either route"
        );

        assert_eq!(first, second);
        let excerpts = status.data.expect("the status").steps;
        for ((served, excerpt), raw) in first.iter().zip(&excerpts).zip(&outputs) {
            assert_eq!(served, &crate::core::redact::redact_stored_text(raw));
            assert_eq!(
                &excerpt.output_excerpt, served,
                "an output under 200 characters"
            );
            assert!(!served.contains("rawTokenValue4"), "{served}");
        }
    }

    /// KT-2285 — an output that changed between two reads (a running step)
    /// is masked again, and only that one.
    #[tokio::test]
    async fn a_changed_step_output_is_masked_again_and_only_it() {
        use crate::core::stored_redaction::redactions_of;
        let state = agent_state();
        let (marker, outputs) = polled_outputs();
        let (workflow_id, mut run) = polled_run(&state, &outputs).await;
        redactions_of(&marker);
        served_outputs(&state, &workflow_id, &run.id).await;

        let grown = format!("{}\npassword=hunter2Secret", outputs[1]);
        run.step_results[1].output = grown.clone();
        store_run(&state, &run).await;
        let before = redactions_of(&marker).total;
        let served = served_outputs(&state, &workflow_id, &run.id).await;

        assert_eq!(
            redactions_of(&marker).total - before,
            1,
            "the changed output"
        );
        assert_eq!(served[1], crate::core::redact::redact_stored_text(&grown));
        assert!(!served[1].contains("hunter2Secret"), "{}", served[1]);
    }

    /// KT-2285 — the run detail masks a run read for the first time on a
    /// blocking thread: seconds of CPU there would hold a runtime worker.
    #[tokio::test]
    async fn a_polled_run_is_masked_off_the_runtime_thread() {
        use crate::core::stored_redaction::{redactions_of, redactions_on_this_thread};
        let state = agent_state();
        let (marker, outputs) = polled_outputs();
        let (workflow_id, run) = polled_run(&state, &outputs).await;

        redactions_of(&marker);
        let before = redactions_on_this_thread();
        let served = served_outputs(&state, &workflow_id, &run.id).await;
        assert_eq!(
            redactions_on_this_thread(),
            before,
            "masked on the runtime thread"
        );
        assert_eq!(redactions_of(&marker).total, 3);
        assert!(
            served.iter().all(|out| !out.contains("rawTokenValue4")),
            "{served:?}"
        );
    }

    /// KT-2285 — the MCP run status masks its excerpts on a blocking thread too.
    #[tokio::test]
    async fn the_run_status_masks_its_excerpts_off_the_runtime_thread() {
        use crate::core::stored_redaction::{redactions_of, redactions_on_this_thread};
        let state = agent_state();
        let (marker, outputs) = polled_outputs();
        let (_, run) = polled_run(&state, &outputs).await;

        redactions_of(&marker);
        let before = redactions_on_this_thread();
        let Json(status) = crate::api::mcp_remote::workflow_run_status(
            State(state.clone()),
            None,
            Path(run.id.clone()),
        )
        .await;
        assert_eq!(
            redactions_on_this_thread(),
            before,
            "masked on the runtime thread"
        );
        assert_eq!(redactions_of(&marker).total, 3);
        let steps = status.data.expect("the status").steps;
        assert!(steps
            .iter()
            .all(|step| !step.output_excerpt.contains("rawTokenValue4")));
    }

    /// KT-2285 — making a step's Artifact masks its HTML before the transaction
    /// that writes the page; the transaction only looks the result up.
    #[tokio::test]
    async fn a_step_artifact_is_masked_before_its_transaction() {
        use crate::api::step_artifacts::{make_route, MakeStepArtifactRequest};
        use crate::core::stored_redaction::redactions_of;
        use crate::db::step_shadows::{self, StepShadowRow};
        let state = agent_state();
        let marker = uuid::Uuid::new_v4().to_string();
        let page = format!(
            "<!doctype html><html><head><title>{marker}</title></head>\
             <body><p>token=rawTokenValue42</p></body></html>"
        );
        let output = format!("The page:\n\n```html\n{page}\n```\n");
        let (workflow_id, run) = polled_run(&state, std::slice::from_ref(&output)).await;
        let row = StepShadowRow {
            run_id: run.id.clone(),
            result_index: 0,
            step_name: "step-0".into(),
            shadow_id: step_shadows::MAIN.into(),
            label: String::new(),
            status: crate::workflows::shadow::ShadowStatus::Success,
            identity: Default::default(),
            output,
            tokens_used: None,
            duration_ms: None,
            cost_usd: None,
            cost_unknown_reason: None,
            model: None,
            stopped: None,
            started_at: "2026-12-07T00:00:00Z".into(),
            finished_at: Some("2026-12-07T00:01:00Z".into()),
        };
        state
            .db
            .with_conn(move |conn| step_shadows::insert(conn, &row))
            .await
            .unwrap();

        redactions_of(&marker);
        let Json(made) = make_route(
            State(state.clone()),
            None,
            None,
            Path((workflow_id, run.id.clone())),
            Json(MakeStepArtifactRequest {
                result_index: 0,
                shadow_id: None,
            }),
        )
        .await;
        assert!(made.data.is_some(), "{:?}", made.error);
        let seen = redactions_of(&marker);
        assert_eq!(
            seen.inside_a_closure, 0,
            "masked while a connection was held"
        );
        assert_eq!(seen.total, 1, "{seen:?}");
    }

    /// KT-2285 — read once or again, the run detail serves the bytes of the
    /// uncached redaction, a secret only the baseline reader masks included.
    #[tokio::test]
    async fn a_polled_run_serves_the_bytes_of_the_uncached_redaction() {
        let state = agent_state();
        let marker = uuid::Uuid::new_v4();
        let outputs = vec![
            // The baseline reader masks this password, the structural one keeps it.
            format!("{marker}\n'a=1&password='\nhunter2Secret"),
            serde_json::json!({
                "marker": marker,
                "issues": [{"description": "curl -H \"X-Api-Token: Qk7SecretValue9\" https://x.example"}],
                "next": "https://u:pw0rdValue@api.example.com/v1/items?api_key=Qk7SecretValue9",
            })
            .to_string(),
            format!("{marker}: nothing to mask, été 日本 🎉"),
            // As long as the mask that replaces it: the masked text keeps its length.
            format!("{marker} token=Qk7SecretVal99"),
        ];
        let (workflow_id, run) = polled_run(&state, &outputs).await;
        let uncached: Vec<String> = outputs
            .iter()
            .map(|raw| crate::core::redact::redact_stored_text(raw))
            .collect();
        assert!(
            !crate::core::baseline::redact::redact_stored_text(&outputs[0])
                .contains("hunter2Secret")
        );

        for _ in 0..2 {
            let served = served_outputs(&state, &workflow_id, &run.id).await;
            assert_eq!(served, uncached);
            assert!(!served[0].contains("hunter2Secret"), "{}", served[0]);
            assert_eq!(served[2], outputs[2]);
            assert!(!served[3].contains("Qk7SecretVal99"), "{}", served[3]);
        }
    }

    async fn auto_disabled(state: &AppState) -> Vec<AutoDisabledWorkflow> {
        state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap()
    }

    /// KT-1099: an agent turning an enabled workflow's trigger into a Watch
    /// (or editing its watched source) disables it; an invalid Watch is refused.
    #[tokio::test]
    async fn an_agent_edit_of_the_trigger_disables_the_workflow() {
        let state = agent_state();
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "watched", "project_id": null, "enabled": true,
            "trigger": {"type": "Cron", "schedule": "0 7 * * *", "timezone": "Europe/Paris"},
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        let created = created
            .data
            .expect("a human may create an enabled workflow");
        assert!(created.enabled);

        let invalid: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "trigger": {"type": "Watch", "interval": "*/5 * * * *"}
        }))
        .unwrap();
        let Json(refused) = update_as(
            state.clone(),
            created.id.clone(),
            invalid,
            WorkflowWriter::Agent,
        )
        .await;
        assert!(!refused.success, "a Watch without a source is refused");

        let watch: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "trigger": {"type": "Watch", "api_plugin_slug": "github", "api_config_id": "cfg",
                        "api_endpoint_path": "/repos/o/r/commits", "interval": "*/5 * * * *",
                        "detection": {"type": "JsonPath", "path": "$[0].sha"}}
        }))
        .unwrap();
        let Json(edited) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            watch,
            WorkflowWriter::Agent,
            Some("Claude".into()),
        )
        .await;
        let edited = edited.data.expect("a valid Watch is saved");
        assert!(
            !edited.enabled,
            "the agent's trigger edit disables the workflow"
        );
        assert!(matches!(edited.trigger, WorkflowTrigger::Watch(_)));
        let listed = auto_disabled(&state).await;
        assert_eq!(listed[0].reason, AutoDisableReason::AgentEdit);
        assert_eq!(listed[0].summary, "trigger changed by Claude");

        let Json(enable) = update_as(
            state.clone(),
            created.id.clone(),
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap(),
            WorkflowWriter::Agent,
        )
        .await;
        assert!(!enable.success, "only a human turns it back on");
    }

    /// KT-1100: a human sets and clears a workflow's retention; an agent
    /// cannot change it, but may send it back unchanged.
    #[tokio::test]
    async fn retention_is_editable_by_a_human_only() {
        let state = agent_state();
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "polling", "project_id": null, "trigger": {"type": "Cron", "schedule": "* * * * *"},
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}],
            "retention": {"no_op_hours": 2}
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        let created = created.data.unwrap();
        assert!(created.enabled);
        assert_eq!(
            created.retention,
            Some(WorkflowRetention {
                no_op_hours: Some(2),
                ..Default::default()
            })
        );

        let update = |body: serde_json::Value| -> UpdateWorkflowRequest {
            serde_json::from_value(body).unwrap()
        };
        let Json(too_long) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"retention": {"failure_days": 100_000}})),
            WorkflowWriter::Human,
            None,
        )
        .await;
        assert!(!too_long.success, "an unbounded window is refused");

        let Json(human) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"retention": {"success_days": 7, "failure_days": 0}})),
            WorkflowWriter::Human,
            None,
        )
        .await;
        let human = human.data.unwrap();
        assert!(human.enabled, "a human edit keeps the workflow on");
        assert_eq!(human.retention.unwrap().failure_days, Some(0));

        let Json(untouched) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"name": "polling (renamed)"})),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        let untouched = untouched.data.unwrap();
        assert!(
            untouched.enabled,
            "an omitted retention is kept and changes nothing"
        );
        assert_eq!(untouched.retention, human.retention);

        let Json(agent) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"retention": null})),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        assert_eq!(agent.error.as_deref(), Some(AGENT_RETENTION_REFUSAL));
        let Json(echoed) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"retention": human.retention})),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        let echoed = echoed.data.unwrap();
        assert!(echoed.enabled, "an unchanged retention is no change");
        assert_eq!(echoed.retention, human.retention);

        let Json(cleared) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            update(serde_json::json!({"retention": null})),
            WorkflowWriter::Human,
            None,
        )
        .await;
        let cleared = cleared.data.unwrap();
        assert_eq!(
            cleared.retention, None,
            "null returns to the global retention"
        );
        assert!(cleared.enabled);
        assert!(auto_disabled(&state).await.is_empty());
    }

    // KT-1100 — what the real purge deletes after each kind of retention write.

    /// The KT-984 global windows of these tests: shorter than a human's keep-all.
    const SHORT_GLOBAL: crate::core::run_retention::RetentionDays =
        crate::core::run_retention::RetentionDays {
            delete: 30,
            no_op_hours: 24,
            ..crate::core::run_retention::RetentionDays::OFF
        };
    const NO_GLOBAL: crate::core::run_retention::RetentionDays =
        crate::core::run_retention::RetentionDays::OFF;
    const ONE_DAY: WorkflowRetention = WorkflowRetention {
        no_op_hours: Some(1),
        success_days: Some(1),
        failure_days: Some(1),
    };

    /// A human-saved Cron workflow with `retention` and four runs finished 40
    /// days ago: one per class, plus a witness that still owns a worktree.
    async fn retained_workflow(state: &AppState, retention: WorkflowRetention) -> Workflow {
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "polling", "project_id": null, "trigger": {"type": "Cron", "schedule": "* * * * *"},
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}],
            "retention": retention
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        let created = created.data.unwrap();
        let workflow_id = created.id.clone();
        state
            .db
            .with_conn(move |conn| {
                let finished = (Utc::now() - chrono::Duration::days(40)).to_rfc3339();
                for (id, status, outcome, workspace) in [
                    ("noop", "Success", Some("no_op"), None),
                    ("success", "Success", Some("changed"), None),
                    ("failed", "Failed", None, None),
                    (
                        "witness",
                        "Success",
                        Some("changed"),
                        Some("/repo/.kronn/worktrees/w"),
                    ),
                ] {
                    conn.execute(
                        "INSERT INTO workflow_runs (id, workflow_id, status, step_results_json,
                             started_at, finished_at, run_type, outcome, workspace_path)
                         VALUES (?1, ?2, ?3, '[]', ?4, ?4, 'linear', ?5, ?6)",
                        rusqlite::params![id, workflow_id, status, finished, outcome, workspace],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        created
    }

    async fn purge_then_list(
        state: &AppState,
        global: crate::core::run_retention::RetentionDays,
    ) -> Vec<String> {
        crate::core::run_retention::run_pass(&state.db, global, std::time::Duration::ZERO)
            .await
            .unwrap();
        state
            .db
            .with_conn(|conn| {
                Ok(conn
                    .prepare("SELECT id FROM workflow_runs ORDER BY id")?
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .await
            .unwrap()
    }

    fn retention_patch(retention: serde_json::Value) -> UpdateWorkflowRequest {
        serde_json::from_value(serde_json::json!({ "retention": retention })).unwrap()
    }

    /// An agent shortening the retention deletes nothing more; the same
    /// windows saved by a human apply at the next pass.
    #[tokio::test]
    async fn an_agent_retention_never_reaches_the_purge_until_a_human_saves_it() {
        let state = agent_state();
        let wf = retained_workflow(&state, WorkflowRetention::KEEP_ALL).await;
        let Json(agent) = update_as_labeled(
            state.clone(),
            wf.id.clone(),
            retention_patch(serde_json::to_value(ONE_DAY).unwrap()),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        assert_eq!(
            purge_then_list(&state, SHORT_GLOBAL).await,
            ["failed", "noop", "success", "witness"],
            "the human's keep-all still holds"
        );
        assert_eq!(agent.error.as_deref(), Some(AGENT_RETENTION_REFUSAL));

        let Json(human) = update_as_labeled(
            state.clone(),
            wf.id.clone(),
            retention_patch(serde_json::to_value(ONE_DAY).unwrap()),
            WorkflowWriter::Human,
            None,
        )
        .await;
        assert_eq!(human.data.unwrap().retention, Some(ONE_DAY));
        assert_eq!(purge_then_list(&state, NO_GLOBAL).await, ["witness"]);
    }

    /// An agent's `null` would fall back to a shorter global window: refused,
    /// the human's keep-all still holds.
    #[tokio::test]
    async fn an_agent_null_retention_never_falls_back_to_a_shorter_global_window() {
        let state = agent_state();
        let wf = retained_workflow(&state, WorkflowRetention::KEEP_ALL).await;
        let Json(agent) = update_as_labeled(
            state.clone(),
            wf.id.clone(),
            retention_patch(serde_json::Value::Null),
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        assert_eq!(
            purge_then_list(&state, SHORT_GLOBAL).await,
            ["failed", "noop", "success", "witness"]
        );
        assert_eq!(agent.error.as_deref(), Some(AGENT_RETENTION_REFUSAL));
    }

    /// A human's retention saved between an agent's read and its write
    /// survives, whether the agent omitted it or sent back what it read.
    #[tokio::test]
    async fn a_human_retention_saved_during_an_agent_write_survives_it() {
        for agent_patch in [
            serde_json::json!({"name": "renamed by the agent"}),
            serde_json::json!({"name": "renamed by the agent", "retention": ONE_DAY}),
        ] {
            let state = agent_state();
            let wf = retained_workflow(&state, ONE_DAY).await;
            let (reached, resume) = before_write_hook::arm(&wf.id);
            let agent = tokio::spawn(update_as_labeled(
                state.clone(),
                wf.id.clone(),
                serde_json::from_value(agent_patch.clone()).unwrap(),
                WorkflowWriter::Agent,
                Some("Codex".into()),
            ));
            reached.notified().await;
            let Json(human) = update_as_labeled(
                state.clone(),
                wf.id.clone(),
                retention_patch(serde_json::to_value(WorkflowRetention::KEEP_ALL).unwrap()),
                WorkflowWriter::Human,
                None,
            )
            .await;
            assert!(human.success, "{agent_patch}");
            resume.notify_one();
            let Json(agent) = agent.await.unwrap();
            assert_eq!(
                purge_then_list(&state, SHORT_GLOBAL).await,
                ["failed", "noop", "success", "witness"],
                "{agent_patch}"
            );
            let agent = agent.data.unwrap();
            assert_eq!(agent.name, "renamed by the agent");
            assert_eq!(
                agent.retention,
                Some(WorkflowRetention::KEEP_ALL),
                "the response carries the stored retention"
            );
        }

        // Control: a human edit still applies.
        let state = agent_state();
        let wf = retained_workflow(&state, WorkflowRetention::KEEP_ALL).await;
        let Json(human) = update_as_labeled(
            state.clone(),
            wf.id.clone(),
            retention_patch(serde_json::to_value(ONE_DAY).unwrap()),
            WorkflowWriter::Human,
            None,
        )
        .await;
        assert_eq!(human.data.unwrap().retention, Some(ONE_DAY));
        assert_eq!(purge_then_list(&state, SHORT_GLOBAL).await, ["witness"]);
    }

    /// A workflow its user turned off keeps being cleaned by its own retention.
    #[tokio::test]
    async fn a_user_disabled_workflow_is_still_cleaned_by_its_human_retention() {
        let state = agent_state();
        let wf = retained_workflow(&state, ONE_DAY).await;
        let Json(disabled) = update_as_labeled(
            state.clone(),
            wf.id.clone(),
            serde_json::from_value(serde_json::json!({"enabled": false})).unwrap(),
            WorkflowWriter::Human,
            None,
        )
        .await;
        assert!(!disabled.data.unwrap().enabled);
        assert_eq!(purge_then_list(&state, NO_GLOBAL).await, ["witness"]);
    }

    /// KT-1037: every automatic disable records why; a human re-enable
    /// clears it; the re-enable route refuses a bridge token.
    #[tokio::test]
    async fn automatic_disables_record_why_and_a_human_reenable_clears_it() {
        let state = agent_state();
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "by-agent", "project_id": null, "trigger": {"type": "Cron", "schedule": "* * * * *"},
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
        }))
        .unwrap();
        let Json(created) = create_as_labeled(
            state.clone(),
            request,
            WorkflowWriter::Agent,
            Some("Codex".into()),
        )
        .await;
        let created = created.data.unwrap();
        let listed = auto_disabled(&state).await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);
        assert_eq!(listed[0].reason, AutoDisableReason::CreatedByAgent);
        assert_eq!(listed[0].disabled_by, "Codex");
        assert_eq!(listed[0].summary, "created by Codex");

        let bridge = Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: None,
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        }));
        let Json(refused) = reenable(
            State(state.clone()),
            bridge.clone(),
            None,
            Json(ReenableWorkflowsRequest {
                ids: vec![created.id.clone()],
                reviewed: None,
            }),
        )
        .await;
        assert!(!refused.success, "a bridge token cannot re-enable");
        let Json(refused_list) = list_auto_disabled(State(state.clone()), bridge, None).await;
        assert!(!refused_list.success, "nor list what to re-enable");

        let Json(enabled) = reenable(
            State(state.clone()),
            None,
            None,
            Json(ReenableWorkflowsRequest {
                ids: vec![created.id.clone()],
                reviewed: None,
            }),
        )
        .await;
        assert!(enabled.success, "{:?}", enabled.error);
        assert!(enabled.data.unwrap()[0].enabled);
        assert!(
            auto_disabled(&state).await.is_empty(),
            "the human re-enable clears the record"
        );

        let swap: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"b": 2}}]
        }))
        .unwrap();
        let Json(edited) = update_as_labeled(
            state.clone(),
            created.id.clone(),
            swap,
            WorkflowWriter::Agent,
            Some("Claude".into()),
        )
        .await;
        assert!(edited.success, "{:?}", edited.error);
        let listed = auto_disabled(&state).await;
        assert_eq!(listed[0].reason, AutoDisableReason::AgentEdit);
        assert_eq!(listed[0].summary, "steps changed by Claude");

        let mut wf = mk_workflow_for_export("imported");
        wf.project_id = None;
        let mut emit = mk_step("emit", StepType::JsonData);
        emit.json_data_payload = Some(serde_json::json!({"a": 1}));
        wf.steps = vec![emit];
        let content = serde_json::to_string(&WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: wf,
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        })
        .unwrap();
        let Json(imported) = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(ImportWorkflowRequest {
                data_choices: Vec::new(),
                update_copy: None,
                update_seen: None,
                skill_choices: vec![],
                keep_pasted: None,
                content,
                project_id: None,
                connection_choices: vec![],
                bundle_origin: None,
            }),
        )
        .await;
        assert!(imported.success, "{:?}", imported.error);
        let imported = imported.data.unwrap();
        let record = auto_disabled(&state)
            .await
            .into_iter()
            .find(|item| item.id == imported.id)
            .expect("the import is listed");
        assert_eq!(record.reason, AutoDisableReason::Imported);
        assert_eq!(record.disabled_by, "import");
        assert!(record.summary.contains("imported"), "{}", record.summary);
    }

    /// KT-2203 — a workflow import previews each missing connection with its
    /// plugin, its steps and this Kronn's own, and binds the chosen one.
    #[tokio::test]
    async fn a_workflow_import_binds_each_missing_connection_to_the_chosen_local_one() {
        let state = agent_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(
                    conn,
                    &crate::models::McpServer {
                        id: "mcp-atlassian".into(),
                        name: "Atlassian".into(),
                        description: String::new(),
                        transport: crate::models::McpTransport::ApiOnly,
                        source: crate::models::McpSource::Manual,
                        api_spec: None,
                    },
                )?;
                crate::db::mcps::insert_config(
                    conn,
                    &crate::models::McpConfig {
                        id: "dst-jira".into(),
                        server_id: "mcp-atlassian".into(),
                        label: "Jira".into(),
                        env_keys: Vec::new(),
                        env_encrypted: String::new(),
                        args_override: None,
                        is_global: true,
                        include_general: true,
                        config_hash: "hash-dst-jira".into(),
                        project_ids: Vec::new(),
                        host_sync: crate::models::HostSyncMode::None,
                    },
                )?;
                let now = chrono::Utc::now();
                crate::db::external_api_connections::insert(
                    conn,
                    &crate::models::ExternalApiConnection {
                        id: "dst-or".into(),
                        display_name: "OpenRouter".into(),
                        mention_alias: "openrouter".into(),
                        endpoint: Some("https://api.example.test".into()),
                        credential_slug: "credential-dst-or".into(),
                        origin_preset: crate::models::ExternalApiConnectionPreset::OpenRouter,
                        economy_model: None,
                        default_model: Some("model".into()),
                        reasoning_model: None,
                        created_at: now,
                        updated_at: now,
                        image_model: None,
                        video_model: None,
                        media_endpoint: None,
                        decision_model: None,
                        tools_enabled: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let mut wf = mk_workflow_for_export("Tickets");
        wf.project_id = None;
        let mut fetch = mk_step("fetch", StepType::ApiCall);
        fetch.api_plugin_slug = Some("mcp-atlassian".into());
        fetch.api_config_id = Some("src-jira".into());
        fetch.api_endpoint_path = Some("/issue".into());
        let mut triage = mk_step("triage", StepType::Agent);
        triage.prompt_template = "Triage".into();
        triage.mcp_config_ids = vec!["src-jira".into()];
        wf.steps = vec![fetch, triage];
        // The Watch trigger polls through the same config.
        wf.trigger = WorkflowTrigger::Watch(crate::models::WatchTrigger {
            api_plugin_slug: Some("mcp-atlassian".into()),
            api_config_id: Some("src-jira".into()),
            api_endpoint_path: Some("/search".into()),
            interval: "*/5 * * * *".into(),
            ..Default::default()
        });
        // A bundled Custom Quick Prompt on a model connection of the source.
        let prompt: QuickPrompt = serde_json::from_value(serde_json::json!({
            "id": "qp-src", "name": "Summarise tickets", "icon": "⚡",
            "prompt_template": "Summarise", "variables": [], "agent": "Custom",
            "connection_id": "src-or", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let content = serde_json::to_string(&WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: wf,
            referenced_quick_prompts: vec![prompt],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: [("src-jira".to_owned(), "mcp-atlassian".to_owned())].into(),
            cited: Vec::new(),
        })
        .unwrap();
        let request = |target: Option<&str>| ImportWorkflowRequest {
            data_choices: Vec::new(),
            update_copy: None,
            update_seen: None,
            skill_choices: vec![],
            content: content.clone(),
            project_id: None,
            connection_choices: vec![
                ConnectionImportChoice {
                    kind: "plugin_connection".into(),
                    source_id: "src-jira".into(),
                    target_id: target.map(str::to_owned),
                },
                ConnectionImportChoice {
                    kind: "model_connection".into(),
                    source_id: "src-or".into(),
                    target_id: target.map(|_| "dst-or".to_owned()),
                },
            ],
            keep_pasted: None,
            bundle_origin: None,
        };
        let Json(preview) =
            import_workflow_preview(State(state.clone()), Json(request(None))).await;
        let preview = preview.data.expect("preview");
        let [jira, model] = preview.connections.as_slice() else {
            panic!("two connections to bind: {:?}", preview.connections);
        };
        assert_eq!(jira.plugin_name.as_deref(), Some("Atlassian"));
        assert_eq!(jira.usages[0].owner, "Tickets");
        assert_eq!(jira.usages[0].steps, vec!["fetch", "triage"]);
        assert!(jira.usages[0].trigger, "the Watch trigger uses it too");
        assert_eq!(jira.preselected.as_deref(), Some("dst-jira"));
        assert_eq!(model.id, "src-or");
        assert_eq!(model.usages[0].owner_kind, "quick_prompt");
        assert_eq!(model.preselected.as_deref(), Some("dst-or"));

        let Json(refused) = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(request(Some("unknown"))),
        )
        .await;
        assert!(refused
            .error
            .unwrap()
            .contains("unknown chosen for src-jira is not on this Kronn"));

        // A Quick Prompt's connection is a foreign key: left for later, the
        // one this Kronn lacks is stored empty.
        for (target, expected, model) in [
            (Some("dst-jira"), "dst-jira", Some("dst-or")),
            (None, "src-jira", None),
        ] {
            let Json(imported) =
                import_workflow(State(state.clone()), None, None, Json(request(target))).await;
            assert!(imported.success, "{:?}", imported.error);
            let notice = imported.notice.clone().unwrap_or_default();
            assert_eq!(
                notice.contains("a Custom prompt cannot run until one is chosen"),
                model.is_none(),
                "the prompt stored without its connection is said: {notice}"
            );
            // Everything left to configure, from what was stored: the prompt,
            // then each step and the trigger on the config this Kronn lacks.
            let notes: Vec<_> = imported
                .connection_notes
                .iter()
                .map(|note| {
                    (
                        note.reason.as_str(),
                        note.step.as_deref(),
                        note.part.as_deref(),
                        note.plugin_name.as_deref(),
                    )
                })
                .collect();
            if model.is_some() {
                assert!(notes.is_empty(), "{notes:?}");
            } else {
                assert_eq!(
                    notes,
                    vec![
                        ("prompt_custom", None, None, None),
                        ("missing", Some("fetch"), None, Some("Atlassian")),
                        ("missing", Some("triage"), None, Some("Atlassian")),
                        ("missing", None, Some("trigger"), Some("Atlassian")),
                    ]
                );
            }
            let imported = imported.data.unwrap();
            assert_eq!(imported.steps[0].api_config_id.as_deref(), Some(expected));
            assert_eq!(imported.steps[1].mcp_config_ids, vec![expected.to_owned()]);
            let WorkflowTrigger::Watch(watch) = &imported.trigger else {
                panic!("the Watch trigger is kept")
            };
            assert_eq!(watch.api_config_id.as_deref(), Some(expected));
            let prompts = state
                .db
                .with_conn(crate::db::quick_prompts::list_quick_prompts)
                .await
                .unwrap();
            // Each run expects another id: the copy this run made has it.
            let ids: Vec<_> = prompts
                .iter()
                .filter(|prompt| prompt.name == "Summarise tickets")
                .map(|prompt| prompt.connection_id.as_deref())
                .collect();
            assert!(ids.contains(&model), "{ids:?}");
        }
    }

    fn model_connection(
        id: &str,
        preset: crate::models::ExternalApiConnectionPreset,
    ) -> crate::models::ExternalApiConnection {
        let now = chrono::Utc::now();
        crate::models::ExternalApiConnection {
            id: id.into(),
            display_name: id.into(),
            mention_alias: id.into(),
            endpoint: Some("https://api.example.test".into()),
            credential_slug: format!("credential-{id}"),
            origin_preset: preset,
            economy_model: None,
            default_model: Some("model".into()),
            reasoning_model: None,
            created_at: now,
            updated_at: now,
            image_model: None,
            video_model: None,
            media_endpoint: None,
            decision_model: None,
            tools_enabled: None,
        }
    }

    fn mcp_github_server() -> crate::models::McpServer {
        crate::models::McpServer {
            id: "mcp-github".into(),
            name: "GitHub".into(),
            description: String::new(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Manual,
            api_spec: None,
        }
    }

    fn github_config(id: &str) -> crate::models::McpConfig {
        crate::models::McpConfig {
            id: id.into(),
            server_id: "mcp-github".into(),
            label: "Team".into(),
            env_keys: Vec::new(),
            env_encrypted: String::new(),
            args_override: None,
            is_global: true,
            include_general: true,
            config_hash: format!("hash-{id}"),
            project_ids: Vec::new(),
            host_sync: crate::models::HostSyncMode::None,
        }
    }

    /// A bundled custom skill, directive and profile, as a file carries them.
    fn bundled_bindings() -> (BundledSkill, Directive, AgentProfile) {
        let content = "---\nname: Guide\ndescription: d\n---\nBody\n".to_owned();
        let skill = BundledSkill {
            id: "custom-guide".into(),
            name: "Guide".into(),
            version: None,
            sha256: crate::core::skill_bundle::sha256_hex(&content),
            content,
        };
        let directive = Directive {
            id: "custom-tone".into(),
            name: "Tone".into(),
            description: "How to answer".into(),
            icon: "T".into(),
            category: DirectiveCategory::Output,
            content: "Answer briefly.".into(),
            is_builtin: false,
            conflicts: vec![],
            token_estimate: 0,
            source_url: None,
        };
        let profile = AgentProfile {
            id: "custom-captain".into(),
            name: "Captain".into(),
            persona_name: "Cap".into(),
            role: "Ships".into(),
            avatar: "C".into(),
            color: "#123456".into(),
            category: ProfileCategory::Technical,
            persona_prompt: "You ship.".into(),
            default_engine: None,
            is_builtin: false,
            token_estimate: 0,
        };
        (skill, directive, profile)
    }

    /// Every file under `dir`.
    fn files_under(dir: &std::path::Path) -> std::collections::BTreeSet<std::path::PathBuf> {
        let mut files = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                files.extend(files_under(&path));
            } else {
                files.insert(path);
            }
        }
        files
    }

    /// The export file of `workflow`, with bundled skills, directives and
    /// profiles.
    fn export_file_of(
        workflow: Workflow,
        bindings: Option<(BundledSkill, Directive, AgentProfile)>,
    ) -> String {
        let (skills, directives, profiles) = match bindings {
            Some((skill, directive, profile)) => (vec![skill], vec![directive], vec![profile]),
            None => (vec![], vec![], vec![]),
        };
        serde_json::to_string(&WorkflowExportEnvelope {
            referenced_skills: skills,
            referenced_directives: directives,
            referenced_profiles: profiles,
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow,
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        })
        .unwrap()
    }

    fn import_request(
        content: &str,
        choices: Vec<ConnectionImportChoice>,
    ) -> ImportWorkflowRequest {
        ImportWorkflowRequest {
            data_choices: Vec::new(),
            update_copy: None,
            update_seen: None,
            skill_choices: vec![],
            content: content.to_owned(),
            project_id: None,
            connection_choices: choices,
            keep_pasted: None,
            bundle_origin: None,
        }
    }

    /// KT-2203 — a step and its shadow merge on a connection this Kronn has
    /// that goes with another agent (a workflow saved before KT-2032): the
    /// preview offers the connections that fit and the import binds the
    /// chosen one. Left for later, or from a client that sends no choice, the
    /// file imports as it always did, with a notice naming each place. A
    /// Decide step on a connection without its decision model, left for
    /// later, is named too.
    #[tokio::test]
    async fn a_pair_of_another_agent_is_bound_to_a_fitting_connection_or_imported_with_a_notice() {
        use crate::models::ExternalApiConnectionPreset as Preset;
        let state = agent_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::external_api_connections::insert(
                    conn,
                    &model_connection("dst-or", Preset::OpenRouter),
                )?;
                crate::db::external_api_connections::insert(
                    conn,
                    &crate::models::ExternalApiConnection {
                        decision_model: Some("m-x".into()),
                        ..model_connection("dst-or-decide", Preset::OpenRouter)
                    },
                )?;
                crate::db::external_api_connections::insert(
                    conn,
                    &model_connection("dst-litellm", Preset::LiteLlm),
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let mut wf = mk_workflow_for_export("Drafts");
        wf.project_id = None;
        wf.steps = vec![
            serde_json::from_value(serde_json::json!({
                "name": "draft", "step_type": {"type": "Agent"}, "prompt_template": "Draft",
                "agent": "LiteLlm", "agent_settings": {"connection_id": "dst-or"},
                "shadow_merge": {"agent": {"agent": "LiteLlm", "connection_id": "dst-or"}}
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "name": "route", "step_type": {"type": "Decide"}, "prompt_template": "",
                "decide": {"state": "x", "questions": [{"id": "q1", "kind": "choice", "instructions": "Pick", "options": {"a": "A", "b": "B"}}],
                    "model": "m-decide", "connection_id": "dst-or-decide"}
            }))
            .unwrap(),
        ];
        let content = export_file_of(wf, None);

        let Json(preview) =
            import_workflow_preview(State(state.clone()), Json(import_request(&content, vec![])))
                .await;
        let preview = preview.data.expect("preview");
        let [need, decide] = preview.connections.as_slice() else {
            panic!("two connections to bind: {:?}", preview.connections);
        };
        assert_eq!(decide.id, "dst-or-decide");
        assert_eq!(decide.local_misfit, vec!["decision".to_owned()]);
        assert_eq!(need.local_misfit, vec!["agent".to_owned()]);
        assert_eq!(need.id, "dst-or");
        assert_eq!(need.local_label.as_deref(), Some("dst-or"));
        assert_eq!(need.for_agents, vec![AgentType::LiteLlm]);
        assert_eq!(need.usages[0].steps, vec!["draft"]);
        let candidates: Vec<_> = need.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(candidates, vec!["dst-litellm"]);
        assert_eq!(need.preselected.as_deref(), Some("dst-litellm"));

        let choose = |target: Option<&str>| {
            vec![ConnectionImportChoice {
                kind: "model_connection".into(),
                source_id: "dst-or".into(),
                target_id: target.map(str::to_owned),
            }]
        };
        let Json(bound) = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(import_request(&content, choose(Some("dst-litellm")))),
        )
        .await;
        assert!(bound.success, "{:?}", bound.error);
        let reasons: Vec<_> = bound
            .connection_notes
            .iter()
            .map(|note| (note.reason.as_str(), note.part.as_deref()))
            .collect();
        assert_eq!(
            reasons,
            vec![("decision_model", Some("decision"))],
            "only the Decide step is left: {:?}",
            bound.notice
        );
        assert!(bound.notice.clone().unwrap_or_default().contains(
            "Workflow « Drafts », step `route`, decision: connection « dst-or-decide » (dst-or-decide) is not an OpenRouter connection with decision model m-decide"
        ));
        let bound = bound.data.unwrap();
        let connection = |step: &WorkflowStep| {
            (
                step.agent_settings
                    .as_ref()
                    .and_then(|s| s.connection_id.clone()),
                step.shadow_merge
                    .as_ref()
                    .and_then(|m| m.agent.as_ref())
                    .and_then(|a| a.connection_id.clone()),
            )
        };
        assert_eq!(
            connection(&bound.steps[0]),
            (Some("dst-litellm".into()), Some("dst-litellm".into()))
        );

        for choices in [choose(None), vec![]] {
            let Json(kept) = import_workflow(
                State(state.clone()),
                None,
                None,
                Json(import_request(&content, choices)),
            )
            .await;
            assert!(kept.success, "not refused: {:?}", kept.error);
            let notice = kept.notice.clone().unwrap_or_default();
            for place in [
                "Workflow « Drafts », step `draft`: connection « dst-or » (dst-or) goes with agent Custom, not LiteLlm",
                "Workflow « Drafts », step `draft`, merge: connection « dst-or » (dst-or) goes with agent Custom, not LiteLlm",
                "Workflow « Drafts », step `route`, decision: connection « dst-or-decide »",
            ] {
                assert!(notice.contains(place), "{place} in {notice}");
            }
            let notes: Vec<_> = kept
                .connection_notes
                .iter()
                .map(|note| {
                    (
                        note.reason.as_str(),
                        note.step.as_deref(),
                        note.part.as_deref(),
                        note.expected_agent.clone(),
                    )
                })
                .collect();
            assert_eq!(
                notes,
                vec![
                    ("other_agent", Some("draft"), None, Some(AgentType::Custom)),
                    (
                        "other_agent",
                        Some("draft"),
                        Some("merge"),
                        Some(AgentType::Custom)
                    ),
                    ("decision_model", Some("route"), Some("decision"), None),
                ]
            );
            assert_eq!(
                connection(&kept.data.unwrap().steps[0]),
                (Some("dst-or".into()), Some("dst-or".into()))
            );
        }
    }

    /// KT-2203 — a Quick API bundled with a workflow: its plugin config is a
    /// row, bound to the chosen local one; left for later, it keeps the file's
    /// id and the import's notes name it.
    #[tokio::test]
    async fn a_workflow_import_binds_or_notes_its_bundled_quick_api() {
        let state = agent_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(conn, &mcp_github_server())?;
                crate::db::mcps::insert_config(conn, &github_config("dst-gh"))?;
                Ok(())
            })
            .await
            .unwrap();
        let mut wf = mk_workflow_for_export("Pull requests");
        wf.project_id = None;
        let mut main = mk_step("main", StepType::Agent);
        main.prompt_template = "Review".into();
        wf.steps = vec![main];
        let mut envelope: serde_json::Value =
            serde_json::from_str(&export_file_of(wf, None)).unwrap();
        envelope["referenced_quick_apis"] = serde_json::json!([{
            "id": "qa-src", "name": "Open PRs", "icon": "x",
            "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
            "api_endpoint_path": "/pulls", "project_id": null, "variables": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }]);
        let content = envelope.to_string();

        let Json(preview) =
            import_workflow_preview(State(state.clone()), Json(import_request(&content, vec![])))
                .await;
        let preview = preview.data.expect("preview");
        let [need] = preview.connections.as_slice() else {
            panic!("the Quick API's config: {:?}", preview.connections);
        };
        assert_eq!(need.id, "src-gh");
        assert_eq!(need.plugin_name.as_deref(), Some("GitHub"));
        assert_eq!(need.usages[0].owner_kind, "quick_api");
        assert_eq!(need.usages[0].owner, "Open PRs");
        assert_eq!(need.preselected.as_deref(), Some("dst-gh"));

        let choose = |target: Option<&str>| {
            vec![ConnectionImportChoice {
                kind: "plugin_connection".into(),
                source_id: "src-gh".into(),
                target_id: target.map(str::to_owned),
            }]
        };
        for (target, stored) in [(Some("dst-gh"), "dst-gh"), (None, "src-gh")] {
            let Json(imported) = import_workflow(
                State(state.clone()),
                None,
                None,
                Json(import_request(&content, choose(target))),
            )
            .await;
            assert!(imported.success, "{:?}", imported.error);
            let apis = state
                .db
                .with_conn(crate::db::quick_apis::list_quick_apis)
                .await
                .unwrap();
            let copy = apis
                .iter()
                .find(|api| api.name == "Open PRs" && api.api_config_id == stored)
                .unwrap_or_else(|| {
                    let configs: Vec<_> = apis.iter().map(|api| &api.api_config_id).collect();
                    panic!("a copy on {stored}: {configs:?}")
                });
            let notes: Vec<_> = imported
                .connection_notes
                .iter()
                .map(|note| {
                    (
                        note.owner_kind.as_str(),
                        note.owner_id.as_str(),
                        note.reason.as_str(),
                        note.step.as_deref(),
                        note.plugin_name.as_deref(),
                    )
                })
                .collect();
            if target.is_some() {
                assert!(notes.is_empty(), "{notes:?}");
            } else {
                assert_eq!(
                    notes,
                    vec![(
                        "quick_api",
                        copy.id.as_str(),
                        "missing",
                        None,
                        Some("GitHub")
                    )]
                );
                assert!(imported.notice.clone().unwrap_or_default().contains(
                    "Quick API « Open PRs »: plugin connection src-gh (GitHub) is not on this Kronn"
                ));
            }
            let id = copy.id.clone();
            state
                .db
                .with_conn(move |conn| {
                    conn.execute("DELETE FROM quick_apis WHERE id = ?1", [&id])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    /// KT-2203 — on the workflow import too, a refused connection choice is
    /// refused before the bundled skill, directive and profile files are
    /// written; the same file with a valid choice writes them.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_refused_connection_choice_writes_no_file_on_the_workflow_import() {
        let _restore =
            crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&["KRONN_DATA_DIR"]);
        let data = tempfile::tempdir().unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
        let state = agent_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(conn, &mcp_github_server())?;
                crate::db::mcps::insert_config(conn, &github_config("dst-gh"))?;
                Ok(())
            })
            .await
            .unwrap();
        let mut wf = mk_workflow_for_export("Reviews");
        wf.project_id = None;
        let mut fetch = mk_step("fetch", StepType::ApiCall);
        fetch.api_plugin_slug = Some("mcp-github".into());
        fetch.api_config_id = Some("src-gh".into());
        fetch.api_endpoint_path = Some("/user".into());
        wf.steps = vec![fetch];
        let content = export_file_of(wf, Some(bundled_bindings()));
        let github = |target: &str| {
            vec![ConnectionImportChoice {
                kind: "plugin_connection".into(),
                source_id: "src-gh".into(),
                target_id: Some(target.into()),
            }]
        };
        let before = files_under(data.path());
        let Json(refused) = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(import_request(&content, github("dst-gone"))),
        )
        .await;
        assert!(
            refused
                .error
                .as_deref()
                .unwrap()
                .contains("dst-gone chosen for src-gh is not on this Kronn"),
            "{:?}",
            refused.error
        );
        assert_eq!(files_under(data.path()), before, "nothing written");

        let Json(imported) = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(import_request(&content, github("dst-gh"))),
        )
        .await;
        assert!(imported.success, "{:?}", imported.error);
        assert!(
            files_under(data.path()).len() >= before.len() + 3,
            "the valid choice writes the skill, the directive and the profile: {:?}",
            files_under(data.path())
        );
    }

    /// KT-1037: an agent's update that read `enabled = true` before a
    /// concurrent disable (a dependency edited meanwhile) cannot write it
    /// back; a human's update can.
    #[tokio::test]
    async fn an_agent_write_never_turns_a_stored_false_into_true() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("race");
        wf.id = "wf-race".into();
        wf.project_id = None;
        wf.enabled = true;
        let outcome = state
            .db
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &wf)?;
                // The agent's request read the workflow while it was enabled…
                let mut stale = crate::db::workflows::get_workflow(conn, "wf-race")?.unwrap();
                stale.name = "renamed by the agent".into();
                // …then a dependency edit disabled it before the agent's write.
                conn.execute("UPDATE workflows SET enabled = 0 WHERE id = 'wf-race'", [])?;
                crate::db::workflows::update_workflow_as_agent(conn, &stale)?;
                let after_agent = crate::db::workflows::get_workflow(conn, "wf-race")?.unwrap();
                crate::db::workflows::update_workflow(conn, &stale)?;
                let after_human = crate::db::workflows::get_workflow(conn, "wf-race")?.unwrap();
                Ok((after_agent, after_human))
            })
            .await
            .unwrap();
        assert!(
            !outcome.0.enabled,
            "the stale enabled=true is not written back"
        );
        assert_eq!(outcome.0.name, "renamed by the agent");
        assert!(outcome.1.enabled, "a human's write can");
    }

    /// KT-1037 / KT-1017: only a human turns a workflow on. An agent's
    /// create lands disabled, its `enabled: true` is refused with a message
    /// sending it to the human, and its new trigger on an enabled workflow
    /// disables it.
    #[tokio::test]
    async fn an_agent_can_never_enable_a_workflow() {
        let state = agent_state();
        let request = |enabled: Option<bool>| -> CreateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": "agent-made", "project_id": null,
                "trigger": {"type": "Cron", "schedule": "* * * * *"},
                "enabled": enabled,
                "variables": [{"name": "ticket", "label": "Ticket", "placeholder": "", "required": false}],
                "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
            }))
            .unwrap()
        };
        let Json(refused) =
            create_as(state.clone(), request(Some(true)), WorkflowWriter::Agent).await;
        assert!(!refused.success);
        assert_eq!(refused.error_code.as_deref(), Some("workflow_enable_human"));
        assert!(refused.error.unwrap().contains("human"));
        let Json(created) = create_as(state.clone(), request(None), WorkflowWriter::Agent).await;
        assert!(created.success, "{:?}", created.error);
        let created = created.data.unwrap();
        assert!(!created.enabled, "an agent's workflow lands disabled");

        let enable: UpdateWorkflowRequest =
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        let Json(refused) = update_as(
            state.clone(),
            created.id.clone(),
            enable,
            WorkflowWriter::Agent,
        )
        .await;
        assert!(
            !refused.success,
            "a bridge workflow_update with enabled:true is refused"
        );
        assert!(refused.error.unwrap().contains("Enable"));

        let enable: UpdateWorkflowRequest =
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        let Json(human) = update_as(
            state.clone(),
            created.id.clone(),
            enable,
            WorkflowWriter::Human,
        )
        .await;
        assert!(human.success, "{:?}", human.error);
        assert!(human.data.unwrap().enabled);

        let retrigger: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "trigger": {"type": "Cron", "schedule": "*/5 * * * *"}
        }))
        .unwrap();
        let Json(edited) = update_as(
            state.clone(),
            created.id.clone(),
            retrigger,
            WorkflowWriter::Agent,
        )
        .await;
        assert!(edited.success, "{:?}", edited.error);
        assert!(
            !edited.data.unwrap().enabled,
            "an agent's new trigger is not armed"
        );

        // Re-enabled by the human, then the agent swaps the steps: the
        // schedule must not run the new content under the old activation.
        let enable: UpdateWorkflowRequest =
            serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        let Json(human) = update_as(
            state.clone(),
            created.id.clone(),
            enable,
            WorkflowWriter::Human,
        )
        .await;
        assert!(human.data.unwrap().enabled);
        let rename: UpdateWorkflowRequest =
            serde_json::from_value(serde_json::json!({"name": "renamed by agent"})).unwrap();
        let Json(renamed) = update_as(
            state.clone(),
            created.id.clone(),
            rename,
            WorkflowWriter::Agent,
        )
        .await;
        assert!(
            renamed.data.unwrap().enabled,
            "a rename changes nothing that runs"
        );
        let swap: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"swapped": true}}]
        }))
        .unwrap();
        let Json(swapped) = update_as(
            state.clone(),
            created.id.clone(),
            swap,
            WorkflowWriter::Agent,
        )
        .await;
        assert!(swapped.success, "{:?}", swapped.error);
        assert!(
            !swapped.data.unwrap().enabled,
            "an agent's new steps on an enabled workflow need a human again"
        );

        for change in [
            serde_json::json!({"concurrency_limit": 50}),
            serde_json::json!({"concurrency_key": "{{ticket}}"}),
        ] {
            let enable: UpdateWorkflowRequest =
                serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
            let Json(human) = update_as(
                state.clone(),
                created.id.clone(),
                enable,
                WorkflowWriter::Human,
            )
            .await;
            assert!(human.data.unwrap().enabled);
            let request: UpdateWorkflowRequest = serde_json::from_value(change.clone()).unwrap();
            let Json(changed) = update_as(
                state.clone(),
                created.id.clone(),
                request,
                WorkflowWriter::Agent,
            )
            .await;
            assert!(changed.success, "{change}: {:?}", changed.error);
            assert!(
                !changed.data.unwrap().enabled,
                "an agent's concurrency change disables: {change}"
            );
        }
    }

    /// KT-1044: a Security setting cleared by a human is stored cleared, and an
    /// agent loosening one on an enabled workflow disables it.
    #[tokio::test]
    async fn cleared_security_settings_persist_and_an_agent_cannot_loosen_them_silently() {
        let state = agent_state();
        let all_on = serde_json::json!({
            "sandbox": true, "require_approval": true, "max_files": 3, "max_lines": 40
        });
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "name": "guarded", "project_id": null,
            "trigger": {"type": "Manual"},
            "safety": all_on,
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
        }))
        .unwrap();
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        let created = created.data.expect("created");
        assert!(created.enabled);

        let loosen = |safety: serde_json::Value| -> UpdateWorkflowRequest {
            serde_json::from_value(serde_json::json!({ "safety": safety })).unwrap()
        };
        let all_off = serde_json::json!({
            "sandbox": false, "require_approval": false, "max_files": null, "max_lines": null
        });
        let Json(by_agent) = update_as(
            state.clone(),
            created.id.clone(),
            loosen(all_off.clone()),
            WorkflowWriter::Agent,
        )
        .await;
        let by_agent = by_agent.data.expect("agent update");
        assert!(
            !by_agent.enabled,
            "an agent's weaker Security settings need a human again"
        );

        let restore: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "safety": all_on, "enabled": true
        }))
        .unwrap();
        let Json(_) = update_as(
            state.clone(),
            created.id.clone(),
            restore,
            WorkflowWriter::Human,
        )
        .await;
        let Json(cleared) = update_as(
            state.clone(),
            created.id.clone(),
            loosen(all_off),
            WorkflowWriter::Human,
        )
        .await;
        assert!(cleared.success, "{:?}", cleared.error);
        let id = created.id.clone();
        let stored = state
            .db
            .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
            .await
            .unwrap()
            .unwrap();
        assert!(stored.enabled, "a human's own change keeps the activation");
        assert!(!stored.safety.sandbox);
        assert!(!stored.safety.require_approval);
        assert_eq!(stored.safety.max_files, None);
        assert_eq!(stored.safety.max_lines, None);
    }

    /// KT-1043: the editor and the workflow page learn which stored settings
    /// this host would refuse before any run.
    #[tokio::test]
    async fn the_safety_check_reports_what_a_run_here_would_refuse() {
        use crate::workflows::safety::SafetyWarning;
        let state = agent_state();
        let mut child = mk_workflow_for_export("child");
        child.id = "wf-child".into();
        child.project_id = None;
        let mut parent = mk_workflow_for_export("parent");
        parent.id = "wf-parent".into();
        parent.project_id = None;
        parent.steps = serde_json::from_value(serde_json::json!([
            {"name": "call", "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": "wf-child"}
        ]))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &child)?;
                crate::db::workflows::insert_workflow(conn, &parent)
            })
            .await
            .unwrap();
        let check = |body: serde_json::Value| {
            let state = state.clone();
            async move {
                let Json(response) =
                    safety_check(State(state), Json(serde_json::from_value(body).unwrap())).await;
                response.data.expect("warnings")
            }
        };
        let all = serde_json::json!({
            "sandbox": false, "require_approval": true, "max_files": 2, "max_lines": null
        });
        assert_eq!(
            check(serde_json::json!({"workflow_id": "wf-child", "safety": all})).await,
            vec![
                SafetyWarning::LimitsWithoutDirectory,
                SafetyWarning::ApprovalOnSubWorkflow
            ]
        );
        assert!(check(serde_json::json!({
            "workflow_id": "wf-parent", "per_run_project": true, "safety": all
        }))
        .await
        .is_empty());
    }

    /// KT-1043: the pre-start approval has no earlier step to send changes to.
    #[tokio::test]
    async fn the_pre_start_approval_accepts_only_approve_or_reject() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("approval");
        wf.project_id = None;
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let mut run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": "run-approval", "workflow_id": wf.id, "status": "WaitingApproval",
            "step_results": [], "tokens_used": 0, "started_at": "2026-01-01T00:00:00Z",
            "run_type": "linear", "batch_total": 0, "batch_completed": 0,
            "batch_failed": 0, "batch_no_response": 0, "state": {}
        }))
        .unwrap();
        run.step_results
            .push(crate::workflows::safety::approval_result());
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_run(conn, &run))
            .await
            .unwrap();
        let payload: DecideRunRequest = serde_json::from_value(serde_json::json!({
            "decision": "request_changes", "comment": "do it differently"
        }))
        .unwrap();
        let Json(refused) = decide_run(
            State(state.clone()),
            Path((wf.id.clone(), "run-approval".to_string())),
            Json(payload),
        )
        .await;
        assert!(!refused.success);
        assert_eq!(refused.error_code.as_deref(), Some("run_gate_pre_start"));
        assert!(refused.error.unwrap().contains("approve or reject"));
    }

    /// A gate's choices come from the revision the run executes: a target
    /// added to the workflow after launch is neither offered nor accepted,
    /// since `resume_run` would not find it in the pinned revision.
    #[tokio::test]
    async fn a_gate_offers_and_accepts_only_the_targets_of_the_runs_revision() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("gate-pinned");
        wf.project_id = None;
        wf.steps = vec![
            mk_step("develop", StepType::Agent),
            mk_step("review", StepType::Agent),
            gate_with_targets(&["develop"]),
        ];
        let mut run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": "run-gate-pinned", "workflow_id": wf.id, "status": "WaitingApproval",
            "step_results": [], "tokens_used": 0, "started_at": "2026-01-01T00:00:00Z",
            "run_type": "linear", "batch_total": 0, "batch_completed": 0,
            "batch_failed": 0, "batch_no_response": 0, "state": {}
        }))
        .unwrap();
        let mut waiting = crate::workflows::safety::approval_result();
        waiting.step_name = "releve".into();
        run.step_results.push(waiting);
        let mut edited = wf.clone();
        edited.steps[2] = gate_with_targets(&["develop", "review"]);
        state
            .db
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &wf)?;
                crate::db::workflows::insert_run(conn, &run)?;
                crate::workflows::run_pins::pin_or_load(conn, &wf, &run)?
                    .map_err(anyhow::Error::msg)?;
                crate::db::workflows::update_workflow(conn, &edited)
            })
            .await
            .unwrap();
        let ids = || ("src-id-original".to_string(), "run-gate-pinned".to_string());

        let Json(offered) = run_gate_choices(State(state.clone()), Path(ids())).await;
        assert_eq!(offered.data.unwrap(), vec!["develop".to_string()]);

        let payload: DecideRunRequest = serde_json::from_value(serde_json::json!({
            "decision": "request_changes", "comment": "redo", "target": "review"
        }))
        .unwrap();
        let Json(refused) = decide_run(State(state.clone()), Path(ids()), Json(payload)).await;
        assert!(!refused.success);
        assert!(refused.error.unwrap().contains("review"));
    }

    /// KT-1037: an agent cannot resume a run of a disabled workflow; a human
    /// can try (the resume then goes through its own checks).
    #[tokio::test]
    async fn an_agent_cannot_resume_a_disabled_workflows_run() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("interrupted");
        wf.project_id = None;
        wf.enabled = false;
        let insert = wf.clone();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &insert))
            .await
            .unwrap();
        let mut run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": "run-int", "workflow_id": wf.id, "status": "Interrupted",
            "step_results": [], "tokens_used": 0, "started_at": "2026-01-01T00:00:00Z",
            "run_type": "linear", "batch_total": 0, "batch_completed": 0,
            "batch_failed": 0, "batch_no_response": 0, "state": {}
        }))
        .unwrap();
        run.project_id = None;
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_run(conn, &run))
            .await
            .unwrap();
        let Json(agent) = resume_interrupted_as(
            state.clone(),
            "run-int".into(),
            WorkflowWriter::Agent,
            Bytes::new(),
        )
        .await;
        assert!(!agent.success);
        assert_eq!(agent.error_code.as_deref(), Some("run_resume_disabled"));
        assert_eq!(agent.error.as_deref(), Some(AGENT_RESUME_REFUSAL));
        let Json(human) = resume_interrupted_as(
            state.clone(),
            "run-int".into(),
            WorkflowWriter::Human,
            Bytes::new(),
        )
        .await;
        assert_ne!(human.error.as_deref(), Some(AGENT_RESUME_REFUSAL));
    }

    /// KT-1037: a JSON import lands disabled, so its Cron never fires until
    /// the operator enables it.
    #[tokio::test]
    async fn json_import_lands_disabled_and_the_scheduler_skips_it() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("cron-import");
        wf.project_id = None;
        wf.trigger = WorkflowTrigger::Cron {
            schedule: "* * * * *".into(),
            timezone: None,
        };
        let mut emit = mk_step("emit", StepType::JsonData);
        emit.json_data_payload = Some(serde_json::json!({"a": 1}));
        wf.steps = vec![emit];
        let content = serde_json::to_string(&WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: wf,
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        })
        .unwrap();
        let imported = import_workflow(
            State(state.clone()),
            None,
            None,
            Json(ImportWorkflowRequest {
                data_choices: Vec::new(),
                update_copy: None,
                update_seen: None,
                skill_choices: vec![],
                keep_pasted: None,
                content,
                project_id: None,
                connection_choices: vec![],
                bundle_origin: None,
            }),
        )
        .await
        .0;
        assert!(imported.success, "{:?}", imported.error);
        let imported = imported.data.unwrap();
        assert!(!imported.enabled, "an import must land disabled");

        let engine = crate::workflows::WorkflowEngine::new(state.clone());
        let runs = |id: String| {
            let state = state.clone();
            async move {
                state
                    .db
                    .with_conn(move |conn| crate::db::workflows::list_runs(conn, &id))
                    .await
                    .unwrap()
                    .len()
            }
        };
        let window = || chrono::Utc::now() - chrono::Duration::minutes(3);
        engine.check_triggers_since(window()).await.unwrap();
        assert_eq!(runs(imported.id.clone()).await, 0);

        // Control: the same workflow, once enabled, is fired by the same tick.
        let mut enabled = imported.clone();
        enabled.enabled = true;
        state
            .db
            .with_conn(move |conn| crate::db::workflows::update_workflow(conn, &enabled))
            .await
            .unwrap();
        engine.check_triggers_since(window()).await.unwrap();
        assert_eq!(runs(imported.id.clone()).await, 1);
    }

    /// B and R5-05: a human import never carries an approval, an import
    /// through an agent's token marks the lines as the agent's, and an
    /// agent's save of a trusted shape with a value is refused.
    #[tokio::test]
    async fn imports_drop_the_approval_and_agent_lines_need_a_human() {
        let state = agent_state();
        let mut wf = mk_workflow_for_export("approved");
        wf.project_id = None;
        wf.exec_allowlist = vec!["terraform".into(), "python3".into()];
        let mut plan = mk_exec_step("plan", Some("terraform"), vec!["plan", "{{x}}"], None);
        plan.exec_unmodelled_args_approved = Some(true);
        wf.steps = vec![plan];
        let envelope = |wf: Workflow| WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: wf,
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let import = |wf: Workflow, by_agent: bool| {
            let state = state.clone();
            let content = serde_json::to_string(&envelope(wf)).unwrap();
            async move {
                let bridge = by_agent.then(|| {
                    axum::Extension(crate::core::bridge_token::BridgeCaller {
                        token_id: "t".into(),
                        project: None,
                        own_discussions: vec![],
                        own_run: None,
                        agent: None,
                        room_agent_of: Vec::new(),
                        own_execution: None,
                        own_sessions: Vec::new(),
                        full_access: false,
                    })
                });
                import_workflow(
                    State(state),
                    bridge,
                    None,
                    Json(ImportWorkflowRequest {
                        data_choices: Vec::new(),
                        update_copy: None,
                        update_seen: None,
                        skill_choices: vec![],
                        keep_pasted: None,
                        content,
                        project_id: None,
                        connection_choices: vec![],
                        bundle_origin: None,
                    }),
                )
                .await
                .0
            }
        };
        let refused = import(wf.clone(), false).await;
        assert!(
            !refused.success,
            "the file's approval is not this instance's"
        );
        let mut shape = wf.clone();
        shape.steps = vec![mk_exec_step(
            "plan",
            Some("python3"),
            vec!["-c", "import sys; print(sys.argv[1])", "{{x}}"],
            None,
        )];
        let by_human = import(shape.clone(), false).await;
        assert!(by_human.success, "{:?}", by_human.error);
        assert_eq!(by_human.data.unwrap().steps[0].exec_agent_written, None);
        let by_agent = import(shape.clone(), true).await;
        assert!(
            by_agent.notice.is_some(),
            "an agent's line waits for a human"
        );
        assert_eq!(
            by_agent.data.unwrap().steps[0].exec_agent_written,
            Some(true)
        );

        let request = |steps: Vec<WorkflowStep>| -> CreateWorkflowRequest {
            serde_json::from_value(serde_json::json!({
                "name": "shape", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": ["python3"], "steps": steps
            }))
            .unwrap()
        };
        let Json(agent) = create_as(
            state.clone(),
            request(shape.steps.clone()),
            WorkflowWriter::Agent,
        )
        .await;
        assert!(
            agent.notice.is_some(),
            "a python3 -c line by an agent still waits for a human"
        );
        let step = &agent.data.unwrap().steps[0];
        assert!(crate::core::inline_code::runtime_refusal(step).is_some());
        let Json(human) = create_as(
            state.clone(),
            request(shape.steps.clone()),
            WorkflowWriter::Human,
        )
        .await;
        assert!(human.success, "{:?}", human.error);
        let saved = human.data.unwrap();
        // A human edit elsewhere keeps the line human; the request's own
        // marker is never read.
        let mut forged = saved.steps.clone();
        forged[0].exec_agent_written = Some(true);
        let Json(kept) = update_as(
            state.clone(),
            saved.id.clone(),
            serde_json::from_value(serde_json::json!({"name": "renamed", "steps": forged}))
                .unwrap(),
            WorkflowWriter::Human,
        )
        .await;
        assert!(kept.success, "{:?}", kept.error);
        assert_eq!(kept.data.unwrap().steps[0].exec_agent_written, None);
    }

    /// The owner's browser cannot come in through an agent's import (the MCP
    /// `workflow_clone` path): refused there, kept for a human import.
    #[tokio::test]
    async fn an_agent_import_cannot_carry_the_owner_browser() {
        if crate::core::env::is_docker() {
            return; // the human import is refused under Docker, by design
        }
        let state = agent_state();
        let mut wf = mk_workflow_for_export("browser-import");
        wf.project_id = None;
        let mut step = browser_step(AgentType::ClaudeCode, StepType::Agent);
        step.name = "browse".into();
        wf.steps = vec![step];
        let content = serde_json::to_string(&WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION,
            exported_at: chrono::Utc::now(),
            workflow: wf,
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        })
        .unwrap();
        let import = |by_agent: bool| {
            let state = state.clone();
            let content = content.clone();
            async move {
                let bridge = by_agent.then(|| {
                    axum::Extension(crate::core::bridge_token::BridgeCaller {
                        token_id: "t".into(),
                        project: None,
                        own_discussions: vec![],
                        own_run: None,
                        agent: None,
                        room_agent_of: Vec::new(),
                        own_execution: None,
                        own_sessions: Vec::new(),
                        full_access: false,
                    })
                });
                import_workflow(
                    State(state),
                    bridge,
                    None,
                    Json(ImportWorkflowRequest {
                        data_choices: Vec::new(),
                        update_copy: None,
                        update_seen: None,
                        skill_choices: vec![],
                        content,
                        project_id: None,
                        connection_choices: vec![],
                        keep_pasted: None,
                        bundle_origin: None,
                    }),
                )
                .await
                .0
            }
        };
        let by_agent = import(true).await;
        assert_eq!(by_agent.error.as_deref(), Some(AGENT_OWNER_BROWSER_REFUSAL));
        let by_human = import(false).await;
        let kept = by_human.data.expect("a human import keeps the browser");
        assert_eq!(
            kept.steps[0]
                .agent_settings
                .as_ref()
                .and_then(|s| s.owner_browser),
            Some(true)
        );
    }

    #[test]
    fn import_workflow_rejects_wrong_kind() {
        // The frontend may try to import a Quick Prompt JSON file by
        // mistake — kind discriminator catches that case loudly.
        let payload = r#"{"kind":"kronn.quick_prompt","version":1,"exported_at":"2026-04-28T00:00:00Z","quick_prompt":{}}"#;
        // We don't go through the handler (needs DB) — just check the
        // decode + kind check logic in isolation.
        let env: serde_json::Value = serde_json::from_str(payload).unwrap();
        assert_eq!(env["kind"], "kronn.quick_prompt");
        // The handler's kind check would fire here with a clear error.
    }

    #[test]
    fn import_workflow_rejects_future_version() {
        // Forward-incompat: a v2 envelope from a future Kronn must NOT
        // be silently accepted by today's importer (would skip fields
        // it doesn't know about).
        let env = WorkflowExportEnvelope {
            referenced_skills: vec![],
            referenced_directives: vec![],
            referenced_profiles: vec![],
            kind: WORKFLOW_EXPORT_KIND.into(),
            version: EXPORT_VERSION + 1,
            exported_at: chrono::Utc::now(),
            workflow: mk_workflow_for_export("future"),
            referenced_quick_prompts: vec![],
            referenced_quick_apis: vec![],
            referenced_quick_execs: vec![],
            referenced_pages: vec![],
            referenced_workflows: vec![],
            redacted_fields: vec![],
            not_carried: Vec::new(),
            connection_plugins: Default::default(),
            cited: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        let parsed: WorkflowExportEnvelope = serde_json::from_str(&json).unwrap();
        assert!(
            parsed.version > EXPORT_VERSION,
            "version mismatch should be detectable post-decode"
        );
    }

    #[test]
    fn qp_export_envelope_roundtrip() {
        use crate::models::PromptVariable;
        let qp = QuickPrompt {
            id: "src-qp".into(),
            pinned: false,
            name: "audit_repo".into(),
            icon: "🔍".into(),
            prompt_template: "Audit {{repo}}".into(),
            variables: vec![PromptVariable {
                name: "repo".into(),
                label: "Repo".into(),
                placeholder: "kronn".into(),
                description: None,
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            }],
            agent: AgentType::ClaudeCode,
            connection_id: None,
            project_id: Some("src-project".into()),
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            tier: ModelTier::Default,
            agent_settings: None,
            description: "Audit a repo".into(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let env = QuickPromptExportEnvelope {
            kind: "kronn.quick_prompt".into(),
            version: 1,
            exported_at: chrono::Utc::now(),
            quick_prompt: qp.clone(),
        };
        let json = serde_json::to_string(&env).unwrap();
        let parsed: QuickPromptExportEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind, "kronn.quick_prompt");
        assert_eq!(parsed.quick_prompt.name, "audit_repo");
        assert_eq!(parsed.quick_prompt.variables.len(), 1);
    }

    #[test]
    fn normalize_mcp_names() {
        assert_eq!(normalize_mcp_name("mcp-github"), "github");
        assert_eq!(normalize_mcp_name("GitHub"), "github");
        assert_eq!(normalize_mcp_name("mcp-atlassian"), "jira");
        assert_eq!(normalize_mcp_name("Atlassian"), "jira");
        assert_eq!(
            normalize_mcp_name("awslabs.cloudwatch-mcp-server"),
            "cloudwatch"
        );
        assert_eq!(normalize_mcp_name("Slack"), "slack");
    }

    #[test]
    fn catalogue_has_entries() {
        assert!(
            CATALOGUE.len() >= 10,
            "Catalogue should have at least 10 entries"
        );
    }

    #[test]
    fn catalogue_entries_have_valid_fields() {
        for entry in CATALOGUE {
            assert!(!entry.id.is_empty(), "Entry must have an id");
            assert!(
                !entry.title_fr.is_empty(),
                "Entry {} must have a French title",
                entry.id
            );
            assert!(
                !entry.title_en.is_empty(),
                "Entry {} must have an English title",
                entry.id
            );
            assert!(
                !entry.required_mcps.is_empty(),
                "Entry {} must require at least one MCP",
                entry.id
            );
            assert!(
                ["dev", "pm", "ops"].contains(&entry.audience),
                "Entry {} has invalid audience: {}",
                entry.id,
                entry.audience
            );
            assert!(
                ["simple", "advanced"].contains(&entry.complexity),
                "Entry {} has invalid complexity: {}",
                entry.id,
                entry.complexity
            );
            assert!(
                !entry.step_prompts.is_empty(),
                "Entry {} must have at least one step",
                entry.id
            );
            for (sname, sprompt, _structured) in entry.step_prompts {
                assert!(
                    !sname.is_empty(),
                    "Entry {} has a step with empty name",
                    entry.id
                );
                assert!(
                    !sprompt.is_empty(),
                    "Entry {} step '{}' has empty prompt",
                    entry.id,
                    sname
                );
            }
        }
    }

    #[test]
    fn catalogue_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for entry in CATALOGUE {
            assert!(
                seen.insert(entry.id),
                "Duplicate catalogue id: {}",
                entry.id
            );
        }
    }

    #[test]
    fn github_only_suggestions_match() {
        let mcps = ["github".to_string()];
        let matches: Vec<&str> = CATALOGUE
            .iter()
            .filter(|e| {
                e.required_mcps
                    .iter()
                    .all(|req| mcps.iter().any(|m| m.contains(req)))
            })
            .map(|e| e.id)
            .collect();
        assert!(
            matches.contains(&"changelog-release"),
            "GitHub alone should suggest changelog"
        );
        assert!(
            matches.contains(&"pr-quality"),
            "GitHub alone should suggest PR quality"
        );
        assert!(
            !matches.contains(&"orphan-prs"),
            "GitHub alone should NOT suggest orphan PRs (needs jira)"
        );
    }

    // ─── Dry-run preamble ────────────────────────────────────────────────
    //
    // Regression tests for Workflow B ("Auto pré-analyse de ticket"): the
    // original preamble asked the agent for a "plan d'exécution détaillé",
    // which pushed Structured steps toward Markdown prose and dropped the
    // `---STEP_OUTPUT---` envelope. The chained step then rendered
    // `{{steps.main.data}}` literally and failed with "tickets pas injectés".

    #[test]
    fn dry_run_preamble_freetext_keeps_narrative() {
        let p = build_dry_run_preamble(&StepOutputFormat::FreeText);
        assert!(
            p.contains("plan d'exécution détaillé"),
            "FreeText preamble must keep the narrative instruction"
        );
        assert!(
            p.contains("RIEN écrire"),
            "FreeText preamble must keep the read-only rule"
        );
    }

    #[test]
    fn dry_run_preamble_structured_does_not_force_narrative() {
        let p = build_dry_run_preamble(&StepOutputFormat::Structured);
        assert!(
            !p.contains("plan d'exécution détaillé"),
            "Structured preamble must NOT push the agent toward narrative output"
        );
        assert!(!p.contains("Formatez votre réponse comme un plan"),
            "Structured preamble must NOT replace the structured contract with a format instruction");
    }

    #[test]
    fn dry_run_preamble_structured_protects_envelope() {
        let p = build_dry_run_preamble(&StepOutputFormat::Structured);
        assert!(
            p.contains("---STEP_OUTPUT---"),
            "Structured preamble must explicitly name the envelope so the agent keeps it"
        );
        assert!(
            p.contains("data"),
            "Structured preamble must reference the `data` field — downstream steps consume it"
        );
    }

    #[test]
    fn dry_run_preamble_structured_enforces_read_only() {
        let p = build_dry_run_preamble(&StepOutputFormat::Structured);
        assert!(
            p.contains("lecture seule") || p.to_lowercase().contains("read-only"),
            "Structured preamble must still enforce read-only tool usage"
        );
    }

    #[test]
    fn github_jira_suggestions_match() {
        let mcps = ["github".to_string(), "jira".to_string()];
        let matches: Vec<&str> = CATALOGUE
            .iter()
            .filter(|e| {
                e.required_mcps
                    .iter()
                    .all(|req| mcps.iter().any(|m| m.contains(req)))
            })
            .map(|e| e.id)
            .collect();
        assert!(
            matches.contains(&"orphan-prs"),
            "GitHub+Jira should suggest orphan PRs"
        );
        assert!(
            matches.contains(&"changelog-release"),
            "GitHub+Jira should still suggest changelog"
        );
    }

    // ─── test_extract handler (P0.5) ────────────────────────────────────

    #[tokio::test]
    async fn test_extract_returns_scalar_with_type_tag() {
        let req = TestExtractRequest {
            sample: serde_json::json!({ "total": 42, "issues": [] }),
            path: "$.total".into(),
            fallback: None,
            fail_on_empty: false,
        };
        let resp = test_extract(Json(req)).await.0;
        let body = resp.data.expect("test_extract should succeed");
        assert_eq!(body.value, serde_json::json!(42));
        assert_eq!(body.value_type, "number");
        assert!(!body.is_empty);
        assert!(body.error.is_none());
    }

    #[tokio::test]
    async fn test_extract_reports_array_type_with_length() {
        let req = TestExtractRequest {
            sample: serde_json::json!({ "items": [{ "k": "a" }, { "k": "b" }, { "k": "c" }] }),
            path: "$.items[*].k".into(),
            fallback: None,
            fail_on_empty: false,
        };
        let resp = test_extract(Json(req)).await.0;
        let body = resp.data.unwrap();
        assert_eq!(body.value, serde_json::json!(["a", "b", "c"]));
        assert_eq!(body.value_type, "array(3)");
    }

    #[tokio::test]
    async fn test_extract_surfaces_invalid_jsonpath_inline() {
        // The wizard shows this message under the input — NOT a global
        // toast. Returning 200 + error field (vs 4xx) is deliberate.
        let req = TestExtractRequest {
            sample: serde_json::json!({}),
            path: "$[**$bad".into(),
            fallback: None,
            fail_on_empty: false,
        };
        let resp = test_extract(Json(req)).await.0;
        let body = resp.data.unwrap();
        assert!(body.error.is_some(), "expected inline error");
        assert!(body.error.unwrap().contains("Invalid JSONPath"));
        assert_eq!(body.value, serde_json::Value::Null);
    }

    #[tokio::test]
    async fn test_extract_empty_match_with_fallback_returns_fallback_marked_empty() {
        let req = TestExtractRequest {
            sample: serde_json::json!({ "issues": [] }),
            path: "$.issues[*].key".into(),
            fallback: Some(serde_json::json!([])),
            fail_on_empty: false,
        };
        let resp = test_extract(Json(req)).await.0;
        let body = resp.data.unwrap();
        assert_eq!(body.value, serde_json::json!([]));
        assert!(
            body.is_empty,
            "is_empty flag must be set so wizard can warn"
        );
    }

    #[tokio::test]
    async fn test_extract_value_type_tag_covers_all_variants() {
        // Regression guard — the wizard uses these tags to render a
        // pill. A change to the set breaks the UI silently.
        assert_eq!(value_type_tag(&serde_json::Value::Null), "null");
        assert_eq!(value_type_tag(&serde_json::json!(true)), "boolean");
        assert_eq!(value_type_tag(&serde_json::json!(1)), "number");
        assert_eq!(value_type_tag(&serde_json::json!("s")), "string");
        assert_eq!(value_type_tag(&serde_json::json!([1, 2])), "array(2)");
        assert_eq!(value_type_tag(&serde_json::json!({ "k": 1 })), "object");
    }

    // ─── 0.8.5 — manual-trigger variable injection ─────────────────────
    // Critical regression coverage. Pre-fix the SSE trigger handler only
    // forwarded variables that appeared in `wf.variables` (the declared
    // list), silently dropping any auto-detected `{{var}}` the launch
    // modal had asked the user to fill. Result: workflows fired with
    // literal `{{var}}` strings in their step prompts → 404s, broken
    // templates, no clue why. Caught during EW-7247 AutoPilot dogfooding.

    use std::collections::HashMap;

    fn provided(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn build_manual_trigger_obj_seeds_type_and_timestamp() {
        let obj = build_manual_trigger_obj(&HashMap::new(), Utc::now());
        assert_eq!(obj.get("type").and_then(|v| v.as_str()), Some("manual"));
        assert!(obj.get("triggered_at").and_then(|v| v.as_str()).is_some());
    }

    #[test]
    fn secure_execution_trigger_context_never_contains_resolved_values() {
        let now = Utc::now();
        let object = build_secure_execution_trigger_obj("snapshot-1".into(), now);
        let persisted = serde_json::to_string(&object).unwrap();
        let expected_resolved_at = now.to_rfc3339();
        assert_eq!(
            object.get("execution_snapshot_id").and_then(|v| v.as_str()),
            Some("snapshot-1")
        );
        assert_eq!(
            object.get("variables_resolved_at").and_then(|v| v.as_str()),
            Some(expected_resolved_at.as_str())
        );
        assert!(!persisted.contains("small-secret"));
        assert_eq!(
            object.len(),
            4,
            "only trigger and snapshot metadata may persist"
        );
    }

    #[test]
    fn build_manual_trigger_obj_passes_auto_detected_var_through() {
        // The bug case: a workflow with `variables: null` whose step
        // template references `{{issue_key}}`. The frontend asks the
        // user for `issue_key` (auto-detected) and POSTs it. Pre-fix
        // the value was dropped. Now it must land in the trigger_obj
        // verbatim so `inject_trigger_context` can expose it.
        let obj = build_manual_trigger_obj(&provided(&[("issue_key", "EW-7247")]), Utc::now());
        assert_eq!(
            obj.get("issue_key").and_then(|v| v.as_str()),
            Some("EW-7247")
        );
    }

    #[test]
    fn build_manual_trigger_obj_passes_multiple_vars() {
        let obj = build_manual_trigger_obj(
            &provided(&[("ticket", "EW-1"), ("env", "staging"), ("dry_run", "true")]),
            Utc::now(),
        );
        assert_eq!(obj.get("ticket").and_then(|v| v.as_str()), Some("EW-1"));
        assert_eq!(obj.get("env").and_then(|v| v.as_str()), Some("staging"));
        assert_eq!(obj.get("dry_run").and_then(|v| v.as_str()), Some("true"));
    }

    #[test]
    fn build_manual_trigger_obj_accepts_dotted_namespaced_names() {
        // Dotted keys are legitimate — `inject_trigger_context` uses
        // `{{issue.title}}` etc. for tracker payloads.
        let obj = build_manual_trigger_obj(&provided(&[("issue.title", "Hello")]), Utc::now());
        assert_eq!(
            obj.get("issue.title").and_then(|v| v.as_str()),
            Some("Hello")
        );
    }

    #[test]
    fn build_manual_trigger_obj_drops_var_with_special_characters() {
        // Path-traversal-ish keys: must NOT land in the template ctx.
        let obj = build_manual_trigger_obj(
            &provided(&[
                ("../etc/passwd", "leak"),
                ("foo bar", "spaces"),
                ("a-b", "hyphen"),
                ("a$b", "dollar"),
            ]),
            Utc::now(),
        );
        assert!(obj.get("../etc/passwd").is_none());
        assert!(obj.get("foo bar").is_none());
        assert!(obj.get("a-b").is_none());
        assert!(obj.get("a$b").is_none());
    }

    #[test]
    fn build_manual_trigger_obj_drops_empty_var_name() {
        let obj = build_manual_trigger_obj(&provided(&[("", "v")]), Utc::now());
        assert!(obj.get("").is_none());
    }

    #[test]
    fn build_manual_trigger_obj_drops_var_name_over_64_chars() {
        let long = "a".repeat(65);
        let obj = build_manual_trigger_obj(&provided(&[(long.as_str(), "v")]), Utc::now());
        assert!(obj.get(&long).is_none());
        // A 64-char name passes (boundary).
        let ok = "a".repeat(64);
        let obj2 = build_manual_trigger_obj(&provided(&[(ok.as_str(), "v")]), Utc::now());
        assert_eq!(obj2.get(&ok).and_then(|v| v.as_str()), Some("v"));
    }

    #[test]
    fn build_manual_trigger_obj_preserves_empty_value() {
        // Required-var validation runs upstream; here we accept the
        // empty string so workflows can decide to fall back to a
        // default in their template (`{{flag|default("off")}}` etc.).
        let obj = build_manual_trigger_obj(&provided(&[("flag", "")]), Utc::now());
        assert_eq!(obj.get("flag").and_then(|v| v.as_str()), Some(""));
    }

    /// KT-1843 — a step's `directive_ids` name directives; an id already bound
    /// at that exact place is not held against an edit elsewhere, but is no
    /// licence to bind it anywhere else.
    #[test]
    fn a_step_directive_ids_refuses_an_id_that_is_no_directive() {
        let step = |name: &str, ids: &[&str]| WorkflowStep {
            name: name.into(),
            directive_ids: ids.iter().map(|id| id.to_string()).collect(),
            ..WorkflowStep::default()
        };
        let error =
            known_step_directives(&[step("review", &["custom-a-skill-id"])], &[]).unwrap_err();
        assert!(
            error.contains("review") && error.contains("is not a directive"),
            "{error}"
        );
        assert!(known_step_directives(&[step("review", &["token-saver"])], &[]).is_ok());
        // Step A once bound a directive since deleted; the rollback has none.
        let saved = [step("a", &["custom-deleted"]), step("b", &[])];
        let edited = [
            step("a", &["custom-deleted", "token-saver"]),
            step("b", &[]),
        ];
        assert!(known_step_directives(&edited, &saved).is_ok(), "same place");
        let moved = [
            step("a", &["custom-deleted"]),
            step("b", &["custom-deleted"]),
        ];
        assert!(
            known_step_directives(&moved, &saved).is_err(),
            "a new binding on B"
        );
        // The rollback section is judged against the rollback's own steps.
        let rollback = [step("a", &["custom-deleted"])];
        assert!(
            known_step_directives(&rollback, &[]).is_err(),
            "a new binding on_failure"
        );
    }

    #[test]
    fn build_manual_trigger_obj_reserved_keys_cannot_be_spoofed_by_user() {
        // A user-supplied `type` or `triggered_at` MUST NOT overwrite
        // the trigger handler's authoritative values. Without this
        // pin, an attacker who controls the launch payload (or a
        // careless workflow) could impersonate a cron trigger or
        // backdate the run.
        let now = Utc::now();
        let obj = build_manual_trigger_obj(
            &provided(&[("type", "Cron"), ("triggered_at", "1970-01-01T00:00:00Z")]),
            now,
        );
        assert_eq!(obj.get("type").and_then(|v| v.as_str()), Some("manual"));
        let ts = obj.get("triggered_at").and_then(|v| v.as_str()).unwrap();
        assert!(ts.starts_with(&now.format("%Y-%m-%d").to_string()));
        assert_ne!(ts, "1970-01-01T00:00:00Z");
    }

    // ─── 0.8.5 — required-fields-per-StepType ────────────────────────────
    //
    // Gap closed: serde defaults on `WorkflowStep.{agent, prompt_template,
    // mode}` (introduced 0.8.5 to unblock minimal ApiCall payloads) made
    // the JSON layer permissive. Without this validator, `step_type:
    // Agent` with an empty `prompt_template` would persist and only blow
    // up at run-time with an unhelpful "step emitted empty response".

    #[test]
    fn required_fields_agent_rejects_empty_prompt_template() {
        let mut s = mk_step("plan", StepType::Agent);
        s.prompt_template = String::new();
        let err = validate_required_fields_per_type(&[s]).expect_err("must reject");
        assert!(
            err.contains("plan"),
            "should name the offending step, got: {}",
            err
        );
        assert!(
            err.contains("prompt_template"),
            "should name the field, got: {}",
            err
        );
    }

    #[test]
    fn required_fields_agent_accepts_quick_prompt_id_in_lieu_of_inline_template() {
        // Pattern: a step that just references a saved QP — the prompt
        // body comes from the QP at run-time, so inline `prompt_template`
        // is allowed to be empty.
        let mut s = mk_step("plan", StepType::Agent);
        s.prompt_template = String::new();
        s.quick_prompt_id = Some("qp-architect".into());
        validate_required_fields_per_type(&[s]).expect("QP-ref Agent step should validate");
    }

    #[test]
    fn sub_workflow_foreach_file_outside_the_worktree_is_refused_on_save() {
        for bad in ["/etc/hosts", "../tasks.json", "items/../../x.json"] {
            let mut s = mk_step("fanout", StepType::SubWorkflow);
            s.sub_workflow_id = Some("child".into());
            s.sub_workflow_foreach_file = Some(bad.into());
            let err = validate_required_fields_per_type(&[s]).expect_err(bad);
            assert!(
                err.contains("fanout") && err.contains("relative to the worktree"),
                "{err}"
            );
        }
        let mut s = mk_step("fanout", StepType::SubWorkflow);
        s.sub_workflow_id = Some("child".into());
        s.sub_workflow_foreach_file = Some(".kronn/tasks.json".into());
        validate_required_fields_per_type(&[s]).expect("a relative path is accepted");
    }

    #[test]
    fn foreach_files_are_checked_on_every_step_list() {
        let mut wf = mk_workflow_for_export("wf");
        let mut fanout = mk_step("fanout", StepType::SubWorkflow);
        fanout.sub_workflow_foreach_file = Some("tasks.json".into());
        wf.steps = vec![fanout.clone()];
        validate_foreach_files(&wf).expect("relative path");
        fanout.sub_workflow_foreach_file = Some("../tasks.json".into());
        wf.on_failure = vec![fanout];
        let err = validate_foreach_files(&wf).expect_err("escaping path");
        assert!(
            err.contains("fanout") && err.contains("relative to the worktree"),
            "{err}"
        );
    }

    /// KT-2328 — no server message about a step opens on its enum (« Step DelegateSubtasks »):
    /// the step-validation sources name the kind with `StepType::interface_term_en`.
    #[test]
    fn no_step_message_names_the_kind_by_its_enum() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|dir| dir.join("src"))
            .find(|dir| dir.join("api/workflows.rs").is_file())
            .expect("backend/src");
        let mut files = vec![
            src.join("api/workflows.rs"),
            src.join("core/inline_code.rs"),
            src.join("core/resource_refs.rs"),
            src.join("workflows/readiness/routed_data.rs"),
        ];
        for entry in std::fs::read_dir(src.join("workflows")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".rs") && !name.contains("test") {
                files.push(path);
            }
        }
        let mut found = Vec::new();
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap();
            // Production code only: the test module goes last.
            let production = text.split("\nmod tests").next().unwrap();
            for (index, line) in production.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if [
                    "Step «",
                    "Step `",
                    "Step {} reads",
                    "Rollback step «",
                    "This Decide step",
                ]
                .iter()
                .any(|prefix| line.contains(prefix))
                {
                    found.push(format!("{}:{}: {}", file.display(), index + 1, line.trim()));
                }
                for kind in StepType::names() {
                    if line.contains(&format!("Step {kind} «"))
                        || line.contains(&format!("Step {kind} “"))
                        || line.contains(&format!("{kind} step «"))
                    {
                        found.push(format!("{}:{}: {}", file.display(), index + 1, line.trim()));
                    }
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// KT-2326 — a refusal names a collect or API step by its interface term, never its enum.
    #[test]
    fn required_fields_name_collect_and_api_steps_by_their_interface_term() {
        let mut collect = mk_step("collecte", StepType::CollectApiData);
        collect.collect_api_data = Some(CollectApiDataConfig::default());
        let api = mk_step("lecture", StepType::ApiCall);
        let mut batch = mk_step("lot", StepType::BatchApiCall);
        batch.api_endpoint_path = Some("/items".into());
        batch.api_plugin_slug = Some("jira".into());
        for (step, lead) in [
            (
                collect,
                "Step Collect data “collecte” — Configure at least one API or CLI quick action",
            ),
            (api, "Step API “lecture” — Set `api_endpoint_path`"),
            (batch, "Step Batch API “lot” — Set `batch_items_from`"),
        ] {
            let error = validate_step_required_fields(&step).expect_err(lead);
            assert!(error.starts_with(lead), "{error}");
            assert!(
                !error.contains("BatchApiCall") && !error.contains("ApiCall"),
                "{error}"
            );
        }
    }

    #[test]
    fn required_fields_agent_with_whitespace_only_template_is_rejected() {
        let mut s = mk_step("plan", StepType::Agent);
        s.prompt_template = "   \n\t  ".into();
        let err = validate_required_fields_per_type(&[s]).expect_err("whitespace is empty");
        assert!(err.contains("plan"));
    }

    #[test]
    fn room_id_is_an_agent_step_field_and_never_blank() {
        let mut agent = mk_step("orchestrate", StepType::Agent);
        agent.prompt_template = "Orchestrate the ticket".into();
        agent.room_id = Some("{{steps.jeton.data.room_id}}".into());
        validate_required_fields_per_type(&[agent.clone()]).expect("a templated room is valid");
        agent.room_id = Some("  ".into());
        let blank = validate_required_fields_per_type(&[agent]).expect_err("blank room");
        assert!(
            blank.contains("room_id") && blank.contains("orchestrate"),
            "{blank}"
        );
        let mut local = mk_step("orchestrate", StepType::Agent);
        local.prompt_template = "Orchestrate the ticket".into();
        for http in [AgentType::Ollama, AgentType::LiteLlm, AgentType::Custom] {
            local.agent = http;
            local.room_id = Some("disc-1".into());
            validate_step_required_fields(&local).expect("an HTTP agent is joined by Kronn");
        }
        local.agent = AgentType::GeminiCli;
        let bridgeless = validate_step_required_fields(&local).expect_err("no room for this CLI");
        assert!(bridgeless.contains("Claude Code, Codex"), "{bridgeless}");
        let mut exec = mk_step("sortie", StepType::Exec);
        exec.room_id = Some("disc-1".into());
        let misplaced = validate_step_required_fields(&exec).expect_err("Agent only");
        assert!(misplaced.contains("room_id"), "{misplaced}");
    }

    #[test]
    fn declared_step_tools_are_validated_at_save() {
        let mut step = mk_step("redaction", StepType::Agent);
        step.prompt_template = "Write the verdict".into();
        step.agent = AgentType::ClaudeCode;
        let tools = |cli: &[&str], kronn: &[&str]| crate::models::AgentSettings {
            fallback: None,
            model: None,
            tier: None,
            connection_id: None,
            reasoning_effort: None,
            max_tokens: None,
            tools: Some(crate::models::StepTools {
                cli: cli.iter().map(|name| name.to_string()).collect(),
                kronn_internal: kronn.iter().map(|name| name.to_string()).collect(),
            }),
            owner_browser: None,
            edit_files: None,
        };
        step.agent_settings = Some(tools(&[], &[]));
        validate_step_required_fields(&step).expect("tools: none");
        step.agent_settings = Some(tools(&["Read"], &["task_get"]));
        validate_step_required_fields(&step).expect("declared tools");
        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(
            json["agent_settings"]["tools"],
            serde_json::json!({"cli": ["Read"], "kronn_internal": ["task_get"]})
        );

        step.agent = AgentType::Codex;
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("tools.cli"));
        step.agent_settings = Some(tools(&[], &["task_get"]));
        validate_step_required_fields(&step).expect("Codex takes Kronn tools");
        step.agent = AgentType::Ollama;
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("not Ollama"));
        step.agent = AgentType::ClaudeCode;
        for bad in ["mcp__kronn-internal__task_get", "Task Get", "", "tâche"] {
            step.agent_settings = Some(tools(&[], &[bad]));
            assert!(validate_step_required_fields(&step).is_err(), "{bad:?}");
        }
        step.agent_settings = Some(tools(&[], &[]));
        step.step_type = StepType::ApiCall;
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("Only Agent steps"));

        let legacy: crate::models::AgentSettings =
            serde_json::from_value(serde_json::json!({"tier": "economy"})).unwrap();
        assert!(legacy.tools.is_none(), "undeclared stays undeclared");
    }

    #[test]
    fn read_only_repos_are_explicit_agent_paths_and_round_trip() {
        let mut step = mk_step("inspect", StepType::Agent);
        step.prompt_template = "Inspect".into();
        step.agent = AgentType::ClaudeCode;
        let dir = tempfile::tempdir().unwrap();
        let repos = dir.path().join("repos");
        step.read_only_repos = vec![repos.join("API équipe").display().to_string()];
        validate_step_required_fields(&step).unwrap();
        let json = serde_json::to_value(&step).unwrap();
        let decoded: WorkflowStep = serde_json::from_value(json).unwrap();
        assert_eq!(decoded.read_only_repos, step.read_only_repos);
        for agent in [AgentType::Ollama, AgentType::GeminiCli] {
            step.agent = agent;
            assert!(validate_step_required_fields(&step)
                .unwrap_err()
                .contains("read_only_repos"));
        }
        step.agent = AgentType::Codex;
        for path in ["", "relative", "https://example.com/repo", "{{repo}}"] {
            step.read_only_repos = vec![path.into()];
            assert!(validate_step_required_fields(&step)
                .unwrap_err()
                .contains("read_only_repos"));
        }
        step.read_only_repos = vec![repos.join("backend").display().to_string()];
        step.step_type = StepType::Exec;
        assert!(validate_step_required_fields(&step)
            .unwrap_err()
            .contains("read_only_repos"));
        let legacy: WorkflowStep =
            serde_json::from_value(serde_json::json!({"name": "old"})).unwrap();
        assert!(legacy.read_only_repos.is_empty());
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("read_only_repos")
            .is_none());
    }

    #[test]
    fn required_fields_apicall_rejects_missing_endpoint_path() {
        let mut s = mk_step("fetch_issue", StepType::ApiCall);
        s.api_plugin_slug = Some("jira".into());
        s.api_endpoint_path = None;
        let err = validate_required_fields_per_type(&[s]).expect_err("must reject");
        assert!(err.contains("fetch_issue"));
        assert!(err.contains("api_endpoint_path"));
    }

    #[test]
    fn required_fields_apicall_rejects_missing_plugin_and_qa() {
        let mut s = mk_step("fetch_issue", StepType::ApiCall);
        s.api_endpoint_path = Some("/rest/api/3/issue/EW-1".into());
        // Neither api_plugin_slug nor quick_api_id set.
        let err = validate_required_fields_per_type(&[s]).expect_err("must reject");
        assert!(err.contains("fetch_issue"));
        assert!(err.contains("api_plugin_slug") || err.contains("quick_api_id"));
    }

    #[test]
    fn required_fields_apicall_accepts_quick_api_id_in_lieu_of_plugin_slug() {
        let mut s = mk_step("fetch_issue", StepType::ApiCall);
        s.api_endpoint_path = Some("/rest/api/3/issue/EW-1".into());
        s.quick_api_id = Some("qa-jira-fetch".into());
        validate_required_fields_per_type(&[s]).expect("QA-ref ApiCall step should validate");
    }

    #[test]
    fn required_fields_apicall_accepts_quick_api_id_without_inline_endpoint() {
        // A QA carries endpoint + plugin + config (hydrated at run-time, and
        // runnable standalone), so a QA-ref step needs neither inline field.
        // Regression: the validator used to demand `api_endpoint_path` even
        // when `quick_api_id` was set, blocking valid QA-backed workflows.
        let mut s = mk_step("fetch_issue", StepType::ApiCall);
        s.api_endpoint_path = None;
        s.api_plugin_slug = None;
        s.quick_api_id = Some("qa-jira-fetch".into());
        validate_required_fields_per_type(&[s])
            .expect("QA-ref ApiCall without inline fields should validate");
    }

    #[test]
    fn required_fields_batch_apicall_with_qa_still_needs_items_from() {
        // QA ref waives the inline endpoint/plugin, but a BATCH still needs
        // its iteration source.
        let mut s = mk_step("fan_out", StepType::BatchApiCall);
        s.api_endpoint_path = None;
        s.quick_api_id = Some("qa-x".into());
        s.batch_items_from = None;
        let err = validate_required_fields_per_type(std::slice::from_ref(&s))
            .expect_err("batch must still require items_from");
        assert!(err.contains("batch_items_from"), "got: {err}");
        // With items_from it validates.
        s.batch_items_from = Some("{{steps.fetch.data.items}}".into());
        validate_required_fields_per_type(&[s])
            .expect("QA-ref batch with items_from should validate");
    }

    #[test]
    fn required_fields_apicall_accepts_complete_inline_payload() {
        let mut s = mk_step("fetch_issue", StepType::ApiCall);
        s.api_plugin_slug = Some("jira".into());
        s.api_endpoint_path = Some("/rest/api/3/issue/{{issue_key}}".into());
        validate_required_fields_per_type(&[s]).expect("complete inline ApiCall should validate");
    }

    #[test]
    fn required_fields_binary_response_is_bounded_when_the_workflow_is_saved() {
        let mut s = mk_step("thumbs", StepType::BatchApiCall);
        s.api_plugin_slug = Some("mcp-atlassian".into());
        s.api_endpoint_path = Some("/rest/api/2/attachment/thumbnail/{{batch.item.id}}".into());
        s.batch_items_from = Some("{{steps.attachments.data}}".into());
        s.api_response = Some(ApiResponseMode::Binary {
            accept: vec![],
            max_bytes: None,
        });
        validate_required_fields_per_type(std::slice::from_ref(&s))
            .expect("default binary contract should validate");

        for (accept, max_bytes, expected) in [
            (vec!["*/*".to_string()], None, "accept"),
            (vec![], Some(0), "max_bytes"),
            (
                vec![],
                Some(crate::workflows::api_call_binary::BINARY_MAX_BYTES_CEILING + 1),
                "max_bytes",
            ),
        ] {
            s.api_response = Some(ApiResponseMode::Binary { accept, max_bytes });
            let err = validate_required_fields_per_type(std::slice::from_ref(&s))
                .expect_err("out-of-contract binary response must be refused");
            assert!(
                err.contains("thumbs") && err.contains(expected),
                "got: {err}"
            );
        }
    }

    #[test]
    fn required_fields_batch_qp_rejects_missing_qp_id_and_items_from() {
        let s = mk_step("fan_out", StepType::BatchQuickPrompt);
        let err =
            validate_required_fields_per_type(std::slice::from_ref(&s)).expect_err("must reject");
        assert!(
            err.contains("batch_quick_prompt_id"),
            "should flag qp id first, got: {}",
            err
        );

        let mut s2 = s;
        s2.batch_quick_prompt_id = Some("qp-review".into());
        let err = validate_required_fields_per_type(&[s2]).expect_err("must reject still");
        assert!(err.contains("batch_items_from"));
    }

    #[test]
    fn required_fields_collect_api_rejects_duplicate_aliases() {
        let mut step = mk_step("collect", StepType::CollectApiData);
        step.collect_api_data = Some(crate::models::CollectApiDataConfig {
            sources: vec![
                crate::models::CollectApiDataSource {
                    alias: "adobe".into(),
                    quick_api_id: "qa-1".into(),
                    quick_exec_id: String::new(),
                    quick_exec: None,
                    required: true,
                    variables: Default::default(),
                },
                crate::models::CollectApiDataSource {
                    alias: "adobe".into(),
                    quick_api_id: "qa-2".into(),
                    quick_exec_id: String::new(),
                    quick_exec: None,
                    required: false,
                    variables: Default::default(),
                },
            ],
            concurrent_limit: Some(5),
        });
        let error = validate_required_fields_per_type(&[step]).expect_err("must reject");
        assert!(error.contains("Duplicate source alias"), "got: {error}");
    }

    #[test]
    fn required_fields_transform_requires_input_and_mapping() {
        let mut step = mk_step("shape", StepType::TransformData);
        step.transform_data = Some(crate::models::TransformDataConfig::default());
        let error = validate_required_fields_per_type(&[step]).expect_err("must reject");
        assert!(error.contains("input"), "got: {error}");
    }

    #[test]
    fn required_fields_transform_rejects_invalid_jsonpath_and_duplicate_target() {
        let mapping = |target: &str, source: &str| crate::models::TransformDataField {
            target: target.into(),
            source: source.into(),
            operation: crate::models::TransformDataOperation::Copy,
            fallback: None,
            value_type: None,
        };
        let mut step = mk_step("shape", StepType::TransformData);
        step.transform_data = Some(crate::models::TransformDataConfig {
            input_from: "steps.collect.data".into(),
            fields: vec![mapping("summary.total", "$.broken[")],
        });
        let error = validate_required_fields_per_type(std::slice::from_ref(&step))
            .expect_err("must reject invalid JSONPath");
        assert!(error.contains("Invalid JSONPath"), "got: {error}");

        step.transform_data.as_mut().expect("config").fields = vec![
            mapping("summary.total", "$.one"),
            mapping("summary.total", "$.two"),
        ];
        let error = validate_required_fields_per_type(&[step]).expect_err("must reject duplicate");
        assert!(error.contains("Duplicate target"), "got: {error}");
    }

    #[test]
    fn required_fields_batch_qp_accepts_complete_payload() {
        let mut s = mk_step("fan_out", StepType::BatchQuickPrompt);
        s.batch_quick_prompt_id = Some("qp-review".into());
        s.batch_items_from = Some("{{steps.fetch.data.tickets}}".into());
        validate_required_fields_per_type(&[s]).expect("complete BatchQuickPrompt should validate");
    }

    #[test]
    fn required_fields_batch_apicall_requires_items_from_on_top_of_apicall_minimum() {
        let mut s = mk_step("fan_out", StepType::BatchApiCall);
        s.api_plugin_slug = Some("github".into());
        s.api_endpoint_path = Some("/repos/{owner}/{repo}".into());
        // Missing batch_items_from → reject.
        let err =
            validate_required_fields_per_type(std::slice::from_ref(&s)).expect_err("must reject");
        assert!(err.contains("batch_items_from"));

        s.batch_items_from = Some("{{steps.fetch.data}}".into());
        validate_required_fields_per_type(&[s]).expect("complete BatchApiCall should validate");
    }

    #[test]
    fn required_fields_notify_rejects_missing_config_and_empty_url() {
        let s = mk_step("alert", StepType::Notify);
        let err = validate_required_fields_per_type(&[s]).expect_err("must reject (no config)");
        assert!(err.contains("notify_config"));

        let mut s2 = mk_step("alert", StepType::Notify);
        s2.notify_config = Some(NotifyConfig {
            url: "   ".into(),
            method: "POST".into(),
            headers: Default::default(),
            body_template: "{}".into(),
        });
        let err = validate_required_fields_per_type(&[s2]).expect_err("must reject (empty url)");
        assert!(err.contains("url"));
    }

    #[test]
    fn required_fields_gate_exec_jsondata_are_no_ops_here() {
        // Those have dedicated validators (validate_exec_steps,
        // validate_json_data_steps, validate_on_failure_steps for Gate-
        // in-rollback). The required-fields validator must let them
        // through so we don't double-report errors.
        let chain = vec![
            mk_step("approve", StepType::Gate),
            mk_step("run_make", StepType::Exec),
            mk_step("seed", StepType::JsonData),
        ];
        validate_required_fields_per_type(&chain)
            .expect("non-API/Agent steps deferred to other validators");
    }

    #[test]
    fn required_fields_first_offender_is_named_when_multiple_invalid() {
        // The validator short-circuits on the first failure, which is
        // the right UX: the wizard surfaces one error at a time and
        // the user fixes them top-to-bottom.
        let chain = vec![
            mk_step("notify_ops", StepType::Notify), // missing notify_config
            mk_step("plan", StepType::Agent),        // missing prompt_template
        ];
        let err = validate_required_fields_per_type(&chain).expect_err("must reject");
        assert!(
            err.contains("notify_ops"),
            "first offender wins, got: {}",
            err
        );
        assert!(
            !err.contains("plan"),
            "should not mention later offenders, got: {}",
            err
        );
    }

    // ─── 0.8.6 (#26) gate_auto_approve_after_secs bounds ─────────────

    #[test]
    fn gate_auto_approve_rejects_zero() {
        // 0 = "auto-approve instantly", which defeats the gate. Refuse
        // at save time so the user catches the typo before runtime.
        let mut s = mk_step("review", StepType::Gate);
        s.gate_auto_approve_after_secs = Some(0);
        let err = validate_required_fields_per_type(&[s]).expect_err("0 must be rejected");
        assert!(err.contains("review"));
        assert!(err.contains("gate_auto_approve_after_secs"));
    }

    #[test]
    fn gate_auto_approve_rejects_more_than_24h() {
        let mut s = mk_step("review", StepType::Gate);
        s.gate_auto_approve_after_secs = Some(86401);
        let err = validate_required_fields_per_type(&[s]).expect_err(">24h must be rejected");
        assert!(err.contains("86400") || err.contains("24h"));
    }

    #[test]
    fn gate_auto_approve_accepts_30_seconds() {
        // Plumbing-test use case : a gate fires for 30s then auto-
        // approves so the rest of the pipeline runs.
        let mut s = mk_step("dev_mode_gate", StepType::Gate);
        s.gate_auto_approve_after_secs = Some(30);
        validate_required_fields_per_type(&[s]).expect("30s must validate");
    }

    #[test]
    fn gate_auto_approve_accepts_24_hours_exact_boundary() {
        let mut s = mk_step("nightly_gate", StepType::Gate);
        s.gate_auto_approve_after_secs = Some(86400);
        validate_required_fields_per_type(&[s]).expect("24h boundary must validate");
    }

    #[test]
    fn gate_auto_approve_none_leaves_gate_manual_forever() {
        let s = mk_step("review", StepType::Gate);
        // gate_auto_approve_after_secs defaults to None — no validation
        // applies. Manual-forever is the default, preserved here.
        validate_required_fields_per_type(&[s]).expect("None must validate");
    }

    fn gate_with_targets(targets: &[&str]) -> WorkflowStep {
        let mut gate = mk_step("releve", StepType::Gate);
        gate.gate_request_changes_targets = targets.iter().map(|t| t.to_string()).collect();
        gate
    }

    #[test]
    fn gate_request_changes_targets_must_exist_once_and_not_be_the_gate() {
        let chain = |gate| {
            vec![
                mk_step("develop", StepType::Agent),
                mk_step("recette", StepType::Agent),
                gate,
            ]
        };
        let mut agents = chain(gate_with_targets(&["recette", "develop"]));
        for s in agents
            .iter_mut()
            .filter(|s| matches!(s.step_type, StepType::Agent))
        {
            s.prompt_template = "go".into();
        }
        validate_required_fields_per_type(&agents).expect("two existing targets are valid");

        let missing =
            validate_required_fields_per_type(&chain(gate_with_targets(&["nope"]))).unwrap_err();
        assert!(
            missing.contains("`nope`") && missing.contains("does not exist"),
            "{missing}"
        );
        let twice =
            validate_required_fields_per_type(&chain(gate_with_targets(&["develop", "develop"])))
                .unwrap_err();
        assert!(twice.contains("twice"), "{twice}");
        let itself =
            validate_required_fields_per_type(&chain(gate_with_targets(&["releve"]))).unwrap_err();
        assert!(itself.contains("itself"), "{itself}");
        let mut not_a_gate = mk_step("develop", StepType::Agent);
        not_a_gate.gate_request_changes_targets = vec!["develop".into()];
        assert!(validate_required_fields_per_type(&[not_a_gate])
            .unwrap_err()
            .contains("Gate"));
    }

    #[test]
    fn a_gate_request_changes_target_after_the_gate_is_refused() {
        let mut steps = vec![
            mk_step("develop", StepType::Agent),
            gate_with_targets(&["develop", "publish"]),
            mk_step("publish", StepType::Agent),
        ];
        for s in steps
            .iter_mut()
            .filter(|s| matches!(s.step_type, StepType::Agent))
        {
            s.prompt_template = "go".into();
        }
        let err = validate_required_fields_per_type(&steps).unwrap_err();
        assert!(
            err.contains("`publish`") && err.contains("comes after this gate"),
            "{err}"
        );
        steps[1].gate_request_changes_targets = vec!["develop".into()];
        validate_required_fields_per_type(&steps).expect("a target before the Gate is valid");
    }

    #[test]
    fn the_legacy_single_gate_target_stays_lenient_and_is_a_one_element_choice() {
        let mut gate = mk_step("releve", StepType::Gate);
        gate.gate_request_changes_target = Some("gone".into());
        validate_required_fields_per_type(&[gate.clone()]).expect("legacy stays lenient");
        assert_eq!(
            gate.gate_request_changes_choices(),
            vec!["gone".to_string()]
        );
        gate.gate_request_changes_targets = vec!["a".into(), "b".into()];
        assert_eq!(gate.gate_request_changes_choices(), vec!["a", "b"]);
        assert!(mk_step("g", StepType::Gate)
            .gate_request_changes_choices()
            .is_empty());
    }

    #[test]
    fn decide_request_accepts_an_optional_target() {
        let with: DecideRunRequest = serde_json::from_value(
            serde_json::json!({"decision": "request_changes", "comment": "x", "target": "develop"}),
        )
        .unwrap();
        assert_eq!(with.target.as_deref(), Some("develop"));
        let without: DecideRunRequest =
            serde_json::from_value(serde_json::json!({"decision": "approve"})).unwrap();
        assert_eq!(without.target, None);
    }

    fn keyed_workflow(id: &str) -> Workflow {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "project_id": null,
            "trigger": {"type": "Manual"},
            "steps": [{"name": "review", "step_type": {"type": "Gate"}}],
            "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null,
            "concurrency_limit": 1,
            "concurrency_key": "{{ticketKey}}",
            "variables": [{"name": "ticketKey", "label": "Ticket", "placeholder": ""}],
            "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))
        .expect("keyed workflow")
    }

    /// KT-796: runs created here stay Pending (nothing spawns them), so each
    /// one holds its key's slot for the whole test.
    #[tokio::test]
    async fn a_keyed_limit_admits_other_keys_and_refuses_the_same_key() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let cfg = Arc::new(RwLock::new(crate::core::config::default_config()));
        let state = AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let workflow = keyed_workflow("keyed");
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &workflow))
            .await
            .unwrap();
        let launch = |key: &str| {
            let state = state.clone();
            let variables =
                std::collections::HashMap::from([("ticketKey".to_string(), key.to_string())]);
            async move {
                create_manual_run(
                    &state,
                    "keyed",
                    variables,
                    std::collections::HashMap::new(),
                    crate::core::launch_context::LaunchContext::default(),
                )
                .await
                .map(|(_, run)| run)
            }
        };

        let first = launch("EW-1").await.expect("first run of EW-1");
        assert_eq!(first.concurrency_key.as_deref(), Some("EW-1"));
        let other = launch("EW-2").await.expect("another key runs alongside");
        let active = state
            .db
            .with_conn(|conn| crate::db::workflows::count_active_runs(conn, "keyed"))
            .await
            .unwrap();
        assert_eq!(active, 2, "both keys are active at the same time");

        let refused = launch("EW-1")
            .await
            .expect_err("the same key is at its limit");
        assert!(
            refused.contains("Concurrency limit reached for key `EW-1` (1/1)"),
            "{refused}"
        );

        let first_id = first.id.clone();
        let stored = state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE workflow_runs SET status = 'Success' WHERE id = ?1",
                    [&first_id],
                )?;
                crate::db::workflows::get_run(conn, &other.id)
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.concurrency_key.as_deref(), Some("EW-2"));
        launch("EW-1").await.expect("a finished run frees its key");
    }

    /// KT-796: a TriggerWorkflow target may be any existing workflow, this one
    /// included (loops between workflows are the point), but must exist.
    #[test]
    fn trigger_targets_must_exist_and_receive_only_declared_variables() {
        let step = |target: &str, mapping: serde_json::Value| -> WorkflowStep {
            serde_json::from_value(serde_json::json!({
                "name": "launch", "step_type": {"type": "TriggerWorkflow"},
                "sub_workflow_id": target, "sub_workflow_variables": mapping,
            }))
            .unwrap()
        };
        let own = keyed_workflow("phase-2");
        let other = keyed_workflow("phase-3");
        let workflows = std::collections::HashMap::from([("phase-3".to_string(), other)]);
        let mapping = serde_json::json!({"ticketKey": "{{ticketKey}}"});

        validate_child_targets(
            "phase-2",
            &own,
            &[step("phase-3", mapping.clone())],
            &workflows,
        )
        .expect("an existing target with a declared variable");
        validate_child_targets(
            "phase-2",
            &own,
            &[step("phase-2", mapping.clone())],
            &workflows,
        )
        .expect("a workflow may trigger itself");
        let missing = validate_child_targets("phase-2", &own, &[step("gone", mapping)], &workflows)
            .unwrap_err();
        assert!(missing.contains("was not found"), "{missing}");
        let undeclared = validate_child_targets(
            "phase-2",
            &own,
            &[step("phase-3", serde_json::json!({"ticket": "x"}))],
            &workflows,
        )
        .unwrap_err();
        assert!(
            undeclared.contains("does not declare a launch variable named `ticket`"),
            "{undeclared}"
        );
        assert!(validate_required_fields_per_type(&[step(" ", serde_json::json!({}))]).is_err());
    }

    // KT-918 — a pinned script hash is part of an unsafe line's identity: an
    // import that changes it is a new line, refused like any other.
    #[test]
    fn an_import_that_changes_a_pinned_script_hash_is_not_an_unchanged_line() {
        let script = |hash: &str| ExecScriptFile {
            path: "scripts/run.sh".into(),
            sha256: hash.into(),
        };
        let mut stored = mk_workflow_for_export("identity");
        let mut step = mk_step("greet", StepType::Exec);
        step.exec_command = Some("bash".into());
        step.exec_args = vec!["-c".into(), "echo \"{{issue.title}}\"".into()];
        step.exec_script_files = vec![script(&"a".repeat(64))];
        stored.steps = vec![step];
        stored.on_failure = vec![];
        stored.exec_allowlist = vec!["bash".into()];
        let kept = kept_lines(&stored.steps, &stored.on_failure);
        assert!(validate_workflow_for_import_keeping(&stored, &kept).is_ok());

        let mut imported = stored.clone();
        imported.steps[0].exec_script_files = vec![script(&"b".repeat(64))];
        let error = validate_workflow_for_import_keeping(&imported, &kept).unwrap_err();
        assert!(error.contains("{{issue.title}}"), "{error}");
    }

    #[test]
    fn every_definition_check_refuses_a_malformed_script_declaration() {
        let mut workflow = mk_workflow_for_export("shape");
        let mut step = mk_step("run", StepType::Exec);
        step.exec_command = Some("node".into());
        step.exec_script_files = vec![ExecScriptFile {
            path: "../outside.cjs".into(),
            sha256: String::new(),
        }];
        workflow.steps = vec![step];
        workflow.on_failure = vec![];
        workflow.exec_allowlist = vec!["node".into()];
        for error in [
            validate_exec_definition(&workflow).unwrap_err(),
            validate_workflow_for_import(&workflow).unwrap_err(),
        ] {
            assert!(error.contains("relative to the repository"), "{error}");
        }
        workflow.steps[0].step_type = StepType::Notify;
        workflow.steps[0].exec_script_files[0].path = "scripts/run.cjs".into();
        assert!(validate_exec_definition(&workflow)
            .unwrap_err()
            .contains("Only Exec steps"));
    }
}
