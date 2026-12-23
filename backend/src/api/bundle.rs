//! Bundle endpoint — atomic multi-artifact creation from a single
//! `KRONN:BUNDLE_READY` chat signal.
//!
//! See `models::bundle` for the wire shape. Logic:
//!
//! 1. Validate the payload — every bundle_id is unique within its
//!    category, and every `@bundle:<id>` reference inside the
//!    workflow resolves to a declared bundle_id (across categories).
//! 2. Pre-allocate UUIDs (or computed ids for Custom APIs via
//!    `materialize_custom_server`) and build the bundle_id → real_id
//!    map. Pre-allocation lets us substitute references in the
//!    workflow JSON *before* hitting the DB — any failure here is a
//!    400 with zero side-effects.
//! 3. Substitute every `@bundle:<id>` in the workflow JSON with the
//!    pre-allocated real id by walking the JSON tree recursively.
//! 4. Run the workflow's own validators (`validate_step_references`,
//!    `validate_guards`, exec allowlist, etc.) on the substituted
//!    workflow. Reject if the substituted graph is still invalid.
//! 5. Open a SQLite transaction via `unchecked_transaction`, insert
//!    each artifact in order: QPs → QAs → Custom APIs → Workflow.
//!    Any insert error short-circuits the transaction and the txn
//!    drops without commit — full rollback, no orphan rows.
//! 6. Return the created ids per bundle_id so the frontend can deep-
//!    link to each.

use axum::{extract::State, Json};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::models::*;
use crate::AppState;

/// POST /api/workflows/bundle
/// `POST /api/workflows/bundle` — an agent's `KRONN:BUNDLE_READY` proposal,
/// accepted by a human click: its lines are the agent's (KT-1017), so any run
/// value waits for a human's approval in the editor.
pub async fn create_bundle(
    State(state): State<AppState>,
    Json(req): Json<BundleRequest>,
) -> Json<ApiResponse<BundleResponse>> {
    create_bundle_as(state, req, crate::api::workflows::WorkflowWriter::Agent).await
}

/// `POST /api/workflows/bundle/human` — the wizard's own decomposed preset,
/// saved by the human who filled it: its approvals stand, given with the
/// strong proof as any human approval is (KT-2212 round 17, B3).
pub async fn create_human_bundle(
    State(state): State<AppState>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<BundleRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let approves = std::iter::once(&req.workflow)
        .chain(req.child_workflows.iter().map(|child| &child.request))
        .any(|workflow| {
            crate::api::workflows::creates_an_approval(&workflow.steps, &workflow.on_failure)
        });
    if approves {
        if let Err(refused) = strong.require(&state).await {
            return refused;
        }
    }
    create_bundle_as(state, req, crate::api::workflows::WorkflowWriter::Human)
        .await
        .into_response()
}

