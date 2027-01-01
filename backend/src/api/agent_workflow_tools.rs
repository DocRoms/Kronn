//! Workflow authoring for native principals, sharing the HTTP validators.
use super::*;
use axum::{extract::Path, extract::State, Json};

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_workflow_tests.rs"]
mod tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_workflow_bench.rs"]
mod bench;

pub(super) fn declarations() -> Vec<Value> {
    let mut editable = json!({
        "name":{"type":"string"}, "trigger":{"type":"object","description":"Tagged object, e.g. {type: Manual}."},
        "steps":{"type":"array","items":{"type":"object"},"description":"1–20 steps. Read workflow_step_schema first; step_type is a tagged object."},
        "actions":{"type":"array","items":{"type":"object"}},
        "safety":{"type":"object"}, "workspace_config":{"type":"object"},
        "guards":{"type":"object"}, "artifacts":{"type":"object"},
        "on_failure":{"type":"array","items":{"type":"object"}},
        "exec_allowlist":{"type":"array","items":{"type":"string"}},
        "concurrency_limit":{"type":"integer"},
        "refs":{"type":"object","description":"{name: {kind, id}}; steps read {{refs.<name>}}."},
        "variables":{"type":"array","items":{"type":"object"},"description":"Each: {name, label, placeholder, required}."}
    });
    let mut create = editable.clone();
    create["project_id"] = json!({"type":["string","null"],"description":"Omitted inherits this room's project; null creates a general draft."});
    editable["workflow_id"] = json!({"type":"string"});
    [
        ("workflow_list", "List accessible workflows, 30 at a time. `query` (name, project, id) avoids a duplicate.", json!({"query":{"type":"string"},"limit":{"type":"integer"},"offset":{"type":"integer"}}), json!([])),
        ("workflow_get", "Read a workflow before editing it.", json!({"workflow_id":{"type":"string"},"revision":{"type":"integer","description":"Past one; 0 lists"}}), json!(["workflow_id"])),
        ("workflow_step_schema", "Read the authoring contract before authoring: required fields per step type and `authoring_doctrine` (which step type to prefer). Then step_type returns that type's whole contract and example; section returns a shared contract.", json!({"step_type":{"type":"string"},"section":{"type":"string","enum":["template_vars","data_pipeline_contract","authoring_doctrine"]}}), json!([])),
        ("workflow_create_draft", "Save a disabled workflow for human review. Never runs or enables it. Read `authoring_doctrine` (workflow_step_schema) before composing, then tool_manual. Its kronn_readiness says if it can start.", create, json!(["name","trigger","steps"])),
        ("workflow_update", "Patch a disabled workflow; omitted fields and project stay. An enabled one must first be disabled in the Workflows UI. Read workflow_get and `authoring_doctrine` (workflow_step_schema) before changing steps.", editable, json!(["workflow_id"])),
    ].into_iter().map(|(name,description,properties,required)| json!({"type":"function","function":{"name":name,"description":description,"parameters":{"type":"object","properties":properties,"required":required}}})).collect()
}

