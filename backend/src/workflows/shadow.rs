//! Step shadows (KT-1449, KT-1459): a step re-runs beside its main execution,
//! once per shadow, on exactly the input the main step receives (same rendered
//! context, same previous outputs and variables), with what the shadow changes:
//! the agent, model or connection, the prompt, the skills. A shadow that changes
//! nothing measures how deterministic the step is.
//!
//! Only the main output continues the workflow. A shadow never runs a step that
//! acts outside Kronn, and what happens in it (an error, a stall, a budget
//! spent) settles that shadow's row and nothing else: the main step neither
//! waits for it nor fails with it.

use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::step_shadows::{self, StepShadowRow};
use crate::models::{
    RunStatus, ShadowAgent, ShadowPrompt, StepResult, StepShadow, StepType, Workflow, WorkflowRun,
    WorkflowStep,
};
use crate::AppState;

use super::shadow_artifact::ExecutionHtml;
use super::steps::StepOutcome;
use super::template::TemplateContext;

pub const MAX_SHADOWS_PER_STEP: usize = 8;
const MAX_SAMPLE_EVERY: u32 = 1000;
/// What a shadow keeps of an output: a longer one is cut, and says so with
/// [`CUT_MARKER`].
const MAX_STORED_OUTPUT_BYTES: usize = 1_000_000;
/// The start of the line that ends an output a shadow kept cut.
pub const CUT_MARKER: &str = "[output cut at ";

// A run recorded by the workflow-level shadow (KT-1449) carries its variant in
// its trigger context. No new run takes it, but such a run stays a trial: it
// never acts outside Kronn when it is resumed, and it never notifies.
pub const VARIANT_KEY: &str = "__variant__";
pub const SHADOW_OF_KEY: &str = "__shadow_of__";
pub const NORMAL: &str = "normal";

fn recorded_variant(run: &WorkflowRun) -> Option<&str> {
    run.trigger_context
        .as_ref()
        .and_then(|t| t.get(VARIANT_KEY))
        .and_then(|v| v.as_str())
        .filter(|id| *id != NORMAL)
}

/// Whether the run is a run of the retired workflow-level shadow.
pub fn is_shadow(run: &WorkflowRun) -> bool {
    recorded_variant(run).is_some()
}

/// `{{run.variant}}`: `normal` for every run a user launches; the variant a
/// run of the retired workflow-level shadow recorded.
pub fn variant(run: &WorkflowRun) -> String {
    recorded_variant(run).unwrap_or(NORMAL).to_string()
}

/// The variant of run `parent_run_id` when it is a run of the retired
/// workflow-level shadow: its sub-runs are of that variant too, so they skip
/// their external effects as well.
pub async fn parent_variant(state: &AppState, parent_run_id: &str) -> Option<String> {
    let id = parent_run_id.to_string();
    state
        .db
        .with_read_conn(move |conn| crate::db::workflows::get_run(conn, &id))
        .await
        .ok()
        .flatten()
        .and_then(|run| recorded_variant(&run).map(str::to_string))
}

fn step_matches(step: &WorkflowStep, key: &str) -> bool {
    step.id.as_deref() == Some(key) || step.name == key
}

// ─── What an execution loaded ───────────────────────────────────────────────

/// What one execution of a step loaded: what the comparison header sets side
/// by side to say what differs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ExecutionIdentity {
    pub agent: String,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// `qp-id@N` for a Quick Prompt version, `inline:<hash>` for a prompt
    /// written in the step or the shadow.
    pub prompt: String,
    /// The skills the execution loads, versions pinned as `custom-x@3`.
    #[serde(default)]
    pub skills: Vec<String>,
}

/// How a stored execution stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ShadowStatus {
    Running,
    Success,
    Failed,
    /// Not run: the step acts outside Kronn.
    Skipped,
    /// It finished having spent more than its budget.
    OverBudget,
    /// Its time budget ended it.
    TimedOut,
    /// Kronn stopped while it ran.
    Interrupted,
}

fn short_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(text.trim().as_bytes());
    digest.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn agent_name(agent: &crate::models::AgentType) -> String {
    serde_json::to_value(agent)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{agent:?}"))
}

/// The latest saved version of a Quick Prompt, 0 when it has none.
fn current_version(conn: &rusqlite::Connection, qp_id: &str) -> anyhow::Result<u32> {
    let latest: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version_index), 0) FROM quick_prompt_versions WHERE quick_prompt_id = ?1",
        rusqlite::params![qp_id],
        |row| row.get(0),
    )?;
    Ok(latest.max(0) as u32)
}

/// The skills a step loads: its own, else those of its Quick Prompt's version.
async fn effective_skills(state: &AppState, step: &WorkflowStep) -> Vec<String> {
    if !step.skill_ids.is_empty() {
        return step.skill_ids.clone();
    }
    let Some(qp_id) = step.quick_prompt_id.clone() else {
        return Vec::new();
    };
    let pinned = step.quick_prompt_version;
    state
        .db
        .with_read_conn(move |conn| {
            Ok(match pinned {
                Some(index) => {
                    crate::db::quick_prompts::get_quick_prompt_version(conn, &qp_id, index)?
                        .map(|version| version.skill_ids)
                }
                None => {
                    crate::db::quick_prompts::get_quick_prompt(conn, &qp_id)?.map(|qp| qp.skill_ids)
                }
            }
            .unwrap_or_default())
        })
        .await
        .unwrap_or_default()
}

/// The prompt a step loads, as the comparison names it.
async fn prompt_identity(state: &AppState, step: &WorkflowStep) -> String {
    if !step.prompt_template.trim().is_empty() {
        return format!("inline:{}", short_hash(&step.prompt_template));
    }
    let Some(qp_id) = step.quick_prompt_id.clone() else {
        return "inline:".to_string();
    };
    let pinned = step.quick_prompt_version;
    let lookup = qp_id.clone();
    let version = match pinned {
        Some(index) => index,
        None => state
            .db
            .with_read_conn(move |conn| current_version(conn, &lookup))
            .await
            .unwrap_or(0),
    };
    if version == 0 {
        qp_id
    } else {
        format!("{qp_id}@{version}")
    }
}

/// What `step` loads, read before its Quick Prompt is hydrated.
async fn identity_of_step(state: &AppState, step: &WorkflowStep) -> ExecutionIdentity {
    let settings = step.agent_settings.as_ref();
    ExecutionIdentity {
        agent: agent_name(&step.agent),
        model: settings
            .and_then(|s| s.model.clone())
            .or_else(|| settings.and_then(|s| s.tier.as_ref().map(|t| format!("tier:{t:?}")))),
        connection_id: settings.and_then(|s| s.connection_id.clone()),
        prompt: prompt_identity(state, step).await,
        skills: effective_skills(state, step).await,
    }
}

// ─── What a shadow changes ──────────────────────────────────────────────────

/// Runs the step on the shadow's agent: its agent, model, effort and
/// connection change; tier and the other settings stay, except what the new
/// agent cannot apply, which is dropped.
pub fn apply_shadow_agent(step: &mut WorkflowStep, choice: &ShadowAgent) {
    let settings = step
        .agent_settings
        .get_or_insert_with(crate::models::AgentSettings::default);
    settings.model = choice.model.clone().filter(|m| !m.trim().is_empty());
    settings.reasoning_effort = choice
        .reasoning_effort
        .clone()
        .filter(|e| !e.trim().is_empty());
    settings.connection_id = choice
        .connection_id
        .clone()
        .filter(|c| !c.trim().is_empty());
    if crate::agents::generation_settings::validate(
        &choice.agent,
        settings.reasoning_effort.as_deref(),
        settings.max_tokens,
    )
    .is_err()
    {
        settings.max_tokens = None;
        if crate::agents::generation_settings::validate(
            &choice.agent,
            settings.reasoning_effort.as_deref(),
            None,
        )
        .is_err()
        {
            settings.reasoning_effort = None;
        }
    }
    if settings
        .tools
        .as_ref()
        .is_some_and(|tools| tools.validate(&choice.agent).is_err())
    {
        settings.tools = None;
    }
    step.agent = choice.agent.clone();
}

/// The shadow's prompt: another Quick Prompt (a version of it) or an inline
/// text. What the step would inherit from its own Quick Prompt goes away with
/// it, the new prompt's skills loading instead.
fn apply_prompt(step: &mut WorkflowStep, prompt: &ShadowPrompt) {
    match prompt {
        ShadowPrompt::QuickPrompt { id, version } => {
            step.quick_prompt_id = Some(id.clone());
            step.quick_prompt_version = *version;
            step.prompt_template = String::new();
            step.skill_ids = Vec::new();
            step.profile_ids = Vec::new();
            step.directive_ids = Vec::new();
        }
        ShadowPrompt::Inline { template } => {
            step.prompt_template = template.clone();
            step.quick_prompt_id = None;
            step.quick_prompt_version = None;
        }
    }
}

/// The shadow's token budget handed to the agent as its generation cap, when
/// the agent takes one and it lowers the step's own.
fn apply_generation_cap(step: &mut WorkflowStep, shadow: &StepShadow) {
    let Some(cap) = shadow.budget.as_ref().and_then(|b| b.max_tokens) else {
        return;
    };
    let settings = step
        .agent_settings
        .get_or_insert_with(crate::models::AgentSettings::default);
    let lowered = settings.max_tokens.map_or(cap, |own| own.min(cap));
    if crate::agents::generation_settings::validate(
        &step.agent,
        settings.reasoning_effort.as_deref(),
        Some(lowered),
    )
    .is_ok()
    {
        settings.max_tokens = Some(lowered);
    }
}

/// Everything a shadow changes in its copy of the step.
pub async fn apply_shadow(
    state: &AppState,
    step: &mut WorkflowStep,
    shadow: &StepShadow,
    run_id: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(choice) = shadow.agent.as_ref() {
        apply_shadow_agent(step, choice);
    }
    if let Some(prompt) = shadow.prompt.as_ref() {
        apply_prompt(step, prompt);
    }
    apply_versions(state, step, shadow, run_id).await?;
    apply_generation_cap(step, shadow);
    Ok(())
}

/// The shadow's versions: skills swapped by base id (or dropped), and a Quick
/// Prompt step loading the chosen version's template and bindings.
pub async fn apply_versions(
    state: &AppState,
    step: &mut WorkflowStep,
    shadow: &StepShadow,
    run_id: Option<&str>,
) -> anyhow::Result<()> {
    let swap = |ids: &mut Vec<String>| {
        ids.retain_mut(|id| {
            let base = crate::core::skill_versions::split_pin(id)
                .map(|(base, _)| base.to_string())
                .unwrap_or_else(|_| id.clone());
            match shadow.skills.get(id).or_else(|| shadow.skills.get(&base)) {
                Some(next) if next.trim().is_empty() => false,
                Some(next) => {
                    *id = next.clone();
                    true
                }
                None => true,
            }
        });
    };
    let chosen = step.quick_prompt_id.as_ref().and_then(|id| {
        shadow
            .quick_prompt_versions
            .get(id)
            .map(|n| (id.clone(), *n))
    });
    // A step without skills of its own loads its QP's: they are read here so
    // the swap below reaches them too.
    let inherited = (step.skill_ids.is_empty() && chosen.is_none())
        .then(|| {
            step.quick_prompt_id
                .clone()
                .map(|id| (id, step.quick_prompt_version))
        })
        .flatten();
    let (version, current_skills) = state
        .db
        .with_read_conn(move |conn| {
            let version = match chosen {
                Some((id, n)) => crate::db::quick_prompts::get_quick_prompt_version(conn, &id, n)?,
                None => None,
            };
            let skills = match inherited {
                Some((id, Some(index))) => {
                    crate::db::quick_prompts::get_quick_prompt_version(conn, &id, index)?
                        .map(|version| version.skill_ids)
                }
                Some((id, None)) => {
                    crate::db::quick_prompts::get_quick_prompt(conn, &id)?.map(|qp| qp.skill_ids)
                }
                None => None,
            };
            Ok((version, skills))
        })
        .await?;
    if let Some(version) = version {
        // Step fields win over the QP's at hydration: setting them here makes
        // the chosen version's content the one that runs.
        if step.prompt_template.is_empty() {
            step.prompt_template = version.prompt_template.clone();
        }
        if step.skill_ids.is_empty() {
            step.skill_ids = version.skill_ids.clone();
        }
        if step.profile_ids.is_empty() {
            step.profile_ids = version.profile_ids.clone();
        }
        if step.directive_ids.is_empty() {
            step.directive_ids = version.directive_ids.clone();
        }
        // Hydration then loads this same version for what the step leaves out.
        step.quick_prompt_version = Some(version.version_index);
    }
    let inherits_skills = step.skill_ids.is_empty();
    if inherits_skills {
        if let Some(skills) = current_skills {
            step.skill_ids = skills;
        }
    }
    let before = step.skill_ids.len();
    swap(&mut step.skill_ids);
    // An empty list inherits the Quick Prompt's at hydration, which would hand
    // back what the shadow dropped: the step then takes its Quick Prompt's
    // content now, and keeps no link that could restore it.
    if inherits_skills && before > 0 && step.skill_ids.is_empty() {
        if let Err(error) =
            super::quick_prompt_hydrate::hydrate_step_from_quick_prompt(step, &state.db, run_id)
                .await
        {
            anyhow::bail!("Ombre « {} » : {error}", shadow.id);
        }
        step.skill_ids = Vec::new();
        step.quick_prompt_id = None;
        step.quick_prompt_version = None;
    }
    Ok(())
}

