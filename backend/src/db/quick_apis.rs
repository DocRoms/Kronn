//! DB layer for `QuickApi` — reusable API call templates (0.6.0).
//!
//! Mirror of `quick_prompts.rs` but the moteur is HTTP, not LLM. Field
//! names follow `WorkflowStep` ApiCall fields verbatim so the editor
//! (frontend) can reuse `ApiCallStepCard` without remapping.
use anyhow::Result;
use rusqlite::{params, Connection};
use std::collections::HashMap;

use super::parse_dt;
use crate::models::{normalize_quick_api_body, ExtractSpec, PaginationSpec, QuickApi};

/// Decode an optional JSON string column into a typed value. Empty strings
/// and SQL NULLs both resolve to `None` so the model surfaces a clean
/// `Option::None` to API consumers.
fn parse_json_opt<T: serde::de::DeserializeOwned>(s: Option<String>) -> Option<T> {
    s.filter(|v| !v.is_empty())
        .and_then(|v| serde_json::from_str(&v).ok())
}

fn row_to_quick_api(row: &rusqlite::Row) -> QuickApi {
    QuickApi {
        id: row.get(0).unwrap_or_default(),
        name: row.get(1).unwrap_or_default(),
        description: row.get(2).unwrap_or_default(),
        icon: row.get(3).unwrap_or_else(|_| "🔌".to_string()),
        project_id: row.get(4).ok(),
        api_plugin_slug: row.get(5).unwrap_or_default(),
        api_config_id: row.get(6).unwrap_or_default(),
        api_endpoint_path: row.get(7).unwrap_or_default(),
        api_method: row
            .get::<_, Option<String>>(8)
            .unwrap_or(None)
            .filter(|s| !s.is_empty()),
        api_query: parse_json_opt::<HashMap<String, String>>(row.get(9).unwrap_or(None)),
        api_path_params: parse_json_opt::<HashMap<String, String>>(row.get(10).unwrap_or(None)),
        api_headers: parse_json_opt::<HashMap<String, String>>(row.get(11).unwrap_or(None)),
        // api_body stored as TEXT but typed Value — same trick as Workflow.
        api_body: normalize_quick_api_body(parse_json_opt::<serde_json::Value>(
            row.get(12).unwrap_or(None),
        )),
        api_extract: parse_json_opt::<ExtractSpec>(row.get(13).unwrap_or(None)),
        api_pagination: parse_json_opt::<PaginationSpec>(row.get(14).unwrap_or(None)),
        // rusqlite 0.39 dropped u64; SQLite stores as i64, cast back at the boundary.
        api_timeout_ms: row
            .get::<_, Option<i64>>(15)
            .unwrap_or(None)
            .map(|n| n as u64),
        api_max_retries: row.get::<_, Option<u8>>(16).unwrap_or(None),
        variables: parse_json_opt(row.get(17).unwrap_or(None)).unwrap_or_default(),
        created_at: parse_dt(row.get::<_, String>(18).unwrap_or_default()),
        updated_at: parse_dt(row.get::<_, String>(19).unwrap_or_default()),
        // 0.8.5 — columns 20/21 added by migration 056. Pre-056 rows get
        // backfilled to '[]' by the ALTER; the unwrap_or here is defensive.
        profile_ids: parse_json_opt::<Vec<String>>(row.get::<_, String>(20).ok())
            .unwrap_or_default(),
        directive_ids: parse_json_opt::<Vec<String>>(row.get::<_, String>(21).ok())
            .unwrap_or_default(),
        pinned: row.get::<_, i32>(22).unwrap_or(0) != 0,
    }
}

const COLUMNS: &str = "id, name, description, icon, project_id, \
     api_plugin_slug, api_config_id, api_endpoint_path, api_method, \
     api_query_json, api_path_params_json, api_headers_json, api_body, \
     api_extract_json, api_pagination_json, api_timeout_ms, api_max_retries, \
     variables_json, created_at, updated_at, \
     profile_ids_json, directive_ids_json, pinned";

