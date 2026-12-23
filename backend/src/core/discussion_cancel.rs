//! Registry keys shared by stopping and deleting discussions.

/// The cancel-registry keys under which work of discussion `id` may be live:
/// its legacy stream, each of its dispatches, and each of its resume jobs
/// (a command job runs in the discussion's folder).
pub fn discussion_cancel_keys(
    conn: &rusqlite::Connection,
    id: &str,
) -> anyhow::Result<Vec<String>> {
    let keys = conn
        .prepare(
            "SELECT ?1
             UNION SELECT id FROM agent_dispatch_jobs WHERE discussion_id = ?1
             UNION SELECT 'agent-job:' || id FROM agent_resume_jobs WHERE discussion_id = ?1",
        )?
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(keys)
}

/// The cancel-registry key of a discussion's running debate.
pub fn debate_cancel_key(discussion_id: &str) -> String {
    format!("debate:{discussion_id}")
}