/// The identity a shadow's step takes, with the prompt it names.
async fn identity_of_shadow(
    state: &AppState,
    original: &WorkflowStep,
    varied: &WorkflowStep,
    shadow: &StepShadow,
) -> ExecutionIdentity {
    let mut identity = identity_of_step(state, varied).await;
    // `varied` has its Quick Prompt content copied in: the prompt is named
    // from what the shadow chose, not from the copy.
    identity.prompt = match shadow.prompt.as_ref() {
        Some(ShadowPrompt::Inline { template }) => format!("inline:{}", short_hash(template)),
        Some(ShadowPrompt::QuickPrompt { id, version }) => {
            let mut named = original.clone();
            named.prompt_template = String::new();
            named.quick_prompt_id = Some(id.clone());
            named.quick_prompt_version = *version;
            prompt_identity(state, &named).await
        }
        None => {
            let mut named = original.clone();
            if let Some(n) = original
                .quick_prompt_id
                .as_ref()
                .and_then(|id| shadow.quick_prompt_versions.get(id))
            {
                named.quick_prompt_version = Some(*n);
                named.prompt_template = String::new();
            }
            prompt_identity(state, &named).await
        }
    };
    identity
}

// ─── Which shadows a run starts ─────────────────────────────────────────────

/// Whether `shadow` covers the project of `run`.
fn covers_project(workflow: &Workflow, shadow: &StepShadow, run: &WorkflowRun) -> bool {
    let project = run.project_id.as_ref().or(workflow.project_id.as_ref());
    shadow.project_ids.is_empty()
        || project.is_some_and(|project| shadow.project_ids.contains(project))
}

/// Whether the run, the `ordinal`-th normal run of its workflow, is one the
/// shadow samples: one in `sample_every`, the first included.
fn is_sampled(shadow: &StepShadow, ordinal: u64) -> bool {
    let every = u64::from(shadow.sample_every.unwrap_or(1).max(1));
    ordinal.saturating_sub(1).is_multiple_of(every)
}

/// Whether a step runs shadows at all: one that acts outside Kronn or waits for
/// a person never does.
pub fn can_run_shadows(step: &WorkflowStep) -> bool {
    matches!(step.step_type, StepType::Agent)
        && !step.external_effect
        && !matches!(step.step_type, StepType::Gate)
}

/// What the runner hands over about the main execution of the step: the same
/// input every shadow receives.
#[derive(Clone)]
pub struct ShadowInput {
    pub project_path: String,
    pub project_id: Option<String>,
    pub work_dir: String,
    pub tokens: crate::models::TokensConfig,
    pub agents: crate::models::AgentsConfig,
    pub ollama_context_overrides: HashMap<String, u64>,
    /// The step's template context, as the main step renders its prompt.
    pub ctx: TemplateContext,
    /// The run's state before the main step consumed a Gate's feedback: the
    /// feedback reaches the shadows' prompts too.
    pub run_state: HashMap<String, String>,
    /// The run's own cancellation token: stopping the run stops its shadows.
    pub cancel: tokio_util::sync::CancellationToken,
    /// The run's worktree recipe: a shadow's checkout runs its `after_create`.
    pub hooks: Option<crate::models::WorkspaceHooks>,
}

/// The `cancel_registry` key of one shadow. Every shadow of a run starts with
/// [`registry_prefix`], so cancelling a run tree finds them all, including
/// those that outlive the run's runner.
fn registry_key(run_id: &str, index: usize, shadow_id: &str) -> String {
    format!("{}{index}:{shadow_id}", registry_prefix(run_id))
}

/// What the `cancel_registry` keys of every shadow of `run_id` start with.
pub(crate) fn registry_prefix(run_id: &str) -> String {
    format!("shadow:{run_id}:")
}

/// The run a `cancel_registry` key belongs to, when it is a shadow's.
pub fn run_of_registry_key(key: &str) -> Option<&str> {
    key.strip_prefix("shadow:")?.split(':').next()
}

type ShadowRegistry = std::sync::Mutex<HashMap<String, tokio_util::sync::CancellationToken>>;

/// How many shadows of `run_id` are still running: each leaves the registry
/// when its task ends, after its last write.
fn running_in(registry: &ShadowRegistry, run_id: &str) -> usize {
    let prefix = registry_prefix(run_id);
    registry.lock().map_or(0, |registry| {
        registry
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .count()
    })
}

fn running_shadows(state: &AppState, run_id: &str) -> usize {
    running_in(&state.cancel_registry, run_id)
}

/// Waits until no shadow of `run_id` runs any more (KT-2197, KT-2489), or
/// until `deadline`, the run's time limit: `false` when the limit came first.
pub async fn wait_for_run_shadows_until(
    state: &AppState,
    run_id: &str,
    deadline: tokio::time::Instant,
) -> bool {
    wait_until_in(&state.cancel_registry, run_id, deadline).await
}

async fn wait_until_in(
    registry: &ShadowRegistry,
    run_id: &str,
    deadline: tokio::time::Instant,
) -> bool {
    let shadows = running_in(registry, run_id);
    if shadows == 0 {
        return true;
    }
    tracing::info!(run_id, shadows, "waiting for the run's shadows to end");
    loop {
        // The deadline first: a shadow that ended past it did not end in time.
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        if running_in(registry, run_id) == 0 {
            return true;
        }
        tokio::time::sleep(super::shadow_merge::poll_interval().min(deadline - now)).await;
    }
}

/// Stops every shadow of `run_id` still running and waits until their tasks
/// have ended, so nothing of theirs runs or writes once this returns.
pub async fn stop_run_shadows(state: &AppState, run_id: &str) {
    let prefix = registry_prefix(run_id);
    let tokens: Vec<tokio_util::sync::CancellationToken> =
        state.cancel_registry.lock().map_or_else(
            |_| Vec::new(),
            |registry| {
                registry
                    .iter()
                    .filter(|(key, _)| key.starts_with(&prefix))
                    .map(|(_, token)| token.clone())
                    .collect()
            },
        );
    if tokens.is_empty() {
        return;
    }
    tracing::info!(run_id, shadows = tokens.len(), "stopping the run's shadows");
    for token in tokens {
        token.cancel();
    }
    while running_shadows(state, run_id) > 0 {
        tokio::time::sleep(super::shadow_merge::poll_interval()).await;
    }
}

/// Starts the shadows of `step`, the main execution of which sits at
/// `result_index` of the run's results. Which shadows run, and their rows, are
/// settled before it returns, so a merge (KT-1544) knows what to wait for; the
/// shadows themselves run in the background and none is awaited. `step` is the
/// step as the workflow defines it, before its Quick Prompt is hydrated. A
/// shadow that cannot start is only logged.
pub async fn start_for_step(
    state: &AppState,
    workflow: &Workflow,
    run: &WorkflowRun,
    step: &WorkflowStep,
    result_index: usize,
    input: &ShadowInput,
) {
    // The pinned definition goes away when the run finishes. Keep the
    // decision the runner saw, before any shadow is sampled or launched.
    let setting = match step.shadow_merge.as_ref() {
        None => "unset",
        Some(merge) if merge.enabled => "enabled",
        Some(_) => "disabled",
    };
    tracing::info!(
        run_id = %run.id,
        result_index,
        shadows = step.shadows.len(),
        shadow_merge = %setting,
        "step shadow configuration"
    );
    if step.shadows.iter().all(|shadow| !shadow.enabled) {
        return;
    }
    if let Err(error) =
        run_step_shadows(state, workflow, run, step, result_index, input.clone()).await
    {
        tracing::warn!(
            run_id = %run.id, step = %step.name,
            "step shadows not started: {error}"
        );
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn blank_row(
    run: &WorkflowRun,
    step: &WorkflowStep,
    index: usize,
    shadow_id: &str,
) -> StepShadowRow {
    StepShadowRow {
        run_id: run.id.clone(),
        result_index: index as u32,
        step_name: step.name.clone(),
        shadow_id: shadow_id.to_string(),
        label: String::new(),
        status: ShadowStatus::Running,
        identity: ExecutionIdentity::default(),
        output: String::new(),
        tokens_used: None,
        duration_ms: None,
        cost_usd: None,
        cost_unknown_reason: None,
        model: None,
        stopped: None,
        started_at: now(),
        finished_at: None,
    }
}

async fn run_step_shadows(
    state: &AppState,
    workflow: &Workflow,
    run: &WorkflowRun,
    step: &WorkflowStep,
    index: usize,
    input: ShadowInput,
) -> anyhow::Result<()> {
    // Sampling counts the normal runs of the workflow, so it is read once.
    let ordinal = if step
        .shadows
        .iter()
        .any(|shadow| shadow.sample_every.is_some_and(|every| every > 1))
    {
        let counted = run.clone();
        Some(
            state
                .db
                .with_read_conn(move |conn| {
                    crate::db::workflows::normal_run_ordinal(conn, &counted)
                })
                .await?,
        )
    } else {
        None
    };
    let wanted: Vec<StepShadow> = step
        .shadows
        .iter()
        .filter(|shadow| shadow.enabled && covers_project(workflow, shadow, run))
        .filter(|shadow| {
            shadow.sample_every.is_none_or(|every| every <= 1)
                || ordinal.is_some_and(|ordinal| is_sampled(shadow, ordinal))
        })
        .cloned()
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }

    // The main tree as the step receives it, read before any shadow starts and
    // before the main execution does: every shadow starts from the step's
    // input, never from its half-done work. A step that runs no agent needs none.
    // Read before any row exists: a run stopped meanwhile leaves none running.
    // KT-2572 — a run without a project has no tree to copy: each shadow gets
    // an empty directory of its own instead of a checkout.
    let without_project = input.project_path.is_empty();
    let snapshot = if can_run_shadows(step) && !without_project {
        Some(std::sync::Arc::new(
            snapshot_main(&input.work_dir)
                .await
                .map_err(|error| error.to_string()),
        ))
    } else {
        None
    };

    // The main execution: what it loads, set beside what each shadow loads.
    let mut main = blank_row(run, step, index, step_shadows::MAIN);
    main.identity = identity_of_step(state, step).await;
    let stored = main.clone();
    state
        .db
        .with_conn(move |conn| step_shadows::insert(conn, &stored))
        .await?;

    // Each shadow has its row before any runs: a merge waiting on it finds it
    // running, never absent.
    for shadow in &wanted {
        let mut row = blank_row(run, step, index, &shadow.id);
        row.label = shadow.display_label().to_string();
        let _ = state
            .db
            .with_conn(move |conn| step_shadows::insert(conn, &row))
            .await;
    }

    let input = std::sync::Arc::new(input);
    for shadow in wanted {
        let (state, workflow, run, step, input, snapshot) = (
            state.clone(),
            workflow.clone(),
            run.clone(),
            step.clone(),
            input.clone(),
            snapshot.clone(),
        );
        // Registered before the task starts, so a cancel that lands right after
        // this returns still finds the shadow. The guard leaves the registry
        // when the shadow ends.
        let stop = crate::CancelGuard::insert(
            &state.cancel_registry,
            registry_key(&run.id, index, &shadow.id),
        );
        tokio::spawn(async move {
            // A panic in the shadow settles its row; it never reaches the step.
            let (failed_state, failed_run, failed_step, failed_shadow) =
                (state.clone(), run.clone(), step.clone(), shadow.clone());
            let started = Instant::now();
            let run_cancel = input.cancel.clone();
            // Its own checkout, from the main execution's HEAD: the shadow never
            // writes in the main work_dir. A step it skips needs none.
            let checkout = if let Some(snapshot) = snapshot.as_deref() {
                let opened: Result<ShadowCheckout, String> = async {
                    let snapshot = snapshot.as_ref().map_err(|error| error.clone())?;
                    let plan = plan_checkout(&input, &run.id, index, &shadow.id)
                        .map_err(|error| error.to_string())?;
                    // Recorded before it is made: a restart at any point leaves
                    // a row that names it, and the next boot removes it.
                    record_checkout(&state.db, &run.id, index, &shadow.id, &plan).await;
                    match open_planned(&input, &plan, snapshot).await {
                        Ok(checkout) => Ok(checkout),
                        Err(error) => {
                            if remove_recorded(&plan).await {
                                release_checkout(&state.db, &run.id, index, &shadow.id, &plan.path)
                                    .await;
                            }
                            Err(error.to_string())
                        }
                    }
                }
                .await;
                match opened {
                    Ok(checkout) => Some(checkout),
                    Err(error) => {
                        let why = format!(
                            "No isolated checkout for the shadow, so it did not run: {error}"
                        );
                        settle_unstarted(&state, &run, &step, index, &shadow, why).await;
                        return;
                    }
                }
            } else {
                None
            };
            let mut shadow_input = (*input).clone();
            // Named anew each time: a step run again never meets the directory
            // of a shadow of its earlier run.
            let scratch = (without_project && can_run_shadows(&step))
                .then(|| format!("shadow-{index}-{}", uuid::Uuid::new_v4()));
            if let Some(name) = &scratch {
                match crate::core::run_dirs::ensure_scratch(&run.id, name) {
                    Ok(dir) => shadow_input.work_dir = dir.to_string_lossy().into_owned(),
                    Err(error) => {
                        let why = format!(
                            "No directory of its own for the shadow, so it did not run: {error}"
                        );
                        settle_unstarted(&state, &run, &step, index, &shadow, why).await;
                        return;
                    }
                }
            }
            if let Some(checkout) = &checkout {
                shadow_input.work_dir = checkout.path().to_string_lossy().into_owned();
            }
            let mut attempt = tokio::spawn(async move {
                run_one(
                    &state,
                    &workflow,
                    &run,
                    &step,
                    index,
                    &shadow,
                    &shadow_input,
                )
                .await
            });
            // Stopping the run, or cancelling its tree, stops the shadow: the
            // task is dropped where it stands, so nothing it was doing lands.
            let joined = tokio::select! {
                biased;
                _ = stop.token.cancelled() => None,
                _ = run_cancel.cancelled() => None,
                joined = &mut attempt => Some(joined),
            };
            match joined {
                None => {
                    attempt.abort();
                    let _ = (&mut attempt).await;
                    settle_stopped(
                        &failed_state,
                        &failed_run,
                        &failed_step,
                        index,
                        &failed_shadow,
                        started,
                        run_cancel.is_cancelled(),
                    )
                    .await;
                }
                Some(Err(join)) => {
                    let mut row = blank_row(&failed_run, &failed_step, index, &failed_shadow.id);
                    row.label = failed_shadow.display_label().to_string();
                    row.status = ShadowStatus::Failed;
                    row.stopped = Some(format!("The shadow crashed: {join}"));
                    row.finished_at = Some(now());
                    let _ = failed_state
                        .db
                        .with_conn(move |conn| step_shadows::finish(conn, &row))
                        .await;
                }
                Some(Ok(())) => {}
            }
            // Ended, stopped or crashed: its directory goes in every case.
            if let Some(name) = &scratch {
                crate::core::run_dirs::remove_scratch(&failed_run.id, Some(name));
            }
            if let Some(checkout) = checkout {
                let path = checkout.path().to_path_buf();
                if close_checkout(checkout).await {
                    release_checkout(
                        &failed_state.db,
                        &failed_run.id,
                        index,
                        &failed_shadow.id,
                        &path,
                    )
                    .await;
                }
            }
        });
    }
    Ok(())
}

// ─── Isolated checkout ──────────────────────────────────────────────────────

/// The throwaway git worktree a shadow runs in: made from the HEAD of the main
/// execution's work_dir when the shadow starts, removed, branch included, when
/// it ends. A shadow never writes in the main execution's work_dir.
pub(super) struct ShadowCheckout {
    workspace: super::workspace::Workspace,
    repo: std::path::PathBuf,
}

/// Where a shadow's checkout lives: kept on its row (`checkout_json`) from
/// before it is made until it is removed, so the boot removes one a restart or
/// a failed removal left behind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct CheckoutRecord {
    repo: std::path::PathBuf,
    /// The name and id the workspace is made with; path and branch follow.
    name: String,
    unique: String,
    path: std::path::PathBuf,
    branch: String,
}

