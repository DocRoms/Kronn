//! KT-2088 — a run that failed, was cancelled or was stopped by a guard,
//! launched again from its start as a new run: the values it was given, the
//! steps that may already have had an external effect, and the link between both.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::runner::{step_effect_type, sub_workflow_effect_steps, uncertain_step};
use crate::models::{ApiErrorCode, PromptVariableSource, RunStatus, Workflow, WorkflowRun};
use crate::AppState;

/// The prefix of the error [`insert_linked`] gives when `source` was relaunched
/// already; the id of that relaunch follows.
const ALREADY: &str = "run_relaunch_already:";

/// What a trigger context holds about the run itself, never given again.
const OWN_FIELDS: &[&str] = &[
    "type",
    "triggered_at",
    "execution_snapshot_id",
    "variables_resolved_at",
    "manual_foreach_item",
];

/// A step of the run that may already have had its external effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct RelaunchEffect {
    pub step_name: String,
    pub step_type: String,
}

/// What the run was launched with.
#[derive(Default)]
pub struct GivenValues {
    /// The values given at its launch, still kept.
    pub values: HashMap<String, String>,
    /// Their names when Kronn no longer keeps the values.
    pub gone: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// Still going, waiting, successful, or interrupted (which resumes).
    State(RunStatus),
    /// A sub-workflow or batch run: it is not launched on its own.
    Child,
    /// It was relaunched already, by this run: the chain goes on from there, so
    /// what that run did is never left out.
    Already(String),
    /// Steps that may already have had their effect, not confirmed.
    Effects { steps: String, agent: bool },
    /// Values Kronn no longer keeps and the request does not give.
    ValuesGone(String),
    /// Secret values an agent does not carry over to a run of its own.
    Secrets(String),
    /// An agent asked for what the human's view shows.
    HumanOnly,
}

impl Refusal {
    pub fn code(&self) -> ApiErrorCode {
        match self {
            Self::State(_) => ApiErrorCode::RunRelaunchState,
            Self::Child => ApiErrorCode::RunRelaunchChild,
            Self::Already(_) => ApiErrorCode::RunRelaunchAlready,
            Self::Effects { .. } => ApiErrorCode::RunRelaunchEffects,
            Self::ValuesGone(_) => ApiErrorCode::RunRelaunchValuesGone,
            Self::Secrets(_) => ApiErrorCode::RunRelaunchSecrets,
            Self::HumanOnly => ApiErrorCode::RunRelaunchHumanOnly,
        }
    }

    /// The sentence for agents and logs; the interface words the code itself.
    pub fn message(&self) -> String {
        match self {
            Self::State(status) => format!(
                "the run is {status:?}: only a Failed, Cancelled or StoppedByGuard run is \
                 relaunched from its start"
            ),
            Self::Child => "a sub-workflow or batch run is not relaunched on its own: relaunch \
                 the run that started it"
                .into(),
            Self::Already(run_id) => {
                format!("this run was relaunched already, as run {run_id}: relaunch that one")
            }
            Self::Effects { steps, agent: true } => format!(
                "these steps may already have had their external effect: {steps}. Only a human \
                 confirms running them again, from the run's view"
            ),
            Self::Effects { steps, .. } => format!(
                "these steps may already have had their external effect: {steps}. Confirm \
                 running them again"
            ),
            Self::ValuesGone(names) => {
                format!("Kronn no longer keeps these launch values, give them again: {names}")
            }
            Self::Secrets(names) => format!(
                "these launch values look secret and are not carried over for an agent: \
                 {names}. Give them, or a human relaunches the run from its view"
            ),
            Self::HumanOnly => {
                "the launch values of a run are shown to a human only, in the run's view".into()
            }
        }
    }

    /// The values the interface's sentence names.
    pub fn params(&self) -> BTreeMap<String, String> {
        let (name, value) = match self {
            Self::Already(run_id) => ("run_id", run_id.clone()),
            Self::Effects { steps, .. } => ("steps", steps.clone()),
            Self::ValuesGone(names) | Self::Secrets(names) => ("names", names.clone()),
            Self::State(_) | Self::Child | Self::HumanOnly => return BTreeMap::new(),
        };
        BTreeMap::from([(name.to_string(), value)])
    }
}