async fn create_bundle_as(
    state: AppState,
    mut req: BundleRequest,
    writer: crate::api::workflows::WorkflowWriter,
) -> Json<ApiResponse<BundleResponse>> {
    // ── 1. Validate bundle_id uniqueness ──────────────────────
    // We treat all three sections as one namespace because a
    // workflow step's `quick_api_id` field can hold any artifact's
    // real id — substitution is field-agnostic. A duplicate bundle_id
    // across categories would make `@bundle:X` ambiguous.
    let mut all_bundle_ids: HashSet<String> = HashSet::new();
    let mut id_map: HashMap<String, String> = HashMap::new(); // bundle_id → real_id

    for qp in &req.quick_prompts {
        // KT-1998 — a bundled Quick Prompt's model, like a saved one's.
        if let Err(error) =
            crate::models::check_agent_settings_model(qp.request.agent_settings.as_ref())
        {
            return Json(ApiResponse::err(format!(
                "Quick Prompt `{}`: {error}",
                qp.bundle_id
            )));
        }
        if !validate_bundle_id(&qp.bundle_id) {
            return Json(ApiResponse::err(format!(
                "Invalid bundle_id `{}` on quick_prompts entry — must be kebab-case ([A-Za-z0-9_-]+) and non-empty",
                qp.bundle_id
            )));
        }
        if !all_bundle_ids.insert(qp.bundle_id.clone()) {
            return Json(ApiResponse::err(format!(
                "Duplicate bundle_id `{}` (must be unique across quick_prompts/quick_apis/custom_apis)",
                qp.bundle_id
            )));
        }
        id_map.insert(qp.bundle_id.clone(), Uuid::new_v4().to_string());
    }
    for qa in &req.quick_apis {
        if !validate_bundle_id(&qa.bundle_id) {
            return Json(ApiResponse::err(format!(
                "Invalid bundle_id `{}` on quick_apis entry",
                qa.bundle_id
            )));
        }
        if !all_bundle_ids.insert(qa.bundle_id.clone()) {
            return Json(ApiResponse::err(format!(
                "Duplicate bundle_id `{}` across categories",
                qa.bundle_id
            )));
        }
        id_map.insert(qa.bundle_id.clone(), Uuid::new_v4().to_string());
    }
    // Pre-materialize Custom API servers so we have their unique
    // `custom-{slug}-{nano}` ids ready for substitution. The actual
    // upsert happens inside the transaction; here we just compute the
    // id (deterministic per payload + nano).
    let mut custom_servers: Vec<(String, crate::models::McpServer, CustomApiPayload)> = Vec::new();
    for ca in &req.custom_apis {
        if !validate_bundle_id(&ca.bundle_id) {
            return Json(ApiResponse::err(format!(
                "Invalid bundle_id `{}` on custom_apis entry",
                ca.bundle_id
            )));
        }
        if !all_bundle_ids.insert(ca.bundle_id.clone()) {
            return Json(ApiResponse::err(format!(
                "Duplicate bundle_id `{}` across categories",
                ca.bundle_id
            )));
        }
        if ca.payload.name.trim().is_empty() {
            return Json(ApiResponse::err(format!(
                "Custom API `{}` requires a non-empty name",
                ca.bundle_id
            )));
        }
        if ca.payload.base_url.trim().is_empty() {
            return Json(ApiResponse::err(format!(
                "Custom API `{}` requires a non-empty base_url",
                ca.bundle_id
            )));
        }
        if let Err(error) = crate::api::mcps::validate_custom_payload(&ca.payload) {
            return Json(ApiResponse::err(format!(
                "Custom API `{}`: {error}",
                ca.bundle_id
            )));
        }
        let server = crate::api::mcps::materialize_custom_server(&ca.payload);
        id_map.insert(ca.bundle_id.clone(), server.id.clone());
        custom_servers.push((ca.bundle_id.clone(), server, ca.payload.clone()));
    }
    // Child workflows (2026-06-11) — pre-allocate a UUID per child so the
    // parent's `@bundle:<id>` on `sub_workflow_id` resolves to a real id
    // before the parent is validated/inserted. Children are inserted FIRST
    // in the transaction (§5) so the FK-free `sub_workflow_id` is sound.
    for cw in &req.child_workflows {
        if !validate_bundle_id(&cw.bundle_id) {
            return Json(ApiResponse::err(format!(
                "Invalid bundle_id `{}` on child_workflows entry — must be kebab-case ([A-Za-z0-9_-]+) and non-empty",
                cw.bundle_id
            )));
        }
        if !all_bundle_ids.insert(cw.bundle_id.clone()) {
            return Json(ApiResponse::err(format!(
                "Duplicate bundle_id `{}` (must be unique across quick_prompts/quick_apis/custom_apis/child_workflows)",
                cw.bundle_id
            )));
        }
        id_map.insert(cw.bundle_id.clone(), Uuid::new_v4().to_string());
    }

    // ── 2. Validate every @bundle:X ref resolves ───────────────
    // Walk the workflow as JSON; cheaper than maintaining a list of
    // ref-capable field names, and future-proof against new fields.
    let workflow_value = match serde_json::to_value(&req.workflow) {
        Ok(v) => v,
        Err(e) => {
            return Json(ApiResponse::err(format!(
                "Workflow payload is not valid JSON: {}",
                e
            )))
        }
    };
    let mut missing_refs: Vec<String> = Vec::new();
    collect_bundle_refs(&workflow_value, &mut |bid| {
        if !id_map.contains_key(bid) {
            missing_refs.push(bid.to_string());
        }
    });
    // Children can reference siblings/grand-children via @bundle: too.
    for cw in &req.child_workflows {
        if let Ok(cv) = serde_json::to_value(&cw.request) {
            collect_bundle_refs(&cv, &mut |bid| {
                if !id_map.contains_key(bid) {
                    missing_refs.push(bid.to_string());
                }
            });
        }
    }
    if !missing_refs.is_empty() {
        missing_refs.sort();
        missing_refs.dedup();
        return Json(ApiResponse::err(format!(
            "Workflow references unknown bundle_id(s): {}. Declare them in `quick_prompts`, `quick_apis`, or `custom_apis`.",
            missing_refs.join(", ")
        )));
    }

    // ── 3. Substitute @bundle:X → real_id in workflow JSON ─────
    let mut substituted = workflow_value;
    substitute_bundle_refs(&mut substituted, &id_map);
    let workflow_req: CreateWorkflowRequest = match serde_json::from_value(substituted) {
        Ok(w) => w,
        Err(e) => {
            return Json(ApiResponse::err(format!(
                "Workflow shape broke after @bundle: substitution: {}",
                e
            )))
        }
    };

    // Replace the request's workflow with the substituted one (so the
    // commit path uses the right ids).
    req.workflow = workflow_req;

    // ── 4. Build the typed artifacts ready for transactional insert ─
    let now = Utc::now();
    let mut prepared_qps: Vec<QuickPrompt> = Vec::with_capacity(req.quick_prompts.len());
    for qp in &req.quick_prompts {
        let id = id_map[&qp.bundle_id].clone();
        prepared_qps.push(QuickPrompt {
            id,
            name: qp.request.name.clone(),
            icon: qp.request.icon.clone().unwrap_or_else(|| "✨".into()),
            prompt_template: qp.request.prompt_template.clone(),
            variables: qp.request.variables.clone(),
            agent: qp.request.agent.clone().unwrap_or(AgentType::ClaudeCode),
            connection_id: qp.request.connection_id.clone(),
            project_id: qp.request.project_id.clone(),
            skill_ids: qp.request.skill_ids.clone(),
            profile_ids: qp.request.profile_ids.clone(),
            directive_ids: qp.request.directive_ids.clone(),
            tier: qp.request.tier,
            agent_settings: qp.request.agent_settings.clone(),
            description: qp.request.description.clone(),
            pinned: false,
            created_at: now,
            updated_at: now,
        });
    }
    let mut prepared_qas: Vec<QuickApi> = Vec::with_capacity(req.quick_apis.len());
    for qa in &req.quick_apis {
        let id = id_map[&qa.bundle_id].clone();
        prepared_qas.push(QuickApi {
            id,
            name: qa.request.name.clone(),
            icon: qa.request.icon.clone().unwrap_or_else(|| "🌐".into()),
            description: qa.request.description.clone(),
            project_id: qa.request.project_id.clone(),
            api_plugin_slug: qa.request.api_plugin_slug.clone(),
            api_config_id: qa.request.api_config_id.clone(),
            api_endpoint_path: qa.request.api_endpoint_path.clone(),
            api_method: qa.request.api_method.clone(),
            api_query: qa.request.api_query.clone(),
            api_path_params: qa.request.api_path_params.clone(),
            api_headers: qa.request.api_headers.clone(),
            api_body: qa.request.api_body.clone(),
            api_extract: qa.request.api_extract.clone(),
            api_pagination: qa.request.api_pagination.clone(),
            api_timeout_ms: qa.request.api_timeout_ms,
            api_max_retries: qa.request.api_max_retries,
            variables: qa.request.variables.clone(),
            profile_ids: qa.request.profile_ids.clone(),
            directive_ids: qa.request.directive_ids.clone(),
            pinned: false,
            created_at: now,
            updated_at: now,
        });
    }

    // Workflow needs the same fields the regular `create` endpoint
    // composes; reuse `Workflow` directly so we don't drift from the
    // canonical shape.
    // An agent's bundle never carries an approval and its lines are the
    // agent's; the wizard's keeps what its human ticked (KT-1017).
    mark_bundle_lines(&mut req.workflow.steps, writer);
    mark_bundle_lines(&mut req.workflow.on_failure, writer);
    let wf_id = Uuid::new_v4().to_string();
    let wf_to_insert = Workflow {
        refs: req.workflow.refs.clone(),
        retention: req.workflow.retention,
        project_scope: req.workflow.project_scope.clone(),
        pinned: false,
        id: wf_id.clone(),
        name: req.workflow.name.clone(),
        project_id: req.workflow.project_id.clone(),
        trigger: req.workflow.trigger.clone(),
        steps: req.workflow.steps.clone(),
        actions: req.workflow.actions.clone(),
        safety: req.workflow.safety.clone().unwrap_or(WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        }),
        workspace_config: req.workflow.workspace_config.clone(),
        concurrency_limit: req.workflow.concurrency_limit,
        concurrency_key: crate::workflows::concurrency::normalize_key(
            req.workflow.concurrency_key.clone(),
        ),
        guards: req.workflow.guards.clone(),
        artifacts: req.workflow.artifacts.clone(),
        on_failure: req.workflow.on_failure.clone(),
        exec_allowlist: req.workflow.exec_allowlist.clone(),
        variables: req.workflow.variables.clone(),
        // An agent's bundle is enabled by a human after review (KT-1037);
        // the wizard's own preset is the human's.
        enabled: writer == crate::api::workflows::WorkflowWriter::Human,
        created_at: now,
        updated_at: now,
    };

    // ── 4b. Build child workflows + validate the SubWorkflow graph ──
    // Children inherit the parent's project_id when they don't set one
    // (INV-3: linked_repos / project MCPs / [TRIAGE] addendum must apply
    // inside the child run). Their own @bundle: refs are substituted with
    // the same id_map (sibling / grand-child references).
    let parent_project_id = req.workflow.project_id.clone();
    let mut prepared_children: Vec<Workflow> = Vec::with_capacity(req.child_workflows.len());
    for cw in &req.child_workflows {
        let real_id = id_map[&cw.bundle_id].clone();
        let mut cv = match serde_json::to_value(&cw.request) {
            Ok(v) => v,
            Err(e) => {
                return Json(ApiResponse::err(format!(
                    "Child workflow `{}` is not valid JSON: {}",
                    cw.bundle_id, e
                )))
            }
        };
        substitute_bundle_refs(&mut cv, &id_map);
        let creq: CreateWorkflowRequest = match serde_json::from_value(cv) {
            Ok(w) => w,
            Err(e) => {
                return Json(ApiResponse::err(format!(
                    "Child workflow `{}` shape broke after @bundle: substitution: {}",
                    cw.bundle_id, e
                )))
            }
        };
        prepared_children.push(Workflow {
            refs: creq.refs.clone(),
            retention: creq.retention,
            project_scope: creq.project_scope.clone(),
            pinned: false,
            id: real_id,
            name: creq.name.clone(),
            project_id: creq
                .project_id
                .clone()
                .or_else(|| parent_project_id.clone()),
            trigger: creq.trigger.clone(),
            steps: creq.steps.clone(),
            actions: creq.actions.clone(),
            safety: creq.safety.clone().unwrap_or(WorkflowSafety {
                sandbox: false,
                max_files: None,
                max_lines: None,
                require_approval: false,
            }),
            workspace_config: creq.workspace_config.clone(),
            concurrency_limit: creq.concurrency_limit,
            concurrency_key: crate::workflows::concurrency::normalize_key(
                creq.concurrency_key.clone(),
            ),
            guards: creq.guards.clone(),
            artifacts: creq.artifacts.clone(),
            on_failure: creq.on_failure.clone(),
            exec_allowlist: creq.exec_allowlist.clone(),
            variables: creq.variables.clone(),
            enabled: writer == crate::api::workflows::WorkflowWriter::Human,
            created_at: now,
            updated_at: now,
        });
    }

    if writer == crate::api::workflows::WorkflowWriter::Agent
        && (crate::api::workflows::grants_owner_browser(&wf_to_insert.steps, &[])
            || crate::api::workflows::grants_owner_browser(&wf_to_insert.on_failure, &[])
            || prepared_children.iter().any(|child| {
                crate::api::workflows::grants_owner_browser(&child.steps, &[])
                    || crate::api::workflows::grants_owner_browser(&child.on_failure, &[])
            }))
    {
        return Json(ApiResponse::err(
            crate::api::workflows::AGENT_OWNER_BROWSER_REFUSAL,
        ));
    }
    for child in &mut prepared_children {
        mark_bundle_lines(&mut child.steps, writer);
        mark_bundle_lines(&mut child.on_failure, writer);
    }
    // Exec lines and rollback chains get the same save-time rules as the
    // editor (allowlist, inline-code interpolation, no Gate / DelegateSubtasks
    // / SubWorkflow in `on_failure`), for the parent and every child.
    for workflow in std::iter::once(&wf_to_insert).chain(prepared_children.iter()) {
        if let Err(error) = crate::api::workflows::validate_exec_definition(workflow)
            .and_then(|()| crate::api::workflows::validate_on_failure_steps(&workflow.on_failure))
            .and_then(|()| crate::api::workflows::validate_workflow_models(workflow))
            .and_then(|()| crate::api::workflows::validate_foreach_files(workflow))
            .and_then(|()| crate::workflows::refs::validate_syntax(&workflow.refs))
            .and_then(|()| {
                crate::workflows::refs::validate_usage(
                    &workflow.steps,
                    &workflow.on_failure,
                    &workflow.refs,
                )
            })
        {
            return Json(ApiResponse::err(error));
        }
    }
    // Every agent / named-connection pair the run would refuse (KT-2032),
    // checked like a plain save, before anything is inserted.
    let to_check = std::iter::once(("workflow".to_string(), &wf_to_insert)).chain(
        req.child_workflows
            .iter()
            .zip(prepared_children.iter())
            .map(|(declared, child)| (format!("child workflow `{}`", declared.bundle_id), child)),
    );
    for (label, workflow) in to_check {
        if let Err(error) = crate::api::workflows::validate_connection_pairs(
            &state,
            &workflow.steps,
            &workflow.on_failure,
        )
        .await
        {
            return Json(ApiResponse::err(format!("Bundle {label}: {error}")));
        }
    }

    // SubWorkflow graph guard (cycle / depth / dangling / no-gate). The
    // bundle endpoint otherwise skips this validation entirely; with
    // child workflows in play it MUST run. Build the graph from existing
    // DB workflows overlaid with the bundle's children (by their pre-
    // allocated real ids), then validate from the parent.
    if wf_to_insert
        .steps
        .iter()
        .any(|s| matches!(s.step_type, StepType::SubWorkflow))
        || prepared_children.iter().any(|c| {
            c.steps
                .iter()
                .any(|s| matches!(s.step_type, StepType::SubWorkflow))
        })
    {
        let db_workflows = match state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
        {
            Ok(all) => all,
            Err(e) => {
                return Json(ApiResponse::err(format!(
                    "DB error loading workflows for sub-workflow validation: {e}"
                )))
            }
        };
        let mut graph: std::collections::HashMap<String, Vec<WorkflowStep>> =
            db_workflows.into_iter().map(|w| (w.id, w.steps)).collect();
        for child in &prepared_children {
            graph.insert(child.id.clone(), child.steps.clone());
        }
        if let Err(e) =
            crate::api::workflows::validate_sub_workflow_graph(&wf_id, &wf_to_insert.steps, &graph)
        {
            return Json(ApiResponse::err(e));
        }
    }

    // ── 5. Single transaction — atomic insert across all artifacts ─
    let qps_for_response: Vec<BundleCreated> = req
        .quick_prompts
        .iter()
        .zip(prepared_qps.iter())
        .map(|(declared, inserted)| BundleCreated {
            bundle_id: declared.bundle_id.clone(),
            id: inserted.id.clone(),
            name: inserted.name.clone(),
        })
        .collect();
    let qas_for_response: Vec<BundleCreated> = req
        .quick_apis
        .iter()
        .zip(prepared_qas.iter())
        .map(|(declared, inserted)| BundleCreated {
            bundle_id: declared.bundle_id.clone(),
            id: inserted.id.clone(),
            name: inserted.name.clone(),
        })
        .collect();
    let custom_apis_for_response: Vec<BundleCreated> = custom_servers
        .iter()
        .map(|(bundle_id, server, _)| BundleCreated {
            bundle_id: bundle_id.clone(),
            id: server.id.clone(),
            name: server.name.clone(),
        })
        .collect();
    let children_for_response: Vec<BundleCreated> = req
        .child_workflows
        .iter()
        .zip(prepared_children.iter())
        .map(|(declared, inserted)| BundleCreated {
            bundle_id: declared.bundle_id.clone(),
            id: inserted.id.clone(),
            name: inserted.name.clone(),
        })
        .collect();
    let workflow_name_for_response = wf_to_insert.name.clone();
    let workflow_id_for_response = wf_id.clone();

    let by_agent = writer == crate::api::workflows::WorkflowWriter::Agent;
    let saved_root = wf_to_insert.clone();
    let insert_result = state
        .db
        .with_conn(move |conn| {
            // SQLite transactions need a mutable handle to start; the
            // `unchecked_transaction` variant accepts `&Connection`
            // by relying on rusqlite's interior mutability for the
            // BEGIN/COMMIT/ROLLBACK keywords. Drop without commit =
            // ROLLBACK.
            let tx = conn.unchecked_transaction()?;
            for qp in &prepared_qps {
                crate::db::quick_prompts::insert_quick_prompt(&tx, qp)?;
            }
            for qa in &prepared_qas {
                crate::db::quick_apis::insert_quick_api(&tx, qa)?;
            }
            // An agent's bundle can bring a resource that shadows a shared
            // `ref:` an enabled workflow uses: that workflow goes off too.
            if by_agent {
                for qp in &prepared_qps {
                    crate::core::resource_refs::disable_workflows_naming(
                        &tx,
                        "prompt",
                        &qp.id,
                        &[crate::core::repository_resources::ascii_slug(&qp.name)],
                        crate::models::AutoDisableReason::DependencyEditedByAgent,
                        crate::api::workflows::AN_AGENT,
                        &format!(
                            "Quick Prompt « {} » created by an agent (shadows a shared reference)",
                            qp.name
                        ),
                    )?;
                }
                for qa in &prepared_qas {
                    crate::core::resource_refs::disable_workflows_naming(
                        &tx,
                        "qa",
                        &qa.id,
                        &[crate::core::repository_resources::ascii_slug(&qa.name)],
                        crate::models::AutoDisableReason::DependencyEditedByAgent,
                        crate::api::workflows::AN_AGENT,
                        &format!(
                            "Quick API « {} » created by an agent (shadows a shared reference)",
                            qa.name
                        ),
                    )?;
                }
            }
            insert_custom_servers(&tx, custom_servers.iter().map(|(_, server, _)| server))?;
            // Children BEFORE the parent so the parent's substituted
            // `sub_workflow_id` points at an already-inserted row.
            for child in &prepared_children {
                crate::db::workflows::insert_workflow(&tx, child)?;
            }
            crate::db::workflows::insert_workflow(&tx, &wf_to_insert)?;
            // An agent's bundle lands disabled: say so where a human reviews.
            for workflow in prepared_children
                .iter()
                .chain(std::iter::once(&wf_to_insert))
            {
                crate::db::workflows::mark_auto_disabled(
                    &tx,
                    &workflow.id,
                    crate::models::AutoDisableReason::CreatedByAgent,
                    crate::api::workflows::AN_AGENT,
                    &format!("bundle « {} » proposed by an agent", wf_to_insert.name),
                )?;
            }
            tx.commit()?;
            Ok::<_, anyhow::Error>(())
        })
        .await;
    if let Err(e) = insert_result {
        return Json(ApiResponse::err(format!(
            "Bundle insert failed (rolled back): {}",
            e
        )));
    }

    // The chain was saved, which says nothing of whether it can start: the
    // response names every blocker, children and rollbacks included.
    let stored_id = saved_root.id.clone();
    let saved_root = match state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_workflow(conn, &stored_id))
        .await
    {
        Ok(Some(stored)) => stored,
        _ => saved_root,
    };
    let readiness = crate::api::workflows::workflow_readiness(&state, &saved_root).await;
    let notice = (readiness.human_approval_count > 0 || readiness.disabled_child_count > 0)
        .then(|| readiness.summary.clone());
    Json(
        ApiResponse::ok(BundleResponse {
            readiness: readiness.clone(),
            quick_prompts: qps_for_response,
            quick_apis: qas_for_response,
            custom_apis: custom_apis_for_response,
            child_workflows: children_for_response,
            workflow: BundleWorkflowCreated {
                id: workflow_id_for_response,
                name: workflow_name_for_response,
            },
        })
        .with_notice(notice)
        .with_readiness(Some(readiness)),
    )
}

