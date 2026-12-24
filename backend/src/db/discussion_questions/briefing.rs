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

/// What a refused briefing card (KT-2098) leaves to run after RELEASE. The set
/// counts it as « not provided », its reason included: that is why the human
/// refused, not a fact about the project. A set that cannot be saved never
/// holds the refusal back.
pub(super) fn settle_refused(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    question: &super::DiscussionQuestion,
) -> Option<AfterCommit> {
    let task_ref = question
        .task_ref
        .as_deref()
        .filter(|task_ref| task_ref.starts_with(TASK_REF_PREFIX))?;
    let saved = (|| -> Result<Option<AfterCommit>, String> {
        let save =
            crate::core::uplink::required::<OnCardAnswered>().map_err(|error| error.to_string())?;
        conn.execute_batch("SAVEPOINT refused_briefing_card")
            .map_err(|error| error.to_string())?;
        let saved = (save.0)(Answer {
            conn,
            discussion_id,
            task_ref,
            question,
            option: None,
            text: None,
        });
        let end = match saved {
            Ok(_) => "RELEASE refused_briefing_card",
            Err(_) => "ROLLBACK TO refused_briefing_card; RELEASE refused_briefing_card",
        };
        conn.execute_batch(end).map_err(|error| error.to_string())?;
        saved
    })();
    saved.unwrap_or_else(|error| {
        tracing::warn!("briefing card refused, briefing not saved: {error}");
        None
    })
}

/// Runs what a briefing left for after RELEASE; a failure leaves the folder as
/// it was (KT-1192).
pub(super) fn finish(after: Option<AfterCommit>) {
    if let Some(Err(error)) = after.map(|after| after()) {
        tracing::warn!("briefing saved, folder left as it was: {error}");
    }
}

/// File updates consume the saved state once, after the answer succeeds.
pub type AfterCommit = Box<dyn FnOnce() -> Result<(), String>>;
pub struct OnCardAnswered(pub fn(Answer<'_>) -> Result<Option<AfterCommit>, String>);
inventory::collect!(OnCardAnswered);
