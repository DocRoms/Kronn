//! Agent names and runtime deferrals stored in discussion, session and dispatch rows.
use crate::models::AgentType;

pub fn parse_agent_type(s: &str) -> rusqlite::Result<AgentType> {
    Ok(match s {
        "ClaudeCode" => AgentType::ClaudeCode,
        "Codex" => AgentType::Codex,
        "OpenCode" => AgentType::OpenCode,
        "Vibe" => AgentType::Vibe,
        "GeminiCli" => AgentType::GeminiCli,
        "Kiro" => AgentType::Kiro,
        "CopilotCli" => AgentType::CopilotCli,
        "Ollama" => AgentType::Ollama,
        "LiteLlm" => AgentType::LiteLlm,
        "Nvidia" => AgentType::Nvidia,
        "Custom" => AgentType::Custom,
        _ => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                "unknown persisted agent type".into(),
            ));
        }
    })
}

pub fn format_agent_type(a: &AgentType) -> String {
    match a {
        AgentType::ClaudeCode => "ClaudeCode".into(),
        AgentType::Codex => "Codex".into(),
        AgentType::OpenCode => "OpenCode".into(),
        AgentType::Vibe => "Vibe".into(),
        AgentType::GeminiCli => "GeminiCli".into(),
        AgentType::Kiro => "Kiro".into(),
        AgentType::CopilotCli => "CopilotCli".into(),
        AgentType::Ollama => "Ollama".into(),
        AgentType::LiteLlm => "LiteLlm".into(),
        AgentType::Nvidia => "Nvidia".into(),
        AgentType::Custom => "Custom".into(),
    }
}

/// KT-1758 — what `last_error` starts with after a deferral for an unavailable
/// runtime. The claim keeps it (every other `last_error` is cleared there), so
/// the count of consecutive deferrals survives the claim that follows each one.
pub const RUNTIME_UNAVAILABLE_PREFIX: &str = "runtime_unavailable";

/// KT-2261 — the message id of a retried turn's wait notice, before its dispatch
/// id: the restart recovery never reads such a line as the room moving on.
pub const RUNTIME_WAIT_NOTICE_PREFIX: &str = "runtime-unavailable:";

/// KT-1758 — the `last_error` of the `count`-th consecutive deferral, `reason`
/// being its own (KT-2261: whatever the earlier ones said). The first reads
/// `runtime_unavailable: <reason>` as it always did; the next ones carry their
/// count, `runtime_unavailable[3]: <reason>`.
pub fn runtime_unavailable_marker(count: u32, reason: &str) -> String {
    if count <= 1 {
        format!("{RUNTIME_UNAVAILABLE_PREFIX}: {reason}")
    } else {
        format!("{RUNTIME_UNAVAILABLE_PREFIX}[{count}]: {reason}")
    }
}

/// KT-1758 — the count and the reason a [`runtime_unavailable_marker`] holds.
/// `None` for any other `last_error`. A bare `runtime_unavailable` (no reason)
/// is one deferral with an empty reason.
pub fn parse_runtime_unavailable(last_error: &str) -> Option<(u32, &str)> {
    let rest = last_error.strip_prefix(RUNTIME_UNAVAILABLE_PREFIX)?;
    let (count, rest) = match rest.strip_prefix('[') {
        Some(counted) => {
            let (digits, after) = counted.split_once(']')?;
            (digits.parse::<u32>().ok()?, after)
        }
        None => (1, rest),
    };
    if rest.is_empty() {
        return Some((count, ""));
    }
    let reason = rest.strip_prefix(':')?;
    Some((count, reason.strip_prefix(' ').unwrap_or(reason)))
}