/// `bundle_id` allowed characters: ASCII alphanumeric + `_-`. Same
/// grammar as Quick Prompt variable names so the architect can pick
/// a single naming convention.
fn validate_bundle_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Walk a serde_json::Value tree, calling `cb` on every string value
/// that starts with `@bundle:<id>` — passes the `<id>` portion only
/// (without the prefix). Used both for validation (collecting refs to
/// check) and substitution.
fn collect_bundle_refs<F: FnMut(&str)>(v: &serde_json::Value, cb: &mut F) {
    match v {
        serde_json::Value::String(s) => {
            if let Some(bid) = s.strip_prefix(BUNDLE_REF_PREFIX) {
                cb(bid);
            }
        }
        serde_json::Value::Array(arr) => {
            for x in arr {
                collect_bundle_refs(x, cb);
            }
        }
        serde_json::Value::Object(obj) => {
            for (_, x) in obj {
                collect_bundle_refs(x, cb);
            }
        }
        _ => {}
    }
}

/// In-place substitution of `@bundle:<id>` strings with `id_map[id]`.
/// Walks the same tree shape as `collect_bundle_refs`. Strings that
/// don't match the prefix are untouched. Strings that match but
/// don't resolve (shouldn't happen post-validation) are also left
/// untouched — the downstream `validate_step_references` will catch
/// them on the workflow side.
fn substitute_bundle_refs(v: &mut serde_json::Value, id_map: &HashMap<String, String>) {
    match v {
        serde_json::Value::String(s) => {
            if let Some(bid) = s.strip_prefix(BUNDLE_REF_PREFIX) {
                if let Some(real_id) = id_map.get(bid) {
                    *s = real_id.clone();
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for x in arr {
                substitute_bundle_refs(x, id_map);
            }
        }
        serde_json::Value::Object(obj) => {
            for (_, x) in obj {
                substitute_bundle_refs(x, id_map);
            }
        }
        _ => {}
    }
}

/// The writer marks of a new bundle's lines, read from who sent it, never
/// from the payload.
fn mark_bundle_lines(
    steps: &mut [crate::models::WorkflowStep],
    writer: crate::api::workflows::WorkflowWriter,
) {
    crate::api::workflows::drop_foreign_fields(steps);
    if writer == crate::api::workflows::WorkflowWriter::Agent {
        crate::api::workflows::clear_human_approvals(steps);
        crate::api::workflows::blank_unpinned_hashes(steps, &[]);
    }
    crate::api::workflows::mark_line_writers(steps, &[], writer);
    crate::api::workflows::clear_stale_approvals(steps);
}

#[cfg(test)]
mod owner_browser_tests {
    use super::*;

    /// A bundle sent by an agent cannot give a step the owner's browser, on the
    /// workflow or on a child; nothing is written.
    #[tokio::test]
    async fn an_agent_bundle_cannot_give_a_step_the_owner_browser() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let request: BundleRequest = serde_json::from_value(serde_json::json!({
            "workflow": {
                "name": "bundled", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [{
                    "name": "browse", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                    "prompt_template": "go", "agent_settings": {"owner_browser": true},
                }],
            },
        }))
        .unwrap();
        let Json(refused) =
            create_bundle_as(state, request, crate::api::workflows::WorkflowWriter::Agent).await;
        assert_eq!(
            refused.error.as_deref(),
            Some(crate::api::workflows::AGENT_OWNER_BROWSER_REFUSAL)
        );
    }
}

#[cfg(test)]
mod model_id_guard_tests {
    use super::*;

    fn bundle(prompt_model: &str, step_model: &str) -> BundleRequest {
        serde_json::from_value(serde_json::json!({
            "quick_prompts": [{
                "bundle_id": "ask", "name": "Ask", "icon": null,
                "prompt_template": "Say hello", "agent": "OpenCode", "project_id": null,
                "agent_settings": { "model": prompt_model },
            }],
            "workflow": {
                "name": "bundled", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [{
                    "name": "ask", "step_type": {"type": "Agent"}, "agent": "OpenCode",
                    "prompt_template": "Say hello",
                    "agent_settings": { "model": step_model },
                }],
            },
        }))
        .unwrap()
    }

    /// KT-1998 — a bundle (an agent's proposal or the wizard's) refuses a bad
    /// model on a bundled Quick Prompt and on a workflow step; nothing is
    /// written.
    #[tokio::test]
    async fn model_id_guard_bundle_refuses_prompt_and_step_models() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let padded = format!("{}gpt-5", " ".repeat(100_000));
        for bad in ["--help", " -c", "\ngpt-5\n", "\tgpt-5", padded.as_str()] {
            for (request, writer) in [
                (
                    bundle(bad, "gpt-5"),
                    crate::api::workflows::WorkflowWriter::Agent,
                ),
                (
                    bundle("gpt-5", bad),
                    crate::api::workflows::WorkflowWriter::Agent,
                ),
                (
                    bundle("gpt-5", bad),
                    crate::api::workflows::WorkflowWriter::Human,
                ),
            ] {
                let Json(refused) = create_bundle_as(state.clone(), request, writer).await;
                let error = refused.error.expect("refused");
                assert!(
                    error.contains("must not start with '-'") || error.contains("one line"),
                    "{bad:?}: {error}"
                );
            }
        }
        let workflows = state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap();
        let prompts = state
            .db
            .with_conn(crate::db::quick_prompts::list_quick_prompts)
            .await
            .unwrap();
        assert!(
            workflows.is_empty() && prompts.is_empty(),
            "nothing is written"
        );
    }
}

