use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

use crate::core::db_time::parse_dt;
use crate::models::*;

pub const DEFAULT_DEPENDENCY_MONITORING_INTERVAL_DAYS: u16 = 7;

#[derive(Debug, Clone)]
pub struct DependencyMonitoringRecord {
    pub interval_days: Option<u16>,
    pub manifest_fingerprint: Option<u64>,
    pub summary: Option<DependencyUpdateSummary>,
}

// ─── Projects ───────────────────────────────────────────────────────────────

pub fn list_projects(conn: &Connection) -> Result<Vec<Project>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, path, repo_url, token_override_json, ai_config_json,
                created_at, updated_at, default_skill_ids_json, default_profile_id,
                briefing_notes, linked_repos_json,
                mcp_sync_status, mcp_sync_detail, mcp_synced_at, workspace_json, pinned
         FROM projects ORDER BY name",
    )?;

    let projects: Vec<Project> = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let token_override_str: Option<String> = row.get(4)?;
            let ai_config_str: String = row.get(5)?;
            let skill_ids_str: String = row.get(8)?;
            let linked_repos_str: String = row.get(11).unwrap_or_else(|_| "[]".into());
            let sync_status: Option<String> = row.get(12)?;
            let sync_detail: Option<String> = row.get(13)?;
            let sync_at: Option<String> = row.get(14)?;
            let workspace_str: Option<String> = row.get(15).unwrap_or(None);

            Ok((
                id.clone(),
                Project {
                    id,
                    name: row.get(1)?,
                    path: row.get(2)?,
                    repo_url: row.get(3)?,
                    token_override: token_override_str.and_then(|s| serde_json::from_str(&s).ok()),
                    ai_config: serde_json::from_str(&ai_config_str).unwrap_or(AiConfigStatus {
                        detected: false,
                        configs: vec![],
                    }),
                    audit_status: AiAuditStatus::default(), // enriched by API layer
                    ai_todo_count: 0,                       // enriched by API layer
                    tech_debt_count: 0,
                    needs_docs_migration: false, // enriched by API layer
                    path_exists: true,
                    write_access: None,
                    mcp_sync_report: parse_mcp_sync_report(sync_status, sync_detail, sync_at),
                    default_skill_ids: serde_json::from_str(&skill_ids_str).unwrap_or_default(),
                    default_profile_id: row.get(9)?,
                    briefing_notes: row.get(10)?,
                    linked_repos: serde_json::from_str(&linked_repos_str).unwrap_or_default(),
                    workspace: workspace_str
                        .as_deref()
                        .and_then(|value| serde_json::from_str(value).ok()),
                    pinned: row.get::<_, i64>(16)? != 0,
                    created_at: parse_dt(row.get::<_, String>(6)?),
                    updated_at: parse_dt(row.get::<_, String>(7)?),
                },
            ))
        })?
        .filter_map(|r| r.ok())
        .map(|(_id, project)| project)
        .collect();

    Ok(projects)
}

/// Where Kronn writes this project's agent files (KT-971). An unknown project
/// reads as the default, `repo`.
pub fn agent_files_policy(
    conn: &Connection,
    project_id: &str,
) -> Result<crate::models::AgentFilesPolicy> {
    let value: Option<String> = conn
        .query_row(
            "SELECT agent_files FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .as_deref()
        .map(crate::models::AgentFilesPolicy::parse)
        .unwrap_or_default())
}

/// Returns false when the project does not exist.
pub fn set_agent_files_policy(
    conn: &Connection,
    project_id: &str,
    policy: crate::models::AgentFilesPolicy,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET agent_files = ?2 WHERE id = ?1",
        params![project_id, policy.as_str()],
    )?;
    Ok(changed > 0)
}

/// How far this project's integration validations reach (KT-1433). An unknown
/// project reads as the default, the sandbox alone.
pub fn validations_access(
    conn: &Connection,
    project_id: &str,
) -> Result<crate::models::ValidationsAccess> {
    let value: Option<String> = conn
        .query_row(
            "SELECT validations_access FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .as_deref()
        .map(crate::models::ValidationsAccess::parse)
        .unwrap_or_default())
}

/// KT-2295 — whether a trust level may open Docker to this project's
/// validations. Off by default, and for an unknown project.
pub fn validations_trust_docker(conn: &Connection, project_id: &str) -> Result<bool> {
    let value: Option<bool> = conn
        .query_row(
            "SELECT validations_trust_docker FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.unwrap_or(false))
}

/// Returns false when the project does not exist.
pub fn set_validations_trust_docker(conn: &Connection, project_id: &str, on: bool) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET validations_trust_docker = ?2 WHERE id = ?1",
        params![project_id, on],
    )?;
    Ok(changed > 0)
}