pub fn list_quick_apis(conn: &Connection) -> Result<Vec<QuickApi>> {
    let sql = format!("SELECT {COLUMNS} FROM quick_apis ORDER BY updated_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let items = stmt
        .query_map([], |row| Ok(row_to_quick_api(row)))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(items)
}

/// `list_quick_apis` for one project, in the same order: the rows of the other
/// projects are neither read nor parsed.
pub fn list_quick_apis_for_project(conn: &Connection, project_id: &str) -> Result<Vec<QuickApi>> {
    let sql =
        format!("SELECT {COLUMNS} FROM quick_apis WHERE project_id = ?1 ORDER BY updated_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let items = stmt
        .query_map(params![project_id], |row| Ok(row_to_quick_api(row)))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(items)
}

pub fn get_quick_api(conn: &Connection, id: &str) -> Result<Option<QuickApi>> {
    let sql = format!("SELECT {COLUMNS} FROM quick_apis WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let item = stmt
        .query_row(params![id], |row| Ok(row_to_quick_api(row)))
        .ok();
    Ok(item)
}

pub fn insert_quick_api(conn: &Connection, qa: &QuickApi) -> Result<()> {
    let api_query_json = qa
        .api_query
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_path_params_json = qa
        .api_path_params
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_headers_json = qa
        .api_headers
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_extract_json = qa
        .api_extract
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_pagination_json = qa
        .api_pagination
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let variables_json = serde_json::to_string(&qa.variables).unwrap_or_else(|_| "[]".into());

    let profile_ids_json = serde_json::to_string(&qa.profile_ids).unwrap_or_else(|_| "[]".into());
    let directive_ids_json =
        serde_json::to_string(&qa.directive_ids).unwrap_or_else(|_| "[]".into());

    conn.execute(
        "INSERT INTO quick_apis (
            id, name, description, icon, project_id,
            api_plugin_slug, api_config_id, api_endpoint_path, api_method,
            api_query_json, api_path_params_json, api_headers_json, api_body,
            api_extract_json, api_pagination_json, api_timeout_ms, api_max_retries,
            variables_json, created_at, updated_at,
            profile_ids_json, directive_ids_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
        params![
            qa.id,
            qa.name,
            qa.description,
            qa.icon,
            qa.project_id,
            qa.api_plugin_slug,
            qa.api_config_id,
            qa.api_endpoint_path,
            qa.api_method,
            api_query_json,
            api_path_params_json,
            api_headers_json,
            qa.api_body.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            api_extract_json,
            api_pagination_json,
            qa.api_timeout_ms.map(|n| n as i64),
            qa.api_max_retries,
            variables_json,
            qa.created_at.to_rfc3339(),
            qa.updated_at.to_rfc3339(),
            profile_ids_json,
            directive_ids_json,
        ],
    )?;
    Ok(())
}

pub fn update_quick_api(conn: &Connection, qa: &QuickApi) -> Result<()> {
    let api_query_json = qa
        .api_query
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_path_params_json = qa
        .api_path_params
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_headers_json = qa
        .api_headers
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_extract_json = qa
        .api_extract
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let api_pagination_json = qa
        .api_pagination
        .as_ref()
        .map(|v| serde_json::to_string(v).unwrap_or_default());
    let variables_json = serde_json::to_string(&qa.variables).unwrap_or_else(|_| "[]".into());

    let profile_ids_json = serde_json::to_string(&qa.profile_ids).unwrap_or_else(|_| "[]".into());
    let directive_ids_json =
        serde_json::to_string(&qa.directive_ids).unwrap_or_else(|_| "[]".into());

    conn.execute(
        "UPDATE quick_apis SET
            name = ?2, description = ?3, icon = ?4, project_id = ?5,
            api_plugin_slug = ?6, api_config_id = ?7, api_endpoint_path = ?8, api_method = ?9,
            api_query_json = ?10, api_path_params_json = ?11, api_headers_json = ?12, api_body = ?13,
            api_extract_json = ?14, api_pagination_json = ?15, api_timeout_ms = ?16, api_max_retries = ?17,
            variables_json = ?18, updated_at = ?19,
            profile_ids_json = ?20, directive_ids_json = ?21
         WHERE id = ?1",
        params![
            qa.id,
            qa.name,
            qa.description,
            qa.icon,
            qa.project_id,
            qa.api_plugin_slug,
            qa.api_config_id,
            qa.api_endpoint_path,
            qa.api_method,
            api_query_json,
            api_path_params_json,
            api_headers_json,
            qa.api_body.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            api_extract_json,
            api_pagination_json,
            qa.api_timeout_ms.map(|n| n as i64),
            qa.api_max_retries,
            variables_json,
            qa.updated_at.to_rfc3339(),
            profile_ids_json,
            directive_ids_json,
        ],
    )?;
    Ok(())
}

pub fn update_quick_api_pinned(conn: &Connection, id: &str, pinned: bool) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE quick_apis SET pinned = ?2 WHERE id = ?1",
        params![id, pinned as i32],
    )? > 0)
}