/// One page of the list, with what was left out: a cut list read as complete
/// would make an agent create a duplicate.
fn workflow_page(
    items: Vec<crate::models::WorkflowSummary>,
    arguments: &Value,
) -> Result<Value, String> {
    let query = arguments["query"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let whole = |field: &str, default: u64| match &arguments[field] {
        Value::Null => Some(default),
        value => value.as_u64(),
    };
    let (Some(limit @ 1..=100), Some(offset)) = (whole("limit", 30), whole("offset", 0)) else {
        return Err("workflow_list: `limit` is 1 to 100, `offset` is 0 or more".into());
    };
    let (limit, offset) = (limit as usize, offset as usize);
    let matching: Vec<_> = items
        .into_iter()
        .filter(|w| {
            let project = w.project_name.as_deref().unwrap_or("");
            w.name.to_lowercase().contains(&query)
                || project.to_lowercase().contains(&query)
                || w.id.to_lowercase() == query
        })
        .collect();
    let total = matching.len();
    let page: Vec<_> = matching.into_iter().skip(offset).take(limit).collect();
    let end = offset.saturating_add(page.len());
    let mut out = json!({"total": total, "shown": page.len(), "workflows": page});
    if end < total {
        out["next_offset"] = json!(end);
    }
    Ok(out)
}

fn schema_section(arguments: &Value) -> Result<Value, String> {
    crate::api::workflows::step_schema_view(
        arguments["step_type"].as_str(),
        arguments["section"].as_str(),
    )
}

/// What an agent may author on a workflow; anything else is dropped.
pub(super) const AUTHORED_FIELDS: &[&str] = &[
    "name",
    "trigger",
    "steps",
    "actions",
    "safety",
    "workspace_config",
    "concurrency_limit",
    "concurrency_key",
    "guards",
    "artifacts",
    "on_failure",
    "exec_allowlist",
    "variables",
    "refs",
];

fn draft_patch(
    arguments: &Value,
    project_id: Option<&str>,
    creating: bool,
    full: bool,
) -> Result<Value, String> {
    let fields = AUTHORED_FIELDS;
    let mut patch = Value::Object(
        arguments
            .as_object()
            .ok_or("arguments must be an object")?
            .iter()
            .filter(|(key, _)| fields.contains(&key.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    );
    // Never activate a schedule through the authoring surface.
    patch["enabled"] = json!(false);
    if creating {
        let project = arguments
            .get("project_id")
            .cloned()
            .unwrap_or_else(|| json!(project_id));
        if !project.is_null() && !project.is_string() {
            return Err("project_id must be a string or null".into());
        }
        if !project_is_in_scope(project.as_str(), project_id, full) {
            return Err("Workflow project is outside this discussion's scope".into());
        }
        patch["project_id"] = project;
    }
    if let Some(name) = patch.get("name").and_then(Value::as_str) {
        if name.trim().is_empty() {
            return Err("Workflow name must not be empty".into());
        }
    }
    for field in ["steps", "on_failure"] {
        if let Some(steps) = patch.get_mut(field).and_then(Value::as_array_mut) {
            if (field == "steps" && steps.is_empty()) || steps.len() > 20 {
                return Err(format!(
                    "{field} must contain {}–20 steps",
                    if field == "steps" { 1 } else { 0 }
                ));
            }
            for step in steps {
                for key in ["step_type", "mode", "output_format"] {
                    if let Some(value) = step[key].as_str().map(str::to_owned) {
                        step[key] = json!({"type":value});
                    }
                }
            }
        }
    }
    if creating
        && ["Cron", "Tracker"].contains(&patch["trigger"]["type"].as_str().unwrap_or_default())
        && patch["concurrency_limit"].is_null()
    {
        patch["concurrency_limit"] = json!(1);
    }
    Ok(patch)
}

impl KronnToolExecutor {
    /// A past revision (KT-2522), or the list for 0. The caller checked the scope.
    async fn read_workflow_revision(
        &self,
        call: &ToolCall,
        id: String,
        revision: u32,
        full: bool,
    ) -> ToolOutcome {
        use crate::api::workflow_revisions as revisions;
        use crate::db::workflow_revisions::Reader;
        let state = self.state.clone();
        let reader = if full { Reader::Any } else { Reader::Scoped };
        if revision == 0 {
            let Json(found) = revisions::list_as(state, id, reader).await;
            return unwrap_api(call, found.success, found.data, found.error);
        }
        let Json(found) = revisions::get_as(state, id, revision, reader).await;
        unwrap_api(call, found.success, found.data, found.error)
    }

    pub(super) async fn execute_workflow_tool(&self, call: &ToolCall) -> ToolOutcome {
        if self.worker_room || self.workflow_run_id.is_some() {
            return fail(
                call,
                "Workflow authoring is available only to discussion principals",
            );
        }
        let project_id = self.effective_project_id().await;
        let full = self.full_access().await;
        match call.name.as_str() {
            "workflow_step_schema" => match schema_section(&call.arguments) {
                Ok(schema) => ok(call, schema),
                Err(error) => fail(call, error),
            },
            "workflow_list" => {
                // An in-process principal sees only its project's last runs.
                let visibility = crate::db::workflows::RunVisibility {
                    project: project_id.clone(),
                    own_run: None,
                };
                let Json(response) =
                    crate::api::workflows::list_with_visibility(&self.state, Some(visibility))
                        .await;
                match (response.success, response.data) {
                    (true, Some(items)) => {
                        let items = items
                            .into_iter()
                            .filter(|w| {
                                project_is_in_scope(
                                    w.project_id.as_deref(),
                                    project_id.as_deref(),
                                    full,
                                )
                            })
                            .collect();
                        match workflow_page(items, &call.arguments) {
                            Ok(page) => ok(call, page),
                            Err(error) => fail(call, error),
                        }
                    }
                    _ => fail(
                        call,
                        response
                            .error
                            .unwrap_or_else(|| "Workflow list failed".into()),
                    ),
                }
            }
            "workflow_create_draft" => {
                let patch = match draft_patch(&call.arguments, project_id.as_deref(), true, full) {
                    Ok(p) => p,
                    Err(e) => return fail(call, e),
                };
                let request: crate::models::CreateWorkflowRequest =
                    match serde_json::from_value(patch) {
                        Ok(r) => r,
                        Err(e) => {
                            return fail(
                                call,
                                format!("Invalid workflow: {e}. Read workflow_step_schema."),
                            )
                        }
                    };
                let Json(response) = crate::api::workflows::create_as(
                    self.state.clone(),
                    request,
                    crate::api::workflows::WorkflowWriter::Agent,
                )
                .await;
                let response = crate::api::workflows::approve_exec_steps_by_trust(
                    &self.state,
                    response,
                    &self.trust_origin(),
                )
                .await;
                unwrap_api_noticed(call, response)
            }
            "workflow_get" | "workflow_update" => {
                let Some(id) = call.arguments["workflow_id"].as_str() else {
                    return fail(call, "workflow_id is required; use workflow_list");
                };
                let Json(response) =
                    crate::api::workflows::get(State(self.state.clone()), Path(id.to_owned()))
                        .await;
                let readiness = response.readiness;
                let saved = match (response.success, response.data) {
                    (true, Some(w))
                        if project_is_in_scope(
                            w.project_id.as_deref(),
                            project_id.as_deref(),
                            full,
                        ) =>
                    {
                        w
                    }
                    _ => return fail(
                        call,
                        "Workflow is not available in this discussion's scope; use workflow_list",
                    ),
                };
                if call.name == "workflow_get" && !call.arguments["revision"].is_null() {
                    let Some(revision) = call.arguments["revision"]
                        .as_u64()
                        .and_then(|revision| u32::try_from(revision).ok())
                    else {
                        return fail(call, "revision is a number; 0 lists them");
                    };
                    return self
                        .read_workflow_revision(call, saved.id, revision, full)
                        .await;
                }
                if call.name == "workflow_get" {
                    let mut body = json!(saved);
                    body["kronn_readiness"] = json!(readiness);
                    return ok(call, body);
                }
                if saved.enabled {
                    return fail(call,"This workflow is enabled. Disable it in the Workflows UI before editing, or create a new disabled draft with workflow_create_draft.");
                }
                let patch = match draft_patch(&call.arguments, project_id.as_deref(), false, full) {
                    Ok(p) => p,
                    Err(e) => return fail(call, e),
                };
                // The shared API applies a partial UpdateWorkflowRequest; do not
                // fill absent collections with empty defaults or move its project.
                let request: crate::models::UpdateWorkflowRequest =
                    match serde_json::from_value(patch) {
                        Ok(r) => r,
                        Err(e) => return fail(call, format!("Invalid workflow patch: {e}")),
                    };
                let Json(response) = crate::api::workflows::update_as(
                    self.state.clone(),
                    saved.id,
                    request,
                    crate::api::workflows::WorkflowWriter::Agent,
                )
                .await;
                let response = crate::api::workflows::approve_exec_steps_by_trust(
                    &self.state,
                    response,
                    &self.trust_origin(),
                )
                .await;
                unwrap_api_noticed(call, response)
            }
            _ => fail(call, "Unknown workflow tool"),
        }
    }
}
