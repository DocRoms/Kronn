//! Kronn primitives exposed to HTTP agents (Ollama, LiteLLM).
//!
//! CLI agents reach these through the `kronn-internal` stdio bridge. HTTP
//! agents have no bridge process, so the orchestrator executes on their
//! behalf — in-process, against the same handlers the bridge calls over HTTP.
//!
//! The catalogue is deliberately small. Every tool costs context on a local
//! model with a tight window, and a model given forty options picks worse
//! than one given four. It exposes the API/Quick-API primitives plus the
//! compact Planning contract that every discussion agent needs to keep durable
//! task context honest.

use crate::agents::tools::{ToolCall, ToolExecutor, ToolOutcome};
use crate::core::skill_guide::GUIDES;
use crate::models::{
    AddPlanningBlockerRequest, AgentType, CreatePlanningTaskRequest, LinkPlanningDiscussionRequest,
    PlanningActor, PlanningActorKind, PlanningTaskListQuery, RemovePlanningBlockerRequest,
    UpdatePlanningDodItemRequest, UpdatePlanningTaskRequest,
};
use crate::AppState;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_audit_scope_tests.rs"]
mod audit_scope_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_quick_prompt_tests.rs"]
mod quick_prompt_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_attachment_tests.rs"]
mod attachment_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_quick_prompt_bench.rs"]
mod quick_prompt_bench;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_signal_bench.rs"]
mod signal_bench;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_tools_scope_tests.rs"]
mod tools_scope_tests;

#[cfg(test)]
#[path = "agent_tool_parity_tests.rs"]
mod tool_parity_tests;

#[path = "agent_tool_gate.rs"]
mod tool_gate;
pub use tool_gate::TEST_STEP_RUN_ID;

#[path = "agent_workflow_tools.rs"]
mod workflow_tools;

#[path = "agent_page_tools.rs"]
mod page_tools;

#[path = "agent_room_tools.rs"]
mod room_tools;

#[path = "agent_media_tools.rs"]
mod media_tools;

#[path = "agent_version_tools.rs"]
mod version_tools;

pub struct KronnToolExecutor {
    state: AppState,
    /// Scopes `api_call` to the calling conversation when there is one, so the
    /// broker can resolve project-scoped credentials the same way it does for
    /// CLI agents.
    disc_id: Option<String>,
    /// Explicit workflow project scope. Discussions derive the project from
    /// `disc_id`; workflow runs have no discussion and must never fall back to
    /// an arbitrary plugin configuration from another project.
    project_id: Option<String>,
    /// Present for workflow steps. Used for durable Planning attribution and
    /// to expose only the workflow-safe subset of the native catalogue.
    workflow_run_id: Option<String>,
    /// Durable attribution written to Planning's event log. The model cannot
    /// override this value in tool arguments.
    actor_id: String,
    /// Typed native provider for a discussion agent. Kept separately from the
    /// display label so execution authorization never parses presentation text.
    actor_type: Option<AgentType>,
    /// The User message that caused this run, when known.
    source_message_id: Option<String>,
    /// Durable dispatch that owns this native run. Unlike the message id this
    /// survives transcript rewrites and anchors resume-chain accounting.
    source_dispatch_job_id: Option<String>,
    /// This run is a worker inside its own execution room (KT-398). It narrows
    /// the catalogue: a worker has one task, already briefed, and no business
    /// browsing or mutating the backlog.
    worker_room: bool,
    delivery_only: bool,
    /// Principal-authored mechanical target for a tiny native HTTP worker.
    /// Kept separate from the prompt so the runner can freeze its catalogue.
    worker_scope: Option<crate::models::TaskWorkerScope>,
    /// An audit step (KT-924): the directory the file tools are scoped to, already
    /// resolved by the pipeline. Present only for `audit_arc`, and it narrows the
    /// catalogue to `AUDIT_TOOLS` — an audit has no discussion to scope a
    /// workspace to and no business with the plan, the REST plugins or the web.
    audit_workspace: Option<std::path::PathBuf>,
    /// KT-2527 — the directory a workflow step runs in: its run's worktree, or the
    /// checkout when the run is not isolated.
    step_workspace: Option<std::path::PathBuf>,
    /// The audit step's own target file, to refuse writing another step's.
    audit_step_target: Option<String>,
    /// KT-2457 — the repositories linked to the audited project, read-only.
    audit_linked: Vec<crate::agents::read_only_repos::VerifiedCheckout>,
    /// The agent and model the runner resolved for this launch, for API
    /// access policies; never re-read from the discussion afterwards.
    launch_identity: std::sync::Mutex<Option<crate::core::api_access::AgentIdentity>>,
    /// This run's bridge token (KT-1346): minted on first use, held as long
    /// as the executor, so its tools cross the same gate as a CLI agent's.
    bridge_token: std::sync::Mutex<Option<crate::core::bridge_token::BridgeTokenGuard>>,
    /// What a workflow step's media generations are keyed on (KT-1605).
    step_media: media_tools::StepMedia,
    /// The room an HTTP Agent step with a `room_id` is a member of (KT-1244).
    /// Its presence is what adds the room tools to the step's catalogue.
    step_room: Option<crate::workflows::step_room::StepRoomMember>,
    /// The room was at Accès complet when this run launched, so `git_commit` is
    /// offered; each call re-reads the level (KT-2400).
    room_commit: bool,
}

impl KronnToolExecutor {
    pub fn new(state: AppState, disc_id: Option<String>) -> Self {
        Self {
            state,
            disc_id,
            project_id: None,
            workflow_run_id: None,
            actor_id: "Kronn HTTP agent".into(),
            actor_type: None,
            source_message_id: None,
            source_dispatch_job_id: None,
            worker_room: false,
            delivery_only: false,
            worker_scope: None,
            audit_workspace: None,
            step_workspace: None,
            audit_step_target: None,
            audit_linked: Vec::new(),
            launch_identity: Default::default(),
            bridge_token: Default::default(),
            step_media: Default::default(),
            step_room: None,
            room_commit: false,
        }
    }

    /// Wrap into the `Arc` the runner takes, or `None` when tools are off.
    pub fn arc(
        state: AppState,
        disc_id: Option<String>,
        actor_type: AgentType,
        source_message_id: Option<String>,
        source_dispatch_job_id: Option<String>,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        let actor_id = crate::api::disc_helpers::agent_display_name(&actor_type);
        std::sync::Arc::new(Self {
            state,
            disc_id,
            project_id: None,
            workflow_run_id: None,
            actor_id,
            actor_type: Some(actor_type),
            source_message_id,
            source_dispatch_job_id,
            worker_room: false,
            delivery_only: false,
            worker_scope: None,
            audit_workspace: None,
            step_workspace: None,
            audit_step_target: None,
            audit_linked: Vec::new(),
            launch_identity: Default::default(),
            bridge_token: Default::default(),
            step_media: Default::default(),
            step_room: None,
            room_commit: false,
        })
    }

    /// [`Self::arc`] for a room turn: at Accès complet the run is offered
    /// `git_commit` in the repositories it may write (KT-2400).
    pub async fn arc_for_room(
        state: AppState,
        disc_id: Option<String>,
        actor_type: AgentType,
        source_message_id: Option<String>,
        source_dispatch_job_id: Option<String>,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        let mut executor = Self::new(state, disc_id);
        executor.actor_id = crate::api::disc_helpers::agent_display_name(&actor_type);
        executor.actor_type = Some(actor_type);
        executor.source_message_id = source_message_id;
        executor.source_dispatch_job_id = source_dispatch_job_id;
        executor.room_commit = executor.room_commit_open().await;
        std::sync::Arc::new(executor)
    }

    /// Whether this room turn may commit now: its roots say Accès complet.
    async fn room_commit_open(&self) -> bool {
        let Some(root) = self.workspace_root().await else {
            return false;
        };
        matches!(self.http_roots(&root).await, Ok(Some(roots)) if roots.commit_open)
    }

    /// Same run, but inside a worker's execution room: the catalogue is cut
    /// down to what delivering that one task needs.
    #[allow(clippy::too_many_arguments)]
    pub fn arc_for_worker_room(
        state: AppState,
        disc_id: Option<String>,
        actor_type: AgentType,
        source_message_id: Option<String>,
        source_dispatch_job_id: Option<String>,
        worker_scope: Option<crate::models::TaskWorkerScope>,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        Self::worker_tools(
            state,
            disc_id,
            actor_type,
            source_message_id,
            source_dispatch_job_id,
            worker_scope,
            false,
        )
    }

    pub fn worker_tools(
        state: AppState,
        disc_id: Option<String>,
        actor_type: AgentType,
        source_message_id: Option<String>,
        source_dispatch_job_id: Option<String>,
        worker_scope: Option<crate::models::TaskWorkerScope>,
        delivery_only: bool,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        let actor_id = crate::api::disc_helpers::agent_display_name(&actor_type);
        std::sync::Arc::new(Self {
            state,
            disc_id,
            project_id: None,
            workflow_run_id: None,
            actor_id,
            actor_type: Some(actor_type),
            source_message_id,
            source_dispatch_job_id,
            worker_room: true,
            delivery_only,
            worker_scope,
            audit_workspace: None,
            step_workspace: None,
            audit_step_target: None,
            audit_linked: Vec::new(),
            launch_identity: Default::default(),
            bridge_token: Default::default(),
            step_media: Default::default(),
            step_room: None,
            room_commit: false,
        })
    }

    /// Native tools for an HTTP Agent step. The workflow-safe catalogue has
    /// no discussion-bound plan mutations and carries explicit project/run
    /// attribution into API and Planning reads.
    pub fn workflow_arc(
        state: AppState,
        project_id: Option<String>,
        workflow_run_id: String,
        step_name: String,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        Self::workflow_room_arc(state, project_id, workflow_run_id, step_name, None, None)
    }

    /// [`Self::workflow_arc`] for a step that may be a member of a room
    /// (KT-1244): only then is the catalogue extended with the room tools, all
    /// bound to that room. `workspace` is the directory the step runs in.
    pub fn workflow_room_arc(
        state: AppState,
        project_id: Option<String>,
        workflow_run_id: String,
        step_name: String,
        room: Option<crate::workflows::step_room::StepRoomMember>,
        workspace: Option<std::path::PathBuf>,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        let mut executor =
            Self::workflow_executor(state, project_id, workflow_run_id, step_name, false);
        executor.step_room = room;
        executor.step_workspace = workspace;
        std::sync::Arc::new(executor)
    }

    /// The same catalogue for the Test button of one step. It has no run, so a
    /// press is its own scope for the media guard, never shared with another
    /// press, workflow or project; a dry run bills nothing.
    pub(crate) fn workflow_test_arc(
        state: AppState,
        project_id: Option<String>,
        step_name: String,
        dry_run: bool,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        std::sync::Arc::new(Self::workflow_executor(
            state,
            project_id,
            TEST_STEP_RUN_ID.to_string(),
            step_name,
            dry_run,
        ))
    }

    fn workflow_executor(
        state: AppState,
        project_id: Option<String>,
        workflow_run_id: String,
        step_name: String,
        dry_run: bool,
    ) -> Self {
        let test_invocation =
            (workflow_run_id == TEST_STEP_RUN_ID).then(|| uuid::Uuid::new_v4().to_string());
        Self {
            state,
            disc_id: None,
            project_id,
            actor_id: format!("Workflow {workflow_run_id} · {step_name}"),
            actor_type: None,
            workflow_run_id: Some(workflow_run_id),
            source_message_id: None,
            source_dispatch_job_id: None,
            worker_room: false,
            delivery_only: false,
            worker_scope: None,
            audit_workspace: None,
            step_workspace: None,
            audit_step_target: None,
            audit_linked: Vec::new(),
            launch_identity: Default::default(),
            bridge_token: Default::default(),
            step_media: media_tools::StepMedia {
                step_name,
                test_invocation,
                dry_run,
            },
            step_room: None,
            room_commit: false,
        }
    }

    /// Native file tools for an HTTP agent running an audit step (KT-924).
    ///
    /// `workspace` is the project directory the pipeline already resolved, handed
    /// over as-is rather than re-read from the database: it is the very directory
    /// the audit validates, snapshots and redacts, and `resolve_host_path` has
    /// already mapped it inside a container. Every path the model names is
    /// canonicalised against it and refused when it leaves it, exactly as for a
    /// discussion (KT-338). The catalogue is `AUDIT_TOOLS`: no shell, no web, no
    /// commit, nothing that reaches beyond the project.
    /// An audit step writes its own document; another step's target is that
    /// step's to write. Without this, a model filling `docs/AGENTS.md` also
    /// filled three later documents, and those steps then failed for having
    /// nothing to rewrite (run O6). The consolidation step reviews every
    /// document and stays free.
    fn foreign_step_target_refusal(&self, call: &ToolCall) -> Option<String> {
        let own = self.audit_step_target.as_deref()?;
        // Targets are under the run's docs root (KT-1192).
        let docs_root = self
            .audit_workspace
            .as_deref()
            .map(crate::core::docs_location::DocsRoot::of)
            .unwrap_or_default();
        if docs_root.strip(own) == Some("decisions.md") || own == "REVIEW" {
            return None;
        }
        if !matches!(
            call.name.as_str(),
            "write_file" | "edit_file" | "edit_lines" | "insert_after_line"
        ) {
            return None;
        }
        let path = call.arguments.get("path").and_then(|p| p.as_str())?;
        let normalized = normalized_rel(path);
        if normalized == own {
            return None;
        }
        let owner = crate::core::audit_steps::steps_for(crate::models::AuditKind::Full, &docs_root)
            .iter()
            .position(|step| step.target_file == normalized)?;
        Some(format!(
            "`{normalized}` is the document of audit step {}; this step writes `{own}`. \
             Leave `{normalized}` to its own step and write only `{own}` (and the detail \
             files this step's instructions name).",
            owner + 1
        ))
    }

    pub fn audit_arc(
        state: AppState,
        workspace: std::path::PathBuf,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        Self::audit_arc_for_step(state, workspace, None, Vec::new())
    }

    /// An audit executor that knows which step it serves: it refuses writes to
    /// the target file of another step of the chain. It reads the `linked`
    /// repositories of the project and never writes them (KT-2457).
    pub fn audit_arc_for_step(
        state: AppState,
        workspace: std::path::PathBuf,
        step_target: Option<&str>,
        linked: Vec<crate::agents::read_only_repos::VerifiedCheckout>,
    ) -> std::sync::Arc<dyn ToolExecutor> {
        std::sync::Arc::new(Self {
            state,
            disc_id: None,
            project_id: None,
            workflow_run_id: None,
            actor_id: "Kronn audit".into(),
            actor_type: None,
            source_message_id: None,
            source_dispatch_job_id: None,
            worker_room: false,
            delivery_only: false,
            worker_scope: None,
            audit_workspace: Some(workspace),
            step_workspace: None,
            audit_step_target: step_target.map(str::to_string),
            audit_linked: linked,
            launch_identity: Default::default(),
            bridge_token: Default::default(),
            step_media: Default::default(),
            step_room: None,
            room_commit: false,
        })
    }
}

/// A workspace path as the audit pipeline names its targets.
fn normalized_rel(path: &str) -> &str {
    path.trim().trim_start_matches("./").trim_start_matches('/')
}

/// A PEM or OpenSSH private key block, the header alone being enough.
fn holds_private_key(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.starts_with("-----BEGIN ") && line.ends_with("PRIVATE KEY-----")
    })
}

/// The tools an audit step hands an HTTP agent: read the project, write its
/// `docs/` deliverables, read its git history. Deliberately narrower than
/// `workflow_workspace_tool_catalogue`: `web_fetch` would send the model off the
/// project, `git_commit` would mutate history the audit never asked it to touch,
/// and the discussion readers have no room to read.
pub const AUDIT_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "edit_lines",
    "insert_after_line",
    "list_files",
    "find_files",
    "search_text",
    "git_status",
    "git_diff",
    "git_log",
];

fn audit_tool_catalogue() -> Vec<Value> {
    crate::api::agent_workspace_tools::tool_definitions()
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| AUDIT_TOOLS.contains(&name))
        })
        .collect()
}

fn ok(call: &ToolCall, content: Value) -> ToolOutcome {
    ToolOutcome {
        call: call.clone(),
        content,
        ok: true,
    }
}

/// Failures come back as data, not as a killed turn: a model that reads
/// "unknown tool" or "missing field" can correct itself, whereas aborting the
/// run just loses the conversation.
fn fail(call: &ToolCall, message: impl Into<String>) -> ToolOutcome {
    ToolOutcome {
        call: call.clone(),
        content: json!({ "error": message.into() }),
        ok: false,
    }
}

/// The advertised tool schemas. A free function so it can be asserted on
/// without standing up an `AppState` — it depends on nothing else.
/// Optional tool families used when KRONN_TIERED_TOOLS=1; full declarations are
/// the default. Core tools stay directly available for discovery. Loaded families
/// remain available for the run. Quick Prompt batch launch and deletion are omitted
/// to prevent unbounded fan-out and removal of saved run history.
pub const TOOL_FAMILIES: &[(&str, &str, &[&str])] = &[
    (
        "pages",
        "find, create and update shared Artifacts for workflow data: `page_list`, `page_get`, `page_create`, `page_update_html`, `page_add_dataset`",
        &["page_list", "page_get", "page_create", "page_update_html", "page_add_dataset"],
    ),
    (
        "media",
        "make an image, a video or, with a ComfyUI workflow the user saved, a 3D model or a sound: `media_generate`, `media_job_status`, `media_workflow_get`, `media_workflow_save` (the connection comes from `agent_list`, in the core)",
        &[
            "media_generate",
            "media_job_status",
            "media_workflow_get",
            "media_workflow_save",
        ],
    ),
    (
        "delegation",
        "give a task to a worker agent and follow it: `task_exec_prepare`, `task_exec_launch`, `task_exec_status`, `task_exec_review`",
        &[
            // Keep agent_list in the core so worker and media-provider discovery needs no
            // preliminary family load.
            "task_exec_prepare",
            "task_exec_launch",
            "task_exec_status",
            "agent_handover",
            "task_exec_resume",
            "task_exec_deliver",
            "task_exec_review",
            "task_exec_cancel",
            "task_exec_reassign",
            "agent_job_start",
            "agent_schedule_wake",
            "agent_resume_status",
            "agent_resume_cancel",
        ],
    ),
    (
        "edit",
        "change files in the workspace: `write_file`, `edit_file`, `edit_lines`, `insert_after_line`",
        &[
            "write_file",
            "edit_file",
            "edit_lines",
            "insert_after_line",
        ],
    ),
    (
        "automations",
        "save and run APIs, commands and prompts; author disabled workflows: `qa_create_draft`, `qa_update`, `qe_create_draft`, `qe_update`, `qe_run`, `qe_list`, `qp_list`, `qp_get`, `qp_run`, `qp_create_draft`, `qp_update`, `skill_get`, `skill_create`, `skill_update`, `workflow_list`, `workflow_get`, `workflow_step_schema`, `workflow_create_draft`, `workflow_update`",
        &[
            "qa_create_draft",
            "qa_update",
            "qe_create_draft",
            "qe_update",
            "qe_run",
            "qe_list",
            "qp_list",
            "qp_get",
            "qp_run",
            "qp_create_draft",
            "qp_update",
            "skill_get",
            "skill_create",
            "skill_update",
            "workflow_list",
            "workflow_get",
            "workflow_step_schema",
            "workflow_create_draft",
            "workflow_update",
        ],
    ),
];

/// Use full declarations by default. Native-model measurements in docs/research/
/// showed lower success with tiering; keep it opt-in via KRONN_TIERED_TOOLS=1.
pub(crate) fn tiered_tools_enabled() -> bool {
    explicit_tiering(
        crate::core::child_env::var("KRONN_TIERED_TOOLS")
            .ok()
            .as_deref(),
    )
}

fn explicit_tiering(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("1")
}

/// The first sentence of a tool's description, for the index a loaded family
/// returns. A weak model that received only names went looking elsewhere.
fn first_sentence(description: &str) -> String {
    let flat = description.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.find(". ") {
        Some(end) => flat[..=end].trim().to_string(),
        None => flat.chars().take(160).collect(),
    }
}

fn family_of(name: &str) -> Option<&'static str> {
    TOOL_FAMILIES
        .iter()
        .find(|(_, _, tools)| tools.contains(&name))
        .map(|(family, _, _)| *family)
}

pub fn declarations_for_family(family: &str) -> Vec<Value> {
    let Some((_, _, names)) = TOOL_FAMILIES.iter().find(|(id, _, _)| *id == family) else {
        return Vec::new();
    };
    full_discussion_catalogue()
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| names.contains(&name))
        })
        .collect()
}

fn tools_load_declaration() -> Value {
    let index = TOOL_FAMILIES
        .iter()
        .map(|(family, what, _)| format!("`{family}` — {what}"))
        .collect::<Vec<_>>()
        .join(" | ");
    json!({
        "type": "function",
        "function": {
            "name": "tools_load",
            "description": format!(
                "Load one family of Kronn tools, then use them. Families: {index}. A tool named there EXISTS and works; it is simply not declared yet, to keep this conversation small. So a tool you cannot see is never unavailable: it is one `tools_load` away, and saying it is missing is always wrong. Call `tools_load` with its family FIRST, then call the tool it named. A request needing two families loads them ONE AT A TIME: load the first, finish that part, then load the second and finish the rest. Do not look for another route, and never answer that it cannot be done."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "family": {
                        "type": "string",
                        "enum": TOOL_FAMILIES.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
                    },
                },
                "required": ["family"],
            },
        },
    })
}

/// The catalogue as it stands before the tiers are applied.
pub fn full_discussion_catalogue() -> Vec<Value> {
    let mut catalogue = tool_catalogue();
    catalogue.extend(room_workspace_tool_catalogue());
    catalogue.extend(orchestration_tool_catalogue());
    catalogue.extend(agent_resume_tool_catalogue());
    catalogue
}

/// Split a catalogue into what a run starts with, plus the index.
pub fn tiered(catalogue: Vec<Value>) -> Vec<Value> {
    let mut core: Vec<Value> = catalogue
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_none_or(|name| family_of(name).is_none())
        })
        .collect();
    core.push(tools_load_declaration());
    core
}

/// Built once: the declarations are static, and building them takes a
/// ~90 KiB debug frame on whichever deep runner stack asks for them (KT-1161).
static TOOL_CATALOGUE: std::sync::LazyLock<Vec<Value>> =
    std::sync::LazyLock::new(build_tool_catalogue);

pub(crate) fn tool_catalogue() -> Vec<Value> {
    TOOL_CATALOGUE.clone()
}

fn build_tool_catalogue() -> Vec<Value> {
    let dod = json!({
        "type": "array", "maxItems": crate::db::planning::MAX_DOD_ITEMS,
        "items": {
            "type": "object",
            "properties": {
                "id": { "type": ["string", "null"] },
                "sentence": { "type": "string", "maxLength": crate::db::planning::MAX_DOD_CHARS },
                "completed": { "type": "boolean" },
                "verification": { "type": ["string", "null"], "enum": ["worker", "post_integration", null] }
            },
            "required": ["sentence"]
        }
    });
    let mut catalogue = vec![
        json!({
            "type": "function",
            "function": {
                "name": "mcp_list",
                "description": "List this Kronn's API plugins (slug, purpose). Then \
                                api_endpoints(slug) shows one's paths.",
                "parameters": { "type": "object", "properties": {}, "required": [] },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "api_endpoints",
                "description": "List the endpoint paths one plugin exposes. Use the slug from \
                                mcp_list. Returns the paths you can pass to api_call.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "api_plugin_slug": { "type": "string", "description": "slug from mcp_list" },
                    },
                    "required": ["api_plugin_slug"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qa_list",
                "description": "List saved Quick APIs (pre-configured calls). Prefer running \
                                one of these over hand-building an api_call when it matches.",
                "parameters": { "type": "object", "properties": {}, "required": [] },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qe_list",
                "description": "List saved Quick Execs — the commands this instance can run \
                                for you. Pass one's id to agent_job_start; there is no other \
                                way to learn it. One marked `stale` cannot run until you fix \
                                it with qe_update.",
                "parameters": { "type": "object", "properties": {}, "required": [] },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qa_run",
                "description": "Execute a saved Quick API by id and return its result.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "quick_api_id": { "type": "string", "description": "id from qa_list" },
                        "variables": {
                            "type": "object",
                            "additionalProperties": { "type": "string" },
                            "description": "Values for the Quick API's variables, keyed by the \
                                            names qa_list reports in required_variables.",
                        },
                    },
                    "required": ["quick_api_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qe_run",
                "description": "Run a saved Quick Exec now and return its output. \
                                Shell-free: the saved argv runs directly, bounded to \
                                its project. For a long one, prefer agent_job_start, \
                                which survives this turn.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "quick_exec_id": { "type": "string", "description": "id from qe_list" },
                        "variables": {
                            "type": "object",
                            "additionalProperties": { "type": "string" },
                            "description": "Values for the names qe_list reports in required_variables.",
                        },
                    },
                    "required": ["quick_exec_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qa_create_draft",
                "description": "Save a new Quick API so this call can be replayed and \
                                audited instead of hand-built each time. Kronn injects \
                                the credentials; you never pass one. Shape and examples: \
                                tool_manual({tool: \"qa_create_draft\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "api_plugin_slug": { "type": "string", "description": "slug from mcp_list" },
                        "api_config_id": { "type": "string", "description": "config id from mcp_list" },
                        "api_endpoint_path": { "type": "string", "description": "path from api_endpoints" },
                        "api_method": { "type": "string", "description": "Defaults to GET." },
                        "api_query": { "type": "object", "additionalProperties": { "type": "string" } },
                        "api_path_params": { "type": "object", "additionalProperties": { "type": "string" } },
                        "api_body": { "type": "object" },
                        "project_id": { "type": "string", "description": "Omit: this room's project." },
                        "variables": {
                            "type": "array",
                            "items": { "type": "object" },
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["name", "api_plugin_slug", "api_config_id", "api_endpoint_path"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qa_update",
                "description": "Change a saved Quick API. Send only the fields you are \
                                changing; Kronn keeps the rest of the stored definition \
                                as it is.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "quick_api_id": { "type": "string", "description": "id from qa_list" },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "api_plugin_slug": { "type": "string" },
                        "api_config_id": { "type": "string" },
                        "api_endpoint_path": { "type": "string" },
                        "api_method": { "type": "string" },
                        "api_query": { "type": "object", "additionalProperties": { "type": "string" } },
                        "api_path_params": { "type": "object", "additionalProperties": { "type": "string" } },
                        "api_body": { "type": "object" },
                        "project_id": { "type": "string" },
                        "variables": {
                            "type": "array",
                            "items": { "type": "object" },
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["quick_api_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qp_list",
                "description": "List saved Quick Prompts available in this discussion, with their ids and required variables.",
                "parameters": {"type": "object", "properties": {}, "required": []},
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qp_get",
                "description": "Read one saved Quick Prompt whole (prompt_template, bindings) with its saved `versions`; `version: N` returns that version whole. Details: tool_manual({tool: \"qp_get\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "qp_id": {"type": "string", "description": "id from qp_list"},
                        "version": {"type": "integer"},
                    },
                    "required": ["qp_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qp_run",
                "description": "Launch one saved Quick Prompt in a new discussion, using its saved model, persona and rules. Tracking: tool_manual({tool: \"qp_run\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "qp_id": {"type": "string", "description": "id from qp_list"},
                        "vars": {"type": "object", "additionalProperties": {"type": "string"}},
                        "title": {"type": "string"},
                    },
                    "required": ["qp_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qp_create_draft",
                "description": "Save a reusable prompt without running it. Shape and model defaults: tool_manual({tool: \"qp_create_draft\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "description": {"type": "string"},
                        "icon": {"type": "string"},
                        "prompt_template": {"type": "string"},
                        "project_id": {"type": ["string", "null"], "description": "Defaults to this discussion's project. Explicit null creates a general prompt."},
                        "variables": {
                            "type": "array", "items": {"type": "object"},
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["name", "prompt_template"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qp_update",
                "description": "Change only the named fields of a saved Quick Prompt, keeping its model, persona and rules. Merge details: tool_manual({tool: \"qp_update\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "qp_id": {"type": "string", "description": "id from qp_list"},
                        "name": {"type": "string"},
                        "description": {"type": "string"},
                        "icon": {"type": "string"},
                        "prompt_template": {"type": "string"},
                        "variables": {
                            "type": "array", "items": {"type": "object"},
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["qp_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "skill_get",
                "description": "Read one skill whole (its markdown content); a custom skill lists its `versions`, and `custom-x@N` reads version N. Details: tool_manual({tool: \"skill_get\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "skill_id": {"type": "string", "description": "e.g. from a step's skill_ids"},
                    },
                    "required": ["skill_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "skill_create",
                "description": "Save a custom skill (version 1) in this discussion's project; `content` is its markdown body. Rules: tool_manual({tool: \"skill_create\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "description": {"type": "string"},
                        "icon": {"type": "string"},
                        "category": {"type": "string", "enum": ["Language", "Domain", "Business"]},
                        "content": {"type": "string"},
                        "license": {"type": "string"},
                        "project_id": {"type": "string"},
                    },
                    "required": ["name", "description", "icon", "category", "content"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "skill_update",
                "description": "Change only the named fields of a custom skill, same id: a new version; steps pinned to `custom-x@N` keep theirs. Rules: tool_manual({tool: \"skill_update\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "skill_id": {"type": "string"},
                        "name": {"type": "string"},
                        "description": {"type": "string"},
                        "icon": {"type": "string"},
                        "category": {"type": "string", "enum": ["Language", "Domain", "Business"]},
                        "content": {"type": "string"},
                        "license": {"type": "string"},
                    },
                    "required": ["skill_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qe_create_draft",
                "description": "Save a new Quick Exec: one command, its argv, its \
                                timeout. No shell — no pipes, no redirection, no \
                                globbing. Run a package script as `pnpm run <script>`: \
                                a shorthand (`pnpm build`) waits for a human. Shape and \
                                the argv rules: tool_manual({tool: \"qe_create_draft\"}).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "command": { "type": "string", "description": "The binary alone, no arguments." },
                        "args": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "One element per argument. `{{var}}` is substituted.",
                        },
                        "timeout_secs": { "type": "integer" },
                        "output_format": {
                            "type": "string",
                            "enum": ["text", "json", "csv", "lines"],
                            "description": "How the output is parsed for a caller.",
                        },
                        "project_id": { "type": "string", "description": "Omit: this room's project." },
                        "variables": {
                            "type": "array",
                            "items": { "type": "object" },
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["name", "command"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "qe_update",
                "description": "Change a saved Quick Exec. Send only the fields you are \
                                changing; Kronn keeps the rest of the stored definition \
                                as it is. The argv rules are the same as qe_create_draft.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "quick_exec_id": { "type": "string", "description": "id from qe_list" },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "command": { "type": "string" },
                        "args": { "type": "array", "items": { "type": "string" } },
                        "timeout_secs": { "type": "integer" },
                        "output_format": { "type": "string", "enum": ["text", "json", "csv", "lines"] },
                        "project_id": { "type": "string" },
                        "variables": {
                            "type": "array",
                            "items": { "type": "object" },
                            "description": "Each: {name, label, placeholder, required}. Both label and placeholder are required.",
                        },
                    },
                    "required": ["quick_exec_id"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "tool_manual",
                "description": "Read one tool's contract, `signals` for proposal schemas and UI actions, or a guide by `section`: `workflow-architect` before a workflow or an Artifact, `media-architect` before media. Omit `tool` to list manuals.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tool": { "type": "string", "description": "Omit to list." },
                        "section": { "type": "string", "description": "Guides only: a title from its contents." },
                    },
                    "required": [],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "api_call",
                "description": "Call a Kronn-configured API. Credentials are injected by \
                                Kronn server-side and never exposed. Use mcp_list first to \
                                find the plugin slug and endpoint path. A large response is \
                                shortened to fit your context window and cannot be re-read \
                                whole: pass `extract` to get only the part you need.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "api_plugin_slug": { "type": "string", "description": "slug from mcp_list" },
                        "api_config_id": { "type": "string", "description": "optional: only to pick one config of a plugin wired several times" },
                        "endpoint_path": { "type": "string", "description": "path from api_endpoints, e.g. /v1/sites" },
                        "method": { "type": "string", "description": "GET (default), POST, …" },
                        "query": { "type": "object", "description": "query-string parameters" },
                        "extract": {
                            "type": "object",
                            "description": "JSONPath applied to the API response; only what it selects comes back. E.g. {\"path\": \"$.data[*]['name','id']\"}.",
                            "properties": { "path": { "type": "string" } },
                            "required": ["path"],
                        },
                    },
                    "required": ["api_plugin_slug", "endpoint_path"],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "room_scope",
                "description": "Inspect project access or request it with project, access (code for edits) and reason. Check granted_by_trust or pending. A pending request already asks the human. Skip kronn-question.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Project name or id to ask for." },
                        "access": { "type": "string", "enum": ["read", "plan", "code"] },
                        "reason": { "type": "string", "description": "Why, for the human deciding." },
                    },
                    "required": [],
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "plan_get",
                "description": "Read this discussion's compact shared plan: primary objective, task rows by urgency within a byte budget, progress, and for rows left out their counts and the task_list call. Call before creating or changing tracked work.",
                "parameters": { "type": "object", "properties": {}, "required": [] },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_list",
                "description": "Find compact Planning task summaries: this discussion's by default, the whole project's with `scope: \"project\"`. The answer's `scope` says which. `total` counts every match, not just this page (subtasks included; archived only with `status=archived`); `project_totals` and `unassigned_total` come with the first page only. Use task_get after choosing one.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "scope": { "type": "string", "enum": ["discussion", "project"] },
                        "search": { "type": "string" },
                        "status": { "type": "string", "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"] },
                        "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                        "project_id": { "type": "string" },
                        "tag": { "type": "string" },
                        "with_discussion": { "type": "boolean" },
                        "cursor": { "type": "integer", "minimum": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                    },
                    "required": []
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_get",
                "description": "Read one Planning task by KT reference or UUID: description, DoD, blockers and its latest events without bodies (full_events: true returns the whole history).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "full_events": { "type": "boolean" }
                    },
                    "required": ["task_id"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_create",
                "description": "Create one task and atomically add it to this discussion's plan. Call plan_get first. Use one distinct idempotency_key per logical task when creating several. `external: true` also creates its ticket in the project's tracker; `ticket.state` says how that went.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "external": { "type": "boolean" },
                        "idempotency_key": { "type": "string" },
                        "description": { "type": "string" },
                        "status": { "type": "string", "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"] },
                        "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                        "parent_id": { "type": "string" },
                        "project_ids": { "type": "array", "items": { "type": "string" } },
                        "tags": { "type": "array", "items": { "type": "string" } },
                        "definition_of_done": dod,
                        "links": { "type": "array", "items": { "type": "object" } }
                    },
                    "required": ["title"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_update",
                "description": "Patch one Planning task by KT reference or UUID. Below Full access, agents can only read a task without a project. A supplied list (`tags`, `project_ids`, `definition_of_done`, `links`) replaces the whole list; omitted fields stay. `add_tags`, `remove_tags` and `add_definition_of_done` change single entries. Open tasks keep their board tags. A `definition_of_done` edit answers with `dod_adoption`: whether each live execution adopted it (one under review does at request_changes).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "title": { "type": "string" },
                        "description": { "type": "string" },
                        "status": { "type": "string", "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"] },
                        "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                        "parent_id": { "type": ["string", "null"] },
                        "blocked_reason": { "type": ["string", "null"] },
                        "rank": { "type": "integer" },
                        "project_ids": { "type": "array", "items": { "type": "string" } },
                        "tags": { "type": "array", "items": { "type": "string" } },
                        "add_tags": { "type": "array", "items": { "type": "string" } },
                        "remove_tags": { "type": "array", "items": { "type": "string" } },
                        "definition_of_done": dod,
                        "add_definition_of_done": { "type": "array" },
                        "links": { "type": "array", "items": { "type": "object" } }
                    },
                    "required": ["task_id"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_update_dod",
                "description": "Check or uncheck one DoD item atomically, using ids returned by task_get. A post_integration item is the principal's live check: ticking it needs evidence.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "dod_id": { "type": "string" },
                        "completed": { "type": "boolean" },
                        "evidence": { "type": "string" }
                    },
                    "required": ["task_id", "dod_id", "completed"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_link_discussion",
                "description": "Link an existing task to this discussion as active/later or as its primary objective.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "placement": { "type": "string", "enum": ["active", "later"] },
                        "is_primary": { "type": "boolean" },
                        "position": { "type": "integer" }
                    },
                    "required": ["task_id"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_add_blocker",
                "description": "Declare that one task is blocked by another. Cycles are rejected.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "blocker_task_id": { "type": "string" }
                    },
                    "required": ["task_id", "blocker_task_id"]
                },
            },
        }),
        json!({
            "type": "function",
            "function": {
                "name": "task_remove_blocker",
                "description": "Remove one dependency edge without changing task status or blocked reason. Safe to retry.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string" },
                        "blocker_task_id": { "type": "string" }
                    },
                    "required": ["task_id", "blocker_task_id"]
                },
            },
        }),
    ];
    catalogue.extend(workflow_tools::declarations());
    catalogue.extend(page_tools::declarations());
    catalogue
}

