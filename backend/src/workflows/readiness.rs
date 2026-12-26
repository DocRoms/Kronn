//! Whether a saved workflow can start (KT-1138): every refusal Kronn can tell
//! before a run, read from the runtime's own validators, across the workflow,
//! its sub-workflows and every rollback chain. Read-only: it never approves,
//! rewrites or clears anything.

mod routed_data;

use std::collections::{HashMap, HashSet};

use super::doctrine_warnings::{self, ConfiguredApi};
use crate::models::{
    AgentType, BlockedQuickExec, ExternalApiConnection, QuickExec, StepType, Workflow,
    WorkflowBlocker, WorkflowBlockerKind, WorkflowReadiness, WorkflowStep, WorkflowWarning,
    WorkflowWarningKind,
};

const HUMAN_APPROVAL_ACTION: &str = "Ask a human to review and approve this line in the \
     workflow editor. An agent cannot approve it: never rewrite the line to dodge the approval.";
const QUICK_EXEC_APPROVAL_ACTION: &str = "Ask a human to approve this saved Quick Exec, from \
     the workflow page or the Quick Exec's own form. An agent cannot approve it: never rewrite \
     the line to dodge the approval.";
/// KT-2212 round 11: a stored command (a saved Quick Exec, an Exec step, its
/// setup or an inline source) the save rules now refuse.
pub const STALE_COMMAND_REASON: &str = "stale_command";
/// KT-2212 round 13: a step a level approved before the rule that a level
/// never approves (an argument names a program, a runtime client).
pub const LEVEL_NEVER_APPROVES_REASON: &str = "level_never_approves";
/// KT-2212 round 14 (N4): the action a human takes on such a step.
const LEVEL_STEP_APPROVAL_ACTION: &str = "Demandez à une personne de cliquer sur « Approuver » dans la page du workflow. Son accord remplace celui du niveau de confiance. Un agent ne peut pas donner cet accord. Ne modifiez jamais la commande pour contourner cette vérification.";
const STALE_QUICK_EXEC_ACTION: &str = "Edit the Quick Exec line to run the program directly \
     (for a time limit, use its timeout field instead of `timeout`). No activation runs the \
     line as stored.";
const STALE_SOURCE_ACTION: &str = "Modifiez la source intégrée de l’étape pour lancer directement le programme. Réglez la durée dans le champ prévu. Même approuvée, la commande actuelle ne peut pas être exécutée.";
const STALE_STEP_ACTION: &str = "Modifiez l’étape Exec pour lancer directement le programme. Réglez la durée avec `exec_timeout_secs`. Même approuvée, la commande actuelle ne peut pas être exécutée.";
const SCRIPT_APPROVAL_ACTION: &str = "Demandez à une personne d’ouvrir et d’enregistrer l’étape dans l’éditeur pour approuver le contenu actuel du script. Un agent ne peut pas fixer son empreinte.";

const REPOSITORY_APPROVAL_ACTION: &str = "Ask a human to approve the workflow in the \
     project's repository resources: it was imported from the repository and its current \
     content is not approved. An agent cannot approve it.";
/// KT-2339 — the blocker reasons, the save and launch refusal codes and the
/// causes a schedule is paused for share these names.
pub use crate::models::launch_refusal::{
    CHILD_DISABLED as CHILD_DISABLED_REASON, FOREACH_NEEDS_PROJECT as FOREACH_NEEDS_PROJECT_REASON,
    FOREACH_NEEDS_WORKTREE as FOREACH_NEEDS_WORKTREE_REASON,
};
const RETRY_CHECK_ACTION: &str =
    "Retry the check (workflow_validate); do not report the workflow as ready.";
/// KT-2223 — a SubWorkflow foreach whose child runs in another project.
pub const FOREACH_CHILD_OTHER_PROJECT_REASON: &str = "sub_workflow_foreach_child_other_project";

/// KT-2652 — a step runs approved scripts where no run folder can hold their copy.
pub const SCRIPTS_NEED_RUN_FOLDER_REASON: &str = "scripts_need_run_folder";

/// Whether `step` fails because its approved scripts have no run folder to be
/// copied to. Windows requires a local path without reparse points.
pub fn scripts_without_run_folder(step: &WorkflowStep, run_folders: bool) -> bool {
    !run_folders && step.step_type == StepType::Exec && !step.exec_script_files.is_empty()
}

/// No creation during readiness. A missing folder can be created on the
/// first run, while a junction or an unsupported volume must be refused.
fn run_folder_available() -> bool {
    #[cfg(windows)]
    {
        use crate::core::run_dirs;
        run_dirs::root().is_some_and(|root| run_dirs::open_root(&root, false).is_ok())
    }
    #[cfg(not(windows))]
    {
        crate::core::rooted_fd::SUPPORTED
    }
}

/// The repository-import gate's refusal of one workflow, as the run applies
/// it: `Ok(None)` when it may start, `Ok(Some(_))` with the run's message when
/// a human approval is missing, `Err(_)` when the check itself failed.
pub type ApprovalCheck<'a> = dyn FnMut(&Workflow) -> Result<Option<String>, String> + 'a;

/// The readiness of `root` without the repository-import approval gate,
/// which needs the database: production callers use [`assess_in_db`].
/// Sub-workflows resolve through `workflows` (`root` need not be in it).
pub fn assess(root: &Workflow, workflows: &HashMap<String, Workflow>) -> WorkflowReadiness {
    assess_full(root, workflows, &HashMap::new(), None, &mut |_| Ok(None))
}

/// [`assess`] that also reads the saved Quick Execs CollectApiData sources run
/// by id (KT-1398): a line awaiting a human's approval there is a blocker too.
pub fn assess_with(
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
    quick_execs: &HashMap<String, QuickExec>,
) -> WorkflowReadiness {
    assess_full(root, workflows, quick_execs, None, &mut |_| Ok(None))
}

/// [`assess`] with the approval gate read through `approval`.
pub fn assess_with_approvals(
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
    approval: &mut ApprovalCheck<'_>,
) -> WorkflowReadiness {
    assess_full(root, workflows, &HashMap::new(), None, approval)
}

/// The decision models a Decide step may name as its own (KT-1697).
#[derive(Debug, Clone, Default)]
pub struct DecisionModels {
    /// The decision models Ollama's catalogue lists as available.
    pub installed: HashSet<String>,
    /// Connection id -> its `decision_model`, for the connections whose
    /// provider serves decisions through a documented contract.
    pub connections: HashMap<String, String>,
}

/// [`assess`] that also knows which decision models Ollama has installed and
/// which connections serve one (KT-1697), so a Decide step on a model that is
/// gone is flagged.
pub fn assess_with_decision_models(
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
    decision_models: &DecisionModels,
) -> WorkflowReadiness {
    assess_full(
        root,
        workflows,
        &HashMap::new(),
        Some(decision_models),
        &mut |_| Ok(None),
    )
}

