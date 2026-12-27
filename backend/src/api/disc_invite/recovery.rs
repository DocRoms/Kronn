//! KT-2698. A bounded snapshot taken under the same transaction that
//! authenticated the CLI. No provider lookup, prompts or worker output.
use rusqlite::{params, Connection};
use serde::Serialize;

const LIMIT: usize = 8;

#[derive(Serialize)]
pub(super) struct Snapshot {
    active_executions: Vec<Execution>,
    active_jobs: Vec<Job>,
    pull_requests: Vec<Pull>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    more_work: Vec<&'static str>,
}

#[derive(Serialize)]
struct Execution {
    execution_id: String,
    task: String,
    status: String,
    role: &'static str,
}

#[derive(Serialize)]
struct Job {
    kind: String,
    id: String,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
}

#[derive(Serialize)]
struct Pull {
    task: String,
    url: String,
    state: &'static str,
    ci_state: Option<String>,
    checked_at: Option<String>,
    changed_at: Option<String>,
}

// Reuse the current lead after a handover. Never infer the worker from
// the provider, an assignment on the same task or a sibling's message.
const OWN_EXECUTIONS: &str = "
    SELECT id, task_id, status, updated_at, dispatch_job_id,
           worker_cli_session_id = ?1 AS worker
      FROM task_executions
     WHERE status NOT IN ('Done','Failed','Cancelled')
       AND ((parent_discussion_id = ?2 AND principal_cli_session_id = ?1)
            OR worker_cli_session_id = ?1)";

fn executions(conn: &Connection, pk: i64, room: &str) -> rusqlite::Result<Vec<Execution>> {
    let mut query = conn.prepare(&format!(
        "WITH own AS ({OWN_EXECUTIONS})
         SELECT e.id, t.task_number, e.status, COALESCE(e.worker, 0)
           FROM own e JOIN planning_tasks t ON t.id = e.task_id
          ORDER BY e.updated_at DESC, e.id LIMIT ?3"
    ))?;
    let rows = query.query_map(params![pk, room, LIMIT as i64 + 1], |row| {
        Ok(Execution {
            execution_id: row.get(0)?,
            task: format!("KT-{}", row.get::<_, i64>(1)?),
            status: row.get(2)?,
            role: if row.get(3)? { "worker" } else { "lead" },
        })
    })?;
    rows.collect()
}

fn jobs(conn: &Connection, pk: i64, room: &str) -> rusqlite::Result<Vec<Job>> {
    let mut query = conn.prepare(&format!(
        "WITH own AS ({OWN_EXECUTIONS}),
         dispatch AS (
             SELECT id FROM agent_dispatch_jobs WHERE launch_cli_session_id = ?1
             UNION SELECT j.id FROM message_cli_authors a
               JOIN agent_dispatch_jobs j ON j.trigger_message_id = a.message_id
              WHERE a.cli_session_id = ?1 AND j.discussion_id = ?2
             UNION SELECT dispatch_job_id FROM own
         ),
         jobs(kind, id, status, run_id, stamp) AS (
             SELECT CASE WHEN run_type = 'batch' THEN 'quick_prompt' ELSE 'workflow' END,
                    id, status, id, started_at FROM workflow_runs
              WHERE launch_cli_session_id = ?1
                AND status IN ('Pending','Running','WaitingApproval','WaitingQuota')
             UNION ALL
             SELECT 'media', id, status, NULL, scheduled_at FROM media_jobs
              WHERE launch_cli_session_id = ?1 AND status IN ('pending','running')
             UNION ALL
             SELECT 'agent', id, status, discussion_id, updated_at FROM agent_dispatch_jobs
              WHERE id IN (SELECT id FROM dispatch) AND status IN ('Pending','Running')
             UNION ALL
             SELECT lower(kind), id, status, NULL, updated_at FROM agent_resume_jobs
              WHERE status IN ('Pending','Running')
                AND (task_execution_id IN (SELECT id FROM own)
                     OR source_dispatch_job_id IN (SELECT id FROM dispatch))
         )
         SELECT kind, id, status, run_id FROM jobs ORDER BY stamp DESC, kind, id LIMIT ?3"
    ))?;
    let rows = query.query_map(params![pk, room, LIMIT as i64 + 1], |row| {
        Ok(Job {
            kind: row.get(0)?,
            id: row.get(1)?,
            status: row.get(2)?,
            run_id: row.get(3)?,
        })
    })?;
    rows.collect()
}

