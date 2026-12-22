//! The words for an API plugin's access policy, in prompts and tool output.
//! What a policy allows is decided in `core::api_access`.
use crate::models::{ApiAccessPolicy, ApiAccessRule, ApiAccessSubject};

/// The agents a rule names.
pub fn describe_subjects(subjects: &[ApiAccessSubject]) -> String {
    if subjects.is_empty() {
        return "no agent".into();
    }
    subjects
        .iter()
        .map(|s| match s.model.as_deref() {
            Some(model) if !model.trim().is_empty() => format!("{:?} ({model})", s.agent),
            _ => format!("{:?}", s.agent),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line telling an agent what a rule allows, for prompts and tool output.
pub fn describe_rule(rule: &ApiAccessRule) -> String {
    match rule {
        ApiAccessRule::All => "all agents".into(),
        ApiAccessRule::Agents { agents } => format!("only {}", describe_subjects(agents)),
        ApiAccessRule::LocalOnly => "local models only".into(),
        ApiAccessRule::Blocked => "blocked".into(),
    }
}

/// Prompt lines describing a plugin's policy, for the API context block.
pub fn describe_policy(policy: &ApiAccessPolicy) -> String {
    let mut out = format!(
        "Access policy: {}; strict, only the endpoints listed here can be called.\n",
        describe_rule(&policy.access)
    );
    for endpoint in &policy.endpoints {
        out.push_str(&format!(
            "  - {} {}: {}\n",
            endpoint.method,
            endpoint.path,
            describe_rule(&endpoint.access)
        ));
    }
    out
}