/// The decision models Ollama's catalogue lists as available and the callable
/// ones of the connections, or `None` when either cannot be read (the model
/// check is then skipped, never guessed).
pub(crate) fn installed_decision_models(conn: &rusqlite::Connection) -> Option<DecisionModels> {
    let target = crate::db::model_catalog::agent_runtime_target_id(&AgentType::Ollama);
    let entries = crate::db::model_catalog::list_for_target(conn, &target).ok()?;
    let installed = entries
        .into_iter()
        .filter(|entry| {
            entry.availability == crate::models::ModelAvailability::Available
                && entry.capabilities.iter().any(|c| c == "decision")
        })
        .map(|entry| entry.model_id)
        .collect();
    let connections = crate::db::external_api_connections::list(conn)
        .ok()?
        .iter()
        .filter_map(|connection| {
            super::decide_step::callable_decision_model(connection)
                .map(|model| (connection.id.clone(), model.to_string()))
        })
        .collect();
    Some(DecisionModels {
        installed,
        connections,
    })
}

/// [`assess`] plus the repository-import approval gate the run checks before
/// its first step and the saved Quick Execs, against the database the run reads.
pub fn assess_in_db(
    conn: &rusqlite::Connection,
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
) -> WorkflowReadiness {
    let quick_execs = match crate::db::quick_execs::list_quick_execs(conn) {
        Ok(rows) => rows
            .into_iter()
            .map(|exec| (exec.id.clone(), exec))
            .collect(),
        Err(error) => return collection_failure(root, &format!("Quick Execs: {error}")),
    };
    // KT-1216: the plugins an Exec could bypass. A failed read only drops that
    // one advisory check: it is never a blocker.
    let apis = configured_apis(conn).unwrap_or_default();
    let decision_models = installed_decision_models(conn);
    // KT-2032: the named connections the steps pair with an agent.
    let connections: HashMap<String, ExternalApiConnection> =
        match crate::db::external_api_connections::list(conn) {
            Ok(rows) => rows.into_iter().map(|c| (c.id.clone(), c)).collect(),
            Err(error) => return collection_failure(root, &format!("Connections: {error}")),
        };
    // KT-2451 — a native step agent starts only at Accès complet: its level in
    // a run of this workflow, read as the step reads it.
    let native_full = |wf: &Workflow, agent: &AgentType| {
        let origin = crate::db::trust::TrustOrigin {
            workflow_id: Some(wf.id.clone()),
            ..crate::db::trust::TrustOrigin::default()
        };
        let switch = crate::core::config::saved_full_access(agent);
        crate::core::access_launch::step_runs_unconfined(conn, &origin, agent, switch)
            .unwrap_or(false)
    };
    let unavailable_model = |step: &WorkflowStep| unavailable_model(conn, &connections, step);
    walk_all(
        root,
        Sources {
            native_full: Some(&native_full),
            workflows,
            quick_execs: &quick_execs,
            apis: &apis,
            decision_models: decision_models.as_ref(),
            connections: Some(&connections),
            unavailable_model: Some(&unavailable_model),
        },
        &mut |wf| repository_approval_refusal(conn, wf),
    )
}

/// KT-2058 — why the catalogue refuses the model `step` would run on, read as
/// its launch reads it. A catalogue that cannot be read refuses nothing.
fn unavailable_model(
    conn: &rusqlite::Connection,
    connections: &HashMap<String, ExternalApiConnection>,
    step: &WorkflowStep,
) -> Option<UnavailableModel> {
    use crate::db::model_catalog::{agent_runtime_target_id, http_runtime_target_id};
    let named = super::steps::step_connection_id(step);
    // A connection that is gone has its own blocker.
    let connection = match named {
        Some(id) => Some(connections.get(id)?.clone()),
        None => crate::db::external_api_connections::legacy_connection_for_agent(conn, &step.agent)
            .ok()?,
    };
    let target = connection.as_ref().map_or_else(
        || agent_runtime_target_id(&step.agent),
        |connection| http_runtime_target_id(&connection.id),
    );
    let tier = step
        .agent_settings
        .as_ref()
        .and_then(|settings| settings.tier)
        .unwrap_or_default();
    let model = super::steps::step_model_override(step, connection.as_ref());
    let failure = crate::core::model_catalog::known_unavailable_model(
        conn,
        &target,
        &step.agent,
        tier,
        model.as_deref(),
    )
    .ok()??;
    Some(UnavailableModel {
        model: failure.model_id.clone().unwrap_or_default(),
        on: connection.map_or_else(
            || crate::agents::runner::agent_settings_label(&step.agent).to_string(),
            |connection| connection.display_name,
        ),
        why: failure.detail.clone(),
    })
}

/// A model the catalogue knows unavailable, where, and its reason.
struct UnavailableModel {
    model: String,
    on: String,
    why: String,
}

type ModelCheck<'a> = &'a dyn Fn(&WorkflowStep) -> Option<UnavailableModel>;

/// KT-2451 — whether `agent` runs at Accès complet in a run of `workflow`.
pub type NativeLevel<'a> = &'a dyn Fn(&Workflow, &AgentType) -> bool;

/// What a check reads besides the workflow itself.
struct Sources<'a> {
    /// The level of a native step agent; `None` = not read, no level check.
    native_full: Option<NativeLevel<'a>>,
    workflows: &'a HashMap<String, Workflow>,
    quick_execs: &'a HashMap<String, QuickExec>,
    apis: &'a [ConfiguredApi],
    decision_models: Option<&'a DecisionModels>,
    /// The stored named connections; `None` = not read, no pair check.
    connections: Option<&'a HashMap<String, ExternalApiConnection>>,
    /// The model check of an Agent step; `None` = catalogue not read, no check.
    unavailable_model: Option<ModelCheck<'a>>,
}

/// The API plugins with at least one saved configuration, by the host their
/// base URL serves (KT-1216).
pub(crate) fn configured_apis(conn: &rusqlite::Connection) -> anyhow::Result<Vec<ConfiguredApi>> {
    let configured: std::collections::HashSet<String> = crate::db::mcps::list_configs(conn)?
        .into_iter()
        .map(|config| config.server_id)
        .collect();
    Ok(crate::db::mcps::list_servers(conn)?
        .into_iter()
        .filter(|server| configured.contains(&server.id))
        .filter_map(|server| {
            let spec = server.api_spec.as_ref()?;
            ConfiguredApi::from_base_url(&server.name, &spec.base_url)
        })
        .collect())
}

/// The run's own gate (`workflow_execution_refusal`, which the runner's
/// `ensure_workflow_execution_approved` wraps), skipped without rendering for
/// a workflow that was never imported from a repository. A failed check (the
/// alignment, the approval or the rendering could not be read) is `Err(_)`,
/// never a missing approval.
pub(crate) fn repository_approval_refusal(
    conn: &rusqlite::Connection,
    wf: &Workflow,
) -> Result<Option<String>, String> {
    let alignment =
        crate::db::repository_resources::find_alignment_by_target(conn, "workflow", &wf.id)
            .map_err(|error| error.to_string())?;
    if !alignment.is_some_and(|alignment| alignment.imported) {
        return Ok(None);
    }
    crate::core::repository_resources::workflow_execution_refusal(conn, wf)
}

