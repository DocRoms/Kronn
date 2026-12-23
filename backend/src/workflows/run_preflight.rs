//! KT-2055 — the Agent steps a run's preflight judges: every one the run will
//! certainly start whose failure fails the run, read as it will run.
//!
//! - each Agent step of the workflow, hydrated from its Quick Prompt (the QP's
//!   connection lands on a step naming none only at hydration, so the raw step
//!   is not the one that runs);
//! - each `BatchQuickPrompt` step, read as the step its items run: the QP's
//!   agent on the QP's connection (KT-2057);
//! - each Agent step of the sub-workflows its `SubWorkflow` steps start,
//!   transitively, each child once per project (cycle-safe), within the depth cap counted
//!   from the run's own depth, in the project the child will run in (KT-2057).
//!
//! Optional agents — fallback links, `on_failure` steps, shadows whose failure
//! is tolerated — are left to the dispatch rule of `steps::execute_step`.

use std::collections::{HashSet, VecDeque};

use serde::Serialize;

use crate::models::{AgentType, AgentsConfig, StepType, Workflow, WorkflowRun, WorkflowStep};
use crate::AppState;

/// One Agent step the run will certainly start.
pub struct PlannedStep {
    /// The step as it will run: hydrated from its Quick Prompt when it loads.
    pub step: WorkflowStep,
    /// Why its Quick Prompt, or the child a `SubWorkflow` step starts, did not
    /// load: the step fails at dispatch for that reason, so its connection is
    /// not judged here.
    pub unloaded: Option<String>,
    /// A `BatchQuickPrompt` step, read as the step its items run.
    pub batch: bool,
    /// `None` for a step of the run's own workflow; for a sub-workflow's
    /// step, the way the run reaches it.
    pub within: Option<String>,
    /// The step's 1-based position in its own workflow.
    pub position: usize,
    /// The name of the sub-workflow the step belongs to, when it is a child's.
    pub sub_workflow: Option<String>,
}

pub use crate::models::launch_refusal::{
    agents_unavailable_error, parse_agents_unavailable, RefusedLaunch, UnavailableAgent,
    AGENTS_UNAVAILABLE,
};
use crate::models::launch_refusal::{refusal_params, refusal_sentence};

/// The coded refusal in English (see [`refusal_sentence`]); any other error
/// unchanged.
pub fn readable_launch_refusal(error: String) -> String {
    if let Some(missing) = parse_agents_unavailable(&error) {
        return refusal_sentence(RefusedLaunch::Workflow, &missing);
    }
    match crate::models::launch_refusal::parse_config_refusal(&error) {
        Some(refusal) => refusal.sentence,
        None => error,
    }
}

/// A launch refusal as an API answer: the English sentence for agents, the
/// code and its values for the interface; any other error as it was.
pub fn launch_refusal_response<T: Serialize>(error: String) -> crate::models::ApiResponse<T> {
    if let Some(missing) = parse_agents_unavailable(&error) {
        return refused(RefusedLaunch::Workflow, &missing);
    }
    match crate::models::launch_refusal::parse_config_refusal(&error) {
        Some(refusal) => crate::models::ApiResponse::err_coded(
            config_refusal_code(refusal.code),
            refusal.sentence,
        )
        .with_error_params(refusal.params),
        None => crate::models::ApiResponse::err(error),
    }
}

/// The API code of a configuration refusal's code.
pub fn config_refusal_code(code: &str) -> crate::models::ApiErrorCode {
    use crate::models::launch_refusal::{CHILD_DISABLED, FOREACH_NEEDS_PROJECT};
    use crate::models::ApiErrorCode;
    match code {
        FOREACH_NEEDS_PROJECT => ApiErrorCode::SubWorkflowForeachNeedsProject,
        CHILD_DISABLED => ApiErrorCode::SubWorkflowChildDisabled,
        _ => ApiErrorCode::SubWorkflowForeachNeedsWorktree,
    }
}

fn refused<T: Serialize>(
    launch: RefusedLaunch<'_>,
    missing: &[UnavailableAgent],
) -> crate::models::ApiResponse<T> {
    crate::models::ApiResponse::err_coded(
        crate::models::ApiErrorCode::AgentsUnavailable,
        refusal_sentence(launch, missing),
    )
    .with_error_params(refusal_params(launch, missing))
}

