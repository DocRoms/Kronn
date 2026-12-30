//! Executor for `StepType::CollectApiData` (0.10.0).
//!
//! Runs independent saved Quick APIs concurrently and exposes their extracted
//! JSON values under stable aliases. It deliberately does not reshape data:
//! `TransformData` owns that concern.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

use crate::models::{CollectQuickExecOutputFormat, RunStatus, StepResult, StepType, WorkflowStep};

use super::api_call_executor::{ApiCallLogContext, SecurityPolicy};
use super::steps::StepOutcome;
use super::template::{extract_step_envelope, TemplateContext};

const DEFAULT_CONCURRENT_LIMIT: u32 = 5;
const MAX_CONCURRENT_LIMIT: u32 = 20;
const MAX_SOURCES: usize = 50;

#[allow(clippy::too_many_arguments)]
pub async fn execute_collect_api_data_step(
    step: &WorkflowStep,
    project_id: Option<&str>,
    state: &crate::AppState,
    context: &TemplateContext,
    log_context: ApiCallLogContext,
    workflow_allowlist: &[String],
    work_dir: &str,
    caller: &crate::core::api_access::ApiCaller,
) -> StepOutcome {
    let started = Instant::now();
    let Some(config) = step.collect_api_data.as_ref() else {
        return fail_plain(
            step,
            started,
            "CollectApiData step missing `collect_api_data`",
        );
    };
    if let Err(error) = validate_sources(config) {
        return fail_plain(step, started, error);
    }

    let limit = config
        .concurrent_limit
        .unwrap_or(DEFAULT_CONCURRENT_LIMIT)
        .clamp(1, MAX_CONCURRENT_LIMIT);
    let semaphore = Arc::new(Semaphore::new(limit as usize));
    let mut handles = Vec::with_capacity(config.sources.len());
    // Data collectors do not need a repository. A run without a project gives
    // its own directory; a test without one gets it here (KT-2572).
    let own_scratch = if work_dir.trim().is_empty() {
        match crate::core::run_dirs::OwnScratch::new() {
            Ok(scratch) => Some(scratch),
            Err(error) => {
                return fail_plain(step, started, format!("no working directory: {error}"))
            }
        }
    } else {
        None
    };
    let quick_exec_work_dir = own_scratch.as_ref().map_or_else(
        || work_dir.to_string(),
        |scratch| scratch.path().to_string_lossy().into_owned(),
    );

    // An inline source is approved with its step and written by whoever last
    // wrote that source; a saved Quick Exec carries both itself.
    for (index, source) in config.sources.iter().cloned().enumerate() {
        let step_approved = (
            step.exec_unmodelled_args_approved,
            crate::core::inline_code::agent_wrote_line(
                step,
                &crate::core::inline_code::source_line_key(&source.alias),
            )
            .then_some(true),
        );
        let step_approved_by_trust = step.exec_approved_by_trust;
        let source_id = if source.quick_exec.is_some() {
            None
        } else if !source.quick_exec_id.is_empty() {
            Some(source.quick_exec_id.clone())
        } else {
            Some(source.quick_api_id.clone())
        };
        let semaphore = semaphore.clone();
        let state = state.clone();
        let project_id = project_id.map(str::to_owned);
        let mut child_context = context.clone();
        let log_context = log_context.clone();
        let caller = caller.clone();
        let workflow_allowlist = workflow_allowlist.to_vec();
        let work_dir = quick_exec_work_dir.clone();
        let handle = tokio::spawn(async move {
            let source_kind = if source.quick_exec.is_some() || !source.quick_exec_id.is_empty() {
                "quick_exec"
            } else {
                "quick_api"
            };
            let permit = semaphore.acquire_owned().await;
            if permit.is_err() {
                return SourceResult::failed(
                    index,
                    source.alias,
                    source.required,
                    "collector semaphore closed".to_string(),
                )
                .with_kind(source_kind);
            }
            for (name, template) in &source.variables {
                if let Err(error) = super::template::refuse_reserved_names([name.as_str()]) {
                    return SourceResult::failed(index, source.alias, source.required, error)
                        .with_kind(source_kind);
                }
                let rendered = match child_context.render_strict(template) {
                    Ok(value) => value,
                    Err(error) => {
                        return SourceResult::failed(
                            index,
                            source.alias,
                            source.required,
                            format!("variable `{name}`: {error}"),
                        )
                        .with_kind(source_kind)
                    }
                };
                child_context.set(name.clone(), rendered);
            }

            let saved_exec =
                if source.quick_exec.is_none() && !source.quick_exec_id.trim().is_empty() {
                    let quick_exec_id = source.quick_exec_id.clone();
                    let run_id = log_context.run_id.clone();
                    match state
                    .db
                    .with_conn(move |conn| {
                        let exec = crate::db::quick_execs::get_quick_exec(conn, &quick_exec_id)?;
                        if let Some(exec) = &exec {
                            crate::core::repository_resources::ensure_quick_exec_execution_approved(
                                conn, exec,
                            )
                            .map_err(anyhow::Error::msg)?;
                            crate::api::quick_execs::refuse_saved_line_at_run(conn, exec)?;
                            if let Some(run_id) = run_id.as_deref() {
                                refuse_agent_line_changed_during_run(conn, exec, run_id)?;
                            }
                        }
                        Ok(exec)
                    })
                    .await
                {
                    // A Quick Exec of another project never runs in this one,
                    // whatever the saved workflow says.
                    Ok(Some(exec))
                        if exec
                            .project_id
                            .as_deref()
                            .is_some_and(|owner| Some(owner) != project_id.as_deref()) =>
                    {
                        return SourceResult::failed(
                            index,
                            source.alias,
                            source.required,
                            "Saved Quick Exec belongs to another project".to_string(),
                        )
                        .with_kind(source_kind)
                    }
                    Ok(Some(exec)) => Some(exec),
                    Ok(None) => {
                        return SourceResult::failed(
                            index,
                            source.alias,
                            source.required,
                            "Saved Quick Exec not found".to_string(),
                        )
                        .with_kind(source_kind)
                    }
                    Err(error) => {
                        return SourceResult::failed(
                            index,
                            source.alias,
                            source.required,
                            format!("Cannot load saved Quick Exec: {error}"),
                        )
                        .with_kind(source_kind)
                    }
                }
                } else {
                    None
                };
            // A saved Quick Exec awaiting a human's approval is refused here with
            // its own name and where to approve it, not as an anonymous step (KT-1398).
            if let Some(exec) = saved_exec.as_ref() {
                if let Some((_, message)) = crate::core::inline_code::saved_quick_exec_waiting(exec)
                {
                    return SourceResult::failed(
                        index,
                        source.alias.clone(),
                        source.required,
                        format!(
                            "Source `{}` was refused before execution — {message}",
                            source.alias
                        ),
                    )
                    .with_kind(source_kind);
                }
            }
            // An inline source a level approved (the step's grant) does not run
            // while a human's block holds its binary in the run's project, even
            // if the grant won a race with the block (KT-2212, round 10).
            if let Some(inline) = source.quick_exec.as_ref() {
                if step_approved_by_trust == Some(true) {
                    let (command, project) = (inline.command.clone(), project_id.clone());
                    let block = state
                        .db
                        .with_read_conn(move |conn| {
                            crate::db::quick_execs::binary_block(conn, project.as_deref(), &command)
                        })
                        .await;
                    let refusal = match block {
                        Ok(None) => None,
                        Ok(Some(block)) => Some(format!(
                            "Source `{}` was refused because a human blocked `{}` from agents in this project (Quick Exec “{}” was refused). The trust level no longer grants approval. A human must approve the step or lift the block.",
                            source.alias, block.binary, block.quick_exec_name
                        )),
                        Err(error) => Some(format!(
                            "Source `{}` was refused because the blocks could not be read ({error}).",
                            source.alias
                        )),
                    };
                    if let Some(refusal) = refusal {
                        return SourceResult::failed(index, source.alias, source.required, refusal)
                            .with_kind(source_kind);
                    }
                }
            }
            let inline_exec = source.quick_exec;
            let exec_config = inline_exec
                .map(|exec| {
                    (
                        exec.command,
                        exec.args,
                        exec.timeout_secs,
                        exec.output_format,
                        step_approved,
                        step_approved_by_trust,
                    )
                })
                .or_else(|| {
                    saved_exec.map(|exec| {
                        (
                            exec.command,
                            exec.args,
                            Some(exec.timeout_secs),
                            exec.output_format,
                            (exec.unmodelled_args_approved, exec.agent_written),
                            exec.approved_by_trust,
                        )
                    })
                });

            let (outcome, output_format, quick_exec_identity) = if let Some((
                command,
                args,
                timeout_secs,
                output_format,
                (approved, agent_written),
                approved_by_trust,
            )) = exec_config
            {
                let quick_exec_identity = Some((command.clone(), args.clone()));
                let child_step = exec_child_step(
                    &source.alias,
                    command,
                    args,
                    timeout_secs,
                    (approved, agent_written),
                    approved_by_trust,
                );
                (
                    super::exec_step::execute_quick_exec_line(
                        &child_step,
                        &workflow_allowlist,
                        &work_dir,
                        &child_context,
                        super::exec_step::MAX_COLLECT_OUTPUT_BYTES,
                        project_id.as_deref(),
                        crate::core::background_priority::Priority::Background,
                    )
                    .await,
                    Some(output_format),
                    quick_exec_identity,
                )
            } else {
                let child_step = WorkflowStep {
                    name: source.alias.clone(),
                    step_type: StepType::ApiCall,
                    quick_api_id: Some(source.quick_api_id),
                    ..WorkflowStep::default()
                };
                (
                    super::api_call_executor::execute_api_call_step_with_db_as(
                        &child_step,
                        project_id.as_deref(),
                        &state,
                        &child_context,
                        SecurityPolicy::production(),
                        log_context,
                        &caller,
                    )
                    .await,
                    None,
                    None,
                )
            };

            if outcome.result.status != RunStatus::Success {
                let error =
                    collector_failure_message(&outcome.result.output, quick_exec_identity.as_ref());
                return SourceResult::failed(index, source.alias, source.required, error)
                    .with_duration(outcome.result.duration_ms)
                    .with_kind(source_kind);
            }
            let Some(envelope) = extract_step_envelope(&outcome.result.output) else {
                return SourceResult::failed(
                    index,
                    source.alias,
                    source.required,
                    "Collector source returned no structured envelope".to_string(),
                )
                .with_kind(source_kind);
            };
            let envelope_value: Value = match serde_json::from_str(&envelope.data_json) {
                Ok(value) => value,
                Err(error) => {
                    return SourceResult::failed(
                        index,
                        source.alias,
                        source.required,
                        format!("Collector source returned invalid JSON: {error}"),
                    )
                    .with_kind(source_kind)
                }
            };
            let value = match output_format {
                Some(format) => match quick_exec_value(&envelope_value, format) {
                    Ok(value) => value,
                    Err(error) => {
                        return SourceResult::failed(index, source.alias, source.required, error)
                            .with_kind(source_kind)
                    }
                },
                None => envelope_value,
            };
            SourceResult {
                index,
                alias: source.alias,
                required: source.required,
                value: Some(value),
                status: envelope.status,
                summary: envelope.summary,
                error: None,
                duration_ms: outcome.result.duration_ms,
                source_kind,
                source_id: None,
            }
        });
        handles.push((source_id, handle));
    }

    let mut results = Vec::with_capacity(handles.len());
    for (source_id, handle) in handles {
        let mut result = match handle.await {
            Ok(result) => result,
            Err(error) => SourceResult::failed(
                usize::MAX,
                "unknown".to_string(),
                true,
                format!("collector task failed: {error}"),
            ),
        };
        result.source_id = source_id;
        results.push(result);
    }
    results.sort_by_key(|result| result.index);

    finish(step, started, results)
}