/// Every check: sub-workflows, saved Quick Execs and the approval gate.
pub(crate) fn assess_full(
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
    quick_execs: &HashMap<String, QuickExec>,
    decision_models: Option<&DecisionModels>,
    approval: &mut ApprovalCheck<'_>,
) -> WorkflowReadiness {
    assess_walk(root, workflows, quick_execs, &[], decision_models, approval)
}

/// [`assess_full`] that also knows the configured API plugins, which the
/// `ExecBypassesPlugin` warning needs.
pub fn assess_walk(
    root: &Workflow,
    workflows: &HashMap<String, Workflow>,
    quick_execs: &HashMap<String, QuickExec>,
    apis: &[ConfiguredApi],
    decision_models: Option<&DecisionModels>,
    approval: &mut ApprovalCheck<'_>,
) -> WorkflowReadiness {
    walk_all(
        root,
        Sources {
            native_full: None,
            workflows,
            quick_execs,
            apis,
            decision_models,
            connections: None,
            unavailable_model: None,
        },
        approval,
    )
}

fn walk_all(
    root: &Workflow,
    sources: Sources<'_>,
    approval: &mut ApprovalCheck<'_>,
) -> WorkflowReadiness {
    let mut walk = Walk {
        native_full: sources.native_full,
        decision_models: sources.decision_models,
        workflows: sources.workflows,
        quick_execs: sources.quick_execs,
        apis: sources.apis,
        connections: sources.connections,
        unavailable_model: sources.unavailable_model,
        root,
        path: Vec::new(),
        checked: Vec::new(),
        visited: Vec::new(),
        blockers: Vec::new(),
        warnings: Vec::new(),
        full_access_refusals: HashMap::new(),
        triggered: false,
        decision_model_saved: None,
        approval,
    };
    walk.visit(root, root.project_id.clone());
    finish(root, walk.checked, walk.blockers, walk.warnings)
}

/// A readiness that says the diagnostic itself failed: never `ready`.
pub fn collection_failure(root: &Workflow, error: &str) -> WorkflowReadiness {
    let blocker = WorkflowBlocker {
        workflow_id: root.id.clone(),
        workflow_name: root.name.clone(),
        step: None,
        on_failure: false,
        kind: WorkflowBlockerKind::CollectionError,
        phase: None,
        source_alias: None,
        reason: None,
        message: format!("The readiness check could not run: {error}"),
        action: RETRY_CHECK_ACTION.into(),
        human_only: false,
        disabled_sub_workflow: None,
        quick_exec: None,
    };
    finish(root, vec![root.id.clone()], vec![blocker], Vec::new())
}

/// The blocker counts a workflow card shows: (all, human-only).
pub fn counts(readiness: &WorkflowReadiness) -> (u32, u32) {
    (
        readiness.blockers.len() as u32,
        readiness.human_approval_count,
    )
}

struct Walk<'a, 'b> {
    native_full: Option<NativeLevel<'a>>,
    workflows: &'a HashMap<String, Workflow>,
    quick_execs: &'a HashMap<String, QuickExec>,
    apis: &'a [ConfiguredApi],
    root: &'a Workflow,
    path: Vec<String>,
    checked: Vec<String>,
    /// KT-2223 — each workflow with the project it runs for, and whether it is
    /// the top of a run: a child reached under two projects is checked under both.
    visited: Vec<(String, Option<String>, bool)>,
    blockers: Vec<WorkflowBlocker>,
    warnings: Vec<WorkflowWarning>,
    /// Each agent's setting is read once per check, as the runner reads it.
    full_access_refusals: HashMap<String, bool>,
    /// Whether a decision model is saved, read once per check.
    decision_model_saved: Option<bool>,
    /// The decision models a step may name; `None` = not read, no check.
    decision_models: Option<&'a DecisionModels>,
    /// The stored named connections; `None` = not read, no pair check.
    connections: Option<&'a HashMap<String, ExternalApiConnection>>,
    /// The model check of an Agent step; `None` = catalogue not read, no check.
    unavailable_model: Option<ModelCheck<'a>>,
    /// The repository-import gate every run of a checked workflow passes.
    approval: &'a mut ApprovalCheck<'b>,
    /// The workflow visited is launched by a TriggerWorkflow step: a run of
    /// its own, whatever its trigger.
    triggered: bool,
}

impl Walk<'_, '_> {
    /// The workflow-level refusal of an imported workflow whose current
    /// content no human approved: the run aborts before its first step.
    fn approval_blocker(&mut self, wf: &Workflow) {
        let (kind, message, action, human_only) = match (self.approval)(wf) {
            Ok(None) => return,
            Ok(Some(message)) => (
                WorkflowBlockerKind::HumanApproval,
                message,
                REPOSITORY_APPROVAL_ACTION.to_string(),
                true,
            ),
            Err(error) => (
                WorkflowBlockerKind::CollectionError,
                format!("The repository approval check could not run: {error}"),
                RETRY_CHECK_ACTION.to_string(),
                false,
            ),
        };
        self.blockers.push(WorkflowBlocker {
            workflow_id: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: None,
            on_failure: false,
            kind,
            phase: None,
            source_alias: None,
            reason: human_only.then(|| "repository_approval_required".into()),
            message,
            action,
            human_only,
            disabled_sub_workflow: None,
            quick_exec: None,
        });
    }

    fn refused_for_full_access(&mut self, agent: &AgentType) -> bool {
        *self
            .full_access_refusals
            .entry(format!("{agent:?}"))
            .or_insert_with(|| {
                crate::workflows::steps::native_full_access_refusal_for(agent).is_some()
            })
    }

    /// The step's agents a native full-access refusal would stop: the step's
    /// own, and a different debate reviewer.
    fn full_access_blockers(&mut self, wf: &Workflow, step: &WorkflowStep, on_failure: bool) {
        if step.step_type != StepType::Agent {
            return;
        }
        let mut agents = vec![&step.agent];
        if let Some(review) = step.multi_agent_review.as_ref() {
            if review.reviewer_agent != step.agent {
                agents.push(&review.reviewer_agent);
            }
        }
        for agent in agents {
            if !self.refused_for_full_access(agent) {
                self.level_blocker(wf, step, agent, on_failure);
                continue;
            }
            let label = crate::agents::runner::agent_settings_label(agent);
            self.blockers.push(WorkflowBlocker {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                step: Some(step.name.clone()),
                on_failure,
                kind: WorkflowBlockerKind::MisconfiguredStep,
                phase: None,
                source_alias: None,
                reason: Some(crate::agents::runner::NATIVE_FULL_ACCESS_REQUIRED.into()),
                message: crate::agents::runner::native_full_access_refusal_in(agent, "en"),
                action: format!(
                    "Ask the user to enable {label} in Settings › Agents and models, or pick \
                     another agent for this step (workflow_update)."
                ),
                human_only: false,
                disabled_sub_workflow: None,
                quick_exec: None,
            });
        }
    }

