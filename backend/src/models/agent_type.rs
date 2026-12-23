//! Agent identity shared by launches and settings.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub enum AgentType {
    /// 0.8.5 — picked as the serde default for `WorkflowStep.agent`. The
    /// field is required at runtime for agent-driven steps (Agent /
    /// BatchQuickPrompt) but irrelevant for non-LLM steps (ApiCall,
    /// Exec, Gate, …). Before this default the wizard had to invent a
    /// placeholder agent on every ApiCall step or the JSON payload
    /// failed to deserialize on `PUT /workflow-steps/test-api-call`
    /// with `missing field "agent"` (caught the user during the JIRA
    /// helper dogfooding on 2026-05-17). ClaudeCode is the safe pick
    /// because it's the only agent guaranteed to be installed by the
    /// onboarding flow.
    #[default]
    ClaudeCode,
    Codex,
    /// OpenCode uses the ACP transport; it is a CLI identity, never the
    /// generic `Custom` HTTP connection bucket.
    OpenCode,
    Vibe,
    GeminiCli,
    Kiro,
    CopilotCli,
    /// Local LLM via Ollama (0.4.0). Runs over the HTTP `/api/chat` path,
    /// not a CLI process. It has no host shell or arbitrary MCP bridge; Kronn
    /// exposes a bounded native workspace/Git/API catalogue server-side when
    /// the execution context provides the corresponding scope.
    Ollama,
    /// OpenAI-compatible proxy (LiteLLM). Same HTTP execution path as Ollama,
    /// different wire format (`OpenAiCodec`). "Installed" means the `litellm`
    /// binary is present; "reachable" means the proxy is actually running,
    /// which the health endpoint reports separately.
    LiteLlm,
    /// NVIDIA-hosted models (0.11.0). Same OpenAI-compatible HTTP path as
    /// LiteLLM — one API key serves the whole catalogue, so there is no local
    /// binary to install and "reachable" is the only meaningful health signal.
    /// The catalogue endpoint lists models the ACCOUNT may not be entitled to,
    /// so a model is only trusted once a real probe has answered.
    Nvidia,
    Custom,
}