/// The agents of `targets` (each with the connection it runs on) that cannot
/// start here, by the run preflight's rule: a connection is left to its own checks.
pub async fn unstartable_agents(
    state: &AppState,
    targets: &[(AgentType, Option<&str>)],
) -> Vec<UnavailableAgent> {
    let usable = usable_agents(state).await;
    let config = state.config.read().await;
    let mut missing: Vec<UnavailableAgent> = Vec::new();
    for (agent, connection_id) in targets {
        if !super::step_agents::target_can_launch(agent, *connection_id, &usable, &config.agents)
            && !missing.iter().any(|item| &item.agent == agent)
        {
            missing.push(UnavailableAgent::launch(
                agent.clone(),
                &config.disabled_agents,
            ));
        }
    }
    missing
}

/// KT-2323 — whether `agent` can start here, by the launch's rules: the
/// preflight's (installed or runnable, not turned off) and a native agent's enable.
pub fn agent_start(
    agent: &AgentType,
    usable: &[AgentType],
    config: &crate::models::AppConfig,
) -> crate::core::model_catalog::AgentStart {
    use crate::core::model_catalog::AgentStart;
    if !super::step_agents::agent_can_launch(agent, usable, &config.agents) {
        return if config.disabled_agents.contains(agent) {
            AgentStart::TurnedOff
        } else {
            AgentStart::NotInstalled
        };
    }
    if crate::agents::runner::requires_explicit_full_access(agent)
        && !crate::core::config::saved_native_enabled(agent)
    {
        return AgentStart::NativeNotEnabled;
    }
    AgentStart::Ready
}

/// KT-2323 — the refusal of a Quick Prompt launch, answered before anything is
/// created, when an agent it runs cannot start here.
pub async fn quick_prompt_launch_refusal<T: Serialize>(
    state: &AppState,
    quick_prompt: &str,
    targets: &[(AgentType, Option<&str>)],
) -> Option<crate::models::ApiResponse<T>> {
    let missing = unstartable_agents(state, targets).await;
    (!missing.is_empty()).then(|| refused(RefusedLaunch::QuickPrompt(quick_prompt), &missing))
}

/// KT-2323 — the refusal of a discussion whose agents cannot start here,
/// answered before anything is stored.
pub async fn discussion_launch_refusal<T: Serialize>(
    state: &AppState,
    targets: &[(AgentType, Option<&str>)],
) -> Option<crate::models::ApiResponse<T>> {
    let missing = unstartable_agents(state, targets).await;
    (!missing.is_empty()).then(|| refused(RefusedLaunch::Discussion, &missing))
}

/// A Quick Prompt refusal answered by `qp_run`, in the coded form a launch
/// card stores: its agents, as they stand in Settings now.
pub async fn coded_quick_prompt_refusal(
    state: &AppState,
    error_code: Option<&str>,
    error_params: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    if error_code != Some(AGENTS_UNAVAILABLE) {
        return None;
    }
    let disabled = state.config.read().await.disabled_agents.clone();
    let missing: Vec<UnavailableAgent> = error_params
        .get("agents")?
        .split(',')
        .filter_map(|name| serde_json::from_value(serde_json::Value::String(name.into())).ok())
        .map(|agent| UnavailableAgent::launch(agent, &disabled))
        .collect();
    (!missing.is_empty()).then(|| agents_unavailable_error(&missing))
}

/// The agents installed (or runnable through their fallback) and enabled in
/// Settings, as the Agents page shows them.
pub async fn usable_agents(state: &AppState) -> Vec<AgentType> {
    let mut detections = crate::agents::detect_all_cached(false).await;
    crate::agents::apply_configured_status(&mut detections, &*state.config.read().await);
    let usable = detections
        .into_iter()
        .filter(|d| (d.installed || d.runtime_available) && d.enabled)
        .map(|d| d.agent_type)
        .collect();
    with_declared_installs(state, usable).await
}

#[cfg(not(any(test, feature = "test-support")))]
async fn with_declared_installs(_state: &AppState, usable: Vec<AgentType>) -> Vec<AgentType> {
    usable
}