    /// KT-2451 — a native agent the step would start below Accès complet, or with
    /// projects to keep read-only: refused before the run, as the step refuses it.
    fn level_blocker(
        &mut self,
        wf: &Workflow,
        step: &WorkflowStep,
        agent: &AgentType,
        on_failure: bool,
    ) {
        if !crate::agents::runner::runs_only_at_full_access(agent) {
            return;
        }
        let read_only = !step.read_only_repos.is_empty();
        let code = match self.native_full {
            Some(native_full) => {
                let full = native_full(self.root, agent);
                let access = crate::core::access_launch::native_step_access(agent, full);
                crate::agents::runner::native_launch_refusal(agent, access.as_ref(), read_only)
            }
            // Without the level, what no level lifts: projects to keep read-only.
            None => read_only.then_some(crate::agents::runner::NATIVE_READ_ONLY_UNSUPPORTED),
        };
        let Some(code) = code else {
            return;
        };
        let label = crate::agents::runner::agent_settings_label(agent);
        let action = if code == crate::agents::runner::NATIVE_READ_ONLY_UNSUPPORTED {
            format!(
                "Remove the read-only repositories of this step, or pick another agent than \
                 {label} for it (workflow_update)."
            )
        } else {
            format!(
                "Ask the user to set this workflow to Full access (Access › Level), or pick \
                 another agent than {label} for this step (workflow_update)."
            )
        };
        self.blockers.push(WorkflowBlocker {
            workflow_id: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: Some(step.name.clone()),
            on_failure,
            kind: WorkflowBlockerKind::MisconfiguredStep,
            phase: None,
            source_alias: None,
            reason: Some(code.into()),
            message: crate::agents::runner::native_refusal_in(code, agent, "en"),
            action,
            human_only: false,
            disabled_sub_workflow: None,
            quick_exec: None,
        });
    }

    /// A Decide step with no decision model saved: the launch refuses it.
    fn decision_blockers(&mut self, wf: &Workflow, step: &WorkflowStep, on_failure: bool) {
        if step.step_type != StepType::Decide {
            return;
        }
        // KT-1697 — a step that chose its model depends on that one, never on
        // the configured Decision model, and is never run on another.
        if let Some(config) = step.decide.as_ref() {
            let blocked = |reason: &str, message: String, action: String| WorkflowBlocker {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                step: Some(step.name.clone()),
                on_failure,
                kind: WorkflowBlockerKind::MisconfiguredStep,
                phase: None,
                source_alias: None,
                reason: Some(reason.into()),
                message,
                action,
                human_only: false,
                disabled_sub_workflow: None,
                quick_exec: None,
            };
            if let Some(connection) = config.connection_id.as_deref() {
                let model = super::decide_step::own_model(config).unwrap_or_default();
                if self.decision_models.is_some_and(|known| {
                    known.connections.get(connection).map(String::as_str) != Some(model)
                }) {
                    self.blockers.push(blocked(
                        "decision_connection_unavailable",
                        format!(
                            "Cette étape de décision ne peut pas appeler le modèle {model} via la connexion {connection}. La connexion a disparu, son modèle a changé ou son fournisseur ne prend pas en charge les décisions. Seul OpenRouter les prend en charge. Kronn ne remplace pas ce modèle."
                        ),
                        "Choisissez un autre modèle de décision pour cette étape (workflow_update, champs decide.model et decide.connection_id) ou videz ces champs pour utiliser le modèle configuré."
                            .into(),
                    ));
                }
                return;
            }
            if let Some(model) = super::decide_step::own_model(config) {
                if self
                    .decision_models
                    .is_some_and(|known| !known.installed.contains(model))
                {
                    self.blockers.push(blocked(
                        "decision_model_not_installed",
                        format!(
                            "Le modèle de décision {model} est absent de la liste d’Ollama. Kronn ne le remplace pas."
                        ),
                        format!(
                            "Téléchargez {model} dans Ollama, choisissez un modèle installé ou videz le champ pour utiliser le modèle configuré."
                        ),
                    ));
                }
                return;
            }
        }
        let saved = *self
            .decision_model_saved
            .get_or_insert_with(crate::core::config::saved_decision_model);
        if saved {
            return;
        }
        self.blockers.push(WorkflowBlocker {
            workflow_id: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: Some(step.name.clone()),
            on_failure,
            kind: WorkflowBlockerKind::MisconfiguredStep,
            phase: None,
            source_alias: None,
            reason: Some("decision_model_missing".into()),
            message: "Cette étape de décision nécessite un modèle. Aucun modèle de décision n’est configuré.".into(),
            action:
                "Demandez à l’utilisateur de choisir un modèle dans Réglages › Agents et modèles › Ollama, ligne « Décision »."
                    .into(),
            human_only: true,
            disabled_sub_workflow: None,
            quick_exec: None,
        });
    }

    /// Saved Quick Execs a CollectApiData step runs by id, whose line waits for
    /// a human's approval: the run refuses them, so the page lists them first.
    fn quick_exec_blockers(&mut self, wf: &Workflow, step: &WorkflowStep, on_failure: bool) {
        if step.step_type != StepType::CollectApiData {
            return;
        }
        let Some(collect) = step.collect_api_data.as_ref() else {
            return;
        };
        for source in &collect.sources {
            let id = source.quick_exec_id.trim();
            if source.quick_exec.is_some() || id.is_empty() {
                continue;
            }
            let Some(exec) = self.quick_execs.get(id) else {
                continue;
            };
            // KT-2212 round 11: a stored command the save rules now refuse is
            // not an approval to give: no activation runs it, only an edit of
            // the line does. Flagged distinctly, so the page never offers
            // « Activer » for it.
            if let Some(refusal) = crate::core::quick_exec_rules::stale_quick_exec_refusal(exec) {
                self.blockers.push(WorkflowBlocker {
                    workflow_id: wf.id.clone(),
                    workflow_name: wf.name.clone(),
                    step: Some(step.name.clone()),
                    on_failure,
                    kind: WorkflowBlockerKind::ValidationError,
                    phase: Some("source".into()),
                    source_alias: Some(source.alias.clone()),
                    reason: Some(STALE_COMMAND_REASON.into()),
                    message: refusal,
                    action: STALE_QUICK_EXEC_ACTION.into(),
                    human_only: false,
                    disabled_sub_workflow: None,
                    quick_exec: Some(BlockedQuickExec {
                        id: exec.id.clone(),
                        name: exec.name.clone(),
                        source_alias: source.alias.clone(),
                        program: exec.command.trim().to_string(),
                    }),
                });
                continue;
            }
            let Some((program, message)) = crate::core::inline_code::saved_quick_exec_waiting(exec)
            else {
                continue;
            };
            self.blockers.push(WorkflowBlocker {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                step: Some(step.name.clone()),
                on_failure,
                kind: WorkflowBlockerKind::HumanApproval,
                phase: Some("source".into()),
                source_alias: Some(source.alias.clone()),
                reason: Some("unmodelled_program".into()),
                message,
                action: QUICK_EXEC_APPROVAL_ACTION.into(),
                human_only: true,
                disabled_sub_workflow: None,
                quick_exec: Some(BlockedQuickExec {
                    id: exec.id.clone(),
                    name: exec.name.clone(),
                    source_alias: source.alias.clone(),
                    program,
                }),
            });
        }
    }

