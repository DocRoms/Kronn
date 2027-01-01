//! KT-2089 — what agents changed in a workflow Kronn turned off, compared with
//! the version a human last had running, and its re-enable once reviewed.
use std::collections::BTreeSet;

use anyhow::Result;
use axum::{
    extract::{Path, State},
    Json,
};
use rusqlite::Connection;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::db::workflow_edits::{self, EditBefore};
use crate::models::*;
use crate::AppState;

/// Fields that say nothing of what runs: identity, dates, display, and the
/// approval marks, which the review shows as lines to approve.
const IGNORED: &[&str] = &[
    "id",
    "created_at",
    "updated_at",
    "pinned",
    "agent_written",
    "approved_by_trust",
    "unmodelled_args_approved",
    "exec_agent_written",
    "exec_agent_lines",
    "exec_approved_by_trust",
    "exec_unmodelled_args_approved",
];

fn multiline(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.contains('\n'))
}

/// A list holding a script, as `exec_args` does: each line of the script on its own, for the
/// comparison to show the lines that changed.
fn by_line(items: &[Value]) -> String {
    let shown = items.iter().map(|item| match item.as_str() {
        Some(script) if multiline(item) => format!("\"\"\"\n{script}\n\"\"\""),
        _ => serde_json::to_string_pretty(item).unwrap_or_default(),
    });
    shown.collect::<Vec<_>>().join("\n")
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Array(items) if items.iter().any(multiline) => Some(by_line(items)),
        other => Some(serde_json::to_string_pretty(other).unwrap_or_default()),
    }
}

fn change(field: &str, step: Option<&str>, before: &Value, after: &Value) -> WorkflowFieldChange {
    WorkflowFieldChange {
        field: field.to_owned(),
        step: step.map(str::to_owned),
        before: text(before),
        after: text(after),
    }
}

/// The changed fields of two objects, in name order.
fn object_changes(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    step: Option<&str>,
    skip: &[String],
) -> Vec<WorkflowFieldChange> {
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|key| !IGNORED.contains(&key.as_str()) && !skip.contains(key))
        .filter_map(|key| {
            let (old, new) = (
                before.get(key).unwrap_or(&Value::Null),
                after.get(key).unwrap_or(&Value::Null),
            );
            (old != new).then(|| change(key, step, old, new))
        })
        .collect()
}

fn step_name(step: &Value) -> &str {
    step["name"].as_str().unwrap_or_default()
}

/// The changed fields of each step, the steps matched by their id, else by
/// their name; an added, removed or moved step is told as such.
fn step_changes(chain: &str, before: &Value, after: &Value) -> Vec<WorkflowFieldChange> {
    let empty = Vec::new();
    let old = before.as_array().unwrap_or(&empty);
    let new = after.as_array().unwrap_or(&empty);
    let same = |a: &Value, b: &Value| match (a["id"].as_str(), b["id"].as_str()) {
        (Some(a), Some(b)) => a == b,
        _ => step_name(a) == step_name(b),
    };
    let mut changes = Vec::new();
    for step in new {
        let name = step_name(step);
        match old.iter().find(|candidate| same(candidate, step)) {
            None => changes.push(change(chain, Some(name), &Value::Null, step)),
            Some(previous) => {
                if let (Some(previous), Some(step)) = (previous.as_object(), step.as_object()) {
                    changes.extend(object_changes(previous, step, Some(name), &[]));
                }
            }
        }
    }
    for step in old {
        if !new.iter().any(|candidate| same(step, candidate)) {
            changes.push(change(chain, Some(step_name(step)), step, &Value::Null));
        }
    }
    let order = |steps: &[Value], others: &[Value]| -> Vec<Value> {
        steps
            .iter()
            .filter(|step| others.iter().any(|other| same(step, other)))
            .map(|step| step["id"].as_str().unwrap_or(step_name(step)).into())
            .collect()
    };
    if order(old, new) != order(new, old) {
        let names = |steps: &[Value]| {
            Value::String(steps.iter().map(step_name).collect::<Vec<_>>().join("\n"))
        };
        changes.push(change(chain, None, &names(old), &names(new)));
    }
    changes
}

fn compared(edit: &EditBefore, now: Option<&Map<String, Value>>) -> Vec<WorkflowFieldChange> {
    let Some(now) = now else {
        return Vec::new();
    };
    if edit.kind != workflow_edits::WORKFLOW {
        return object_changes(&edit.before, now, None, &edit.omitted);
    }
    let mut changes = Vec::new();
    for chain in ["steps", "on_failure"] {
        if let Some(before) = edit.before.get(chain) {
            let after = now.get(chain).unwrap_or(&Value::Null);
            changes.extend(step_changes(chain, before, after));
        }
    }
    let mut skip = edit.omitted.clone();
    skip.extend(["steps".to_owned(), "on_failure".to_owned()]);
    changes.extend(object_changes(&edit.before, now, None, &skip));
    changes
}