impl ShadowCheckout {
    pub(super) fn path(&self) -> &std::path::Path {
        &self.workspace.path
    }
}

/// What every shadow of a step starts from: the main tree's HEAD and its
/// uncommitted work, read once before any shadow and before the main execution
/// starts, so a commit or a half-done edit of the main step never reaches one.
#[derive(Debug)]
pub(super) struct MainSnapshot {
    sha: String,
    /// Tracked changes and untracked, non-ignored files, as one binary patch
    /// against `sha`.
    patch: Vec<u8>,
}

/// The patch that adds the link `path` pointing at `target`, as `git diff` writes
/// it. Both are patch text: a name is quoted the way git quotes one, and a target
/// holding a line break, which would end the line and open another patch, is
/// refused, as is one that is no UTF-8.
fn new_link_patch(path: &str, target: &std::path::Path) -> anyhow::Result<String> {
    let Some(target) = target.to_str() else {
        anyhow::bail!("the link {path} points at a name that is no UTF-8");
    };
    if target.chars().any(char::is_control) {
        anyhow::bail!("the link {path} points at a name holding a control character");
    }
    let (old, new) = (patch_name("a/", path), patch_name("b/", path));
    Ok(format!(
        "diff --git {old} {new}\nnew file mode 120000\n--- /dev/null\n+++ {new}\n\
         @@ -0,0 +1 @@\n+{target}\n\\ No newline at end of file\n"
    ))
}

/// `prefix` and `path` as a patch names a file: as is, or between double quotes
/// with git's escapes when the name holds a quote, a backslash, a control
/// character or a byte outside ASCII.
fn patch_name(prefix: &str, path: &str) -> String {
    let name = format!("{prefix}{path}");
    if !name
        .bytes()
        .any(|byte| byte == b'"' || byte == b'\\' || !(0x20..0x7f).contains(&byte))
    {
        return name;
    }
    let mut quoted = String::from("\"");
    for byte in name.bytes() {
        match byte {
            b'"' => quoted.push_str("\\\""),
            b'\\' => quoted.push_str("\\\\"),
            b'\n' => quoted.push_str("\\n"),
            b'\t' => quoted.push_str("\\t"),
            0x20..=0x7e => quoted.push(char::from(byte)),
            _ => quoted.push_str(&format!("\\{byte:03o}")),
        }
    }
    quoted.push('"');
    quoted
}

/// Reads the [`MainSnapshot`] of `work_dir` without writing to it: the tracked
/// changes are diffed against HEAD, each untracked, non-ignored file against
/// nothing. git diffs a link as a link and lists a linked folder as one entry,
/// never what it holds, so nothing outside the tree is read.
pub(super) async fn snapshot_main(work_dir: &str) -> anyhow::Result<MainSnapshot> {
    let dir = std::path::PathBuf::from(work_dir);
    let label = work_dir.to_string();
    let timeout = crate::core::lane_git::snapshot::judge_timeout();
    tokio::task::spawn_blocking(move || -> anyhow::Result<MainSnapshot> {
        // `work_dir` may be the run's worktree, which an agent writes: git is
        // pinned to the registered repository, never discovered from its `.git`.
        let git = |args: &[&str]| -> anyhow::Result<std::process::Output> {
            let mut cmd = crate::core::lane_git::git(&dir).map_err(anyhow::Error::msg)?;
            cmd.args(args).current_dir(&dir);
            // A `-c key=value` ahead of the subcommand is not its name.
            let name = if args[0] == "-c" { args[2] } else { args[0] };
            bounded_git(cmd, &[], timeout, name)
        };
        let failed = |what: &str, out: &std::process::Output| {
            anyhow::anyhow!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim())
        };
        let head = git(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
        let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
        if !head.status.success() || sha.is_empty() {
            anyhow::bail!("{label} is not a git checkout with a commit");
        }
        // The user's diff settings never shape the patch: `diff.noprefix` would
        // let `git apply` strip a real folder, `color.diff` would add escapes.
        let tracked = git(&[
            "diff",
            "--binary",
            "--no-color",
            "--no-relative",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--no-ext-diff",
            "--no-textconv",
            &sha,
            "--",
        ])?;
        if !tracked.status.success() {
            return Err(failed(
                "the main tree's changes could not be read",
                &tracked,
            ));
        }
        let mut patch = tracked.stdout;
        let untracked = git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
        if !untracked.status.success() {
            return Err(failed(
                "the main tree's new files could not be listed",
                &untracked,
            ));
        }
        for path in untracked
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let path = String::from_utf8_lossy(path);
            // An untracked nested repository (a library an agent cloned to
            // read it) is listed as one `dir/` entry: git tracks nothing in
            // it, and `--no-index` cannot diff a folder, so it stays out.
            if path.ends_with('/') {
                continue;
            }
            // A link is carried as a link: `--no-index` would follow it into its folder.
            if let Ok(target) = std::fs::read_link(dir.join(path.as_ref())) {
                patch.extend_from_slice(new_link_patch(&path, &target)?.as_bytes());
                continue;
            }
            // `--no-index` exits 1 when the two sides differ, which a new file always does.
            // `core.safecrlf=false`: under `eol=crlf` or `core.autocrlf` git warns that
            // an LF file would be converted, and that warning is no read failure.
            let added = git(&[
                "-c",
                "core.safecrlf=false",
                "diff",
                "--binary",
                "--no-color",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--no-ext-diff",
                "--no-textconv",
                "--no-index",
                "--",
                "/dev/null",
                &path,
            ])?;
            if added.status.code() != Some(1) || !added.stderr.is_empty() {
                return Err(failed(
                    "a new file of the main tree could not be read",
                    &added,
                ));
            }
            patch.extend_from_slice(&added.stdout);
        }
        Ok(MainSnapshot { sha, patch })
    })
    .await?
}

/// Where the checkout of one shadow goes. Its folder and branch carry a fresh
/// id, so two shadows, or two runs of the same one, never meet.
pub(super) fn plan_checkout(
    input: &ShadowInput,
    run_id: &str,
    index: usize,
    shadow_id: &str,
) -> anyhow::Result<CheckoutRecord> {
    // Beside the project's own run worktrees, never inside the main execution's
    // tree: the project's path as the host sees it, as the runner resolves it
    // for a run worktree (in Docker the stored path is the host's), and no
    // shadow when it is not a folder.
    let repo = crate::core::scanner::resolve_host_path(&input.project_path);
    if !repo.is_dir() {
        anyhow::bail!(
            "the project's repository {} is not a folder here",
            repo.display()
        );
    }
    let name = format!(
        "shadow-{}-{index}-{shadow_id}",
        &run_id[..8.min(run_id.len())]
    );
    let unique = uuid::Uuid::new_v4().to_string();
    let path = crate::core::worktree::worktree_base_dir(&repo)
        .join(super::workspace::build_worktree_dir_name(&name, &unique));
    let branch = super::workspace::build_branch_name(&name, &unique);
    Ok(CheckoutRecord {
        repo,
        name,
        unique,
        path,
        branch,
    })
}

/// Creates the checkout of one shadow from the main tree as it stands now: see
/// [`snapshot_main`], [`plan_checkout`] and [`open_planned`].
#[cfg(test)]
pub(super) async fn open_checkout(
    input: &ShadowInput,
    run_id: &str,
    index: usize,
    shadow_id: &str,
) -> anyhow::Result<ShadowCheckout> {
    let snapshot = snapshot_main(&input.work_dir).await?;
    let plan = plan_checkout(input, run_id, index, shadow_id)?;
    open_planned(input, &plan, &snapshot).await
}