/// Adds the agents a test declared installed (KT-2323), still minus the
/// ones turned off in Settings.
#[cfg(any(test, feature = "test-support"))]
async fn with_declared_installs(state: &AppState, mut usable: Vec<AgentType>) -> Vec<AgentType> {
    let declared = state
        .installed_for_tests
        .lock()
        .map(|agents| agents.clone())
        .unwrap_or_default();
    let config = state.config.read().await;
    for agent in declared {
        if !config.disabled_agents.contains(&agent) && !usable.contains(&agent) {
            usable.push(agent);
        }
    }
    usable
}

/// A test ACP route stands in for the agent binary, so the preflight does not
/// depend on what the host has installed. Routes are keyed by the directory the
/// agents will run in, known here unless the run creates a fresh worktree.
#[cfg(any(test, feature = "test-support"))]
pub fn test_routed(
    project_path: &str,
    inherited_workspace: Option<&str>,
    workspace_requested: bool,
) -> bool {
    let repo_path = crate::core::scanner::resolve_host_path(project_path);
    let main_dir = if repo_path.exists() {
        repo_path.to_string_lossy().to_string()
    } else {
        project_path.to_string()
    };
    let dir = if project_path.is_empty() || !repo_path.exists() {
        Some(main_dir)
    } else if let Some(inherited) =
        inherited_workspace.filter(|path| std::path::Path::new(path).exists())
    {
        Some(inherited.to_string())
    } else {
        (!workspace_requested).then_some(main_dir)
    };
    dir.is_some_and(|dir| {
        crate::agents::runner::resolve_agent_work_dir(Some(&dir), &dir)
            .is_ok_and(|dir| crate::agents::runner::test_acp_routes::is_routed(&dir))
    })
}

impl PlannedStep {
    /// `reason`, prefixed with where the step lives when it is a child's.
    pub fn describe(&self, reason: String) -> String {
        match &self.within {
            None => reason,
            Some(within) => format!("{within}: {reason}"),
        }
    }

    /// The agent the step, or its `multi_agent_review` reviewer (KT-2057),
    /// needs and cannot launch here; `None` when both can start.
    pub fn unavailable_agent(
        &self,
        usable: &[AgentType],
        agents_config: &AgentsConfig,
    ) -> Option<UnavailableAgent> {
        let step = &self.step;
        let missing = |agent: &AgentType, reviewer: bool| UnavailableAgent {
            step: step.name.clone(),
            position: self.position,
            agent: agent.clone(),
            reviewer,
            sub_workflow: self.sub_workflow.clone(),
            turned_off: false,
        };
        if !super::step_agents::step_can_launch(step, usable, agents_config) {
            return Some(missing(&step.agent, false));
        }
        let reviewer = super::steps::reviewer_step_for(step, step.multi_agent_review.as_ref()?);
        (!super::step_agents::step_can_launch(&reviewer, usable, agents_config))
            .then(|| missing(&reviewer.agent, true))
    }

    /// [`Self::unavailable_agent`] as the run's refusal says it.
    pub fn missing_agent(
        &self,
        usable: &[AgentType],
        agents_config: &AgentsConfig,
    ) -> Option<String> {
        let missing = self.unavailable_agent(usable, agents_config)?;
        let role = if missing.reviewer { " reviewer" } else { "" };
        Some(self.describe(format!(
            "'{}'{role} needs {:?}",
            missing.step, missing.agent
        )))
    }
}

/// The depth `run` sits at in its sub-workflow tree, as its own `SubWorkflow`
/// steps read it.
fn run_depth(run: &WorkflowRun) -> usize {
    run.trigger_context
        .as_ref()
        .and_then(|context| context.get("__subwf_depth__"))
        .and_then(serde_json::Value::as_u64)
        .map_or(0, |depth| usize::try_from(depth).unwrap_or(usize::MAX))
}

/// The Agent steps `run` of `workflow` will certainly start, the workflow's
/// own first, then its sub-workflows' (pinned revisions, KT-1096). A child that
/// cannot load (deleted, or refused by the pin: not in it, or its references not
/// recorded for its project) is reported as its `SubWorkflow` step, `unloaded` (#1170);
/// a disabled one is left to that step.
pub async fn planned_agent_steps(
    state: &AppState,
    workflow: &Workflow,
    run: &WorkflowRun,
) -> Vec<PlannedStep> {
    planned_agent_steps_at(state, workflow, &run.id, run_depth(run)).await
}