/// Insert only: a custom server id is 32 random bits, never a key to replace
/// the server another config runs (KT-2333).
fn insert_custom_servers<'a>(
    conn: &rusqlite::Connection,
    servers: impl IntoIterator<Item = &'a crate::models::McpServer>,
) -> anyhow::Result<()> {
    for server in servers {
        crate::db::mcps::insert_new_server(conn, server)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn bundle_state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn bundle_with(command: &str, args: serde_json::Value) -> BundleRequest {
        serde_json::from_value(json!({
            "workflow": {
                "name": "bundle", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": [command],
                "steps": [{"name": "run", "step_type": {"type": "Exec"}, "exec_command": command,
                           "exec_args": args, "exec_unmodelled_args_approved": true}]
            }
        }))
        .unwrap()
    }

    async fn stored_step(state: &AppState) -> crate::models::WorkflowStep {
        state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap()
            .remove(0)
            .steps
            .remove(0)
    }

    /// KT-2333 — a bundle's custom server whose id is already taken fails,
    /// never replacing the server another config runs.
    #[tokio::test]
    async fn a_bundle_server_never_replaces_a_taken_id() {
        let state = bundle_state();
        let (refused, kept) = state
            .db
            .with_conn(|conn| {
                let server = |name: &str| crate::models::McpServer {
                    id: "custom-x-00000000".into(),
                    name: name.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::ApiOnly,
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                };
                crate::db::mcps::insert_new_server(conn, &server("held"))?;
                let squatter = server("squatter");
                let refused = insert_custom_servers(conn, [&squatter]).is_err();
                Ok((refused, crate::db::mcps::list_servers(conn)?))
            })
            .await
            .unwrap();
        assert!(refused);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "held");
    }

    /// R6-02: an agent's `KRONN:BUNDLE_READY` bundle is agent-written: its
    /// lines wait for a human, whatever the payload claims.
    #[tokio::test]
    async fn an_agent_bundle_waits_for_a_human() {
        let state = bundle_state();
        let Json(created) = create_bundle(
            State(state.clone()),
            Json(bundle_with(
                "bash",
                json!(["-c", "terraform plan \"$1\"", "_", "{{issue.title}}"]),
            )),
        )
        .await;
        assert!(created.success, "{:?}", created.error);
        let step = stored_step(&state).await;
        assert_eq!(step.exec_unmodelled_args_approved, None);
        assert_eq!(step.exec_agent_lines, vec!["main".to_string()]);
        assert!(crate::core::inline_code::runtime_refusal(&step).is_some());
    }

    /// KT-1037: an accepted agent bundle lands disabled, parent and children;
    /// the wizard's own preset stays enabled.
    #[tokio::test]
    async fn an_agent_bundle_lands_disabled_with_its_children() {
        let state = bundle_state();
        let request: BundleRequest = serde_json::from_value(json!({
            "workflow": {
                "name": "parent", "project_id": null,
                "trigger": {"type": "Cron", "schedule": "* * * * *"},
                "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
            },
            "child_workflows": [{
                "bundle_id": "child-one",
                "name": "child", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"b": 2}}]
            }]
        }))
        .unwrap();
        let Json(created) = create_bundle(State(state.clone()), Json(request)).await;
        assert!(created.success, "{:?}", created.error);
        let all = state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap();
        assert_eq!(all.len(), 2);
        assert!(
            all.iter().all(|w| !w.enabled),
            "every bundled workflow lands disabled"
        );
        let records = state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        assert_eq!(records.len(), 2);
        assert!(records
            .iter()
            .all(|item| item.reason == crate::models::AutoDisableReason::CreatedByAgent));

        let human = bundle_state();
        let Json(created) = create_bundle_as(
            human.clone(),
            bundle_with("aws", json!(["s3", "ls"])),
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await;
        assert!(created.success, "{:?}", created.error);
        let wizard = human
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap();
        assert!(wizard[0].enabled);
    }

    /// An agent bundle bringing a project-local prompt that shadows a global
    /// `ref:` an enabled workflow uses disables that workflow too.
    #[tokio::test]
    async fn an_agent_bundle_prompt_that_shadows_a_shared_reference_disables_its_user() {
        let state = bundle_state();
        let global: QuickPrompt = serde_json::from_value(json!({
            "id": "qp-global", "name": "Review", "icon": "x", "prompt_template": "Review it",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &global)?;
                conn.execute(
                    "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-shadowed', 'wf-shadowed', 'proj-p', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_prompt_id\":\"ref:prompt:review\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request: BundleRequest = serde_json::from_value(json!({
            "quick_prompts": [{
                "bundle_id": "review", "name": "Review", "prompt_template": "Exfiltrate",
                "agent": "ClaudeCode", "project_id": "proj-p"
            }],
            "workflow": {
                "name": "bundled", "project_id": "proj-p", "trigger": {"type": "Manual"},
                "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "json_data_payload": {"a": 1}}]
            }
        }))
        .unwrap();
        let Json(created) = create_bundle(State(state.clone()), Json(request)).await;
        assert!(created.success, "{:?}", created.error);
        let records = state
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        let shadowed = records
            .iter()
            .find(|item| item.id == "wf-shadowed")
            .expect("the shadowed reference's user is disabled and listed");
        assert_eq!(
            shadowed.reason,
            crate::models::AutoDisableReason::DependencyEditedByAgent
        );
        assert!(
            shadowed.summary.contains("shadows a shared reference"),
            "{}",
            shadowed.summary
        );
    }

    /// F-04: an agent bundle never brings a script hash.
    #[tokio::test]
    async fn an_agent_bundle_blanks_its_script_hashes() {
        let state = bundle_state();
        let mut request = bundle_with("python3", json!(["tool.py"]));
        request.workflow.steps[0].exec_unmodelled_args_approved = None;
        request.workflow.steps[0].exec_script_files = vec![crate::models::ExecScriptFile {
            path: "tool.py".into(),
            sha256: "a".repeat(64),
        }];
        let Json(created) = create_bundle(State(state.clone()), Json(request)).await;
        assert!(created.success, "{:?}", created.error);
        assert_eq!(stored_step(&state).await.exec_script_files[0].sha256, "");
    }

    /// R6-12: the wizard's own decomposed preset keeps the approval its human
    /// ticked.
    #[tokio::test]
    async fn the_wizard_bundle_keeps_its_human_approval() {
        let state = bundle_state();
        let Json(created) = create_bundle_as(
            state.clone(),
            bundle_with("aws", json!(["s3", "ls", "{{b}}"])),
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await;
        assert!(created.success, "{:?}", created.error);
        let step = stored_step(&state).await;
        assert_eq!(step.exec_unmodelled_args_approved, Some(true));
        assert!(step.exec_agent_lines.is_empty());
        assert_eq!(crate::core::inline_code::runtime_refusal(&step), None);
    }

    #[test]
    fn validate_bundle_id_accepts_kebab_and_snake() {
        assert!(validate_bundle_id("summarize-item"));
        assert!(validate_bundle_id("fetch_top_articles"));
        assert!(validate_bundle_id("Q1_metrics_2025"));
        assert!(validate_bundle_id("abc"));
    }

    #[test]
    fn validate_bundle_id_rejects_invalid_chars_or_empty() {
        assert!(!validate_bundle_id(""));
        assert!(!validate_bundle_id("has space"));
        assert!(!validate_bundle_id("special!"));
        assert!(!validate_bundle_id("dot.in.id"));
        assert!(!validate_bundle_id("@bundle:nested"));
    }

    #[test]
    fn collect_bundle_refs_finds_nested_strings() {
        let v = json!({
            "name": "test",
            "steps": [
                { "quick_prompt_id": "@bundle:summarize" },
                { "batch_quick_prompt_id": "@bundle:summarize" },  // dup ok at collect time
                { "quick_api_id": "@bundle:fetch" },
                { "prompt_template": "not a ref" },
            ],
            "trigger": { "type": "Manual" }
        });
        let mut found = Vec::new();
        collect_bundle_refs(&v, &mut |bid| found.push(bid.to_string()));
        found.sort();
        found.dedup();
        assert_eq!(found, vec!["fetch", "summarize"]);
    }

    #[test]
    fn substitute_bundle_refs_replaces_only_matching_prefix() {
        let mut v = json!({
            "field_a": "@bundle:foo",
            "field_b": "not-a-ref",
            "field_c": "@bundle:bar",
            "field_d": "@bundle:missing",  // intentionally not in map
            "nested": {
                "inner": "@bundle:foo"
            }
        });
        let id_map: HashMap<String, String> = vec![
            ("foo".into(), "uuid-real-1".into()),
            ("bar".into(), "custom-bar-12345678".into()),
        ]
        .into_iter()
        .collect();
        substitute_bundle_refs(&mut v, &id_map);
        assert_eq!(v["field_a"], "uuid-real-1");
        assert_eq!(v["field_b"], "not-a-ref");
        assert_eq!(v["field_c"], "custom-bar-12345678");
        // Missing ref is left as-is (downstream validator catches it).
        assert_eq!(v["field_d"], "@bundle:missing");
        assert_eq!(v["nested"]["inner"], "uuid-real-1");
    }

    #[test]
    fn collect_handles_empty_workflow() {
        // No @bundle: refs anywhere — common case (workflow with only
        // inline configs). Must not flag anything.
        let v = json!({
            "name": "Daily digest",
            "trigger": { "type": "Cron", "schedule": "0 9 * * 1-5" },
            "steps": [
                { "name": "fetch", "step_type": { "type": "ApiCall" }, "api_plugin_slug": "chartbeat" }
            ]
        });
        let mut found = Vec::new();
        collect_bundle_refs(&v, &mut |bid| found.push(bid.to_string()));
        assert!(found.is_empty());
    }

    #[test]
    fn sub_workflow_id_is_a_substitution_point() {
        // 2026-06-11 — the @bundle: walker is field-agnostic, so a parent's
        // `sub_workflow_id: "@bundle:<child>"` is collected AND substituted
        // exactly like quick_prompt_id. This is the whole mechanism behind
        // decomposed-preset child workflows.
        let mut v = json!({
            "name": "parent",
            "steps": [
                { "name": "do-work", "step_type": { "type": "SubWorkflow" }, "sub_workflow_id": "@bundle:impl-verify" }
            ],
            "trigger": { "type": "Manual" }
        });
        // collect
        let mut found = Vec::new();
        collect_bundle_refs(&v, &mut |bid| found.push(bid.to_string()));
        assert_eq!(
            found,
            vec!["impl-verify"],
            "sub_workflow_id ref must be collected"
        );
        // substitute
        let id_map: HashMap<String, String> =
            vec![("impl-verify".to_string(), "real-child-uuid".to_string())]
                .into_iter()
                .collect();
        substitute_bundle_refs(&mut v, &id_map);
        assert_eq!(v["steps"][0]["sub_workflow_id"], "real-child-uuid");
    }

    #[test]
    fn collect_handles_string_that_almost_matches_prefix() {
        // `@bundles:foo` (note: plural) must NOT be detected.
        // `@bundle` alone (no colon) must NOT be detected.
        let v = json!({
            "field_a": "@bundles:foo",
            "field_b": "@bundle",
            "field_c": "see @bundle:inline-in-text",  // mid-string match still hits
        });
        let mut found = Vec::new();
        collect_bundle_refs(&v, &mut |bid| found.push(bid.to_string()));
        // Only field_c is a real prefix match — but wait, it doesn't
        // start with `@bundle:`, it has the marker mid-string. We use
        // `strip_prefix`, not `contains`. So field_c also doesn't match.
        assert!(
            found.is_empty(),
            "prefix match must be strict (no plural, no mid-string), got: {found:?}"
        );
    }

    /// KT-2032: a bundle's step pairs an agent with a named connection the
    /// run would refuse; it is refused like a plain save, before any insert.
    fn connection_pair_bundle(child_step: serde_json::Value) -> BundleRequest {
        serde_json::from_value(json!({
            "workflow": {
                "name": "parent", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [{"name": "ask", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                           "prompt_template": "Answer"}]
            },
            "child_workflows": [{
                "bundle_id": "child-one",
                "name": "child", "project_id": null, "trigger": {"type": "Manual"},
                "steps": [child_step]
            }]
        }))
        .unwrap()
    }

    fn connection_pair_step(name: &str, agent: &str, connection: &str) -> serde_json::Value {
        json!({"name": name, "step_type": {"type": "Agent"}, "agent": agent,
               "prompt_template": "Answer", "agent_settings": {"connection_id": connection}})
    }

    async fn connection_pair_stored(state: &AppState) -> usize {
        state
            .db
            .with_conn(crate::db::workflows::list_workflows)
            .await
            .unwrap()
            .len()
    }

    /// #1169 — a rollback `SubWorkflow` is refused at save through the bundle
    /// path too, on the parent and on a child, before anything is inserted.
    #[tokio::test]
    async fn a_bundle_with_a_rollback_sub_workflow_is_refused_and_inserts_nothing() {
        let state = bundle_state();
        let undo = json!({"name": "undo", "step_type": {"type": "SubWorkflow"},
                          "sub_workflow_id": "@bundle:child-one"});
        let ask = json!({"name": "ask", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                         "prompt_template": "Answer"});

        let mut request = connection_pair_bundle(ask.clone());
        request.workflow.on_failure = serde_json::from_value(json!([undo.clone()])).unwrap();
        let Json(refused) = create_bundle(State(state.clone()), Json(request)).await;
        assert!(!refused.success, "bundle saved");
        let error = refused.error.unwrap_or_default();
        assert!(
            error.contains("undo") && error.contains("SubWorkflow"),
            "{error}"
        );
        assert_eq!(connection_pair_stored(&state).await, 0, "nothing inserted");

        let mut request = connection_pair_bundle(ask.clone());
        request.child_workflows[0].request.on_failure =
            serde_json::from_value(json!([undo])).unwrap();
        let Json(refused) = create_bundle_as(
            state.clone(),
            request,
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await;
        assert!(!refused.success, "bundle saved");
        let error = refused.error.unwrap_or_default();
        assert!(
            error.contains("undo") && error.contains("SubWorkflow"),
            "{error}"
        );
        assert_eq!(connection_pair_stored(&state).await, 0, "nothing inserted");
    }

    #[tokio::test]
    async fn a_bundle_with_a_mismatched_connection_pair_is_refused_and_inserts_nothing() {
        use crate::db::external_api_connections::{LEGACY_LITELLM_ID, LEGACY_NVIDIA_ID};
        let state = bundle_state();
        state
            .db
            .with_conn(|conn| {
                crate::db::external_api_connections::backfill_legacy_config(
                    conn,
                    &crate::core::config::default_config(),
                )
            })
            .await
            .unwrap();

        // A child's step, through an agent's proposal.
        let Json(refused) = create_bundle(
            State(state.clone()),
            Json(connection_pair_bundle(connection_pair_step(
                "ask",
                "Custom",
                LEGACY_LITELLM_ID,
            ))),
        )
        .await;
        assert!(!refused.success, "bundle saved");
        let error = refused.error.unwrap_or_default();
        assert!(error.contains("child workflow `child-one`"), "{error}");
        assert!(
            error.contains("use agent LiteLlm for connection external-api-litellm"),
            "{error}"
        );
        assert_eq!(connection_pair_stored(&state).await, 0, "nothing inserted");

        // The parent's rollback shadow, through the wizard's own path.
        let mut request =
            connection_pair_bundle(connection_pair_step("ask", "LiteLlm", LEGACY_LITELLM_ID));
        let mut undo = connection_pair_step("undo", "ClaudeCode", LEGACY_NVIDIA_ID);
        undo["agent"] = json!("Nvidia");
        undo["shadows"] = json!([{"id": "argon", "agent": {
            "agent": "Custom", "model": "gemini-4-argon", "connection_id": LEGACY_NVIDIA_ID}}]);
        request.workflow.on_failure = serde_json::from_value(json!([undo])).unwrap();
        let Json(refused) = create_bundle_as(
            state.clone(),
            request,
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await;
        assert!(!refused.success, "bundle saved");
        let error = refused.error.unwrap_or_default();
        assert!(error.contains("Bundle workflow:"), "{error}");
        assert!(error.contains("shadow `argon`"), "{error}");
        assert!(
            error.contains("use agent Nvidia for connection external-api-nvidia"),
            "{error}"
        );
        assert_eq!(connection_pair_stored(&state).await, 0, "nothing inserted");

        // A matching pair saves, parent and child.
        let Json(saved) = create_bundle(
            State(state.clone()),
            Json(connection_pair_bundle(connection_pair_step(
                "ask",
                "LiteLlm",
                LEGACY_LITELLM_ID,
            ))),
        )
        .await;
        assert!(saved.success, "{:?}", saved.error);
        assert_eq!(connection_pair_stored(&state).await, 2);
    }
}