/// Discussion-bound task execution lifecycle for native HTTP agents. These are
/// intentionally separate from the general catalogue: workflow Agent steps have no
/// principal/worker room identity, and every schema omits caller ids because Kronn
/// derives them from the trusted executor.
/// Whether this name belongs to the orchestration catalogue.
///
/// Derived from the catalogue itself so a tool cannot be declared without being
/// routable. Declaring one and forgetting this step is invisible: the model is
/// told it has the tool, calls it, and is answered "unknown tool".
/// A stable idempotency key for a media generation the agent did not key
/// itself.
///
/// The server keys a job by whatever it is handed and falls back to a random
/// id, so an agent retrying the same generation creates a second job and pays
/// for the asset twice. Deriving the key from the request makes the retry
/// collapse onto the first job instead — the safe behaviour has to be the one
/// you get by saying nothing, because this one costs money.
///
/// The discussion is in the digest so two rooms asking for the same picture
/// still get their own asset; the tool arguments are, so changing anything the
/// operator would see in the result is a different job.
fn derived_media_idempotency_key(discussion_id: &str, arguments: &Value) -> String {
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    // v2: the connection is no longer part of the key. The server binds the
    // job to the connection it resolved, so an alias and the id it stands for
    // are one generation, and two connections are still two jobs.
    digest.update(b"kronn-agent-media-v2\0");
    digest.update(discussion_id.as_bytes());
    for field in [
        "modality",
        "prompt",
        "duration_secs",
        "resolution",
        "aspect_ratio",
        "generate_audio",
        "reference_asset_ids",
        "reference_mode",
    ] {
        digest.update(b"\0");
        digest.update(field.as_bytes());
        digest.update(b"=");
        // Serialised rather than stringified so `null`, `"1"` and `1` stay
        // distinguishable — a collision here is a generation silently skipped.
        digest.update(
            serde_json::to_string(arguments.get(field).unwrap_or(&Value::Null))
                .unwrap_or_default()
                .as_bytes(),
        );
    }
    // Only when asked: the key of every other request stays what it was.
    if arguments["transparent_background"] == true {
        digest.update(b"\0transparent_background");
    }
    for field in [
        "seed",
        "negative_prompt",
        "model",
        "seamless",
        "prompts",
        "inputs",
        "outputs",
    ] {
        if let Some(value) = arguments
            .get(field)
            .filter(|value| !value.is_null() && **value != false)
        {
            digest.update(format!("\0{field}={value}").as_bytes());
        }
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn is_orchestration_tool(name: &str) -> bool {
    orchestration_tool_catalogue()
        .iter()
        .any(|tool| tool["function"]["name"] == name)
}

enum ToolDispatch {
    DiscussionRead,
    DiscussionList,
    Workspace,
    Orchestration,
    Resume,
    Core,
}

fn tool_dispatch(name: &str) -> ToolDispatch {
    // A declared tool still needs to reach its handler. Media generation and
    // family loading both previously fell through at this boundary.
    match name {
        "disc_read" => ToolDispatch::DiscussionRead,
        "disc_list" => ToolDispatch::DiscussionList,
        // The family loader is declared by tiered(), outside the orchestration list.
        "tools_load" => ToolDispatch::Orchestration,
        _ if crate::api::agent_workspace_tools::TOOL_NAMES.contains(&name) => {
            ToolDispatch::Workspace
        }
        _ if is_orchestration_tool(name) => ToolDispatch::Orchestration,
        "agent_job_start"
        | "agent_schedule_wake"
        | "agent_resume_status"
        | "agent_resume_cancel" => ToolDispatch::Resume,
        _ => ToolDispatch::Core,
    }
}

fn orchestration_tool_catalogue() -> Vec<Value> {
    let tool = |name: &str, description: &str, properties: Value, required: Value| {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                },
            },
        })
    };
    let mut delivery_manifest_schema = crate::models::delivery_manifest_v1_schema();
    delivery_manifest_schema["description"] = json!(
        "DeliveryManifest v1. Every listed field is required, including empty arrays; use the exact task and DoD ids from the pinned worker brief."
    );
    let worker_scope_schema = json!({
        "type": "object",
        "description": "Optional, for a tiny HTTP worker edit. prelocalized_edit needs start_line and end_line, prelocalized_insert_after needs anchor_line.",
        "properties": {
            "mode": {"type": "string", "enum": ["prelocalized_edit", "prelocalized_insert_after"]},
            "path": {"type": "string", "minLength": 1},
            "start_line": {"type": "integer", "minimum": 1},
            "end_line": {"type": "integer", "minimum": 1},
            "anchor_line": {"type": "integer", "minimum": 1}
        },
        "required": ["mode", "path"],
        "additionalProperties": false
    });
    let validations_schema = |description: &str| {
        json!({
            "type": "array",
            "description": description,
            "items": {
                "type": "object",
                "properties": {
                    "command": {"type": "string", "minLength": 1, "description": "ONE allowlisted binary and literal arguments, no shell, run from the worktree root — contract in tool_manual({tool: \"task_exec_prepare\"})."},
                    "quick_exec_id": {"type": "string"},
                    "timeout_secs": {"type": "integer", "minimum": 1}
                },
                "required": ["command"],
                "additionalProperties": false
            }
        })
    };
    vec![
        tool(
            "agent_list",
            "List workers and media connections. Copy an available worker verbatim to task_exec_prepare. OpenCode needs a joined CLI session. Media slots do not depend on task availability. `detail` adds explanations and media options.",
            json!({"project_id":{"type":"string","description":"Optional target project with code access in this discussion."},"detail":{"type":"boolean"}}),
            json!([]),
        ),
        tool(
            "model_list",
            "Use before choosing a model. Lists types, cost, location and state. `answered` means a past reply, not permission to delegate. `unknown` means unspecified. `local: true` lists models classified as local.",
            crate::api::model_inventory::query_schema(),
            json!([]),
        ),
        tool(
            "review_request",
            "Use `head` and `reviewers` to send this project's masked diff and files to HTTP or Ollama. No tools. May be billed. Poll `review_id` while `status` is `running`. Verify findings in code.",
            crate::api::review_request::request_schema(),
            json!([]),
        ),
        tool(
            "agent_run",
            "Ask any agent or model of `model_list` and get its answer: `target` and `prompt`. While `state` is `queued` or `running`, call again with `run_id`. `mode: code` launches a worker on a ready task instead. May be billed.",
            crate::api::agent_run::request_schema(),
            json!([]),
        ),
        tool(
            "media_generate",
            "Generate an image or a video, or run a ComfyUI workflow the user saved; returns a job_id. Omit `connection_id`: Kronn picks it or names the candidates; never ask a human. Take duration, resolution and ratio from its `capabilities` (`agent_list({detail: true})`). Billed: keep a clip short. The asset lands here by itself. A video can start from a picture (`reference_asset_ids`): tool_manual media_generate. Method: media-architect.",
            json!({
                "connection_id": {"type": "string"},
                "model": {"type":"string", "description":"A model_list row with usable: true, or `workflow:<id>` of media_workflow_get. Default: the slot's."},
                "inputs": {"type": "object", "description": "Of a saved workflow, by name."},
                "outputs": {"type": "array", "items": {"type": "string"}},
                "modality": {"type": "string", "enum": ["image", "video"]},
                "prompt": {"type": "string"},
                "prompts": {"type": "array", "items": {"type": "string"}, "description": "Several results in ONE call, never one call each."},
                "resume_batch": {"type": "string", "description": "A batch id: redo what is missing."},
                "duration_secs": {"type": "integer"},
                "resolution": {"type": "string"},
                "aspect_ratio": {"type": "string"},
                "generate_audio": {"type": "boolean"},
                "transparent_background": {"type": "boolean"},
                "seed": {"type": "integer"},
                "negative_prompt": {"type": "string"},
                "seamless": {"type": "boolean"},
                "reference_asset_ids": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Image file ids of this room."
                },
                "wake_when_ready": {
                    "type": "boolean",
                    "description": "Wake you when it settles, success or failure."
                },
                "reference_mode": {
                    "type": "string",
                    "enum": ["first_frame", "last_frame", "reference"],
                    "description": "Default: first_frame."
                },
                "idempotency_key": {
                    "type": "string",
                    "description": "Same value: a retry, billed once. Default: derived from the request."
                }
            }),
            json!([]),
        ),
        tool(
            "media_workflow_get",
            "ComfyUI workflows the user saved: 3D, sound, any model. No argument: the list, with inputs and outputs. `id`: one, and what its ComfyUI lacks. `graph` or `prompt_id` (a past run): read one before saving it. Run one: media_generate with its `model`. Guide: media-architect.",
            json!({
                "id": {"type": "string"},
                "graph": {"type": "object"},
                "prompt_id": {"type": "string"},
                "endpoint": {"type": "string"},
                "full": {"type": "boolean"}
            }),
            json!([]),
        ),
        tool(
            "media_workflow_save",
            "Save a ComfyUI workflow, or change one (`id`): what you leave out is kept, or proposed from the graph. The user approves it before it runs. Read tool_manual media_workflow_get first.",
            json!({
                "id": {"type": "string"},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "needs": {"type": "string"},
                "graph": {"type": "object"},
                "prompt_id": {"type": "string"},
                "inputs": {"type": "array", "items": {"type": "object"}},
                "outputs": {"type": "array", "items": {"type": "object"}},
                "endpoint": {"type": "string"},
                "timeout_secs": {"type": "integer"}
            }),
            json!([]),
        ),
        tool(
            "media_job_status",
            "Read a generation or a batch by id: status, model, and the asset once ready. The asset reaches the discussion by itself: call only when this answer needs it.",
            json!({"job_id": {"type": "string", "description": "From `media_generate`."}}),
            json!(["job_id"]),
        ),
        tool(
            "task_exec_prepare",
            "Preflight a Todo task from this principal room. Returns launchable plus stable reasons; creates nothing. Call before launch. A local model takes one atomic unit only, with explicit scope and principal-owned mechanical validations; never for trust or protocol boundaries, concurrency, migrations, architecture or cross-cutting parity. The principal reviews the delivered SHA and runs its validations: at most one targeted local rework, then reassign to a stronger worker.",
            json!({
                "task_reference": {"type": "string"},
                "worker": {"type": "object", "description": "Typed MessageTarget: kind, agent_type, optional exact cli_session_id and tier."},
                "worker_scope_intent": {"type": "string", "enum": ["generic", "scoped"], "description": "scoped requires worker_scope; generic forbids it."},
                "worker_scope": worker_scope_schema,
                "validations": validations_schema("The gates you will launch with. A command that could never run makes launchable false, with the form that runs."),
                "base_rev": {"type": "string", "description": "The integration branch you will launch with; one checked out outside Kronn makes launchable false. Absent: the room's declared one."},
                "create_from": {"type": "string", "description": "Create a missing base_rev from this local branch, with a code grant or at Full access."},
                "max_review_rounds": max_review_rounds_schema()
            }),
            json!(["task_reference", "worker", "worker_scope_intent"]),
        ),
        tool(
            "task_exec_launch",
            "Launch a task accepted by preflight from this principal room. Creates a durable execution, child discussion and worktree. Use one stable idempotency_key for retries. Which work suits a local model: task_exec_prepare.",
            json!({
                "task_reference": {"type": "string"},
                "worker": {"type": "object"},
                "worker_scope_intent": {"type": "string", "enum": ["generic", "scoped"], "description": "Must exactly match the preflighted scope intent."},
                "worker_scope": {"type": "object", "description": "As preflighted."},
                "base_rev": {"type": "string", "description": "Branch the task starts from and merges back into. Defaults to the room's integration branch. If neither is set, launch fails (no fallback to `main`). Refused if checked out in the owner's checkout."},
                "create_from": {"type": "string", "description": "As preflighted."},
                "idempotency_key": {"type": "string"},
                "validations": {"type": "array", "items": {"type": "object"}, "description": "As preflighted: principal-owned gates run on the candidate before integration, never read from the worker's own manifest."},
                "max_review_rounds": max_review_rounds_schema(),
                "quota_fallback_agents": {"type": "array", "items": {"type": "string"}}
            }),
            json!(["task_reference", "worker", "worker_scope_intent"]),
        ),
        tool(
            "task_exec_status",
            "Follow an execution by id or task_reference. Use view run for state and next_call, compact for progress, full for evidence. wait_for accepts execution statuses such as AwaitingReview or Done.",
            json!({
                "task_execution_id": {"type": "string"},
                "task_reference": {"type": "string"},
                "view": {"type": "string", "enum": ["run", "compact", "full"]},
                "wait_for": {"type": "array", "items": {"type": "string"}},
                "timeout_secs": {"type": "integer", "minimum": 1}
            }),
            json!([]),
        ),
        tool(
            "agent_handover",
            "Pass task leadership with a MessageTarget in `to`. Omit `to` to recover after departure or lease expiry. Use the version from task_exec_status view run.",
            json!({"run_id":{"type":"string"}, "version":{"type":"string"}, "to":{"type":"object"}}),
            json!(["run_id","version"]),
        ),
        tool(
            "task_exec_resume",
            "As the parent-room principal, resume only when task_exec_status advises it.",
            json!({"task_execution_id": {"type": "string"}}),
            json!(["task_execution_id"]),
        ),
        tool(
            "task_exec_deliver",
            "As the exact native worker in its child room, submit a DeliveryManifest v1 and durably request principal review.",
            json!({
                "task_execution_id": {"type": "string"},
                "manifest": delivery_manifest_schema
            }),
            json!(["task_execution_id", "manifest"]),
        ),
        tool(
            "task_exec_review",
            "As the parent-room principal, submit a ReviewDecision v1. Evidence comes from your own validation, never from a mutable Planning checkbox. A request_changes comment must be actionable; on an integration held by a validation time limit, it sends the work back with that comment.",
            json!({
                "task_execution_id": {"type": "string"},
                "decision": {"type": "object", "description": "ReviewDecision v1: version \"1\" (string), task_ref, decision ('approve' | 'request_changes'), reviewed_head_sha (required for approve), dod_verifications [{dod_id, met, evidence, verification?}] (required for approve: one per DoD item except a live check, which is `post_integration` + met false, never a blocker), comment (required for request_changes), findings [{path?, line?, issue}]. Optional on request_changes for a committed fix: verify_only {head_sha (full), checks [{command, timeout_secs?}]}. Check verify_only_fallback for a full rework."}
            }),
            json!(["task_execution_id", "decision"]),
        ),
        tool(
            "task_exec_cancel",
            "Cancel an execution as its parent-room principal. The task status is NOT changed (to relaunch: task_update status=todo). preserve is the safe default; remove_if_clean refuses dirty or unproven worktrees.",
            json!({
                "task_execution_id": {"type": "string"},
                "reason": {"type": "string"},
                "cleanup_policy": {"type": "string", "enum": ["preserve", "remove_if_clean"]}
            }),
            json!(["task_execution_id", "reason"]),
        ),
        tool(
            "task_exec_reassign",
            "Amend an existing execution as its parent-room principal, keeping its durable child/worktree/checkpoints. ONE change per call: `worker` reassigns a blocked, interrupted or awaiting-review execution (a pending delivery is rejected); `validations` replaces its gates without relaunching. Contract: tool_manual({tool: \"task_exec_reassign\"}).",
            json!({
                "task_execution_id": {"type": "string"},
                "worker": {"type": "object", "description": "Typed MessageTarget, as agent_list gives it: kind, agent_type, optional exact cli_session_id and tier."},
                "validations": {"type": "array", "items": {"type": "object"}, "description": "The COMPLETE new set of gates, items as in task_exec_prepare; it replaces, never merges. [] removes every gate."},
                "extend_review_rounds": {"type": ["integer", "string"], "description": "Rounds to add, or \"unlimited\"."},
                "reason": {"type": "string"}
            }),
            json!(["task_execution_id", "reason"]),
        ),
    ]
}

/// `max_review_rounds` of `task_exec_prepare` / `task_exec_launch`.
fn max_review_rounds_schema() -> Value {
    json!({"type": ["integer", "string"], "description": "1-1000 or \"unlimited\"."})
}

/// The names a native orchestration tool declares. An argument outside them is
/// refused, not ignored: a silently dropped `target_ref` once launched on `main`.
fn unknown_argument_refusal(call: &ToolCall) -> Option<String> {
    let catalogue = orchestration_tool_catalogue();
    let declared = catalogue
        .iter()
        .find(|tool| tool["function"]["name"] == call.name.as_str())?["function"]["parameters"]
        ["properties"]
        .as_object()?
        .clone();
    let unknown: Vec<&str> = call
        .arguments
        .as_object()?
        .keys()
        .map(String::as_str)
        // `agent_run` hands the model it was given to the launch.
        .filter(|key| !declared.contains_key(*key) && *key != "worker_model")
        .collect();
    (!unknown.is_empty()).then(|| {
        let mut allowed: Vec<&str> = declared.keys().map(String::as_str).collect();
        allowed.sort_unstable();
        format!(
            "unknown argument(s) {}: {} accepts only {}",
            unknown.join(", "),
            call.name,
            allowed.join(", ")
        )
    })
}

/// Backend-owned continuations for native HTTP agents. A command can only be
/// a user-saved Quick Exec: the model never submits a shell string or cwd.
fn agent_resume_tool_catalogue() -> Vec<Value> {
    let tool = |name: &str, description: &str, properties: Value, required: Value| {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                },
            },
        })
    };
    vec![
        tool(
            "agent_job_start",
            "Start a backend-owned saved Quick Exec that survives this turn. Completion re-dispatches you exactly once with the durable job/result ids.",
            json!({
                "quick_exec_id": {"type": "string", "description": "id from qe_list."},
                "variables": {"type": "object", "additionalProperties": {"type": "string"}},
                "reason": {"type": "string"},
                "dedupe_key": {"type": "string", "description": "Stable logical key; reuse it on retry."},
                "task_execution_id": {"type": "string"}
            }),
            json!(["quick_exec_id", "reason", "dedupe_key"]),
        ),
        tool(
            "agent_schedule_wake",
            "Schedule one wake for external state that cannot notify Kronn. One pending timer per turn, even with a different key. End the turn so the wake can run. For media use wake_when_ready, for local commands use command jobs.",
            json!({
                "delay_seconds": {"type": "integer", "minimum": 1, "maximum": 604800},
                "reason": {"type": "string"},
                "dedupe_key": {"type": "string", "description": "Stable logical key; reuse it on retry."},
                "task_execution_id": {"type": "string"}
            }),
            json!(["delay_seconds", "reason", "dedupe_key"]),
        ),
        tool(
            "agent_resume_status",
            "Read durable command/wake state in this room. Omit job_id for the recent list.",
            json!({"job_id": {"type": "string"}}),
            json!([]),
        ),
        tool(
            "agent_resume_cancel",
            "Cancel one of your active durable command/wake jobs in this room.",
            json!({"job_id": {"type": "string"}}),
            json!(["job_id"]),
        ),
    ]
}

/// Web + workspace tools (KT-338). Offered only when the run has a discussion:
/// they are scoped to *its* workspace, and a workflow step has no discussion to
/// scope to — handing them out there would mean an unbounded filesystem.
fn workspace_tool_catalogue() -> Vec<Value> {
    let mut tools = crate::api::agent_workspace_tools::tool_definitions();
    // KT-340 — reading sibling rooms of the same project. Scoped there on purpose:
    // what an HTTP agent reads leaves for its host, so the boundary is the grouping
    // the user made, not the whole instance.
    tools.push(json!({
        "type": "function",
        "function": {
            "name": "disc_list",
            "description": "List the discussions of THIS project (id, title, agent), newest first. \
                            Use it to find a room by name instead of needing its UUID.",
            "parameters": { "type": "object", "properties": {
                "query": {"type": "string", "description": "Words of the title."},
                "limit": {"type": "integer", "description": "1-100, default 20."},
            }, "required": [] },
        },
    }));
    tools.push(json!({
        "type": "function",
        "function": {
            "name": "disc_read",
            "description": "Read recent messages of a discussion of THIS project. Omit \
                            `discussion_id` to re-read THIS one: that is how you recover what \
                            a long run shortened out of your own context. Returns the tail \
                            (most recent first requested `limit`, default 40, max 200) with \
                            `truncated` set when the room is longer. Each message has its id, date, \
                            author, model and the message it answers, when known. A room from another \
                            project is refused. Read-only.",
            "parameters": {
                "type": "object",
                "properties": {
                    "discussion_id": { "type": "string", "description": "UUID from disc_list. Omitted, this discussion." },
                    "limit": { "type": "integer", "description": "How many recent messages (1-200)." },
                },
                "required": [],
            },
        },
    }));
    tools
}

/// Workspace tools safe for a project-scoped workflow Agent step. A workflow
/// has no discussion identity, so it cannot read sibling rooms or prove that it
/// is the exact worker owning a managed orchestration worktree.
fn workflow_workspace_tool_catalogue() -> Vec<Value> {
    const DISCUSSION_ONLY: &[&str] = &["disc_list", "disc_read", "git_commit"];
    workspace_tool_catalogue()
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| !DISCUSSION_ONLY.contains(&name))
        })
        .collect()
}

fn workflow_tool_catalogue(has_project: bool) -> Vec<Value> {
    const WORKFLOW_TOOLS: &[&str] = &[
        "mcp_list",
        "api_endpoints",
        "qa_list",
        "qa_run",
        "api_call",
        "tool_manual",
        "page_list",
        "page_get",
        "page_create",
        "page_update_html",
        "page_add_dataset",
    ];
    let mut catalogue: Vec<Value> = tool_catalogue()
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"].as_str().is_some_and(|name| {
                WORKFLOW_TOOLS.contains(&name)
                    || (has_project && matches!(name, "task_list" | "task_get"))
            })
        })
        .collect();
    // The two media tools, and no other orchestration tool: the rest launch or
    // steer task executions, which a step cannot be the principal of.
    catalogue.extend(media_tools::workflow_declarations());
    catalogue
}

/// Tools a worker is never offered, and never runs even when it names one.
const NOT_FOR_A_WORKER: &[&str] = &[
    // A worker's room is not a room it is the agent of: no grants to ask for.
    "room_scope",
    // Backlog browsing and shaping — the principal owns the plan.
    "task_list",
    "task_create",
    "plan_get",
    "task_update",
    "task_update_dod",
    "task_link_discussion",
    "task_add_blocker",
    "task_remove_blocker",
    // Launching or steering OTHER executions from inside one.
    "agent_list",
    "model_list",
    "review_request",
    "agent_run",
    "task_exec_prepare",
    "task_exec_launch",
    "task_exec_cancel",
    "agent_handover",
    "task_exec_resume",
    "task_exec_reassign",
    "task_exec_review",
    // Durable jobs are a principal/recovery capability. A bounded worker
    // must finish this attempt or report what its no-shell boundary
    // prevented; spawning work behind the principal's back makes the
    // attempt and its review evidence impossible to reason about.
    "agent_job_start",
    // Its catalogue goes with it: offering the list without the only tool
    // that consumes it is precisely the wrong turn this filter removes.
    "qe_list",
    // And running one directly is the same capability by another route. A
    // worker has one task and is already briefed; choosing among the saved
    // commands of a project it is visiting is not part of that contract.
    // `qe_run` without `qe_list` would also be exactly the runnable-but-
    // undiscoverable shape this pair was just fixed for.
    "qe_run",
    // Authoring automations is a principal capability outright: a worker
    // that leaves a new Quick API behind has changed the instance, which
    // is not something its delivery can be reviewed against.
    "qa_create_draft",
    "qa_update",
    "qe_create_draft",
    "qe_update",
    "qp_list",
    "qp_get",
    "qp_run",
    "qp_create_draft",
    "qp_update",
    // Like a Quick Prompt: a worker leaves no library change behind.
    "skill_create",
    "skill_update",
    "agent_schedule_wake",
    "agent_resume_status",
    "agent_resume_cancel",
    "workflow_list",
    "workflow_get",
    "workflow_step_schema",
    "workflow_create_draft",
    "workflow_update",
];

/// Narrow the catalogue to what a worker needs to deliver its one task.
///
/// KT-398 — found by delegating a real task to a local model. The worker was
/// handed 22 tools, nine of them planning-management. Its first call failed on
/// a missing argument, and it fell back to what was on offer: `task_list`,
/// twelve times, until the per-tool budget cut it off. It never opened a file.
///
/// The brief is already in the prompt, and the task is already chosen — reading
/// or reshaping the backlog is the principal's job. Removing those tools is not
/// a guard against a bad model; it is refusing to offer a wrong turn. `task_get`
/// stays: reading its own task's DoD is legitimate.
fn worker_room_catalogue(catalogue: Vec<Value>) -> Vec<Value> {
    catalogue
        .into_iter()
        .filter_map(|mut tool| {
            let name = tool["function"]["name"].as_str()?;
            if NOT_FOR_A_WORKER.contains(&name) {
                return None;
            }
            if name == "task_exec_deliver" {
                // The model cannot know, and must never choose, the execution
                // capability that this trusted worker run already owns. The
                // task identity, Git facts and opaque DoD ids are equally
                // mechanical: Kronn owns them and injects them after authz.
                // Keep the public/principal schema unchanged, but let a native
                // HTTP worker author only the semantic delivery assertions.
                tool["function"]["description"] = json!(
                    "Submit the semantic delivery assertions for this exact worker run. Pass only `manifest`; Kronn derives the execution, task reference, Git HEAD, committed file inventory and DoD ids from trusted state. `dod_status` must contain exactly one `{met, evidence}` item per DoD, in the brief's order."
                );
                let mut manifest_schema =
                    tool["function"]["parameters"]["properties"]["manifest"].clone();
                let properties = manifest_schema["properties"]
                    .as_object_mut()
                    .expect("DeliveryManifest schema properties");
                for mechanical in [
                    "version",
                    "task_ref",
                    "head_sha",
                    "files_touched",
                ] {
                    properties.remove(mechanical);
                }
                let dod_items = properties["dod_status"]["items"]
                    .as_object_mut()
                    .expect("DeliveryManifest dod_status item schema");
                dod_items["required"] = json!(["met", "evidence"]);
                dod_items["properties"]
                    .as_object_mut()
                    .expect("DeliveryManifest dod_status properties")
                    .remove("dod_id");
                properties["tests"]["items"]["required"] =
                    json!(["name", "status", "evidence"]);
                properties["tests"]["items"]["additionalProperties"] = json!(false);
                properties["dod_status"]["items"]["additionalProperties"] = json!(false);
                // KT-1246 — a spawned worker states, explicitly, whether it ran
                // any test and which, instead of a sentence in its summary.
                properties["tests_executed"]["description"] = json!(
                    "Whether any test was actually executed in this run, and which commands. `executed: false` requires `which: []`; `executed: true` requires the commands that ran, matching at least one `tests` entry reported pass or fail."
                );
                properties["tests_executed"]["additionalProperties"] = json!(false);
                manifest_schema["additionalProperties"] = json!(false);
                manifest_schema["required"] = json!([
                    "tests",
                    "dod_status",
                    "docs",
                    "migrations",
                    "risks",
                    "limitations",
                    "summary",
                    "tests_executed"
                ]);
                tool["function"]["parameters"]["properties"] = json!({
                    "manifest": manifest_schema
                });
                tool["function"]["parameters"]["required"] = json!(["manifest"]);
            }
            Some(tool)
        })
        .collect()
}

#[async_trait::async_trait]
impl ToolExecutor for KronnToolExecutor {
    fn bind_launch_identity(&self, identity: crate::core::api_access::AgentIdentity) {
        if let Ok(mut bound) = self.launch_identity.lock() {
            *bound = Some(identity);
        }
    }

    fn catalogue(&self) -> Vec<Value> {
        if self.audit_workspace.is_some() {
            return audit_tool_catalogue();
        }
        let mut catalogue = tool_catalogue();
        if self.workflow_run_id.is_none() {
            // A discussion run gets the web and its workspace: without them an
            // HTTP agent can discuss work but never read a page, open a file or
            // produce one (KT-338).
            catalogue.extend(if self.room_commit && !self.worker_room {
                room_workspace_tool_catalogue()
            } else {
                workspace_tool_catalogue()
            });
            if self.disc_id.is_some() && self.actor_type.is_some() {
                catalogue.extend(orchestration_tool_catalogue());
                catalogue.extend(agent_resume_tool_catalogue());
            }
            if self.worker_room {
                let mut tools = worker_room_catalogue(catalogue);
                if self.delivery_only {
                    tools.retain(|tool| tool["function"]["name"] == "task_exec_deliver");
                }
                return tools;
            }
            // Outside a worker, only a room at Accès complet commits (KT-2316,
            // KT-2400): offered anywhere else, the tool is refused on every call.
            if !self.room_commit {
                catalogue.retain(|tool| tool["function"]["name"] != "git_commit");
            }
            // a discussion run may start on the core plus the index.
            return if tiered_tools_enabled() {
                tiered(catalogue)
            } else {
                catalogue
            };
        }
        let mut catalogue = workflow_tool_catalogue(self.project_id.is_some());
        // A workflow scoped to a project gets the same file, web and git tools as a
        // discussion: an Agent step asked to review or summarise a repository needs
        // to read it, and the guards (workspace-bounded paths, SSRF refusal, read-only
        // git) do not depend on a human watching. Cross-room reads stay out — they are
        // scoped to the run's own discussion, which a workflow does not have.
        if self.project_id.is_some() {
            catalogue.extend(workflow_workspace_tool_catalogue());
        }
        // KT-1244 — the step is a member of its room: read it, post in it, ask
        // in it. A step without a room is offered none of these.
        if self.step_room.is_some() {
            catalogue.extend(room_tools::declarations());
        }
        catalogue
    }

    fn delivery_only(&self) -> bool {
        self.delivery_only
    }

    fn run_mode(&self) -> crate::agents::tools::ToolRunMode {
        if self.audit_workspace.is_some() {
            crate::agents::tools::ToolRunMode::Audit
        } else if self.worker_room {
            crate::agents::tools::ToolRunMode::Worker
        } else {
            crate::agents::tools::ToolRunMode::General
        }
    }