/// Makes the planned checkout from `snapshot`: its HEAD, then its uncommitted
/// work, then the run's `after_create` hook. A failing hook fails the shadow,
/// as it fails a run worktree. When the checkout cannot be made whole, it is
/// removed again.
pub(super) async fn open_planned(
    input: &ShadowInput,
    plan: &CheckoutRecord,
    snapshot: &MainSnapshot,
) -> anyhow::Result<ShadowCheckout> {
    // The agent configs come after the patch: a tracked or new config of the
    // main tree is the patch's, the project's copy only fills what it lacks.
    let workspace = super::workspace::Workspace::create_before_hooks_without_configs(
        &plan.repo,
        &plan.name,
        &plan.unique,
        input.hooks.clone(),
        Some(&snapshot.sha),
    )
    .await?;
    let checkout = ShadowCheckout {
        workspace,
        repo: plan.repo.clone(),
    };
    let prepared = async {
        apply_patch(checkout.path(), &snapshot.patch).await?;
        crate::core::worktree::copy_missing_agent_configs(&plan.repo, checkout.path());
        checkout.workspace.after_create().await
    }
    .await;
    if let Err(error) = prepared {
        close_checkout(checkout).await;
        return Err(error);
    }
    Ok(checkout)
}

/// `cmd` run to its end within `timeout`, `input` on its standard input. Past
/// the bound its process group is killed: a git that hangs (on a FIFO
/// `.gitignore`, say) never outlives the run that dropped the shadow. The bound
/// is read by the caller, on its own thread, before the blocking task starts.
fn bounded_git(
    mut cmd: std::process::Command,
    input: &[u8],
    timeout: std::time::Duration,
    what: &str,
) -> anyhow::Result<std::process::Output> {
    match crate::core::cmd::run_bounded_output(&mut cmd, input, timeout)? {
        crate::core::cmd::BoundedOutput::Exited(output) => Ok(output),
        crate::core::cmd::BoundedOutput::TimedOut => anyhow::bail!(
            "git {what} did not finish within its {} s timeout",
            timeout.as_secs_f32()
        ),
    }
}

/// Applies the main tree's uncommitted work to `checkout`. `git apply` refuses
/// to write past a link, so the patch never lands outside the checkout.
async fn apply_patch(checkout: &std::path::Path, patch: &[u8]) -> anyhow::Result<()> {
    if patch.is_empty() {
        return Ok(());
    }
    let (to, patch) = (checkout.to_path_buf(), patch.to_vec());
    let timeout = crate::core::lane_git::snapshot::judge_timeout();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        // The checkout is a worktree a shadow agent writes: git is pinned to
        // the registered repository.
        let mut apply = crate::core::lane_git::git(&to).map_err(anyhow::Error::msg)?;
        apply
            .args(["apply", "--binary", "--whitespace=nowarn", "-"])
            .current_dir(&to);
        let applied = bounded_git(apply, &patch, timeout, "apply")?;
        if !applied.status.success() {
            anyhow::bail!(
                "the main tree's changes do not apply to the shadow's checkout: {}",
                String::from_utf8_lossy(&applied.stderr).trim()
            );
        }
        Ok(())
    })
    .await?
}

/// Adds the checkout of one attempt to the list its row names. A replay reuses
/// the row of the attempt it follows, which may still run: each stays named
/// until its own removal. A failure is logged: the shadow still runs, its
/// checkout is removed when it ends.
async fn record_checkout(
    db: &crate::db::Database,
    run_id: &str,
    index: usize,
    shadow_id: &str,
    plan: &CheckoutRecord,
) {
    let record = match serde_json::to_value(plan) {
        Ok(record) => record,
        Err(error) => {
            tracing::warn!("shadow checkout not recorded: {error}");
            return;
        }
    };
    let (run_id, shadow_id) = (run_id.to_string(), shadow_id.to_string());
    let written = db
        .with_conn(move |conn| {
            step_shadows::add_checkout(conn, &run_id, index as u32, &shadow_id, record)
        })
        .await;
    if let Err(error) = written {
        tracing::warn!("shadow checkout not recorded: {error}");
    }
}

/// Clears the checkout made at `path` from its row's list, and no other: an
/// overlapping attempt's checkout stays named.
async fn release_checkout(
    db: &crate::db::Database,
    run_id: &str,
    index: usize,
    shadow_id: &str,
    path: &std::path::Path,
) {
    let (run_id, shadow_id, path) = (
        run_id.to_string(),
        shadow_id.to_string(),
        path.to_string_lossy().into_owned(),
    );
    let written = db
        .with_conn(move |conn| {
            step_shadows::drop_checkout(conn, &run_id, index as u32, &shadow_id, &path)
        })
        .await;
    if let Err(error) = written {
        tracing::warn!("shadow checkout not released: {error}");
    }
}

/// Removes a recorded checkout and its branch, whatever is left of them; true
/// when nothing of it remains. A folder already gone counts as removed.
fn remove_recorded_blocking(record: &CheckoutRecord) -> bool {
    // A repository gone takes its `.kronn/worktrees` with it: nothing is left,
    // and the boot stops retrying the row.
    if !record.repo.is_dir() {
        return true;
    }
    if record.path.exists() {
        // As for a run worktree: a worktree an agent registered inside the
        // checkout goes first.
        if let Err(error) =
            crate::core::worktree::remove_nested_worktrees(&record.repo, &record.path)
        {
            tracing::warn!(path = %record.path.display(), "worktrees inside the shadow checkout not removed: {error}");
        }
        if let Err(error) = crate::core::worktree::remove_owned_worktree(&record.repo, &record.path)
        {
            tracing::warn!(path = %record.path.display(), "shadow checkout not removed: {error}");
            return false;
        }
    }
    delete_branch(&record.repo, &record.branch)
}

async fn remove_recorded(record: &CheckoutRecord) -> bool {
    let record = record.clone();
    tokio::task::spawn_blocking(move || remove_recorded_blocking(&record))
        .await
        .unwrap_or(false)
}

/// Deletes the shadow's local branch; true when it is gone, or never was.
fn delete_branch(repo: &std::path::Path, branch: &str) -> bool {
    // Only a shadow's own branch: a row read back from the database never
    // names another branch for deletion.
    if !branch.starts_with("kronn/shadow-") {
        tracing::warn!(branch, "not a shadow branch, left in place");
        return true;
    }
    // Both git calls are bounded, their process group killed past the bound:
    // a repository whose `.git/config` is a FIFO never blocks the boot pass.
    let timeout = crate::core::lane_git::snapshot::judge_timeout();
    let exists = {
        // lane-git-allow: the registered checkout, not a worktree an agent writes.
        let mut cmd = crate::core::cmd::project_git_cmd();
        cmd.args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .current_dir(repo);
        bounded_git(cmd, &[], timeout, "rev-parse").map(|out| out.status.success())
    };
    match exists {
        Ok(false) => return true,
        Err(error) => {
            tracing::warn!(branch, "shadow branch not checked: {error}");
            return false;
        }
        Ok(true) => {}
    }
    let mut cmd = crate::core::cmd::project_git_cmd();
    cmd.args(["branch", "-D", branch]).current_dir(repo);
    match bounded_git(cmd, &[], timeout, "branch -D") {
        Ok(out) if out.status.success() => true,
        other => {
            tracing::warn!(branch, "shadow branch not deleted: {other:?}");
            false
        }
    }
}

/// Boot pass: removes every shadow checkout a row still names, left by a
/// restart or a failed removal. No shadow survives a restart, so none is in use.
/// A row whose checkout is gone is cleared; one that resists stays for the next boot.
fn boot_remove_checkouts(
    conn: &rusqlite::Connection,
    _: &mut crate::db::BootReport,
) -> anyhow::Result<()> {
    let recorded = match step_shadows::recorded_checkouts(conn) {
        Ok(recorded) => recorded,
        Err(error) => {
            tracing::warn!("shadow checkouts not listed: {error}");
            return Ok(());
        }
    };
    let mut removed = 0;
    for (run_id, index, shadow_id, json) in recorded {
        // One row can name several checkouts: each is removed and dropped on
        // its own, so one that resists stays for the next boot.
        let records = step_shadows::checkout_records(&json);
        if records.is_empty() {
            tracing::warn!(
                run_id,
                shadow_id,
                "unreadable shadow checkout record dropped"
            );
            let _ = step_shadows::set_checkout(conn, &run_id, index, &shadow_id, None);
            continue;
        }
        for value in records {
            let gone = match serde_json::from_value::<CheckoutRecord>(value) {
                Ok(record) => remove_recorded_blocking(&record)
                    .then(|| record.path.to_string_lossy().into_owned()),
                Err(error) => {
                    tracing::warn!(
                        run_id,
                        shadow_id,
                        "unreadable shadow checkout record dropped: {error}"
                    );
                    Some(String::new())
                }
            };
            let dropped = gone.is_some_and(|path| {
                // A record with no readable path cannot be matched: the row is cleared.
                if path.is_empty() {
                    step_shadows::set_checkout(conn, &run_id, index, &shadow_id, None).is_ok()
                } else {
                    step_shadows::drop_checkout(conn, &run_id, index, &shadow_id, &path).is_ok()
                }
            });
            if dropped {
                removed += 1;
            }
        }
    }
    if removed > 0 {
        tracing::info!("Removed {removed} shadow checkout(s) left by a restart");
    }
    Ok(())
}
inventory::submit! { crate::db::BootStep { order: 110, run: boot_remove_checkouts } }

/// Removes the shadow's checkout and its local branch: what it wrote goes with
/// them. True when both are gone; otherwise the row keeps naming the checkout
/// and the next boot removes it.
pub(super) async fn close_checkout(checkout: ShadowCheckout) -> bool {
    let ShadowCheckout { workspace, repo } = checkout;
    // As for a run worktree: what after_create started is stopped, and a failing
    // or hung teardown hook never keeps the checkout.
    if workspace.path.is_dir() {
        if let Err(error) = workspace.before_remove().await {
            tracing::warn!(
                path = %workspace.path.display(),
                "shadow before_remove hook failed, removing the checkout anyway: {error:#}"
            );
        }
    }
    let record = CheckoutRecord {
        repo,
        name: String::new(),
        unique: String::new(),
        path: workspace.path.clone(),
        branch: workspace.branch.clone(),
    };
    remove_recorded(&record).await
}

/// Settles the row of a shadow that got no directory to run in.
async fn settle_unstarted(
    state: &AppState,
    run: &WorkflowRun,
    step: &WorkflowStep,
    index: usize,
    shadow: &StepShadow,
    why: String,
) {
    let mut row = blank_row(run, step, index, &shadow.id);
    row.label = shadow.display_label().to_string();
    row.status = ShadowStatus::Failed;
    row.stopped = Some(why);
    row.finished_at = Some(now());
    let _ = state
        .db
        .with_conn(move |conn| step_shadows::finish(conn, &row))
        .await;
}

/// Settles the row of a shadow stopped with its run. It is the last write the
/// shadow makes: what it had produced is dropped, only the identity it loaded
/// is kept for the comparison.
async fn settle_stopped(
    state: &AppState,
    run: &WorkflowRun,
    step: &WorkflowStep,
    index: usize,
    shadow: &StepShadow,
    started: Instant,
    cancelled: bool,
) {
    let mut row = blank_row(run, step, index, &shadow.id);
    row.label = shadow.display_label().to_string();
    row.status = ShadowStatus::Interrupted;
    // A guard or the run's time limit stops a run without cancelling it.
    row.stopped = Some(if cancelled {
        "Stopped with its run: the run was cancelled".into()
    } else {
        "Stopped with its run: the run was stopped".into()
    });
    row.duration_ms = Some(started.elapsed().as_millis() as u64);
    row.finished_at = Some(now());
    let _ = state
        .db
        .with_conn(move |conn| {
            let known = step_shadows::list_for_run(conn, &row.run_id)?
                .into_iter()
                .find(|known| {
                    known.result_index == row.result_index && known.shadow_id == row.shadow_id
                });
            if let Some(known) = known {
                row.identity = known.identity;
                row.started_at = known.started_at;
            }
            step_shadows::finish(conn, &row)
        })
        .await;
}

/// A total can be a lower bound when only some attempts reported a cost.
/// Preserve the first explanation alongside any known amount.
pub(super) fn missing_cost_reason(result: &StepResult) -> Option<String> {
    result
        .agent_provenance
        .as_ref()?
        .attempts
        .iter()
        .filter(|a| a.cost_usd.is_none())
        .find_map(|a| a.cost_unknown_reason.clone())
}