    /// An agent / named-connection pair the run refuses (KT-2032), as the
    /// save refuses it: the connection is gone or goes with another agent.
    fn connection_blockers(&mut self, wf: &Workflow, step: &WorkflowStep, on_failure: bool) {
        let Some(connections) = self.connections else {
            return;
        };
        let Ok(refused) = super::connection_pairs::refusals(std::slice::from_ref(step), |id| {
            Ok(connections.get(id).cloned())
        }) else {
            return;
        };
        for refusal in refused {
            // Shadows are human-only: an agent cannot change one.
            let human_only = refusal.pair.part.is_some();
            let action = if human_only {
                "Demandez à l’utilisateur de corriger cette ombre dans l’éditeur de workflow. Il peut choisir l’agent associé à la connexion ou une autre connexion. Un agent ne peut pas modifier une ombre."
            } else {
                "Choisissez l’agent associé à la connexion ou une autre connexion pour cette étape (workflow_update)."
            };
            self.blockers.push(WorkflowBlocker {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                step: Some(step.name.clone()),
                on_failure,
                kind: WorkflowBlockerKind::MisconfiguredStep,
                phase: None,
                source_alias: None,
                reason: Some(
                    if refusal.expected.is_some() {
                        "connection_agent_mismatch"
                    } else {
                        "connection_missing"
                    }
                    .into(),
                ),
                message: refusal.message(),
                action: action.into(),
                human_only,
                disabled_sub_workflow: None,
                quick_exec: None,
            });
        }
    }

    /// KT-2058 — an Agent step on a model known unavailable is refused by the
    /// run; a shadow on one is skipped, so it only warns.
    fn model_findings(&mut self, wf: &Workflow, step: &WorkflowStep, on_failure: bool) {
        let Some(check) = self.unavailable_model else {
            return;
        };
        if step.step_type != StepType::Agent {
            return;
        }
        if let Some(found) = check(step) {
            self.blockers.push(WorkflowBlocker {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                step: Some(step.name.clone()),
                on_failure,
                kind: WorkflowBlockerKind::MisconfiguredStep,
                phase: None,
                source_alias: None,
                reason: Some("model_unavailable".into()),
                message: format!(
                    "Le modèle `{}` de {} utilisé par cette étape est indisponible. {}",
                    found.model, found.on, found.why
                ),
                action: format!(
                    "Choisissez un autre modèle que {} pour cette étape (workflow_update) ou testez à nouveau {} dans les réglages quand ce modèle sera disponible.",
                    found.model, found.on
                ),
                human_only: false,
                disabled_sub_workflow: None,
                quick_exec: None,
            });
        }
        for shadow in &step.shadows {
            let Some(choice) = shadow.agent.as_ref() else {
                continue;
            };
            let mut varied = step.clone();
            super::shadow::apply_shadow_agent(&mut varied, choice);
            let Some(found) = check(&varied) else {
                continue;
            };
            self.warnings.push(WorkflowWarning {
                workflow_id: wf.id.clone(),
                workflow_name: wf.name.clone(),
                steps: vec![step.name.clone()],
                kind: WorkflowWarningKind::ShadowModelUnavailable,
                message: format!(
                    "L’ombre « {} » est ignorée à chaque run car le modèle `{}` de {} est indisponible. {}",
                    shadow.display_label(),
                    found.model,
                    found.on,
                    found.why
                ),
                action: "Demandez à l’utilisateur de choisir un autre modèle pour cette ombre dans l’éditeur de workflow. Un agent ne peut pas modifier une ombre."
                    .into(),
            });
        }
    }

    /// KT-2339 — a SubWorkflow foreach in a scheduled workflow whose runs get
    /// no git worktree fails every time.
    fn foreach_worktree_blocker(&mut self, wf: &Workflow, project: Option<&str>) {
        use super::sub_workflow_step::MissingWorktree;
        if !self.triggered && !super::sub_workflow_step::foreach_check_applies(wf) {
            return;
        }
        let has_project = project.is_some() || wf.project_scope.is_some();
        let Some((step, missing)) =
            super::sub_workflow_step::foreach_without_worktree_in(wf, has_project)
        else {
            return;
        };
        let (reason, why, action) = match missing {
            MissingWorktree::NotRequested => (
                FOREACH_NEEDS_WORKTREE_REASON,
                "ce workflow n’utilise aucun worktree",
                "Activez l’isolation (`workspace_config.require_isolation: true`) pour créer un worktree Git par run (workflow_update).",
            ),
            MissingWorktree::NoProject => (
                FOREACH_NEEDS_PROJECT_REASON,
                "ce workflow n’a aucun projet pour créer un worktree",
                "Rattachez le workflow à un projet (`project_id` dans workflow_update) pour que l’isolation crée un worktree.",
            ),
        };
        self.push_once(WorkflowBlocker {
            workflow_id: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: Some(step.name.clone()),
            on_failure: !wf.steps.iter().any(|s| std::ptr::eq(s, step)),
            kind: WorkflowBlockerKind::MisconfiguredStep,
            phase: None,
            source_alias: None,
            reason: Some(reason.into()),
            message: format!(
                "Étape « {} » : la boucle du sous-workflow lit son fichier dans le worktree Git du run. Chaque run échoue car {why}.",
                step.name
            ),
            action: action.into(),
            human_only: false,
            disabled_sub_workflow: None,
            quick_exec: None,
        });
    }

    /// KT-2223 — the workflows that run `wf` as a foreach from another project:
    /// their runs fail at that step, which saving `wf` alone does not show.
    fn foreach_parent_warnings(&mut self, wf: &Workflow) {
        let workflows = self.workflows;
        let mut parents: Vec<&Workflow> = workflows
            .values()
            .filter(|parent| parent.id != wf.id)
            .collect();
        parents.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        for parent in parents {
            let steps: Vec<String> = parent
                .steps
                .iter()
                .chain(parent.on_failure.iter())
                .filter(|step| {
                    step.step_type == StepType::SubWorkflow
                        && super::sub_workflow_step::is_foreach(step)
                        && step.sub_workflow_id.as_deref().map(str::trim) == Some(wf.id.as_str())
                })
                .map(|step| step.name.clone())
                .collect();
            if steps.is_empty()
                || !super::sub_workflow_step::pinned_to_another_project(
                    wf,
                    parent.project_id.as_deref(),
                )
            {
                continue;
            }
            let names = steps
                .iter()
                .map(|name| format!("« {name} »"))
                .collect::<Vec<_>>()
                .join(", ");
            self.warnings.push(WorkflowWarning {
                workflow_id: parent.id.clone(),
                workflow_name: parent.name.clone(),
                steps,
                kind: WorkflowWarningKind::ForeachParentInOtherProject,
                message: format!(
                    "« {} » lance ce workflow en boucle à l’étape {names}. Le projet enregistré empêche ce run. {}",
                    parent.name,
                    super::sub_workflow_step::foreach_pinned_refusal(&wf.name)
                ),
                action: format!(
                    "Rattachez « {} » au projet de ce workflow, autorisez le projet de « {} » dans project_scope ou rétablissez le projet précédent (workflow_update).",
                    parent.name, parent.name
                ),
            });
        }
    }