/// Returns false when the project does not exist.
pub fn set_validations_access(
    conn: &Connection,
    project_id: &str,
    access: crate::models::ValidationsAccess,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET validations_access = ?2 WHERE id = ?1",
        params![project_id, access.as_str()],
    )?;
    Ok(changed > 0)
}

/// The gitignored paths this project declares as lane seeds (KT-1438): `None`
/// when a human never declared any (the project's `kronn/project.toml` may),
/// `Some(empty)` when they were cleared. An unknown project or an unreadable
/// value reads as never declared.
pub fn lane_seeds(conn: &Connection, project_id: &str) -> Result<Option<Vec<String>>> {
    let value: Option<Option<String>> = conn
        .query_row(
            "SELECT lane_seeds_json FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok()))
}

/// Replace the project's lane seeds; an empty list is stored as such, so that
/// clearing them is not mistaken for never having declared any. Returns false
/// when the project does not exist.
pub fn set_lane_seeds(conn: &Connection, project_id: &str, seeds: &[String]) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET lane_seeds_json = ?2 WHERE id = ?1",
        params![project_id, serde_json::to_string(seeds)?],
    )?;
    Ok(changed > 0)
}

/// The secret-looking files a human has seen and accepted, by declared seed
/// (repository-relative paths). A file that is not listed here holds its seed.
pub type ConfirmedSecrets = std::collections::BTreeMap<String, Vec<String>>;