pub fn delete_quick_api(conn: &Connection, id: &str) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let references = workflow_step_references(&tx, id)?;
    if !references.is_empty() {
        return Err(QuickApiInUse(format!(
            "Cannot delete Quick API {id}: referenced by {}. Remove or replace these references first.",
            references.join("; ")
        ))
        .into());
    }
    tx.execute("DELETE FROM quick_apis WHERE id = ?1", params![id])?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct QuickApiInUse(String);

/// Include direct calls, collection sources and failure handlers. EXISTS
/// counts a step once even when several of its source aliases use this API.
fn workflow_step_references(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "WITH steps AS (
            SELECT w.id, w.name, s.key AS step_index, s.value AS step, 0 AS rollback
              FROM workflows w, json_each(w.steps_json) s
            UNION ALL
            SELECT w.id, w.name, s.key AS step_index, s.value AS step, 1 AS rollback
              FROM workflows w, json_each(w.on_failure) s
         )
         SELECT id, name,
                COALESCE(NULLIF(json_extract(step, '$.name'), ''), 'step ' || (step_index + 1)),
                rollback
           FROM steps
          WHERE json_extract(step, '$.quick_api_id') = ?1
             OR EXISTS (
                 SELECT 1 FROM json_each(step, '$.collect_api_data.sources') source
                  WHERE json_extract(source.value, '$.quick_api_id') = ?1
             )
          ORDER BY name, id, rollback, step_index",
    )?;
    let rows = stmt.query_map(params![id], |row| {
        let workflow_id: String = row.get(0)?;
        let workflow_name: String = row.get(1)?;
        let step_name: String = row.get(2)?;
        let rollback: bool = row.get(3)?;
        Ok(format!(
            "workflow {workflow_name:?} ({workflow_id}), {}step {step_name:?}",
            if rollback { "on_failure " } else { "" }
        ))
    })?;
    let mut references = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    // A Watch trigger polling this API depends on it like a step does.
    let mut stmt = conn.prepare(
        "SELECT id, name FROM workflows
          WHERE json_extract(trigger_json, '$.type') = 'Watch'
            AND json_extract(trigger_json, '$.quick_api_id') = ?1
          ORDER BY name, id",
    )?;
    let triggers = stmt.query_map(params![id], |row| {
        let workflow_id: String = row.get(0)?;
        let workflow_name: String = row.get(1)?;
        Ok(format!(
            "workflow {workflow_name:?} ({workflow_id}), Watch trigger"
        ))
    })?;
    references.extend(triggers.collect::<rusqlite::Result<Vec<_>>>()?);
    Ok(references)
}

/// Inserts `item`; when an `agent` (or "import") created it, also disables
/// and records, in the same transaction, every enabled workflow that names
/// its id or a `ref:` with its slug (it may shadow a shared reference).
pub fn insert_quick_api_invalidating(
    conn: &Connection,
    item: &QuickApi,
    agent: Option<&str>,
) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let disabled = insert_quick_api_invalidating_in(&tx, item, agent)?;
    tx.commit()?;
    Ok(disabled)
}

/// Writes the imported `item` with the README its export `content` carries, or neither.
pub fn import_quick_api(conn: &Connection, item: &QuickApi, content: &str) -> Result<()> {
    insert_quick_api_invalidating_in(conn, item, Some("import"))?;
    super::export_readmes::keep(conn, "quick_api", &item.id, content)?;
    super::resource_identities::record_copy_of(
        conn,
        item.project_id.as_deref(),
        super::resource_identities::CopyKind::QuickApi,
        content,
        "quick_api",
        &item.id,
    )?;
    Ok(())
}

fn insert_quick_api_invalidating_in(
    tx: &Connection,
    item: &QuickApi,
    agent: Option<&str>,
) -> Result<usize> {
    insert_quick_api(tx, item)?;
    Ok(match agent {
        Some(agent) => crate::core::resource_refs::disable_workflows_naming(
            tx,
            "qa",
            &item.id,
            &[crate::core::repository_resources::ascii_slug(&item.name)],
            if agent == "import" {
                crate::models::AutoDisableReason::Imported
            } else {
                crate::models::AutoDisableReason::DependencyEditedByAgent
            },
            agent,
            &format!(
                "Quick API « {} » created by {agent} (shadows a shared reference)",
                item.name
            ),
        )?,
        None => 0,
    })
}