    fn lookup(&self, id: &str) -> Option<&Workflow> {
        if id == self.root.id {
            Some(self.root)
        } else {
            self.workflows.get(id)
        }
    }

    /// `project`: the one `wf` runs for, resolved down the chain as the run does.
    fn visit(&mut self, wf: &Workflow, project: Option<String>) {
        // A child reached twice (diamond) is reported once per project it runs for,
        // and once as a run of its own: a nested visit skips the checks only a
        // standalone run needs, so it must not hide a later triggered one.
        let context = (wf.id.clone(), project.clone(), self.path.is_empty());
        if self.visited.contains(&context) {
            return;
        }
        self.visited.push(context);
        let first = !self.checked.contains(&wf.id);
        if first {
            self.checked.push(wf.id.clone());
            self.approval_blocker(wf);
        }
        // The workflow at the top of its own run: a nested one runs in its caller's worktree.
        if self.path.is_empty() {
            self.foreach_worktree_blocker(wf, project.as_deref());
        }
        if first {
            if wf.id == self.root.id {
                self.foreach_parent_warnings(wf);
            }
            self.warnings
                .extend(doctrine_warnings::warnings(wf, self.apis));
            self.warnings.extend(routed_data::warnings(wf));
            for (chain, on_failure) in [(&wf.steps, false), (&wf.on_failure, true)] {
                for step in chain {
                    self.blockers.extend(step_blockers(wf, step, on_failure));
                    self.quick_exec_blockers(wf, step, on_failure);
                    self.full_access_blockers(wf, step, on_failure);
                    self.decision_blockers(wf, step, on_failure);
                    self.connection_blockers(wf, step, on_failure);
                    self.model_findings(wf, step, on_failure);
                }
            }
        }
        self.path.push(wf.id.clone());
        for (chain, on_failure) in [(&wf.steps, false), (&wf.on_failure, true)] {
            for step in chain {
                self.child(wf, step, on_failure, project.as_deref());
            }
        }
        self.path.pop();
    }

    /// A blocker of a workflow seen under several projects is listed once.
    fn push_once(&mut self, blocker: WorkflowBlocker) {
        if !self.blockers.contains(&blocker) {
            self.blockers.push(blocker);
        }
    }

    fn child(
        &mut self,
        wf: &Workflow,
        step: &WorkflowStep,
        on_failure: bool,
        project: Option<&str>,
    ) {
        let nested = match step.step_type {
            StepType::SubWorkflow => true,
            StepType::TriggerWorkflow => false,
            _ => return,
        };
        let Some(target) = step
            .sub_workflow_id
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty())
        else {
            return;
        };
        let blocker = |kind, message: String, action: &str| WorkflowBlocker {
            workflow_id: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: Some(step.name.clone()),
            on_failure,
            kind,
            phase: None,
            source_alias: None,
            reason: None,
            message,
            action: action.to_string(),
            human_only: false,
            disabled_sub_workflow: None,
            quick_exec: None,
        };
        if nested && self.path.iter().any(|ancestor| ancestor == target) {
            let cycle = blocker(
                WorkflowBlockerKind::ChildCycle,
                format!(
                    "Boucle de sous-workflows ({} → {target}).",
                    self.path.join(" → ")
                ),
                "Choisissez pour cette étape un sous-workflow qui ne rappelle pas celui-ci.",
            );
            self.push_once(cycle);
            return;
        }
        let Some(child) = self.lookup(target).cloned() else {
            let missing = blocker(
                WorkflowBlockerKind::MissingChild,
                format!("Le workflow {target} appelé par cette étape n’existe pas."),
                "Indiquez un identifiant de workflow existant (workflow_list).",
            );
            self.push_once(missing);
            return;
        };
        // KT-2339 — a disabled child stops every run at this step, or the
        // recovery after a failure when only the rollback runs it.
        if nested && !child.enabled {
            let stops = if on_failure {
                "la reprise après échec s’arrête ici"
            } else {
                "chaque run s’arrête ici"
            };
            let mut disabled = blocker(
                WorkflowBlockerKind::MisconfiguredStep,
                format!(
                    "Étape « {} » : le sous-workflow « {} » est désactivé, {stops}.",
                    step.name, child.name
                ),
                "Demandez à une personne de vérifier et d’activer le sous-workflow dans Kronn. Un agent ne peut pas le faire.",
            );
            disabled.reason = Some(CHILD_DISABLED_REASON.into());
            disabled.human_only = true;
            disabled.disabled_sub_workflow = Some(crate::models::DisabledSubWorkflow {
                id: child.id.clone(),
                name: child.name.clone(),
                step: step.name.clone(),
            });
            self.push_once(disabled);
        }
        // KT-2223 — the foreach refuses this child when the step starts.
        if nested
            && super::sub_workflow_step::is_foreach(step)
            && super::sub_workflow_step::pinned_to_another_project(&child, project)
        {
            let mut pinned = blocker(
                WorkflowBlockerKind::MisconfiguredStep,
                format!(
                    "{} L’étape « {} » échoue dès son lancement.",
                    super::sub_workflow_step::foreach_pinned_refusal(&child.name),
                    step.name
                ),
                "Rattachez ce workflow au projet du sous-workflow ou autorisez son projet dans le champ `project_scope` du sous-workflow (workflow_update).",
            );
            pinned.reason = Some(FOREACH_CHILD_OTHER_PROJECT_REASON.into());
            self.push_once(pinned);
        }
        if !nested {
            // A triggered launch resolves its project as a manual one does, with
            // this run's project as its context: the step fails when it refuses.
            let launch = crate::core::launch_context::LaunchContext {
                project_id: project.map(str::to_string),
                ..Default::default()
            };
            let child_project = match super::project_scope::resolve_run_project(&child, &launch) {
                Ok(resolved) => resolved,
                Err(refusal) => {
                    let refused = blocker(
                        WorkflowBlockerKind::MisconfiguredStep,
                        format!(
                            "Étape « {} » : lancement de « {} » refusé. {refusal}",
                            step.name, child.name
                        ),
                        "Rattachez le workflow déclenché à un projet ou autorisez le projet courant dans son champ `project_scope` (workflow_update).",
                    );
                    self.push_once(refused);
                    return;
                }
            };
            // A triggered run is its own chain: its blockers count, but it
            // starts a fresh nesting path; `visited` bounds trigger loops.
            let outer = std::mem::take(&mut self.path);
            let was_triggered = std::mem::replace(&mut self.triggered, true);
            self.visit(&child, child_project);
            self.triggered = was_triggered;
            self.path = outer;
            return;
        }
        // As the run resolves it for a nested child.
        let child_project = super::sub_workflow_step::child_project_id(&child, project);
        if self.path.len() >= crate::api::workflows::MAX_SUBWORKFLOW_DEPTH {
            let deep = blocker(
                WorkflowBlockerKind::ChildCycle,
                format!(
                    "Sub-workflows nest deeper than {}: {} → {target}.",
                    crate::api::workflows::MAX_SUBWORKFLOW_DEPTH,
                    self.path.join(" → ")
                ),
                "Flatten the sub-workflow chain.",
            );
            self.push_once(deep);
            return;
        }
        self.visit(&child, child_project);
    }
}