/// [`planned_agent_steps`] for a run `run_id` at `depth`, which may not be
/// recorded yet: without pins, its references read as they are now.
pub async fn planned_agent_steps_at(
    state: &AppState,
    workflow: &Workflow,
    run_id: &str,
    depth: usize,
) -> Vec<PlannedStep> {
    let mut planned = Vec::new();
    // A child is judged once per project it runs in: a multi-project child
    // runs in its parent's project (`child_project_id`).
    let mut seen: HashSet<(String, Option<String>)> =
        HashSet::from([(workflow.id.clone(), workflow.project_id.clone())]);
    let mut queue: VecDeque<(Workflow, Option<String>, usize)> =
        VecDeque::from([(workflow.clone(), None, depth)]);
    while let Some((current, within, depth)) = queue.pop_front() {
        let sub_workflow = within.as_ref().map(|_| current.name.clone());
        for (index, step) in current.steps.iter().enumerate() {
            let position = index + 1;
            match step.step_type {
                StepType::Agent => {
                    let mut hydrated = step.clone();
                    let unloaded = super::quick_prompt_hydrate::hydrate_step_from_quick_prompt(
                        &mut hydrated,
                        &state.db,
                        Some(run_id),
                    )
                    .await
                    .err();
                    planned.push(PlannedStep {
                        step: if unloaded.is_none() {
                            hydrated
                        } else {
                            step.clone()
                        },
                        unloaded,
                        batch: false,
                        within: within.clone(),
                        position,
                        sub_workflow: sub_workflow.clone(),
                    });
                }
                StepType::BatchQuickPrompt => {
                    let Some(qp_id) = step
                        .batch_quick_prompt_id
                        .as_deref()
                        .filter(|id| !id.is_empty())
                    else {
                        continue;
                    };
                    let loaded =
                        super::batch_step::load_batch_quick_prompt(state, qp_id, run_id).await;
                    planned.push(PlannedStep {
                        step: match &loaded {
                            Ok(qp) => super::batch_step::batch_item_step(step, qp),
                            Err(_) => step.clone(),
                        },
                        unloaded: loaded.err(),
                        batch: true,
                        within: within.clone(),
                        position,
                        sub_workflow: sub_workflow.clone(),
                    });
                }
                StepType::SubWorkflow if !super::sub_workflow_step::child_depth_exceeds(depth) => {
                    let Some(target) = step
                        .sub_workflow_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                    else {
                        continue;
                    };
                    let child_id = target.clone();
                    let parent_run = run_id.to_string();
                    let parent_project = current.project_id.clone();
                    let child = state
                        .db
                        .with_read_conn(move |conn| {
                            let mut child = match super::run_pins::sub_workflow_for(
                                conn,
                                &parent_run,
                                &target,
                            )? {
                                Ok(Some(child)) => child,
                                Ok(None) => {
                                    return Ok(Err(super::sub_workflow_step::child_not_found(
                                        &target,
                                    )))
                                }
                                // Absent from the pin: a child deleted before
                                // the run was pinned is not found, which a new
                                // run would not change either.
                                Err(reason) => {
                                    return Ok(Err(
                                        match crate::db::workflows::get_workflow(conn, &target)? {
                                            Some(_) => reason,
                                            None => {
                                                super::sub_workflow_step::child_not_found(&target)
                                            }
                                        },
                                    ))
                                }
                            };
                            if !child.enabled {
                                return Ok(Ok(child));
                            }
                            // Read as the child run will read it: in its
                            // project, its references resolved as the run
                            // pinned them (a child run inherits its parent's
                            // pins), else in that project.
                            child.project_id = super::sub_workflow_step::child_project_id(
                                &child,
                                parent_project.as_deref(),
                            );
                            if crate::core::resource_refs::has_structured_references(&child)
                                && !super::run_pins::apply_pinned_structured(
                                    conn,
                                    &parent_run,
                                    &mut child,
                                )?
                            {
                                let project_id = child.project_id.clone();
                                crate::core::resource_refs::resolve_run_structured_references(
                                    conn,
                                    &mut child,
                                    project_id.as_deref(),
                                )?;
                            }
                            Ok(Ok(child))
                        })
                        .await
                        .unwrap_or_else(|error| {
                            Err(format!(
                                "sub-workflow `{child_id}` cannot be loaded: {error}"
                            ))
                        });
                    let child = match child {
                        Ok(child) => child,
                        Err(reason) => {
                            planned.push(PlannedStep {
                                step: step.clone(),
                                unloaded: Some(reason),
                                batch: false,
                                within: within.clone(),
                                position,
                                sub_workflow: sub_workflow.clone(),
                            });
                            continue;
                        }
                    };
                    // Each child once in each project it runs in: a cycle,
                    // or a child started twice, is judged a single time.
                    if !child.enabled || !seen.insert((child.id.clone(), child.project_id.clone()))
                    {
                        continue;
                    }
                    let here = format!("sub-workflow `{}` (step '{}')", child.name, step.name);
                    let path = match &within {
                        None => here,
                        Some(parent) => format!("{parent} › {here}"),
                    };
                    queue.push_back((child, Some(path), depth.saturating_add(1)));
                }
                _ => {}
            }
        }
    }
    planned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AgentSettings, MultiAgentReviewConfig};

    fn planned(agent: AgentType, reviewer: Option<AgentType>) -> PlannedStep {
        let step = WorkflowStep {
            name: "auteur".into(),
            step_type: StepType::Agent,
            agent,
            agent_settings: Some(AgentSettings::default()),
            multi_agent_review: reviewer.map(|reviewer_agent| MultiAgentReviewConfig {
                reviewer_agent,
                reviewer_tier: None,
                debate_prompt: "Review it".into(),
                max_rounds: Some(1),
            }),
            ..WorkflowStep::default()
        };
        PlannedStep {
            step,
            unloaded: None,
            batch: false,
            within: None,
            position: 2,
            sub_workflow: None,
        }
    }

    // KT-2057 — a reviewer that cannot launch refuses the run as its author would.
    #[test]
    fn a_reviewer_that_cannot_launch_is_missing_like_its_author() {
        let agents = crate::core::config::default_config().agents;
        let usable = [AgentType::ClaudeCode];
        assert_eq!(
            planned(AgentType::ClaudeCode, None).missing_agent(&usable, &agents),
            None
        );
        assert_eq!(
            planned(AgentType::ClaudeCode, Some(AgentType::ClaudeCode))
                .missing_agent(&usable, &agents),
            None
        );
        assert_eq!(
            planned(AgentType::ClaudeCode, Some(AgentType::Codex)).missing_agent(&usable, &agents),
            Some("'auteur' reviewer needs Codex".into())
        );
        let mut child = planned(AgentType::Codex, Some(AgentType::ClaudeCode));
        child.within = Some("sub-workflow `enfant` (step 'lancer')".into());
        assert_eq!(
            child.missing_agent(&usable, &agents),
            Some("sub-workflow `enfant` (step 'lancer'): 'auteur' needs Codex".into())
        );
    }

    // KT-2323 — the refusal names the step by its name and position, and the
    // agent, for the interface to phrase; nothing in it is a sentence.
    #[test]
    fn a_missing_agent_is_coded_with_its_step_position_and_role() {
        let agents = crate::core::config::default_config().agents;
        let usable = [AgentType::ClaudeCode];
        let mut child = planned(AgentType::ClaudeCode, Some(AgentType::Codex));
        child.within = Some("sub-workflow `enfant` (step 'lancer')".into());
        child.sub_workflow = Some("enfant".into());
        let reviewer = child
            .unavailable_agent(&usable, &agents)
            .expect("reviewer missing");
        assert_eq!(
            reviewer,
            UnavailableAgent {
                step: "auteur".into(),
                position: 2,
                agent: AgentType::Codex,
                reviewer: true,
                sub_workflow: Some("enfant".into()),
                turned_off: false,
            }
        );
        let author = planned(AgentType::Vibe, None)
            .unavailable_agent(&usable, &agents)
            .expect("author missing");
        let error = agents_unavailable_error(std::slice::from_ref(&author));
        let (code, list) = error.split_once(':').expect("code, then the list");
        assert_eq!(code, AGENTS_UNAVAILABLE);
        assert_eq!(
            serde_json::from_str::<Vec<UnavailableAgent>>(list).unwrap(),
            vec![author]
        );
        assert_eq!(
            list,
            r#"[{"step":"auteur","position":2,"agent":"Vibe","reviewer":false}]"#
        );
    }
}