/// What a shadow spent: tokens, and the cost of the attempts that report one.
pub(super) fn spent(result: &StepResult) -> (u64, Option<f64>, Option<String>) {
    let mut cost: Option<f64> = None;
    let mut model: Option<String> = None;
    let mut attempted_tokens = 0_u64;
    if let Some(provenance) = result.agent_provenance.as_ref() {
        for attempt in &provenance.attempts {
            attempted_tokens = attempted_tokens.saturating_add(attempt.tokens_used.unwrap_or(0));
            if let Some(attempt_cost) = attempt.cost_usd {
                cost = Some(cost.unwrap_or(0.0) + attempt_cost);
            }
            if attempt.resolved_model.is_some() {
                model = attempt.resolved_model.clone();
            }
        }
    }
    (
        // A failed step has no total of its own: its attempts still spent.
        result.tokens_used.unwrap_or(attempted_tokens),
        cost,
        model.or_else(|| result.step_model.clone()),
    )
}

/// Why a shadow's answer is partial: the step stopped it at its output budget.
fn answer_cut(output: &str) -> Option<String> {
    output
        .contains(super::steps::ANSWER_CUT_NOTE)
        .then(|| "Cut at the model's output budget: the answer is partial".to_string())
}

fn cut(output: String) -> String {
    if output.len() <= MAX_STORED_OUTPUT_BYTES {
        return output;
    }
    let mut end = MAX_STORED_OUTPUT_BYTES;
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n{CUT_MARKER}{} bytes]", &output[..end], end)
}

/// The shadow's time limit, in seconds. Its own budget replaces the workflow's
/// timeout and the main step's maximum duration, which its copy of the step
/// carries: a slow local model may outlast the main step, which never waits.
fn time_limit(
    varied: &mut WorkflowStep,
    shadow: &StepShadow,
    workflow_timeout: Option<u64>,
) -> u64 {
    let own = shadow
        .budget
        .as_ref()
        .and_then(|budget| budget.max_duration_secs);
    if own.is_some() {
        varied.max_duration_secs = None;
    }
    own.or(workflow_timeout)
        .unwrap_or(crate::models::DEFAULT_GUARD_TIMEOUT_SECS)
}

/// KT-2058 — why the shadow's model cannot run, read before any request. Its
/// other refusals (a connection that is gone, a missing key…) stay failures.
async fn unavailable_model(
    state: &AppState,
    varied: &WorkflowStep,
    input: &ShadowInput,
) -> Option<String> {
    use crate::models::ModelUnavailableReason as Reason;
    if varied.step_type != crate::models::StepType::Agent {
        return None;
    }
    let connection = super::steps::resolve_step_connection(varied, Some(&state.db))
        .await
        .ok()?;
    let target = crate::core::model_catalog::launch_runtime_target_id(
        &state.db,
        connection.as_ref().map(|connection| connection.id.as_str()),
        &varied.agent,
    )
    .await;
    crate::core::uplink_state::refresh_stale_http_catalog(state, &target).await;
    let model = super::steps::step_model_override(varied, connection.as_ref());
    let failure = crate::core::model_catalog::launch_verdict(
        &state.db,
        Some(&target),
        varied.agent.clone(),
        varied
            .agent_settings
            .as_ref()
            .and_then(|settings| settings.tier)
            .unwrap_or_default(),
        model.as_deref(),
        Some(&input.agents.model_tiers),
    )
    .await
    .err()?;
    matches!(
        failure.reason,
        Reason::NotFound | Reason::AccessDenied | Reason::Disappeared
    )
    .then(|| {
        format!(
            "Not run: the model `{}` is unavailable on {}. {}",
            failure.model_id.as_deref().unwrap_or_default(),
            connection.map_or_else(
                || crate::agents::runner::agent_settings_label(&varied.agent).to_string(),
                |connection| connection.display_name
            ),
            failure.detail
        )
    })
}

/// One shadow: prepares its copy of the step, runs it under its time budget and
/// records how it ended.
async fn run_one(
    state: &AppState,
    workflow: &Workflow,
    run: &WorkflowRun,
    original: &WorkflowStep,
    index: usize,
    shadow: &StepShadow,
    input: &ShadowInput,
) {
    let mut row = blank_row(run, original, index, &shadow.id);
    row.label = shadow.display_label().to_string();
    let started = Instant::now();

    // Never a step that acts outside Kronn: recorded as skipped, not run.
    if !can_run_shadows(original) {
        row.status = ShadowStatus::Skipped;
        row.stopped =
            Some("Not run in a shadow: this step acts outside Kronn or waits for a person".into());
        row.identity = identity_of_step(state, original).await;
        row.finished_at = Some(now());
        let _ = state
            .db
            .with_conn(move |conn| step_shadows::insert(conn, &row))
            .await;
        return;
    }

    let mut varied = original.clone();
    varied.shadows = Vec::new();
    let prepared = apply_shadow(state, &mut varied, shadow, Some(&run.id)).await;
    row.identity = identity_of_shadow(state, original, &varied, shadow).await;
    let insert = row.clone();
    if state
        .db
        .with_conn(move |conn| step_shadows::insert(conn, &insert))
        .await
        .is_err()
    {
        return;
    }
    let hydrated = match prepared {
        Ok(()) => super::quick_prompt_hydrate::hydrate_step_from_quick_prompt(
            &mut varied,
            &state.db,
            Some(&run.id),
        )
        .await
        .map_err(|reason| anyhow::anyhow!(reason)),
        Err(error) => Err(error),
    };
    if let Err(error) = hydrated {
        row.status = ShadowStatus::Failed;
        row.output = error.to_string();
        row.duration_ms = Some(started.elapsed().as_millis() as u64);
        row.finished_at = Some(now());
        let _ = state
            .db
            .with_conn(move |conn| step_shadows::finish(conn, &row))
            .await;
        return;
    }
    if let Some(reason) = unavailable_model(state, &varied, input).await {
        row.status = ShadowStatus::Skipped;
        row.stopped = Some(reason);
        row.duration_ms = Some(started.elapsed().as_millis() as u64);
        row.finished_at = Some(now());
        let _ = state
            .db
            .with_conn(move |conn| step_shadows::finish(conn, &row))
            .await;
        return;
    }
    // The Gate feedback the main step prepends reaches the shadow's prompt too.
    let mut feedback_state = input.run_state.clone();
    super::gate_step::inject_and_consume_gate_feedback(
        &mut varied.prompt_template,
        &mut feedback_state,
    );

    let limit = time_limit(
        &mut varied,
        shadow,
        workflow
            .guards
            .as_ref()
            .and_then(|guards| guards.timeout_seconds),
    );
    let full_access = crate::core::access_launch::step_full_access(
        Some(&state.db),
        Some(&workflow.id),
        Some(&run.id),
        &varied.agent,
        input.agents.full_access_for(&varied.agent),
    )
    .await;
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(limit),
        super::steps::execute_step(
            &varied,
            &input.project_path,
            input.project_id.as_deref(),
            &input.work_dir,
            &input.tokens,
            full_access,
            &input.ctx,
            None,
            None,
            Some(&input.agents.model_tiers),
            Some(&crate::models::setup::HttpEndpoints::from_agents(
                &input.agents,
            )),
            Some(&input.ollama_context_overrides),
            // No room and no Kronn tools: a shadow is a trial of the answer.
            None,
            Some(&state.db),
            None,
            Some(&run.id),
        ),
    )
    .await;
    row.duration_ms = Some(started.elapsed().as_millis() as u64);
    row.finished_at = Some(now());
    match outcome {
        Err(_) => {
            row.status = ShadowStatus::TimedOut;
            row.stopped = Some(format!(
                "Stopped by the shadow's time budget: {limit} s elapsed"
            ));
        }
        Ok(outcome) => {
            let (tokens, cost, model) = spent(&outcome.result);
            row.tokens_used = Some(tokens);
            row.cost_usd = cost;
            row.cost_unknown_reason = missing_cost_reason(&outcome.result);
            row.model = model;
            row.output = cut(outcome.result.output.clone());
            row.status = if matches!(outcome.result.status, RunStatus::Success) {
                ShadowStatus::Success
            } else {
                ShadowStatus::Failed
            };
            // Cut at its output budget: the partial answer and its tokens stay (KT-2289).
            if let Some(reason) = answer_cut(&outcome.result.output) {
                row.stopped = Some(reason);
            }
            if let Some(reason) = budget_exceeded(shadow, tokens, cost) {
                row.status = ShadowStatus::OverBudget;
                row.stopped = Some(reason);
            }
        }
    }
    let _ = state
        .db
        .with_conn(move |conn| step_shadows::finish(conn, &row))
        .await;
}

/// What the shadow spent beyond its token or cost budget, when it did.
pub fn budget_exceeded(shadow: &StepShadow, tokens: u64, cost: Option<f64>) -> Option<String> {
    let budget = shadow.budget.as_ref()?;
    if let Some(max) = budget.max_tokens.filter(|max| tokens > *max) {
        return Some(format!(
            "Over the shadow's token budget: {tokens} tokens spent (limit {max})"
        ));
    }
    if let (Some(max), Some(cost)) = (budget.max_cost_usd, cost) {
        if cost > max {
            return Some(format!(
                "Over the shadow's cost budget: ${cost:.4} spent (limit ${max:.4})"
            ));
        }
    }
    None
}

/// What a skipped `external_effect` step records in a run of the retired
/// workflow-level shadow. The run goes on with the next step: nothing was
/// produced to branch on.
pub fn skipped(step: &WorkflowStep) -> StepOutcome {
    let start = Instant::now();
    let mut result = blank_result(
        &step.name,
        RunStatus::Success,
        "Skipped in this shadow run: this step acts outside Kronn.\n[SIGNAL: SKIPPED_SHADOW]"
            .into(),
    );
    result.duration_ms = start.elapsed().as_millis() as u64;
    StepOutcome {
        result,
        condition_action: None,
    }
}

fn blank_result(name: &str, status: RunStatus, output: String) -> StepResult {
    StepResult {
        step_name: name.to_string(),
        status,
        output,
        tokens_used: Some(0),
        duration_ms: 0,
        started_at: None,
        condition_result: None,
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
    }
}

// ─── Saving ─────────────────────────────────────────────────────────────────

/// Checks the shadows a person saves on their steps: ids, scope, sampling,
/// overrides, and that the step may run a shadow at all.
pub fn validate(steps: &[WorkflowStep]) -> Result<(), String> {
    for step in steps
        .iter()
        .filter(|step| !step.shadows.is_empty() || step.shadow_merge.is_some())
    {
        validate_step(step)?;
    }
    Ok(())
}

fn validate_step(step: &WorkflowStep) -> Result<(), String> {
    let name = &step.name;
    if !matches!(step.step_type, StepType::Agent) {
        return Err(format!(
            "Étape « {name} » : seule une étape Agent peut avoir des ombres"
        ));
    }
    if step.external_effect {
        return Err(format!(
            "Étape « {name} » : cette étape agit en dehors de Kronn (`external_effect`). Elle ne peut pas avoir d’ombres."
        ));
    }
    if step.shadows.len() > MAX_SHADOWS_PER_STEP {
        return Err(format!(
            "Étape « {name} » : au maximum {MAX_SHADOWS_PER_STEP} ombres (nombre reçu : {})",
            step.shadows.len()
        ));
    }
    if let Some(merge) = &step.shadow_merge {
        validate_merge(step, merge)?;
    }
    let mut seen = std::collections::HashSet::new();
    for shadow in &step.shadows {
        let id = &shadow.id;
        let valid_id = !id.is_empty()
            && id.len() <= 40
            && id.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
            && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !valid_id {
            return Err(format!(
                "Étape « {name} » : l’identifiant d’ombre `{id}` doit comporter de 1 à 40 caractères (a-z, 0-9, `.`, `_` ou `-`) et commencer par une lettre ou un chiffre"
            ));
        }
        if !seen.insert(id.clone()) {
            return Err(format!(
                "Étape « {name} » : l’identifiant d’ombre `{id}` est utilisé deux fois"
            ));
        }
        if shadow.label.chars().count() > 80 || shadow.label.chars().any(char::is_control) {
            return Err(format!(
                "Étape « {name} » : le libellé de l’ombre « {id} » doit tenir sur une ligne de 80 caractères au maximum"
            ));
        }
        if shadow
            .sample_every
            .is_some_and(|n| n == 0 || n > MAX_SAMPLE_EVERY)
        {
            return Err(format!(
                "Étape « {name} » : choisissez pour l’ombre « {id} » un intervalle entre 1 et {MAX_SAMPLE_EVERY} runs"
            ));
        }
        let replacements: Vec<String> = shadow
            .skills
            .values()
            .filter(|skill| !skill.trim().is_empty())
            .cloned()
            .collect();
        crate::core::skill_versions::validate_pins(&replacements)
            .map_err(|e| format!("Étape « {name} », ombre « {id} » : {e}"))?;
        if let Some((qp, _)) = shadow.quick_prompt_versions.iter().find(|(_, n)| **n == 0) {
            return Err(format!(
                "Étape « {name} », ombre « {id} » : le Quick Prompt {qp} n’a pas de version 0. La première version est la version 1."
            ));
        }
        match &shadow.prompt {
            Some(ShadowPrompt::QuickPrompt {
                version: Some(0), ..
            }) => {
                return Err(format!(
                    "Étape « {name} », ombre « {id} » : un Quick Prompt n’a pas de version 0. La première version est la version 1."
                ))
            }
            Some(ShadowPrompt::Inline { template }) if template.trim().is_empty() => {
                return Err(format!(
                    "Étape « {name} », ombre « {id} » : le prompt est vide"
                ))
            }
            _ => {}
        }
        if let Some(choice) = &shadow.agent {
            if choice.agent == crate::models::AgentType::Custom && choice.connection_id.is_none() {
                return Err(format!(
                    "Étape « {name} », ombre « {id} » : indiquez la connexion de l’agent personnalisé"
                ));
            }
        }
        if let Some(budget) = &shadow.budget {
            if budget.max_tokens == Some(0)
                || budget.max_duration_secs == Some(0)
                || budget
                    .max_cost_usd
                    .is_some_and(|cost| !cost.is_finite() || cost <= 0.0)
            {
                return Err(format!(
                    "Étape « {name} », ombre « {id} » : chaque limite de budget doit être supérieure à zéro"
                ));
            }
        }
    }
    Ok(())
}

