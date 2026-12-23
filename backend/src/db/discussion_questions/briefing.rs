//! A briefing card participates in the same savepoint as its answer.
//! The audit supplies the save logic and returns any work that must wait for RELEASE.

/// Every briefing card carries `audit-briefing:<project>:<discussion>:<set>`:
/// the answers are accepted only in that discussion, for that project, and
/// only for the latest set posted there.
pub const TASK_REF_PREFIX: &str = "audit-briefing:";

pub fn task_ref(project_id: &str, discussion_id: &str, set: &str) -> String {
    format!("{TASK_REF_PREFIX}{project_id}:{discussion_id}:{set}")
}

/// `(project, discussion, set)` of a briefing card's task reference.
pub fn parse_task_ref(task_ref: &str) -> Option<(&str, &str, &str)> {
    let mut parts = task_ref.strip_prefix(TASK_REF_PREFIX)?.splitn(3, ':');
    let parsed = (parts.next()?, parts.next()?, parts.next()?);
    (!parsed.2.is_empty()).then_some(parsed)
}

pub struct Answer<'a> {
    pub conn: &'a rusqlite::Connection,
    pub discussion_id: &'a str,
    pub task_ref: &'a str,
    pub question: &'a super::DiscussionQuestion,
    pub option: Option<&'a str>,
    pub text: Option<&'a str>,
}

/// File updates consume the saved state once, after the answer succeeds.
pub type AfterCommit = Box<dyn FnOnce() -> Result<(), String>>;
pub struct OnCardAnswered(pub fn(Answer<'_>) -> Result<Option<AfterCommit>, String>);
inventory::collect!(OnCardAnswered);