/// Why `run` is not relaunched from its start, judged on the run alone.
pub fn refusal(run: &WorkflowRun) -> Option<Refusal> {
    if run.parent_run_id.is_some() || matches!(run.run_type.as_str(), "subworkflow" | "batch") {
        return Some(Refusal::Child);
    }
    if !matches!(
        run.status,
        RunStatus::Failed | RunStatus::Cancelled | RunStatus::StoppedByGuard
    ) {
        return Some(Refusal::State(run.status.clone()));
    }
    run.relaunched_as_run_id.clone().map(Refusal::Already)
}

/// The steps that may already have had an external effect, in `run` and in the
/// runs it relaunches: a relaunch that stopped early keeps what they did.
pub async fn effects(state: &AppState, run: &WorkflowRun) -> anyhow::Result<Vec<RelaunchEffect>> {
    let mut found = effects_of_run(state, run).await?;
    let mut seen = std::collections::HashSet::from([run.id.clone()]);
    let mut before = run.relaunched_from_run_id.clone();
    while let Some(run_id) = before.filter(|run_id| seen.insert(run_id.clone())) {
        let read = state
            .db
            .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id))
            .await?;
        let Some(earlier) = read else { break };
        for effect in effects_of_run(state, &earlier).await? {
            if !found
                .iter()
                .any(|known| known.step_name == effect.step_name)
            {
                found.push(effect);
            }
        }
        before = earlier.relaunched_from_run_id;
    }
    Ok(found)
}

/// Read in the definition `run` ran. A step that definition does not tell counts.
async fn effects_of_run(
    state: &AppState,
    run: &WorkflowRun,
) -> anyhow::Result<Vec<RelaunchEffect>> {
    let (run_id, workflow_id) = (run.id.clone(), run.workflow_id.clone());
    let workflow = state
        .db
        .with_conn(
            move |conn| match super::run_pins::pinned_workflow(conn, &run_id)? {
                Some(workflow) => Ok(Some(workflow)),
                None => crate::db::workflows::get_workflow(conn, &workflow_id),
            },
        )
        .await?;
    let reaching = match &workflow {
        Some(workflow) => sub_workflow_effect_steps(state, workflow, &run.id).await?,
        None => Default::default(),
    };
    Ok(effects_of(workflow.as_ref(), run, &reaching))
}

fn effects_of(
    workflow: Option<&Workflow>,
    run: &WorkflowRun,
    reaching: &std::collections::HashSet<usize>,
) -> Vec<RelaunchEffect> {
    let mut found: Vec<RelaunchEffect> = Vec::new();
    let mut add = |step_name: String, step_type: String| {
        if !found.iter().any(|effect| effect.step_name == step_name) {
            found.push(RelaunchEffect {
                step_name,
                step_type,
            });
        }
    };
    for result in &run.step_results {
        let mut steps = workflow
            .into_iter()
            .flat_map(|workflow| {
                let main = workflow.steps.iter().enumerate();
                main.map(|(index, step)| (reaching.contains(&index), step))
                    .chain(workflow.on_failure.iter().map(|step| (false, step)))
            })
            .filter(|(_, step)| step.name == result.step_name)
            .peekable();
        let step_type = if steps.peek().is_none() {
            Some("?".to_string())
        } else {
            steps
                .find_map(|(reaches, step)| step_effect_type(step, reaches))
                // Without its pins, the definition may have changed since: the
                // type the run recorded counts too.
                .or_else(|| recorded_effect(result.step_kind.as_deref()?))
        };
        if let Some(step_type) = step_type {
            add(result.step_name.clone(), step_type);
        }
    }
    if let Some((step_name, step_type)) = uncertain_step(run) {
        add(step_name, step_type);
    }
    found
}

/// The step type a run recorded, when that type has an external effect.
fn recorded_effect(kind: &str) -> Option<String> {
    let step_type = serde_json::from_value(serde_json::json!({ "type": kind })).ok()?;
    super::runner::uncertain_side_effect_type(&step_type).map(str::to_string)
}