/// The merge a person sets on a step (KT-1544): it needs shadows to merge, names
/// only shadows the step carries, and bounds its wait.
fn validate_merge(step: &WorkflowStep, merge: &crate::models::ShadowMerge) -> Result<(), String> {
    let name = &step.name;
    if merge.enabled && step.shadows.is_empty() {
        return Err(format!(
            "Étape « {name} » : choisissez au moins une ombre à fusionner avec le run principal"
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for id in &merge.shadows {
        if !step.shadows.iter().any(|shadow| &shadow.id == id) {
            return Err(format!(
                "Étape « {name} » : l’ombre « {id} » choisie pour la fusion est absente de cette étape"
            ));
        }
        if !seen.insert(id) {
            return Err(format!(
                "Étape « {name} » : l’ombre « {id} » est choisie deux fois pour la fusion"
            ));
        }
    }
    if merge
        .timeout_secs
        .is_some_and(|secs| secs == 0 || secs > crate::models::MAX_SHADOW_MERGE_TIMEOUT_SECS)
    {
        return Err(format!(
            "Étape « {name} » : le délai d’attente des ombres avant la fusion doit être compris entre 1 et {} secondes",
            crate::models::MAX_SHADOW_MERGE_TIMEOUT_SECS
        ));
    }
    if let Some(choice) = &merge.agent {
        if choice.agent == crate::models::AgentType::Custom && choice.connection_id.is_none() {
            return Err(format!(
                "Étape « {name} » : indiquez la connexion de l’agent personnalisé de fusion"
            ));
        }
    }
    Ok(())
}

/// Gives each step of `to` the shadows of the step of `from` it matches (by id,
/// else by name): what an agent's write keeps, since shadows are human-only.
pub fn keep_stored_shadows(to: &mut [WorkflowStep], from: &[WorkflowStep]) {
    for step in to {
        let known = from
            .iter()
            .find(|known| known.id.is_some() && known.id == step.id)
            .or_else(|| from.iter().find(|known| known.name == step.name));
        step.shadows = known.map(|known| known.shadows.clone()).unwrap_or_default();
        step.shadow_merge = known.and_then(|known| known.shadow_merge.clone());
    }
}

/// After an import, the shadows name the imported skills; a Quick Prompt comes
/// over without its history, so a chosen version of it is dropped.
pub fn remap_imported(
    workflow: &mut Workflow,
    skills: &HashMap<String, String>,
    quick_prompts: &HashMap<String, String>,
) {
    let swap = |id: &String| skills.get(id).cloned().unwrap_or_else(|| id.clone());
    for step in workflow
        .steps
        .iter_mut()
        .chain(workflow.on_failure.iter_mut())
    {
        for shadow in &mut step.shadows {
            shadow.skills = shadow
                .skills
                .iter()
                .map(|(k, v)| (swap(k), if v.is_empty() { v.clone() } else { swap(v) }))
                .collect();
            shadow
                .quick_prompt_versions
                .retain(|id, _| !quick_prompts.contains_key(id));
            if let Some(ShadowPrompt::QuickPrompt { id, version }) = shadow.prompt.as_mut() {
                if let Some(imported) = quick_prompts.get(id.as_str()) {
                    *id = imported.clone();
                    *version = None;
                }
            }
        }
    }
}

/// What the normal execution takes over from a shadow (KT-1450): the tested
/// version of a skill in the step that carries the shadow, or the tested
/// version of a Quick Prompt pinned there. The shadow's override goes away.
#[derive(Debug, Clone, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PromoteShadowRequest {
    /// `skill` or `quick_prompt`.
    pub kind: String,
    pub id: String,
    /// The step carrying the shadow (id or name).
    pub step: String,
    /// The shadow that tested it; optional while the step has one shadow.
    #[serde(default)]
    #[ts(optional)]
    pub shadow: Option<String>,
}

pub fn promote(
    conn: &rusqlite::Connection,
    workflow: &mut Workflow,
    request: &PromoteShadowRequest,
) -> anyhow::Result<()> {
    let step = workflow
        .steps
        .iter_mut()
        .chain(workflow.on_failure.iter_mut())
        .find(|step| step_matches(step, &request.step))
        .ok_or_else(|| {
            anyhow::anyhow!("Ce workflow ne contient pas d’étape « {} »", request.step)
        })?;
    let position = match request.shadow.as_deref() {
        Some(wanted) => step
            .shadows
            .iter()
            .position(|shadow| shadow.id == wanted)
            .ok_or_else(|| {
                anyhow::anyhow!("L’étape « {} » n’a pas d’ombre « {wanted} »", step.name)
            })?,
        None if step.shadows.len() == 1 => 0,
        None => {
            anyhow::bail!("Indiquez quelle ombre a effectué le test. Cette étape en a plusieurs.")
        }
    };
    match request.kind.as_str() {
        "skill" => {
            let tested = step.shadows[position]
                .skills
                .remove(&request.id)
                .ok_or_else(|| {
                    anyhow::anyhow!("L’ombre ne remplace pas la compétence {}", request.id)
                })?;
            for id in std::mem::take(&mut step.skill_ids) {
                let base = crate::core::skill_versions::split_pin(&id)
                    .map(|(base, _)| base.to_string())
                    .unwrap_or_else(|_| id.clone());
                if id == request.id || base == request.id {
                    // A dropped skill is promoted as dropped.
                    if !tested.trim().is_empty() {
                        step.skill_ids.push(tested.clone());
                    }
                } else {
                    step.skill_ids.push(id);
                }
            }
        }
        "quick_prompt" => {
            let version = step.shadows[position]
                .quick_prompt_versions
                .remove(&request.id)
                .ok_or_else(|| {
                    anyhow::anyhow!("L’ombre ne choisit pas de version de {}", request.id)
                })?;
            crate::db::quick_prompts::get_quick_prompt_version(conn, &request.id, version)?
                .ok_or_else(|| {
                    anyhow::anyhow!("Quick Prompt {} has no version {version}", request.id)
                })?;
            // The step pins the tested version: the Quick Prompt, which other
            // workflows may load, is left as it is.
            if step.quick_prompt_id.as_deref() == Some(request.id.as_str()) {
                step.quick_prompt_version = Some(version);
            }
        }
        other => anyhow::bail!("Unknown resource kind `{other}`"),
    }
    workflow.updated_at = chrono::Utc::now();
    Ok(())
}

// ─── Reading ────────────────────────────────────────────────────────────────

/// One execution of a step, as the comparison shows it.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ShadowExecution {
    /// `None` for the main execution.
    #[ts(optional)]
    pub shadow_id: Option<String>,
    pub label: String,
    pub status: ShadowStatus,
    pub identity: ExecutionIdentity,
    pub output: String,
    #[ts(optional)]
    pub tokens_used: Option<u64>,
    #[ts(optional)]
    pub duration_ms: Option<u64>,
    #[ts(optional)]
    pub cost_usd: Option<f64>,
    /// Why the total is absent or only a lower bound (KT-1937).
    #[ts(optional)]
    pub cost_unknown_reason: Option<String>,
    /// The model the execution resolved, when it ran.
    #[ts(optional)]
    pub model: Option<String>,
    /// Why a budget, the time limit or a skip ended the shadow, when one did.
    #[ts(optional)]
    pub stopped: Option<String>,
    /// Whether the output holds an HTML document an Artifact can be made from
    /// (KT-1990).
    pub html: ExecutionHtml,
    /// The Artifact a person made from this execution, when there is one.
    #[ts(optional)]
    pub artifact_id: Option<String>,
    /// KT-2124 — the hops that moved this execution off its configured agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallbacks: Option<Vec<crate::models::WorkflowAgentFallback>>,
}

/// The main execution of a step and its shadows.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StepShadowComparison {
    pub step_name: String,
    pub result_index: u32,
    pub main: ShadowExecution,
    pub shadows: Vec<ShadowExecution>,
    /// The merge of the step's executions, when the step carries one (KT-1544).
    #[ts(optional)]
    pub merge: Option<super::shadow_merge::ShadowMergeReport>,
}

/// KT-2124 — the identity of an execution a fallback served: the agent and
/// model that ran it, not the ones configured. Unchanged otherwise.
pub(super) fn served_identity(
    identity: &ExecutionIdentity,
    result: &StepResult,
) -> ExecutionIdentity {
    let served = result
        .agent_provenance
        .as_ref()
        .is_some_and(|p| p.fallbacks.last().is_some_and(|hop| hop.to_agent.is_some()));
    let (Some(agent), true) = (result.step_agent.as_ref(), served) else {
        return identity.clone();
    };
    ExecutionIdentity {
        agent: agent_name(agent),
        model: spent(result).2,
        ..identity.clone()
    }
}

fn fallbacks_of(result: Option<&StepResult>) -> Option<Vec<crate::models::WorkflowAgentFallback>> {
    result
        .and_then(|r| r.agent_provenance.as_ref())
        .map(|p| p.fallbacks.clone())
        .filter(|hops| !hops.is_empty())
}

pub fn main_execution(row: &StepShadowRow, result: Option<&StepResult>) -> ShadowExecution {
    let identity = result.map_or_else(
        || row.identity.clone(),
        |r| served_identity(&row.identity, r),
    );
    // A merge stores the main execution's own output and metrics in its row:
    // the step's result then holds the merged output.
    if row.finished_at.is_some() {
        return ShadowExecution {
            shadow_id: None,
            label: String::new(),
            status: row.status,
            model: row.model.clone().or_else(|| identity.model.clone()),
            identity,
            output: row.output.clone(),
            tokens_used: row.tokens_used,
            duration_ms: row.duration_ms,
            cost_usd: row.cost_usd,
            cost_unknown_reason: row.cost_unknown_reason.clone(),
            stopped: None,
            html: ExecutionHtml::of(&row.output),
            artifact_id: None,
            fallbacks: fallbacks_of(result),
        };
    }
    let (tokens, cost, model) = result
        .map(spent)
        .map_or((None, None, None), |(t, c, m)| (Some(t), c, m));
    let status = match result.map(|r| &r.status) {
        Some(RunStatus::Success) | Some(RunStatus::Partial) => ShadowStatus::Success,
        Some(RunStatus::Running) | Some(RunStatus::Pending) | None => ShadowStatus::Running,
        Some(_) => ShadowStatus::Failed,
    };
    let output = result.map(|r| r.output.clone()).unwrap_or_default();
    ShadowExecution {
        shadow_id: None,
        label: String::new(),
        status,
        html: ExecutionHtml::of(&output),
        output,
        tokens_used: tokens,
        duration_ms: result.map(|r| r.duration_ms),
        cost_usd: cost,
        cost_unknown_reason: result.and_then(missing_cost_reason),
        model: model.or_else(|| identity.model.clone()),
        identity,
        stopped: None,
        artifact_id: None,
        fallbacks: fallbacks_of(result),
    }
}