/// KT-2212 — a run executes the Quick Exec it reads when its step starts (a
/// saved Quick Exec is not pinned with the run, KT-1096). An agent's edit
/// disables the workflows that use it, but a run already under way would still
/// reach the edited line: under Trusted, a level approves it at once. So a line
/// an agent wrote, saved after the run (or the root of its run tree) started,
/// is refused in this run; the next run, enabled again by a human, reads it.
fn refuse_agent_line_changed_during_run(
    conn: &rusqlite::Connection,
    exec: &crate::models::QuickExec,
    run_id: &str,
) -> anyhow::Result<()> {
    if exec.agent_written != Some(true) {
        return Ok(());
    }
    let mut started = None;
    let mut next = Some(run_id.to_string());
    // A sub-workflow or batch child starts after its parent: the root's start
    // is the one its activation covered. Bounded, in case of a cycle.
    for _ in 0..32 {
        let Some(id) = next.take() else { break };
        let Some(run) = crate::db::workflows::get_run(conn, &id)? else {
            break;
        };
        started = Some(run.started_at);
        next = run.parent_run_id;
    }
    if started.is_some_and(|started| exec.updated_at > started) {
        anyhow::bail!(
            "An agent changed CLI quick action “{}” after this run started. It cannot run until a human reviews the command and reactivates the workflow. The next run will read the change.",
            exec.name
        );
    }
    Ok(())
}