/// The values a launcher gave `run_id`; those Kronn resolves itself (project
/// environment, context) are resolved again by the new run.
pub fn given_values(
    conn: &Connection,
    run_id: &str,
    key: &[u8; 32],
) -> anyhow::Result<GivenValues> {
    use crate::db::execution_variable_snapshots as snapshots;
    let Some(metadata) = snapshots::metadata(conn, "workflow", run_id)? else {
        return Ok(GivenValues::default());
    };
    let names: Vec<String> = metadata
        .provenance
        .into_iter()
        .filter(|item| {
            item.overridden
                || (item.source == PromptVariableSource::UserInput
                    && item.effective_source_ref == "user_input")
        })
        .map(|item| item.name)
        .collect();
    let kept = snapshots::load_values(conn, "workflow", run_id, key, chrono::Utc::now())?;
    Ok(match kept {
        Some(mut values) => {
            values.retain(|name, _| names.contains(name));
            GivenValues {
                values,
                gone: Vec::new(),
            }
        }
        None => GivenValues {
            values: HashMap::new(),
            gone: names,
        },
    })
}

/// Whether a launch value is never shown nor handed to an agent: its name says
/// it is a secret, or it reads like one. A JSON value is read field by field.
pub fn is_secret(name: &str, value: &str) -> bool {
    !value.trim().is_empty()
        && (crate::core::export_secrets::launch_secret_name(name)
            || crate::core::redact::looks_like_secret(value)
            || serde_json::from_str(value).is_ok_and(|value| holds_secret(&value)))
}

fn holds_secret(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(fields) => fields.iter().any(|(name, value)| match value {
            serde_json::Value::Null | serde_json::Value::Bool(_) => false,
            serde_json::Value::String(text) => is_secret(name, text),
            serde_json::Value::Number(_) => crate::core::export_secrets::launch_secret_name(name),
            _ => holds_secret(value),
        }),
        serde_json::Value::Array(items) => items.iter().any(holds_secret),
        serde_json::Value::String(text) => crate::core::redact::looks_like_secret(text),
        _ => false,
    }
}

/// What the trigger gave the run beside its variables.
pub fn trigger_fields(run: &WorkflowRun) -> serde_json::Map<String, serde_json::Value> {
    run.trigger_context
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, _)| !name.starts_with("__") && !OWN_FIELDS.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The discussion whose action card launched `run_id`: the relaunch keeps its
/// retention of the launch values.
pub fn card_discussion(conn: &Connection, run_id: &str) -> anyhow::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT discussion_id FROM discussion_actions
              WHERE kind = 'workflow' AND shared_run_id = ?1 LIMIT 1",
            [run_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// Inserts `run`, the relaunch of `source`, unless `source` changed or was
/// relaunched meanwhile: a double click makes one run. The discussion
/// card that launched `source` follows the new run.
pub fn insert_linked(
    conn: &Connection,
    workflow: &Workflow,
    run: &WorkflowRun,
    source: &str,
) -> anyhow::Result<Result<(), String>> {
    let tx = conn.unchecked_transaction()?;
    let Some(finished) = crate::db::workflows::get_run(&tx, source)? else {
        return Ok(Err("Run not found".into()));
    };
    match refusal(&finished) {
        Some(Refusal::Already(run_id)) => return Ok(Err(format!("{ALREADY}{run_id}"))),
        Some(refusal) => return Ok(Err(refusal.message())),
        None => {}
    }
    if let Err(reason) = super::concurrency::insert_run_within_limit(&tx, workflow, run)? {
        return Ok(Err(reason));
    }
    tx.execute(
        "UPDATE discussion_actions
            SET shared_run_id = ?2, deep_link = 'automation:workflow:' || ?2, state = 'running',
                diagnostic = NULL, finished_at = NULL, launched_at = ?3, updated_at = ?3
          WHERE kind = 'workflow' AND shared_run_id = ?1",
        params![source, run.id, chrono::Utc::now().to_rfc3339()],
    )?;
    tx.commit()?;
    Ok(Ok(()))
}

/// The relaunch that made [`insert_linked`] refuse, from its error.
pub fn already_refusal(error: &str) -> Option<Refusal> {
    Some(Refusal::Already(error.strip_prefix(ALREADY)?.to_string()))
}

#[cfg(test)]
mod tests {
    use super::is_secret;

    #[test]
    fn a_secret_named_inside_a_json_value_is_one() {
        for value in [
            r#"{"password":"hunter2"}"#,
            r#"{"login":{"api_token":"hunter2"}}"#,
            r#"[{"id":1},{"password":4821}]"#,
        ] {
            assert!(is_secret("current_task", value), "{value}");
        }
        for value in [
            r#"{"number":42,"title":"Fix the login"}"#,
            r#"{"password":""}"#,
            r#"{"password":null}"#,
            "42",
            "plain text",
        ] {
            assert!(!is_secret("current_task", value), "{value}");
        }
    }
}