/// Every known refusal of one step, from the validators the run applies.
fn step_blockers(wf: &Workflow, step: &WorkflowStep, on_failure: bool) -> Vec<WorkflowBlocker> {
    let base = |kind, message: String, action: String, human_only| WorkflowBlocker {
        workflow_id: wf.id.clone(),
        workflow_name: wf.name.clone(),
        step: Some(step.name.clone()),
        on_failure,
        kind,
        phase: None,
        source_alias: None,
        reason: None,
        message,
        action,
        human_only,
        disabled_sub_workflow: None,
        quick_exec: None,
    };
    let mut found = Vec::new();
    if let Err(message) = crate::api::workflows::validate_step_required_fields(step) {
        found.push(base(
            WorkflowBlockerKind::MisconfiguredStep,
            message,
            "Renseignez les champs obligatoires de l’étape (workflow_update).".into(),
            false,
        ));
    }
    // KT-2212 rounds 11-12: a stored command the save rules now refuse (an
    // Exec command, its setup or an inline source) never runs; only an edit
    // helps, so each is flagged as stale, never as an approval to give, and
    // the approval findings of its phase are left out below.
    let stale = crate::workflows::exec_step::stale_phases(step);
    for phase in &stale {
        let mut blocker = base(
            WorkflowBlockerKind::ValidationError,
            phase.refusal.clone(),
            if phase.phase == "source" {
                STALE_SOURCE_ACTION.into()
            } else {
                STALE_STEP_ACTION.into()
            },
            false,
        );
        blocker.phase = Some(phase.phase.into());
        blocker.source_alias = phase.source_alias.clone();
        blocker.reason = Some(STALE_COMMAND_REASON.into());
        found.push(blocker);
    }
    let stale_phase = |phase: &str, alias: Option<&str>| {
        // The stdin a main command reads is that command's.
        let phase = if phase == "stdin" { "main" } else { phase };
        stale
            .iter()
            .any(|stale| stale.phase == phase && stale.source_alias.as_deref() == alias)
    };
    if step.step_type == StepType::Exec {
        for (phase, message) in
            crate::workflows::exec_step::static_refusals(step, &wf.exec_allowlist)
        {
            // Already flagged as stale, with its own action.
            if stale
                .iter()
                .any(|stale| stale.phase == phase && stale.refusal == message)
            {
                continue;
            }
            let mut refused = base(
                WorkflowBlockerKind::ValidationError,
                message,
                "Use a bare binary listed in the workflow's `exec_allowlist`, and drop the \
                 irreversible operation (force push, recursive forced rm) from the step."
                    .into(),
                false,
            );
            refused.phase = Some(phase);
            found.push(refused);
        }
        if !step.exec_script_files.is_empty()
            && scripts_without_run_folder(step, run_folder_available())
        {
            let mut unsupported = base(
                WorkflowBlockerKind::MisconfiguredStep,
                format!(
                    "Kronn ne peut pas préparer la copie approuvée du script de l’étape « {} » dans le dossier du run.",
                    step.name
                ),
                "Choisissez un dossier local sans lien ni jonction pour KRONN_RUN_ARTIFACTS_DIR, puis redémarrez Kronn.".into(),
                false,
            );
            unsupported.phase = Some("script".into());
            unsupported.reason = Some(SCRIPTS_NEED_RUN_FOLDER_REASON.into());
            found.push(unsupported);
        }
        for file in step
            .exec_script_files
            .iter()
            .filter(|f| f.sha256.is_empty())
        {
            let mut pending = base(
                WorkflowBlockerKind::HumanApproval,
                format!("`{}` has no approved hash yet.", file.path),
                SCRIPT_APPROVAL_ACTION.into(),
                true,
            );
            pending.phase = Some("script".into());
            found.push(pending);
        }
    }
    // KT-2212 round 13: a step only a level approved, before the rule, that a
    // level never approves (an argument names a program to run, or a
    // container or VM runtime client) never runs on that approval: its next
    // run withdraws it (`exec_step::hold_stale_step`). Flagged now, for a
    // human.
    if stale.is_empty() && step.exec_approved_by_trust == Some(true) {
        if let Some(reason) = crate::workflows::exec_step::step_level_refusal_reason(step) {
            let mut held = base(
                WorkflowBlockerKind::HumanApproval,
                format!(
                    "Étape Exec « {} » : le niveau de confiance l’avait approuvée avant la règle actuelle. Motif du refus : {reason}. Une personne doit cliquer sur « Approuver » dans la page du workflow. Sinon, la prochaine exécution retire l’approbation du niveau.",
                    step.name
                ),
                LEVEL_STEP_APPROVAL_ACTION.into(),
                true,
            );
            held.reason = Some(LEVEL_NEVER_APPROVES_REASON.into());
            found.push(held);
        }
    }
    for line in crate::core::inline_code::classify_step(step, on_failure)
        .into_iter()
        .filter(|line| !stale_phase(&line.phase, line.source_alias.as_deref()))
    {
        let approval = line.reason == "unmodelled_program";
        let action = if approval {
            HUMAN_APPROVAL_ACTION.to_string()
        } else if let Some(args) = &line.suggested_args {
            format!(
                "Rewrite `exec_args` as {} (the value then stays data).",
                serde_json::to_string(args).unwrap_or_default()
            )
        } else {
            "Move the value out of the code: pass it as a separate argument or on stdin read \
             as data, never inside inline code or an option position."
                .into()
        };
        let message = line.manual_fix.clone().unwrap_or_else(|| {
            format!(
                "`{}` places {} inside its code or options.",
                line.command,
                if line.placeholder.is_empty() {
                    "a malformed placeholder".to_string()
                } else {
                    format!("`{}`", line.placeholder)
                }
            )
        });
        let mut blocker = base(
            if approval {
                WorkflowBlockerKind::HumanApproval
            } else {
                WorkflowBlockerKind::UnsafeInterpolation
            },
            message,
            action,
            approval,
        );
        blocker.phase = Some(line.phase.clone());
        blocker.reason = Some(line.reason.clone());
        found.push(blocker);
    }
    found
}