fn shadow_execution(row: &StepShadowRow) -> ShadowExecution {
    ShadowExecution {
        shadow_id: Some(row.shadow_id.clone()),
        label: row.label.clone(),
        status: row.status,
        identity: row.identity.clone(),
        output: row.output.clone(),
        tokens_used: row.tokens_used,
        duration_ms: row.duration_ms,
        cost_usd: row.cost_usd,
        cost_unknown_reason: row.cost_unknown_reason.clone(),
        model: row.model.clone().or_else(|| row.identity.model.clone()),
        stopped: row.stopped.clone(),
        html: ExecutionHtml::of(&row.output),
        artifact_id: None,
        fallbacks: None,
    }
}

/// The steps of run `run_id` that ran shadows: per step, the main execution
/// beside what each shadow was and produced.
pub fn comparisons(
    conn: &rusqlite::Connection,
    run: &WorkflowRun,
) -> anyhow::Result<Vec<StepShadowComparison>> {
    let rows = step_shadows::list_for_run(conn, &run.id)?;
    let mut steps: Vec<StepShadowComparison> = Vec::new();
    for row in rows {
        if row.shadow_id == step_shadows::MAIN {
            let result = run
                .step_results
                .get(row.result_index as usize)
                .filter(|result| result.step_name == row.step_name);
            steps.push(StepShadowComparison {
                step_name: row.step_name.clone(),
                result_index: row.result_index,
                main: main_execution(&row, result),
                shadows: Vec::new(),
                merge: None,
            });
        } else if let Some(step) = steps
            .iter_mut()
            .find(|step| step.result_index == row.result_index)
        {
            step.shadows.push(shadow_execution(&row));
        }
    }
    for merged in crate::db::step_shadow_merges::list_for_run(conn, &run.id)? {
        if let Some(step) = steps
            .iter_mut()
            .find(|step| step.result_index == merged.result_index)
        {
            step.merge = Some(merged.report);
        }
    }
    let artifacts = crate::db::step_artifacts::for_run(conn, &run.id)?;
    for step in &mut steps {
        let index = step.result_index;
        for execution in std::iter::once(&mut step.main).chain(step.shadows.iter_mut()) {
            let key = (index, execution.shadow_id.clone().unwrap_or_default());
            execution.artifact_id = artifacts.get(&key).cloned();
        }
    }
    Ok(steps)
}

pub use crate::db::legacy_shadow::{legacy_shadow_to_steps, migrate_workflow_shadows};

#[cfg(test)]
mod wait_tests {
    use super::*;

    /// KT-2197 — the last shadow ends after the run's deadline, before the
    /// next poll: the wait says the limit came first.
    #[tokio::test(start_paused = true)]
    async fn a_shadow_that_ends_past_the_deadline_did_not_end_in_time() {
        let poll = super::super::shadow_merge::poll_interval();
        for (ends_after, in_time) in [(poll * 7 / 2, true), (poll * 4 + poll * 3 / 4, false)] {
            let registry = std::sync::Arc::new(ShadowRegistry::default());
            registry.lock().unwrap().insert(
                registry_key("run-1", 1, "late"),
                tokio_util::sync::CancellationToken::new(),
            );
            let start = tokio::time::Instant::now();
            let deadline = start + poll * 4 + poll / 2;
            let ending = registry.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(start + ends_after).await;
                ending.lock().unwrap().clear();
            });
            assert_eq!(
                wait_until_in(&registry, "run-1", deadline).await,
                in_time,
                "{ends_after:?}"
            );
            assert!(tokio::time::Instant::now() <= deadline, "{ends_after:?}");
        }
    }
}

#[cfg(test)]
mod time_limit_tests {
    use super::*;

    fn shadow(budget: serde_json::Value) -> StepShadow {
        serde_json::from_value(serde_json::json!({ "id": "local", "budget": budget })).unwrap()
    }

    fn step_of_ten_minutes() -> WorkflowStep {
        WorkflowStep {
            max_duration_secs: Some(600),
            ..WorkflowStep::default()
        }
    }

    #[test]
    fn a_shadow_budget_replaces_the_main_steps_maximum_duration() {
        let mut step = step_of_ten_minutes();
        let shadow = shadow(serde_json::json!({ "max_duration_secs": 2_400 }));
        assert_eq!(time_limit(&mut step, &shadow, Some(3_600)), 2_400);
        assert_eq!(step.max_duration_secs, None);
    }

    #[test]
    fn a_shadow_without_a_time_budget_keeps_the_step_and_workflow_limits() {
        for budget in [
            serde_json::Value::Null,
            serde_json::json!({ "max_tokens": 5 }),
        ] {
            let mut step = step_of_ten_minutes();
            assert_eq!(time_limit(&mut step, &shadow(budget), Some(3_600)), 3_600);
            assert_eq!(step.max_duration_secs, Some(600));
        }
        assert_eq!(
            time_limit(
                &mut step_of_ten_minutes(),
                &shadow(serde_json::Value::Null),
                None
            ),
            crate::models::DEFAULT_GUARD_TIMEOUT_SECS
        );
    }
}

#[cfg(test)]
mod answer_cut_tests {
    use super::*;

    #[test]
    fn a_shadow_cut_at_its_output_budget_says_its_answer_is_partial() {
        let partial = format!(
            "<html><canvas>\n\n{}\nreached its output budget",
            super::super::steps::ANSWER_CUT_NOTE
        );
        assert!(answer_cut(&partial).unwrap().contains("partial"));
        assert_eq!(answer_cut("<html></html>"), None);
    }
}

#[cfg(test)]
mod checkout_tests {
    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    async fn assert_carries_new_txt(main: &std::path::Path) {
        let snapshot = snapshot_main(main.to_str().unwrap()).await.unwrap();
        let patch = String::from_utf8_lossy(&snapshot.patch);
        assert!(patch.contains("+++ b/new.txt"), "{patch}");
        assert!(patch.contains("+one") && patch.contains("+two"), "{patch}");
    }

    /// A new LF file in a repository that converts to CRLF: git's conversion
    /// warning on stderr must not stop every shadow.
    #[tokio::test]
    async fn a_new_lf_file_under_eol_crlf_attributes_is_carried() {
        let main = repo_with_commit();
        std::fs::write(main.path().join(".gitattributes"), "* text=auto eol=crlf\n").unwrap();
        git(main.path(), &["add", ".gitattributes"]);
        git(main.path(), &["commit", "-q", "-m", "attr"]);
        std::fs::write(main.path().join("new.txt"), "one\ntwo\n").unwrap();
        assert_carries_new_txt(main.path()).await;
    }

    #[tokio::test]
    async fn a_new_lf_file_with_autocrlf_is_carried() {
        let main = repo_with_commit();
        git(main.path(), &["config", "core.autocrlf", "true"]);
        std::fs::write(main.path().join("new.txt"), "one\ntwo\n").unwrap();
        assert_carries_new_txt(main.path()).await;
    }

