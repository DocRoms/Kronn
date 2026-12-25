//! KT-2323 — a launch refused because an agent cannot start here. The coded form
//! (`agents_unavailable:[…]`) is what is stored and what the interface words in
//! its language; the English sentence is what agents, MCP callers and logs read.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::AgentType;

/// The code of such a refusal; in the coded form, the JSON list of
/// [`UnavailableAgent`] follows it after a colon.
pub const AGENTS_UNAVAILABLE: &str = "agents_unavailable";

/// KT-2339 — a workflow whose configuration makes a run of its own fail at a
/// SubWorkflow step: in the coded form, its values as JSON follow the code
/// after a colon, then the English sentence on the next line.
pub const FOREACH_NEEDS_WORKTREE: &str = "sub_workflow_foreach_needs_worktree";
pub const FOREACH_NEEDS_PROJECT: &str = "sub_workflow_foreach_needs_project";
pub const CHILD_DISABLED: &str = "sub_workflow_child_disabled";
/// KT-1516 — a launch card's run refused at its workflow's concurrency limit.
pub const CONCURRENCY_LIMIT_REACHED: &str = "concurrency_limit_reached";
const CONFIG_REFUSALS: [&str; 4] = [
    FOREACH_NEEDS_WORKTREE,
    FOREACH_NEEDS_PROJECT,
    CHILD_DISABLED,
    CONCURRENCY_LIMIT_REACHED,
];

const HOW_TO_FIX: &str =
    "Install or enable the agent in Settings › Agents and models, or choose another one.";

/// An agent that cannot start, with the Agent step (name and position) that
/// needs it; a Quick Prompt or a discussion has no step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnavailableAgent {
    #[serde(default)]
    pub step: String,
    #[serde(default)]
    pub position: usize,
    pub agent: AgentType,
    /// The step's `multi_agent_review` reviewer is the agent missing.
    #[serde(default)]
    pub reviewer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_workflow: Option<String>,
    /// Turned off in Settings at the launch, rather than missing from the machine.
    #[serde(default, skip_serializing_if = "is_false")]
    pub turned_off: bool,
    /// All the prerequisites that were missing at the same launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_setup: Option<NativeSetup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSetup {
    pub not_installed: bool,
    pub native_not_enabled: bool,
    pub auth_required: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl UnavailableAgent {
    /// `agent` as a Quick Prompt or a discussion needs it: no step.
    pub fn launch(agent: AgentType, disabled: &[AgentType]) -> Self {
        Self {
            turned_off: disabled.contains(&agent),
            native_setup: None,
            step: String::new(),
            position: 0,
            agent,
            reviewer: false,
            sub_workflow: None,
        }
    }
}

/// What a refused launch was, for its English sentence.
#[derive(Debug, Clone, Copy)]
pub enum RefusedLaunch<'a> {
    Workflow,
    QuickPrompt(&'a str),
    Discussion,
}

/// The refusal for `missing`, in the coded form.
pub fn agents_unavailable_error(missing: &[UnavailableAgent]) -> String {
    format!(
        "{AGENTS_UNAVAILABLE}:{}",
        serde_json::to_string(missing).unwrap_or_default()
    )
}

/// The coded refusal's list, or `None` for any other error.
pub fn parse_agents_unavailable(error: &str) -> Option<Vec<UnavailableAgent>> {
    let list = error.strip_prefix(AGENTS_UNAVAILABLE)?.strip_prefix(':')?;
    serde_json::from_str(list).ok()
}

/// A configuration refusal: its code, its values and its English sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRefusal {
    pub code: &'static str,
    pub params: BTreeMap<String, String>,
    pub sentence: String,
}

/// The coded form of a configuration refusal.
pub fn config_refusal_error(
    code: &'static str,
    params: &BTreeMap<String, String>,
    sentence: &str,
) -> String {
    format!(
        "{code}:{}\n{sentence}",
        serde_json::to_string(params).unwrap_or_default()
    )
}

/// The coded configuration refusal, or `None` for any other error.
pub fn parse_config_refusal(error: &str) -> Option<ConfigRefusal> {
    let (head, sentence) = error.split_once('\n')?;
    let (code, values) = head.split_once(':')?;
    let code = CONFIG_REFUSALS.into_iter().find(|known| *known == code)?;
    Some(ConfigRefusal {
        code,
        params: serde_json::from_str(values).ok()?,
        sentence: sentence.to_string(),
    })
}