    /// only a discussion run has someone to ask when a ceiling is
    /// reached; a workflow step or a worker keeps the plain ceilings.
    async fn ceiling_allowance(&self) -> crate::agents::tools::CeilingAllowance {
        let (Some(disc_id), Some(actor_type)) = (self.disc_id.clone(), self.actor_type.as_ref())
        else {
            return crate::agents::tools::CeilingAllowance::default();
        };
        if self.worker_room || self.workflow_run_id.is_some() {
            return crate::agents::tools::CeilingAllowance::default();
        }
        let agent = crate::db::discussions::format_agent_type(actor_type);
        match self
            .state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_ceiling_requests::take_allowance(conn, &disc_id, &agent)
            })
            .await
        {
            Ok(allowance) => allowance,
            Err(error) => {
                // An unreadable grant is no grant, but the ceiling can still
                // be put to the human.
                tracing::warn!(target: "kronn::agent::tools", %error, "ceiling allowance unreadable");
                crate::agents::tools::CeilingAllowance {
                    ask_on_ceiling: true,
                    ..Default::default()
                }
            }
        }
    }

    fn worker_scope(&self) -> Option<crate::models::TaskWorkerScope> {
        self.worker_scope.clone()
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutcome {
        // The worker catalogue leaves these out; a worker naming one anyway is
        // refused here too, before the gate and any handler.
        if (self.delivery_only && call.name != "task_exec_deliver")
            || (self.worker_room && NOT_FOR_A_WORKER.contains(&call.name.as_str()))
        {
            return fail(
                call,
                format!(
                    "tool `{}` is not available to a worker; use only the tools of this request",
                    call.name
                ),
            );
        }
        // KT-1346 — the same gate as a CLI agent's bridge call, before the tool runs.
        let gated = match self.gate(call).await {
            Ok(gated) => gated,
            Err(refusal) => return fail(call, refusal),
        };
        let call = gated.call.as_ref().unwrap_or(call);
        let outcome = async {
        // A model can name a tool it was never offered. In an audit the catalogue
        // is the whole contract, so anything outside it is refused before dispatch
        // reaches a handler that would honour it (`api_call`, plan writes…).
        if let Some(refusal) = self.foreign_step_target_refusal(call) {
            return fail(call, refusal);
        }
        if self.audit_workspace.is_some() && !AUDIT_TOOLS.contains(&call.name.as_str()) {
            return fail(
                call,
                format!(
                    "tool `{}` is not available during an audit; use only the file tools declared on this request",
                    call.name
                ),
            );
        }
        if self.workflow_run_id.is_some()
            && !self.catalogue().iter().any(|tool| {
                tool["function"]["name"]
                    .as_str()
                    .is_some_and(|name| name == call.name)
            })
        {
            return fail(
                call,
                format!(
                    "tool `{}` is not allowed in workflow Agent steps; use only the bounded catalogue declared on this request",
                    call.name
                ),
            );
        }
        // KT-1247 — any tool call a worker makes from its execution room is
        // activity: it pushes the silent-worker clock. Best effort, and a no-op
        // for every room that does not belong to a `Working` execution.
        if let Some(room) = self.disc_id.clone() {
            let _ = self
                .state
                .db
                .with_conn(move |conn| crate::db::orchestration::note_room_activity(conn, &room))
                .await;
        }
        use axum::extract::{Path, State};
        use axum::Json;

        // Handlers are invoked directly rather than over loopback HTTP: same
        // code path as the bridge's calls, minus a round-trip and an auth hop.
        // The step's own room tools (KT-1244) share their names with the CLI
        // bridge's, not its handlers: the catalogue check above already refused
        // them to a step that is not a member of a room.
        if self.workflow_run_id.is_some() && room_tools::NAMES.contains(&call.name.as_str()) {
            return self.execute_step_room_tool(call).await;
        }
        match tool_dispatch(&call.name) {
            ToolDispatch::DiscussionRead => return self.read_other_discussion(call).await,
            ToolDispatch::DiscussionList => return self.list_project_discussions(call).await,
            ToolDispatch::Workspace => return self.execute_workspace_tool(call).await,
            ToolDispatch::Orchestration
                if self.workflow_run_id.is_some()
                    && matches!(call.name.as_str(), "media_generate" | "media_job_status") =>
            {
                return self.workflow_media_tool(call).await
            }
            ToolDispatch::Orchestration
                if self.workflow_run_id.is_some()
                    && matches!(
                        call.name.as_str(),
                        "media_workflow_get" | "media_workflow_save"
                    ) =>
            {
                return self.media_workflow_tool(call, None).await
            }
            ToolDispatch::Orchestration => return self.execute_orchestration_tool(call).await,
            ToolDispatch::Resume => return self.execute_agent_resume_tool(call).await,
            ToolDispatch::Core => {}
        }
        match call.name.as_str() {
            "mcp_list" => {
                // Computed within the caller's project, so that no security
                // finding names another project's server, and without payloads.
                let project_id = self.effective_project_id().await;
                let full = self.full_access().await;
                let overview =
                    crate::api::mcps::overview_for(
                        &self.state,
                        (!full).then(|| project_id.clone()),
                        crate::api::mcps::ScanReader::Agent,
                    )
                        .await;
                match overview.map(serde_json::to_value) {
                    Ok(Ok(v)) => ok(call, compact_plugin_list(&v, project_id.as_deref(), full)),
                    Ok(Err(e)) => fail(call, format!("could not serialise result: {e}")),
                    Err(e) => fail(call, format!("DB error: {e}")),
                }
            }
            "api_endpoints" => {
                let Some(slug) = call.arguments["api_plugin_slug"].as_str() else {
                    return fail(call, "missing required field `api_plugin_slug`");
                };
                // The lists only: this call never shows the security scan.
                let lists = crate::api::mcps::overview_for(
                    &self.state,
                    None,
                    crate::api::mcps::ScanReader::Nobody,
                )
                .await;
                match lists {
                    Ok(d) => {
                        let project_id = self.effective_project_id().await;
                        let full = self.full_access().await;
                        match serde_json::to_value(d).ok().and_then(|v| {
                            let listed = compact_plugin_list(&v, project_id.as_deref(), full);
                            listed["plugins"]
                                .as_array()
                                .is_some_and(|plugins| plugins.iter().any(|p| p["slug"] == slug))
                                .then(|| compact_endpoints(&v, slug))
                                .flatten()
                        }) {
                            Some(v) => ok(call, v),
                            None => fail(
                                call,
                                format!("no in-scope plugin `{slug}` with an API spec — call mcp_list first"),
                            ),
                        }
                    }
                    Err(e) => fail(call, e.to_string()),
                }
            }
            "qa_list" => {
                let Json(res) = crate::api::quick_apis::list(State(self.state.clone())).await;
                match (res.success, res.data) {
                    (true, Some(d)) => match serde_json::to_value(d) {
                        Ok(v) => {
                            let project_id = self.effective_project_id().await;
                            let full = self.full_access().await;
                            ok(call, compact_quick_apis(&v, project_id.as_deref(), full))
                        }
                        Err(e) => fail(call, format!("could not serialise result: {e}")),
                    },
                    _ => fail(call, res.error.unwrap_or_else(|| "call failed".into())),
                }
            }
            "tool_manual" => ok(
                call,
                tool_manual(
                    call.arguments["tool"].as_str(),
                    call.arguments["section"].as_str(),
                ),
            ),
            "page_list" | "page_get" | "page_create" | "page_update_html" | "page_add_dataset" => {
                self.execute_page_tool(call).await
            }
            "workflow_list"
            | "workflow_get"
            | "workflow_step_schema"
            | "workflow_create_draft"
            | "workflow_update" => self.execute_workflow_tool(call).await,
            "skill_get" | "qp_get" => self.execute_version_tool(call).await,
            "skill_create" | "skill_update" => {
                let caller = gated
                    .admitted
                    .as_ref()
                    .map(|admitted| axum::Extension(admitted.caller.clone()));
                self.execute_skill_write(call, caller).await
            }
            "qp_list" => {
                let Json(res) = crate::api::quick_prompts::list(State(self.state.clone())).await;
                match (res.success, res.data) {
                    (true, Some(items)) => {
                        let project_id = self.effective_project_id().await;
                        let full = self.full_access().await;
                        ok(call, compact_quick_prompts(&items, project_id.as_deref(), full))
                    }
                    _ => fail(call, res.error.unwrap_or_else(|| "call failed".into())),
                }
            }
            "qp_create_draft" => {
                let project_id = self.effective_project_id().await;
                let full = self.full_access().await;
                let request = match quick_prompt_write_request(
                    None,
                    &call.arguments,
                    project_id.as_deref(),
                    full,
                ) {
                    Ok(request) => request,
                    Err(error) => return fail(call, error),
                };
                let Json(res) = crate::api::quick_prompts::create_as(
                    self.state.clone(),
                    request,
                    Some(self.actor_id.clone()),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "qp_update" | "qp_run" => {
                let Some(id) = call.arguments["qp_id"].as_str() else {
                    return fail(call, "missing required field `qp_id`");
                };
                let lookup = id.to_owned();
                let saved = self
                    .state
                    .db
                    .with_conn(move |conn| {
                        crate::db::quick_prompts::get_quick_prompt(conn, &lookup)
                    })
                    .await;
                let saved = match saved {
                    Ok(saved) => saved,
                    Err(error) => return fail(call, format!("DB error: {error}")),
                };
                let project_id = self.effective_project_id().await;
                let full = self.full_access().await;
                let Some(saved) = saved.filter(|qp| {
                    project_is_in_scope(qp.project_id.as_deref(), project_id.as_deref(), full)
                }) else {
                    return fail(call, "Quick Prompt is not available in this discussion's scope — call qp_list again");
                };
                if call.name == "qp_update" {
                    let request = match quick_prompt_write_request(
                        Some(&saved),
                        &call.arguments,
                        project_id.as_deref(),
                        full,
                    ) {
                        Ok(request) => request,
                        Err(error) => return fail(call, error),
                    };
                    // An agent's edit: dependent workflows lose their activation.
                    let Json(res) = crate::api::quick_prompts::update_as(
                        self.state.clone(),
                        saved.id,
                        request,
                        Some(self.actor_id.clone()),
                    )
                    .await;
                    unwrap_api(call, res.success, res.data, res.error)
                } else {
                    let request = crate::api::mcp_remote::McpQpRunRequest {
                        session_credential: None,
                        qp_id: saved.id,
                        vars: call.arguments["vars"]
                            .as_object()
                            .map(|values| {
                                values
                                    .iter()
                                    .map(|(name, value)| (name.clone(), as_plain_string(value)))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        agent: None,
                        project_id: None,
                        title: call.arguments["title"].as_str().map(str::to_owned),
                        workspace_mode: None,
                        fallback_project_id: None,
                        base_branch: None,
                        launch: Some(crate::core::launch_context::LaunchContext {
                            discussion_id: self.disc_id.clone(),
                            project_id: project_id.clone(),
                            ..Default::default()
                        }),
                    };
                    // The estimate counts only the principal's project's launches.
                    let Json(res) = crate::api::mcp_remote::qp_run_scoped(
                        &self.state,
                        Some(project_id),
                        request,
                        Some(self.trust_origin()),
                    )
                    .await;
                    unwrap_api(call, res.success, res.data, res.error)
                }
            }
            "qe_run" => {
                let Some(id) = call.arguments["quick_exec_id"].as_str() else {
                    return fail(call, "missing required field `quick_exec_id`");
                };
                // Scoped exactly like agent_job_start, and for the same reason:
                // a Quick Exec belongs to a project, and a room of another one
                // must not be able to start it by naming its id.
                let project_id = self.effective_project_id().await;
                let lookup = id.to_string();
                let saved = self
                    .state
                    .db
                    .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &lookup))
                    .await
                    .ok()
                    .flatten();
                let full = self.full_access().await;
                let Some(saved) = saved.filter(|saved| full || match project_id.as_deref() {
                    Some(project_id) => saved
                        .project_id
                        .as_deref()
                        .is_none_or(|id| id == project_id),
                    None => saved.project_id.is_none(),
                }) else {
                    return fail(
                        call,
                        "Quick Exec is not available in this discussion's scope — call qe_list again",
                    );
                };
                let request = crate::models::RunQuickExecRequest {
                    variables: call.arguments["variables"]
                        .as_object()
                        .map(|values| {
                            values
                                .iter()
                                .map(|(name, value)| (name.clone(), as_plain_string(value)))
                                .collect()
                        })
                        .unwrap_or_default(),
                    launch: None,
                };
                let Json(res) = crate::api::quick_execs::run(
                    State(self.state.clone()),
                    Path(saved.id.clone()),
                    None,
                    Json(request),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "qa_create_draft" => {
                let request = match serde_json::from_value::<crate::models::CreateQuickApiRequest>(
                    call.arguments.clone(),
                ) {
                    Ok(request) => request,
                    Err(error) => return fail(call, format!("invalid Quick API: {error}")),
                };
                let Json(res) = crate::api::quick_apis::create_as(
                    self.state.clone(),
                    request,
                    Some(self.actor_id.clone()),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "qa_update" => {
                let Some(id) = call.arguments["quick_api_id"].as_str() else {
                    return fail(call, "missing required field `quick_api_id`");
                };
                let lookup = id.to_string();
                let existing = self
                    .state
                    .db
                    .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &lookup))
                    .await
                    .ok()
                    .flatten();
                let project_id = self.effective_project_id().await;
                let full = self.full_access().await;
                let Some(existing) =
                    existing.filter(|qa| quick_api_is_in_scope(qa, project_id.as_deref(), full))
                else {
                    return fail(
                        call,
                        "Quick API is not available in this discussion's scope — call qa_list again",
                    );
                };
                let merged = match merged_definition(&existing, &call.arguments) {
                    Ok(merged) => merged,
                    Err(error) => return fail(call, format!("invalid Quick API: {error}")),
                };
                // An agent's edit: dependent workflows lose their activation.
                let Json(res) = crate::api::quick_apis::update_as(
                    self.state.clone(),
                    existing.id.clone(),
                    merged,
                    Some(self.actor_id.clone()),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "qe_create_draft" => {
                let mut request = match serde_json::from_value::<
                    crate::models::CreateQuickExecRequest,
                >(call.arguments.clone())
                {
                    Ok(request) => request,
                    Err(error) => return fail(call, format!("invalid Quick Exec: {error}")),
                };
                // KT-2212 (X1): this room's project, never another one or global.
                let project_id = self.effective_project_id().await;
                if let Err(error) = crate::api::quick_execs::confine_to_agent_project(
                    project_id.as_deref(),
                    &mut request.project_id,
                ) {
                    return fail(call, error);
                }
                let mut origin = self.trust_origin();
                origin.project_id = project_id;
                let Json(res) = crate::api::quick_execs::create_as_by(
                    self.state.clone(),
                    request,
                    Some(self.actor_id.clone()),
                    origin,
                )
                .await;
                if let Some(item) = &res.data {
                    crate::api::quick_execs::announce_activation(
                        &self.state,
                        self.disc_id.as_deref(),
                        item,
                    )
                    .await;
                }
                unwrap_api_noticed(call, res)
            }
            "qe_update" => {
                let Some(id) = call.arguments["quick_exec_id"].as_str() else {
                    return fail(call, "missing required field `quick_exec_id`");
                };
                let lookup = id.to_string();
                let existing = self
                    .state
                    .db
                    .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &lookup))
                    .await
                    .ok()
                    .flatten();
                let project_id = self.effective_project_id().await;
                let full = self.full_access().await;
                let Some(existing) = existing.filter(|saved| full || match project_id.as_deref() {
                    Some(project_id) => saved
                        .project_id
                        .as_deref()
                        .is_none_or(|id| id == project_id),
                    None => saved.project_id.is_none(),
                }) else {
                    return fail(
                        call,
                        "Quick Exec is not available in this discussion's scope — call qe_list again",
                    );
                };
                let mut merged: crate::models::CreateQuickExecRequest =
                    match merged_definition(&existing, &call.arguments) {
                        Ok(merged) => merged,
                        Err(error) => return fail(call, format!("invalid Quick Exec: {error}")),
                    };
                // KT-2212 (X1): an agent edits its own project's lines only (a
                // global line runs in every project), and never moves one.
                if let Err(error) = crate::api::quick_execs::confine_agent_update(
                    project_id.as_deref(),
                    &existing,
                    &mut merged.project_id,
                ) {
                    return fail(call, error);
                }
                let mut origin = self.trust_origin();
                origin.project_id = project_id;
                // An agent's edit: the line waits again and the workflows that
                // use this Quick Exec lose their activation (KT-2212).
                let Json(res) = crate::api::quick_execs::update_as_by(
                    self.state.clone(),
                    existing.id.clone(),
                    merged,
                    Some(self.actor_id.clone()),
                    origin,
                )
                .await;
                if let Some(item) = &res.data {
                    crate::api::quick_execs::announce_activation(
                        &self.state,
                        self.disc_id.as_deref(),
                        item,
                    )
                    .await;
                }
                unwrap_api_noticed(call, res)
            }
            "qe_list" => {
                let Json(res) = crate::api::quick_execs::list(State(self.state.clone())).await;
                match (res.success, res.data) {
                    (true, Some(items)) => {
                        let project_id = self.effective_project_id().await;
                        let full = self.full_access().await;
                        ok(call, compact_quick_execs(&items, project_id.as_deref(), full))
                    }
                    _ => fail(call, res.error.unwrap_or_else(|| "call failed".into())),
                }
            }
            "qa_run" => {
                let Some(id) = call.arguments["quick_api_id"].as_str() else {
                    return fail(call, "missing required field `quick_api_id`");
                };
                let project_id = self.effective_project_id().await;
                let qa_id = id.to_string();
                let qa = self
                    .state
                    .db
                    .with_conn(move |conn| crate::db::quick_apis::get_quick_api(conn, &qa_id))
                    .await
                    .ok()
                    .flatten();
                let full = self.full_access().await;
                let Some(qa) = qa.filter(|qa| quick_api_is_in_scope(qa, project_id.as_deref(), full))
                else {
                    return fail(call, "Quick API is not available in this workflow/discussion scope — call qa_list again");
                };
                let variables = call.arguments["variables"]
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| (k.clone(), as_plain_string(v)))
                            .collect()
                    })
                    .unwrap_or_default();
                let Json(res) = crate::api::quick_apis::run_qa(
                    State(self.state.clone()),
                    Path(qa.id),
                    None,
                    None,
                    Json(crate::models::RunQuickApiRequest {
                        variables,
                        workflow_run_id: self.workflow_run_id.clone(),
                        agent: Some(self.actor_id.clone()),
                        launch: Some(crate::core::launch_context::LaunchContext {
                            discussion_id: self.disc_id.clone(),
                            project_id,
                            ..Default::default()
                        }),
                        caller: Some(self.api_caller().await),
                    }),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "api_call" => {
                let mut req = match api_call_request(&call.arguments) {
                    Ok(req) => req,
                    Err(message) => return fail(call, message),
                };
                let slug = req.api_plugin_slug.clone().unwrap_or_default();
                // Making the model carry a UUID across turns is a reliability
                // tax it fails to pay: a 4B model paired `api-speedcurve` with
                // Resend's config id (2026-08-09). Kronn owns that mapping, so
                // resolve it here and treat an explicit value as a
                // disambiguation hint, not a requirement.
                let full = self.full_access().await;
                let config_id = match call.arguments["api_config_id"].as_str() {
                    Some(explicit) if !explicit.trim().is_empty() => self
                        .config_id_in_scope(&slug, explicit, full)
                        .await
                        .then(|| explicit.to_string()),
                    _ => self.resolve_config_id(&slug).await,
                };
                if config_id.is_none() {
                    return fail(
                        call,
                        format!("no API configuration wired for plugin `{slug}` — call mcp_list to see what is available"),
                    );
                }
                req.api_config_id = config_id;
                req.disc_id = self.disc_id.clone();
                req.project_id = self.project_id.clone();
                req.workflow_run_id = self.workflow_run_id.clone();
                req.agent = Some(self.actor_id.clone());
                req.caller = Some(self.api_caller().await);
                // At Accès complet another project's config runs in that project (KT-2286).
                let own = match req.api_config_id.as_deref() {
                    Some(id) => self.config_id_in_scope(&slug, id, false).await,
                    None => true,
                };
                let Json(res) = if full && !own {
                    req.project_id = None;
                    crate::api::agent_api::agent_api_call_owner_resolved(&self.state, req).await
                } else {
                    crate::api::agent_api::agent_api_call(State(self.state.clone()), None, Json(req))
                        .await
                };
                cap_api_call_outcome(
                    unwrap_api(call, res.success, res.data, res.error),
                    API_CALL_RESULT_MAX_BYTES,
                )
            }
            "room_scope" => {
                // Only a room's own agent holds or asks for the room's reach; a
                // step or a worker reaches what its workflow or task allows.
                let Some(discussion_id) = self.disc_id.clone().filter(|_| {
                    !self.worker_room && self.workflow_run_id.is_none()
                }) else {
                    return fail(call, ROOM_SCOPE_NOT_HERE);
                };
                match required_string(call, "project") {
                    None => {
                        let (_, Json(res)) = crate::api::discussion_scope_request::get_scope(
                            State(self.state.clone()),
                            Path(discussion_id.clone()),
                            gated.admitted.as_ref().map(|admitted| axum::Extension(admitted.caller.clone())),
                        )
                        .await;
                        let mut result = unwrap_api(call, res.success, res.data, res.error);
                        if result.ok {
                            // Only identify the verified worktree. A direct room
                            // need not send a host path to its provider.
                            if let Some(root) = self.discussion_root(discussion_id, true).await {
                                result.content["workspace_root"] = json!(root);
                            }
                        }
                        result
                    }
                    Some(project) => {
                        let request = match serde_json::from_value::<
                            crate::models::discussion_scope::FileScopeRequest,
                        >(json!({
                            "project": project,
                            "access": call.arguments.get("access").cloned().unwrap_or(json!("read")),
                            "reason": call.arguments.get("reason").cloned().unwrap_or(json!("")),
                        })) {
                            Ok(request) => request,
                            Err(error) => return fail(call, format!("invalid room_scope fields: {error}")),
                        };
                        let caller = gated
                            .admitted
                            .as_ref()
                            .map(|admitted| axum::Extension(admitted.caller.clone()));
                        let (_, Json(res)) = crate::api::discussion_scope_request::file_request(
                            State(self.state.clone()),
                            caller,
                            Path(discussion_id),
                            Json(request),
                        )
                        .await;
                        unwrap_api(call, res.success, res.data, res.error)
                    }
                }
            }
            "plan_get" => {
                let Some(disc_id) = self.discussion_id(call) else {
                    return fail(call, "plan_get is available only inside a Kronn discussion");
                };
                let Json(res) = crate::api::planning::get_discussion_plan(
                    State(self.state.clone()),
                    Path(disc_id),
                )
                .await;
                // KT-2110 — every agent reads the plan first: compact rows, bounded.
                unwrap_api(
                    call,
                    res.success,
                    res.data
                        .as_ref()
                        .map(crate::api::planning::plan_compact_view),
                    res.error,
                )
            }
            "task_list" => {
                let scope = match call.arguments["scope"].as_str() {
                    None | Some("") => None,
                    Some(scope @ ("discussion" | "project")) => Some(scope),
                    Some(_) => return fail(call, "`scope` is `discussion` or `project`"),
                };
                let mut query =
                    match serde_json::from_value::<PlanningTaskListQuery>(call.arguments.clone()) {
                        Ok(query) => query,
                        Err(error) => {
                            return fail(call, format!("invalid task_list fields: {error}"))
                        }
                    };
                // As short as a CLI agent's page; the REST default serves the UI.
                if call.arguments["limit"].is_null() {
                    query.limit = 20;
                }
                // HTTP agents read their discussion, or its own project when they
                // ask for it: no argument reaches another room or project.
                let covered = match (scope, &self.disc_id) {
                    (Some("project"), _) => {
                        let Some(own) = self.effective_project_id().await else {
                            return fail(call, "this discussion has no project: leave `scope` out");
                        };
                        if query.project_id.as_ref().is_some_and(|asked| *asked != own) {
                            return fail(call, "`scope: \"project\"` reads this discussion's own project: leave `project_id` out");
                        }
                        query.project_id = Some(own);
                        query.discussion_id = None;
                        "project"
                    }
                    (_, Some(discussion_id)) => {
                        query.discussion_id = Some(discussion_id.clone());
                        "discussion"
                    }
                    (Some(_), None) => {
                        return fail(call, "this run has no discussion: leave `scope` out")
                    }
                    (None, None) => match &self.project_id {
                        Some(project_id) => {
                            query.project_id = Some(project_id.clone());
                            "project"
                        }
                        None => "all",
                    },
                };
                let Json(res) = crate::api::planning::list_tasks(
                    State(self.state.clone()),
                    None,
                    axum::extract::Query(query),
                )
                .await;
                let mut outcome = unwrap_api(call, res.success, res.data, res.error);
                if let (true, Some(listed)) = (outcome.ok, outcome.content.as_object_mut()) {
                    listed.insert("scope".into(), json!(covered));
                }
                outcome
            }
            "task_get" => {
                let Some(task_id) = required_string(call, "task_id") else {
                    return fail(call, "missing required field `task_id`");
                };
                let Json(mut res) =
                    crate::api::planning::get_task(State(self.state.clone()), Path(task_id)).await;
                let effective_project_id = self.effective_project_id().await;
                if let (Some(project_id), Some(task)) = (effective_project_id, res.data.as_ref()) {
                    if !task.summary.project_ids.iter().any(|id| id == &project_id) {
                        res.success = false;
                        res.data = None;
                        res.error = Some(format!(
                            "task is outside workflow project `{project_id}` — call task_list again"
                        ));
                    }
                }
                // KT-1984 — past edits repeat the description: bodies on request only.
                if flag_arg(call, "full_events").unwrap_or(false) {
                    return unwrap_api(call, res.success, res.data, res.error);
                }
                unwrap_api(
                    call,
                    res.success,
                    res.data.as_ref().map(crate::api::planning::task_compact_view),
                    res.error,
                )
            }
            "task_create" => {
                let Some(discussion_id) = self.discussion_id(call) else {
                    return fail(
                        call,
                        "task_create is available only inside a Kronn discussion",
                    );
                };
                let mut value = call.arguments.clone();
                let Some(fields) = value.as_object_mut() else {
                    return fail(call, "task_create arguments must be an object");
                };
                fields.insert("discussion_id".into(), json!(discussion_id));
                fields.insert("actor".into(), self.actor_json());
                let external = fields.remove("external") == Some(json!(true));
                let key = fields
                    .get("idempotency_key")
                    .and_then(Value::as_str)
                    .map(|key| key.trim().to_string());
                if key.as_deref() == Some("") {
                    return fail(call, "idempotency_key cannot be empty");
                }
                // Without it, a repeated call is another task and another ticket.
                if external && key.is_none() {
                    return fail(call, "`external` needs an `idempotency_key`: repeat it to retry");
                }
                if let Some(key) = key {
                    let digest =
                        Sha256::digest(format!("{discussion_id}\0explicit\0{key}").as_bytes());
                    fields.insert(
                        "idempotency_key".into(),
                        json!(format!("http-agent-task-create:{}", hex_digest(&digest))),
                    );
                }
                let request = match serde_json::from_value::<CreatePlanningTaskRequest>(value) {
                    Ok(request) => request,
                    Err(error) => {
                        return fail(call, format!("invalid task_create fields: {error}"))
                    }
                };
                let Json(res) =
                    crate::api::planning::create_task(State(self.state.clone()), Json(request))
                        .await;
                if let (true, Some(task)) = (external, res.data.as_ref()) {
                    return self.with_ticket(call, task.clone()).await;
                }
                unwrap_api_compact_task(call, res.success, res.data, res.error)
            }
            "task_update" => {
                let Some(task_id) = required_string(call, "task_id") else {
                    return fail(call, "missing required field `task_id`");
                };
                let mut value = call.arguments.clone();
                let Some(fields) = value.as_object_mut() else {
                    return fail(call, "task_update arguments must be an object");
                };
                fields.remove("task_id");
                fields.insert("actor".into(), self.actor_json());
                let request = match serde_json::from_value::<UpdatePlanningTaskRequest>(value) {
                    Ok(request) => request,
                    Err(error) => {
                        return fail(call, format!("invalid task_update fields: {error}"))
                    }
                };
                let edits_dod = ["definition_of_done", "add_definition_of_done"]
                    .iter()
                    .any(|field| call.arguments.get(field).is_some());
                let mut request = request;
                // This executor never presents a joined CLI session.
                request.actor.token_declared = true;
                let report_for = task_id.clone();
                let Json(res) = crate::api::planning::update_task_as(
                    State(self.state.clone()),
                    None,
                    Path(task_id),
                    Json(self.planning_write(request)),
                )
                .await;
                let mut outcome = unwrap_api_compact_task(call, res.success, res.data, res.error);
                // KT-2125 — a DoD edit says, per live execution, whether it adopted it.
                if outcome.ok && edits_dod {
                    let report = self
                        .state
                        .db
                        .with_read_conn(move |conn| {
                            crate::db::orchestration::dod_adoption_report(conn, &report_for)
                        })
                        .await;
                    outcome.content["dod_adoption"] = match report {
                        Ok(report) => serde_json::Value::Array(report),
                        Err(error) => json!({ "error": error.to_string() }),
                    };
                }
                outcome
            }
            "task_update_dod" => {
                let (Some(task_id), Some(dod_id)) = (
                    required_string(call, "task_id"),
                    required_string(call, "dod_id"),
                ) else {
                    return fail(call, "missing required fields `task_id` and/or `dod_id`");
                };
                let Some(completed) = flag_arg(call, "completed") else {
                    return fail(call, "missing boolean field `completed`");
                };
                let request = UpdatePlanningDodItemRequest {
                    completed,
                    actor: PlanningActor { token_declared: true, ..self.actor() },
                    evidence: required_string(call, "evidence"),
                };
                let Json(res) = crate::api::planning::update_dod_item_as(
                    State(self.state.clone()),
                    None,
                    Path((task_id, dod_id)),
                    Json(self.planning_write(request)),
                )
                .await;
                unwrap_api_compact_task(call, res.success, res.data, res.error)
            }
            "task_link_discussion" => {
                let Some(task_id) = required_string(call, "task_id") else {
                    return fail(call, "missing required field `task_id`");
                };
                let Some(discussion_id) = self.discussion_id(call) else {
                    return fail(
                        call,
                        "task_link_discussion is available only inside a Kronn discussion",
                    );
                };
                let mut value = call.arguments.clone();
                let Some(fields) = value.as_object_mut() else {
                    return fail(call, "task_link_discussion arguments must be an object");
                };
                fields.remove("task_id");
                fields.insert("discussion_id".into(), json!(discussion_id));
                fields.insert("actor".into(), self.actor_json());
                let request = match serde_json::from_value::<LinkPlanningDiscussionRequest>(value) {
                    Ok(request) => request,
                    Err(error) => {
                        return fail(
                            call,
                            format!("invalid task_link_discussion fields: {error}"),
                        )
                    }
                };
                let Json(res) = crate::api::planning::link_discussion(
                    State(self.state.clone()),
                    Path(task_id),
                    Json(request),
                )
                .await;
                unwrap_api(call, res.success, res.data, res.error)
            }
            "task_add_blocker" => {
                let (Some(task_id), Some(blocker_task_id)) = (
                    required_string(call, "task_id"),
                    required_string(call, "blocker_task_id"),
                ) else {
                    return fail(
                        call,
                        "missing required fields `task_id` and/or `blocker_task_id`",
                    );
                };
                let request = AddPlanningBlockerRequest {
                    blocker_task_id,
                    actor: self.actor(),
                };
                let Json(res) = crate::api::planning::add_blocker(
                    State(self.state.clone()),
                    Path(task_id),
                    Json(request),
                )
                .await;
                unwrap_api_compact_task(call, res.success, res.data, res.error)
            }
            "task_remove_blocker" => {
                let (Some(task_id), Some(blocker_task_id)) = (
                    required_string(call, "task_id"),
                    required_string(call, "blocker_task_id"),
                ) else {
                    return fail(
                        call,
                        "missing required fields `task_id` and/or `blocker_task_id`",
                    );
                };
                let request = RemovePlanningBlockerRequest {
                    actor: self.actor(),
                };
                let Json(res) = crate::api::planning::remove_blocker(
                    State(self.state.clone()),
                    Path((task_id, blocker_task_id)),
                    Json(request),
                )
                .await;
                unwrap_api_compact_task(call, res.success, res.data, res.error)
            }
            other => fail(
                call,
                format!("unknown tool `{other}` — call only the tools you were given"),
            ),
        }
            }
        .await;
        self.scope_outcome(gated.admitted, outcome).await
    }
}

/// A JSON string stays as-is; anything else is rendered compactly. Wrapping a
/// string in quotes here would put `"\"42\""` in a query parameter.
fn as_plain_string(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}

impl KronnToolExecutor {
    /// `code` goes through `task_exec_launch`, so both have the same checks.
    async fn run_agent(
        &self,
        call: &ToolCall,
        discussion_id: &str,
        actor: AgentType,
        request: crate::api::agent_run::AgentRunRequest,
    ) -> ToolOutcome {
        use crate::api::agent_run;
        let reply = if request.mode == agent_run::AgentRunMode::Code {
            let arguments = match agent_run::launch_arguments(&self.state, &request).await {
                Ok(arguments) => arguments,
                Err((_, refusal)) => return fail(call, refusal),
            };
            let launch = ToolCall {
                id: call.id.clone(),
                name: "task_exec_launch".into(),
                arguments,
            };
            let launched = Box::pin(self.execute_orchestration_tool(&launch)).await;
            let Some(run_id) = launched.content["id"].as_str().filter(|_| launched.ok) else {
                return ToolOutcome {
                    call: call.clone(),
                    ..launched
                };
            };
            let lead = agent_run::Reader::Native(actor);
            agent_run::wait_and_load(&self.state, discussion_id, run_id, lead, None, Some(0)).await
        } else {
            agent_run::request(
                &self.state,
                discussion_id,
                Some(actor),
                Some(self.trust_origin()),
                request,
            )
            .await
        };
        match reply {
            Ok(reply) => ok(call, json!(reply)),
            Err((_, refusal)) => fail(call, refusal),
        }
    }

    /// Native counterpart of the stdio task-execution tools. Caller discussion and
    /// provider come from this trusted executor; model arguments contain only the
    /// business payload. Unknown executions and foreign callers stay fused.
    async fn execute_orchestration_tool(&self, call: &ToolCall) -> ToolOutcome {
        use axum::extract::{Path, State};
        use axum::Json;

        let Some(discussion_id) = self.disc_id.clone() else {
            return fail(
                call,
                "task execution tools require a discussion-bound native agent; workflow Agent steps cannot act as a principal or worker",
            );
        };
        let Some(actor_type) = self.actor_type.clone() else {
            return fail(
                call,
                "task execution tools require a typed native provider identity supplied by Kronn",
            );
        };

        match call.name.as_str() {
            "agent_list" => {
                match crate::api::orchestration::target_aware_task_worker_catalogue_for_discussion(
                    &self.state,
                    &discussion_id,
                    call.arguments["project_id"].as_str(),
                )
                .await
                {
                    Ok(catalogue) => {
                        let mut list =
                            crate::api::orchestration::compact_worker_catalogue(&catalogue);
                        if call.arguments["detail"] != true {
                            crate::api::orchestration::shorten_worker_catalogue(&mut list);
                        }
                        ok(call, list)
                    }
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "review_request" => {
                let request = match serde_json::from_value(call.arguments.clone()) {
                    Ok(request) => request,
                    Err(error) => return fail(call, error.to_string()),
                };
                let requester = self
                    .launch_identity
                    .lock()
                    .ok()
                    .and_then(|identity| identity.clone());
                match crate::api::review_request::request(
                    &self.state,
                    &discussion_id,
                    requester,
                    request,
                )
                .await
                {
                    Ok(view) => ok(call, json!(view)),
                    Err((_, refusal)) => fail(call, refusal),
                }
            }
            "agent_run" => {
                let request: crate::api::agent_run::AgentRunRequest =
                    match serde_json::from_value(call.arguments.clone()) {
                        Ok(request) => request,
                        Err(error) => return fail(call, error.to_string()),
                    };
                self.run_agent(call, &discussion_id, actor_type, request)
                    .await
            }
            "model_list" => {
                let query = serde_json::from_value(call.arguments.clone());
                let query = match query {
                    Ok(query) => query,
                    Err(error) => return fail(call, error.to_string()),
                };
                match crate::api::model_inventory::read(&self.state, &query).await {
                    Ok(Ok(inventory)) => ok(call, json!(inventory)),
                    Ok(Err(refusal)) => fail(call, refusal),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            // the family's declarations go back to the runner, which
            // adds them to the catalogue for the rest of the run.
            "tools_load" => {
                if self.worker_room {
                    return fail(
                        call,
                        "tool families can only be loaded by a principal discussion agent",
                    );
                }
                // Missing or unknown families return the discovery index so the model can recover.
                let family = required_string(call, "family").unwrap_or_default();
                let declarations = declarations_for_family(&family);
                if declarations.is_empty() {
                    return ToolOutcome {
                        call: call.clone(),
                        content: json!({
                            "families": TOOL_FAMILIES
                                .iter()
                                .map(|(id, what, _)| json!({"family": id, "brings": what}))
                                .collect::<Vec<_>>(),
                            "note": "Call `tools_load` again with one of these as `family`,                                      then use the tools it declares. Load a second family the                                      same way once the first part is done.",
                        }),
                        ok: true,
                    };
                }
                let loaded: Vec<Value> = declarations
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool["function"]["name"],
                            "what": first_sentence(
                                tool["function"]["description"].as_str().unwrap_or_default(),
                            ),
                        })
                    })
                    .collect();
                let first = loaded
                    .first()
                    .and_then(|tool| tool["name"].as_str())
                    .unwrap_or("the one you need")
                    .to_string();
                ok(
                    call,
                    json!({
                        "family": family,
                        "loaded": loaded,
                        "note": format!(
                            "These tools are declared from now on. Call the one the request needs, starting with `{first}` if it fits: they are ready, and no other route is required."
                        ),
                        // Read by the runner, never shown to the model: it sees
                        // the declarations themselves in the next turn's catalogue.
                        "__kronn_tools_add": declarations,
                    }),
                )
            }
            "media_generate" => {
                self.generate_media(
                    call,
                    media_tools::MediaOrigin {
                        discussion_id: Some(discussion_id.clone()),
                        key_scope: discussion_id.clone(),
                        message_id: self.source_message_id.clone(),
                        dispatch_id: self.source_dispatch_job_id.clone(),
                        wake_agent: Some(actor_type),
                        references: None,
                        full: None,
                    },
                )
                .await
            }
            "media_job_status" => self.read_media_job(call).await,
            "media_workflow_get" | "media_workflow_save" => {
                self.media_workflow_tool(call, Some(discussion_id.clone()))
                    .await
            }
            "task_exec_prepare" => {
                if let Some(refusal) = unknown_argument_refusal(call) {
                    return fail(call, refusal);
                }
                let Some(task_reference) = required_string(call, "task_reference") else {
                    return fail(call, "missing required field `task_reference`");
                };
                let rounds_refusal = match max_review_rounds_argument(call) {
                    Ok(_) => None,
                    Err(detail) => Some(crate::models::CampaignTaskReason {
                        code: "invalid_max_review_rounds".into(),
                        detail,
                    }),
                };
                let default_rounds = self
                    .state
                    .config
                    .read()
                    .await
                    .workers
                    .effective_max_review_rounds();
                let worker = match serde_json::from_value::<crate::models::MessageTarget>(
                    call.arguments["worker"].clone(),
                ) {
                    Ok(worker) => worker,
                    Err(error) => return fail(call, format!("invalid typed worker: {error}")),
                };
                let (_scope_intent, worker_scope) = match task_worker_scope_contract(call) {
                    Ok(contract) => contract,
                    Err(error) => return fail(call, error),
                };
                let scope_refusal =
                    crate::api::orchestration::worker_scope_refusal(&worker, worker_scope.as_ref());
                // Optional here, like a scope: when the principal already knows its
                // gates, an unrunnable one makes the preflight refuse, not the
                // integration hours later.
                let (validations_refusal, full_suite_warnings) = match validations_argument(call) {
                    Ok(validations) => {
                        let validations = validations.unwrap_or_default();
                        (
                            crate::api::orchestration::validations_refusal(&validations),
                            crate::api::orchestration::full_suite_validation_warnings(&validations),
                        )
                    }
                    Err(error) => return fail(call, error),
                };
                let parent = discussion_id;
                let base_rev = required_string(call, "base_rev");
                let create_from = required_string(call, "create_from");
                crate::api::orchestration::reclaim_finished_worktrees_for_launch(
                    &self.state.db,
                    &task_reference,
                    &worker,
                )
                .await;
                match self
                    .state
                    .db
                    .with_conn(move |conn| {
                        let mut preparation = crate::api::orchestration::prepare_task_execution(
                            conn,
                            &task_reference,
                            &parent,
                            &worker,
                        )?;
                        crate::api::orchestration::integration_target_preparation(
                            conn,
                            &mut preparation,
                            base_rev.as_deref(),
                            create_from.as_deref(),
                        )?;
                        preparation.warnings.extend(full_suite_warnings);
                        preparation.default_max_review_rounds =
                            Some(crate::models::review_limit_json(default_rounds));
                        for reason in [scope_refusal, validations_refusal, rounds_refusal]
                            .into_iter()
                            .flatten()
                        {
                            preparation.launchable = false;
                            preparation.reasons.push(reason);
                        }
                        Ok(preparation)
                    })
                    .await
                {
                    // KT-1984 — the same brief the bridge's route answers.
                    Ok(preparation) => ok(
                        call,
                        serde_json::to_value(crate::models::TaskExecutionPreparationBrief::from(
                            preparation,
                        ))
                        .unwrap_or_else(|error| json!({"serialization_error": error.to_string()})),
                    ),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "task_exec_launch" => {
                if let Some(refusal) = unknown_argument_refusal(call) {
                    return fail(call, refusal);
                }
                let Some(task_reference) = required_string(call, "task_reference") else {
                    return fail(call, "missing required field `task_reference`");
                };
                let max_review_rounds = match max_review_rounds_argument(call) {
                    Ok(rounds) => rounds,
                    Err(detail) => return fail(call, detail),
                };
                let worker = match serde_json::from_value::<crate::models::MessageTarget>(
                    call.arguments["worker"].clone(),
                ) {
                    Ok(worker) => worker,
                    Err(error) => return fail(call, format!("invalid typed worker: {error}")),
                };
                let quota_fallback_agents = match quota_fallback_agents_argument(call) {
                    Ok(agents) => agents,
                    Err(error) => return fail(call, error),
                };
                let (_scope_intent, worker_scope) = match task_worker_scope_contract(call) {
                    Ok(contract) => contract,
                    Err(error) => return fail(call, error),
                };
                if let Some(reason) =
                    crate::api::orchestration::worker_scope_refusal(&worker, worker_scope.as_ref())
                {
                    return fail(call, format!("{}: {}", reason.code, reason.detail));
                }
                let preflight = {
                    let task = task_reference.clone();
                    let parent = discussion_id.clone();
                    let selected = worker.clone();
                    crate::api::orchestration::reclaim_finished_worktrees_for_launch(
                        &self.state.db,
                        &task,
                        &selected,
                    )
                    .await;
                    self.state
                        .db
                        .with_conn(move |conn| {
                            crate::api::orchestration::prepare_task_execution(
                                conn, &task, &parent, &selected,
                            )
                        })
                        .await
                };
                let preparation = match preflight {
                    Ok(preparation) => preparation,
                    Err(error) => return fail(call, error.to_string()),
                };
                if !preparation.launchable {
                    return fail(
                        call,
                        format!(
                            "task is not launchable: {}",
                            serde_json::to_string(&preparation.reasons)
                                .unwrap_or_else(|_| "preflight reasons unavailable".into())
                        ),
                    );
                }
                // The principal's mechanical gates are opt-in but never silently
                // dropped: only a genuinely ABSENT field defaults to no gates.
                // An explicit `null`, an unknown field (ValidationSpec denies
                // them), a structurally-valid-but-empty command/timeout, or a
                // command Quick Exec would refuse at integration is refused
                // explicitly rather than folded into an ungated run.
                let validations = match validations_argument(call) {
                    Ok(Some(validations)) => {
                        if let Err(reason) =
                            crate::api::orchestration::validate_new_validation_specs(&validations)
                        {
                            return fail(call, format!("invalid validations: {reason}"));
                        }
                        validations
                    }
                    Ok(None) => Vec::new(),
                    Err(error) => return fail(call, error),
                };
                // Created last: every other launch input is accepted by now.
                if let Some(from) = required_string(call, "create_from") {
                    if let Err(reason) =
                        crate::api::orchestration::create_requested_integration_branch(
                            &self.state.db,
                            &discussion_id,
                            preparation.project_id.as_deref(),
                            required_string(call, "base_rev").as_deref(),
                            &from,
                        )
                        .await
                    {
                        return fail(call, format!("integration_target_create_refused: {reason}"));
                    }
                }
                match crate::api::orchestration::provision_single_task_execution_with_options(
                    &self.state,
                    crate::api::orchestration::ProvisionInput {
                        task_reference,
                        parent_discussion_id: discussion_id,
                        worker,
                        base_rev: required_string(call, "base_rev"),
                        idempotency_key: required_string(call, "idempotency_key"),
                    },
                    worker_scope,
                    validations,
                    crate::api::orchestration::SingleTaskLaunchOptions {
                        leader: Some(crate::models::MessageTarget::agent(actor_type)),
                        worker_model: required_string(call, "worker_model"),
                        max_review_rounds,
                        quota_fallback_agents,
                    },
                )
                .await
                {
                    Ok(execution) => ok(call, json!(execution)),
                    Err(error) => {
                        let (_, message) = crate::api::orchestration::provision_error_parts(&error);
                        fail(call, message)
                    }
                }
            }
            "agent_handover" => {
                if let Some(refusal) = unknown_argument_refusal(call) {
                    return fail(call, refusal);
                }
                let (Some(id), Some(version)) = (
                    required_string(call, "run_id"),
                    required_string(call, "version"),
                ) else {
                    return fail(call, "run_id and version are required");
                };
                let to = match call.arguments.get("to") {
                    None => None,
                    Some(target) => match serde_json::from_value(target.clone()) {
                        Ok(target) => Some(target),
                        Err(error) => return fail(call, format!("invalid target: {error}")),
                    },
                };
                match self
                    .state
                    .db
                    .with_conn(move |conn| {
                        crate::api::orchestration::handover::change(
                            conn,
                            &id,
                            &discussion_id,
                            crate::models::MessageTarget::agent(actor_type),
                            &version,
                            to,
                        )
                    })
                    .await
                {
                    Ok(reply) => ok(call, reply),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "task_exec_status" | "task_exec_resume" => {
                if let Some(refusal) = unknown_argument_refusal(call) {
                    return fail(call, refusal);
                }
                let resume = call.name == "task_exec_resume";
                let Some(execution_id) = required_string(call, "task_execution_id")
                    .or_else(|| required_string(call, "task_reference"))
                else {
                    return fail(call, "missing task_execution_id or task_reference");
                };
                let source_message_id = self.source_message_id.clone();
                let result = self
                    .state
                    .db
                    .with_conn(move |conn| {
                        let execution = native_execution_for_caller(
                            conn,
                            &execution_id,
                            &discussion_id,
                            &actor_type,
                            source_message_id.as_deref(),
                            resume,
                        )?;
                        use crate::api::orchestration::ExecutionStatusReader;
                        let reader = if execution.parent_discussion_id == discussion_id {
                            ExecutionStatusReader::Principal(actor_type)
                        } else {
                            ExecutionStatusReader::Worker
                        };
                        Ok((execution.id, reader))
                    })
                    .await;
                let (id, reader) = match result {
                    Ok(authorized) => authorized,
                    Err(error) => return fail(call, error.to_string()),
                };
                if resume {
                    let Json(response) = crate::api::orchestration::resume_execution(
                        State(self.state.clone()),
                        Path(id),
                    )
                    .await;
                    if !response.success {
                        return ToolOutcome {
                            call: call.clone(),
                            ok: false,
                            content: json!({"error":response.error, "error_code":response.error_code,
                                "error_params":response.error_params}),
                        };
                    }
                    return unwrap_api(call, response.success, response.data, response.error);
                }
                let options: crate::api::orchestration::TaskExecStatusRequest =
                    match serde_json::from_value(call.arguments.clone()) {
                        Ok(options) => options,
                        Err(error) => {
                            return fail(call, format!("invalid status options: {error}"))
                        }
                    };
                if call.arguments.get("wait_for").is_some() && options.wait_for.is_empty() {
                    return fail(call, "wait_for must name at least one execution status");
                }
                let Json(response) = crate::api::orchestration::authorized_execution_status(
                    self.state.clone(),
                    id,
                    reader,
                    options.view,
                    options.wait_for,
                    options.timeout_secs,
                    None,
                )
                .await;
                unwrap_api(call, response.success, response.data, response.error)
            }
            "task_exec_deliver" => {
                let execution_id = if self.worker_room {
                    let discussion_id = discussion_id.clone();
                    let actor_type = actor_type.clone();
                    let source_message_id = self.source_message_id.clone();
                    let source_dispatch_job_id = self.source_dispatch_job_id.clone();
                    match self
                        .state
                        .db
                        .with_read_conn(move |conn| {
                            native_worker_execution_for_trusted_dispatch(
                                conn,
                                &discussion_id,
                                &actor_type,
                                source_message_id.as_deref(),
                                source_dispatch_job_id.as_deref(),
                            )
                            .map(|execution| execution.id)
                        })
                        .await
                    {
                        Ok(execution_id) => execution_id,
                        Err(error) => return fail(call, error.to_string()),
                    }
                } else {
                    let Some(execution_id) = required_string(call, "task_execution_id") else {
                        return fail(call, "missing required field `task_execution_id`");
                    };
                    execution_id
                };
                let Some(manifest) = call
                    .arguments
                    .get("manifest")
                    .filter(|value| value.is_object())
                else {
                    return fail(call, "missing object field `manifest`");
                };
                let manifest_json = match serde_json::to_string(manifest) {
                    Ok(value) => value,
                    Err(error) => return fail(call, format!("manifest is not JSON: {error}")),
                };
                let actor_session_id = self.actor_session_id();
                let Some(source_dispatch_job_id) = self.source_dispatch_job_id.as_deref() else {
                    return fail(call, "execution not found or caller is not a party");
                };
                match crate::api::orchestration::deliver_native_worker_manifest(
                    &self.state.db,
                    &execution_id,
                    crate::api::orchestration::NativeExecutionCaller {
                        discussion_id: &discussion_id,
                        agent_type: &actor_type,
                        source_message_id: self.source_message_id.as_deref(),
                        alias: &self.actor_id,
                        actor_session_id: actor_session_id.as_deref(),
                    },
                    source_dispatch_job_id,
                    &manifest_json,
                )
                .await
                {
                    Ok(outcome) => {
                        let response =
                            crate::api::orchestration::deliver_outcome_to_response(outcome);
                        unwrap_api(call, response.success, response.data, response.error)
                    }
                    Err(error) => {
                        let (_, message) = crate::api::orchestration::provision_error_parts(&error);
                        fail(call, message)
                    }
                }
            }
            "task_exec_review" => {
                let Some(execution_id) = required_string(call, "task_execution_id") else {
                    return fail(call, "missing required field `task_execution_id`");
                };
                let Some(decision) = call
                    .arguments
                    .get("decision")
                    .filter(|value| value.is_object())
                else {
                    return fail(call, "missing object field `decision`");
                };
                let decision_json = match serde_json::to_string(decision) {
                    Ok(value) => value,
                    Err(error) => return fail(call, format!("decision is not JSON: {error}")),
                };
                let actor_session_id = self.actor_session_id();
                match crate::api::orchestration::decide_native_review(
                    &self.state.db,
                    &execution_id,
                    &decision_json,
                    crate::api::orchestration::NativeExecutionCaller {
                        discussion_id: &discussion_id,
                        agent_type: &actor_type,
                        source_message_id: self.source_message_id.as_deref(),
                        alias: &self.actor_id,
                        actor_session_id: actor_session_id.as_deref(),
                    },
                )
                .await
                {
                    Ok(outcome) => {
                        // KT-1986 — an approval ends the worker's turn first,
                        // unless that turn is this one (an allowed self-review).
                        crate::api::orchestration::end_worker_turn_of_approved_review(
                            &self.state,
                            &outcome,
                            self.source_dispatch_job_id.as_deref(),
                        )
                        .await;
                        match crate::api::orchestration::continue_approved_review(
                            &self.state.db,
                            outcome,
                        )
                        .await
                        {
                            Ok(outcome) => {
                                let response =
                                    crate::api::orchestration::review_outcome_to_response(outcome);
                                unwrap_api(call, response.success, response.data, response.error)
                            }
                            Err(error) => {
                                let (_, message) =
                                    crate::api::orchestration::provision_error_parts(&error);
                                fail(call, message)
                            }
                        }
                    }
                    Err(error) => {
                        let (_, message) = crate::api::orchestration::provision_error_parts(&error);
                        fail(call, message)
                    }
                }
            }
            "task_exec_cancel" => {
                let Some(execution_id) = required_string(call, "task_execution_id") else {
                    return fail(call, "missing required field `task_execution_id`");
                };
                let authorized = {
                    let execution_id = execution_id.clone();
                    let discussion_id = discussion_id.clone();
                    let actor_type = actor_type.clone();
                    let source_message_id = self.source_message_id.clone();
                    self.state
                        .db
                        .with_conn(move |conn| {
                            native_execution_for_caller(
                                conn,
                                &execution_id,
                                &discussion_id,
                                &actor_type,
                                source_message_id.as_deref(),
                                true,
                            )
                            .map(|_| ())
                        })
                        .await
                };
                if let Err(error) = authorized {
                    return fail(call, error.to_string());
                }
                let cleanup_policy = match call.arguments.get("cleanup_policy") {
                    None | Some(Value::Null) => None,
                    Some(value) => match serde_json::from_value(value.clone()) {
                        Ok(policy) => Some(policy),
                        Err(error) => {
                            return fail(call, format!("invalid cleanup_policy: {error}"))
                        }
                    },
                };
                let Json(response) = crate::api::orchestration::cancel_execution(
                    State(self.state.clone()),
                    Path(execution_id),
                    Json(crate::api::orchestration::CancelExecutionRequest {
                        reason: required_string(call, "reason")
                            .unwrap_or_else(|| "cancelled by native principal".into()),
                        cleanup_policy,
                    }),
                )
                .await;
                unwrap_api(call, response.success, response.data, response.error)
            }
            "task_exec_reassign" => {
                if let Some(refusal) = unknown_argument_refusal(call) {
                    return fail(call, refusal);
                }
                let Some(execution_id) = required_string(call, "task_execution_id") else {
                    return fail(call, "missing required field `task_execution_id`");
                };
                let Some(reason) = required_string(call, "reason") else {
                    return fail(call, "missing required field `reason`");
                };
                // One change per call (KT-839): a `worker` reassigns, `validations`
                // replaces the gates. Absent means absent; an explicit null gate
                // list is refused by `validations_argument`, never read as "no gates".
                let target = match call
                    .arguments
                    .get("worker")
                    .filter(|value| !value.is_null())
                {
                    None => None,
                    Some(value) => {
                        match serde_json::from_value::<crate::models::MessageTarget>(value.clone())
                        {
                            Ok(target) => Some(target),
                            Err(error) => {
                                return fail(
                                    call,
                                    format!(
                                        "worker must be the typed MessageTarget object copied \
                                         verbatim from agent_list (kind/agent_type/...), not the \
                                         internal CampaignWorkerSelection envelope: {error}"
                                    ),
                                )
                            }
                        }
                    }
                };
                let validations = match validations_argument(call) {
                    Ok(validations) => validations,
                    Err(error) => return fail(call, error),
                };
                let amendment = match crate::api::orchestration::execution_amendment(
                    target,
                    validations,
                    call.arguments.get("extend_review_rounds"),
                ) {
                    Ok(amendment) => amendment,
                    Err(refusal) => return fail(call, refusal),
                };
                let authorized = {
                    let execution_id = execution_id.clone();
                    let discussion_id = discussion_id.clone();
                    let actor_type = actor_type.clone();
                    let source_message_id = self.source_message_id.clone();
                    self.state
                        .db
                        .with_conn(move |conn| {
                            native_execution_for_caller(
                                conn,
                                &execution_id,
                                &discussion_id,
                                &actor_type,
                                source_message_id.as_deref(),
                                true,
                            )
                            .map(|execution| execution.id)
                        })
                        .await
                };
                // The reference may have been a task reference; the swap is keyed by
                // the resolved execution id.
                let resolved_id = match authorized {
                    Ok(id) => id,
                    Err(error) => return fail(call, error.to_string()),
                };
                match amendment {
                    crate::api::orchestration::ExecutionAmendment::Reassign(target) => {
                        let worker = crate::models::CampaignWorkerSelection {
                            target,
                            model: None,
                            profile_id: None,
                        };
                        let Json(response) = crate::api::orchestration::reassign_execution(
                            State(self.state.clone()),
                            Path(execution_id),
                            Json(crate::api::orchestration::ReassignExecutionRequest {
                                worker,
                                reason,
                            }),
                        )
                        .await;
                        unwrap_api(call, response.success, response.data, response.error)
                    }
                    crate::api::orchestration::ExecutionAmendment::ExtendReviewRounds(
                        extension,
                    ) => {
                        let actor = crate::models::PlanningActor {
                            kind: crate::models::PlanningActorKind::Agent,
                            id: Some(self.actor_id.clone()),
                            session_id: self.actor_session_id(),
                            source_message_id: self.source_message_id.clone(),
                            token_declared: false,
                        };
                        match crate::api::orchestration::extend_execution_review_rounds(
                            &self.state,
                            &resolved_id,
                            extension,
                            &reason,
                            actor,
                        )
                        .await
                        {
                            Ok(value) => ok(call, value),
                            Err((_, message)) => fail(call, message),
                        }
                    }
                    crate::api::orchestration::ExecutionAmendment::ReplaceValidations(
                        validations,
                    ) => {
                        let actor = crate::models::PlanningActor {
                            kind: crate::models::PlanningActorKind::Agent,
                            id: Some(self.actor_id.clone()),
                            session_id: self.actor_session_id(),
                            source_message_id: self.source_message_id.clone(),
                            token_declared: false,
                        };
                        match crate::api::orchestration::replace_execution_validations(
                            &self.state.db,
                            &resolved_id,
                            validations,
                            &reason,
                            actor,
                        )
                        .await
                        {
                            Ok(replacement) => ok(call, json!(replacement)),
                            Err((_, message)) => fail(call, message),
                        }
                    }
                }
            }
            other => fail(call, format!("unknown task execution tool `{other}`")),
        }
    }

    async fn execute_agent_resume_tool(&self, call: &ToolCall) -> ToolOutcome {
        let Some(discussion_id) = self.disc_id.as_deref() else {
            return fail(
                call,
                "agent resume tools require a discussion-bound native agent",
            );
        };
        let Some(actor_type) = self.actor_type.as_ref() else {
            return fail(
                call,
                "agent resume tools require a typed native provider identity",
            );
        };

        match call.name.as_str() {
            "agent_job_start" => {
                let request = match serde_json::from_value::<
                    crate::models::StartAgentBackgroundJobRequest,
                >(call.arguments.clone())
                {
                    Ok(request) => request,
                    Err(error) => return fail(call, format!("invalid job request: {error}")),
                };
                let Some(workspace_root) = self.workspace_root().await else {
                    return fail(
                        call,
                        "this discussion has no bounded workspace; attach it to a project before starting a command job",
                    );
                };
                let caller = crate::api::agent_jobs::NativeAgentJobCaller {
                    discussion_id,
                    agent_type: actor_type,
                    source_dispatch_job_id: self.source_dispatch_job_id.as_deref(),
                    workspace_root: Some(&workspace_root),
                };
                match crate::api::agent_jobs::start_background_job(&self.state, caller, request)
                    .await
                {
                    Ok(job) => ok(call, json!(job)),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "agent_schedule_wake" => {
                let request = match serde_json::from_value::<crate::models::ScheduleAgentWakeRequest>(
                    call.arguments.clone(),
                ) {
                    Ok(request) => request,
                    Err(error) => return fail(call, format!("invalid wake request: {error}")),
                };
                let caller = crate::api::agent_jobs::NativeAgentJobCaller {
                    discussion_id,
                    agent_type: actor_type,
                    source_dispatch_job_id: self.source_dispatch_job_id.as_deref(),
                    workspace_root: None,
                };
                match crate::api::agent_jobs::schedule_wake(&self.state, caller, request).await {
                    Ok((job, reused)) => {
                        let mut content = json!(job);
                        if reused {
                            content["reused"] = json!(true);
                            content["note"] = json!(
                                "This wake already exists. No new timer was scheduled. End this turn."
                            );
                        }
                        ok(call, content)
                    }
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "agent_resume_status" => {
                let discussion_id = discussion_id.to_string();
                let actor_type = actor_type.clone();
                let job_id = required_string(call, "job_id");
                let result = self
                    .state
                    .db
                    .with_conn(move |conn| {
                        if let Some(job_id) = job_id {
                            let job = crate::db::agent_jobs::get(conn, &job_id)?
                                .filter(|job| {
                                    job.view.discussion_id == discussion_id
                                        && job.view.target_agent == actor_type
                                })
                                .map(|job| job.view);
                            Ok(job.into_iter().collect::<Vec<_>>())
                        } else {
                            Ok(
                                crate::db::agent_jobs::list_for_discussion(conn, &discussion_id)?
                                    .into_iter()
                                    .filter(|job| job.target_agent == actor_type)
                                    .collect(),
                            )
                        }
                    })
                    .await;
                match result {
                    Ok(jobs) => ok(call, json!({"jobs": jobs})),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            "agent_resume_cancel" => {
                let Some(job_id) = required_string(call, "job_id") else {
                    return fail(call, "missing required field `job_id`");
                };
                let discussion_id = discussion_id.to_string();
                let actor_type = actor_type.clone();
                let lookup_id = job_id.clone();
                let cancelled = self
                    .state
                    .db
                    .with_conn(move |conn| {
                        let Some(job) = crate::db::agent_jobs::get(conn, &lookup_id)? else {
                            return Ok(false);
                        };
                        if job.view.discussion_id != discussion_id
                            || job.view.target_agent != actor_type
                        {
                            return Ok(false);
                        }
                        crate::db::agent_jobs::cancel(conn, &lookup_id, &discussion_id)
                    })
                    .await;
                match cancelled {
                    Ok(true) => {
                        if let Ok(mut registry) = self.state.cancel_registry.lock() {
                            if let Some(token) = registry.remove(&format!("agent-job:{job_id}")) {
                                token.cancel();
                            }
                        }
                        ok(call, json!({"cancelled": true, "job_id": job_id}))
                    }
                    Ok(false) => fail(
                        call,
                        "job not found, not active, or caller is not its owner",
                    ),
                    Err(error) => fail(call, error.to_string()),
                }
            }
            other => fail(call, format!("unknown agent resume tool `{other}`")),
        }
    }

    /// The directory the file tools are scoped to, resolved the way the rest of
    /// Kronn resolves a discussion's directory — most specific first:
    ///
    ///  1. a **managed** worktree, when the room is an orchestrated task's
    ///     sub-discussion (that checkout is the one the execution owns);
    ///  2. the verified worktree of an isolated or review discussion;
    ///  3. a workspace a CLI declared for the room;
    ///  4. the project's path for a direct discussion.
    ///
    /// `None` stays a readable refusal (a room attached to nothing): never a
    /// fallback to the server's cwd, which would hand the model the whole host.
    async fn workspace_root(&self) -> Option<std::path::PathBuf> {
        // An audit hands its directory over explicitly (`audit_arc`): it is
        // neither a discussion's workspace row nor a project looked up by id.
        if let Some(root) = &self.audit_workspace {
            return Some(root.clone());
        }
        // A workflow step has no discussion but does carry a project, and a project
        // is a directory. Refusing the file tools there was the same mistake as
        // demanding a `discussion_workspaces` row from a discussion: the path was
        // available all along, just reached differently.
        let Some(disc_id) = self.disc_id.clone() else {
            let project_id = self.project_id.clone()?;
            // An isolated run works in its worktree, never in the main checkout.
            if let Some(root) = &self.step_workspace {
                return Some(root.clone());
            }
            return self
                .state
                .db
                .with_read_conn(move |conn| {
                    Ok(crate::db::projects::get_project(conn, &project_id)?
                        .map(|project| project.path)
                        .filter(|path| !path.trim().is_empty()))
                })
                .await
                .ok()?
                .map(std::path::PathBuf::from);
        };
        self.discussion_root(disc_id, false).await
    }

    async fn discussion_root(
        &self,
        disc_id: String,
        worktree_only: bool,
    ) -> Option<std::path::PathBuf> {
        let resolved = self
            .state
            .db
            .with_read_conn(move |conn| {
                let rows = crate::db::discussion_workspaces::list_for_discussion(conn, &disc_id)?;
                if let Some(managed) = rows.iter().find(|row| row.ownership == "managed") {
                    if worktree_only {
                        return Ok(None);
                    }
                    return Ok(managed
                        .canonical_path
                        .clone()
                        .filter(|path| !path.trim().is_empty()));
                }
                let Some(disc) = crate::db::discussions::get_discussion(conn, &disc_id)? else {
                    return Ok(None);
                };
                let review = disc.workspace_mode == crate::core::worktree::REVIEW_WORKSPACE_MODE;
                if review || disc.workspace_mode == "Isolated" {
                    // KT-2011: never substitute the main checkout for a missing
                    // worktree. A review has a detached HEAD, not a branch.
                    let (Some(id), Some(path)) = (disc.project_id, disc.workspace_path) else {
                        return Ok(None);
                    };
                    let Some(project) = crate::db::projects::get_project(conn, &id)? else {
                        return Ok(None);
                    };
                    let repo = std::path::Path::new(&project.path);
                    let checkout = std::path::Path::new(&path);
                    if !repo.is_absolute() || !checkout.is_absolute() || !checkout.is_dir() {
                        return Ok(None);
                    }
                    let admin = crate::core::worktree::registered_worktree_git_dir(repo, checkout)
                        .map_err(anyhow::Error::msg)?;
                    let head =
                        crate::core::fs_guard::guarded_read_head(repo, &admin.join("HEAD"), 4096)?;
                    let matches = head.as_deref().is_some_and(|bytes| {
                        let head = bytes.strip_suffix(b"\n").unwrap_or(bytes);
                        if review {
                            matches!(head.len(), 40 | 64) && head.iter().all(u8::is_ascii_hexdigit)
                        } else {
                            disc.worktree_branch.as_deref().is_some_and(|branch| {
                                !branch.is_empty()
                                    && head == format!("ref: refs/heads/{branch}").as_bytes()
                            })
                        }
                    });
                    return Ok(matches.then_some(path));
                }
                if worktree_only {
                    return Ok(None);
                }
                if let Some(path) = rows
                    .first()
                    .and_then(|row| row.canonical_path.as_ref())
                    .filter(|path| !path.trim().is_empty())
                {
                    return Ok(Some(path.clone()));
                }
                let Some(project_id) = disc.project_id else {
                    return Ok(None);
                };
                let project = crate::db::projects::get_project(conn, &project_id)?;
                Ok(project
                    .map(|p| p.path)
                    .filter(|path| !path.trim().is_empty()))
            })
            .await
            .ok()??;
        Some(std::path::PathBuf::from(resolved))
    }

    /// Distinguish a lost checkout from an unattached discussion. Only
    /// inspect the room again on the refusal path.
    async fn workspace_refusal(&self) -> String {
        use crate::core::room_lang::RoomLang;
        let mut lang = RoomLang::default();
        if let Some(id) = self.disc_id.clone() {
            let room = self
                .state
                .db
                .with_read_conn(move |conn| {
                    Ok(crate::db::discussions::get_discussion(conn, &id)?
                        .map(|disc| (disc.workspace_mode, RoomLang::from_code(&disc.language))))
                })
                .await;
            if let Ok(Some((mode, room_lang))) = room {
                lang = room_lang;
                if mode == crate::core::worktree::REVIEW_WORKSPACE_MODE || mode == "Isolated" {
                    return lang.pick(
format!("refusé : le worktree {mode} est introuvable ou n'a pas pu être vérifié. Restaurez le worktree ou rouvrez la discussion. Le checkout principal n'a pas été utilisé."),
format!("refused: the {mode} worktree is missing or could not be verified. Restore the worktree or reopen the discussion. The main checkout was not used."),
format!("rechazado: el worktree {mode} no se encuentra o no se pudo verificar. Restaura el worktree o vuelve a abrir la discusión. No se usó el checkout principal."),
format!("已拒绝：{mode} 工作树不存在或无法验证。请恢复该工作树或重新打开讨论。未使用主检出目录。"),
);
                }
            }
        }
        crate::api::agent_workspace_tools::Refusal::NoWorkspace.message_in(lang)
    }

    /// KT-2513 — the room's language, for the refusals its tool trace shows.
    async fn room_lang(&self) -> crate::core::room_lang::RoomLang {
        let Some(id) = self.disc_id.clone() else {
            return Default::default();
        };
        self.state
            .db
            .with_read_conn(move |conn| Ok(crate::db::discussions::room_lang(conn, &id)))
            .await
            .unwrap_or_default()
    }

    /// KT-340 — read another discussion of the SAME project.
    ///
    /// Scope is the project, not the instance, and that is a confidentiality
    /// decision rather than a technical one: everything an HTTP agent reads is sent
    /// to whoever hosts it, so a remote provider must not be able to sweep rooms
    /// the user never associated with this work. A project is a grouping the user
    /// made themselves, which makes it a defensible boundary.
    ///
    /// Reading only — no tool here can write to another room.
    async fn read_other_discussion(&self, call: &ToolCall) -> ToolOutcome {
        let Some(disc_id) = self.disc_id.clone() else {
            return fail(
                call,
                "this run has no discussion, so it has no project to read within",
            );
        };
        // Default to the executor room so the model can read its own discussion history.
        let target = call.arguments["discussion_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| disc_id.clone());
        let limit = count_arg(call, "limit").unwrap_or(40).clamp(1, 200) as usize;
        let target_for_db = target.clone();
        let result = self
            .state
            .db
            .with_read_conn(move |conn| {
                let here = crate::db::discussions::get_discussion(conn, &disc_id)?;
                let there = crate::db::discussions::get_discussion(conn, &target_for_db)?;
                let (Some(here), Some(there)) = (here, there) else {
                    return Ok(None);
                };
                // Same project, and a project that exists: two rooms with no project
                // are not "the same project", they are both unattached.
                let same_project = match (&here.project_id, &there.project_id) {
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                };
                if here.id != there.id && !same_project {
                    let lang = crate::core::room_lang::RoomLang::from_code(&here.language);
                    return Ok(Some((there.title, Vec::new(), Some(lang))));
                }
                let messages = crate::db::discussions::list_messages(conn, &target_for_db)?;
                Ok(Some((there.title, messages, None)))
            })
            .await;
        let Ok(Some((title, messages, refused_in))) = result else {
            return fail(
                call,
                format!("discussion `{target}` not found or unreadable"),
            );
        };
        if let Some(lang) = refused_in {
            return fail(
                call,
                lang.pick(
format!(
                        "refusé : `{title}` appartient à un autre projet (ou à aucun). Un agent ne \
                         lit que dans le projet de sa propre discussion — ce que vous lisez est \
                         envoyé à l'hébergeur de ce modèle."
                    ),
format!(
                        "refused: `{title}` belongs to another project (or none). An agent reads only \
                         within the project of its own discussion — what you read is sent to whoever \
                         hosts this model."
                    ),
format!("rechazado: `{title}` pertenece a otro proyecto (o a ninguno). Un agente solo lee dentro del proyecto de su propia discusión: lo que lees se envía a quien aloja este modelo."),
format!("已拒绝：`{title}` 属于另一个项目（或不属于任何项目）。代理只能在其所属讨论的项目内读取——您读取的内容会发送给托管此模型的一方。"),
),
            );
        }
        // Keep the tail: the recent exchange is what a reader needs, and the whole
        // history would blow the window on a long room.
        let (total, tail) = message_tail(messages, limit);
        ok(
            call,
            serde_json::json!({
                "discussion_id": target,
                "title": title,
                "total_messages": total,
                "returned": tail.len(),
                "truncated": total > tail.len(),
                "messages": tail,
            }),
        )
    }

    /// KT-340 — the other discussions of this project, so an agent can find the
    /// room it needs instead of being handed a UUID.
    async fn list_project_discussions(&self, call: &ToolCall) -> ToolOutcome {
        let Some(disc_id) = self.disc_id.clone() else {
            return fail(
                call,
                "this run has no discussion, so it has no project to list",
            );
        };
        let limit = count_arg(call, "limit").unwrap_or(20).clamp(1, 100) as usize;
        let words: Vec<String> = call.arguments["query"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let rows = self
            .state
            .db
            .with_read_conn(move |conn| {
                let Some(here) = crate::db::discussions::get_discussion(conn, &disc_id)? else {
                    return Ok(Vec::new());
                };
                let Some(project_id) = here.project_id else {
                    return Ok(Vec::new());
                };
                Ok(crate::db::discussions::list_discussions(conn)?
                    .into_iter()
                    .filter(|d| d.project_id.as_deref() == Some(project_id.as_str()))
                    .filter(|d| {
                        let title = d.title.to_lowercase();
                        words.iter().all(|word| title.contains(word))
                    })
                    .map(|d| {
                        serde_json::json!({
                            "discussion_id": d.id,
                            "title": d.title,
                            "agent": format!("{:?}", d.agent),
                        })
                    })
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap_or_default();
        ok(
            call,
            serde_json::json!({
                "total": rows.len(),
                "shown": rows.len().min(limit),
                "discussions": rows.into_iter().take(limit).collect::<Vec<_>>(),
            }),
        )
    }

    /// KT-946 — `read_file` on a file attached to this very discussion. `None`
    /// means "not an attachment of this room": the caller proceeds with the
    /// ordinary workspace rules, which stay exactly as KT-338 drew them.
    async fn read_attached_file(&self, call: &ToolCall) -> Option<ToolOutcome> {
        use crate::api::agent_workspace_tools as ws;
        let requested = call.arguments["path"].as_str()?;
        if !ws::could_reference_attachment(requested) {
            return None;
        }
        let disc_id = self.disc_id.clone()?;
        let attachments = self
            .state
            .db
            .with_read_conn(move |conn| {
                crate::db::discussions::list_attachment_files(conn, &disc_id)
                    .map_err(|error| anyhow::anyhow!(error))
            })
            .await
            .ok()?;
        let disk_path = ws::match_attachment(&attachments, requested)?;
        let as_count = |field: &str| count_arg(call, field).map(|value| value as usize);
        Some(
            match ws::read_attachment_payload(
                disk_path,
                requested,
                as_count("offset"),
                as_count("limit"),
            ) {
                Ok(payload) => ok(call, payload),
                Err(message) => fail(call, message),
            },
        )
    }

    /// KT-338 — web and workspace tools. Every refusal is a readable `fail`, never
    /// an opaque error: the model must be able to correct its own call.
    async fn execute_workspace_tool(&self, call: &ToolCall) -> ToolOutcome {
        use crate::api::agent_workspace_tools as ws;
        if call.name == "web_fetch" {
            let Some(url) = call.arguments["url"].as_str() else {
                return fail(call, "missing required field `url`");
            };
            return match ws::check_fetch_url(url).await {
                Err(refusal) => fail(call, refusal.message_in(self.room_lang().await)),
                Ok(validated) => match ws::fetch_text(validated).await {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                },
            };
        }
        // KT-946 — a file attached to THIS discussion is readable wherever Kronn
        // stored it, even by a room with no workspace at all, so this comes
        // before the workspace is demanded. Anything that is not one of the
        // room's own attachments falls through to the unchanged scope below.
        if call.name == "read_file" {
            if let Some(outcome) = self.read_attached_file(call).await {
                return outcome;
            }
        }
        // The remaining tools are workspace-scoped.
        let Some(root) = self.workspace_root().await else {
            return fail(call, self.workspace_refusal().await);
        };
        // KT-2103 — a room turn follows its access decision, read at every call so
        // a lowered level applies at once; any other caller keeps the single root.
        // The single root (a step, an audit, a worker room) closes what a room does.
        let roots = match self.http_roots(&root).await {
            Ok(Some(roots)) => roots,
            Ok(None) => {
                let mut roots = crate::api::agent_workspace_tools::roots::single_root(
                    &root,
                    self.worker_room || self.audit_workspace.is_some(),
                );
                roots.roots.extend(self.linked_roots(&root).await);
                roots
            }
            Err(why) => return fail(call, why),
        };
        let scoped = match roots.scope_call(call) {
            Err(ws::Refusal::OutsideWorkspace(path)) => {
                let lang = self.room_lang().await;
                if let Some(retry) = roots.sibling_retry_path(call) {
                    let mut outcome = fail(call, lang.pick(
                        "Les chemins parents sont refusés. Réessayez avec le chemin absolu de kronn_retry_path. Utilisez des chemins absolus pour les autres projets ouverts.",
                        "Parent paths are refused. Retry with the absolute path in kronn_retry_path. Use absolute paths for other opened projects.", "Las rutas padre se rechazan. Reintenta con la ruta absoluta de kronn_retry_path. Usa rutas absolutas para los demás proyectos abiertos.", "父路径会被拒绝。请使用 kronn_retry_path 中的绝对路径重试。其他已打开的项目请使用绝对路径。",
                    ));
                    outcome.content["kronn_retry_path"] = json!(retry);
                    return outcome;
                }
                return fail(call, ws::Refusal::OutsideWorkspace(path).message_in(lang));
            }
            Err(refusal) => return fail(call, refusal.message_in(self.room_lang().await)),
            Ok(scoped) => scoped,
        };
        let original = call;
        let (root, call) = match &scoped {
            Some((scoped_root, scoped_call)) => (scoped_root.clone(), scoped_call),
            None => (root, call),
        };
        if matches!(
            call.name.as_str(),
            "write_file" | "edit_file" | "edit_lines" | "insert_after_line"
        ) {
            if let (Some(path), Ok(storage)) = (
                call.arguments["path"].as_str(),
                root.join(".kronn/context-files").canonicalize(),
            ) {
                if ws::resolve_in_workspace(&root, path).is_ok_and(|path| path.starts_with(storage))
                {
                    return fail(call, self.room_lang().await.pick(
                        "Les pièces jointes de la discussion sont en lecture seule : copiez leur contenu dans un autre fichier de l'espace de travail pour le modifier.",
                        "Discussion attachments are read-only; copy the content to a separate workspace file to edit it.", "Los adjuntos de la discusión son de solo lectura: copia su contenido en otro archivo del espacio de trabajo para modificarlo.", "讨论附件为只读：请将其内容复制到工作区中的另一个文件后再修改。",
                    ));
                }
            }
        }
        let mut outcome = match call.name.as_str() {
            "read_file" => match call.arguments["path"].as_str() {
                None => fail(call, "missing required field `path`"),
                Some(path) => {
                    let as_count = |field: &str| count_arg(call, field).map(|value| value as usize);
                    match ws::read_file_payload(&root, path, as_count("offset"), as_count("limit"))
                    {
                        // An audit may run on a hosted model: a private key read
                        // into its context leaves the machine. Its path is the finding.
                        Ok(payload)
                            if self.audit_workspace.is_some()
                                && payload["text"].as_str().is_some_and(holds_private_key) =>
                        {
                            fail(
                                call,
                                format!(
                                    "`{path}` holds a private key. Its content is never read during \
                                     an audit: report the path as the finding (a private key committed \
                                     to the repository) without quoting any of it."
                                ),
                            )
                        }
                        Ok(payload) => ok(call, payload),
                        Err(message) => fail(call, message),
                    }
                }
            },
            "write_file" => {
                let Some(path) = call.arguments["path"].as_str() else {
                    return fail(call, "missing required field `path`");
                };
                let Some(content) = call.arguments["content"].as_str() else {
                    return fail(call, "missing required field `content`");
                };
                // An audit step is the only writer of its own document, and Kronn
                // itself rewrites that document between attempts (citation repair),
                // so a receipt the model kept goes stale; once the write window has
                // withdrawn read_file it could not get a fresh one (run O7, step 8).
                let own_receipt = (call.arguments["expected_sha256"].as_str().is_none()
                    && self.audit_step_target.as_deref() == Some(normalized_rel(path)))
                .then(|| ws::own_document_receipt(&root, normalized_rel(path)))
                .flatten();
                match ws::write_file_payload_with_receipt(
                    &root,
                    path,
                    content,
                    call.arguments["expected_sha256"]
                        .as_str()
                        .or(own_receipt.as_deref()),
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                }
            }
            "list_files" => match ws::list_files_payload(
                &root,
                call.arguments["path"].as_str(),
                flag_arg(call, "recursive").unwrap_or(false),
            ) {
                Ok(payload) => ok(call, payload),
                Err(message) => fail(call, message),
            },
            "git_status" => match ws::git_status_payload(&root) {
                // Named, so a status asked of another repository says whose it is.
                Ok(mut payload) if scoped.is_some() => {
                    payload["repository"] = Value::String(root.to_string_lossy().into_owned());
                    ok(call, payload)
                }
                Ok(payload) => ok(call, payload),
                Err(message) => fail(call, message),
            },
            "git_diff" => match ws::git_diff_payload(
                &root,
                call.arguments["revision_range"].as_str(),
                call.arguments["path"].as_str(),
            ) {
                Ok(payload) => ok(call, payload),
                Err(message) => fail(call, message),
            },
            "git_log" => {
                match ws::git_log_payload(
                    &root,
                    count_arg(call, "limit").map(|v| v as u32),
                    call.arguments["path"].as_str(),
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                }
            }
            "git_commit" => {
                let Some(discussion_id) = self.disc_id.clone() else {
                    return fail(
                        call,
                        "git_commit is available only to a native worker in its managed task worktree",
                    );
                };
                let Some(actor_type) = self.actor_type.clone() else {
                    return fail(
                        call,
                        "git_commit requires a typed native worker identity supplied by Kronn",
                    );
                };
                let canonical_root = match root.canonicalize() {
                    Ok(root) => root,
                    Err(_) => return fail(call, ws::Refusal::NoWorkspace.message()),
                };
                let canonical_path = canonical_root.to_string_lossy().to_string();
                let source_message_id = self.source_message_id.clone();
                let authorised = self
                    .state
                    .db
                    .with_read_conn(move |conn| {
                        let Some(execution) =
                            crate::db::orchestration::managed_working_execution_for_workspace(
                                conn,
                                &discussion_id,
                                &canonical_path,
                            )?
                        else {
                            return Ok(None);
                        };
                        native_execution_for_caller(
                            conn,
                            &execution.id,
                            &discussion_id,
                            &actor_type,
                            source_message_id.as_deref(),
                            false,
                        )?;
                        // Which hooks Kronn may run for this commit (KT-1745).
                        let project_id =
                            crate::db::discussion_workspaces::get_managed_for_execution(
                                conn,
                                &execution.id,
                            )?
                            .map(|workspace| workspace.project_id);
                        let hooks =
                            crate::db::projects::worker_commit_hooks(conn, project_id.as_deref());
                        Ok(Some((execution.base_sha, hooks)))
                    })
                    .await;
                // A room turn offered the tool at launch, still at Accès complet, with
                // no task execution in this folder (KT-2400).
                if matches!(authorised, Ok(None))
                    && self.room_commit
                    && roots.commit_open
                    && !self.worker_room
                {
                    return self.commit_in_room(call, &roots).await;
                }
                // The pinned base the doc citations are compared with (KT-1721).
                let Ok(Some((base_sha, hooks))) = authorised else {
                    return fail(
                        call,
                        "git_commit is available only to the exact active native worker in its managed task worktree",
                    );
                };
                let Some(files) = call.arguments["files"].as_array() else {
                    return fail(call, "missing array field `files`");
                };
                let files: Result<Vec<String>, _> = files
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_string)
                            .ok_or("every `files` entry must be a string")
                    })
                    .collect();
                let files = match files {
                    Ok(files) => files,
                    Err(message) => return fail(call, message),
                };
                let Some(message) = call.arguments["message"].as_str() else {
                    return fail(call, "missing required field `message`");
                };
                let message = message.to_string();
                let committed = tokio::task::spawn_blocking(move || {
                    ws::git_commit_payload_reanchoring_docs_with_hooks(
                        &canonical_root,
                        &files,
                        &message,
                        None,
                        base_sha.as_deref(),
                        hooks,
                    )
                })
                .await;
                match committed {
                    Ok(Ok(payload)) => ok(call, payload),
                    Ok(Err(message)) => fail(call, message),
                    Err(error) => fail(call, format!("git_commit task failed: {error}")),
                }
            }
            "find_files" => match call.arguments["pattern"].as_str() {
                None => fail(call, "missing required field `pattern`"),
                Some(pattern) => match ws::find_files_payload(&root, pattern) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                },
            },
            "edit_file" => {
                let Some(path) = call.arguments["path"].as_str() else {
                    return fail(call, "missing required field `path`");
                };
                // Never trimmed: leading whitespace IS the anchor in an
                // indentation-significant file.
                let Some(old_string) = call.arguments["old_string"].as_str() else {
                    return fail(call, "missing required field `old_string`");
                };
                let Some(new_string) = call.arguments["new_string"].as_str() else {
                    return fail(
                        call,
                        "missing required field `new_string` (may be empty to delete)",
                    );
                };
                let Some(expected_sha256) = call.arguments["expected_sha256"].as_str() else {
                    return fail(
                        call,
                        "missing required field `expected_sha256`; copy `content_sha256` from the read/search result used for this edit",
                    );
                };
                match ws::edit_file_payload(
                    &root,
                    path,
                    old_string,
                    new_string,
                    flag_arg(call, "replace_all").unwrap_or(false),
                    expected_sha256,
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                }
            }
            "edit_lines" => {
                let Some(path) = call.arguments["path"].as_str() else {
                    return fail(call, "missing required field `path`");
                };
                if call.arguments.get("start_line").is_none() {
                    return fail(call, "missing required field `start_line`");
                }
                let Some(start_line) =
                    count_arg(call, "start_line").and_then(|value| usize::try_from(value).ok())
                else {
                    return fail(call, "`start_line` must be a positive integer");
                };
                if call.arguments.get("end_line").is_none() {
                    return fail(call, "missing required field `end_line`");
                }
                let Some(end_line) =
                    count_arg(call, "end_line").and_then(|value| usize::try_from(value).ok())
                else {
                    return fail(call, "`end_line` must be a positive integer");
                };
                let Some(new_string) = call.arguments["new_string"].as_str() else {
                    return fail(
                        call,
                        "missing required field `new_string` (may be empty to delete)",
                    );
                };
                let Some(expected_sha256) = call.arguments["expected_sha256"].as_str() else {
                    return fail(
                        call,
                        "missing required field `expected_sha256`; copy `content_sha256` from the read/search result used for this edit",
                    );
                };
                match ws::edit_lines_payload(
                    &root,
                    path,
                    start_line,
                    end_line,
                    new_string,
                    expected_sha256,
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                }
            }
            "insert_after_line" => {
                let Some(path) = call.arguments["path"].as_str() else {
                    return fail(call, "missing required field `path`");
                };
                if call.arguments.get("anchor_line").is_none() {
                    return fail(call, "missing required field `anchor_line`");
                }
                let Some(anchor_line) = count_arg(call, "anchor_line")
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|value| *value > 0)
                else {
                    return fail(call, "`anchor_line` must be a positive integer");
                };
                let Some(new_string) = call.arguments["new_string"].as_str() else {
                    return fail(call, "missing required field `new_string`");
                };
                let Some(expected_sha256) = call.arguments["expected_sha256"].as_str() else {
                    return fail(
                        call,
                        "missing required field `expected_sha256`; copy `content_sha256` from the authoritative read",
                    );
                };
                match ws::insert_after_line_payload(
                    &root,
                    path,
                    anchor_line,
                    new_string,
                    expected_sha256,
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                }
            }
            "search_text" => match call.arguments["query"].as_str() {
                None => fail(call, "missing required field `query`"),
                Some(query) => match ws::search_text_payload_guarded(
                    &root,
                    query,
                    call.arguments["path_glob"].as_str(),
                    flag_arg(call, "case_sensitive").unwrap_or(false),
                    true,
                ) {
                    Ok(payload) => ok(call, payload),
                    Err(message) => fail(call, message),
                },
            },
            other => fail(call, format!("unknown workspace tool `{other}`")),
        };
        // KT-2419: the relative argument is private to the scoped executor.
        // Echoing "README.md" for all six checkouts sends the next edit or
        // commit back to the primary project. Return the checked location.
        if scoped.is_some() && roots.roots.iter().any(|r| r.own && r.path != root) {
            outcome.call = original.clone();
            if outcome.ok
                && matches!(
                    call.name.as_str(),
                    "read_file" | "write_file" | "edit_file" | "edit_lines" | "insert_after_line"
                )
            {
                if let Some(path) = call.arguments["path"].as_str() {
                    outcome.content["path"] = json!(root.join(path));
                }
            }
        }
        outcome
    }

    /// KT-2457 — the linked repositories this audit still reads, checked at each
    /// call: one replaced, or holding a project registered since, is dropped.
    async fn linked_roots(
        &self,
        work_dir: &std::path::Path,
    ) -> Vec<crate::agents::read_only_repos::BrokerRoot> {
        use crate::agents::read_only_repos::{linked_refusal, BrokerRoot};
        use crate::agents::runner::RegisteredProjects;
        if self.audit_linked.is_empty() {
            return Vec::new();
        }
        let RegisteredProjects::Known(registered) = RegisteredProjects::read(&self.state.db).await
        else {
            return Vec::new();
        };
        self.audit_linked
            .iter()
            .filter(|linked| {
                linked_refusal(&AgentType::Custom, work_dir, &registered, linked).is_none()
            })
            .map(|linked| BrokerRoot::new(linked.root().to_path_buf(), false, false))
            .collect()
    }

    /// The roots this HTTP agent's file tools reach in a room turn; `None` for a
    /// worker room, a workflow step, an audit or a room with no project (the
    /// single root of before), and when the access cannot be read.
    /// `Err` when a room turn's access cannot be read: the call is refused rather
    /// than run on the single root, which closes no Git or agent file.
    async fn http_roots(
        &self,
        work_dir: &std::path::Path,
    ) -> Result<Option<crate::api::agent_workspace_tools::roots::HttpRoots>, String> {
        let (Some(disc_id), Some(agent)) = (self.disc_id.clone(), self.actor_type.clone()) else {
            return Ok(None);
        };
        if self.worker_room
            || self.audit_workspace.is_some()
            || self.workflow_run_id.is_some()
            || !crate::agents::runner::is_http_chat_agent(&agent)
        {
            return Ok(None);
        }
        let unread = |error: String| {
            tracing::warn!("HTTP file tools refused: the room's access is unreadable: {error}");
            format!("refused: this room's access could not be read ({error}); nothing was touched")
        };
        let dir = work_dir.to_path_buf();
        let room = self
            .state
            .db
            .with_read_conn(move |conn| {
                crate::agents::room_reach::http_room_access(conn, &disc_id, &agent, &dir)
            })
            .await
            .map_err(|error| unread(error.to_string()))?;
        let Some(room) = room else { return Ok(None) };
        let dir = work_dir.to_path_buf();
        let read_grants: Vec<std::path::PathBuf> = room
            .plan
            .granted
            .iter()
            .filter(|entry| {
                entry.project.access != crate::models::discussion_scope::ScopeAccess::Code
            })
            .map(|entry| std::path::PathBuf::from(&entry.project.path))
            .collect();
        tokio::task::spawn_blocking(move || {
            crate::api::agent_workspace_tools::roots::HttpRoots::build(
                &dir,
                &room.plan.checkouts(),
                room.registered.as_deref(),
                &read_grants,
            )
        })
        .await
        .map(Some)
        .map_err(|error| unread(error.to_string()))
    }

    /// KT-2400 — `git_commit` in a room at Accès complet: the files must all be
    /// writable in one root, and Kronn commits them there on the current branch
    /// with that project's commit identity and worker hook policy. No push.
    async fn commit_in_room(
        &self,
        call: &ToolCall,
        roots: &crate::api::agent_workspace_tools::roots::HttpRoots,
    ) -> ToolOutcome {
        use crate::api::agent_workspace_tools as ws;
        let Some(files) = call.arguments["files"].as_array() else {
            return fail(call, "missing array field `files`");
        };
        let files: Option<Vec<String>> = files
            .iter()
            .map(|value| value.as_str().map(str::to_string))
            .collect();
        let Some(files) = files else {
            return fail(call, "every `files` entry must be a string");
        };
        let Some(message) = call.arguments["message"].as_str() else {
            return fail(call, "missing required field `message`");
        };
        if files.len() > 100 {
            return fail(call, "refused: at most 100 files per commit");
        }
        let (repository, relative) = match roots.resolve_commit(&files, call.arguments.get("path"))
        {
            Ok(settled) => settled,
            Err(message) => return fail(call, message),
        };
        let own_project = self.effective_project_id().await;
        let own = roots
            .roots
            .iter()
            .find(|root| root.own)
            .map(|root| root.path.clone());
        let target = repository.clone();
        let hooks = self
            .state
            .db
            .with_read_conn(move |conn| {
                // The project at that path; the room's own for its own workspace.
                let project_id = crate::db::projects::list_projects(conn)?
                    .into_iter()
                    .find(|project| {
                        std::path::Path::new(&project.path)
                            .canonicalize()
                            .is_ok_and(|path| path == target)
                    })
                    .map(|project| project.id)
                    .or(own_project.filter(|_| own.as_deref() == Some(target.as_path())));
                Ok(crate::db::projects::worker_commit_hooks(
                    conn,
                    project_id.as_deref(),
                ))
            })
            .await
            .unwrap_or_default();
        let message = message.to_string();
        let at = repository.clone();
        let committed = tokio::task::spawn_blocking(move || {
            // Finishing a human's merge, rebase or pick would commit paths the
            // agent may not write; checked right before staging.
            if let Some(operation) = crate::api::git_ops::operation_in_progress(&at) {
                return Err(format!(
                    "refused: a {operation} is in progress in {}; the person who started it finishes it",
                    at.display()
                ));
            }
            // Checked again right before staging: only a regular file, or the
            // deletion of one tracked file. A folder or a link would take more.
            if let Some(path) = relative.iter().find(|path| {
                match std::fs::symlink_metadata(at.join(path)) {
                    Ok(meta) => !meta.is_file(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        !crate::api::git_ops::is_one_tracked_file(&at, path)
                    }
                    Err(_) => true,
                }
            }) {
                return Err(format!(
                    "refused: `{path}` in {} is neither a regular file nor a tracked file that was deleted. For another repository, pass the absolute path in `files`.",
                    at.display()
                ));
            }
            ws::git_commit_payload_outside_a_merge(&at, &relative, &message, hooks)
        })
        .await;
        match committed {
            Ok(Ok(mut payload)) => {
                payload["repository"] = Value::String(repository.to_string_lossy().into_owned());
                ok(call, payload)
            }
            Ok(Err(message)) => fail(call, message),
            Err(error) => fail(call, format!("git_commit task failed: {error}")),
        }
    }

    /// This run as an API broker caller: the identity the runner bound at
    /// launch. Unbound, the agent type alone (an unknown model).
    async fn api_caller(&self) -> crate::core::api_access::ApiCaller {
        let bound = self
            .launch_identity
            .lock()
            .ok()
            .and_then(|bound| bound.clone());
        let identity = bound.or_else(|| {
            self.actor_type
                .clone()
                .map(|agent_type| crate::core::api_access::AgentIdentity {
                    agent_type,
                    model: None,
                })
        });
        crate::core::api_access::ApiCaller::Agent {
            identity,
            discussion_ids: self.disc_id.iter().cloned().collect(),
            workflow_run_id: self.workflow_run_id.clone(),
        }
    }

    /// The rooms and run this agent was launched from, for its trust level
    /// (KT-1492).
    pub fn trust_origin(&self) -> crate::db::trust::TrustOrigin {
        crate::db::trust::TrustOrigin {
            discussion_ids: self
                .disc_id
                .iter()
                .filter(|id| !id.trim().is_empty())
                .cloned()
                .collect(),
            workflow_run_id: self.workflow_run_id.clone(),
            workflow_id: None,
            project_id: self.project_id.clone(),
        }
    }

    async fn effective_project_id(&self) -> Option<String> {
        if self.project_id.is_some() {
            return self.project_id.clone();
        }
        let disc_id = self.disc_id.clone()?.trim().to_string();
        if disc_id.is_empty() {
            return None;
        }
        self.state
            .db
            .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &disc_id))
            .await
            .ok()
            .flatten()
            .and_then(|discussion| discussion.project_id)
    }

    fn discussion_id(&self, call: &ToolCall) -> Option<String> {
        self.disc_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(str::to_string)
            .or_else(|| required_string(call, "discussion_id"))
    }

    /// Only the runner can name a native principal. Never use tool arguments
    /// or the discussion a workflow step happens to be hosted in.
    fn planning_write<T>(&self, request: T) -> crate::api::planning::PlanningWrite<T> {
        let room = (|| {
            if self.worker_room || self.workflow_run_id.is_some() || self.audit_workspace.is_some()
            {
                return None;
            }
            Some(json!({
                "discussion_id": self.disc_id.as_ref()?,
                "agent_type": crate::db::orchestration::agent_type_to_db(self.actor_type.as_ref()?),
                "dispatch_job_id": self.source_dispatch_job_id.as_ref()?,
                "source_message_id": self.source_message_id.as_ref()?,
            }))
        })();
        crate::api::planning::PlanningWrite::new(request, room)
    }

    fn actor(&self) -> PlanningActor {
        PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some(self.actor_id.clone()),
            session_id: self.actor_session_id(),
            source_message_id: self.source_message_id.clone(),
            token_declared: false,
        }
    }

    fn actor_session_id(&self) -> Option<String> {
        let discussion_id = self
            .disc_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())?;
        let source_message_id = self
            .source_message_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())?;
        Some(format!("native:{discussion_id}:{source_message_id}"))
    }

    /// KT-2695 — the created task, with its ticket in the project's tracker. The
    /// task stays whatever the tracker answers.
    async fn with_ticket(
        &self,
        call: &ToolCall,
        task: crate::models::PlanningTaskDetail,
    ) -> ToolOutcome {
        let writer = crate::api::planning_tickets::Writer {
            launch: Some(crate::api::planning_tickets::Launch {
                caller: self.api_caller().await,
                project: self.effective_project_id().await,
                full: self.full_access().await,
            }),
        };
        let request = crate::api::planning_tickets::TicketRequest {
            assignee: None,
            actor: self.actor(),
        };
        let answer = crate::api::planning_tickets::ticket_for(
            &self.state,
            task.summary.id.clone(),
            request,
            writer,
        )
        .await;
        let ticket = match &answer.data {
            Some(linked) => json!(linked.ticket),
            None => json!({"state": "failed", "error": answer.error}),
        };
        let mut outcome = unwrap_api_compact_task(call, true, Some(task), None);
        outcome.content["ticket"] = ticket;
        outcome
    }

    fn actor_json(&self) -> Value {
        serde_json::to_value(self.actor()).expect("PlanningActor is serializable")
    }

    /// Test seam for `resolve_config_id`, which is otherwise only reachable
    /// through a live tool call.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn resolve_config_id_pub(&self, slug: &str) -> Option<String> {
        self.resolve_config_id(slug).await
    }

    /// The config id Kronn would use for a plugin slug. `None` when the plugin
    /// has no configuration, which is a real answer, not an error to hide.
    async fn resolve_config_id(&self, slug: &str) -> Option<String> {
        let lists =
            crate::api::mcps::overview_for(&self.state, None, crate::api::mcps::ScanReader::Nobody)
                .await
                .ok()?;
        let v = serde_json::to_value(lists).ok()?;
        let project_id = self.effective_project_id().await;
        let full = self.full_access().await;
        let configs = v["configs"].as_array()?;
        let matching = |full: bool| {
            configs.iter().find(|c| {
                c["server_id"] == slug && config_is_in_scope(c, project_id.as_deref(), full)
            })
        };
        // The room's own config first; another project's only at Accès complet.
        matching(false)
            .or_else(|| full.then(|| matching(true)).flatten())
            .and_then(|c| c["id"].as_str().map(str::to_string))
    }

    async fn config_id_in_scope(&self, slug: &str, config_id: &str, full: bool) -> bool {
        let lists =
            crate::api::mcps::overview_for(&self.state, None, crate::api::mcps::ScanReader::Nobody)
                .await
                .ok();
        let Some(v) = lists.and_then(|data| serde_json::to_value(data).ok()) else {
            return false;
        };
        let project_id = self.effective_project_id().await;
        v["configs"].as_array().is_some_and(|configs| {
            configs.iter().any(|config| {
                config["id"] == config_id
                    && config["server_id"] == slug
                    && config_is_in_scope(config, project_id.as_deref(), full)
            })
        })
    }
}

fn native_execution_for_caller(
    conn: &rusqlite::Connection,
    execution_id: &str,
    discussion_id: &str,
    actor_type: &AgentType,
    source_message_id: Option<&str>,
    principal_only: bool,
) -> anyhow::Result<crate::models::TaskExecution> {
    let execution =
        crate::api::orchestration::resolve_task_execution_reference(conn, execution_id)?
            .ok_or_else(|| anyhow::anyhow!("execution not found or caller is not a party"))?;
    let is_principal = execution.parent_discussion_id == discussion_id;
    let provider_matches = execution
        .worker_agent_type
        .as_deref()
        .map(crate::db::orchestration::agent_type_from_db)
        .transpose()?
        .as_ref()
        == Some(actor_type);
    let is_native_worker = execution.worker_cli_session_id.is_none()
        && execution.sub_discussion_id.as_deref() == Some(discussion_id)
        && provider_matches
        && crate::api::orchestration::native_worker_dispatch_matches(
            conn,
            &execution,
            source_message_id,
        )?;
    let authorized = if principal_only {
        is_principal
            && crate::db::orchestration::lead::permits(conn, &execution.id, None, actor_type)?
    } else {
        is_principal || is_native_worker
    };
    if !authorized {
        anyhow::bail!(if principal_only {
            "execution not found or caller is not its principal"
        } else {
            "execution not found or caller is not a party"
        });
    }
    Ok(execution)
}

/// Resolve a worker's delivery target solely from context Kronn attached to
/// this executor. Model arguments are deliberately absent from this boundary:
/// even a valid execution id for a concurrent worker cannot redirect delivery.
fn native_worker_execution_for_trusted_dispatch(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    actor_type: &AgentType,
    source_message_id: Option<&str>,
    source_dispatch_job_id: Option<&str>,
) -> anyhow::Result<crate::models::TaskExecution> {
    let dispatch_job_id = source_dispatch_job_id
        .ok_or_else(|| anyhow::anyhow!("execution not found or caller is not a party"))?;
    let Some(execution) =
        crate::db::orchestration::get_execution_for_dispatch(conn, dispatch_job_id)?
    else {
        // KT-1540 — a worker woken in the room of an execution that is no longer
        // `Working` (its turn ended undelivered and nobody resumed it) is told so
        // before it works for nothing. Only that room's own worker provider is.
        let stalled =
            crate::db::orchestration::get_execution_for_sub_discussion(conn, discussion_id)?
                .filter(|execution| {
                    execution.status != crate::models::TaskExecutionStatus::Working
                        && execution.worker_agent_type.as_deref()
                            == Some(crate::db::orchestration::agent_type_to_db(actor_type).as_str())
                });
        return Err(match stalled {
            Some(execution) => anyhow::anyhow!(
                "this execution is {}: it cannot be delivered from this turn, so do not \
                 continue the work. Its principal must resume it (task_exec_resume), or \
                 reassign or cancel it",
                execution.status.as_str()
            ),
            None => anyhow::anyhow!("execution not found or caller is not a party"),
        });
    };
    native_execution_for_caller(
        conn,
        &execution.id,
        discussion_id,
        actor_type,
        source_message_id,
        false,
    )
}

/// Read a whole-number argument, whether the model typed it as a number or as
/// a string.
///
/// Measured, not defensive: a worker asked for `read_file` with
/// `{"limit":"120","offset":"1995"}`. `as_u64` said None, the slice was
/// SILENTLY dropped, the whole file came back, and the model — having received
/// something other than what it asked for — asked again, identically, until the
/// loop guard refused it. A quoted number is the same number; refusing it would
/// at least have been honest, but accepting it is what the caller meant.
fn count_arg(call: &ToolCall, field: &str) -> Option<u64> {
    let value = &call.arguments[field];
    value.as_u64().or_else(|| {
        let text = value.as_str()?.trim();
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    })
}

/// Same for booleans: `"true"` from a model that quotes everything means true.
fn flag_arg(call: &ToolCall, field: &str) -> Option<bool> {
    let value = &call.arguments[field];
    value.as_bool().or_else(|| match value.as_str()?.trim() {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    })
}

fn required_string(call: &ToolCall, field: &str) -> Option<String> {
    call.arguments[field]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// `max_review_rounds` of a native launch: absent = Settings > Workers default;
/// an integer or `"unlimited"`; anything else (including `null`) is refused.
fn max_review_rounds_argument(call: &ToolCall) -> Result<Option<u32>, String> {
    crate::api::orchestration::review_rounds_argument(call.arguments.get("max_review_rounds"))
}

/// KT-1564 — the `quota_fallback_agents` of a launch: the providers the
/// principal explicitly lets the execution fall back to on a quota refusal.
/// Absent means never; an explicit `null` or a non-provider is refused rather
/// than read as "no fallback".
fn quota_fallback_agents_argument(
    call: &ToolCall,
) -> Result<Vec<crate::models::AgentType>, String> {
    match call.arguments.get("quota_fallback_agents") {
        None => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid quota_fallback_agents: {error}")),
    }
}

/// The `validations` argument of a principal tool, structure only. `None` is a
/// genuinely ABSENT field; an explicit `null` is refused, never read as "no
/// gates". Whether a command can run is decided by
/// `validate_new_validation_specs`, which each caller applies as its role needs
/// (launch and update refuse, prepare reports it as a reason).
fn validations_argument(
    call: &ToolCall,
) -> Result<Option<Vec<crate::models::ValidationSpec>>, String> {
    match call.arguments.get("validations") {
        None => Ok(None),
        Some(Value::Null) => Err("invalid validations: must be an array, not null".into()),
        Some(value) => serde_json::from_value::<Vec<crate::models::ValidationSpec>>(value.clone())
            .map(Some)
            .map_err(|error| format!("invalid validations: {error}")),
    }
}

fn task_worker_scope_contract(
    call: &ToolCall,
) -> Result<
    (
        crate::api::orchestration::TaskWorkerScopeIntent,
        Option<crate::models::TaskWorkerScope>,
    ),
    String,
> {
    use crate::api::orchestration::TaskWorkerScopeIntent;

    let intent = match call
        .arguments
        .get("worker_scope_intent")
        .and_then(Value::as_str)
    {
        Some("generic") => TaskWorkerScopeIntent::Generic,
        Some("scoped") => TaskWorkerScopeIntent::Scoped,
        _ => {
            return Err(
                "missing or invalid `worker_scope_intent`; the tool schema may be stale — reconnect before retrying"
                    .into(),
            )
        }
    };
    let worker_scope = match call.arguments.get("worker_scope") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<crate::models::TaskWorkerScope>(value.clone())
                .map_err(|error| format!("invalid worker_scope: {error}"))?,
        ),
    };
    if let Some(reason) = crate::api::orchestration::worker_scope_contract_refusal(
        Some(intent),
        worker_scope.as_ref(),
    ) {
        return Err(format!("{}: {}", reason.code, reason.detail));
    }
    Ok((intent, worker_scope))
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

/// Trim a description to something a model can scan without paying for prose.
fn brief(v: &Value, max: usize) -> String {
    let s = v.as_str().unwrap_or("").trim();
    match s.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &s[..cut]),
        None => s.to_string(),
    }
}

/// What a model needs to pick a plugin: slug and purpose. **Not** the API
/// specs — the raw overview is ~52 KB (~13k tokens), which would swallow a
/// local model's whole context window on the first tool call. Specs are
/// fetched one plugin at a time via `api_endpoints`.
/// `full`: the room is at Accès complet (KT-2286), every config is its own.
fn config_is_in_scope(config: &Value, project_id: Option<&str>, full: bool) -> bool {
    if full || config["is_global"].as_bool().unwrap_or(false) {
        return true;
    }
    match project_id {
        Some(project_id) => config["project_ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == project_id)),
        None => config["include_general"].as_bool().unwrap_or(false),
    }
}

fn compact_plugin_list(overview: &Value, project_id: Option<&str>, full: bool) -> Value {
    let configs = overview["configs"].as_array();
    // `api_call` needs the CONFIG id, not just the plugin slug — a plugin can
    // be wired more than once (different accounts/projects) and the broker
    // resolves credentials per config. Omitting it made every api_call fail
    // with "Either (api_plugin_slug + api_config_id) OR quick_api_id is
    // required" and left the model with no way to discover it.
    // The room's own config first; another project's only at Accès complet.
    let config_for = |slug: &Value| -> Option<Value> {
        let matching = |full: bool| {
            configs?
                .iter()
                .find(|c| c["server_id"] == *slug && config_is_in_scope(c, project_id, full))
        };
        matching(false)
            .or_else(|| full.then(|| matching(true)).flatten())
            .map(|c| c["id"].clone())
    };
    let plugins: Vec<Value> = overview["servers"]
        .as_array()
        .map(|servers| {
            servers
                .iter()
                .filter(|s| !s["api_spec"].is_null())
                // A plugin with no config has no credentials, so it cannot be
                // called; listing it would only invite a failing api_call.
                .filter_map(|s| {
                    let config_id = config_for(&s["id"])?;
                    let mut plugin = json!({
                        "slug": s["id"],
                        "api_config_id": config_id,
                        "name": s["name"],
                        "purpose": brief(&s["description"], 160),
                    });
                    if let Some(policy) = access_policy_for(overview, &s["id"]) {
                        plugin["access"] =
                            json!(crate::core::api_access::describe_rule(&policy.access));
                    }
                    Some(plugin)
                })
                .collect()
        })
        .unwrap_or_default();
    // KT-2257: the L0 scan of each MCP connection in scope, as the Plugins
    // page shows it. A state is never "safe"; `no_signal` is not a guarantee.
    let in_scope = |config_id: &Value| {
        configs.is_some_and(|configs| {
            configs
                .iter()
                .any(|c| c["id"] == *config_id && config_is_in_scope(c, project_id, full))
        })
    };
    let security: Vec<Value> = overview["security"]
        .as_array()
        .map(|statuses| {
            statuses
                .iter()
                .filter(|status| in_scope(&status["config_id"]))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    json!({
        "plugins": plugins,
        "security": security,
        "next": "call api_endpoints with a slug to see its paths, then api_call with BOTH \
                 the slug and its api_config_id",
    })
}

/// A plugin's access policy from the overview (KT-1026), if it has one.
fn access_policy_for(overview: &Value, slug: &Value) -> Option<crate::models::ApiAccessPolicy> {
    overview["access_policies"]
        .as_array()?
        .iter()
        .find(|entry| entry["server_id"] == *slug)
        .and_then(|entry| serde_json::from_value(entry["policy"].clone()).ok())
}

/// Endpoint paths for a single plugin. Method + path + a short summary is
/// what `api_call` actually needs; the rest of the spec is noise to a model.
fn compact_endpoints(overview: &Value, slug: &str) -> Option<Value> {
    let server = overview["servers"]
        .as_array()?
        .iter()
        .find(|s| s["id"] == slug && !s["api_spec"].is_null())?;
    let policy = access_policy_for(overview, &json!(slug));
    let mut endpoints: Vec<Value> = server["api_spec"]["endpoints"]
        .as_array()
        .map(|eps| {
            eps.iter()
                .map(|e| {
                    let method = e["method"].as_str().unwrap_or("GET");
                    let mut endpoint = json!({
                        "method": method,
                        "path": e["path"],
                        "summary": brief(&e["description"], 120),
                    });
                    if let Some(policy) = &policy {
                        let rule = crate::core::api_access::endpoint_rule(
                            policy,
                            method,
                            e["path"].as_str().unwrap_or(""),
                        );
                        endpoint["access"] = json!(crate::core::api_access::describe_rule(rule));
                    }
                    endpoint
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(policy) = policy else {
        return Some(json!({ "slug": slug, "endpoints": endpoints }));
    };
    for extra in &policy.endpoints {
        let listed = endpoints
            .iter()
            .any(|e| e["method"] == extra.method.as_str() && e["path"] == extra.path.as_str());
        if !listed {
            endpoints.push(json!({
                "method": extra.method,
                "path": extra.path,
                "access": crate::core::api_access::describe_rule(&extra.access),
            }));
        }
    }
    Some(json!({
        "slug": slug,
        "access": crate::core::api_access::describe_rule(&policy.access),
        "strict": "only these endpoints can be called",
        "endpoints": endpoints,
    }))
}

/// Quick APIs, minus the machinery. `variables`, extraction specs and
/// timestamps account for most of the raw payload and none of the decision.
/// Overlay what the caller named onto the definition already stored.
///
/// The HTTP handler behind an update is a full replacement, and the agent has
/// no way to read back a full definition — `qa_list` returns a compact view by
/// design, since it is paid on every turn. Requiring the whole object would be
/// the same defect as an id no tool can produce: declared, and unsatisfiable.
///
/// So the agent names only what changes. Serialising the stored record and
/// overlaying the call's own keys keeps one source of truth for the shape —
/// there is no second list of fields here to fall out of step with the model.
fn merged_definition<T: serde::Serialize, R: serde::de::DeserializeOwned>(
    existing: &T,
    arguments: &Value,
) -> Result<R, String> {
    let mut base = serde_json::to_value(existing).map_err(|error| error.to_string())?;
    let (Some(base_fields), Some(named)) = (base.as_object_mut(), arguments.as_object()) else {
        return Err("definition is not an object".to_string());
    };
    for (field, value) in named {
        // The id addresses the record; it is not part of its definition, and
        // letting one through would rename what the update is pointing at.
        if field.ends_with("_id") && field != "project_id" {
            continue;
        }
        base_fields.insert(field.clone(), value.clone());
    }
    serde_json::from_value(base).map_err(|error| error.to_string())
}

/// What the declarations deliberately leave out.
///
/// The catalogue is re-sent on every turn, so a description that explains an
/// argument shape is paid on every message of every room. The bridge solved
/// this with `tool_manual` and so does this surface: the declaration carries
/// the contract, the manual carries the detail, and only an agent that is
/// about to author something pays for it.
/// Why `room_scope` is refused to a workflow step or a worker.
const ROOM_SCOPE_NOT_HERE: &str = "room_scope is for a room's own agent. A workflow step reaches other projects only through its workflow's scope, which a human sets on the workflow page (Projects accessible); a worker reaches its task's project only.";

/// Both reaches, as an agent needs them (KT-1341).
pub const ROOM_SCOPE_MANUAL: &str = "A room has one primary project: its working directory, where what it creates lands, and, below Accès complet, the only project whose API configs and credentials it may use. When full_access_projects is present, every listed project (id to name) is open for code without a request. Saved grants apply again below Full. A human may also grant the room other projects: read (tasks, rooms, runs, pages), plan (planning only: create and edit tasks there, `project_ids` naming it; its files stay read-only; formerly called write) or code (plan, and you edit that project's checkout like your own: one project, never every project, and never its secrets (`.env*`, keys, `.mcp.json`, MCP configs), its Git config and hooks or its agent settings; an agent edits it where its launch opens it (the room's Access panel lists who does); any other launch is told in its room context what stops it and never works on a copy instead), or every project in read or plan. room_scope() returns the grants, the pending requests, the journal and `requestable`: the names of the registered projects not granted that you may ask for (the prompt never names them). In the journal, a revoked grant with a null `project_id` and a source of `link` or `request` names a project this room no longer reaches. When a call is refused as outside this room's project, ask with room_scope({project, access, reason}): Standard requires human approval. Trusted can grant read and plan automatically, but code still requires human approval. Full can also grant code. Check the reply for `granted_by_trust`. A pending request already has a decision card in the room. Never ask again with a `kronn-question`. Continue with what you can do. A grant never opens another project's credentials to you, never runs its workflows (Accès complet does), and never reaches a workflow step or a worker posting in the room. A code grant also lets you launch task workers on that project's tasks (task_exec_prepare, then task_exec_launch with `base_rev` naming that project's branch; `create_from` has Kronn create that branch when it does not exist, which your sandbox cannot): each runs as that project's worker, with its credentials and effects (its workflows, Quick APIs), and delivers to this room; losing the grant cancels them. A workflow step reaches other projects only through its workflow's scope, which a human sets on the workflow page (Projects accessible); a room at Accès complet reads and writes every project's resources and the general ones, its credentials and effects included (Kronn's own settings and other rooms' discussions stay closed); below it, a room without a project writes general resources only through a « General · write » grant. A human raises a room in its Détails › Accès. Full doctrine: tool_manual({tool: \"workflow-architect\", section: \"Reach\"}).";

/// Version reading, shared word for word with the bridge's manuals (KT-1341).
pub const SKILL_GET_MANUAL: &str = "skill_get({skill_id}) returns the skill whole; a custom skill adds `versions`: version_index, created_at and current, newest first, without bodies. skill_get({skill_id: `custom-x@N`}) returns version N whole. Builtin skills have no versions. `security` is the deterministic scan of what was returned: `report.state` is blocked, flagged, no_signal or unscanned (no_signal is not a guarantee, and no state means safe), `report.findings` give the rule, the place and the depth, never the decoded content (`payload_withheld`: a person reads it on the skill page), and `hash` identifies the version scanned. `custom-x@N` in the skill_ids of a step, a Quick Prompt or a discussion loads that version, frozen; the bare id follows every edit, and saving refuses a version that does not exist. A project's skill and its versions are read only where that project is in reach. Restoring a version is a human action, in the skill's version history. Pinning and shadow runs: tool_manual({tool: \"workflow-architect\", section: \"Versions and shadow runs\"}).";

/// Skill writes, shared word for word with the bridge's manuals.
pub const SKILL_CREATE_MANUAL: &str = "skill_create({name, description, icon, category, content}) saves a custom skill as version 1 and returns it with its id, custom-<slug>. category is Language, Domain or Business; content is the markdown body agents load. It lands in this room's or workflow's project: project_id may name that project only (any project, or none, at Accès complet), and a room without a project creates a global skill at Accès complet, or through a « General · write » grant. allowed_tools pre-approve agent tools, so only a human sets them: a skill an agent creates has none. Bind it in skill_ids as custom-<slug> (follows every edit) or custom-<slug>@1 (frozen).";

pub const SKILL_UPDATE_MANUAL: &str = "skill_update({skill_id, ...}) changes only the fields passed (name, description, icon, category, content, license) and keeps the others, its project and allowed_tools included. Each save that changes the skill adds a version; one that changes nothing adds none. A step, Quick Prompt or discussion pinned to custom-x@N keeps loading version N, while an enabled workflow loading the bare custom-x is disabled until a human enables it again. Writable: a custom skill of this room's or workflow's project; at Accès complet, any custom skill; in a room without a project, the global skills it created through a « General · write » grant; never a builtin skill. To try the new version on real runs, a human picks it in the workflow's Shadow runs settings. Restoring a version and deleting a skill are human actions.";

pub const QP_GET_MANUAL: &str = "qp_get({qp_id}) returns the Quick Prompt whole with its `versions`: version_index, created_at and current, newest first, without bodies; each save adds one, v1 is its creation. qp_get({qp_id, version: N}) returns version N whole: its template, variables and bindings as saved then. A step cannot pin a Quick Prompt version; only a shadow of a step loads another one (its quick_prompt_versions, set by a human). A project's Quick Prompt and its versions are read only where that project is in reach. Deleting a version is a human action. Shadow runs: tool_manual({tool: \"workflow-architect\", section: \"Versions and shadow runs\"}).";

/// What a workflow author must know of shadow runs, refs and pins.
pub const WORKFLOW_VARIANTS_MANUAL: &str = "Mark every step that acts outside Kronn (posts, comments, sends, deploys, pushes, moves a ticket) with external_effect: true: a step shadow never runs it and the step cannot carry shadows. Write {{refs.<name>}} (Exec env KRONN_REF_<NAME>) rather than a pasted id. An export carries every object a step names by its whole id, anywhere in its text; an import rewrites those ids, except a custom skill id written in a script. `custom-x@N` in skill_ids pins a skill version. Step shadows are human-only: workflow_get shows each step's shadows, no agent tool sets them and a save keeps the stored ones; a shadow re-runs only its step beside the main execution, on the same input, with another agent, model, prompt or skills (or none, to measure determinism), and never runs a Gate or a step marked external_effect, nor fails or delays the main step; a step's optional shadow_merge (human-only too) waits for the shadows it selects, condenses them with the main output and verifies every point, and its result becomes the step's output; point the user to the step editor's Shadows section, and to the Resources panel of an Artifact the workflow feeds to promote a version. Details: tool_manual({tool: \"workflow-architect\", section: \"Versions and shadow runs\"}).";

pub const MODEL_LIST_MANUAL: &str = "One row per source and model. No model is run to build it. types: chat, agentic (calls tools), vision, decision, image, video, or unknown; types_assumed means the source lists names only. cost: free, paid or unknown (a subscription, or a silent source). state: answered (a past reply, dated), untried, or blocked with a reason. roles: what the owner chose the model for. type: image or video adds media to each row: durations_secs, resolutions, aspect_ratios, generate_audio, transparent_background, seed (true: a seed can be chosen), negative_prompt (true: a text to avoid works), seamless (true: a texture that repeats without a seam), source_images (the reference_mode values media_generate takes; [] means text only), max_input_references, and observed_cost (average really billed here, per image or per second, with its samples; absent means never billed, not free). A field left out is one the source does not give; limits_known: false means nothing is known, not that nothing works. usable: true means media_generate takes this row's model: every ComfyUI file with a known workflow, and the billed models a person allowed in Settings. As a filter, usable: true keeps those for type image, video or file, and the answered rows elsewhere. Filters add up; left_out_unknown counts the rows dropped because their source does not say. total above shown: filter, raise limit (200 at most) or read the next page with offset. refresh: true first reads the lists older than ten minutes again, for up to a minute (refresh_incomplete: some were not read in time). For a review, pass the target and model of an http: or agent:ollama row to review_request.";

pub const REVIEW_REQUEST_MANUAL: &str = "Start: review_request({head: \"<commit or branch>\", base: \"main\", angle: \"security\", reviewers: [{target: \"http:<id>\", model: \"<id>\", fallbacks: [{target: \"agent:ollama\", model: \"<id>\"}]}]}). Copy target and model from an http: or agent:ollama row of model_list; a CLI agent is refused. Five reviewers at most, three fallbacks each. Without base, the last commit of head is read; with it, what head adds since the two parted. Then read with review_request({review_id}) while status is running; wait_secs waits for the answer. Secrets are masked, left_out and diff_only name what a reviewer did not see whole. The content goes to the providers you name and may be billed. A finding is an opinion: check it in the code.";

/// What the declaration of `media_generate` leaves out: every local model would
/// otherwise carry it on every turn.
pub const MEDIA_GENERATE_MANUAL: &str = "Several at once: prompts, a list, in place of prompt gives one result per text with the same options. The answer holds one batch_id, and items in the order of your texts with their job_id and seed; with a seed, the texts take that one, then the next numbers. media_job_status takes the batch id and gives the exact count. Once all settled, contact_sheet_file_id is one picture that shows them all with their numbers, textures repeated 2 x 2: look at it first. wake_when_ready wakes you once for the whole batch. If the source breaks on the way, the rest is not sent (not_sent). Never ask for the whole list again: resume_batch redoes only what is missing, same texts and seeds, in a later request, when the user wants it. To redo one result, ask for its text alone, with another seed or with the same one and a changed word. One request may start a limited number of generations: a longer list is refused whole, with the number left. When its source is down, a generation moves to the fallback the user configured, only if that one accepts every option asked for; moved_from says where it was asked first. Otherwise it fails, and paid_offer means Kronn is asking the user whether to pay another source: only they can answer, so tell them and do not generate elsewhere yourself. Without model, the configured slot decides; a modality with no slot and no model is refused. model names another one whose model_list row says usable: true; one that may not run is refused with those that may, never replaced, and the settings tuned for the slot stay with its own model. connection_id is only needed when several connections serve the modality. A video can start from a picture of this room: generate it first, then pass its context file id in reference_asset_ids, when capabilities.frame_positions of agent_list({detail: true}) lists first_frame or last_frame. reference_mode first_frame or last_frame pins ONE exact picture in a video; reference uses one or more sources, up to the effective max_input_references, and must be named for several. max_input_references only governs reference mode, and null there means unknown, never no. reference_support.blocker names what Kronn or ComfyUI lacks, not a limit of the model. To continue an earlier clip, ask the human to keep its LAST IMAGE from the Assets carousel, then use first_frame. transparent_background: true asks for a PNG image with no background; a model whose catalogue does not announce it is refused before billing; without a readable catalogue the provider decides. seed: a whole number; the same seed, prompt, model and settings give the same picture on ComfyUI, and close to it elsewhere. A source that takes no seed refuses it before billing. media_job_status gives the recipe really used, seed included, even when you chose none. A seed with another prompt can change the whole picture: to change one detail, also pass the picture in reference_asset_ids. negative_prompt: what the result must avoid, for a model whose negative_prompt is true in model_list; it replaces the default text of the workflow, and an empty string avoids nothing. seamless: true makes a texture whose edges continue into each other, on both axes, for a model whose seamless is true in model_list; another one is refused with the models that can. Describe a flat surface that fills the frame, and look at the picture shifted by half before using it: a number on its edges can look good on a visible seam. Billed: video per second, image per picture. Poll media_job_status only when you need the asset inside this very answer; wake_when_ready tells you when it settles, success or failure: use it when the result drives your next step. Without it the asset still arrives, but you are not told. Saved workflows: model: \"workflow:<id>\" runs a ComfyUI workflow the user saved (3D, sound, their own models), with inputs and outputs of its own and no modality; media_workflow_get lists them. Ids: a source picture is named by its context_file_id, the file of the discussion; asset_export takes library.id, the file of the library. Method, from the need to the file in the project: tool_manual media-architect.";

/// Shared by the two tools of saved ComfyUI workflows (KT-2729).
pub const MEDIA_WORKFLOW_MANUAL: &str = "A saved workflow is the user's own ComfyUI graph with the inputs and outputs it declares. state: ready runs; draft waits for a first approval; address_changed waits for a new one, as the ComfyUI it was approved for is no longer the one used. has_draft: a change waits, and the approved version still runs. Run: media_generate({model: \"workflow:<id>\", inputs: {<name>: <value>}, outputs: [<name>]}). modality is not needed. inputs: text, integer, number, boolean, choice, seed, or image (the id of a picture of this discussion). An input with a default may be left out; a seed left out is drawn and written in the recipe. outputs left out: those marked default; name one only when the user wants it, as another may take far longer. prompt, seed and reference_asset_ids also work when a single input can take them. Every other option belongs to Kronn's own workflows and is refused. media_job_status lists every file in outputs, in the declared order, with its context_file_id. Save: read the graph first with media_workflow_get({graph}) or ({prompt_id}), correct the inputs and outputs it proposes, then media_workflow_save({name, description, prompt_id, inputs, outputs}). At an endpoint nobody approved yet, Kronn reads nothing: save the graph itself with its inputs and outputs, prompt_id is refused. description says what it makes and when to use it. graph is ComfyUI's API format (Export (API)), not the editor's; full: true reads it back. An input: {name, kind, default?, min?, max?, choices?, targets: [{node, field, offset?, min?, max?}]}: one input may feed several nodes; offset keeps the gap between seeds; min and max of a target bring a number back within one node's own limits. field is the key as the graph writes it, dots included (sign_mode.fill). An output: {name, node, kind: image|video|file, default}. needs says what no check sees: a module, a memory size, a machine. endpoint: only when it runs on another ComfyUI than the one in Settings. A draft runs nothing: tell the user to read and approve it in Settings › Agents and models, ComfyUI card. missing names the nodes and files the server lacks; an empty list does not prove the workflow works.";

pub const AGENT_RUN_MANUAL: &str = "Ask: agent_run({target: \"agent:ollama\", model: \"<id>\", prompt: \"...\"}) with a target and model of model_list; no model means the one its owner chose. The agent answers in its own discussion of this project, never above your access level, and does not see this discussion: put what it needs in the prompt. The call waits up to 90 s (wait_secs), then follow with agent_run({run_id}); add prompt to ask more once it answered. state: queued, running, review, blocked, succeeded or stopped; outcome tells a failure from a cancellation; next_call is ready to send, or null when nothing more runs. cost is what the catalogue says before the run; cost_usd and tokens come with the answer when the provider gives them. idempotency_key makes a repeated call safe. Work on code: agent_run({mode: \"code\", target, model?, task_reference: \"KT-1\", base_rev?, validations?}) launches a worker on a ready task with the checks of task_exec_launch, then review it as usual. base_rev is the branch that receives the work: one no checkout holds, never the branch its owner works on; leave it out when the room declares one. An asked agent and a worker cannot start others. Five questions at once per discussion.";

fn tool_manual(name: Option<&str>, section: Option<&str>) -> Value {
    const MANUALS: &[(&str, &str)] = &[
        ("room_scope", ROOM_SCOPE_MANUAL),
        ("model_list", MODEL_LIST_MANUAL),
        ("review_request", REVIEW_REQUEST_MANUAL),
        ("agent_run", AGENT_RUN_MANUAL),
        ("media_generate", MEDIA_GENERATE_MANUAL),
        ("media_workflow_get", MEDIA_WORKFLOW_MANUAL),
        ("media_workflow_save", MEDIA_WORKFLOW_MANUAL),
        ("git_commit", "Use only if declared for this turn. In a Full access room, commit explicitly named files in one repository per call. Use git_status to select its root. A task worker commits only in its managed worktree. Standard and Trusted rooms can never commit via this tool, even with a code grant. Report what remains uncommitted. A human can commit it or choose Full access for a new turn. Never create a ticket or launch a worker to bypass the restriction."),
        ("page_create", page_tools::CREATE_MANUAL),
        ("page_update_html", page_tools::UPDATE_MANUAL),
        ("skill_get", SKILL_GET_MANUAL),
        ("skill_create", SKILL_CREATE_MANUAL),
        ("skill_update", SKILL_UPDATE_MANUAL),
        ("qp_get", QP_GET_MANUAL),
        (
            "workflow_create_draft",
            "Before composing, read `authoring_doctrine` (workflow_step_schema, same text as the guide's Authoring doctrine section): it says which step type to prefer, e.g. HTTP to a service with a plugin through ApiCall, Exec for logic only, one script never copied, state through step outputs. \
             Then the workflow guide: tool_manual({tool: \"workflow-architect\"}), and the sections you need. \
             Read workflow_step_schema for the canonical step contracts; step_type narrows the result. \
             Shared templating, data pipeline and doctrine contracts are available by section. \
             Read workflow_get on an accessible example. Send name, trigger (e.g. {type: Manual}) \
             and 1–20 steps; each has name and step_type:{type: ...}. Optional authoring fields: \
             actions, safety, workspace_config, guards, artifacts, on_failure (0–20 steps), \
             exec_allowlist, concurrency_limit, variables ({name,label,placeholder,required}), \
             refs ({name: {kind, id}}). \
             Exec binaries must be allowlisted. The workflow is always disabled for human review; \
             no native tool here enables, triggers or deletes it. Cron/Tracker drafts default \
             concurrency_limit to 1. Omitted project_id inherits the room; null means general; \
             other projects are refused. Unlisted top-level fields are ignored.",
        ),
        (
            "workflow_update",
            "Read workflow_get first, and `authoring_doctrine` (workflow_step_schema) before changing steps. Pass workflow_id and only changed authoring fields from \
             workflow_create_draft. Omitted fields survive; supplied arrays replace the whole \
             array, so include all intended steps when editing steps. The project never moves \
             and enabled cannot be set. Only disabled workflows can be updated; disable an \
             enabled workflow in the Workflows UI first, or author a new disabled draft. \
             No workflow runs from this call.",
        ),
        (
            "qp_create_draft",
            "Save a prompt_template with {{name}} placeholders. Declare each variable as \
             {\"name\":\"topic\",\"label\":\"Topic\",\"placeholder\":\"Release notes\",\"required\":true}. \
             Both label and placeholder are required. Allowed fields: name, description, icon, \
             prompt_template, variables, project_id. Other fields are ignored. A draft does not run; \
             it uses Kronn's creation defaults (Claude Code, default tier, no persona or rules). \
             The human can configure its model and bindings in the automation library. \
             project_id defaults to this discussion's project; an explicit null creates a general \
             prompt. Another project's id is refused. qp_id and vars follow the MCP Quick Prompt contract.",
        ),
        (
            "qp_update",
            "Pass qp_id from qp_list and only the fields that change: name, description, icon, \
             prompt_template, variables. Omitted fields keep their stored values; \
             variables replaces the whole list. Use the variable shape in qp_create_draft. \
             The project scope stays unchanged, including if project_id is supplied. \
             The saved agent, connection, tier, settings, skills, profiles and directives are \
             preserved. Fields outside the allowed list are ignored.",
        ),
        (
            "qp_run",
            "Pass qp_id from qp_list and vars mapping the required variable names to values. \
             This launches exactly one new discussion with the saved agent, connection, tier, \
             settings, skills, profiles and directives. Model or project overrides are ignored. \
             A general prompt inherits the source discussion's project. The result includes \
             disc_id and next_check; within a project, wait for that interval then call \
             disc_read({discussion_id: disc_id}). Without a project the result is available \
             in the new discussion's UI; cross-discussion reading is not available. \
             An optional title names the new discussion. Batch launch and deletion are not available.",
        ),
        (
            "qa_create_draft",
            "A Quick API is a saved, replayable call through a configured plugin.              Kronn injects the credential server-side at run time — never put a key,              a token or an Authorization header in the definition.\n\n             Discovery order: `mcp_list` gives `api_plugin_slug` and `api_config_id`;              `api_endpoints` gives the exact `api_endpoint_path` for that plugin. Both              must come from those calls; a guessed path is a 404 at run time, not a              validation error here.\n\n             Variables are `{{name}}` placeholders anywhere in the path, query, headers              or body. Declare each one as `{\"name\": \"service_id\", \"label\":              \"Service\", \"placeholder\": \"abc123\", \"required\": true}`; `label`              and `placeholder` are what a human sees in the launcher, so write them for              a human. A variable used but not declared fails the launch.\n\n             `project_id` scopes it to that project's rooms. Omitted, it takes this room's              project; only a room without a project saves a general one, seen by every room. A draft is saved disabled-safe — it runs only when              someone calls `qa_run` with it.",
        ),
        (
            "qe_create_draft",
            "A Quick Exec is one saved command. There is NO shell: `command` is the              binary alone and every argument is its own element of `args`. A pipe, a              redirection, a `&&`, a glob or a `$VAR` written inside a string reaches the              binary as literal text — it is not interpreted, and that is the point.\n\n             So `aws logs tail /my/group --since 1h` is              `command: \"aws\"`, `args: [\"logs\", \"tail\", \"/my/group\",              \"--since\", \"1h\"]`. Never `command: \"aws logs tail ...\"`.\n\n             `{{var}}` is substituted inside an element before execution, so              `args: [\"logs\", \"tail\", \"{{group}}\"]` with a declared `group`              variable is the way to parameterise it. Substitution happens per element,              which is what stops a value containing a space from becoming two arguments.\n\n             `output_format` decides what a caller gets back: `json` parsed as-is, `csv`              as an array of objects, `lines` as an array, `text` as a string. Pick the              one the command actually produces — a mismatch is returned as an error, not              silently coerced.\n\n             `timeout_secs` is a ceiling, not a hint: the process is killed at it. The              working directory is the project's, and a Quick Exec scoped to a project              cannot be started from a room belonging to another one.\n\n             A command Kronn does not model itself (`fastly`, `aws`...) that receives a              `{{var}}` is saved anyway, INACTIVE: the result carries a `kronn_notice`, the room              gets an Activer card, and it runs only once a human activates it. Carry on              (Artifact, workflow) and tell the user it waits; you cannot activate it, and the              user does not need to rewrite it.",
        ),
        (
            "qe_run",
            "Runs the saved argv now and returns its output, parsed per the Quick Exec's              `output_format`. The room must belong to the same project as the Quick Exec,              or to none — the refusal names which.\n\n             This blocks until the command finishes or its timeout kills it. For anything              slow, `agent_job_start` takes the same id, survives the end of your turn and              wakes the room once with the result — which is cheaper than holding a turn              open and is the only option if the command outlives the request.",
        ),
        (
            "qa_update",
            "Name only what changes. Kronn reads the stored definition and overlays your \
             fields onto it, so an omitted field keeps its current value rather than being \
             cleared — `qa_list` returns a compact view and could never have handed you the \
             whole object to send back.\n\n\
             A field you DO send replaces its value outright: sending `variables` replaces \
             the whole list, it does not append to it.\n\n\
             The id keeps its run history, so an edit that changes what the call does makes \
             the older runs misleading rather than wrong. When the intent changes, a new \
             draft is more honest than an update.",
        ),
        (
            "qe_update",
            "Name only what changes; Kronn overlays your fields onto the stored definition \
             and keeps the rest. A field you do send replaces its value outright — sending \
             `args` replaces the whole argv, it does not append to it.\n\n\
             The argv rules are the same as for `qe_create_draft`: no shell, one element \
             per argument.",
        ),
        (
            "task_exec_prepare",
            "Preflight only: nothing is created. Pass the task, the typed `worker` copied from \
             agent_list, `worker_scope_intent` (`generic`, or `scoped` with a `worker_scope`), and \
             optionally the `validations` you will launch with. Only `launchable: true` permits a \
             matching task_exec_launch. The answer is the verdict (`launchable`, `reasons`, \
             `warnings`, `default_max_review_rounds`, `active_execution`) and a task header \
             (`reference`, `title`, `status`, each DoD `id`, `sentence`, `completed`); the \
             description and history are in `task_get`.\n\n\
             **Integration target** — pass the `base_rev` you will launch with, or leave it out \
             to check the room's declared integration branch (its campaign target). A branch \
             checked out in the owner's working checkout, or in a worktree Kronn does not own, \
             makes the answer `launchable: false` with reason \
             `integration_target_owner_checkout` or `integration_target_foreign_worktree`: \
             integration writes into the checkout that holds the branch. With no `base_rev` \
             and no declared branch the answer carries an `integration_target_undeclared` \
             warning, and task_exec_launch refuses: it never defaults to `main`. A `base_rev` \
             that does not exist yet can be created by Kronn: pass `create_from` (an existing \
             local branch, usually `main`) to prepare and launch. For another project, the room \
             needs a code grant or Full access. Use a plain name (letters, digits, `._-/`, no `refs/` \
             prefix) no other ref holds; the preflight warns \
             `integration_target_created_at_launch`, the launch creates it without checking it \
             out and tells the room.\n\n\
             **Review rounds** — `max_review_rounds` (prepare and launch) is the number of \
             `request_changes` rounds before the execution escalates: an integer from 1 to 1000 \
             or `\"unlimited\"` (no cap; a looping review burns tokens until a stall or a \
             campaign `token_budget` stops it). Omitted, it takes Settings > Workers (default 5), which \
             prepare reports as `default_max_review_rounds`. Anything else, and any argument \
             the tool does not declare, is refused.\n\n\
             **Review gate** — A decision card that gates a review is posted in the principal's \
             room and carries `task_ref`, the task reference (for example `KT-123`): while that \
             card is pending, a restart does not propose the review again.\n\n\
             **Worker fallback** — `quota_fallback_agents` (launch) governs QUOTA refusals \
             only. A rate limit, an outage or an authentication failure follows the agent's \
             own fallback chain (Settings > Agents), even when the launch named no \
             `quota_fallback_agents`. Neither moves a `generic` worker to an HTTP model \
             (LiteLLM, NVIDIA, Ollama), even one named in `quota_fallback_agents` or allowed \
             by the campaign: it has no shell to build, run the tests or commit. With nothing \
             left the worker is not moved: a quota refusal is escalated, any other stop \
             interrupts it, and the rooms say so. Only a `scoped` worker continues on an \
             HTTP model.\n\n\
             **Validations** — `[{command, quick_exec_id?, timeout_secs?}]` are YOUR mechanical \
             gates: Kronn runs them on the candidate at integration, after review, and never \
             reads them from the worker's manifest. They are NOT run by a shell. Each `command` \
             is split on whitespace into ONE binary and its literal arguments, then run like a \
             Quick Exec:\n\
             • the binary is a bare allowlisted name — `cargo`, `make`, `node`, `pnpm`, `npm`, \
             `tsc`, `eslint`, `vitest`, `python3`, `git`, `gh`, `rtk`, and probes such as \
             `echo`/`true` (a refusal lists the exact current set). Never a path, `sh`, `bash`, \
             `env`, `xargs`; `cd` and `npx` are not on it;\n\
             • no shell syntax: `&&`, `||`, `|`, `;`, `&`, redirections (`>`, `2>&1`), `$(…)`, \
             backticks and a leading `VAR=value` are refused — they would reach the binary as \
             literal text. There is no quoting or globbing either;\n\
             • the working directory is ALWAYS the root of the execution's worktree. Aim at a \
             subdirectory with the tool's own option: `pnpm --dir frontend exec tsc -b \
             --pretty false`, `cargo test --manifest-path backend/Cargo.toml --target-dir <dir>` \
             (there is no `CARGO_TARGET_DIR=` prefix; `--target-dir` is its form);\n\
             • `timeout_secs` defaults to 600; its cap is 1800 unless the owner raised it.\n\n\
             **Default gates** — the CI lint gate is EXACTLY `cargo fmt --check` and `cargo \
             clippy --all-targets -- -D warnings` (never `--lib` or `--lib --tests`, which skip \
             `tests/`); the worker must report each exit code in its delivery. From the worktree \
             root propose `cargo fmt --manifest-path backend/Cargo.toml --all -- \
             --check`, `cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D \
             warnings` and targeted lib tests (`cargo test --lib --manifest-path \
             backend/Cargo.toml <filter>`). The FULL suite (bare `cargo test`, `cargo nextest \
             run`, `make test-backend`: ~20 min locally against 3.3 min for `--lib`) belongs to \
             the PR's CI, not to a local integration validation: a gate that replays it is \
             still accepted, but the preflight adds a non-blocking `full_suite_ci_owned` entry \
             to `warnings`.\n\n\
             A command that breaks this contract makes the preflight answer `launchable: false` \
             with reason `invalid_validations` and the form that runs, and makes \
             task_exec_launch refuse it the same way — it is never accepted to fail at \
             integration. To correct the gates of an execution that already exists, without \
             relaunching it, call `task_exec_reassign` with `validations`.",
        ),
        (
            "task_exec_launch",
            "Launch exactly what task_exec_prepare accepted: same task, worker, scope intent and \
             scope. Repeat `base_rev` and `create_from` if supplied. Creating a branch in another \
             project requires a code grant or Full access. Use one stable `idempotency_key` \
             reused on retry and the same \
             `validations`. The validation contract — one allowlisted binary and literal \
             arguments, no shell, run from the worktree root — is in \
             tool_manual({tool: \"task_exec_prepare\"}); a command that breaks it is refused \
             here, before anything is created.",
        ),
        (
            "task_exec_reassign",
            "Principal-only, and ONE change per call: pass a `worker`, `validations` or \
             `extend_review_rounds`, never several and never none. Room, worktree, attempts \
             and evidence are kept either way.\n\n\
             **`extend_review_rounds`** raises the execution's review-round limit: the number of \
             rounds to ADD (1 to 1000), or `\"unlimited\"` for no cap (tokens keep burning on a \
             review that never converges; a campaign `token_budget` still stops it). Use it when \
             `task_exec_status` shows the rounds at their limit and the findings are real bugs \
             to fix, instead of an escalation then a reassignment. A `reason` is required and \
             journaled. On an execution the limit already escalated, the stored findings are \
             posted to its worker and it is re-offered to the SAME worker, unless the \
             campaign's `token_budget` is spent (`stop_reason: token_budget_exhausted`, nothing \
             is scheduled).\n\n\
             **`worker`** reassigns a blocked, interrupted or awaiting-review execution (a \
             pending delivery is rejected and stays in the attempt history). Pass the flat typed \
             MessageTarget copied from `agent_list`, never the internal \
             `{target, model, profile_id}` envelope.\n\n\
             **`validations`** replaces the gates of an existing, non-terminal execution without \
             relaunching it. Pass the COMPLETE new set — it replaces the old one, it is not \
             merged; `[]` removes every gate — and a `reason`. The set is held to the launch \
             rules (tool_manual({tool: \"task_exec_prepare\"})): a command that could never run \
             is refused. The swap is journaled on the execution with the actor, the reason and \
             the previous set, and the answer returns `previous`, `validations` and `changed` \
             (false when the set was already the current one). Earlier validation results are \
             kept as evidence; what integration requires is a pass of each CURRENT gate on the \
             exact candidate, so a corrected command is simply run at the next integration. \
             Refused while the execution is Integrating, Validating or Applying (the running \
             integration started with the old set — retry when it settles), once it is Done, \
             Failed or Cancelled, and for an execution of a campaign, whose gates are the \
             campaign's shared policy.",
        ),
    ];

    match name.map(str::trim).filter(|name| !name.is_empty()) {
        None => json!({
            "available": MANUALS.iter().map(|(name, _)| *name).chain(["signals"]).chain(GUIDES).collect::<Vec<_>>(),
            "hint": "Pass `tool` to read one. signals lists structured proposal contracts; workflow-architect is the guide to build workflows and Artifacts, media-architect the one to make pictures, sounds, videos and 3D, both read by `section`; other entries document the named tool.",
        }),
        Some(name) if GUIDES.contains(&name) => crate::core::skill_guide::guide(name, section)
            .unwrap_or_else(|| json!({"error": format!("the guide `{name}` is unavailable")})),
        Some("signals") => {
            json!({"tool": "signals", "catalogue": crate::api::signal_catalog::catalogue()})
        }
        Some(wanted) => match MANUALS.iter().find(|(name, _)| *name == wanted) {
            Some((name, manual)) => {
                let manual = if matches!(*name, "workflow_create_draft" | "workflow_update") {
                    format!("{manual}\n\n{WORKFLOW_VARIANTS_MANUAL}")
                } else {
                    (*manual).to_owned()
                };
                json!({ "tool": name, "manual": manual })
            }
            None => json!({
                "error": format!("no manual for `{wanted}`"),
                "available": MANUALS.iter().map(|(name, _)| *name).chain(["signals"]).chain(GUIDES).collect::<Vec<_>>(),
            }),
        },
    }
}

fn quick_api_is_in_scope(
    quick_api: &crate::models::QuickApi,
    project_id: Option<&str>,
    full: bool,
) -> bool {
    if full {
        return true;
    }
    match project_id {
        Some(project_id) => quick_api
            .project_id
            .as_deref()
            .is_none_or(|id| id == project_id),
        None => quick_api.project_id.is_none(),
    }
}

/// `full`: the room is at Accès complet (KT-2286), every project is its own.
pub(crate) fn project_is_in_scope(
    target: Option<&str>,
    project_id: Option<&str>,
    full: bool,
) -> bool {
    full || target.is_none() || target == project_id
}

fn quick_prompt_write_request(
    existing: Option<&crate::models::QuickPrompt>,
    arguments: &Value,
    project_id: Option<&str>,
    full: bool,
) -> Result<crate::models::CreateQuickPromptRequest, String> {
    let Some(fields) = arguments.as_object() else {
        return Err("invalid Quick Prompt: definition is not an object".into());
    };
    // These tools may edit a template, never choose its model or bindings.
    // Schemas alone do not constrain arguments actually sent by a provider.
    let allowed = [
        "name",
        "description",
        "icon",
        "prompt_template",
        "variables",
        "project_id",
    ];
    let mut filtered = Value::Object(
        fields
            .iter()
            .filter(|(key, _)| {
                allowed.contains(&key.as_str())
                    && !(existing.is_some() && key.as_str() == "project_id")
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    if existing.is_none() && !fields.contains_key("project_id") {
        filtered["project_id"] = json!(project_id);
    }
    let request: crate::models::CreateQuickPromptRequest = match existing {
        Some(saved) => merged_definition(saved, &filtered)?,
        None => serde_json::from_value(filtered)
            .map_err(|error| format!("invalid Quick Prompt: {error}"))?,
    };
    if !project_is_in_scope(request.project_id.as_deref(), project_id, full) {
        return Err("Quick Prompt project is outside this discussion's scope".into());
    }
    Ok(request)
}

fn compact_quick_prompts(
    items: &[crate::models::QuickPrompt],
    project_id: Option<&str>,
    full: bool,
) -> Value {
    json!({"quick_prompts": items.iter()
        .filter(|qp| project_is_in_scope(qp.project_id.as_deref(), project_id, full))
        .map(|qp| json!({
            "id": qp.id,
            "name": qp.name,
            "does": brief(&json!(qp.description), 140),
            "agent": qp.agent,
            "required_variables": qp.variables.iter().filter(|variable| variable.required)
                .map(|variable| &variable.name).collect::<Vec<_>>(),
        })).collect::<Vec<_>>()})
}

/// The Quick Execs this discussion could actually start, compacted.
///
/// Filtered on the project rule `start_background_job` enforces: an id shown
/// here and refused there would be worse than not listing it. A stale line (a
/// command the save rules now refuse) is the exception: listed with a `stale`
/// marker, since `qe_update` is how it gets fixed (KT-2212 round 14). The command is
/// carried because a Quick Exec is often saved without a description, and its
/// name alone does not say what running it would do.
fn compact_quick_execs(
    items: &[crate::models::QuickExec],
    project_id: Option<&str>,
    full: bool,
) -> Value {
    let list: Vec<Value> = items
        .iter()
        .filter(|quick| {
            full || match project_id {
                Some(project_id) => quick
                    .project_id
                    .as_deref()
                    .is_none_or(|id| id == project_id),
                None => quick.project_id.is_none(),
            }
        })
        .map(|quick| {
            let mut listed = json!({
                "id": quick.id,
                "name": quick.name,
                "does": brief(&json!(quick.description), 140),
                "command": brief(&json!(quick.command), 120),
                "required_variables": quick
                    .variables
                    .iter()
                    .filter(|variable| variable.required)
                    .map(|variable| variable.name.clone())
                    .collect::<Vec<_>>(),
            });
            // KT-2212 round 14 (N1): a stored command the save rules now
            // refuse never runs (`agent_jobs::quick_exec_job_refusal`), yet it
            // is listed, marked, so an agent can fix it with `qe_update`.
            if let Some(refusal) = crate::api::quick_execs::stale_quick_exec_refusal(quick) {
                listed["stale"] = json!(format!(
                    "Cannot run until edited (qe_update): {}",
                    brief(&json!(refusal), 240)
                ));
            }
            listed
        })
        .collect();
    json!({ "quick_execs": list })
}

fn compact_quick_apis(items: &Value, project_id: Option<&str>, full: bool) -> Value {
    let list: Vec<Value> = items
        .as_array()
        .map(|qs| {
            qs.iter()
                .filter(|q| {
                    full || match project_id {
                        Some(project_id) => {
                            q["project_id"].is_null() || q["project_id"] == project_id
                        }
                        None => q["project_id"].is_null(),
                    }
                })
                .map(|q| {
                    json!({
                        "id": q["id"],
                        "name": q["name"],
                        "does": brief(&q["description"], 140),
                        "required_variables": q["variables"]
                            .as_array()
                            .map(|vs| vs.iter()
                                .filter(|v| v["required"].as_bool().unwrap_or(false))
                                .filter_map(|v| v["name"].as_str().map(str::to_string))
                                .collect::<Vec<_>>())
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "quick_apis": list })
}

/// The broker request an `api_call` stands for, from what the model wrote.
/// Who is asking (discussion, project, configuration, run, actor) is Kronn's to
/// fill in, never the model's, so those fields are left for the caller.
fn api_call_request(
    arguments: &Value,
) -> Result<crate::api::agent_api::AgentApiCallRequest, String> {
    let (Some(slug), Some(path)) = (
        arguments["api_plugin_slug"].as_str(),
        arguments["endpoint_path"].as_str(),
    ) else {
        return Err("missing required fields `api_plugin_slug` and/or `endpoint_path`".into());
    };
    Ok(crate::api::agent_api::AgentApiCallRequest {
        disc_id: None,
        project_id: None,
        api_plugin_slug: Some(slug.to_string()),
        api_config_id: None,
        quick_api_id: None,
        endpoint_path: path.to_string(),
        method: arguments["method"].as_str().map(str::to_string),
        path_params: None,
        query: arguments["query"].as_object().map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), as_plain_string(v)))
                .collect()
        }),
        body: arguments.get("body").cloned(),
        headers: None,
        extract: api_call_extract(arguments)?,
        workflow_run_id: None,
        agent: None,
        caller: None,
    })
}

/// The `extract` a model attached to an `api_call`, in the shape the broker
/// already takes from workflows (`ExtractSpec`). A bare JSONPath string is
/// accepted as its `path`: local models write that as often as the object, and
/// refusing it costs a turn to teach a spelling.
pub fn api_call_extract(arguments: &Value) -> Result<Option<crate::models::ExtractSpec>, String> {
    let path_error =
        "`extract` needs a JSONPath in `path`, e.g. {\"path\": \"$.data[*]['name','id']\"}";
    let spec = match arguments.get("extract") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(path)) => crate::models::ExtractSpec {
            path: path.clone(),
            fallback: None,
            fail_on_empty: true,
        },
        Some(object @ Value::Object(_)) => serde_json::from_value(object.clone())
            .map_err(|error| format!("invalid `extract`: {error}. {path_error}"))?,
        Some(_) => return Err(format!("invalid `extract`: {path_error}")),
    };
    if spec.path.trim().is_empty() {
        return Err(format!("empty `extract`: {path_error}"));
    }
    Ok(Some(spec))
}

/// Collapse a handler's `ApiResponse` into the payload the model sees.
/// [`unwrap_api`] for a write that may leave something to a human: the
/// response's notice reaches the agent as `kronn_notice` (KT-1017).
pub(super) fn unwrap_api_noticed<T: serde::Serialize>(
    call: &ToolCall,
    response: crate::models::ApiResponse<T>,
) -> ToolOutcome {
    let notice = response.notice.clone();
    let readiness = response.readiness.clone();
    let data = response.data.map(|data| {
        let mut value = serde_json::to_value(data).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            if let Some(notice) = notice {
                object.insert("kronn_notice".into(), serde_json::Value::String(notice));
            }
            // The verdict an agent reads before saying a workflow is ready.
            if let Some(readiness) = readiness {
                object.insert(
                    "kronn_readiness".into(),
                    serde_json::to_value(readiness).unwrap_or_default(),
                );
            }
        }
        value
    });
    unwrap_api(call, response.success, data, response.error)
}

/// The last `limit` messages of a room, each cut to what a model can use, and
/// how many there are. Tool traces are Kronn's own log: they are left out.
fn message_tail(
    messages: Vec<crate::models::DiscussionMessage>,
    limit: usize,
) -> (usize, Vec<Value>) {
    let messages: Vec<_> = messages
        .into_iter()
        .filter(|message| !is_tool_trace(message))
        .collect();
    let total = messages.len();
    let tail = messages
        .into_iter()
        .skip(total.saturating_sub(limit))
        .map(message_view)
        .collect();
    (total, tail)
}

fn is_tool_trace(message: &crate::models::DiscussionMessage) -> bool {
    let mut lines = message
        .content
        .lines()
        .filter(|line| !line.trim().is_empty());
    matches!(message.role, crate::models::MessageRole::System)
        && lines.clone().next().is_some()
        && lines.all(|line| {
            line.starts_with("[kronn-internal: ") || line.starts_with("[agent-native: ")
        })
}

/// Who wrote a message, when, and what it answers. A field Kronn did not record
/// is absent, never guessed.
fn message_view(message: crate::models::DiscussionMessage) -> Value {
    let mut view = json!({
        "message_id": message.id,
        "role": format!("{:?}", message.role),
        "agent_type": message.agent_type.map(|agent| format!("{agent:?}")),
        "timestamp": message.timestamp,
        "content": message.content.chars().take(4_000).collect::<String>(),
    });
    let known = [
        ("author", message.author_pseudo.map(Value::from)),
        // Two CLIs of the same kind differ only by this number.
        ("cli", message.author_cli_ordinal.map(Value::from)),
        ("model", message.model.map(Value::from)),
        (
            "to",
            message
                .target_agent
                .map(|agent| json!(format!("{agent:?}"))),
        ),
        (
            "reply_to_message_id",
            message.reply_to_message_id.map(Value::from),
        ),
    ];
    for (field, value) in known {
        if let Some(value) = value {
            view[field] = value;
        }
    }
    view
}

/// Most bytes of an `api_call` result a model is handed (KT-1600). A provider
/// answers with whatever it likes — a full analytics report, a page of
/// records — and a local model's context is the scarce resource: one unbounded
/// result pushes the conversation out of the window and the turn fails or
/// loses its instructions.
pub const API_CALL_RESULT_MAX_BYTES: usize = 16 * 1024;

/// Bound an `api_call` outcome to `max_bytes` of serialised `data`.
///
/// Over the cap, `data` becomes the leading excerpt of its own JSON text and
/// the result says so — `truncated`, the sizes, and a marker that tells the
/// model to narrow the request (`extract`, a smaller range, pagination)
/// instead of treating the excerpt as the whole answer. A result within the
/// cap, and a failed call, pass through untouched.
fn cap_api_call_outcome(mut outcome: ToolOutcome, max_bytes: usize) -> ToolOutcome {
    if !outcome.ok {
        return outcome;
    }
    let Some(object) = outcome.content.as_object_mut() else {
        return outcome;
    };
    let Some(data) = object.get("data").filter(|data| !data.is_null()) else {
        return outcome;
    };
    let rendered = data.to_string();
    if rendered.len() <= max_bytes {
        return outcome;
    }
    let mut cut = max_bytes;
    while !rendered.is_char_boundary(cut) {
        cut -= 1;
    }
    let total = rendered.len();
    let excerpt = rendered[..cut].to_string();
    object.insert("data".into(), Value::String(excerpt));
    object.insert("truncated".into(), Value::Bool(true));
    object.insert("data_bytes_total".into(), json!(total));
    object.insert("data_bytes_shown".into(), json!(cut));
    object.insert(
        "truncation_marker".into(),
        Value::String(format!(
            "[truncated: showing the first {cut} of {total} bytes of `data`, as JSON text that stops mid-value — \
             narrow the request (`extract`, a smaller date range or page size) rather than relying on this excerpt]"
        )),
    );
    outcome
}

fn unwrap_api<T: serde::Serialize>(
    call: &ToolCall,
    success: bool,
    data: Option<T>,
    error: Option<String>,
) -> ToolOutcome {
    match (success, data) {
        (true, Some(d)) => match serde_json::to_value(d) {
            Ok(v) => ok(call, v),
            Err(e) => fail(call, format!("could not serialise result: {e}")),
        },
        _ => fail(call, error.unwrap_or_else(|| "call failed".into())),
    }
}

/// Planning writes return a full task for the UI, including descriptions and
/// history. The agent already knows what it wrote; keep only the receipt it
/// needs to verify the mutation, matching the stdio bridge's `_task_ack`.
fn unwrap_api_compact_task(
    call: &ToolCall,
    success: bool,
    data: Option<crate::models::PlanningTaskDetail>,
    error: Option<String>,
) -> ToolOutcome {
    match (success, data) {
        (true, Some(task)) => {
            let mut receipt = json!({
                "id": task.summary.id,
                "reference": task.summary.reference,
                "title": task.summary.title,
                "status": task.summary.status,
                "priority": task.summary.priority,
                "parent_reference": task.summary.parent_reference,
                "blocker_count": task.summary.blocker_count,
                "dod_progress": format!(
                    "{}/{}",
                    task.definition_of_done.iter().filter(|item| item.completed).count(),
                    task.definition_of_done.len()
                ),
                "omitted": "description, full definition_of_done, events — call task_get for them"
            });
            // KT-2210 — a tag the agent left out but the update kept is said.
            if !task.kept_board_tags.is_empty() {
                receipt["kept_board_tags"] = json!(task.kept_board_tags);
                receipt["kept_board_tags_note"] = json!(crate::db::planning::KEPT_BOARD_TAGS_NOTE);
            }
            ok(call, receipt)
        }
        _ => fail(call, error.unwrap_or_else(|| "call failed".into())),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod compact_task_tests {
    use super::*;

    /// KT-2210 — the receipt names a board tag the update kept, with the
    /// note; without one it says nothing.
    #[test]
    fn a_kept_board_tag_is_named_in_the_receipt() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let mut task = crate::db::planning::create_task(
            &conn,
            &crate::models::CreatePlanningTaskRequest {
                title: "card".into(),
                discussion_id: None,
                idempotency_key: None,
                description: String::new(),
                status: crate::models::PlanningTaskStatus::Todo,
                priority: Default::default(),
                parent_id: None,
                project_ids: vec![],
                tags: vec!["todo".into()],
                definition_of_done: vec![],
                links: vec![],
                actor: Default::default(),
            },
        )
        .unwrap();
        let call = ToolCall {
            id: "c".into(),
            name: "task_update".into(),
            arguments: json!({}),
        };
        let quiet = unwrap_api_compact_task(&call, true, Some(task.clone()), None);
        assert!(quiet.content.get("kept_board_tags").is_none());
        assert!(quiet.content.get("kept_board_tags_note").is_none());

        task.kept_board_tags = vec!["todo".into()];
        let said = unwrap_api_compact_task(&call, true, Some(task), None);
        assert!(said.ok);
        assert_eq!(said.content["kept_board_tags"], json!(["todo"]));
        assert_eq!(
            said.content["kept_board_tags_note"],
            json!(crate::db::planning::KEPT_BOARD_TAGS_NOTE)
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_tools_http_roots_tests.rs"]
mod http_roots;

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn progressive_tool_loading_requires_an_explicit_opt_in() {
        for raw in [None, Some(""), Some("0"), Some("true"), Some("unexpected")] {
            assert!(
                !explicit_tiering(raw),
                "{raw:?} must keep the full catalogue"
            );
        }
        for raw in [Some("1"), Some(" 1 ")] {
            assert!(explicit_tiering(raw));
        }
    }

    #[tokio::test]
    async fn a_projectless_room_can_read_itself_but_not_other_unattached_rooms() {
        let state = super::quick_prompt_tests::state_with_prompts().await;
        state.db.with_conn(|conn| {
            for (id, project) in [("other-general", None), ("other-a", Some("a")), ("room-b", Some("b"))] {
                conn.execute("INSERT INTO discussions (id,title,project_id,created_at,updated_at) VALUES (?1,?1,?2,'2026-09-22T00:00:00Z','2026-09-22T00:00:00Z')", rusqlite::params![id, project])?;
            }
            conn.execute("INSERT INTO messages (id,discussion_id,role,content,timestamp) VALUES ('self-message','general','User','Own room history','2026-09-22T00:00:00Z')", [])?;
            Ok(())
        }).await.unwrap();
        for (room, target, allowed) in [
            ("general", None, true),
            ("general", Some("general"), true),
            ("general", Some("other-general"), false),
            ("general", Some("room-a"), false),
            ("room-a", None, true),
            ("room-a", Some("other-a"), true),
            ("room-a", Some("room-b"), false),
            ("room-a", Some("general"), false),
            ("general", Some("missing"), false),
        ] {
            let executor = KronnToolExecutor::new(state.clone(), Some(room.into()));
            let result = executor
                .execute(&ToolCall {
                    id: "read".into(),
                    name: "disc_read".into(),
                    arguments: target.map_or_else(|| json!({}), |id| json!({"discussion_id":id})),
                })
                .await;
            assert_eq!(
                result.ok, allowed,
                "{room} -> {target:?}: {}",
                result.content
            );
            if allowed && room == "general" {
                assert_eq!(result.content["discussion_id"], "general");
                assert_eq!(result.content["messages"][0]["content"], "Own room history");
            }
        }
    }

    /// KT-1017: the agent tools relay what a save leaves to a human.
    #[test]
    fn a_write_notice_reaches_the_agent_as_kronn_notice() {
        let call = call_with(serde_json::json!({}));
        let response = crate::models::ApiResponse::ok(serde_json::json!({"id": "w"}))
            .with_notice(Some("approve plan".into()));
        let outcome = unwrap_api_noticed(&call, response);
        assert!(outcome.ok);
        assert_eq!(outcome.content["kronn_notice"], "approve plan");
        let quiet = unwrap_api_noticed(
            &call,
            crate::models::ApiResponse::ok(serde_json::json!({"id": "w"})),
        );
        assert!(quiet.content.get("kronn_notice").is_none());
    }

    fn call_with(arguments: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: "read_file".into(),
            arguments,
        }
    }

    /// A model that quotes its numbers meant the numbers. Measured on a real
    /// delegation: `{"limit":"120","offset":"1995"}` silently lost its slice,
    /// returned the whole file, and the worker asked again — identically — until
    /// the loop guard refused it.
    #[test]
    fn a_quoted_number_is_still_a_number() {
        let typed = call_with(serde_json::json!({ "offset": 1995, "limit": 120 }));
        assert_eq!(count_arg(&typed, "offset"), Some(1995));
        assert_eq!(count_arg(&typed, "limit"), Some(120));

        let quoted = call_with(serde_json::json!({ "offset": "1995", "limit": " 120 " }));
        assert_eq!(
            count_arg(&quoted, "offset"),
            Some(1995),
            "a quoted offset is an offset"
        );
        assert_eq!(
            count_arg(&quoted, "limit"),
            Some(120),
            "and whitespace is not an argument"
        );

        let nonsense = call_with(serde_json::json!({
            "offset": "the top",
            "limit": -3,
            "signed": "+3",
            "fraction": "3.0",
            "scientific": "3e0",
            "empty": "   ",
        }));
        assert_eq!(count_arg(&nonsense, "offset"), None, "prose is not a count");
        assert_eq!(count_arg(&nonsense, "limit"), None, "nor is a negative one");
        assert_eq!(count_arg(&nonsense, "signed"), None, "nor a signed string");
        assert_eq!(count_arg(&nonsense, "fraction"), None, "nor a fraction");
        assert_eq!(
            count_arg(&nonsense, "scientific"),
            None,
            "nor exponent notation"
        );
        assert_eq!(count_arg(&nonsense, "empty"), None, "nor an empty string");
        assert_eq!(count_arg(&nonsense, "absent"), None);
    }

    #[test]
    fn a_quoted_boolean_is_still_a_boolean() {
        let typed = call_with(serde_json::json!({ "recursive": true }));
        assert_eq!(flag_arg(&typed, "recursive"), Some(true));

        let quoted = call_with(serde_json::json!({ "a": "true", "b": "False", "c": "TRUE" }));
        assert_eq!(flag_arg(&quoted, "a"), Some(true));
        assert_eq!(flag_arg(&quoted, "b"), Some(false));
        assert_eq!(flag_arg(&quoted, "c"), Some(true));

        let nonsense = call_with(serde_json::json!({ "a": "yes", "b": 1 }));
        assert_eq!(
            flag_arg(&nonsense, "a"),
            None,
            "only a boolean spelling counts"
        );
        assert_eq!(flag_arg(&nonsense, "b"), None, "a number is not a flag");
        assert_eq!(flag_arg(&nonsense, "absent"), None);
    }

    #[test]
    fn http_providers_share_the_native_planning_contract() {
        // Romu's question in one assertion: NVIDIA, LiteLLM and Ollama must not drift
        // apart. They share one execution path, so the catalogue is decided by
        // is_http_chat_agent, never by naming a provider — this pins that.
        for agent in [
            crate::models::AgentType::Ollama,
            crate::models::AgentType::LiteLlm,
            crate::models::AgentType::Nvidia,
            crate::models::AgentType::Custom,
        ] {
            assert!(
                crate::agents::runner::is_http_chat_agent(&agent),
                "{agent:?} must take the shared HTTP path, or it silently loses every tool"
            );
            assert!(
                crate::api::disc_prompts::agent_has_native_planning(&agent),
                "{agent:?} must be told it has the plan/task tools, or it will not call them"
            );
        }
    }

    #[test]
    fn an_identical_generation_is_not_bought_twice() {
        // Measured on a real room: the same prompt generated twice, six minutes
        // apart, $0.067 each. The agent DID pass an idempotency key — a
        // different one each attempt, because the schema declared the field
        // with no description at all and it had no way to know that reusing it
        // is the whole point.
        //
        // Describing it is necessary but not sufficient: the safe behaviour has
        // to be what you get by saying nothing, because this one costs money.
        let args = serde_json::json!({
            "connection_id": "conn-1",
            "modality": "image",
            "prompt": "a golden robot bowing on stage",
        });

        let first = derived_media_idempotency_key("disc-1", &args);
        let retry = derived_media_idempotency_key("disc-1", &args);
        assert_eq!(
            first, retry,
            "a retry of the same ask must collapse onto it"
        );

        // Anything the operator would see change in the result is a new job.
        for (field, value) in [
            (
                "prompt",
                serde_json::json!("a silver robot bowing on stage"),
            ),
            ("modality", serde_json::json!("video")),
            ("aspect_ratio", serde_json::json!("16:9")),
        ] {
            let mut different = args.clone();
            different[field] = value;
            assert_ne!(
                first,
                derived_media_idempotency_key("disc-1", &different),
                "changing `{field}` must not reuse the previous asset"
            );
        }

        // The connection is named however the agent likes: its id and its
        // alias are one generation. Two connections stay two jobs, because
        // the server binds the job id to the connection it resolved.
        let mut by_alias = args.clone();
        by_alias["connection_id"] = serde_json::json!("openrouter");
        assert_eq!(first, derived_media_idempotency_key("disc-1", &by_alias));
        assert_ne!(
            crate::api::media::idempotent_job_id("conn-1", &first),
            crate::api::media::idempotent_job_id("conn-2", &first),
        );

        // And two rooms asking for the same picture each get their own.
        assert_ne!(first, derived_media_idempotency_key("disc-2", &args));
        let mut clear = args.clone();
        clear["transparent_background"] = json!(true);
        assert_ne!(first, derived_media_idempotency_key("disc-1", &clear));

        let seeded = |seed: Value| {
            let mut args = args.clone();
            args["seed"] = seed;
            derived_media_idempotency_key("disc-1", &args)
        };
        assert_eq!(first, seeded(Value::Null));
        assert_ne!(first, seeded(json!(0)));
        assert_ne!(seeded(json!(0)), seeded(json!(1)));
        let mut avoiding = args.clone();
        avoiding["negative_prompt"] = json!("");
        assert_ne!(first, derived_media_idempotency_key("disc-1", &avoiding));

        // `null`, `1` and `"1"` must not collide — a collision here is a
        // generation silently skipped, which reads as the feature being broken.
        let mut as_number = args.clone();
        as_number["duration_secs"] = serde_json::json!(1);
        let mut as_string = args.clone();
        as_string["duration_secs"] = serde_json::json!("1");
        assert_ne!(
            derived_media_idempotency_key("disc-1", &as_number),
            derived_media_idempotency_key("disc-1", &as_string),
        );
    }

    #[test]
    fn the_media_tool_explains_what_the_idempotency_key_is_for() {
        let tool = orchestration_tool_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "media_generate")
            .expect("declared");
        let key = &tool["function"]["parameters"]["properties"]["idempotency_key"];
        let description = key["description"].as_str().unwrap_or_default();
        assert!(
            description.contains("retry") && description.contains("billed"),
            "an agent cannot reuse a key whose purpose it was never told: {description}"
        );
    }

    #[test]
    fn an_agent_can_ask_to_be_called_back_when_the_media_settles() {
        // Without this an agent had to poll `media_job_status` and then
        // schedule its own wake to act on a result — measured on a live room as
        // three agent turns spent waiting for one image.
        let tool = orchestration_tool_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "media_generate")
            .expect("declared");
        let properties = &tool["function"]["parameters"]["properties"];

        assert_eq!(properties["wake_when_ready"]["type"], "boolean");
        // Opt-in, never required: a generation nobody is waiting on must not
        // hand its room an extra turn.
        let required: Vec<&str> = tool["function"]["parameters"]["required"]
            .as_array()
            .expect("required list")
            .iter()
            .filter_map(|value| value.as_str())
            .collect();
        assert!(!required.contains(&"wake_when_ready"));

        let description = properties["wake_when_ready"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(
            description.contains("failure"),
            "an agent told only about successes waits for ever on a refused \
             generation: {description}"
        );
    }

    #[test]
    fn an_agent_can_drive_a_video_from_a_picture_it_generated() {
        // The API has carried reference images since KT-551, and the UI form
        // offers them. The agent-facing tool hardcoded `reference_asset_ids:
        // None`, so an agent could generate an image and generate a video but
        // never join the two — with nothing in the declaration to suggest the
        // capability existed.
        let tool = orchestration_tool_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "media_generate")
            .expect("media_generate is declared");
        let properties = &tool["function"]["parameters"]["properties"];

        assert_eq!(
            properties["reference_asset_ids"]["type"], "array",
            "an agent must be able to pass the picture the clip starts from"
        );
        assert_eq!(properties["reference_asset_ids"]["items"]["type"], "string");

        // Declared is not enough — it has to be discoverable. A parameter an
        // agent never reads about is a parameter it never uses.
        let description = tool["function"]["description"]
            .as_str()
            .expect("description");
        assert!(
            description.contains("reference_asset_ids"),
            "the description must say a video can start from a picture: {description}"
        );

        // The mode is offered, never invented: a clip that opens on the picture
        // and one that closes on it are different clips, and both are billed.
        let modes = properties["reference_mode"]["enum"]
            .as_array()
            .expect("the reference mode is an enum");
        assert_eq!(modes.len(), 3, "first_frame, last_frame, reference");
    }

    #[test]
    fn every_declared_orchestration_tool_is_actually_routed() {
        // The defect this pins shipped twice over: `media_generate` and
        // `media_job_status` were declared in the catalogue and implemented in
        // the orchestration dispatcher, while the router between them still
        // listed only `agent_list` and `task_exec_*`. An agent was told it had
        // the tool, called it, and was answered "unknown tool" — twice, on a
        // real room, with both models correctly configured.
        //
        // Nothing failed at compile time and nothing failed in any test: the
        // two halves were each correct on their own.
        for tool in orchestration_tool_catalogue() {
            let name = tool["function"]["name"].as_str().expect("declared name");
            assert!(
                is_orchestration_tool(name),
                "`{name}` is declared to agents but the router will not send it \
                 to the orchestration dispatcher",
            );
        }
    }

    /// KT-1262 — the review tool names what an approve is refused without.
    #[test]
    fn native_review_tool_names_the_fields_an_approve_requires() {
        let review = orchestration_tool_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "task_exec_review")
            .expect("review tool");
        let decision = review["function"]["parameters"]["properties"]["decision"]["description"]
            .as_str()
            .expect("decision description");
        for field in [
            "version \"1\" (string)",
            "reviewed_head_sha",
            "dod_verifications [{dod_id, met, evidence, verification?}]",
            "one per DoD item except a live check",
            "post_integration",
            "verify_only",
            "checks",
            "comment",
            "findings",
        ] {
            assert!(
                decision.contains(field),
                "decision description lacks {field}"
            );
        }
    }

    #[test]
    fn native_orchestration_catalogue_is_complete_and_identity_free() {
        let catalogue = orchestration_tool_catalogue();
        let names: Vec<&str> = catalogue
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "agent_list",
                "model_list",
                "review_request",
                "agent_run",
                "media_generate",
                "media_workflow_get",
                "media_workflow_save",
                "media_job_status",
                "task_exec_prepare",
                "task_exec_launch",
                "task_exec_status",
                "agent_handover",
                "task_exec_resume",
                "task_exec_deliver",
                "task_exec_review",
                "task_exec_cancel",
                "task_exec_reassign",
            ]
        );
        for tool in catalogue {
            let properties = &tool["function"]["parameters"]["properties"];
            assert!(properties.get("source_agent").is_none());
            assert!(properties.get("source_session_id").is_none());
            assert!(properties.get("parent_discussion_id").is_none());
        }
        for tool_name in ["task_exec_prepare", "task_exec_launch"] {
            let tool = orchestration_tool_catalogue()
                .into_iter()
                .find(|tool| tool["function"]["name"] == tool_name)
                .expect("scope-aware principal tool");
            assert_eq!(
                tool["function"]["parameters"]["properties"]["worker_scope_intent"]["enum"],
                json!(["generic", "scoped"])
            );
            assert!(tool["function"]["parameters"]["required"]
                .as_array()
                .expect("required array")
                .iter()
                .any(|field| field == "worker_scope_intent"));
        }
    }

    /// Parity with a CLI agent: an HTTP agent in a plain discussion finds the
    /// media connection in `agent_list` and generates on it by its alias.
    #[tokio::test]
    async fn an_http_agent_in_a_plain_discussion_finds_and_uses_a_media_connection() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at) \
                 VALUES ('disc-plain', 'Clip', '2026-09-18T00:00:00Z', '2026-09-18T00:00:00Z')",
                [],
            )?;
            crate::db::external_api_connections::insert(
                conn,
                &crate::models::ExternalApiConnection {
                    id: "731fe83a-3082-4b45-8ebc-c16af38406f0".into(),
                    display_name: "OpenRouter".into(),
                    mention_alias: "openrouter".into(),
                    // Closed on purpose: nothing here may reach a provider.
                    endpoint: Some("http://127.0.0.1:1".into()),
                    credential_slug: "openrouter".into(),
                    origin_preset: crate::models::ExternalApiConnectionPreset::OpenRouter,
                    economy_model: Some("qwen/qwen3.8-max".into()),
                    default_model: None,
                    reasoning_model: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    image_model: None,
                    video_model: Some("google/veo-3.1-lite".into()),
                    decision_model: None,
                    tools_enabled: None,
                    media_endpoint: None,
                },
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let state = crate::AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let executor = KronnToolExecutor::arc(
            state,
            Some("disc-plain".into()),
            crate::models::AgentType::Ollama,
            None,
            None,
        );

        let listed = executor
            .execute(&ToolCall {
                id: "list".into(),
                name: "agent_list".into(),
                arguments: json!({}),
            })
            .await;
        assert!(listed.ok, "{}", listed.content);
        let listed = listed.content.to_string();
        assert!(
            listed.contains("731fe83a-3082-4b45-8ebc-c16af38406f0"),
            "{listed}"
        );
        assert!(listed.contains("google/veo-3.1-lite"), "{listed}");

        let generated = executor
            .execute(&ToolCall {
                id: "clip".into(),
                name: "media_generate".into(),
                arguments: json!({
                    "connection_id": "openrouter",
                    "modality": "video",
                    "prompt": "a man is handed a pair of earrings in the street",
                }),
            })
            .await;
        assert!(generated.ok, "{}", generated.content);
        assert!(generated.content.to_string().contains("job_id"));
    }

    #[tokio::test]
    async fn fresh_native_executor_refuses_missing_scope_intent_before_provisioning() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let state = crate::AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        // A real room and task: the gate refuses a dead room before any schema check.
        let reference = db
            .with_conn(|conn| {
                conn.execute("INSERT INTO projects (id,name,path,created_at,updated_at) VALUES ('p','p','p','2026-10-18T00:00:00Z','2026-10-18T00:00:00Z')", [])?;
                conn.execute("INSERT INTO discussions (id,title,project_id,created_at,updated_at) VALUES ('disc-parent','parent','p','2026-10-18T00:00:00Z','2026-10-18T00:00:00Z')", [])?;
                let request: CreatePlanningTaskRequest =
                    serde_json::from_value(json!({"title": "t", "project_ids": ["p"]}))?;
                let task = crate::db::planning::create_task(conn, &request)?;
                Ok(conn.query_row(
                    "SELECT 'KT-' || task_number FROM planning_tasks WHERE id = ?1",
                    [&task.summary.id],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap();
        let executor = KronnToolExecutor::arc(
            state,
            Some("disc-parent".into()),
            crate::models::AgentType::Codex,
            None,
            None,
        );
        let outcome = executor
            .execute(&ToolCall {
                id: "stale-host-schema".into(),
                name: "task_exec_launch".into(),
                arguments: json!({
                    "task_reference": reference,
                    "worker": {
                        "kind": "discussion_agent",
                        "agent_type": "Ollama"
                    },
                    "worker_scope": {
                        "mode": "prelocalized_insert_after",
                        "path": "docs/operations/ollama-local-models.md",
                        "anchor_line": 168
                    }
                }),
            })
            .await;
        assert!(!outcome.ok);
        assert!(outcome.content.to_string().contains("worker_scope_intent"));
        assert!(outcome.content.to_string().contains("reconnect"));

        let counts = db
            .with_conn(|conn| {
                Ok((
                    conn.query_row("SELECT COUNT(*) FROM orchestration_runs", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                    conn.query_row("SELECT COUNT(*) FROM task_executions", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                    conn.query_row("SELECT COUNT(*) FROM discussion_workspaces", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                    conn.query_row("SELECT COUNT(*) FROM agent_dispatch_jobs", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(counts, (0, 0, 0, 0));
    }

    #[test]
    fn worker_delivery_schema_projects_mechanics_but_principal_contract_stays_full() {
        let principal = orchestration_tool_catalogue();
        let principal_delivery = principal
            .iter()
            .find(|tool| tool["function"]["name"] == "task_exec_deliver")
            .expect("principal delivery schema");
        assert!(principal_delivery["function"]["parameters"]["properties"]
            .get("task_execution_id")
            .is_some());
        assert_eq!(
            principal_delivery["function"]["parameters"]["required"],
            json!(["task_execution_id", "manifest"])
        );
        let principal_manifest_schema =
            principal_delivery["function"]["parameters"]["properties"]["manifest"].clone();
        assert_eq!(
            principal_manifest_schema["required"],
            json!([
                "version",
                "task_ref",
                "head_sha",
                "files_touched",
                "tests",
                "dod_status",
                "docs",
                "migrations",
                "risks",
                "limitations",
                "summary"
            ])
        );

        let worker = worker_room_catalogue(principal);
        let worker_delivery = worker
            .iter()
            .find(|tool| tool["function"]["name"] == "task_exec_deliver")
            .expect("worker delivery schema");
        assert!(worker_delivery["function"]["parameters"]["properties"]
            .get("task_execution_id")
            .is_none());
        assert_eq!(
            worker_delivery["function"]["parameters"]["required"],
            json!(["manifest"])
        );
        let projected = &worker_delivery["function"]["parameters"]["properties"]["manifest"];
        assert_eq!(
            projected["required"],
            json!([
                "tests",
                "dod_status",
                "docs",
                "migrations",
                "risks",
                "limitations",
                "summary",
                "tests_executed"
            ])
        );
        assert_eq!(
            projected["properties"]["tests_executed"]["required"],
            json!(["executed", "which"])
        );
        for mechanical in ["version", "task_ref", "head_sha", "files_touched"] {
            assert!(projected["properties"].get(mechanical).is_none());
            assert!(principal_manifest_schema["properties"]
                .get(mechanical)
                .is_some());
        }
        assert!(projected["properties"]["dod_status"]["items"]["properties"]
            .get("dod_id")
            .is_none());
        assert_eq!(
            projected["properties"]["dod_status"]["items"]["required"],
            json!(["met", "evidence"])
        );
        assert_eq!(
            projected["properties"]["tests"]["items"]["required"],
            json!(["name", "status", "evidence"])
        );
        assert_eq!(projected["additionalProperties"], json!(false));
        assert_eq!(
            projected["properties"]["dod_status"]["items"]["additionalProperties"],
            json!(false)
        );
        assert!(worker.iter().any(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| name == "task_exec_status")
        }));
    }

    #[test]
    fn a_project_scoped_workflow_gets_the_file_tools_but_not_cross_room_reads() {
        // Romu's question: is everything available in workflows too? It was not —
        // a workflow step got only the bounded five, because it has no discussion.
        // But it does have a project, and a project is a directory, so an Agent step
        // asked to review a repository can now read it. Cross-room reads stay out:
        // they are scoped to the run's own discussion, which a workflow lacks.
        let names: Vec<String> = workspace_tool_catalogue()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        for expected in [
            "web_fetch",
            "read_file",
            "write_file",
            "edit_file",
            "edit_lines",
            "list_files",
            "find_files",
            "search_text",
            "git_status",
            "git_diff",
            "git_log",
            "git_commit",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "{expected} missing from the workspace catalogue: {names:?}"
            );
        }
        // And the bounded workflow list itself never carried them, which is what
        // made the gap invisible.
        let bounded: Vec<String> = workflow_tool_catalogue(true)
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(
            !bounded.iter().any(|n| n == "read_file"),
            "the bounded list is the pre-existing one; the file tools are added on top"
        );
        let workflow_workspace: Vec<String> = workflow_workspace_tool_catalogue()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(workflow_workspace.iter().any(|name| name == "git_status"));
        assert!(
            !workflow_workspace.iter().any(|name| name == "git_commit"),
            "a workflow has no worker discussion/dispatch identity and must never receive git_commit"
        );
    }

    /// Not a test: dumps the real principal catalogue for the local tool-cliff
    /// measurement. Ignored so it never runs in CI.
    #[test]
    #[ignore]
    fn dump_principal_catalogue() {
        let mut catalogue = tool_catalogue();
        catalogue.extend(workspace_tool_catalogue());
        catalogue.extend(orchestration_tool_catalogue());
        catalogue.extend(agent_resume_tool_catalogue());
        let out =
            crate::core::child_env::var("KRONN_CATALOGUE_DUMP").expect("KRONN_CATALOGUE_DUMP");
        std::fs::write(&out, serde_json::to_string_pretty(&catalogue).unwrap()).unwrap();
        eprintln!("wrote {} tools to {out}", catalogue.len());
    }

    #[test]
    fn no_declaration_uses_a_keyword_the_openai_wire_rejects() {
        // Measured against gpt-5.1 through LiteLLM on 2026-09-17: a top-level
        // `allOf` on ONE declaration answered HTTP 400 to the WHOLE request,
        // so the agent could not make a single call — not a degraded tool, a
        // dead surface. `enum` is fine on a property and refused at the root.
        //
        // Every HTTP provider Kronn ships reaches its models this way, so this
        // is the one shape rule the native catalogue cannot drift on.
        const REFUSED_AT_ROOT: [&str; 6] = ["oneOf", "anyOf", "allOf", "enum", "const", "not"];
        let surfaces = [
            ("discussion", tool_catalogue()),
            ("orchestration", orchestration_tool_catalogue()),
            ("resume", agent_resume_tool_catalogue()),
            ("workspace", workspace_tool_catalogue()),
        ];
        for (surface, catalogue) in surfaces {
            for tool in catalogue {
                let name = tool["function"]["name"].as_str().unwrap_or("?");
                let parameters = &tool["function"]["parameters"];
                assert_eq!(
                    parameters["type"], "object",
                    "{surface}/{name}: the wire requires a top-level object schema"
                );
                for keyword in REFUSED_AT_ROOT {
                    assert!(
                        parameters.get(keyword).is_none(),
                        "{surface}/{name}: `{keyword}` at the top level is refused by the \
                         OpenAI wire, and it refuses the whole request — say the rule in the \
                         field descriptions instead"
                    );
                }
            }
        }
    }

    #[test]
    fn catalogue_shape_is_what_both_providers_expect() {
        // Ollama and OpenAI both read `type: function` + `function.parameters`
        // as a JSON Schema object; a malformed entry is silently ignored by the
        // model, which surfaces as "the tool never worked".
        let expected = [
            "mcp_list",
            "api_endpoints",
            "qa_list",
            "qe_list",
            "qa_run",
            "qe_run",
            "qa_create_draft",
            "qa_update",
            "qp_list",
            "qp_get",
            "qp_run",
            "qp_create_draft",
            "qp_update",
            "skill_get",
            "skill_create",
            "skill_update",
            "qe_create_draft",
            "qe_update",
            "tool_manual",
            "api_call",
            "room_scope",
            "plan_get",
            "task_list",
            "task_get",
            "task_create",
            "task_update",
            "task_update_dod",
            "task_link_discussion",
            "task_add_blocker",
            "task_remove_blocker",
            "workflow_list",
            "workflow_get",
            "workflow_step_schema",
            "workflow_create_draft",
            "workflow_update",
        ];
        let items = tool_catalogue();
        let expected = expected
            .into_iter()
            .chain([
                "page_list",
                "page_get",
                "page_create",
                "page_update_html",
                "page_add_dataset",
            ])
            .collect::<Vec<_>>();
        assert_eq!(items.len(), expected.len());
        for (item, name) in items.iter().zip(expected) {
            assert_eq!(item["type"], "function");
            assert_eq!(item["function"]["name"], name);
            assert_eq!(item["function"]["parameters"]["type"], "object");
            assert!(
                item["function"]["description"]
                    .as_str()
                    .is_some_and(|d| d.len() > 20),
                "{name} needs a description the model can act on"
            );
        }
    }

    #[test]
    fn workflow_catalogue_is_bounded_and_contains_no_planning_mutation() {
        let catalogue = workflow_tool_catalogue(true);
        let names: Vec<&str> = catalogue
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "mcp_list",
                "api_endpoints",
                "qa_list",
                "qa_run",
                "tool_manual",
                "api_call",
                "task_list",
                "task_get",
                "page_list",
                "page_get",
                "page_create",
                "page_update_html",
                "page_add_dataset",
                "media_generate",
                "media_job_status",
            ]
        );
        let projectless_names: Vec<String> = workflow_tool_catalogue(false)
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            projectless_names,
            vec![
                "mcp_list",
                "api_endpoints",
                "qa_list",
                "qa_run",
                "tool_manual",
                "api_call",
                "page_list",
                "page_get",
                "page_create",
                "page_update_html",
                "page_add_dataset",
                "media_generate",
                "media_job_status",
            ]
        );
        for name in names
            .into_iter()
            .chain(projectless_names.iter().map(String::as_str))
        {
            if ["create", "update", "remove", "link"]
                .iter()
                .any(|verb| name.contains(verb))
            {
                assert!(
                    ["page_create", "page_update_html", "page_add_dataset"].contains(&name),
                    "unexpected workflow mutation: {name}"
                );
            }
        }
    }

    #[test]
    fn plugin_list_drops_the_api_specs_that_would_swallow_the_context() {
        // Measured on the real instance: the raw overview is ~52 KB (~13k
        // tokens), almost all of it `api_spec`. A local model's window cannot
        // absorb that on the first tool call, so the list carries only what
        // is needed to CHOOSE, and specs are fetched one plugin at a time.
        let overview = json!({
            "servers": [
                { "id": "mcp-resend", "name": "Resend", "description": "Send email",
                  "api_spec": { "endpoints": [{ "method": "POST", "path": "/emails" }] } },
                { "id": "plain-mcp", "name": "No API", "description": "stdio only" },
                { "id": "orphan", "name": "Unconfigured", "description": "no credentials",
                  "api_spec": { "endpoints": [] } },
            ],
            "configs": [{ "id": "cfg-1", "server_id": "mcp-resend", "label": "Resend", "include_general": true, "is_global": false, "project_ids": [] }],
        });
        let out = compact_plugin_list(&overview, None, false);
        let plugins = out["plugins"].as_array().unwrap();
        assert_eq!(
            plugins.len(),
            1,
            "needs an API spec AND a config to be callable"
        );
        assert_eq!(plugins[0]["slug"], "mcp-resend");
        assert_eq!(
            plugins[0]["api_config_id"], "cfg-1",
            "without this api_call fails: the broker resolves credentials per config"
        );
        let rendered = out.to_string();
        assert!(!rendered.contains("api_spec"), "specs must not ride along");
        assert!(
            !rendered.contains("/emails"),
            "endpoints belong to api_endpoints"
        );
    }

    #[test]
    fn native_api_and_quick_api_discovery_never_cross_project_scope() {
        let overview = json!({
            "servers": [{
                "id": "api-adobe", "name": "Adobe", "description": "Analytics",
                "api_spec": { "endpoints": [] }
            }],
            "configs": [
                { "id": "cfg-a", "server_id": "api-adobe", "is_global": false,
                  "include_general": false, "project_ids": ["project-a"] },
                { "id": "cfg-b", "server_id": "api-adobe", "is_global": false,
                  "include_general": true, "project_ids": ["project-b"] }
            ]
        });
        let project = compact_plugin_list(&overview, Some("project-a"), false);
        assert_eq!(project["plugins"][0]["api_config_id"], "cfg-a");
        let general = compact_plugin_list(&overview, None, false);
        assert_eq!(general["plugins"][0]["api_config_id"], "cfg-b");

        let quick_apis = json!([
            { "id": "global", "name": "Global", "description": "", "project_id": null, "variables": [] },
            { "id": "a", "name": "A", "description": "", "project_id": "project-a", "variables": [] },
            { "id": "b", "name": "B", "description": "", "project_id": "project-b", "variables": [] }
        ]);
        let scoped = compact_quick_apis(&quick_apis, Some("project-a"), false);
        let ids: Vec<&str> = scoped["quick_apis"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|qa| qa["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["global", "a"]);
        let general = compact_quick_apis(&quick_apis, None, false);
        let general_ids: Vec<&str> = general["quick_apis"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|qa| qa["id"].as_str())
            .collect();
        assert_eq!(general_ids, vec!["global"]);
    }

    fn saved_exec(id: &str, project_id: Option<&str>) -> crate::models::QuickExec {
        crate::models::QuickExec {
            approved_by_trust: None,
            id: id.to_string(),
            name: id.to_uppercase(),
            icon: "terminal".into(),
            description: String::new(),
            project_id: project_id.map(str::to_string),
            command: "aws".into(),
            args: vec!["logs".into()],
            timeout_secs: 60,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: Vec::new(),
            pinned: false,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            unmodelled_args_approved: None,
            agent_written: None,
        }
    }

    #[test]
    fn a_listed_quick_exec_is_one_the_room_could_actually_start() {
        // An HTTP agent could start a Quick Exec and had no tool to discover
        // one: `agent_job_start` asked for an id nothing on its surface could
        // produce. Listing is the fix, and it must filter on exactly the rule
        // `start_background_job` enforces — an id shown here and refused there
        // would be worse than no listing at all.
        let saved = [
            saved_exec("global", None),
            saved_exec("a", Some("project-a")),
            saved_exec("b", Some("project-b")),
        ];
        let scoped = compact_quick_execs(&saved, Some("project-a"), false);
        let ids: Vec<&str> = scoped["quick_execs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|quick| quick["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["global", "a"]);

        let general = compact_quick_execs(&saved, None, false);
        let general_ids: Vec<&str> = general["quick_execs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|quick| quick["id"].as_str())
            .collect();
        assert_eq!(general_ids, vec!["global"]);
    }

    /// KT-2212 round 14 (N1): a stale line (a stored command the save rules
    /// now refuse, here `rtk`) is listed with a `stale` marker that says it
    /// cannot run until edited, so an HTTP agent can fix it with `qe_update`;
    /// a live line carries no marker.
    #[test]
    fn a_stale_quick_exec_is_listed_marked_for_an_edit() {
        let mut stale = saved_exec("stale", Some("project-a"));
        stale.command = "rtk".into();
        let saved = [saved_exec("live", Some("project-a")), stale];
        let listed = compact_quick_execs(&saved, Some("project-a"), false);
        let items = listed["quick_execs"].as_array().unwrap();
        assert_eq!(items.len(), 2, "{listed}");
        assert!(items[0].get("stale").is_none(), "{listed}");
        let marker = items[1]["stale"].as_str().unwrap_or_default();
        assert!(
            marker.starts_with("Cannot run until edited (qe_update)"),
            "{marker}"
        );
    }

    #[test]
    fn a_worker_is_offered_neither_the_job_nor_its_catalogue() {
        let worker = worker_room_catalogue(tool_catalogue());
        let names: Vec<&str> = worker
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert!(
            !names.contains(&"qe_list"),
            "listing what only agent_job_start consumes, without it, is the wrong turn"
        );
    }

    #[test]
    fn authoring_an_automation_is_a_principal_capability() {
        // A worker has one task and is already briefed. Leaving a new Quick API
        // behind changes the instance, which its delivery cannot be reviewed
        // against — and picking among a visited project's saved commands is not
        // part of its contract either.
        let worker: Vec<String> = worker_room_catalogue(tool_catalogue())
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        let has = |name: &str| worker.iter().any(|tool| tool == name);
        for withheld in [
            "qp_list",
            "qp_get",
            "qp_run",
            "qp_create_draft",
            "qp_update",
            "qe_list",
            "qe_run",
            "qa_create_draft",
            "qa_update",
            "qe_create_draft",
            "qe_update",
        ] {
            assert!(!has(withheld), "{withheld} reached a worker");
        }
        // Consuming one still works: a worker may read and run a saved API call.
        assert!(has("qa_list") && has("qa_run"));
    }

    #[test]
    fn an_update_names_only_what_changes() {
        // Found by running the real loop: `qa_update` demanded the plugin slug,
        // config id and endpoint path, and `qa_list` — compact by design, since
        // it is paid on every turn — returns none of them. The model could not
        // satisfy it and fell back to hand-built calls. Declared and
        // unsatisfiable is the same defect as an id no tool can produce.
        let stored = crate::models::QuickExec {
            approved_by_trust: None,
            id: "qe-1".into(),
            name: "AWS logs".into(),
            icon: "⌘".into(),
            description: "tail a log group".into(),
            project_id: Some("project-a".into()),
            command: "aws".into(),
            args: vec!["logs".into(), "tail".into()],
            timeout_secs: 30,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: Vec::new(),
            pinned: true,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            unmodelled_args_approved: None,
            agent_written: None,
        };

        let merged: crate::models::CreateQuickExecRequest = merged_definition(
            &stored,
            &json!({ "quick_exec_id": "qe-1", "timeout_secs": 60 }),
        )
        .expect("a lone changed field is enough");
        assert_eq!(merged.timeout_secs, Some(60), "what was named changes");
        assert_eq!(merged.command, "aws", "what was not named is kept");
        assert_eq!(merged.args, vec!["logs".to_string(), "tail".to_string()]);
        assert_eq!(merged.project_id.as_deref(), Some("project-a"));

        // A named field replaces outright — it never appends.
        let merged: crate::models::CreateQuickExecRequest =
            merged_definition(&stored, &json!({ "args": ["logs", "get"] })).expect("merge");
        assert_eq!(merged.args, vec!["logs".to_string(), "get".to_string()]);

        // The id addresses the record and is not part of its definition:
        // letting one through would rename what the update points at.
        let merged: crate::models::CreateQuickExecRequest = merged_definition(
            &stored,
            &json!({ "id": "somebody-elses", "name": "renamed" }),
        )
        .expect("merge");
        assert_eq!(merged.name, "renamed");
    }

    #[test]
    fn the_manual_answers_only_for_tools_that_point_at_it() {
        // The catalogue is re-sent every turn, so the contract stays in the
        // declaration and the detail moves here — paid only by an agent that
        // is about to author something.
        let listed = tool_manual(None, None);
        let available = listed["available"].as_array().expect("available");
        assert!(!available.is_empty());

        let page = tool_manual(Some("qe_create_draft"), None);
        let text = page["manual"].as_str().expect("manual text");
        assert!(
            text.contains("NO shell"),
            "the argv rule is the whole point"
        );
        assert!(
            text.contains("aws"),
            "and it shows the shape, not just the rule"
        );

        // Both are named by a description or by another manual.
        for (tool, word) in [
            ("model_list", "offset"),
            ("review_request", "review_id"),
            ("agent_run", "run_id"),
        ] {
            let page = tool_manual(Some(tool), None);
            assert!(page["manual"].as_str().unwrap().contains(word), "{page}");
        }

        assert!(
            tool_manual(Some("task_list"), None)["error"].is_string(),
            "a tool whose description is its whole contract has no page"
        );
        assert_eq!(
            tool_manual(Some("  "), None)["available"],
            listed["available"],
            "a blank name lists rather than erroring"
        );
    }

    /// KT-839 — validations were accepted at launch and refused at integration
    /// because nothing told a principal that they run without a shell.
    #[test]
    fn the_task_exec_manual_states_how_a_validation_actually_runs() {
        let page = tool_manual(Some("task_exec_prepare"), None);
        let text = page["manual"].as_str().expect("task_exec_prepare manual");
        for fact in [
            "NOT run by a shell",
            "ONE binary",
            "allowlisted",
            "`cd`",
            "`&&`",
            "`VAR=value`",
            "root of the execution's worktree",
            "pnpm --dir frontend exec tsc",
            "cargo test --manifest-path backend/Cargo.toml --target-dir",
            "invalid_validations",
            "task_exec_reassign",
            // KT-1654 — the CI lint gate verbatim, and the exit code asked for.
            "`cargo fmt --check`",
            "`cargo clippy --all-targets -- -D warnings`",
            "report each exit code",
        ] {
            assert!(
                text.contains(fact),
                "the manual must state `{fact}`: {text}"
            );
        }
        // What the manual promises about the binaries is what Quick Exec allows:
        // every binary it names as usable is on the allowlist, and the ones it
        // names as unusable are not.
        for usable in [
            "cargo", "make", "node", "pnpm", "npm", "tsc", "eslint", "vitest", "git",
        ] {
            assert!(
                crate::core::quick_exec::ALLOWED_BINARIES.contains(&usable),
                "`{usable}` is named usable in the manual but is not allowlisted"
            );
        }
        for unusable in ["cd", "npx", "sh", "bash", "env", "xargs"] {
            assert!(
                !crate::core::quick_exec::ALLOWED_BINARIES.contains(&unusable),
                "`{unusable}` is named unusable in the manual but is allowlisted"
            );
        }

        assert!(tool_manual(Some("task_exec_launch"), None)["manual"]
            .as_str()
            .expect("launch page")
            .contains("tool_manual({tool: \"task_exec_prepare\"})"));
        let update = tool_manual(Some("task_exec_reassign"), None);
        let update = update["manual"].as_str().expect("reassign page");
        for fact in [
            "ONE change per call",
            "COMPLETE",
            "journaled",
            "Integrating",
            "campaign",
        ] {
            assert!(update.contains(fact), "{fact}: {update}");
        }
    }

    #[test]
    fn every_manual_entry_belongs_to_a_declared_tool_or_the_signal_registry() {
        // A page for a tool nobody can call is documentation of a capability
        // that does not exist — the exact shape that taught models to
        // hallucinate calls (tools.rs).
        //
        // The FULL catalogue: the delegation tools are declared to native agents
        // too (as a family, when tiering is on), and their pages are the point of
        // KT-839.
        let declared: Vec<String> = full_discussion_catalogue()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        for page in tool_manual(None, None)["available"].as_array().unwrap() {
            let name = page.as_str().unwrap();
            if name == "signals" {
                // This entry documents response fences, not a callable tool.
                assert!(!declared.iter().any(|tool| tool == name));
                assert!(tool_manual(Some(name), None)["catalogue"]["signals"].is_array());
                continue;
            }
            if GUIDES.contains(&name) {
                // A guide, not a callable tool.
                assert!(!declared.iter().any(|tool| tool == name));
                assert!(tool_manual(Some(name), None)["contents"].is_array());
                continue;
            }
            assert!(
                declared.iter().any(|tool| tool == name),
                "manual page `{name}` has no declared tool"
            );
        }
    }

    #[test]
    fn qa_run_declares_the_variables_its_handler_reads() {
        // The handler read `variables` all along; the declaration hid them, so
        // any Quick API with a required variable was unusable by an HTTP agent.
        let qa_run = tool_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "qa_run")
            .expect("qa_run");
        assert_eq!(
            qa_run["function"]["parameters"]["properties"]["variables"]["type"],
            "object"
        );
    }

    #[test]
    fn endpoints_are_scoped_to_one_plugin_and_reject_unknown_slugs() {
        let overview = json!({
            "servers": [{
                "id": "mcp-resend", "name": "Resend", "description": "Send email",
                "api_spec": { "endpoints": [
                    { "method": "POST", "path": "/emails", "description": "Send one email" },
                ] },
            }]
        });
        let out = compact_endpoints(&overview, "mcp-resend").expect("known slug");
        assert_eq!(out["endpoints"][0]["path"], "/emails");
        assert_eq!(out["endpoints"][0]["method"], "POST");
        // An unknown slug must fail loudly, not return an empty list the model
        // would read as "this plugin has no endpoints".
        assert!(compact_endpoints(&overview, "nope").is_none());
    }

    #[test]
    fn plugin_list_and_endpoints_show_the_access_policy() {
        let overview = json!({
            "servers": [{
                "id": "custom-notion", "name": "Notion", "description": "Notes",
                "api_spec": { "endpoints": [
                    { "method": "GET", "path": "/users/me", "description": "me" },
                    { "method": "GET", "path": "/pages/{id}", "description": "page" },
                ] },
            }],
            "configs": [{ "id": "cfg", "server_id": "custom-notion", "is_global": true }],
            "access_policies": [{
                "server_id": "custom-notion",
                "policy": {
                    "access": { "kind": "local_only" },
                    "endpoints": [
                        { "method": "GET", "path": "/users/me", "access": { "kind": "all" } },
                        { "method": "POST", "path": "/search", "access": { "kind": "blocked" } },
                    ],
                },
            }],
        });
        let list = compact_plugin_list(&overview, None, false);
        assert_eq!(list["plugins"][0]["access"], "local models only");
        let out = compact_endpoints(&overview, "custom-notion").expect("known slug");
        assert_eq!(out["access"], "local models only");
        assert!(out["strict"]
            .as_str()
            .unwrap()
            .contains("only these endpoints"));
        assert_eq!(out["endpoints"][0]["access"], "all agents");
        assert_eq!(out["endpoints"][1]["access"], "local models only");
        assert_eq!(out["endpoints"][2]["path"], "/search");
        assert_eq!(out["endpoints"][2]["access"], "blocked");
        // A plugin without a policy keeps the plain shape.
        let open = json!({ "servers": overview["servers"].clone() });
        assert!(compact_endpoints(&open, "custom-notion").unwrap()["access"].is_null());
    }

    #[test]
    fn quick_apis_keep_the_decision_fields_and_drop_the_machinery() {
        let items = json!([{
            "id": "qa-1", "name": "Daily report",
            "description": "Fetch yesterday's numbers",
            "api_extract": { "heavy": "spec" },
            "created_at": "2026-01-01", "updated_at": "2026-01-02",
            "variables": [
                { "name": "site", "required": true },
                { "name": "format", "required": false },
            ],
        }]);
        let out = compact_quick_apis(&items, None, false);
        let qa = &out["quick_apis"][0];
        assert_eq!(qa["id"], "qa-1");
        assert_eq!(
            qa["required_variables"],
            json!(["site"]),
            "optional ones are noise"
        );
        let rendered = out.to_string();
        assert!(!rendered.contains("api_extract"));
        assert!(!rendered.contains("created_at"));
    }

    fn api_outcome(content: Value, ok: bool) -> ToolOutcome {
        ToolOutcome {
            call: ToolCall {
                id: "call_1".into(),
                name: "api_call".into(),
                arguments: json!({}),
            },
            content,
            ok,
        }
    }

    #[test]
    fn an_api_call_result_over_the_cap_is_cut_and_marked() {
        let big = "é".repeat(50_000);
        let outcome = cap_api_call_outcome(
            api_outcome(
                json!({ "success": true, "status": "OK", "summary": "ok", "data": { "rows": big } }),
                true,
            ),
            1_000,
        );
        assert!(outcome.ok);
        assert_eq!(outcome.content["truncated"], true);
        // The cut lands on a character boundary: "é" is two bytes.
        let shown = outcome.content["data_bytes_shown"].as_u64().unwrap();
        assert!((998..=1_000).contains(&shown), "shown {shown}");
        assert!(outcome.content["data_bytes_total"].as_u64().unwrap() > 100_000);
        assert!(outcome.content["truncation_marker"]
            .as_str()
            .unwrap()
            .starts_with(&format!("[truncated: showing the first {shown} of")));
        let excerpt = outcome.content["data"].as_str().expect("data became text");
        assert!(excerpt.len() <= 1_000);
        assert_eq!(outcome.content["status"], "OK", "the envelope survives");
    }

    #[test]
    fn an_api_call_result_within_the_cap_or_failed_is_left_alone() {
        let small = json!({ "success": true, "data": { "rows": [1, 2, 3] } });
        let kept = cap_api_call_outcome(api_outcome(small.clone(), true), 1_000);
        assert_eq!(kept.content, small);
        let failed = json!({ "error": "x".repeat(5_000) });
        let kept = cap_api_call_outcome(api_outcome(failed.clone(), false), 10);
        assert_eq!(kept.content, failed);
        let empty = json!({ "success": true, "data": null });
        let kept = cap_api_call_outcome(api_outcome(empty.clone(), true), 1);
        assert_eq!(kept.content, empty);
    }

    #[test]
    fn brief_truncates_on_a_char_boundary() {
        // Descriptions are user data and routinely contain accents; slicing by
        // byte would panic mid-character.
        assert_eq!(brief(&json!("éééééé"), 3), "ééé…");
        assert_eq!(brief(&json!("short"), 50), "short");
        assert_eq!(brief(&Value::Null, 10), "");
    }

    #[test]
    fn required_fields_are_declared_so_the_model_sends_them() {
        let items = tool_catalogue();
        let by_name = |n: &str| {
            items
                .iter()
                .find(|i| i["function"]["name"] == n)
                .unwrap()
                .clone()
        };
        assert_eq!(
            by_name("qa_run")["function"]["parameters"]["required"],
            serde_json::json!(["quick_api_id"])
        );
        assert_eq!(
            by_name("api_call")["function"]["parameters"]["required"],
            serde_json::json!(["api_plugin_slug", "endpoint_path"]),
            "the config id is resolved server-side — asking the model to carry a UUID proved unreliable"
        );
        // Argument-less tools must still declare an empty object schema.
        assert_eq!(
            by_name("mcp_list")["function"]["parameters"]["required"],
            serde_json::json!([])
        );
        assert_eq!(
            by_name("plan_get")["function"]["parameters"]["required"],
            serde_json::json!([])
        );
        assert_eq!(
            by_name("task_create")["function"]["parameters"]["required"],
            serde_json::json!(["title"])
        );
        for name in ["task_create", "task_update"] {
            let dod = &by_name(name)["function"]["parameters"]["properties"]["definition_of_done"];
            assert_eq!(dod["maxItems"], 200, "{name}");
            assert_eq!(dod["items"]["properties"]["sentence"]["maxLength"], 500);
            assert_eq!(dod["items"]["required"], serde_json::json!(["sentence"]));
        }
        assert_eq!(
            by_name("task_update_dod")["function"]["parameters"]["required"],
            serde_json::json!(["task_id", "dod_id", "completed"])
        );
    }

    /// A shortened result tells the model to ask for a part of it, which it can
    /// only do if the tool takes a way to say which part. `extract` was accepted
    /// by the broker and by the CLI bridge, and missing from this declaration.
    #[test]
    fn api_call_declares_extract_and_says_why_to_use_it() {
        let items = tool_catalogue();
        let api_call = items
            .iter()
            .find(|item| item["function"]["name"] == "api_call")
            .expect("api_call is declared");
        let extract = &api_call["function"]["parameters"]["properties"]["extract"];
        assert_eq!(extract["type"], "object");
        assert_eq!(extract["properties"]["path"]["type"], "string");
        assert_eq!(extract["required"], serde_json::json!(["path"]));
        assert!(
            api_call["function"]["description"]
                .as_str()
                .is_some_and(|text| text.contains("large response") && text.contains("`extract`")),
            "the description must say when `extract` is for: a large response"
        );
        // Optional: a small response needs none, and the model is not asked for it.
        assert_eq!(
            api_call["function"]["parameters"]["required"],
            serde_json::json!(["api_plugin_slug", "endpoint_path"])
        );
    }

    #[test]
    fn api_call_hands_its_extract_query_and_method_to_the_broker() {
        let request = api_call_request(&json!({
            "api_plugin_slug": "api-speedcurve",
            "endpoint_path": "/v1/tests",
            "method": "GET",
            "query": { "site_id": 4, "per_page": "100" },
            "extract": { "path": "$.data[*]['browser','largest_contentful_paint']" },
        }))
        .expect("a complete call");

        let extract = request.extract.expect("the extract reaches the broker");
        assert_eq!(
            extract.path,
            "$.data[*]['browser','largest_contentful_paint']"
        );
        assert!(
            extract.fail_on_empty,
            "a path that matches nothing is reported to the model, not passed off as data"
        );
        assert_eq!(request.endpoint_path, "/v1/tests");
        assert_eq!(request.method.as_deref(), Some("GET"));
        let query = request.query.expect("query");
        assert_eq!(query.get("site_id").map(String::as_str), Some("4"));
        assert_eq!(query.get("per_page").map(String::as_str), Some("100"));
        // Who is asking is Kronn's to say.
        assert!(request.disc_id.is_none() && request.agent.is_none());
    }

    #[test]
    fn a_call_without_extract_asks_for_the_whole_response_as_before() {
        for arguments in [
            json!({ "api_plugin_slug": "p", "endpoint_path": "/x" }),
            json!({ "api_plugin_slug": "p", "endpoint_path": "/x", "extract": null }),
        ] {
            assert!(api_call_request(&arguments).unwrap().extract.is_none());
        }
        let error = api_call_request(&json!({ "endpoint_path": "/x" })).unwrap_err();
        assert!(error.contains("api_plugin_slug"), "{error}");
    }

    #[test]
    fn api_call_accepts_the_extract_spellings_a_local_model_writes() {
        // The object the broker documents, with its optional fields.
        let object = api_call_extract(&json!({
            "extract": { "path": "$.items", "fallback": [], "fail_on_empty": false }
        }))
        .unwrap()
        .unwrap();
        assert_eq!(object.path, "$.items");
        assert_eq!(object.fallback, Some(json!([])));
        assert!(!object.fail_on_empty);

        // The bare JSONPath, which is what a small model reaches for.
        let bare = api_call_extract(&json!({ "extract": "$.items[*].id" }))
            .unwrap()
            .unwrap();
        assert_eq!(bare.path, "$.items[*].id");
        assert!(bare.fail_on_empty);
    }

    #[test]
    fn a_malformed_extract_is_refused_with_the_spelling_to_use() {
        for arguments in [
            json!({ "extract": {} }),
            json!({ "extract": { "path": "" } }),
            json!({ "extract": "   " }),
            json!({ "extract": 12 }),
            json!({ "extract": ["$.a"] }),
        ] {
            let error = api_call_extract(&arguments).expect_err(&arguments.to_string());
            assert!(
                error.contains("\"path\"") && error.contains("$.data"),
                "the refusal must show a working extract: {error}"
            );
        }
        // And it is refused before the call, so nothing is sent for it.
        let error = api_call_request(&json!({
            "api_plugin_slug": "p",
            "endpoint_path": "/x",
            "extract": 12,
        }))
        .unwrap_err();
        assert!(error.contains("extract"), "{error}");
    }

    #[test]
    fn idempotency_digest_is_fixed_width_lowercase_hex() {
        let digest = Sha256::digest(b"disc\0explicit\0one-logical-task");
        let encoded = hex_digest(&digest);
        assert_eq!(encoded.len(), 64);
        assert!(encoded.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(encoded, encoded.to_ascii_lowercase());
    }

    #[test]
    fn catalogue_explains_model_selection_review_and_branch_defaults() {
        let catalogue = orchestration_tool_catalogue();
        let function = |name: &str| {
            &catalogue
                .iter()
                .find(|tool| tool["function"]["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"))["function"]
        };
        let models = function("model_list")["description"].as_str().unwrap();
        assert!(models.contains("before choosing a model"));
        let review = function("review_request")["description"].as_str().unwrap();
        for field in ["head", "reviewers", "review_id"] {
            assert!(review.contains(field), "missing {field} in {review}");
        }
        assert!(review.contains("masked diff") && review.contains("files"));
        let base = &function("task_exec_launch")["parameters"]["properties"]["base_rev"];
        assert!(base["description"]
            .as_str()
            .unwrap()
            .contains("no fallback to `main`"));
    }

    #[test]
    fn orchestration_catalogue_exposes_local_delegation_policy() {
        let catalogue = orchestration_tool_catalogue();
        let description = |tool_name: &str| {
            catalogue
                .iter()
                .find(|tool| tool["function"]["name"] == tool_name)
                .and_then(|tool| tool["function"]["description"].as_str())
                .unwrap_or_else(|| panic!("{tool_name} must exist in catalogue"))
        };
        // Said once: a launch follows a preflight, and names it.
        assert!(description("task_exec_launch").contains("local model: task_exec_prepare"));
        {
            let tool_name = "task_exec_prepare";
            let description = description(tool_name);
            for invariant in [
                "A local model takes one atomic unit only",
                "explicit scope",
                "principal-owned mechanical validations",
                "trust or protocol boundaries",
                "concurrency",
                "migrations",
                "architecture",
                "cross-cutting parity",
                "principal reviews the delivered SHA",
                "runs its validations",
                "at most one targeted local rework",
                "reassign to a stronger worker",
            ] {
                assert!(
                    description.contains(invariant),
                    "{tool_name} description must contain {invariant:?}"
                );
            }
        }
    }

    // ── the catalogue in tiers ──

    fn names(catalogue: &[Value]) -> std::collections::HashSet<String> {
        catalogue
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .map(str::to_string)
            .collect()
    }

    /// Omitting the discussion id must read the executor room, and the schema must say so.
    #[test]
    fn an_agent_can_ask_for_its_own_room_without_knowing_its_id() {
        let disc_read = full_discussion_catalogue()
            .into_iter()
            .find(|tool| tool["function"]["name"] == "disc_read")
            .expect("disc_read is declared");
        let function = &disc_read["function"];
        assert_eq!(
            function["parameters"]["required"],
            serde_json::json!([]),
            "requiring an id it cannot know makes the tool unusable on its own room"
        );
        let description = function["description"].as_str().unwrap_or_default();
        assert!(
            description.contains("Omit `discussion_id` to re-read THIS one"),
            "say that omitting it reads this room: {description}"
        );
        assert!(
            description.contains("shortened"),
            "name what it is for, or it reads as a way to snoop on other rooms: {description}"
        );
    }

    #[test]
    fn every_tool_is_either_in_the_core_or_in_exactly_one_family() {
        let full = names(&full_discussion_catalogue());
        let core = names(&tiered(full_discussion_catalogue()));
        let mut in_families: Vec<&str> = Vec::new();
        for (_, _, tools) in TOOL_FAMILIES {
            in_families.extend(*tools);
        }
        for (index, tool) in in_families.iter().enumerate() {
            assert!(
                full.contains(*tool),
                "family names `{tool}`, which the catalogue does not declare"
            );
            assert!(
                !in_families[index + 1..].contains(tool),
                "`{tool}` is in two families"
            );
        }
        // Nothing may fall between the two: a capability declared nowhere is
        // a capability an agent can never reach.
        for tool in &full {
            assert!(
                core.contains(tool) || in_families.contains(&tool.as_str()),
                "`{tool}` is neither in the core nor in a family"
            );
        }
        assert_eq!(
            core.len(),
            full.len() - in_families.len() + 1,
            "plus tools_load"
        );
        assert!(core.contains("tools_load"));
    }

    #[test]
    fn discovery_tools_stay_in_the_core() {
        let core = names(&tiered(full_discussion_catalogue()));
        // Provider discovery must not require a preliminary family load.
        for tool in [
            "agent_list",
            "plan_get",
            "task_list",
            "api_call",
            "mcp_list",
            "read_file",
            "search_text",
            "web_fetch",
            "tool_manual",
            "tools_load",
        ] {
            assert!(
                core.contains(tool),
                "`{tool}` must be declared from the start"
            );
        }
    }

    #[test]
    fn the_index_names_every_family_and_the_tools_it_brings() {
        let declaration = tools_load_declaration();
        let description = declaration["function"]["description"].as_str().unwrap();
        let options = declaration["function"]["parameters"]["properties"]["family"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>();
        for (family, what, tools) in TOOL_FAMILIES {
            assert!(options.contains(family), "`{family}` is not selectable");
            assert!(description.contains(family), "the index omits `{family}`");
            // A family that only says what it is for sent a 12B model looking
            // elsewhere; naming its tools is what stopped that.
            assert!(
                tools.iter().any(|tool| what.contains(tool)),
                "`{family}` names none of its tools: {what}"
            );
        }
    }

    #[test]
    fn a_family_answers_with_its_declarations_and_what_each_one_does() {
        let declarations = declarations_for_family("media");
        assert_eq!(
            names(&declarations),
            [
                "media_generate",
                "media_job_status",
                "media_workflow_get",
                "media_workflow_save",
            ]
            .into_iter()
            .map(str::to_string)
            .collect()
        );
        assert!(declarations_for_family("nope").is_empty());
        let summary = first_sentence(
            "Generate an image or a video. The rest of the description explains the envelope.",
        );
        assert_eq!(summary, "Generate an image or a video.");
    }

    /// A room `room` in project `p` whose plan holds one task per
    /// `(title, status)`, in that order; returns the tasks' references.
    async fn planning_room(tasks: Vec<(String, &'static str)>) -> (AppState, Vec<String>) {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let references = db
            .with_conn(move |conn| {
                conn.execute("INSERT INTO projects (id,name,path,created_at,updated_at) VALUES ('p','p','p','2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')", [])?;
                conn.execute("INSERT INTO discussions (id,title,project_id,created_at,updated_at) VALUES ('room','room','p','2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')", [])?;
                let mut references = Vec::new();
                for (title, status) in tasks {
                    let request: CreatePlanningTaskRequest = serde_json::from_value(json!({
                        "title": title,
                        "status": status,
                        "description": "Initial description.",
                        "project_ids": ["p"],
                        "discussion_id": "room",
                    }))?;
                    let task = crate::db::planning::create_task(conn, &request)?;
                    references.push(task.summary.reference);
                }
                Ok(references)
            })
            .await
            .unwrap();
        let state = crate::AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        (state, references)
    }

    fn room_agent(state: &AppState) -> std::sync::Arc<dyn ToolExecutor> {
        KronnToolExecutor::arc(
            state.clone(),
            Some("room".into()),
            AgentType::Ollama,
            None,
            None,
        )
    }

    async fn tool(executor: &dyn ToolExecutor, name: &str, arguments: Value) -> ToolOutcome {
        executor
            .execute(&ToolCall {
                id: name.into(),
                name: name.into(),
                arguments,
            })
            .await
    }

    #[tokio::test]
    async fn twelve_wakes_in_one_turn_leave_one_pending_until_the_turn_finishes() {
        let (state, _) = planning_room(Vec::new()).await;
        state.db.with_conn(|conn| {
            use crate::db::agent_dispatch::{enqueue, NewAgentDispatchJob};
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO messages (id,discussion_id,role,content,timestamp,sort_order,received_at)
                 VALUES ('ask','room','User','check',?1,1,?1)",
                [&now],
            )?;
            enqueue(conn, NewAgentDispatchJob {
                id: "turn",
                discussion_id: "room",
                trigger_message_id: "ask",
                trigger_sort_order: 1,
                dedupe_key: "turn:ask",
                agent_override: Some(&AgentType::Ollama),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            })?;
            conn.execute("UPDATE agent_dispatch_jobs SET status='Running' WHERE id='turn'", [])?;
            Ok(())
        }).await.unwrap();
        let exec = KronnToolExecutor::arc(
            state.clone(),
            Some("room".into()),
            AgentType::Ollama,
            Some("ask".into()),
            Some("turn".into()),
        );
        let mut first = Value::Null;
        for n in 1..=12 {
            // Even a key resembling a media notification is an explicit timer.
            let key = if n <= 2 {
                "media-wake:local".to_owned()
            } else {
                format!("job-v{n}")
            };
            let wake = tool(
                exec.as_ref(),
                "agent_schedule_wake",
                json!({
                    "reason": format!("check {n}"), "dedupe_key": key, "delay_seconds": n
                }),
            )
            .await;
            assert!(wake.ok, "{}", wake.content);
            if n == 1 {
                first = wake.content;
                state
                    .db
                    .with_conn(|conn| {
                        conn.execute(
                            "UPDATE agent_resume_jobs SET scheduled_at='2000-01-01T00:00:00Z'",
                            [],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            } else {
                assert_eq!(wake.content["id"], first["id"]);
                assert_eq!(wake.content["reason"], "check 1");
                assert_eq!(wake.content["reused"], true);
            }
        }
        let id = first["id"].as_str().unwrap().to_owned();
        state
            .db
            .with_conn(move |conn| {
                use crate::db::agent_jobs;
                assert_eq!(agent_jobs::list_for_discussion(conn, "room")?.len(), 1);
                assert!(agent_jobs::list_runnable_ids(conn, 32)?.is_empty());
                assert!(agent_jobs::claim(conn, &id)?.is_none());
                assert!(crate::db::agent_dispatch::mark_completed(conn, "turn")?);
                assert_eq!(agent_jobs::list_runnable_ids(conn, 32)?, [id]);
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn edit_task(state: &AppState, reference: &str, fields: Value) {
        let reference = reference.to_owned();
        state
            .db
            .with_conn(move |conn| {
                let request: UpdatePlanningTaskRequest = serde_json::from_value(fields)?;
                crate::db::planning::update_task(conn, &reference, &request)?;
                Ok(())
            })
            .await
            .unwrap();
    }

    /// KT-2681 — a prompt that names a tool costs the agent a refused call.
    #[tokio::test]
    async fn an_http_agent_is_only_told_about_tools_it_has() {
        let (state, _) = planning_room(Vec::new()).await;
        let room = state
            .db
            .with_conn(|conn| {
                for index in 0..4 {
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, sort_order, timestamp)
                         VALUES (?1, 'room', 'User', 'Look at this', ?1, '2026-11-26T00:00:00Z')",
                        [index],
                    )?;
                }
                Ok(crate::db::discussions::get_discussion(conn, "room")?.unwrap())
            })
            .await
            .unwrap();
        assert_eq!(room.messages.len(), 4);
        let declared: Vec<String> = full_discussion_catalogue()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect();
        let families: Vec<&str> = declared
            .iter()
            .filter_map(|name| name.split_once('_').map(|(family, _)| family))
            .collect();
        for language in ["fr", "en", "es", "zh"] {
            for turns in [1, 4] {
                let mut disc = room.clone();
                disc.language = language.into();
                disc.messages.truncate(turns);
                let prompt =
                    crate::api::disc_prompts::build_agent_prompt(&disc, &AgentType::LiteLlm, 0);
                // `name` or `name(...)`: what an agent reads as a tool.
                for code in prompt.split('`').skip(1).step_by(2) {
                    let name = code.split('(').next().unwrap_or_default();
                    let is_tool = name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                        && name.split_once('_').is_some_and(|(family, rest)| {
                            !rest.is_empty() && families.contains(&family)
                        });
                    assert!(
                        !is_tool || declared.iter().any(|known| known == name),
                        "[{language}, {turns}] names `{name}`, which it does not have"
                    );
                }
            }
        }
    }

    /// KT-2681 — a project can hold a thousand rooms: a page of them, by title.
    #[tokio::test]
    async fn disc_list_answers_a_page_and_searches_titles() {
        let (state, _) = planning_room(Vec::new()).await;
        state
            .db
            .with_conn(|conn| {
                for index in 0..30 {
                    conn.execute(
                        "INSERT INTO discussions (id, title, project_id, created_at, updated_at)
                         SELECT 'page-' || ?1, 'Release NOTES ' || ?1, project_id, created_at,
                             updated_at FROM discussions WHERE id = 'room'",
                        [index],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let agent = room_agent(&state);
        let page = tool(agent.as_ref(), "disc_list", json!({})).await;
        assert_eq!(page.content["shown"], 20, "{}", page.content);
        assert!(page.content["total"].as_u64().unwrap() >= 30);
        let found = tool(
            agent.as_ref(),
            "disc_list",
            json!({"query": "notes release 29", "limit": "5"}),
        )
        .await;
        assert_eq!(found.content["total"], 1, "{}", found.content);
        assert_eq!(found.content["discussions"][0]["discussion_id"], "page-29");
    }

    /// KT-1984 — `task_get` names the fields each past edit changed without
    /// their bodies; `full_events: true` returns the bodies.
    #[tokio::test]
    async fn task_get_names_the_changed_fields_and_returns_bodies_only_when_asked() {
        let (state, references) = planning_room(vec![("Edited task".to_string(), "todo")]).await;
        let reference = references[0].as_str();
        edit_task(
            &state,
            reference,
            json!({"description": "BODY-MARKER second description", "priority": "high"}),
        )
        .await;
        let agent = room_agent(&state);

        let brief = tool(agent.as_ref(), "task_get", json!({"task_id": reference})).await;
        assert!(brief.ok, "{}", brief.content);
        assert_eq!(
            brief.content["description"],
            "BODY-MARKER second description"
        );
        assert_eq!(
            brief.content.to_string().matches("BODY-MARKER").count(),
            1,
            "the description comes once, not again inside the history"
        );
        let events = brief.content["events"].as_array().unwrap();
        assert!(events.iter().all(|event| event.get("changes").is_none()));
        let updated = events
            .iter()
            .find(|event| event["action"] == "updated")
            .expect("the edit is listed");
        assert_eq!(updated["changed"], json!(["description", "priority"]));
        assert!(updated["id"].is_string() && updated["created_at"].is_string());
        assert!(updated.get("actor_kind").is_some());
        assert_eq!(brief.content["events_omitted"], json!(0));
        assert!(brief.content["omitted"]
            .as_str()
            .unwrap()
            .contains("full_events: true"));

        let full = tool(
            agent.as_ref(),
            "task_get",
            json!({"task_id": reference, "full_events": true}),
        )
        .await;
        assert!(full.ok, "{}", full.content);
        let updated = full.content["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["action"] == "updated")
            .expect("the edit is listed");
        assert_eq!(
            updated["changes"]["description"],
            "BODY-MARKER second description"
        );
        assert!(full.content.get("omitted").is_none());
    }

    /// KT-1984 — a task with more events than the cap lists the latest ones
    /// and states how many older ones it left out.
    #[tokio::test]
    async fn task_get_caps_the_history_and_states_the_count_left_out() {
        let cap = crate::api::planning::TASK_EVENTS_BRIEF_CAP;
        let (state, references) = planning_room(vec![("Often edited".to_string(), "todo")]).await;
        let reference = references[0].as_str();
        for round in 0..cap + 5 {
            edit_task(
                &state,
                reference,
                json!({"title": format!("Often edited {round}")}),
            )
            .await;
        }
        let agent = room_agent(&state);

        let full = tool(
            agent.as_ref(),
            "task_get",
            json!({"task_id": reference, "full_events": true}),
        )
        .await;
        let history = full.content["events"].as_array().unwrap();
        assert!(history.len() > cap, "{} events", history.len());

        let brief = tool(agent.as_ref(), "task_get", json!({"task_id": reference})).await;
        let events = brief.content["events"].as_array().unwrap();
        assert_eq!(events.len(), cap);
        assert_eq!(events[0]["id"], history[0]["id"], "newest first");
        let left_out = history.len() - cap;
        assert_eq!(brief.content["events_omitted"], json!(left_out));
        assert!(brief.content["omitted"]
            .as_str()
            .unwrap()
            .contains(&format!("the {left_out} oldest events")));
    }

    /// KT-2110 — a room of 200 linked tasks answers within the byte budget:
    /// every task in progress is there, what was left out is counted per
    /// status and the `task_list` call that lists it is given.
    #[tokio::test]
    async fn plan_get_bounds_a_200_task_room_and_says_what_it_left_out() {
        let tasks: Vec<(String, &'static str)> = (0..200)
            .map(|index| {
                let status = match index % 20 {
                    0 => "in_progress",
                    1..=11 => "todo",
                    12..=15 => "idea",
                    _ => "done",
                };
                let title =
                    format!("Task {index:03} of a large room, titled the way people title work");
                (title, status)
            })
            .collect();
        let (state, references) = planning_room(tasks.clone()).await;
        let agent = room_agent(&state);

        let plan = tool(agent.as_ref(), "plan_get", json!({})).await;
        assert!(plan.ok, "{}", plan.content);
        let bytes = plan.content.to_string().len();
        assert!(
            bytes <= crate::api::planning::PLAN_COMPACT_MAX_BYTES,
            "{bytes} B"
        );
        let rows = plan.content["tasks"].as_array().unwrap();
        let shown: Vec<&str> = rows
            .iter()
            .map(|row| row["reference"].as_str().unwrap())
            .collect();
        for (reference, (_, status)) in references.iter().zip(&tasks) {
            if *status == "in_progress" {
                assert!(
                    shown.contains(&reference.as_str()),
                    "{reference} is in progress and missing"
                );
            }
        }
        // Work under way comes before what can be picked up.
        let last_in_progress = rows
            .iter()
            .rposition(|row| row["status"] == "in_progress")
            .unwrap();
        let first_todo = rows.iter().position(|row| row["status"] == "todo").unwrap();
        assert!(last_in_progress < first_todo);
        assert!(rows.iter().all(|row| row.get("id").is_none()));

        let left_out = 200 - rows.len();
        assert!(left_out > 0, "200 rows cannot fit the budget");
        assert_eq!(plan.content["complete"], false);
        assert_eq!(plan.content["total"], json!(200));
        assert_eq!(plan.content["shown"], json!(rows.len()));
        let omitted = &plan.content["omitted"];
        assert_eq!(omitted["count"], json!(left_out));
        let by_status = omitted["by_status"].as_object().unwrap();
        assert_eq!(
            by_status.values().filter_map(Value::as_u64).sum::<u64>(),
            left_out as u64
        );
        assert!(by_status.get("in_progress").is_none());
        assert_eq!(by_status["idea"], json!(40));
        assert_eq!(by_status["done"], json!(40));
        let list_with = omitted["list_with"].as_str().unwrap();
        assert!(
            list_with.starts_with("task_list({discussion_id: \"room\", status: "),
            "{list_with}"
        );
        assert!(list_with.contains("cursor"), "{list_with}");
    }

    /// KT-2110 — a task under way is shown even when its link to the room is
    /// placed "later": the status says more than the placement.
    #[tokio::test]
    async fn plan_get_shows_a_task_under_way_that_is_placed_later() {
        let mut tasks: Vec<(String, &'static str)> = (0..199)
            .map(|index| {
                let title =
                    format!("Task {index:03} of a large room, titled the way people title work");
                (title, "todo")
            })
            .collect();
        tasks.push(("Started, then placed later".to_string(), "in_progress"));
        let (state, references) = planning_room(tasks).await;
        let started = references.last().unwrap().clone();
        state
            .db
            .with_conn(|conn| {
                let moved = conn.execute(
                    "UPDATE planning_task_discussions SET placement = 'later'
                     WHERE task_id = (SELECT id FROM planning_tasks WHERE status = 'in_progress')",
                    [],
                )?;
                assert_eq!(moved, 1);
                Ok(())
            })
            .await
            .unwrap();
        let agent = room_agent(&state);

        let plan = tool(agent.as_ref(), "plan_get", json!({})).await;
        assert!(plan.ok, "{}", plan.content);
        assert_eq!(plan.content["complete"], false);
        let rows = plan.content["tasks"].as_array().unwrap();
        assert!(
            rows.iter().any(|row| row["reference"] == json!(started)),
            "{started} is in progress and missing"
        );
        assert!(plan.content["omitted"]["by_status"]
            .get("in_progress")
            .is_none());
    }

    /// KT-2110 — a small room is returned complete, in the same compact rows:
    /// by reference, with no UUID, date, rank, project or discussion ids.
    #[tokio::test]
    async fn plan_get_returns_a_small_room_complete_in_compact_rows() {
        let (state, references) = planning_room(vec![
            ("Objective".to_string(), "todo"),
            ("Under way".to_string(), "in_progress"),
            ("Waits for the objective".to_string(), "todo"),
            ("An idea".to_string(), "idea"),
            ("Finished".to_string(), "done"),
        ])
        .await;
        {
            let (objective, waiting) = (references[0].clone(), references[2].clone());
            state
                .db
                .with_conn(move |conn| {
                    let primary: LinkPlanningDiscussionRequest = serde_json::from_value(
                        json!({"discussion_id": "room", "is_primary": true}),
                    )?;
                    crate::db::planning::link_discussion(conn, &objective, &primary)?;
                    let blocker: AddPlanningBlockerRequest =
                        serde_json::from_value(json!({"blocker_task_id": objective}))?;
                    crate::db::planning::add_blocker(conn, &waiting, &blocker)?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        let agent = room_agent(&state);

        let plan = tool(agent.as_ref(), "plan_get", json!({})).await;
        assert!(plan.ok, "{}", plan.content);
        assert_eq!(plan.content["complete"], true);
        assert!(plan.content.get("omitted").is_none());
        assert_eq!(plan.content["primary_objective"], references[0].as_str());
        let rows = plan.content["tasks"].as_array().unwrap();
        // The objective, work under way, what waits, the idea, finished work.
        let order: Vec<&str> = rows
            .iter()
            .map(|row| row["reference"].as_str().unwrap())
            .collect();
        assert_eq!(
            order,
            references.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert_eq!(rows[0]["is_primary"], true);
        assert_eq!(rows[0]["actionable"], true);
        assert!(rows[1].get("is_primary").is_none());
        assert!(rows[1].get("blocker_count").is_none());
        assert_eq!(rows[2]["actionable"], false);
        assert_eq!(rows[2]["blocker_count"], json!(1));
        assert_eq!(rows[2]["blockers"], json!([references[0]]));
        for row in rows {
            let row = row.as_object().unwrap();
            for kept in ["reference", "title", "status", "priority", "actionable"] {
                assert!(row.contains_key(kept), "`{kept}` is missing: {row:?}");
            }
            for dropped in [
                "id",
                "task",
                "rank",
                "position",
                "created_at",
                "updated_at",
                "project_ids",
                "discussion_ids",
                "tags",
                "parent_title",
            ] {
                assert!(!row.contains_key(dropped), "`{dropped}` is in a row");
            }
        }
    }
}

inventory::submit! {
    crate::core::uplink_state::WorkflowRoomTools(KronnToolExecutor::workflow_room_arc)
}

/// Only rooms can select a second repository. Workers keep their single
/// worktree and their existing delivery contract.
fn room_workspace_tool_catalogue() -> Vec<Value> {
    let mut tools = workspace_tool_catalogue();
    if let Some(commit) = tools
        .iter_mut()
        .find(|t| t["function"]["name"] == "git_commit")
    {
        let function = &mut commit["function"];
        function["description"] = json!("Commit named changes locally. One call per repository. Set path to the repository returned by git_status and files to its changed names.");
        let fields = &mut function["parameters"]["properties"];
        fields["path"] = json!({"type": "string", "description": "Absolute repository root, as for git_status. Defaults to the primary project."});
        fields["files"]["description"] =
            json!("Paths relative to path, or absolute paths in one writable repository.");
    }
    tools
}

fn loadable_declarations() -> Vec<Value> {
    TOOL_FAMILIES
        .iter()
        .flat_map(|(family, _, _)| declarations_for_family(family))
        .collect()
}
inventory::submit! { crate::core::uplink::LoadableToolDeclarations(loadable_declarations) }
inventory::submit! {
    crate::core::uplink_state::WorkflowTestTools(KronnToolExecutor::workflow_test_arc)
}