    fn repo_with_commit() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("a.php"), "<?php // one\n").unwrap();
        git(dir.path(), &["add", "a.php"]);
        git(dir.path(), &["commit", "-q", "-m", "init"]);
        dir
    }

    fn input_on(dir: &std::path::Path) -> ShadowInput {
        ShadowInput {
            project_path: dir.to_string_lossy().into_owned(),
            project_id: None,
            work_dir: dir.to_string_lossy().into_owned(),
            tokens: crate::core::config::default_config().tokens,
            agents: crate::core::config::default_config().agents,
            ollama_context_overrides: HashMap::new(),
            ctx: TemplateContext::default(),
            run_state: HashMap::new(),
            cancel: tokio_util::sync::CancellationToken::new(),
            hooks: None,
        }
    }

    #[tokio::test]
    async fn a_shadow_writes_in_its_own_checkout_never_in_the_main_work_dir() {
        let main = repo_with_commit();
        // Uncommitted work of the main execution: the shadow sees it too.
        std::fs::write(main.path().join("wip.txt"), "main only").unwrap();
        let head = git(main.path(), &["rev-parse", "HEAD"]);
        let before = git(main.path(), &["status", "--porcelain"]);

        let checkout = open_checkout(&input_on(main.path()), "f07852fc-0000", 0, "alt")
            .await
            .unwrap();
        let path = checkout.path().to_path_buf();
        assert_ne!(path, main.path());
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(path.join("wip.txt")).unwrap(),
            "main only",
            "the main tree's uncommitted work comes along"
        );

        // The shadow edits a tracked file, adds one and commits.
        std::fs::write(path.join("a.php"), "<?php // shadow\n").unwrap();
        std::fs::write(path.join("dup.php"), "dup").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "shadow"]);

        assert_eq!(
            std::fs::read_to_string(main.path().join("a.php")).unwrap(),
            "<?php // one\n"
        );
        assert!(!main.path().join("dup.php").exists());
        assert_eq!(git(main.path(), &["rev-parse", "HEAD"]), head);
        assert_eq!(git(main.path(), &["status", "--porcelain"]), before);
        assert_eq!(
            git(main.path(), &["branch", "--show-current"]).trim(),
            "main"
        );
    }

    #[tokio::test]
    async fn the_checkout_and_its_branch_are_removed_when_the_shadow_ends() {
        let main = repo_with_commit();
        let checkout = open_checkout(&input_on(main.path()), "f07852fc-0000", 1, "alt")
            .await
            .unwrap();
        let path = checkout.path().to_path_buf();
        std::fs::write(path.join("x.txt"), "uncommitted").unwrap();
        git(&path, &["checkout", "-q", "-b", "scratch"]);
        std::fs::write(path.join("y.txt"), "y").unwrap();
        git(&path, &["add", "y.txt"]);
        git(&path, &["commit", "-q", "-m", "y"]);
        let branch = checkout.workspace.branch.clone();
        git(&path, &["checkout", "-q", &branch]);
        assert!(git(main.path(), &["branch", "--list", &branch]).contains(&branch));

        close_checkout(checkout).await;

        assert!(!path.exists(), "the checkout folder is gone");
        assert!(git(main.path(), &["worktree", "list"]).lines().count() == 1);
        assert!(git(main.path(), &["branch", "--list", &branch])
            .trim()
            .is_empty());
    }

    #[tokio::test]
    async fn two_shadows_get_two_checkouts_and_a_non_git_work_dir_is_refused() {
        let main = repo_with_commit();
        let input = input_on(main.path());
        let one = open_checkout(&input, "f07852fc-0000", 0, "a")
            .await
            .unwrap();
        let two = open_checkout(&input, "f07852fc-0000", 0, "a")
            .await
            .unwrap();
        assert_ne!(one.path(), two.path());
        close_checkout(one).await;
        close_checkout(two).await;

        let bare = tempfile::tempdir().unwrap();
        assert!(
            open_checkout(&input_on(bare.path()), "f07852fc-0000", 0, "a")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn an_untracked_nested_repository_never_fails_the_checkout() {
        let main = repo_with_commit();
        let nested = main.path().join("tmp/lib");
        std::fs::create_dir_all(&nested).unwrap();
        git(&nested, &["init", "-q"]);
        std::fs::write(nested.join("lib.rs"), "fn lib() {}\n").unwrap();
        std::fs::write(main.path().join("new.php"), "n").unwrap();

        let checkout = open_checkout(&input_on(main.path()), "f07852fc-0001", 2, "alt")
            .await
            .expect("a nested repository leaves the checkout possible");
        let path = checkout.path().to_path_buf();
        assert_eq!(std::fs::read_to_string(path.join("new.php")).unwrap(), "n");
        assert!(
            !path.join("tmp/lib").exists(),
            "the nested repository stays out"
        );
        assert!(close_checkout(checkout).await);
    }

    #[tokio::test]
    async fn the_checkout_carries_the_main_trees_uncommitted_work_and_runs_after_create() {
        let main = repo_with_commit();
        std::fs::write(main.path().join("a.php"), "<?php // edited\n").unwrap();
        std::fs::create_dir_all(main.path().join("new/dir")).unwrap();
        std::fs::write(main.path().join("new/dir/b.php"), "b").unwrap();
        std::fs::write(main.path().join(".gitignore"), "ignored.log\n").unwrap();
        std::fs::write(main.path().join("ignored.log"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("a.php", main.path().join("link.php")).unwrap();
        let teardown = tempfile::tempdir().unwrap();
        let down = teardown.path().join("down.txt");
        let mut input = input_on(main.path());
        input.hooks = Some(crate::models::WorkspaceHooks {
            after_create: Some("echo ready > hook.txt".to_string()),
            before_remove: Some(format!("echo down > '{}'", down.display())),
            ..Default::default()
        });

        let checkout = open_checkout(&input, "f07852fc-0000", 2, "alt")
            .await
            .unwrap();
        let path = checkout.path().to_path_buf();
        let read = |name: &str| std::fs::read_to_string(path.join(name)).unwrap();
        assert_eq!(read("a.php"), "<?php // edited\n", "a tracked change");
        assert_eq!(read("new/dir/b.php"), "b", "an untracked file");
        assert_eq!(read(".gitignore"), "ignored.log\n");
        assert!(!path.join("ignored.log").exists(), "an ignored file stays");
        assert_eq!(read("hook.txt").trim(), "ready", "after_create ran in it");
        #[cfg(unix)]
        {
            let link = path.join("link.php");
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "an untracked link is carried as a link"
            );
            assert_eq!(
                std::fs::read_link(&link).unwrap(),
                std::path::Path::new("a.php")
            );
        }
        assert!(close_checkout(checkout).await);
        assert_eq!(
            std::fs::read_to_string(&down).unwrap().trim(),
            "down",
            "before_remove ran when the checkout closed"
        );
    }

    #[tokio::test]
    async fn a_shadow_starts_from_the_snapshot_never_from_what_the_main_step_does_next() {
        let main = repo_with_commit();
        std::fs::write(main.path().join("wip.txt"), "input").unwrap();
        let input = input_on(main.path());
        let head = git(main.path(), &["rev-parse", "HEAD"]);
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();

        // The main step runs: it edits, commits, edits again.
        std::fs::write(main.path().join("a.php"), "<?php // main step\n").unwrap();
        git(main.path(), &["commit", "-q", "-am", "main step"]);
        std::fs::write(main.path().join("wip.txt"), "half done").unwrap();

        let plan = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let checkout = open_planned(&input, &plan, &snapshot).await.unwrap();
        let path = checkout.path().to_path_buf();
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(path.join("a.php")).unwrap(),
            "<?php // one\n"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("wip.txt")).unwrap(),
            "input"
        );
        assert!(close_checkout(checkout).await);
    }

    #[cfg(unix)] // symlinks need Developer Mode on Windows
    #[tokio::test]
    async fn a_link_target_can_never_add_another_patch() {
        let main = repo_with_commit();
        let target = "x\n\\ No newline at end of file\n\
                      diff --git a/extra.txt b/extra.txt\nnew file mode 100644\n\
                      --- /dev/null\n+++ b/extra.txt\n@@ -0,0 +1 @@\n+injected";
        std::os::unix::fs::symlink(target, main.path().join("trap")).unwrap();
        assert!(snapshot_main(&main.path().to_string_lossy()).await.is_err());
    }

    #[cfg(unix)] // symlinks need Developer Mode on Windows
    #[tokio::test]
    async fn a_link_with_an_unusual_name_is_carried_under_that_name() {
        let main = repo_with_commit();
        let name = "été \"q\" b\\s";
        std::os::unix::fs::symlink("a.php", main.path().join(name)).unwrap();
        let input = input_on(main.path());
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();

        let plan = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let checkout = open_planned(&input, &plan, &snapshot).await.unwrap();
        assert_eq!(
            std::fs::read_link(checkout.path().join(name)).unwrap(),
            std::path::Path::new("a.php")
        );
        assert!(close_checkout(checkout).await);
    }

    #[cfg(unix)] // a symlinked folder needs Developer Mode on Windows
    #[tokio::test]
    async fn the_snapshot_never_reads_past_a_linked_folder() {
        let main = repo_with_commit();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), main.path().join("linked")).unwrap();

        let snapshot = snapshot_main(&main.path().to_string_lossy()).await.unwrap();
        let patch = String::from_utf8_lossy(&snapshot.patch);
        assert!(
            !patch.contains("secret"),
            "the folder behind the link is not read"
        );
        assert!(
            patch.contains("new file mode 120000"),
            "the link is carried as a link"
        );
    }

    #[cfg(unix)] // mkfifo is POSIX-only: Windows has no FIFO in a folder
    #[tokio::test]
    async fn a_fifo_gitignore_never_holds_the_snapshot_past_its_bound() {
        let main = repo_with_commit();
        let fifo = main.path().join(".gitignore");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let input = input_on(main.path());
        crate::core::lane_git::snapshot::set_timeout_for_tests(Some(
            std::time::Duration::from_secs(2),
        ));
        let started = Instant::now();
        let snapshot = snapshot_main(&input.work_dir).await;
        crate::core::lane_git::snapshot::set_timeout_for_tests(None);
        let error = snapshot.expect_err("a git stuck on the FIFO is stopped");
        assert!(error.to_string().contains("did not finish"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
    }

    #[tokio::test]
    async fn the_users_diff_settings_never_let_the_patch_land_on_another_file() {
        let main = repo_with_commit();
        std::fs::create_dir(main.path().join("src")).unwrap();
        std::fs::write(main.path().join("a.txt"), "same\n").unwrap();
        std::fs::write(main.path().join("src/a.txt"), "same\n").unwrap();
        git(main.path(), &["add", "a.txt", "src/a.txt"]);
        git(main.path(), &["commit", "-q", "-m", "twins"]);
        git(main.path(), &["config", "diff.noprefix", "true"]);
        git(main.path(), &["config", "color.diff", "always"]);
        std::fs::write(main.path().join("src/a.txt"), "changed\n").unwrap();
        std::fs::write(main.path().join("src/new.txt"), "new\n").unwrap();
        let input = input_on(main.path());
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();

        let plan = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let checkout = open_planned(&input, &plan, &snapshot).await.unwrap();
        let path = checkout.path().to_path_buf();
        assert_eq!(
            std::fs::read_to_string(path.join("a.txt")).unwrap(),
            "same\n"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("src/a.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("src/new.txt")).unwrap(),
            "new\n"
        );
        assert!(close_checkout(checkout).await);
    }

    #[tokio::test]
    async fn the_main_trees_agent_configs_win_and_the_project_fills_the_ignored_ones() {
        let main = repo_with_commit();
        std::fs::write(main.path().join(".mcp.json"), "{\"tracked\":1}").unwrap();
        std::fs::write(main.path().join(".gitignore"), ".gemini/\n").unwrap();
        git(main.path(), &["add", ".mcp.json", ".gitignore"]);
        git(main.path(), &["commit", "-q", "-m", "configs"]);
        // Tracked and changed, new and not ignored: both are the patch's.
        std::fs::write(main.path().join(".mcp.json"), "{\"tracked\":2}").unwrap();
        std::fs::create_dir(main.path().join(".vibe")).unwrap();
        std::fs::write(main.path().join(".vibe/config.toml"), "new = true\n").unwrap();
        // Ignored: never in the patch, the project's copy fills it.
        std::fs::create_dir(main.path().join(".gemini")).unwrap();
        std::fs::write(main.path().join(".gemini/settings.json"), "{}").unwrap();
        let input = input_on(main.path());
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();

        let plan = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let checkout = open_planned(&input, &plan, &snapshot).await.unwrap();
        let path = checkout.path().to_path_buf();
        assert_eq!(
            std::fs::read_to_string(path.join(".mcp.json")).unwrap(),
            "{\"tracked\":2}"
        );
        assert_eq!(
            std::fs::read_to_string(path.join(".vibe/config.toml")).unwrap(),
            "new = true\n"
        );
        assert_eq!(
            std::fs::read_to_string(path.join(".gemini/settings.json")).unwrap(),
            "{}"
        );
        assert!(close_checkout(checkout).await);
    }

    #[tokio::test]
    async fn a_project_path_that_is_no_folder_gets_no_shadow_checkout() {
        let main = repo_with_commit();
        let mut input = input_on(main.path());
        input.project_path = "/nonexistent/kronn-shadow-project".to_string();
        assert!(plan_checkout(&input, "f07852fc-0000", 0, "alt").is_err());
    }

    #[test]
    fn only_a_shadow_branch_is_ever_deleted() {
        let main = repo_with_commit();
        assert!(delete_branch(main.path(), "main"));
        assert_eq!(git(main.path(), &["branch", "--list"]).trim(), "* main");
    }

    #[tokio::test]
    async fn the_boot_removes_the_checkouts_rows_still_name_and_clears_them() {
        let main = repo_with_commit();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        // The rows name a run this test does not make.
        conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        let input = input_on(main.path());
        // Left by a restart: made, still named by its row.
        let left = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();
        let checkout = open_planned(&input, &left, &snapshot).await.unwrap();
        std::mem::forget(checkout);
        // Planned, then a restart before git made it.
        let never_made = plan_checkout(&input, "f07852fc-0000", 0, "beta").unwrap();
        for (shadow, record) in [("alt", &left), ("beta", &never_made)] {
            conn.execute(
                "INSERT INTO step_shadow_runs (id, run_id, result_index, step_name, shadow_id,
                    status, identity_json, started_at, checkout_json)
                 VALUES (?1, 'f07852fc-0000', 0, 's', ?1, 'interrupted', '{}', 'now', ?2)",
                rusqlite::params![shadow, serde_json::to_string(record).unwrap()],
            )
            .unwrap();
        }

        boot_remove_checkouts(
            &conn,
            &mut crate::db::BootReport {
                recover_commit_leases: false,
                interrupted: Vec::new(),
            },
        )
        .unwrap();

        assert!(!left.path.exists());
        assert_eq!(git(main.path(), &["worktree", "list"]).lines().count(), 1);
        assert_eq!(git(main.path(), &["branch", "--list"]).trim(), "* main");
        assert!(step_shadows::recorded_checkouts(&conn).unwrap().is_empty());
    }

    /// Review of #856 — a boot pass finds both checkouts of a row that two
    /// overlapping attempts (a Gate replay) recorded, and removes each.
    #[tokio::test]
    async fn the_boot_removes_every_checkout_a_replayed_row_names() {
        let main = repo_with_commit();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        let input = input_on(main.path());
        let snapshot = snapshot_main(&input.work_dir).await.unwrap();
        let first = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let second = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        for plan in [&first, &second] {
            std::mem::forget(open_planned(&input, plan, &snapshot).await.unwrap());
        }
        conn.execute(
            "INSERT INTO step_shadow_runs (id, run_id, result_index, step_name, shadow_id,
                status, identity_json, started_at)
             VALUES ('alt', 'f07852fc-0000', 0, 's', 'alt', 'interrupted', '{}', 'now')",
            [],
        )
        .unwrap();
        for plan in [&first, &second] {
            step_shadows::add_checkout(
                &conn,
                "f07852fc-0000",
                0,
                "alt",
                serde_json::to_value(plan).unwrap(),
            )
            .unwrap();
        }
        // The first attempt ends: only its own checkout leaves the row.
        assert!(remove_recorded_blocking(&first));
        step_shadows::drop_checkout(
            &conn,
            "f07852fc-0000",
            0,
            "alt",
            &first.path.to_string_lossy(),
        )
        .unwrap();
        assert_eq!(step_shadows::recorded_checkouts(&conn).unwrap().len(), 1);

        boot_remove_checkouts(
            &conn,
            &mut crate::db::BootReport {
                recover_commit_leases: false,
                interrupted: Vec::new(),
            },
        )
        .unwrap();
        assert!(!second.path.exists());
        assert!(step_shadows::recorded_checkouts(&conn).unwrap().is_empty());
    }

    /// Review of #856 — a FIFO at the repository's `.git/config`, the checkout's folder already
    /// gone: removing the record answers within the git bound instead of hanging the boot.
    #[cfg(unix)] // FIFO made with libc::mkfifo
    #[test]
    fn a_fifo_at_the_repositorys_git_config_does_not_hang_the_removal_of_a_record() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        let main = repo_with_commit();
        let input = input_on(main.path());
        let plan = plan_checkout(&input, "f07852fc-0000", 0, "alt").unwrap();
        let config = main.path().join(".git/config");
        std::fs::remove_file(&config).unwrap();
        let c = std::ffi::CString::new(config.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);

        let (done, answered) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The bound is the thread's own.
            crate::core::lane_git::snapshot::set_timeout_for_tests(Some(
                std::time::Duration::from_secs(2),
            ));
            let _ = done.send(remove_recorded_blocking(&plan));
        });
        let answer = answered.recv_timeout(std::time::Duration::from_secs(30));

        // Held read-write the FIFO lets every pending open through: a blocked git stops.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&config);
        let _ = std::fs::remove_file(&config);
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
        assert!(
            !answer.expect("the removal did not return"),
            "a branch git could not check keeps its row for the next boot"
        );
    }
}
