//! KT-2479 — an Agent step whose agent answered nothing, or whose tool call
//! Kronn refused, says so in its result instead of passing on in Success.

use super::*;
use crate::acp::{
    AcpAgent, AcpCapability, AcpConfigOption, AcpError, AcpInitialize, AcpNegotiatedCapabilities,
    AcpSessionEvent, AcpSessionTarget,
};

/// One ACP turn: its text, and the tool calls the broker refused meanwhile.
struct Turn {
    text: &'static str,
    denials: Vec<String>,
}

#[async_trait::async_trait]
impl crate::acp::AcpTransport for Turn {
    async fn initialize(&self, _: AcpInitialize) -> Result<AcpNegotiatedCapabilities, AcpError> {
        Ok(AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities: [
                AcpCapability::Sessions,
                AcpCapability::Streaming,
                AcpCapability::Cancellation,
                AcpCapability::McpInjection,
            ]
            .into_iter()
            .collect(),
        })
    }
    async fn create_session(&self) -> Result<AcpSessionTarget, AcpError> {
        AcpSessionTarget::new(AcpAgent::ClaudeCode, "empty-output-turn")
    }
    async fn config_options(&self) -> Vec<AcpConfigOption> {
        Vec::new()
    }
    async fn set_config_option(
        &self,
        _: &AcpSessionTarget,
        _: &str,
        _: &str,
    ) -> Result<(), AcpError> {
        Ok(())
    }
    async fn resume_session(&self, _: &AcpSessionTarget) -> Result<(), AcpError> {
        Ok(())
    }
    async fn prompt(
        &self,
        _: &AcpSessionTarget,
        _: &str,
        events: tokio::sync::mpsc::Sender<AcpSessionEvent>,
    ) -> Result<(), AcpError> {
        if !self.text.is_empty() {
            let _ = events
                .send(AcpSessionEvent::TextDelta(self.text.into()))
                .await;
        }
        let _ = events.send(AcpSessionEvent::Completed).await;
        Ok(())
    }
    async fn cancel(&self, _: &AcpSessionTarget) -> Result<(), AcpError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AcpError> {
        Ok(())
    }
    fn permission_denials(&self) -> Vec<String> {
        self.denials.clone()
    }
}

async fn run_turn(turn: Turn) -> StepResult {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();
    let work_dir = runner::resolve_agent_work_dir(Some(&project), &project).unwrap();
    let _route = runner::test_acp_routes::route(&work_dir, Arc::new(turn));
    let step = WorkflowStep {
        name: "check".into(),
        step_type: StepType::Agent,
        agent: AgentType::ClaudeCode,
        prompt_template: "Run git rev-parse".into(),
        ..WorkflowStep::default()
    };
    let tokens = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    execute_step(
        &step,
        &project,
        None,
        &project,
        &tokens,
        false,
        &TemplateContext::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some("test-run"),
    )
    .await
    .result
}

const REFUSED: &str = "this `execute` tool call — the runtime reported neither which tool \
                       nor which files it uses.";

#[tokio::test]
async fn an_agent_that_answers_nothing_fails_its_step() {
    for text in ["", " \n\t"] {
        let result = run_turn(Turn {
            text,
            denials: Vec::new(),
        })
        .await;
        assert_eq!(result.status, RunStatus::Failed, "{:?}", result.output);
        assert!(result.output.contains(AGENT_NO_OUTPUT), "{}", result.output);
        let attempt = &result.agent_provenance.as_ref().unwrap().attempts[0];
        assert!(
            !attempt.succeeded,
            "an empty answer is not a successful attempt"
        );
    }
}

#[tokio::test]
async fn a_refused_tool_call_shows_in_the_step_result() {
    let silent = run_turn(Turn {
        text: "",
        denials: vec![REFUSED.into()],
    })
    .await;
    assert_eq!(silent.status, RunStatus::Failed, "{}", silent.output);
    assert!(silent.output.contains(AGENT_NO_OUTPUT), "{}", silent.output);
    assert!(
        silent
            .output
            .contains(&format!("{APPROVAL_DENIED_PREFIX} {REFUSED}")),
        "{}",
        silent.output
    );

    let answered = run_turn(Turn {
        text: "REFUS Tool execution denied by approval callback",
        denials: vec![REFUSED.into()],
    })
    .await;
    assert_eq!(answered.status, RunStatus::Success, "{}", answered.output);
    assert!(
        answered
            .output
            .lines()
            .any(|line| line == format!("{APPROVAL_DENIED_PREFIX} {REFUSED}")),
        "{}",
        answered.output
    );
    assert!(
        answered.output.ends_with("approval callback"),
        "{}",
        answered.output
    );
}

#[test]
fn later_steps_read_the_answer_without_the_runtime_notices() {
    let denied = format!("{APPROVAL_DENIED_PREFIX} {REFUSED}");
    let fallback = "[structured-output fallback: Ollama rejected constrained JSON]";
    for (notices, answer) in [
        (vec![denied.clone()], "{\"pr\": 42}"),
        (vec![fallback.to_string(), denied.clone()], "{\"pr\": 42}"),
        (vec![denied.clone()], "\nstarts with a blank line"),
    ] {
        let stored = with_runtime_notices(answer.to_string(), &notices);
        assert!(stored.starts_with(&notices[0]), "{stored}");
        assert_eq!(without_runtime_notices(&stored), answer);
    }
    // An answer is never cut: no notice, or a notice line the answer itself goes on from.
    for kept in ["{\"pr\": 42}", &format!("{denied}\nno blank line after it")] {
        assert_eq!(without_runtime_notices(kept), kept);
    }
}