/// Saves `item`; when an `agent` made the edit, also disables and records,
/// in the same transaction, every enabled workflow that names its id or a
/// `ref:` with its old or new slug (a rename may leave one or capture one).
pub fn update_quick_api_invalidating(
    conn: &Connection,
    item: &QuickApi,
    agent: Option<&str>,
) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let old = get_quick_api(&tx, &item.id)?;
    let slugs = [
        crate::core::repository_resources::ascii_slug(
            old.as_ref().map_or("", |old| old.name.as_str()),
        ),
        crate::core::repository_resources::ascii_slug(&item.name),
    ];
    update_quick_api(&tx, item)?;
    let disabled = match agent {
        Some(agent) => {
            let disabled = crate::core::resource_refs::disable_workflows_naming(
                &tx,
                "qa",
                &item.id,
                &slugs,
                crate::models::AutoDisableReason::DependencyEditedByAgent,
                agent,
                &format!("Quick API « {} » edited by {agent}", item.name),
            )?;
            if let Some(old) = &old {
                crate::core::resource_refs::remember_dependency_before(
                    &tx, "qa", &item.id, &slugs, None, old, agent,
                )?;
            }
            disabled
        }
        None => 0,
    };
    tx.commit()?;
    Ok(disabled)
}

/// Number of workflow steps blocking deletion of this API.
pub fn count_workflow_step_usage(conn: &Connection, id: &str) -> Result<u32> {
    Ok(workflow_step_references(conn, id)?.len().try_into()?)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::PromptVariable;
    use chrono::Utc;

    fn open_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn
    }

    fn mk_quick_api() -> QuickApi {
        QuickApi {
            id: "qa-1".into(),
            pinned: false,
            name: "Create Jira ticket".into(),
            description: "Reusable POST /issue".into(),
            icon: "🔌".into(),
            project_id: None,
            api_plugin_slug: "atlassian".into(),
            api_config_id: "cfg-1".into(),
            api_endpoint_path: "/rest/api/3/issue".into(),
            api_method: Some("POST".into()),
            api_query: None,
            api_path_params: None,
            api_headers: None,
            api_body: Some(serde_json::json!({"fields":{"summary":"{{title}}"}})),
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: None,
            api_max_retries: None,
            variables: vec![PromptVariable {
                name: "title".into(),
                label: "Ticket title".into(),
                placeholder: String::new(),
                description: None,
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            }],
            profile_ids: vec![],
            directive_ids: vec![],
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn insert_then_get_roundtrip() {
        let conn = open_test_db();
        let qa = mk_quick_api();
        insert_quick_api(&conn, &qa).unwrap();
        let fetched = get_quick_api(&conn, &qa.id).unwrap().unwrap();
        assert_eq!(fetched.id, qa.id);
        assert_eq!(fetched.name, qa.name);
        assert_eq!(fetched.api_endpoint_path, qa.api_endpoint_path);
        assert_eq!(fetched.api_method.as_deref(), Some("POST"));
        assert_eq!(fetched.variables.len(), 1);
        assert_eq!(fetched.variables[0].name, "title");
    }

    #[test]
    fn list_returns_empty_for_fresh_db() {
        let conn = open_test_db();
        assert!(list_quick_apis(&conn).unwrap().is_empty());
    }

    #[test]
    fn update_changes_fields_and_bumps_updated_at() {
        let conn = open_test_db();
        let mut qa = mk_quick_api();
        insert_quick_api(&conn, &qa).unwrap();
        qa.name = "Updated name".into();
        qa.api_body = Some(serde_json::json!({}));
        qa.updated_at = Utc::now();
        update_quick_api(&conn, &qa).unwrap();
        let fetched = get_quick_api(&conn, &qa.id).unwrap().unwrap();
        assert_eq!(fetched.name, "Updated name");
        assert_eq!(fetched.api_body, Some(serde_json::json!({})));
    }

    #[test]
    fn legacy_stringified_object_body_is_loaded_as_typed_json() {
        let conn = open_test_db();
        let mut qa = mk_quick_api();
        qa.api_body = Some(serde_json::Value::String(
            r#"{"events":[{"name":"page_view"}]}"#.into(),
        ));
        insert_quick_api(&conn, &qa).unwrap();

        let fetched = get_quick_api(&conn, &qa.id).unwrap().unwrap();
        assert_eq!(
            fetched.api_body,
            Some(serde_json::json!({"events": [{"name": "page_view"}]}))
        );
    }

    #[test]
    fn delete_removes_the_row() {
        let conn = open_test_db();
        let qa = mk_quick_api();
        insert_quick_api(&conn, &qa).unwrap();
        delete_quick_api(&conn, &qa.id).unwrap();
        assert!(get_quick_api(&conn, &qa.id).unwrap().is_none());
    }

    #[test]
    fn deletion_names_all_referencing_steps_and_keeps_the_api_until_detached() {
        let conn = open_test_db();
        let qa = mk_quick_api();
        insert_quick_api(&conn, &qa).unwrap();
        let steps = serde_json::json!([
            {"name":"Fetch météo", "quick_api_id":"qa-1"},
            {"name":"Batch", "quick_api_id":"qa-1"},
            {"name":"Collect", "collect_api_data":{"sources":[
                {"alias":"morning", "quick_api_id":"qa-1"},
                {"alias":"evening", "quick_api_id":"qa-1"},
                {"alias":"exec", "quick_exec_id":"qa-1"}
            ]}},
            {"name":"Prompt", "quick_prompt_id":"qa-1"}
        ]);
        let rollback = serde_json::json!([
            {"name":"Cleanup", "quick_api_id":"qa-1"},
            {"name":"Collect failure", "collect_api_data":{"sources":[
                {"alias":"failure", "quick_api_id":"qa-1"}
            ]}}
        ]);
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, on_failure, created_at, updated_at)
             VALUES ('wf-weather', 'Météo ☀', '{}', ?1, ?2, '2026-01-01', '2026-01-01')",
            params![steps.to_string(), rollback.to_string()],
        ).unwrap();

        assert_eq!(count_workflow_step_usage(&conn, &qa.id).unwrap(), 5);
        let error = delete_quick_api(&conn, &qa.id).unwrap_err();
        assert!(error.is::<QuickApiInUse>());
        let message = error.to_string();
        for name in [
            "qa-1",
            "Météo ☀",
            "wf-weather",
            "Fetch météo",
            "Batch",
            "Collect",
            "Cleanup",
            "Collect failure",
            "on_failure",
        ] {
            assert!(message.contains(name), "missing {name}: {message}");
        }
        assert!(!message.contains("Prompt"));
        assert!(get_quick_api(&conn, &qa.id).unwrap().is_some());

        // Clearing main steps alone must not bypass a failure-handler reference.
        conn.execute("UPDATE workflows SET steps_json = '[]'", [])
            .unwrap();
        assert!(delete_quick_api(&conn, &qa.id)
            .unwrap_err()
            .is::<QuickApiInUse>());
        conn.execute("UPDATE workflows SET on_failure = NULL", [])
            .unwrap();
        assert_eq!(count_workflow_step_usage(&conn, &qa.id).unwrap(), 0);
        delete_quick_api(&conn, &qa.id).unwrap();
        assert!(get_quick_api(&conn, &qa.id).unwrap().is_none());
    }

    #[test]
    fn project_id_set_null_on_project_delete_via_fk_cascade() {
        // Migration declares ON DELETE SET NULL on project_id. We
        // simulate by inserting a project + a quick_api referencing it,
        // then deleting the project. project_id should become NULL.
        let conn = open_test_db();
        // Enable foreign key enforcement (off by default in rusqlite).
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'Test', '/tmp/qa-test-fk', '2026-01-01', '2026-01-01')",
            [],
        )
        .unwrap();
        let mut qa = mk_quick_api();
        qa.project_id = Some("p1".into());
        insert_quick_api(&conn, &qa).unwrap();
        conn.execute("DELETE FROM projects WHERE id = 'p1'", [])
            .unwrap();
        let fetched = get_quick_api(&conn, &qa.id).unwrap().unwrap();
        assert!(
            fetched.project_id.is_none(),
            "project_id should be NULL after parent deletion"
        );
    }

    #[test]
    fn usage_counts_the_steps_that_call_the_api_and_nothing_else() {
        let conn = open_test_db();
        let insert = |id: &str, steps_json: &str| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, ?1, '{}', ?2, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                params![id, steps_json],
            )
            .unwrap();
        };
        insert(
            "wf-a",
            r#"[{"quick_api_id":"qa-1"},{"quick_api_id":"qa-2"},{"quick_prompt_id":"qa-1"}]"#,
        );
        insert("wf-b", r#"[{"quick_api_id":"qa-1"}]"#);

        // The `quick_prompt_id` holding the same string names a prompt, not this API.
        assert_eq!(count_workflow_step_usage(&conn, "qa-1").unwrap(), 2);
        assert_eq!(count_workflow_step_usage(&conn, "qa-2").unwrap(), 1);
        assert_eq!(count_workflow_step_usage(&conn, "qa-none").unwrap(), 0);
    }
}