/// The Exec step a command source runs as. KT-1492: an approval a trust level
/// gave (the step's, for an inline source; the Quick Exec's, for a saved one)
/// keeps the level's vault sandbox on the child, so the marker is carried over.
fn exec_child_step(
    alias: &str,
    command: String,
    args: Vec<String>,
    timeout_secs: Option<u32>,
    (approved, agent_written): (Option<bool>, Option<bool>),
    approved_by_trust: Option<bool>,
) -> WorkflowStep {
    WorkflowStep {
        name: alias.to_string(),
        step_type: StepType::Exec,
        exec_command: Some(command),
        exec_args: args,
        exec_timeout_secs: timeout_secs,
        exec_unmodelled_args_approved: approved,
        exec_agent_written: agent_written,
        exec_approved_by_trust: approved_by_trust,
        ..WorkflowStep::default()
    }
}

fn validate_sources(config: &crate::models::CollectApiDataConfig) -> Result<(), String> {
    if config.sources.is_empty() {
        return Err("CollectApiData requires at least one Quick API source".to_string());
    }
    if config.sources.len() > MAX_SOURCES {
        return Err(format!(
            "CollectApiData accepts at most {MAX_SOURCES} sources"
        ));
    }
    let mut aliases = HashSet::new();
    for source in &config.sources {
        let alias = source.alias.trim();
        if alias.is_empty() || !valid_alias(alias) {
            return Err(format!(
                "Invalid collector alias `{}` (use letters, numbers, `_` or `-`)",
                source.alias
            ));
        }
        if !aliases.insert(alias.to_string()) {
            return Err(format!("Duplicate collector alias `{alias}`"));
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
                "Collector source `{alias}` must configure exactly one Quick API or Quick Exec"
            ));
        }
        if let Some(exec) = &source.quick_exec {
            if exec.command.trim().is_empty() {
                return Err(format!("Collector Quick Exec `{alias}` has no command"));
            }
            // KT-2212: the rules of a saved Quick Exec's command (ASCII, no
            // denied program, no wrapper or launcher: round 10).
            if let Some(refusal) =
                crate::core::quick_exec_rules::quick_exec_command_refusal(&exec.command)
            {
                return Err(format!(
                    "Collector Quick Exec `{alias}`: {refusal}; select the CLI binary directly"
                ));
            }
            if exec.args.len() > 64 {
                return Err(format!(
                    "Collector Quick Exec `{alias}` accepts at most 64 arguments"
                ));
            }
            if matches!(exec.timeout_secs, Some(0 | 1801..)) {
                return Err(format!(
                    "Collector Quick Exec `{alias}` timeout must be between 1 and 1800 seconds"
                ));
            }
        }
    }
    if matches!(config.concurrent_limit, Some(0 | 21..)) {
        return Err("Collector concurrency must be between 1 and 20".to_string());
    }
    Ok(())
}

fn valid_alias(alias: &str) -> bool {
    alias
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
}

#[derive(Debug)]
struct SourceResult {
    index: usize,
    alias: String,
    required: bool,
    value: Option<Value>,
    status: String,
    summary: String,
    error: Option<String>,
    duration_ms: u64,
    source_kind: &'static str,
    source_id: Option<String>,
}

