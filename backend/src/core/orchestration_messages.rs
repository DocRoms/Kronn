//! Message formats shared by the execution journal, publication and live orchestration.
use crate::core::room_lang::RoomLang;
use crate::models::{DiscussionMessage, MessageChannel, MessageRole};

/// KT-2021 — the deferral reason of a worker launch held because a previous
/// session of its execution is still alive. Followed by `: dispatch <id>`.
pub const PREVIOUS_WORKER_SESSION_ALIVE: &str = "previous_worker_session_alive";

/// How much of a failing validation's output travels in a message. The end is
/// kept, because a compiler or a test runner prints its verdict last, and so is
/// the start (KT-1438): the first error (a Twig exception, the first failing
/// test) is what a worker needs, and a wrapper's last lines are only its own
/// `make: Error 1`.
pub const REWORK_OUTPUT_LIMIT: usize = 4_000;
const REWORK_OUTPUT_HEAD: usize = 1_500;

/// A fenced block that the text itself cannot close early.
pub fn fenced_output(output: &str, lang: RoomLang) -> String {
    // Redacted whole, before the cut: a credential split by it would escape the
    // patterns, and the head kept since KT-1438 is where errors print theirs.
    let output = crate::core::redact::redact_stored_text(output);
    let output = output.as_str();
    let total = output.chars().count();
    let shown: String = if total > REWORK_OUTPUT_LIMIT {
        let tail_len = REWORK_OUTPUT_LIMIT - REWORK_OUTPUT_HEAD;
        let head: String = output.chars().take(REWORK_OUTPUT_HEAD).collect();
        let tail: String = output.chars().skip(total - tail_len).collect();
        let omitted = total - REWORK_OUTPUT_LIMIT;
        lang.pick(
            format!("{head}\n[… {omitted} caractères omis]\n{tail}"),
            format!("{head}\n[… {omitted} characters omitted]\n{tail}"),
            format!("{head}\n[… {omitted} caracteres omitidos]\n{tail}"),
            format!("{head}\n[… 已省略 {omitted} 个字符]\n{tail}"),
        )
    } else {
        output.to_string()
    };
    let longest_run = shown
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat((longest_run + 1).max(3));
    format!("{fence}text\n{}\n{fence}", shown.trim_end())
}

const TIMEOUT_MARKER_PREFIX: &str = "[kronn: validation timed out";

/// First line of a validation summary the limit stopped.
pub fn timeout_marker(limit: u64, ceiling: u64) -> String {
    format!("{TIMEOUT_MARKER_PREFIX} after {limit}s, ceiling {ceiling}s]")
}

/// A command's own output that opens like Kronn's marker is not one: it is shifted
/// so it can never be read as the timeout verdict.
pub fn unspoofed(output: String) -> String {
    if output.starts_with(TIMEOUT_MARKER_PREFIX) {
        format!("[output] {output}")
    } else {
        output
    }
}

/// `(limit, ceiling)` of a validation the limit stopped, read from its output.
pub fn parse_timeout_marker(output: &str) -> Option<(u64, u64)> {
    let first = output.lines().next()?.strip_prefix(TIMEOUT_MARKER_PREFIX)?;
    let rest = first.strip_prefix(" after ")?;
    let (limit, rest) = rest.split_once("s, ceiling ")?;
    let ceiling = rest.strip_suffix("s]")?;
    Some((limit.parse().ok()?, ceiling.parse().ok()?))
}

/// An orchestrator-authored discussion message (brief, control offer, attach notice):
/// a backend-authored `User`/`Main` message with the `Orchestrateur` pseudonym. The
/// caller sets the deterministic id so a resume can never double-post.
pub fn orchestrator_message(id: String, content: String) -> DiscussionMessage {
    DiscussionMessage {
        id,
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content,
        agent_type: None,
        timestamp: chrono::Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    }
}