/// The secret-looking files a human confirmed inside each declared lane seed
/// (KT-1438). An unknown project or an unreadable value reads as nothing
/// confirmed, which holds every seed that has such a file.
pub fn lane_seeds_confirmed(conn: &Connection, project_id: &str) -> Result<ConfirmedSecrets> {
    let value: Option<Option<String>> = conn
        .query_row(
            "SELECT lane_seeds_confirmed_json FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

/// Replace the project's lane seeds together with the secret-looking files a
/// human confirmed inside them, in one write. Returns false when the project
/// does not exist.
pub fn set_lane_seeds_confirmed(
    conn: &Connection,
    project_id: &str,
    seeds: &[String],
    confirmed: &ConfirmedSecrets,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET lane_seeds_json = ?2, lane_seeds_confirmed_json = ?3 WHERE id = ?1",
        params![
            project_id,
            serde_json::to_string(seeds)?,
            serde_json::to_string(confirmed)?
        ],
    )?;
    Ok(changed > 0)
}

/// Whether a human granted `capability` to this discussion's runs (KT-1433).
pub fn discussion_capability_granted(
    conn: &Connection,
    discussion_id: &str,
    capability: &str,
) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM discussion_capability_grants WHERE discussion_id = ?1 AND capability = ?2",
            params![discussion_id, capability],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub fn grant_discussion_capability(
    conn: &Connection,
    discussion_id: &str,
    capability: &str,
    granted_by: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO discussion_capability_grants (discussion_id, capability, granted_by, granted_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (discussion_id, capability) DO NOTHING",
        params![discussion_id, capability, granted_by, chrono::Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// The project's AI doc folder override (KT-263); `None` for an unknown
/// project or no override.
pub fn project_docs_dir(conn: &Connection, project_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT docs_dir FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Returns false when the project does not exist.
pub fn set_project_docs_dir(
    conn: &Connection,
    project_id: &str,
    docs_dir: Option<&str>,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE projects SET docs_dir = ?2, updated_at = ?3 WHERE id = ?1",
        params![project_id, docs_dir, Utc::now().to_rfc3339()],
    )?;
    Ok(changed > 0)
}

/// `(project path, docs_dir)` for every project with an override.
pub fn list_docs_dir_overrides(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt =
        conn.prepare("SELECT path, docs_dir FROM projects WHERE docs_dir IS NOT NULL")?;
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get_project(conn: &Connection, id: &str) -> Result<Option<Project>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, path, repo_url, token_override_json, ai_config_json,
                created_at, updated_at, default_skill_ids_json, default_profile_id,
                briefing_notes, linked_repos_json,
                mcp_sync_status, mcp_sync_detail, mcp_synced_at, workspace_json, pinned
         FROM projects WHERE id = ?1",
    )?;

    let project = stmt
        .query_row(params![id], |row| {
            let token_override_str: Option<String> = row.get(4)?;
            let ai_config_str: String = row.get(5)?;
            let skill_ids_str: String = row.get(8)?;
            let linked_repos_str: String = row.get(11).unwrap_or_else(|_| "[]".into());
            let sync_status: Option<String> = row.get(12)?;
            let sync_detail: Option<String> = row.get(13)?;
            let sync_at: Option<String> = row.get(14)?;
            let workspace_str: Option<String> = row.get(15).unwrap_or(None);

            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                path: row.get(2)?,
                repo_url: row.get(3)?,
                token_override: token_override_str.and_then(|s| serde_json::from_str(&s).ok()),
                ai_config: serde_json::from_str(&ai_config_str).unwrap_or(AiConfigStatus {
                    detected: false,
                    configs: vec![],
                }),
                audit_status: AiAuditStatus::default(),
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: parse_mcp_sync_report(sync_status, sync_detail, sync_at),
                default_skill_ids: serde_json::from_str(&skill_ids_str).unwrap_or_default(),
                default_profile_id: row.get(9)?,
                briefing_notes: row.get(10)?,
                linked_repos: serde_json::from_str(&linked_repos_str).unwrap_or_default(),
                workspace: workspace_str
                    .as_deref()
                    .and_then(|value| serde_json::from_str(value).ok()),
                pinned: row.get::<_, i64>(16)? != 0,
                created_at: parse_dt(row.get::<_, String>(6)?),
                updated_at: parse_dt(row.get::<_, String>(7)?),
            })
        })
        .ok();

    Ok(project)
}

fn parse_mcp_sync_report(
    status: Option<String>,
    detail: Option<String>,
    synced_at: Option<String>,
) -> Option<ProjectMcpSyncReport> {
    let status = match status?.as_str() {
        "written" => ProjectMcpSyncStatus::Written,
        "unchanged" => ProjectMcpSyncStatus::Unchanged,
        "read_only" => ProjectMcpSyncStatus::ReadOnly,
        "missing_secrets" => ProjectMcpSyncStatus::MissingSecrets,
        "missing_bridge" => ProjectMcpSyncStatus::MissingBridge,
        "name_clash" => ProjectMcpSyncStatus::NameClash,
        "failed" => ProjectMcpSyncStatus::Failed,
        _ => return None,
    };
    Some(ProjectMcpSyncReport {
        status,
        detail,
        synced_at: parse_dt(synced_at?),
    })
}

pub fn save_mcp_sync_report(
    conn: &Connection,
    project_id: &str,
    status: &str,
    detail: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE projects
            SET mcp_sync_status = ?2, mcp_sync_detail = ?3, mcp_synced_at = ?4
          WHERE id = ?1",
        params![project_id, status, detail, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// Batch-load project names by IDs in one query (avoids N+1).
pub fn get_project_names(conn: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT id, name FROM projects")?;
    let mut map = std::collections::HashMap::new();
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows.filter_map(|r| r.ok()) {
        map.insert(row.0, row.1);
    }
    Ok(map)
}

pub fn insert_project(conn: &Connection, project: &Project) -> Result<()> {
    conn.execute(
        "INSERT INTO projects (id, name, path, repo_url, token_override_json, ai_config_json, created_at, updated_at, default_skill_ids_json, briefing_notes, linked_repos_json, workspace_json, pinned)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            project.id,
            project.name,
            project.path,
            project.repo_url,
            project.token_override.as_ref().map(serde_json::to_string).transpose()?,
            serde_json::to_string(&project.ai_config)?,
            project.created_at.to_rfc3339(),
            project.updated_at.to_rfc3339(),
            serde_json::to_string(&project.default_skill_ids)?,
            project.briefing_notes,
            serde_json::to_string(&project.linked_repos)?,
            project
                .workspace
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            project.pinned,
        ],
    )?;
    Ok(())
}

/// the project's own recipe for making a worktree usable. `None`
/// clears it, which puts the project back to the default behaviour.
pub fn update_project_workspace(
    conn: &Connection,
    id: &str,
    workspace: Option<&crate::models::ProjectWorkspace>,
) -> Result<()> {
    conn.execute(
        "UPDATE projects SET workspace_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            workspace.map(serde_json::to_string).transpose()?,
            chrono::Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(())
}

/// Which git hooks Kronn runs for its own commits and merges for a worker of
/// `project_id` (KT-1745). A project that is unknown, unreadable or never set
/// gets the safe default: none.
pub fn worker_commit_hooks(
    conn: &Connection,
    project_id: Option<&str>,
) -> crate::models::WorkerCommitHooks {
    let Some(project_id) = project_id else {
        return crate::models::WorkerCommitHooks::default();
    };
    match get_project(conn, project_id) {
        Ok(Some(project)) => project
            .workspace
            .map(|workspace| workspace.worker_commit_hooks)
            .unwrap_or_default(),
        _ => crate::models::WorkerCommitHooks::default(),
    }
}

pub fn update_project_briefing_notes(
    conn: &Connection,
    id: &str,
    notes: Option<&str>,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE projects SET briefing_notes = ?1, updated_at = ?2 WHERE id = ?3",
        params![notes, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

/// Folders omitted by the read-only source browser and full-text search.
pub fn get_source_exclusions(conn: &Connection, project_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT path FROM project_source_exclusions
         WHERE project_id = ?1 ORDER BY path COLLATE NOCASE",
    )?;
    let paths = stmt
        .query_map([project_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(paths)
}

/// Atomically replace one project's source-browser folder exclusions.
pub fn replace_source_exclusions(
    conn: &Connection,
    project_id: &str,
    paths: &[String],
) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |row| row.get::<_, bool>(0),
    )?;
    if !exists {
        return Ok(false);
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM project_source_exclusions WHERE project_id = ?1",
        [project_id],
    )?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO project_source_exclusions (project_id, path)
             VALUES (?1, ?2)",
        )?;
        for path in paths {
            stmt.execute(params![project_id, path])?;
        }
    }
    tx.commit()?;
    Ok(true)
}

/// Load the durable dependency-monitoring state for one project.
///
/// A project without a row uses the safe default: an opportunistic weekly
/// check when its overview is opened. `interval_days = None` is reserved for
/// an explicit manual-only choice.
pub fn get_dependency_monitoring(
    conn: &Connection,
    project_id: &str,
) -> Result<DependencyMonitoringRecord> {
    let row = conn
        .query_row(
            "SELECT interval_days, manifest_fingerprint, summary_json
             FROM project_dependency_monitoring
             WHERE project_id = ?1",
            [project_id],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;

    let Some((interval_days, manifest_fingerprint, summary_json)) = row else {
        return Ok(DependencyMonitoringRecord {
            interval_days: Some(DEFAULT_DEPENDENCY_MONITORING_INTERVAL_DAYS),
            manifest_fingerprint: None,
            summary: None,
        });
    };

    Ok(DependencyMonitoringRecord {
        interval_days: interval_days.and_then(|days| u16::try_from(days).ok()),
        manifest_fingerprint: manifest_fingerprint.and_then(|value| value.parse().ok()),
        summary: summary_json.and_then(|value| serde_json::from_str(&value).ok()),
    })
}

/// Persist the result of a read-only dependency scan without altering the
/// configured cadence.
pub fn save_dependency_scan(
    conn: &Connection,
    project_id: &str,
    manifest_fingerprint: u64,
    summary: &DependencyUpdateSummary,
) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |row| row.get::<_, bool>(0),
    )?;
    if !exists {
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO project_dependency_monitoring
             (project_id, interval_days, manifest_fingerprint, summary_json, checked_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT(project_id) DO UPDATE SET
             manifest_fingerprint = excluded.manifest_fingerprint,
             summary_json = excluded.summary_json,
             checked_at = excluded.checked_at,
             updated_at = excluded.updated_at",
        params![
            project_id,
            i64::from(DEFAULT_DEPENDENCY_MONITORING_INTERVAL_DAYS),
            manifest_fingerprint.to_string(),
            serde_json::to_string(summary)?,
            summary.checked_at.to_rfc3339(),
        ],
    )?;
    Ok(true)
}

/// Configure periodic dependency checks. `None` means manual checks only.
pub fn set_dependency_monitoring_interval(
    conn: &Connection,
    project_id: &str,
    interval_days: Option<u16>,
) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |row| row.get::<_, bool>(0),
    )?;
    if !exists {
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO project_dependency_monitoring
             (project_id, interval_days, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(project_id) DO UPDATE SET
             interval_days = excluded.interval_days,
             updated_at = excluded.updated_at",
        params![
            project_id,
            interval_days.map(i64::from),
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(true)
}

/// 0.8.3 — Replace the linked_repos list for a project.
pub fn update_project_linked_repos(
    conn: &Connection,
    id: &str,
    linked_repos: &[LinkedRepo],
) -> Result<bool> {
    let json = serde_json::to_string(linked_repos)?;
    let affected = conn.execute(
        "UPDATE projects SET linked_repos_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![json, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

pub fn get_project_briefing_notes(conn: &Connection, id: &str) -> Result<Option<String>> {
    let notes = conn
        .query_row(
            "SELECT briefing_notes FROM projects WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    Ok(notes)
}

pub fn delete_project(conn: &Connection, id: &str) -> Result<bool> {
    // Before the cascade drops the links (KT-2333).
    crate::db::mcps::stop_host_sync_of_last_project(conn, id, None)?;
    let affected = conn.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

#[allow(dead_code)]
pub(crate) fn update_project_timestamps(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE projects SET updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

pub fn update_project_ai_config(
    conn: &Connection,
    id: &str,
    ai_config: &AiConfigStatus,
) -> Result<()> {
    conn.execute(
        "UPDATE projects SET ai_config_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            serde_json::to_string(ai_config)?,
            Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(())
}

pub fn update_project_default_skills(
    conn: &Connection,
    id: &str,
    skill_ids: &[String],
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE projects SET default_skill_ids_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            serde_json::to_string(skill_ids)?,
            Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(affected > 0)
}

/// KT-1896 — pin or unpin as favourite. Not an edit of the project: its
/// `updated_at` stays, like a quick item's pin.
pub fn set_project_pinned(conn: &Connection, id: &str, pinned: bool) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE projects SET pinned = ?1 WHERE id = ?2",
        params![pinned, id],
    )?;
    Ok(affected > 0)
}

pub fn update_project_path(conn: &Connection, id: &str, new_path: &str) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE projects SET path = ?1, updated_at = ?2 WHERE id = ?3",
        params![new_path, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

pub fn update_project_default_profile(
    conn: &Connection,
    id: &str,
    profile_id: Option<&str>,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE projects SET default_profile_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![profile_id, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

pub fn delete_project_discussions(conn: &Connection, project_id: &str) -> Result<()> {
    // KT-1492: their trust settings are gone (trigger); what those levels
    // approved is taken back in the same transaction.
    crate::core::uplink::delete_and_withdraw(conn, "Kronn (project rooms deleted)", |conn| {
        conn.execute(
            "DELETE FROM discussions WHERE project_id = ?1",
            params![project_id],
        )?;
        Ok(())
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod dependency_monitoring_tests {
    use super::*;
    use crate::db::migrations;
    use chrono::TimeZone;

    fn database_with_project() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory database");
        migrations::run(&conn).expect("migrations");
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('project-1', 'Project', '/tmp/project-1', ?1, ?1)",
            [Utc::now().to_rfc3339()],
        )
        .expect("project");
        conn
    }

    #[test]
    fn dependency_monitoring_defaults_to_weekly_and_persists_manual_choice() {
        let conn = database_with_project();
        let initial = get_dependency_monitoring(&conn, "project-1").expect("initial state");
        assert_eq!(
            initial.interval_days,
            Some(DEFAULT_DEPENDENCY_MONITORING_INTERVAL_DAYS)
        );
        assert!(initial.summary.is_none());

        assert!(
            set_dependency_monitoring_interval(&conn, "project-1", None).expect("set manual-only")
        );
        let manual = get_dependency_monitoring(&conn, "project-1").expect("manual state");
        assert_eq!(manual.interval_days, None);
    }

    #[test]
    fn saving_scan_preserves_cadence_and_round_trips_result() {
        let conn = database_with_project();
        set_dependency_monitoring_interval(&conn, "project-1", Some(14)).expect("set cadence");
        let checked_at = Utc
            .with_ymd_and_hms(2026, 7, 30, 10, 15, 0)
            .single()
            .expect("timestamp");
        let summary = DependencyUpdateSummary {
            managers: Vec::new(),
            total_outdated: 0,
            total_major: 0,
            checked_at,
            cached: false,
            monitoring_interval_days: Some(14),
            next_check_at: Some(checked_at + chrono::Duration::days(14)),
        };

        assert!(save_dependency_scan(&conn, "project-1", u64::MAX, &summary).expect("save scan"));
        let stored = get_dependency_monitoring(&conn, "project-1").expect("stored scan");
        assert_eq!(stored.interval_days, Some(14));
        assert_eq!(stored.manifest_fingerprint, Some(u64::MAX));
        let stored_summary = stored.summary.expect("summary");
        assert_eq!(stored_summary.checked_at, checked_at);
        assert_eq!(stored_summary.total_outdated, 0);
    }

    #[test]
    fn dependency_monitoring_rejects_unknown_project() {
        let conn = database_with_project();
        assert!(
            !set_dependency_monitoring_interval(&conn, "missing", Some(7))
                .expect("unknown project")
        );
        let summary = DependencyUpdateSummary {
            managers: Vec::new(),
            total_outdated: 0,
            total_major: 0,
            checked_at: Utc::now(),
            cached: false,
            monitoring_interval_days: Some(7),
            next_check_at: None,
        };
        assert!(!save_dependency_scan(&conn, "missing", 1, &summary).expect("unknown project"));
    }
}