/// The resource as it is now, its name first; `None` once deleted.
fn current(
    conn: &Connection,
    workflow: &Workflow,
    edit: &EditBefore,
) -> Result<Option<(String, Value)>> {
    let id = edit.target_id.as_str();
    Ok(match edit.kind.as_str() {
        workflow_edits::WORKFLOW => Some((
            workflow.name.clone(),
            super::workflows::execution_fingerprint(workflow),
        )),
        "prompt" => crate::db::quick_prompts::get_quick_prompt(conn, id)?
            .map(|item| {
                Ok::<_, serde_json::Error>((item.name.clone(), serde_json::to_value(item)?))
            })
            .transpose()?,
        "qa" => crate::db::quick_apis::get_quick_api(conn, id)?
            .map(|item| {
                Ok::<_, serde_json::Error>((item.name.clone(), serde_json::to_value(item)?))
            })
            .transpose()?,
        "qe" => crate::db::quick_execs::get_quick_exec(conn, id)?
            .map(|item| {
                Ok::<_, serde_json::Error>((item.name.clone(), serde_json::to_value(item)?))
            })
            .transpose()?,
        "skill" => crate::core::skills::get_skill(id)
            .map(|item| {
                Ok::<_, serde_json::Error>((item.name.clone(), serde_json::to_value(item)?))
            })
            .transpose()?,
        _ => None,
    })
}

/// The changes of a listed workflow and of the sub-workflows it is reviewed
/// with; `None` when Kronn did not turn it off.
pub fn changes_of(conn: &Connection, id: &str) -> Result<Option<WorkflowChanges>> {
    let items = super::workflows::approval_review(conn)?;
    let Some(item) = items.iter().find(|item| item.id == id && !item.enabled) else {
        return Ok(None);
    };
    let mut resources = Vec::new();
    let mut reenable = Vec::new();
    let mut scheduled = false;
    let mut digest = Sha256::new();
    // A sub-workflow goes first: its parent would stop on it while it is off.
    let subs = items
        .iter()
        .filter(|sub| sub.id != id && !sub.enabled && item.sub_workflow_ids.contains(&sub.id));
    for listed in subs.chain(std::iter::once(item)) {
        let Some(workflow) = crate::db::workflows::get_workflow(conn, &listed.id)? else {
            continue;
        };
        scheduled |= matches!(
            workflow.trigger,
            WorkflowTrigger::Cron { .. }
                | WorkflowTrigger::Tracker { .. }
                | WorkflowTrigger::Watch(_)
        );
        reenable.push(WorkflowToReenable {
            id: workflow.id.clone(),
            name: workflow.name.clone(),
        });
        for edit in workflow_edits::list(conn, &workflow.id)? {
            let now = current(conn, &workflow, &edit)?;
            // All of it: a field too large to show still changes the revision.
            digest.update(serde_json::to_vec(&now)?);
            let name = match &now {
                Some((name, _)) => name.clone(),
                None => edit
                    .before
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            };
            resources.push(ChangedResource {
                workflow_id: workflow.id.clone(),
                workflow_name: workflow.name.clone(),
                changes: compared(&edit, now.as_ref().and_then(|(_, now)| now.as_object())),
                deleted: now.is_none(),
                name,
                kind: edit.kind,
                id: edit.target_id,
                omitted: edit.omitted,
                edited_by: edit.edited_by,
                edited_at: edit.edited_at,
            });
        }
    }
    // Lines to approve are read first, in the full review.
    if !item.pending_lines.is_empty() || item.unlisted_approvals > 0 {
        reenable.clear();
    }
    for to_enable in &reenable {
        let written = crate::db::workflows::written_revision(conn, &to_enable.id)?;
        digest.update(format!("{written:?}"));
    }
    digest.update(serde_json::to_vec(&resources)?);
    let revision = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(Some(WorkflowChanges {
        workflow_id: id.to_owned(),
        revision,
        resources,
        reenable,
        scheduled,
    }))
}

/// `GET /api/workflows/{id}/changes` — human only, like the review it belongs to.
pub async fn get(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Path(id): Path<String>,
) -> Json<ApiResponse<WorkflowChanges>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            super::workflows::AGENT_ENABLE_REFUSAL,
        ));
    }
    match state
        .db
        .with_read_conn(move |conn| changes_of(conn, &id))
        .await
    {
        Ok(Some(changes)) => Json(ApiResponse::ok(changes)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Kronn did not turn this workflow off, or it is enabled again",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowReadFailed,
            format!("DB error: {e}"),
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_changes_tests.rs"]
mod tests;