fn finish(
    root: &Workflow,
    checked: Vec<String>,
    blockers: Vec<WorkflowBlocker>,
    warnings: Vec<WorkflowWarning>,
) -> WorkflowReadiness {
    // A disabled sub-workflow waits for a human to enable it, not to approve a line.
    let is_disabled_child =
        |b: &&WorkflowBlocker| b.reason.as_deref() == Some(CHILD_DISABLED_REASON);
    let disabled_children = blockers.iter().filter(is_disabled_child).count() as u32;
    let human = blockers
        .iter()
        .filter(|b| b.human_only && !is_disabled_child(b))
        .count() as u32;
    let state = if root.enabled {
        "Saved and enabled"
    } else {
        "Saved and disabled"
    };
    let mut summary = if blockers.is_empty() {
        format!(
            "READY: no known blocker in {} workflow(s) checked. {state}. This is a pre-run \
             check, not a guarantee: a run can still fail on credentials, changed scripts, \
             external services or agent output, so report the real run result.",
            checked.len()
        )
    } else {
        let fixable = blockers.len() as u32 - human - disabled_children;
        let disabled = if disabled_children > 0 {
            format!(
                "{disabled_children} run a disabled sub-workflow (a human enables it in \
                 Kronn: tell the user which one), "
            )
        } else {
            String::new()
        };
        format!(
            "NOT READY: {} blocker(s) across {} workflow(s) checked; {human} need a human \
             approval (an agent cannot give it: tell the user exactly which steps), {disabled}\
             {fixable} can be fixed by editing the workflow. {state}; neither means a run can \
             start.",
            blockers.len(),
            checked.len()
        )
    };
    if !warnings.is_empty() {
        summary.push_str(&format!(
            " {} design warning(s), not blockers: see `warnings` and read `authoring_doctrine` \
             (workflow_step_schema).",
            warnings.len()
        ));
    }
    WorkflowReadiness {
        workflow_id: root.id.clone(),
        workflow_name: root.name.clone(),
        enabled: root.enabled,
        ready: blockers.is_empty(),
        human_approval_count: human,
        disabled_child_count: disabled_children,
        warnings,
        blockers,
        checked_workflow_ids: checked,
        summary,
    }
}

/// The step-level approvals a human gives with the step's one flag.
const LISTED_PHASES: [&str; 3] = ["main", "setup", "stdin"];

fn pending_line_text(step: &WorkflowStep, phase: &str) -> String {
    let join = |command: &Option<String>, args: &[String]| {
        std::iter::once(command.clone().unwrap_or_default())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    match phase {
        "setup" => join(&step.exec_setup_command, &step.exec_setup_args),
        "stdin" => step.exec_stdin.clone().unwrap_or_default(),
        _ => join(&step.exec_command, &step.exec_args),
    }
}

/// KT-2152 — the identity of a line waiting for approval: its workflow, step,
/// chain, phase and the line's structure (step type, program, each argument,
/// pinned scripts), never its printed text, so two lines that print alike
/// never share it.
pub fn approval_hash(owner_id: &str, step: &WorkflowStep, on_failure: bool, phase: &str) -> String {
    use sha2::{Digest, Sha256};
    let identity = crate::api::workflows::line_identities(step)
        .into_iter()
        .find(|(key, _)| key == phase)
        .map(|(_, identity)| identity)
        .unwrap_or_default();
    let digest = Sha256::digest(
        format!(
            "{owner_id}\0{}\0{on_failure}\0{phase}\0{identity}",
            step.name
        )
        .as_bytes(),
    );
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The lines of `readiness` that wait for a human, read from its own
/// `human_approval` blockers so the list cannot drift from what blocks a run,
/// and the approvals the editor alone can give.
pub fn pending_approval_lines(
    root: &Workflow,
    readiness: &WorkflowReadiness,
    workflows: &HashMap<String, Workflow>,
) -> (Vec<crate::models::PendingApprovalLine>, u32) {
    let mut lines: Vec<crate::models::PendingApprovalLine> = Vec::new();
    let mut human = 0u32;
    for blocker in readiness
        .blockers
        .iter()
        .filter(|b| b.kind == WorkflowBlockerKind::HumanApproval)
    {
        human += 1;
        let owner = if blocker.workflow_id == root.id {
            Some(root)
        } else {
            workflows.get(&blocker.workflow_id)
        };
        let (Some(owner), Some(step_name), Some(phase)) =
            (owner, blocker.step.as_deref(), blocker.phase.as_deref())
        else {
            continue;
        };
        if blocker.quick_exec.is_some() || !LISTED_PHASES.contains(&phase) {
            continue;
        }
        let chain = if blocker.on_failure {
            &owner.on_failure
        } else {
            &owner.steps
        };
        let Some(step) = chain.iter().find(|s| s.name == step_name) else {
            continue;
        };
        let line = pending_line_text(step, phase);
        let approval_hash = approval_hash(&owner.id, step, blocker.on_failure, phase);
        if lines.iter().any(|l| l.approval_hash == approval_hash) {
            continue;
        }
        lines.push(crate::models::PendingApprovalLine {
            workflow_id: owner.id.clone(),
            workflow_name: owner.name.clone(),
            sub_workflow: owner.id != root.id,
            step: step_name.to_string(),
            on_failure: blocker.on_failure,
            phase: phase.to_string(),
            line,
            approval_hash,
        });
    }
    let unlisted = human.saturating_sub(lines.len() as u32);
    (lines, unlisted)
}

/// What one workflow's readiness says about approvals.
pub struct PendingApprovals {
    pub lines: Vec<crate::models::PendingApprovalLine>,
    pub unlisted: u32,
    pub subs: Vec<String>,
}

/// Every workflow's pending approval lines, by id, read the way the workflow
/// list reads readiness, with the sub-workflows each one checks.
pub(crate) fn pending_approvals_by_workflow(
    conn: &rusqlite::Connection,
) -> anyhow::Result<HashMap<String, PendingApprovals>> {
    let workflows = crate::db::workflows::list_workflows(conn)?;
    let by_id: HashMap<String, Workflow> = workflows
        .iter()
        .map(|w| (w.id.clone(), w.clone()))
        .collect();
    let quick_execs: HashMap<String, QuickExec> = crate::db::quick_execs::list_quick_execs(conn)?
        .into_iter()
        .map(|exec| (exec.id.clone(), exec))
        .collect();
    let decision_models = installed_decision_models(conn);
    let mut approvals: HashMap<String, Result<Option<String>, String>> = HashMap::new();
    let mut approval = |wf: &Workflow| {
        approvals
            .entry(wf.id.clone())
            .or_insert_with(|| repository_approval_refusal(conn, wf))
            .clone()
    };
    let mut out = HashMap::new();
    for wf in &workflows {
        let readiness = assess_full(
            wf,
            &by_id,
            &quick_execs,
            decision_models.as_ref(),
            &mut approval,
        );
        let (lines, unlisted) = pending_approval_lines(wf, &readiness, &by_id);
        let subs = readiness
            .checked_workflow_ids
            .iter()
            .filter(|id| **id != wf.id)
            .cloned()
            .collect();
        out.insert(
            wf.id.clone(),
            PendingApprovals {
                lines,
                unlisted,
                subs,
            },
        );
    }
    Ok(out)
}
