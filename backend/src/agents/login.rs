//! Model-free CLI sign-in checks shared by discovery and discussion preflight.
//! Only a verdict leaves the probe. Never store or log the returned identity.

use crate::models::AgentType;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    SignedIn,
    SignedOut,
    Unknown,
}

/// Gemini CLI can fall back to its own encrypted file. Only a positive
/// Keychain match proves anything. The CLI answers for every other case.
pub(super) async fn gemini_stored_key() -> Option<bool> {
    #[cfg(target_os = "macos")] // The security tool queries the macOS Keychain.
    if !crate::core::test_mode::on()
        && !crate::core::cmd::real_agents_forbidden()
        && !super::env_is_true("GEMINI_FORCE_FILE_STORAGE")
    {
        return keychain_presence("/usr/bin/security", Duration::from_secs(1)).await;
    }
    None
}

#[cfg(any(target_os = "macos", all(test, feature = "full-tests", unix)))] // macOS tool, POSIX fixture elsewhere.
async fn keychain_presence(tool: &str, bound: Duration) -> Option<bool> {
    use std::process::Stdio;
    // No -g or -w. Request item metadata only, discard even that, and
    // ignore any temporary test entry written by the CLI under this service.
    let mut command = crate::core::cmd::tool_cmd(tool);
    command
        .args([
            "find-generic-password",
            "-s",
            "gemini-cli-api-key",
            "-a",
            "default-api-key",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(bound, command.status())
        .await
        .ok()?
        .ok()?;
    status.success().then_some(true)
}

/// The CLI's own, model-free sign-in status command, where one exists.
fn login_command(agent: &AgentType) -> Option<&'static [&'static str]> {
    match agent {
        AgentType::ClaudeCode => Some(&["auth", "status", "--json"]),
        AgentType::Codex => Some(&["login", "status"]),
        AgentType::Kiro => Some(&["whoami"]),
        _ => None,
    }
}

pub async fn login_status(agent: &AgentType, binary: Option<&str>, bound: Duration) -> Login {
    let (Some(args), Some(binary)) = (login_command(agent), binary) else {
        return Login::Unknown;
    };
    let family = crate::core::child_env::AgentFamily::from_agent_type(agent);
    let mut command = crate::core::cmd::discovery_cmd(binary, family);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(bound, command.output()).await {
        Ok(Ok(output)) => parse_login(
            agent,
            output.status.success(),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        ),
        _ => Login::Unknown,
    }
}

/// Only a recognised answer is trusted: anything else, an unknown subcommand
/// included, stays unknown.
fn parse_login(agent: &AgentType, success: bool, stdout: &str, stderr: &str) -> Login {
    let text = format!("{stdout}\n{stderr}").to_lowercase();
    match agent {
        AgentType::ClaudeCode => serde_json::from_str::<serde_json::Value>(stdout.trim())
            .ok()
            .and_then(|status| status.get("loggedIn").and_then(|value| value.as_bool()))
            .map_or(Login::Unknown, |signed_in| {
                if signed_in {
                    Login::SignedIn
                } else {
                    Login::SignedOut
                }
            }),
        AgentType::Codex | AgentType::Kiro if text.contains("not logged in") => Login::SignedOut,
        AgentType::Codex if success && text.contains("logged in") => Login::SignedIn,
        AgentType::Kiro if success && !text.trim().is_empty() => Login::SignedIn,
        _ => Login::Unknown,
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[cfg(unix)] // Runs a /bin/sh script with executable mode bits, never the real keychain.
    #[tokio::test]
    async fn gemini_checks_only_the_exact_item_metadata_and_leaves_failures_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("security");
        let probe = |bound| keychain_presence(executable.to_str().unwrap(), bound);
        let bound = Duration::from_secs(2);
        assert_eq!(probe(bound).await, None);
        for (exit, expected) in [(0, Some(true)), (44, None), (1, None)] {
            crate::core::test_mode::write_executable(&executable, format!(
                "#!/bin/sh\n[ \"$#\" = 5 ] && [ \"$*\" = 'find-generic-password -s gemini-cli-api-key -a default-api-key' ] || exit 2\nexit {exit}\n"
            ));
            assert_eq!(probe(bound).await, expected);
        }
        crate::core::test_mode::write_executable(&executable, "#!/bin/sh\nexec /bin/sleep 3\n");
        assert_eq!(probe(Duration::from_millis(50)).await, None);
    }

    #[test]
    fn only_a_recognised_sign_in_answer_is_trusted() {
        use super::Login::*;
        let parse = super::parse_login;
        assert_eq!(
            parse(&AgentType::ClaudeCode, true, r#"{"loggedIn":true}"#, ""),
            SignedIn
        );
        assert_eq!(
            parse(&AgentType::ClaudeCode, false, r#"{"loggedIn":false}"#, ""),
            SignedOut
        );
        assert_eq!(
            parse(&AgentType::ClaudeCode, true, "Logged in", ""),
            Unknown
        );
        assert_eq!(
            parse(&AgentType::Codex, true, "Logged in using ChatGPT", ""),
            SignedIn
        );
        assert_eq!(
            parse(&AgentType::Codex, false, "", "Not logged in"),
            SignedOut
        );
        assert_eq!(
            parse(&AgentType::Codex, false, "", "unexpected argument"),
            Unknown
        );
        assert_eq!(
            parse(&AgentType::Kiro, false, "Not logged in", ""),
            SignedOut
        );
        assert_eq!(
            parse(&AgentType::Kiro, true, "user@example.com", ""),
            SignedIn
        );
        assert_eq!(parse(&AgentType::OpenCode, true, "Logged in", ""), Unknown);
    }
}