fn pulls(conn: &Connection, pk: i64, room: &str) -> rusqlite::Result<Vec<Pull>> {
    // Match the exact room and repository as well as the PR number. The
    // stored verdict can predate the latest check, so retain both clocks.
    let mut query = conn.prepare(&format!(
        "WITH own AS ({OWN_EXECUTIONS}),
         linked AS (
             SELECT DISTINCT t.task_number, substr(l.url, 1, instr(l.url || '?', '?') - 1) AS link
               FROM planning_task_links l JOIN planning_tasks t ON t.id = l.task_id
              WHERE t.status NOT IN ('done','archived') AND length(l.url) <= 1024
                AND t.id IN (SELECT task_id FROM planning_task_assignees WHERE cli_session_id = ?1
                             UNION SELECT task_id FROM own)
                AND (l.url LIKE 'https://%/pull/%' OR l.url LIKE 'https://%/-/merge_requests/%')
         )
         SELECT DISTINCT l.task_number, rtrim(substr(l.link, 1, instr(l.link || '#', '#') - 1), '/') AS url,
                c.state, c.cancelled, c.checked_at, c.changed_at
           FROM linked l LEFT JOIN pull_request_ci c ON c.discussion_id = ?2
            AND lower(rtrim(substr(l.link, 1, instr(l.link || '#', '#') - 1), '/'))
              = lower('https://github.com/' || c.repository || '/pull/' || c.number)
          WHERE COALESCE(c.closed, 0) = 0
          ORDER BY c.checked_at DESC, l.task_number DESC, url"
    ))?;
    let rows = query.query_map(params![pk, room], |row| {
        let checked_at: Option<String> = row.get(4)?;
        Ok(Pull {
            task: format!("KT-{}", row.get::<_, i64>(0)?),
            url: row.get(1)?,
            state: if checked_at.is_some() {
                "open"
            } else {
                "unknown"
            },
            ci_state: if row.get::<_, Option<bool>>(3)?.unwrap_or(false) {
                Some("cancelled".into())
            } else {
                row.get(2)?
            },
            checked_at,
            changed_at: row.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        let pull = row?;
        if valid_pull(&pull.url) {
            out.push(pull);
            if out.len() > LIMIT {
                break;
            }
        }
    }
    Ok(out)
}

fn valid_pull(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    match parts.as_slice() {
        [_, _, "pull", n] | [_, _, .., "-", "merge_requests", n] => {
            n.parse::<u64>().is_ok_and(|number| number > 0)
        }
        _ => false,
    }
}

pub(super) fn snapshot(conn: &Connection, pk: i64, room: &str) -> rusqlite::Result<Snapshot> {
    let mut more_work = Vec::new();
    let mut active_executions = executions(conn, pk, room)?;
    let mut active_jobs = jobs(conn, pk, room)?;
    let mut pull_requests = pulls(conn, pk, room)?;
    for (name, count) in [
        ("active_executions", active_executions.len()),
        ("active_jobs", active_jobs.len()),
        ("pull_requests", pull_requests.len()),
    ] {
        if count > LIMIT {
            more_work.push(name);
        }
    }
    active_executions.truncate(LIMIT);
    active_jobs.truncate(LIMIT);
    pull_requests.truncate(LIMIT);
    Ok(Snapshot {
        active_executions,
        active_jobs,
        pull_requests,
        more_work,
    })
}