fn state(item: &UnavailableAgent) -> String {
    let mut reasons = Vec::new();
    if item.turned_off {
        reasons.push("turned off");
    }
    if let Some(setup) = &item.native_setup {
        if setup.not_installed {
            reasons.push("not installed");
        }
        if setup.native_not_enabled {
            reasons.push("not allowed to start in Kronn");
        }
        if setup.auth_required {
            reasons.push("not signed in");
        }
    }
    if reasons.is_empty() {
        reasons.push("not installed or not set up on this machine");
    }
    reasons.join(", ")
}

/// The wizard's default names (`step-N`, `main`) say nothing: such a step is named by its position.
fn step_label(item: &UnavailableAgent) -> String {
    let default_name = item.step.is_empty()
        || item.step == "main"
        || item
            .step
            .strip_prefix("step-")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()));
    let step = if default_name {
        format!("step {}", item.position)
    } else {
        format!("step {} '{}'", item.position, item.step)
    };
    let step = match &item.sub_workflow {
        Some(child) => format!("{step} of sub-workflow '{child}'"),
        None => step,
    };
    if item.reviewer {
        format!("the reviewer of {step}")
    } else {
        step
    }
}

/// The refusal in English, naming each step (for a workflow) and agent, why
/// it cannot start and how to fix it.
pub fn refusal_sentence(launch: RefusedLaunch<'_>, missing: &[UnavailableAgent]) -> String {
    let name = |item: &UnavailableAgent| crate::agents::agent_display_name(&item.agent);
    let (lead, reasons): (String, Vec<String>) = match launch {
        RefusedLaunch::Workflow => (
            "Workflow not launched, no run was created".into(),
            missing
                .iter()
                .map(|item| {
                    format!(
                        "{} needs {}, which is {}",
                        step_label(item),
                        name(item),
                        state(item)
                    )
                })
                .collect(),
        ),
        RefusedLaunch::QuickPrompt(quick_prompt) => (
            format!("Quick Prompt '{quick_prompt}' not launched, no discussion was created"),
            missing
                .iter()
                .map(|item| format!("{} is {}", name(item), state(item)))
                .collect(),
        ),
        RefusedLaunch::Discussion => (
            "Discussion not created".into(),
            missing
                .iter()
                .map(|item| format!("{} is {}", name(item), state(item)))
                .collect(),
        ),
    };
    format!("{lead}: {}. {HOW_TO_FIX}", reasons.join("; "))
}