impl SourceResult {
    fn failed(index: usize, alias: String, required: bool, error: String) -> Self {
        Self {
            index,
            alias,
            required,
            value: None,
            status: "ERROR".to_string(),
            summary: "Data source failed".to_string(),
            error: Some(error),
            duration_ms: 0,
            source_kind: "unknown",
            source_id: None,
        }
    }

    fn with_kind(mut self, source_kind: &'static str) -> Self {
        self.source_kind = source_kind;
        self
    }

    fn with_duration(mut self, duration_ms: u64) -> Self {
        self.duration_ms = duration_ms;
        self
    }
}

fn collector_failure_message(
    output: &str,
    quick_exec_identity: Option<&(String, Vec<String>)>,
) -> String {
    let envelope = extract_step_envelope(output);
    let structured = envelope
        .as_ref()
        .and_then(|envelope| serde_json::from_str::<Value>(&envelope.data_json).ok());
    let stderr = structured
        .as_ref()
        .and_then(|value| value.get("stderr"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let stdout = structured
        .as_ref()
        .and_then(|value| value.get("stdout"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let detail = stderr.or(stdout).unwrap_or_else(|| output.trim());

    if quick_exec_identity.is_some_and(|(command, _)| command.eq_ignore_ascii_case("aws"))
        && (detail.contains("Token has expired and refresh failed")
            || detail.contains("SSO session associated with this profile has expired"))
    {
        let profile = quick_exec_identity.and_then(|(_, args)| {
            args.iter()
                .position(|argument| argument == "--profile")
                .and_then(|index| args.get(index + 1))
                .filter(|value| !value.contains("{{"))
        });
        return match profile {
            Some(profile) => format!(
                "AWS SSO session expired for profile `{profile}`. Run `aws sso login --profile {profile}` on the Kronn host, then retry. AWS CLI: {detail}"
            ),
            None => format!(
                "AWS SSO session expired. Run `aws sso login --profile <profile>` on the Kronn host, then retry. AWS CLI: {detail}"
            ),
        };
    }

    if detail.is_empty() {
        "Source failed without a diagnostic".to_string()
    } else {
        detail.to_string()
    }
}

pub fn quick_exec_value(
    envelope_data: &Value,
    output_format: CollectQuickExecOutputFormat,
) -> Result<Value, String> {
    let stdout = envelope_data
        .get("stdout")
        .and_then(Value::as_str)
        .ok_or_else(|| "Quick Exec returned no stdout".to_string())?;
    match output_format {
        CollectQuickExecOutputFormat::Json => serde_json::from_str(stdout.trim()).map_err(|error| {
            format!(
                "Quick Exec stdout is not valid JSON: {error}. Configure the CLI for JSON output or select text/lines."
            )
        }),
        CollectQuickExecOutputFormat::Text => Ok(Value::String(stdout.trim_end().to_string())),
        CollectQuickExecOutputFormat::Lines => Ok(Value::Array(
            stdout
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| Value::String(line.to_string()))
                .collect(),
        )),
        CollectQuickExecOutputFormat::Csv => parse_csv(stdout),
    }
}

fn parse_csv(stdout: &str) -> Result<Value, String> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(false)
        .from_reader(stdout.as_bytes());
    let headers = reader
        .headers()
        .map_err(|error| format!("Quick Exec stdout is not valid CSV: {error}"))?
        .clone();
    if headers.is_empty() {
        return Ok(Value::Array(vec![]));
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        let record =
            record.map_err(|error| format!("Quick Exec stdout is not valid CSV: {error}"))?;
        let mut row = Map::new();
        for (header, value) in headers.iter().zip(record.iter()) {
            row.insert(header.to_string(), Value::String(value.to_string()));
        }
        rows.push(Value::Object(row));
    }
    Ok(Value::Array(rows))
}

fn finish(step: &WorkflowStep, started: Instant, results: Vec<SourceResult>) -> StepOutcome {
    let mut sources = Map::new();
    let mut source_meta = Vec::with_capacity(results.len());
    let mut failed = 0usize;
    let mut required_failed = 0usize;

    // KT-1524 — sources that failed on a refused credential: the step says so
    // up front (15 of 22 sources failing on one revoked token must not be
    // found in a megabyte of output).
    let auth_refused = results
        .iter()
        .filter_map(|result| {
            result
                .error
                .as_deref()
                .and_then(super::api_auth_failure::sentence_of)
        })
        .collect::<Vec<_>>();
    let auth_sentence = auth_refused.first().map(|sentence| {
        format!(
            "{sentence} ({} of {} sources)",
            auth_refused.len(),
            results.len()
        )
    });

    let first_failure = results.iter().find_map(|result| {
        result.error.as_ref().map(|error| {
            let concise = error
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or(error);
            let concise = concise.trim();
            let concise = if concise.chars().count() > 240 {
                format!("{}…", concise.chars().take(239).collect::<String>())
            } else {
                concise.to_string()
            };
            match result.source_id.as_deref() {
                Some(id) => format!("{} ({id}): {concise}", result.alias),
                None => format!("{}: {concise}", result.alias),
            }
        })
    });

    for result in results {
        // KT-1525 — what this source adds to the step output, so the heavy
        // one is obvious; a failed source holds nothing.
        let output_bytes = result
            .value
            .as_ref()
            .map_or(0, |value| value.to_string().len());
        if let Some(value) = result.value {
            sources.insert(result.alias.clone(), value);
        } else {
            failed += 1;
            if result.required {
                required_failed += 1;
            }
            sources.insert(result.alias.clone(), Value::Null);
        }
        source_meta.push(json!({
            "alias": result.alias,
            "kind": result.source_kind,
            "source_id": result.source_id,
            "required": result.required,
            "status": result.status,
            "summary": result.summary,
            "error": result.error,
            "duration_ms": result.duration_ms,
            "output_bytes": output_bytes,
        }));
    }
    let total = sources.len();
    let succeeded = total.saturating_sub(failed);
    // Optional sources permit a degraded PARTIAL result only when at least one
    // source produced data. A collector that produced nothing is not a
    // successful run: this prevents expired credentials from painting an
    // entirely empty dashboard green.
    let failed_step = required_failed > 0 || (total > 0 && succeeded == 0);
    let status = if failed_step {
        "ERROR"
    } else if failed > 0 {
        "PARTIAL"
    } else {
        "OK"
    };
    let mut summary = format!("Collected {succeeded}/{total} data source(s)");
    if let Some(error) = first_failure {
        summary.push_str(" — ");
        summary.push_str(&error);
    }
    let payload = json!({
        "sources": sources,
        "meta": {
            "collected_at": Utc::now().to_rfc3339(),
            "total": total,
            "succeeded": succeeded,
            "failed": failed,
            "required_failed": required_failed,
            "sources": source_meta,
        }
    });
    let mut finished = outcome(step, started, payload, status, summary, failed_step);
    if let Some(sentence) = auth_sentence {
        finished.result.output =
            super::api_auth_failure::annotate(&finished.result.output, &sentence);
    }
    finished
}

fn outcome(
    step: &WorkflowStep,
    started: Instant,
    payload: Value,
    status: &str,
    summary: String,
    failed: bool,
) -> StepOutcome {
    let output = super::step_output_format::format_step_output_simple(payload, status, &summary);
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action
        .as_ref()
        .map(|action| action.result_label());
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: if failed {
                RunStatus::Failed
            } else {
                RunStatus::Success
            },
            output,
            tokens_used: Some(0),
            duration_ms: started.elapsed().as_millis() as u64,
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

fn fail_plain(step: &WorkflowStep, started: Instant, error: impl Into<String>) -> StepOutcome {
    outcome(
        step,
        started,
        json!({ "sources": {}, "meta": { "error": error.into() } }),
        "ERROR",
        "Data collection failed".to_string(),
        true,
    )
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::{CollectApiDataConfig, CollectApiDataSource, CollectQuickExecSource};
    use std::collections::HashMap;

    fn source(alias: &str, required: bool) -> CollectApiDataSource {
        CollectApiDataSource {
            alias: alias.to_string(),
            quick_api_id: format!("qa-{alias}"),
            quick_exec_id: String::new(),
            quick_exec: None,
            required,
            variables: HashMap::new(),
        }
    }

    fn exec_source(
        alias: &str,
        output_format: CollectQuickExecOutputFormat,
    ) -> CollectApiDataSource {
        CollectApiDataSource {
            alias: alias.to_string(),
            quick_api_id: String::new(),
            quick_exec_id: String::new(),
            quick_exec: Some(CollectQuickExecSource {
                command: "aws".to_string(),
                args: vec!["cloudwatch".to_string(), "list-metrics".to_string()],
                timeout_secs: Some(60),
                output_format,
            }),
            required: true,
            variables: HashMap::new(),
        }
    }

    #[test]
    fn validation_rejects_duplicate_and_unsafe_aliases() {
        let config = CollectApiDataConfig {
            sources: vec![source("adobe", true), source("adobe", false)],
            concurrent_limit: Some(5),
        };
        assert!(validate_sources(&config).unwrap_err().contains("Duplicate"));

        let config = CollectApiDataConfig {
            sources: vec![source("bad.alias", true)],
            concurrent_limit: Some(5),
        };
        assert!(validate_sources(&config).unwrap_err().contains("Invalid"));
    }

    #[test]
    fn validation_accepts_one_source_kind_and_rejects_ambiguous_sources() {
        let config = CollectApiDataConfig {
            sources: vec![exec_source(
                "cloudwatch",
                CollectQuickExecOutputFormat::Json,
            )],
            concurrent_limit: Some(2),
        };
        assert!(validate_sources(&config).is_ok());

        let mut both = exec_source("ambiguous", CollectQuickExecOutputFormat::Json);
        both.quick_api_id = "qa-also-set".to_string();
        let error = validate_sources(&CollectApiDataConfig {
            sources: vec![both],
            concurrent_limit: Some(2),
        })
        .expect_err("two source kinds must be rejected");
        assert!(error.contains("exactly one"), "got: {error}");

        let mut shell = exec_source("unsafe", CollectQuickExecOutputFormat::Json);
        shell.quick_exec.as_mut().unwrap().command = "bash".to_string();
        let error = validate_sources(&CollectApiDataConfig {
            sources: vec![shell],
            concurrent_limit: Some(1),
        })
        .expect_err("shell binaries must be rejected");
        assert!(error.contains("cannot invoke a shell"), "got: {error}");
    }

    #[test]
    fn quick_exec_stdout_supports_json_text_lines_and_csv() {
        let envelope = json!({ "stdout": "{\"total\":42}\n" });
        assert_eq!(
            quick_exec_value(&envelope, CollectQuickExecOutputFormat::Json).unwrap(),
            json!({ "total": 42 })
        );
        assert_eq!(
            quick_exec_value(
                &json!({ "stdout": "ready\n" }),
                CollectQuickExecOutputFormat::Text
            )
            .unwrap(),
            json!("ready")
        );
        assert_eq!(
            quick_exec_value(
                &json!({ "stdout": "a\n\nb\n" }),
                CollectQuickExecOutputFormat::Lines
            )
            .unwrap(),
            json!(["a", "b"])
        );
        assert_eq!(
            quick_exec_value(
                &json!({ "stdout": "name,total\nParis,12\n\"Lyon, FR\",8\n" }),
                CollectQuickExecOutputFormat::Csv
            )
            .unwrap(),
            json!([
                { "name": "Paris", "total": "12" },
                { "name": "Lyon, FR", "total": "8" }
            ])
        );
        assert!(quick_exec_value(
            &json!({ "stdout": "not-json" }),
            CollectQuickExecOutputFormat::Json
        )
        .unwrap_err()
        .contains("not valid JSON"));
    }

    #[test]
    fn optional_failure_yields_partial_but_successful_step() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let results = vec![
            SourceResult {
                index: 0,
                alias: "usage".into(),
                required: true,
                value: Some(json!({ "total": 42 })),
                status: "OK".into(),
                summary: "ok".into(),
                error: None,
                duration_ms: 12,
                source_kind: "quick_api",
                source_id: None,
            },
            SourceResult::failed(1, "billing".into(), false, "timeout".into()),
        ];
        let outcome = finish(&step, Instant::now(), results);
        assert_eq!(outcome.result.status, RunStatus::Success);
        let envelope =
            super::super::step_output_format::parse_envelope_for_test(&outcome.result.output);
        assert_eq!(envelope["status"], "PARTIAL");
        assert_eq!(envelope["data"]["sources"]["usage"]["total"], 42);
        assert!(envelope["data"]["sources"]["billing"].is_null());
        assert!(envelope["summary"]
            .as_str()
            .unwrap()
            .contains("billing: timeout"));
    }

    /// KT-1525 — each source reports what it adds to the step output, so the
    /// heavy one is obvious; a failed source adds nothing.
    #[test]
    fn each_source_reports_its_payload_size() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let heavy = json!({ "issues": "x".repeat(5000) });
        let light = json!({ "total": 42 });
        let mk = |index: usize, alias: &str, value: Value| SourceResult {
            index,
            alias: alias.into(),
            required: true,
            value: Some(value),
            status: "OK".into(),
            summary: "ok".into(),
            error: None,
            duration_ms: 1,
            source_kind: "quick_api",
            source_id: None,
        };
        let outcome = finish(
            &step,
            Instant::now(),
            vec![
                mk(0, "jira", heavy.clone()),
                mk(1, "usage", light.clone()),
                SourceResult::failed(2, "billing".into(), false, "timeout".into()),
            ],
        );
        let envelope =
            super::super::step_output_format::parse_envelope_for_test(&outcome.result.output);
        let meta = &envelope["data"]["meta"]["sources"];
        assert_eq!(meta[0]["output_bytes"], heavy.to_string().len());
        assert_eq!(meta[1]["output_bytes"], light.to_string().len());
        assert_eq!(meta[2]["output_bytes"], 0);
        assert!(meta[0]["output_bytes"].as_u64() > meta[1]["output_bytes"].as_u64());
    }

    #[test]
    fn all_optional_failures_still_fail_an_empty_collection() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let outcome = finish(
            &step,
            Instant::now(),
            vec![SourceResult::failed(
                0,
                "cloudwatch".into(),
                false,
                "expired token".into(),
            )],
        );
        assert_eq!(outcome.result.status, RunStatus::Failed);
        let envelope =
            super::super::step_output_format::parse_envelope_for_test(&outcome.result.output);
        assert_eq!(envelope["status"], "ERROR");
        assert_eq!(envelope["data"]["meta"]["required_failed"], 0);
        assert_eq!(envelope["data"]["meta"]["succeeded"], 0);
    }

    #[test]
    fn sources_failing_on_a_refused_token_are_named_up_front_by_the_step() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let refused = |index: usize| {
            SourceResult::failed(
                index,
                format!("repo{index}"),
                false,
                "Connection \"GitHub X\" (GitHub) refused the token (HTTP 401): Bad credentials — update the token in Settings → APIs.\nHTTP 401 on GET https://api.github.com/x — {}\n[SIGNAL: ERROR]\n[SIGNAL: http_401]\n[SIGNAL: auth_refused]".into(),
            )
        };
        let outcome = finish(
            &step,
            Instant::now(),
            vec![
                refused(0),
                refused(1),
                SourceResult::failed(2, "other".into(), false, "timeout".into()),
            ],
        );

        assert_eq!(outcome.result.status, RunStatus::Failed);
        let output = &outcome.result.output;
        assert_eq!(
            output.lines().next().unwrap(),
            "Connection \"GitHub X\" (GitHub) refused the token (HTTP 401): Bad credentials — update the token in Settings → APIs. (2 of 3 sources)"
        );
        assert!(output.trim_end().ends_with("[SIGNAL: auth_refused]"));
    }

    #[test]
    fn a_collection_without_a_refused_token_gets_no_auth_sentence() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let outcome = finish(
            &step,
            Instant::now(),
            vec![SourceResult::failed(
                0,
                "a".into(),
                true,
                "HTTP 500 on GET x — boom".into(),
            )],
        );
        assert!(!outcome.result.output.contains("auth_refused"));
    }

    #[test]
    fn aws_sso_failure_prefers_stderr_and_gives_an_actionable_login() {
        let output = r#"exit 255
---STEP_OUTPUT---
{"data":{"exit_code":255,"stdout":"","stderr":"Token has expired and refresh failed"},"status":"ERROR","summary":"exit 255"}
---END_STEP_OUTPUT---"#;
        let identity = (
            "aws".to_string(),
            vec![
                "logs".into(),
                "start-query".into(),
                "--profile".into(),
                "front_prod".into(),
            ],
        );
        let message = collector_failure_message(output, Some(&identity));
        assert!(message.contains("AWS SSO session expired"));
        assert!(message.contains("aws sso login --profile front_prod"));
        assert!(message.contains("Token has expired and refresh failed"));
    }

    #[test]
    fn required_failure_yields_failed_step_with_debuggable_payload() {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            ..WorkflowStep::default()
        };
        let outcome = finish(
            &step,
            Instant::now(),
            vec![SourceResult::failed(0, "usage".into(), true, "401".into())],
        );
        assert_eq!(outcome.result.status, RunStatus::Failed);
        let envelope =
            super::super::step_output_format::parse_envelope_for_test(&outcome.result.output);
        assert_eq!(envelope["status"], "ERROR");
        assert_eq!(envelope["data"]["meta"]["required_failed"], 1);
    }

    #[tokio::test]
    async fn missing_required_api_keeps_its_alias_id_and_cause() {
        let db = crate::db::Database::open_in_memory().unwrap();
        let state = crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            Arc::new(db),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut missing = source("news", true);
        missing.quick_api_id = "qa-deleted".into();
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            collect_api_data: Some(CollectApiDataConfig {
                sources: vec![missing],
                concurrent_limit: None,
            }),
            ..WorkflowStep::default()
        };
        let result = execute_collect_api_data_step(
            &step,
            None,
            &state,
            &TemplateContext::new(),
            ApiCallLogContext::workflow(),
            &[],
            "",
            &crate::core::api_access::ApiCaller::Human,
        )
        .await
        .result;
        assert_eq!(result.status, RunStatus::Failed);
        let envelope = super::super::step_output_format::parse_envelope_for_test(&result.output);
        let source = &envelope["data"]["meta"]["sources"][0];
        assert_eq!(source["alias"], "news");
        assert_eq!(source["source_id"], "qa-deleted");
        assert_eq!(source["kind"], "quick_api");
        assert_eq!(source["required"], true);
        assert!(source["error"].as_str().unwrap().contains("does not exist"));
        assert!(!source["error"].as_str().unwrap().contains("HTTP"));
        let summary = envelope["summary"].as_str().unwrap();
        assert!(summary.contains("news (qa-deleted)"), "{summary}");
        assert!(summary.contains("does not exist"), "{summary}");
    }

    #[tokio::test]
    async fn a_saved_quick_exec_of_another_project_never_runs() {
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            for id in ["p1", "p2"] {
                conn.execute(
                    "INSERT INTO projects(id, name, path, created_at, updated_at) \
                     VALUES (?1, ?1, ?1, ?2, ?2)",
                    rusqlite::params![id, now],
                )?;
            }
            crate::db::quick_execs::insert_quick_exec(
                conn,
                &crate::models::QuickExec {
                    approved_by_trust: None,
                    id: "qe-p2".into(),
                    name: "echo".into(),
                    icon: String::new(),
                    description: String::new(),
                    project_id: Some("p2".into()),
                    command: "echo".into(),
                    args: vec!["p2".into()],
                    timeout_secs: 5,
                    output_format: CollectQuickExecOutputFormat::Text,
                    variables: Vec::new(),
                    pinned: false,
                    unmodelled_args_approved: None,
                    agent_written: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                },
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let state = crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            Arc::new(db),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut foreign = source("foreign", true);
        foreign.quick_api_id = String::new();
        foreign.quick_exec_id = "qe-p2".into();
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            collect_api_data: Some(CollectApiDataConfig {
                sources: vec![foreign],
                concurrent_limit: None,
            }),
            ..WorkflowStep::default()
        };
        let result = execute_collect_api_data_step(
            &step,
            Some("p1"),
            &state,
            &TemplateContext::new(),
            ApiCallLogContext::workflow(),
            &["echo".to_string()],
            "",
            &crate::core::api_access::ApiCaller::Human,
        )
        .await
        .result;
        assert_eq!(result.status, RunStatus::Failed);
        let envelope = super::super::step_output_format::parse_envelope_for_test(&result.output);
        let error = envelope["data"]["meta"]["sources"][0]["error"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(error.contains("another project"), "{error}");
    }

    fn collect_state() -> crate::AppState {
        crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            Arc::new(crate::db::Database::open_in_memory().unwrap()),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    async fn collect_one(
        source: CollectApiDataSource,
        approved: Option<bool>,
    ) -> serde_json::Value {
        let step = WorkflowStep {
            name: "collect".into(),
            step_type: StepType::CollectApiData,
            collect_api_data: Some(CollectApiDataConfig {
                sources: vec![source],
                concurrent_limit: None,
            }),
            exec_unmodelled_args_approved: approved,
            ..WorkflowStep::default()
        };
        let mut context = TemplateContext::new();
        context.set("name", "hello");
        let result = execute_collect_api_data_step(
            &step,
            None,
            &collect_state(),
            &context,
            ApiCallLogContext::workflow(),
            &["expr".to_string()],
            "",
            &crate::core::api_access::ApiCaller::Human,
        )
        .await
        .result;
        super::super::step_output_format::parse_envelope_for_test(&result.output)
    }

    /// An inline source runs with its step's approval: approved at save, it
    /// is not refused at run time.
    #[tokio::test]
    async fn an_approved_inline_source_runs_its_unmodelled_program() {
        let mut source = exec_source("greet", CollectQuickExecOutputFormat::Text);
        let exec = source.quick_exec.as_mut().unwrap();
        exec.command = "expr".into();
        exec.args = vec!["{{name}}".into()];
        let refused = collect_one(source.clone(), None).await;
        let error = refused["data"]["meta"]["sources"][0]["error"].to_string();
        assert!(error.contains("expr"), "{refused}");
        let approved = collect_one(source, Some(true)).await;
        assert_eq!(approved["data"]["sources"]["greet"], "hello", "{approved}");
    }

    /// KT-1492 — an inline source a trust level approved runs under the level's
    /// vault sandbox, like an Exec step: it cannot read Kronn's key, where the
    /// same source approved by a human can. Applied for real where the host
    /// allows it.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_level_approved_inline_source_cannot_read_the_encryption_key() {
        if let Err(reason) = crate::core::task_worker_sandbox::Mechanism::usable_on_host() {
            let missing = format!("no sandbox can be applied here ({reason})");
            return crate::core::cmd::skip_without_real_sandbox(&missing);
        }
        let data = tempfile::tempdir().unwrap();
        let key = data.path().join("encryption_key");
        std::fs::write(&key, "TOPSECRET").unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
        let outside = tempfile::tempdir().unwrap();
        let readme = outside.path().join("README");
        std::fs::write(&readme, "kronn-control-read").unwrap();

        let collect = |file: &std::path::Path, by_trust: bool| {
            let mut source = exec_source("peek", CollectQuickExecOutputFormat::Text);
            let exec = source.quick_exec.as_mut().unwrap();
            exec.command = "cat".into();
            exec.args = vec![file.to_str().unwrap().into()];
            let step = WorkflowStep {
                name: "collect".into(),
                step_type: StepType::CollectApiData,
                collect_api_data: Some(CollectApiDataConfig {
                    sources: vec![source],
                    concurrent_limit: None,
                }),
                exec_unmodelled_args_approved: Some(true),
                exec_approved_by_trust: by_trust.then_some(true),
                ..WorkflowStep::default()
            };
            async move {
                execute_collect_api_data_step(
                    &step,
                    None,
                    &collect_state(),
                    &TemplateContext::new(),
                    ApiCallLogContext::workflow(),
                    &["cat".to_string()],
                    "",
                    &crate::core::api_access::ApiCaller::Human,
                )
                .await
                .result
                .output
            }
        };
        let human = collect(&key, false).await;
        assert!(human.contains("TOPSECRET"), "control: {human}");
        let started = collect(&readme, true).await;
        assert!(
            started.contains("kronn-control-read"),
            "control: a level-approved source runs in its sandbox: {started}"
        );
        let by_level = collect(&key, true).await;
        assert!(
            !by_level.contains("TOPSECRET"),
            "the sandbox leaked: {by_level}"
        );
    }

    /// KT-1492 — the child step of a source keeps the level's marker, so
    /// `confined_for_level` wraps it in the vault sandbox. Needs no usable
    /// sandbox: the launcher is only named, not applied.
    #[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
    #[test]
    #[serial_test::serial]
    fn a_level_approved_source_child_is_wrapped_in_the_sandbox_launcher() {
        let args = vec!["x".to_string()];
        let child = |by_trust| {
            exec_child_step(
                "peek",
                "cat".into(),
                args.clone(),
                Some(5),
                (Some(true), None),
                by_trust,
            )
        };
        let (program, _) =
            super::super::exec_step::confined_for_level(&child(None), "cat", &args).unwrap();
        assert_eq!(program, "cat", "a human-approved source is not wrapped");
        let (program, launch) =
            super::super::exec_step::confined_for_level(&child(Some(true)), "cat", &args).unwrap();
        assert_eq!(
            program,
            crate::core::task_worker_sandbox::Mechanism::of_host()
                .unwrap()
                .launcher()
        );
        assert_eq!(&launch[launch.len() - 2..], ["cat", "x"]);
    }

    /// A source variable cannot take a built-in's name.
    #[tokio::test]
    async fn a_source_variable_named_like_a_built_in_fails_the_source() {
        let mut source = exec_source("greet", CollectQuickExecOutputFormat::Text);
        let exec = source.quick_exec.as_mut().unwrap();
        exec.command = "expr".into();
        exec.args = vec!["{{time.now}}".into()];
        source
            .variables
            .insert("time.now".into(), "-c attacker".into());
        let envelope = collect_one(source, Some(true)).await;
        let error = envelope["data"]["meta"]["sources"][0]["error"].to_string();
        assert!(error.contains("réservé"), "{envelope}");
    }

    #[test]
    fn http_and_parse_failures_keep_source_identity_in_the_result() {
        let step = WorkflowStep {
            name: "collect".into(),
            ..WorkflowStep::default()
        };
        for cause in [
            "HTTP 401 on GET /news — unauthorized",
            "Response JSON parse failed (200): invalid JSON",
        ] {
            let mut source =
                SourceResult::failed(0, "news".into(), true, cause.into()).with_kind("quick_api");
            source.source_id = Some("qa-news".into());
            let result = finish(&step, Instant::now(), vec![source]).result;
            assert_eq!(result.status, RunStatus::Failed);
            let envelope =
                super::super::step_output_format::parse_envelope_for_test(&result.output);
            assert!(envelope["summary"]
                .as_str()
                .unwrap()
                .contains(&format!("news (qa-news): {cause}")));
            assert_eq!(envelope["data"]["meta"]["sources"][0]["error"], cause);
            assert_eq!(
                envelope["data"]["meta"]["sources"][0]["source_id"],
                "qa-news"
            );
        }
        assert!(!collector_failure_message(" \n ", None).is_empty());
    }
}
