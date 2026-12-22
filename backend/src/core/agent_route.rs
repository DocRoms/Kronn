//! How each agent runs in production. The access rule reads it (a native agent
//! runs only at Accès complet), and so does the dispatch in `crate::acp`: one
//! exhaustive classification for both.

use crate::models::AgentType;

/// The production transport Kronn can actually start today. Candidate ACP
/// support and an active ACP route are deliberately separate: callers must
/// never label a direct CLI invocation as native/adapted ACP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpProductionRoute {
    NativeAcp,
    /// Codex/Claude via `ClaudeAcpAdapter`/`CodexAcpAdapter` — the same
    /// `AcpHost` as native agents, but the wire is each CLI's own
    /// non-interactive protocol rather than ACP JSON-RPC.
    AdaptedAcp,
    DirectCliMigration,
    HttpModelProvider,
}

/// Product defaults, independent of per-agent runtime overrides. Claude and
/// Codex use the shared ACP host; an explicit override can retain direct CLI.
pub fn production_route(agent: &AgentType) -> AcpProductionRoute {
    match agent {
        AgentType::OpenCode
        | AgentType::GeminiCli
        | AgentType::CopilotCli
        | AgentType::Kiro
        | AgentType::Vibe => AcpProductionRoute::NativeAcp,
        AgentType::ClaudeCode | AgentType::Codex => AcpProductionRoute::AdaptedAcp,
        AgentType::Ollama | AgentType::LiteLlm | AgentType::Nvidia | AgentType::Custom => {
            AcpProductionRoute::HttpModelProvider
        }
    }
}

/// KT-2451 (owner decision 2026-12-17) — a native ACP runtime loads the
/// repository's plugins and runs its own shell: no system sandbox holds it and
/// Kronn's broker sees only what it asks, so only Accès complet launches it.
/// `crate::acp::resolve_acp_route` never turns a native route into another.
pub fn runs_only_at_full_access(agent: &AgentType) -> bool {
    production_route(agent) == AcpProductionRoute::NativeAcp
}