/// The values the interface words the refusal with: what was launched, the
/// agents and those turned off (comma-separated) and, for a workflow, its steps
/// as the coded list.
pub fn refusal_params(
    launch: RefusedLaunch<'_>,
    missing: &[UnavailableAgent],
) -> BTreeMap<String, String> {
    let names = |turned_off_only: bool| {
        let mut names: Vec<String> = Vec::new();
        for item in missing
            .iter()
            .filter(|item| item.turned_off || !turned_off_only)
        {
            let name = format!("{:?}", item.agent);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.join(",")
    };
    let kind = match launch {
        RefusedLaunch::Workflow => "workflow",
        RefusedLaunch::QuickPrompt(_) => "quick_prompt",
        RefusedLaunch::Discussion => "discussion",
    };
    let mut params = BTreeMap::from([
        ("launch".to_string(), kind.to_string()),
        ("agents".to_string(), names(false)),
    ]);
    let turned_off = names(true);
    if !turned_off.is_empty() {
        params.insert("turned_off".into(), turned_off);
    }
    for item in missing {
        if let Some(setup) = &item.native_setup {
            for (code, missing) in [
                ("not_installed", setup.not_installed),
                ("native_not_enabled", setup.native_not_enabled),
                ("auth_required", setup.auth_required),
            ] {
                if missing {
                    let names = params.entry(code.to_owned()).or_default();
                    if !names.is_empty() {
                        names.push(',');
                    }
                    names.push_str(&format!("{:?}", item.agent));
                }
            }
        }
    }
    if matches!(launch, RefusedLaunch::Workflow) {
        params.insert(
            "steps".into(),
            serde_json::to_string(missing).unwrap_or_default(),
        );
    }
    params
}

/// A stored diagnostic as the API serves it: a coded refusal becomes its
/// English sentence, with its code and values beside it; any other text is
/// served as it is.
pub fn present_diagnostic(
    stored: Option<String>,
    launch: RefusedLaunch<'_>,
) -> (Option<String>, Option<String>, BTreeMap<String, String>) {
    if let Some(missing) = stored.as_deref().and_then(parse_agents_unavailable) {
        return (
            Some(refusal_sentence(launch, &missing)),
            Some(AGENTS_UNAVAILABLE.into()),
            refusal_params(launch, &missing),
        );
    }
    match stored.as_deref().and_then(parse_config_refusal) {
        Some(refusal) => (
            Some(refusal.sentence),
            Some(refusal.code.into()),
            refusal.params,
        ),
        None => (stored, None, BTreeMap::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kiro_turned_off() -> UnavailableAgent {
        UnavailableAgent {
            step: "step-2".into(),
            position: 2,
            agent: AgentType::Kiro,
            reviewer: false,
            sub_workflow: None,
            turned_off: true,
            native_setup: None,
        }
    }

    // KT-2323 — a caller that does not read the code (MCP, a TriggerWorkflow
    // step) is told each step, its agent, why, and how to fix it.
    #[test]
    fn a_refusal_reads_in_english_for_a_caller_without_the_code() {
        let missing = vec![
            kiro_turned_off(),
            UnavailableAgent {
                step: "Analyse".into(),
                position: 3,
                agent: AgentType::Codex,
                reviewer: true,
                sub_workflow: Some("enfant".into()),
                turned_off: false,
                native_setup: None,
            },
        ];
        let coded = agents_unavailable_error(&missing);
        assert_eq!(parse_agents_unavailable(&coded), Some(missing.clone()));
        assert_eq!(parse_agents_unavailable("Workflow is disabled"), None);
        assert_eq!(
            refusal_sentence(RefusedLaunch::Workflow, &missing),
            "Workflow not launched, no run was created: step 2 needs Kiro, which is turned off; \
             the reviewer of step 3 'Analyse' of sub-workflow 'enfant' needs Codex, which is not \
             installed or not set up on this machine. Install or enable the agent in Settings › \
             Agents and models, or choose another one."
        );
        let gemini = [UnavailableAgent::launch(AgentType::GeminiCli, &[])];
        assert_eq!(
            refusal_sentence(RefusedLaunch::QuickPrompt("Triage"), &gemini),
            "Quick Prompt 'Triage' not launched, no discussion was created: Gemini CLI is not \
             installed or not set up on this machine. Install or enable the agent in Settings › \
             Agents and models, or choose another one."
        );
        assert_eq!(
            refusal_sentence(RefusedLaunch::Discussion, &gemini),
            "Discussion not created: Gemini CLI is not installed or not set up on this machine. \
             Install or enable the agent in Settings › Agents and models, or choose another one."
        );
    }

    // KT-2323 — a stored refusal is served in English, its code and values
    // beside it; any other diagnostic as it was written.
    #[test]
    fn a_stored_refusal_is_served_with_its_code_and_values() {
        let coded = agents_unavailable_error(&[kiro_turned_off()]);
        assert_eq!(
            coded,
            r#"agents_unavailable:[{"step":"step-2","position":2,"agent":"Kiro","reviewer":false,"turned_off":true}]"#
        );
        let (text, code, params) = present_diagnostic(Some(coded), RefusedLaunch::Workflow);
        assert!(text.unwrap().starts_with("Workflow not launched"));
        assert_eq!(code.as_deref(), Some(AGENTS_UNAVAILABLE));
        assert_eq!(params["launch"], "workflow");
        assert_eq!(params["agents"], "Kiro");
        assert_eq!(params["turned_off"], "Kiro");
        assert!(params["steps"].contains(r#""step":"step-2""#));

        let qp = agents_unavailable_error(&[UnavailableAgent::launch(
            AgentType::Kiro,
            &[AgentType::Kiro],
        )]);
        let (text, _, params) = present_diagnostic(Some(qp), RefusedLaunch::QuickPrompt("Triage"));
        assert!(text.unwrap().contains("Kiro is turned off"));
        assert_eq!(
            params,
            BTreeMap::from([
                ("agents".into(), "Kiro".into()),
                ("launch".into(), "quick_prompt".into()),
                ("turned_off".into(), "Kiro".into()),
            ])
        );

        let foreach = config_refusal_error(
            FOREACH_NEEDS_WORKTREE,
            &BTreeMap::from([("step".into(), "review_each".into())]),
            "Workflow not launched: step « review_each » needs a git worktree.",
        );
        let (text, code, params) = present_diagnostic(Some(foreach), RefusedLaunch::Workflow);
        assert_eq!(
            text.as_deref(),
            Some("Workflow not launched: step « review_each » needs a git worktree.")
        );
        assert_eq!(code.as_deref(), Some(FOREACH_NEEDS_WORKTREE));
        assert_eq!(params["step"], "review_each");

        let other = present_diagnostic(Some("provider refused".into()), RefusedLaunch::Workflow);
        assert_eq!(
            other,
            (Some("provider refused".into()), None, BTreeMap::new())
        );
    }
}
