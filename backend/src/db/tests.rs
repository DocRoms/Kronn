use crate::db::migrations;
use crate::models::*;
use chrono::{TimeZone, Utc};
use rusqlite::Connection;

/// A valid instance key: config hashes are keyed by its bytes.
const HASH_KEY: &str = "0101010101010101010101010101010101010101010101010101010101010101";

/// Create an in-memory database with all migrations applied
fn test_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrations::run(&conn).unwrap();
    conn
}

#[test]
fn parse_dt_accepts_rfc3339_and_sqlite_utc_without_drift() {
    let expected = Utc.with_ymd_and_hms(2026, 7, 7, 19, 11, 11).unwrap();
    assert_eq!(super::parse_dt("2026-07-07T19:11:11Z".into()), expected,);
    assert_eq!(super::parse_dt("2026-07-07 19:11:11".into()), expected,);
}

// ─── ADR-001 O2 (stab-2) — read-connection guards ───────────────────────

// Both WAL-reader tests assume the companion actually opened — on a
// filesystem where WAL is not effective, Database silently falls back to
// the write connection and their assertions no longer describe reality.
fn read_companion_available(db: &crate::db::Database) -> bool {
    if db.read_conn.is_none() {
        eprintln!("skipping: WAL not effective here, no read companion");
        return false;
    }
    true
}

#[tokio::test]
async fn read_conn_sees_committed_writes_and_refuses_its_own() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db = crate::db::Database::open_path(&tmp.path().join("o2.db")).unwrap();
    if !read_companion_available(&db) {
        return;
    }

    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-o2', 'O2', '/tmp/o2', datetime('now'), datetime('now'))",
            [],
        )
        .map_err(Into::into)
    })
    .await
    .unwrap();

    // Visibility: the WAL reader sees the committed write.
    let name: String = db
        .with_read_conn(|conn| {
            conn.query_row("SELECT name FROM projects WHERE id = 'p-o2'", [], |r| {
                r.get(0)
            })
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(name, "O2");

    // query_only guard: a stray write through the read path is an
    // immediate SQLite error, not a silent drift.
    let err = db
        .with_read_conn(|conn| {
            conn.execute("DELETE FROM projects WHERE id = 'p-o2'", [])
                .map_err(Into::into)
                .map(|_| ())
        })
        .await
        .expect_err("writes must be refused on the read connection");
    assert!(err.to_string().to_lowercase().contains("readonly"), "{err}");

    // Codex round 4: flip `query_only` OFF and try again — the write must
    // STILL be refused because the handle itself is SQLITE_OPEN_READ_ONLY.
    // Locks the open flag: a regression back to a read-write open guarded
    // only by the pragma would pass the assertion above but fail here.
    let err = db
        .with_read_conn(|conn| {
            conn.execute_batch("PRAGMA query_only=0;")?;
            conn.execute("DELETE FROM projects WHERE id = 'p-o2'", [])
                .map_err(Into::into)
                .map(|_| ())
        })
        .await
        .expect_err("the READ_ONLY handle must refuse writes even without query_only");
    assert!(err.to_string().to_lowercase().contains("readonly"), "{err}");
}

#[tokio::test]
async fn reads_are_not_blocked_by_a_busy_writer() {
    // The O2 point: a slow closure holding the WRITE connection used to
    // freeze every read. The read connection completes while the writer
    // sleeps. Generous bounds — this asserts ORDERING, not precise timing.
    let tmp = tempfile::TempDir::new().unwrap();
    let db =
        std::sync::Arc::new(crate::db::Database::open_path(&tmp.path().join("o2b.db")).unwrap());
    if !read_companion_available(&db) {
        return;
    }

    // Copilot round 4: the reader must start behind a writer that REALLY
    // holds the mutex — a fixed sleep can't guarantee scheduling under CI
    // load. The closure signals once it's inside (lock held), and only
    // then does the read race begin.
    //
    // KT-332: the assertion is the WRITER'S state, not a stopwatch. The
    // property is "the read finished while the writer still held the lock",
    // and a wall-clock deadline is only a proxy for it — one that a loaded
    // machine breaks without anything being wrong. Comparing against the
    // writer measures the real thing and removes the flake at the same time:
    // the budget is now the writer's whole hold, not an arbitrary fraction
    // of it.
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel::<()>();
    let releasing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let releasing_w = releasing.clone();
    let db_w = db.clone();
    let writer = tokio::spawn(async move {
        db_w.with_conn(move |_conn| {
            let _ = locked_tx.send(());
            std::thread::sleep(std::time::Duration::from_millis(1500));
            // Set INSIDE the closure, before `with_conn` can release the
            // mutex: a reader that observes `false` provably finished while
            // the lock was still held.
            releasing_w.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
    });
    locked_rx
        .await
        .expect("writer must signal lock acquisition");

    let n: i64 = db
        .with_read_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .unwrap();
    let writer_still_holding = !releasing.load(std::sync::atomic::Ordering::SeqCst);

    assert_eq!(n, 0);
    assert!(
        writer_still_holding,
        "the read only completed after the writer released — reads ARE being \
         blocked by a busy writer"
    );
    writer.await.unwrap().unwrap();
}

#[tokio::test]
#[serial_test::serial] // mutates KRONN_DB_WAL
async fn wal_disabled_skips_the_reader_and_falls_back() {
    // Codex review (stab-2 blocker): in DELETE journal mode a reader's
    // shared lock can BLOCK the writer — the companion must not exist
    // there. Observable: a write through with_read_conn SUCCEEDS (it's
    // the write connection, no query_only guard).
    let prev_wal = crate::core::child_env::var("KRONN_DB_WAL").ok();
    crate::core::child_env::set_var("KRONN_DB_WAL", "0");
    let tmp = tempfile::TempDir::new().unwrap();
    let db = crate::db::Database::open_path(&tmp.path().join("nowal.db"));
    match prev_wal {
        Some(v) => crate::core::child_env::set_var("KRONN_DB_WAL", v),
        None => crate::core::child_env::remove_var("KRONN_DB_WAL"),
    }
    let db = db.unwrap();

    db.with_read_conn(|conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-nowal', 'NoWal', '/tmp/nw', datetime('now'), datetime('now'))",
            [],
        )
        .map_err(Into::into)
        .map(|_| ())
    })
    .await
    .expect("without WAL the read path IS the write connection (fallback)");
}

#[tokio::test]
async fn in_memory_db_falls_back_to_the_write_connection() {
    // A second `:memory:` handle would be a DIFFERENT database — the read
    // path must fall back so tests keep working on one shared connection.
    let db = crate::db::Database::open_in_memory().unwrap();
    let n: i64 = db
        .with_read_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(n, 0);
}

fn sample_project(id: &str, name: &str) -> Project {
    let now = Utc::now();
    Project {
        pinned: false,
        id: id.into(),
        name: name.into(),
        path: format!("/tmp/{}", name),
        repo_url: Some("https://github.com/test/repo".into()),
        token_override: None,
        ai_config: AiConfigStatus {
            detected: false,
            configs: vec![],
        },
        audit_status: AiAuditStatus::NoTemplate,
        ai_todo_count: 0,
        tech_debt_count: 0,
        needs_docs_migration: false,
        path_exists: true,
        write_access: None,
        mcp_sync_report: None,
        default_skill_ids: vec![],
        default_profile_id: None,
        briefing_notes: None,
        linked_repos: vec![],
        workspace: None,
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn project_mcp_sync_receipt_roundtrips_through_the_project_view() {
    let conn = test_db();
    let project = sample_project("p-sync", "Sync");
    super::projects::insert_project(&conn, &project).unwrap();
    super::projects::save_mcp_sync_report(
        &conn,
        &project.id,
        "missing_secrets",
        Some("GITHUB_PERSONAL_ACCESS_TOKEN"),
    )
    .unwrap();

    let loaded = super::projects::get_project(&conn, &project.id)
        .unwrap()
        .unwrap();
    let report = loaded.mcp_sync_report.expect("sync receipt");
    assert_eq!(report.status, ProjectMcpSyncStatus::MissingSecrets);
    assert_eq!(
        report.detail.as_deref(),
        Some("GITHUB_PERSONAL_ACCESS_TOKEN")
    );
}

fn sample_discussion(id: &str, project_id: Option<&str>) -> Discussion {
    let now = Utc::now();
    Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: id.into(),
        project_id: project_id.map(|s| s.into()),
        title: "Test Discussion".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        model: None,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    }
}

fn sample_message(id: &str, role: MessageRole) -> DiscussionMessage {
    DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: id.into(),
        role,
        channel: crate::models::MessageChannel::Main,
        content: format!("Message {}", id),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        target_agent: None,
        reply_to_message_id: None,
    }
}

fn insert_discussion_with_user_prompt(conn: &Connection, id: &str, prompt: &str) {
    let discussion = sample_discussion(id, None);
    crate::db::discussions::insert_discussion(conn, &discussion).unwrap();
    let mut message = sample_message(&format!("msg-{id}"), MessageRole::User);
    message.content = prompt.into();
    crate::db::discussions::insert_message(conn, id, &message).unwrap();
}

#[test]
fn ad_hoc_compare_scope_is_durable_ordered_and_reused_for_the_same_set() {
    let conn = test_db();
    insert_discussion_with_user_prompt(&conn, "compare-a", "Same prompt\r\n");
    insert_discussion_with_user_prompt(&conn, "compare-b", " Same prompt ");

    let run_id = crate::db::compare::create_ad_hoc_compare_run(
        &conn,
        &["compare-b".into(), "compare-a".into()],
    )
    .unwrap();
    let reopened = crate::db::compare::create_ad_hoc_compare_run(
        &conn,
        &["compare-a".into(), "compare-b".into()],
    )
    .unwrap();
    assert_eq!(reopened, run_id);

    let discussions = crate::db::compare::list_batch_discussions(&conn, &run_id).unwrap();
    assert_eq!(
        discussions
            .iter()
            .map(|discussion| discussion.id.as_str())
            .collect::<Vec<_>>(),
        vec!["compare-b", "compare-a"]
    );
    let details = crate::db::compare::compare_details(&conn, &run_id).unwrap();
    assert_eq!(
        details.prompt_compatibility,
        crate::models::ComparePromptCompatibility::Identical
    );
    assert_eq!(
        details.improvement_availability,
        crate::models::CompareImprovementAvailability::NoSharedQuickPrompt
    );

    crate::db::compare::set_manual_score(&conn, &run_id, "compare-a", Some(4)).unwrap();
    let details = crate::db::compare::compare_details(&conn, &run_id).unwrap();
    assert_eq!(
        details
            .evaluations
            .iter()
            .find(|evaluation| evaluation.discussion_id == "compare-a")
            .and_then(|evaluation| evaluation.manual_score),
        Some(4)
    );
}

#[test]
fn ad_hoc_compare_marks_different_prompts_as_not_judgeable_or_improvable() {
    let conn = test_db();
    insert_discussion_with_user_prompt(&conn, "compare-prompt-a", "Question A");
    insert_discussion_with_user_prompt(&conn, "compare-prompt-b", "Question B");
    let run_id = crate::db::compare::create_ad_hoc_compare_run(
        &conn,
        &["compare-prompt-a".into(), "compare-prompt-b".into()],
    )
    .unwrap();

    let details = crate::db::compare::compare_details(&conn, &run_id).unwrap();
    assert_eq!(
        details.prompt_compatibility,
        crate::models::ComparePromptCompatibility::Different
    );
    assert_eq!(
        details.improvement_availability,
        crate::models::CompareImprovementAvailability::DifferentPrompts
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Migrations
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn migrations_idempotent() {
    let conn = test_db();
    // Running migrations again should not fail
    migrations::run(&conn).unwrap();
    migrations::run(&conn).unwrap();
}

// P0-7 of the QA roadmap — strengthen `migrations_idempotent`.
//
// The bare "run twice without panic" check from above doesn't actually
// PROVE idempotence : a migration could silently re-CREATE a table
// (no error if `IF NOT EXISTS` is used, but inserting duplicate seed
// rows would corrupt state) or add a second index on the same column.
// Pin the stronger invariant : the final schema (tables + indices +
// triggers + views) is BYTE-IDENTICAL between run 1 and run 2.
//
// This catches:
//   - a `CREATE INDEX` without `IF NOT EXISTS` that silently fails on
//     the 2nd run (would be caught by the bare test today — sqlite
//     raises) — but ALSO :
//   - a `CREATE TABLE ... IF NOT EXISTS` where the 2nd-run schema
//     diverges (e.g. column order change between branches),
//   - a migration that adds the same row twice via INSERT OR IGNORE
//     vs INSERT (count mismatch on 2nd run).
//
// Failure mode the bare test misses : deploy → migrations re-run on
// restart → silently doubled-rows or schema drift → user data corrupted
// invisibly until a downstream query breaks.
#[test]
fn migrations_idempotent_schema_stable_across_two_runs() {
    // First run.
    let conn = test_db();
    let schema_run_1 = capture_schema(&conn);
    let row_counts_run_1 = capture_seed_row_counts(&conn);

    // Re-apply migrations on the SAME connection.
    migrations::run(&conn).expect("re-run of migrations must succeed");
    let schema_run_2 = capture_schema(&conn);
    let row_counts_run_2 = capture_seed_row_counts(&conn);

    // Schema is the authoritative invariant — `sqlite_master` lists every
    // table, index, trigger, view + its CREATE statement. A diff here =
    // a non-idempotent migration.
    assert_eq!(
        schema_run_1, schema_run_2,
        "Schema diverged after the 2nd migrations::run.\nRun 1:\n{}\n---\nRun 2:\n{}",
        schema_run_1, schema_run_2,
    );

    // Seed rows (e.g. builtin agents, default skills) must not duplicate.
    assert_eq!(
        row_counts_run_1, row_counts_run_2,
        "Seed row count diverged after 2nd run — a migration is INSERT-ing without OR IGNORE",
    );
}

/// Dump `sqlite_master` to a comparable string. Sorting + filtering out
/// the auto-generated `sqlite_autoindex_*` rows (they're a consequence of
/// `UNIQUE` / `PRIMARY KEY` declarations, not authoritative on their own).
fn capture_schema(conn: &rusqlite::Connection) -> String {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, sql FROM sqlite_master \
             WHERE name NOT LIKE 'sqlite_autoindex_%' \
             ORDER BY type, name",
        )
        .unwrap();
    let rows: Vec<String> = stmt
        .query_map([], |r| {
            let ty: String = r.get(0)?;
            let name: String = r.get(1)?;
            // `sql` is NULL for some auto-objects ; coalesce to empty.
            let sql: Option<String> = r.get(2)?;
            Ok(format!("[{}] {}: {}", ty, name, sql.unwrap_or_default()))
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
    rows.join("\n")
}

/// Capture row counts on a curated set of tables that migrations are
/// known to seed (or could plausibly seed). A divergence here = a
/// migration inserts seed rows without `INSERT OR IGNORE` and silently
/// doubles them on re-run.
fn capture_seed_row_counts(conn: &rusqlite::Connection) -> Vec<(String, i64)> {
    let candidate_tables = [
        "projects",
        "discussions",
        "messages",
        "mcp_servers",
        "mcp_configs",
        "workflows",
        "workflow_runs",
        "quick_prompts",
        "skills",
        "profiles",
        "directives",
        "contacts",
        "discussion_sessions",
    ];
    candidate_tables
        .iter()
        .filter_map(|t| {
            let n: rusqlite::Result<i64> =
                conn.query_row(&format!("SELECT COUNT(*) FROM {}", t), [], |r| r.get(0));
            n.ok().map(|c| (t.to_string(), c))
        })
        .collect()
}

#[test]
fn migrations_create_all_tables() {
    let conn = test_db();
    let tables: Vec<String> = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT GLOB '_*' ORDER BY name"
    ).unwrap()
    .query_map([], |r| r.get(0)).unwrap()
    .filter_map(|r| r.ok()).collect();

    assert!(
        tables.contains(&"projects".into()),
        "Missing 'projects' table"
    );
    assert!(
        tables.contains(&"discussions".into()),
        "Missing 'discussions' table"
    );
    assert!(
        tables.contains(&"messages".into()),
        "Missing 'messages' table"
    );
    assert!(
        tables.contains(&"mcp_servers".into()),
        "Missing 'mcp_servers' table"
    );
    assert!(
        tables.contains(&"mcp_configs".into()),
        "Missing 'mcp_configs' table"
    );
    assert!(
        tables.contains(&"workflows".into()),
        "Missing 'workflows' table"
    );
    assert!(
        tables.contains(&"workflow_runs".into()),
        "Missing 'workflow_runs' table"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Projects CRUD
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn projects_insert_and_list() {
    let conn = test_db();
    let p = sample_project("p1", "MyProject");
    crate::db::projects::insert_project(&conn, &p).unwrap();

    let projects = crate::db::projects::list_projects(&conn).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "MyProject");
    assert_eq!(projects[0].path, "/tmp/MyProject");
}

#[test]
fn projects_get_by_id() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "B")).unwrap();

    let found = crate::db::projects::get_project(&conn, "p2").unwrap();
    assert!(found.is_some());
    assert_eq!(found.unwrap().name, "B");

    let missing = crate::db::projects::get_project(&conn, "p999").unwrap();
    assert!(missing.is_none());
}

#[test]
fn projects_delete() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    let deleted = crate::db::projects::delete_project(&conn, "p1").unwrap();
    assert!(deleted);

    let deleted_again = crate::db::projects::delete_project(&conn, "p1").unwrap();
    assert!(!deleted_again);

    let projects = crate::db::projects::list_projects(&conn).unwrap();
    assert!(projects.is_empty());
}

#[test]
fn projects_update_ai_config() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    let new_config = AiConfigStatus {
        detected: true,
        configs: vec![AiConfigType::ClaudeMd, AiConfigType::AiDir],
    };
    crate::db::projects::update_project_ai_config(&conn, "p1", &new_config).unwrap();

    let p = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert!(p.ai_config.detected);
    assert_eq!(p.ai_config.configs.len(), 2);
}

#[test]
fn projects_list_ordered_by_name() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "Zebra")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "Alpha")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p3", "Middle")).unwrap();

    let projects = crate::db::projects::list_projects(&conn).unwrap();
    assert_eq!(projects[0].name, "Alpha");
    assert_eq!(projects[1].name, "Middle");
    assert_eq!(projects[2].name, "Zebra");
}

// ═══════════════════════════════════════════════════════════════════════════
// Projects — default skills / profile / cascade delete
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn projects_update_default_skills() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    let skills = vec!["skill-rust-expert".to_string(), "skill-testing".to_string()];
    let updated = crate::db::projects::update_project_default_skills(&conn, "p1", &skills).unwrap();
    assert!(updated, "update should affect one row");

    let p = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert_eq!(
        p.default_skill_ids, skills,
        "Default skills must persist after update"
    );
}

#[test]
fn projects_update_default_skills_to_empty() {
    let conn = test_db();
    let mut proj = sample_project("p1", "A");
    proj.default_skill_ids = vec!["old-skill".into()];
    crate::db::projects::insert_project(&conn, &proj).unwrap();

    crate::db::projects::update_project_default_skills(&conn, "p1", &[]).unwrap();

    let p = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert!(
        p.default_skill_ids.is_empty(),
        "Skills should be clearable to empty"
    );
}

#[test]
fn projects_update_default_profile() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    // Set a profile
    let updated =
        crate::db::projects::update_project_default_profile(&conn, "p1", Some("profile-senior"))
            .unwrap();
    assert!(updated);

    let p = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert_eq!(p.default_profile_id.as_deref(), Some("profile-senior"));

    // Clear the profile
    crate::db::projects::update_project_default_profile(&conn, "p1", None).unwrap();
    let p = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert!(
        p.default_profile_id.is_none(),
        "Profile should be clearable to None"
    );
}

#[test]
fn projects_delete_cascade_discussions() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    // Insert discussions linked to project
    let d1 = sample_discussion("d1", Some("p1"));
    let d2 = sample_discussion("d2", Some("p1"));
    let d3 = sample_discussion("d3", None); // unlinked
    crate::db::discussions::insert_discussion(&conn, &d1).unwrap();
    crate::db::discussions::insert_discussion(&conn, &d2).unwrap();
    crate::db::discussions::insert_discussion(&conn, &d3).unwrap();

    // Cascade delete project discussions
    crate::db::projects::delete_project_discussions(&conn, "p1").unwrap();

    let all = crate::db::discussions::list_discussions(&conn).unwrap();
    assert_eq!(all.len(), 1, "Only unlinked discussion should remain");
    assert_eq!(all[0].id, "d3");
}

#[test]
fn disc_no_agent_flag_round_trips() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    assert!(
        !crate::db::discussions::disc_is_no_agent(&conn, "d1").unwrap(),
        "default agent-capable"
    );
    assert!(crate::db::discussions::set_disc_no_agent(&conn, "d1", true).unwrap());
    assert!(
        crate::db::discussions::disc_is_no_agent(&conn, "d1").unwrap(),
        "flag set"
    );
    crate::db::discussions::set_disc_no_agent(&conn, "d1", false).unwrap();
    assert!(
        !crate::db::discussions::disc_is_no_agent(&conn, "d1").unwrap(),
        "flag cleared"
    );
}

#[test]
fn discussion_model_override_round_trips() {
    // 070/2c — the explicit per-discussion model column persists through
    // insert → get and via the list mapping. Default (None) stays None.
    let conn = test_db();
    let mut d = sample_discussion("d-model", None);
    d.model = Some("qwen3:8b".into());
    crate::db::discussions::insert_discussion(&conn, &d).unwrap();
    let got = crate::db::discussions::get_discussion(&conn, "d-model")
        .unwrap()
        .unwrap();
    assert_eq!(got.model, Some("qwen3:8b".into()));

    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d-none", None)).unwrap();
    let none = crate::db::discussions::get_discussion(&conn, "d-none")
        .unwrap()
        .unwrap();
    assert_eq!(none.model, None, "no override → None, resolve from tier");
}

#[test]
fn ensure_mirror_by_shared_id_is_idempotent_and_formats_title() {
    let conn = test_db();
    // First call creates the mirror and returns its local id.
    let id1 = crate::db::discussions::ensure_mirror_by_shared_id(
        &conn,
        "shared-abc",
        "Topic",
        "PeerAlpha",
        &crate::db::discussions::MirrorSettings::default(),
    )
    .unwrap();
    // Second call with the same shared_id returns the SAME local disc — no dup
    // (this is what makes the HTTP-create + late-WS-invite paths converge).
    let id2 = crate::db::discussions::ensure_mirror_by_shared_id(
        &conn,
        "shared-abc",
        "Topic",
        "PeerAlpha",
        &crate::db::discussions::MirrorSettings::default(),
    )
    .unwrap();
    assert_eq!(id1, id2, "idempotent on shared_id");

    let all = crate::db::discussions::list_discussions(&conn).unwrap();
    let mirrors = all
        .iter()
        .filter(|d| d.shared_id.as_deref() == Some("shared-abc"))
        .count();
    assert_eq!(mirrors, 1, "exactly one mirror disc for the shared_id");

    let disc = crate::db::discussions::get_discussion(&conn, &id1)
        .unwrap()
        .unwrap();
    assert_eq!(
        disc.title, "Topic (shared by PeerAlpha)",
        "title must match the WS-invite creation format so both paths converge"
    );
    assert_eq!(disc.shared_id.as_deref(), Some("shared-abc"));
}

#[test]
fn federated_context_file_insert_exists_and_get() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    assert!(!crate::db::discussions::context_file_exists(&conn, "f1").unwrap());
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m1", MessageRole::User))
        .unwrap();

    // F8: insert a file received from a peer, pinned to a message.
    crate::db::discussions::insert_federated_context_file(
        &conn,
        "f1",
        "d1",
        "m1",
        "doc.pdf",
        "application/pdf",
        1234,
        "/tmp/x.pdf",
    )
    .unwrap();
    assert!(crate::db::discussions::context_file_exists(&conn, "f1").unwrap());

    let cf = crate::db::discussions::get_context_file(&conn, "f1")
        .unwrap()
        .unwrap();
    assert_eq!(cf.filename, "doc.pdf");
    assert_eq!(cf.mime_type, "application/pdf");
    assert_eq!(cf.original_size, 1234);
    assert_eq!(
        cf.message_id.as_deref(),
        Some("m1"),
        "pinned to the right message"
    );
    assert_eq!(cf.disk_path.as_deref(), Some("/tmp/x.pdf"));
    assert!(crate::db::discussions::get_context_file(&conn, "missing")
        .unwrap()
        .is_none());
}

#[test]
fn a_federated_file_must_target_a_message_of_its_discussion() {
    let conn = test_db();
    for disc in ["room-a", "room-b"] {
        crate::db::discussions::insert_discussion(&conn, &sample_discussion(disc, None)).unwrap();
    }
    crate::db::discussions::insert_message(
        &conn,
        "room-b",
        &sample_message("b-msg", MessageRole::User),
    )
    .unwrap();
    // A member of room A names room B's message: refused.
    assert!(crate::db::discussions::insert_federated_context_file(
        &conn,
        "f-evil",
        "room-a",
        "b-msg",
        "x.pdf",
        "application/pdf",
        1,
        "/tmp/x.pdf",
    )
    .is_err());
    // A row slipped in before the check is never listed with room B's message.
    conn.execute(
        "INSERT INTO context_files (id, discussion_id, filename, mime_type, original_size, extracted_text, extracted_size, disk_path, message_id)
         VALUES ('f-legacy', 'room-a', 'x.pdf', 'application/pdf', 1, '', 0, '/tmp/x.pdf', 'b-msg')",
        [],
    )
    .unwrap();
    assert!(
        crate::db::discussions::list_context_files_for_message_in(&conn, "room-b", "b-msg")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn list_shared_sync_points_lists_only_shared_discs() {
    let conn = test_db();
    let mut shared = sample_discussion("s1", None);
    shared.shared_id = Some("shared-1".into());
    shared.shared_with = vec!["peer".into()];
    crate::db::discussions::insert_discussion(&conn, &shared).unwrap();
    // A purely local disc must NOT appear in the sync points.
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("l1", None)).unwrap();

    let pts = crate::db::discussions::list_shared_sync_points(&conn, "peer").unwrap();
    assert_eq!(pts.len(), 1, "only the shared disc is a sync point");
    assert_eq!(pts[0].0, "shared-1");
    assert_eq!(pts[0].1, 0, "a disc with no messages reports since = 0");
    assert!(
        crate::db::discussions::list_shared_sync_points(&conn, "other")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn kt2445_sync_overlaps_recent_messages_and_ignores_future_clocks() {
    let conn = test_db();
    let mut room = sample_discussion("d", None);
    room.shared_id = Some("s".into());
    room.shared_with = vec!["peer".into()];
    crate::db::discussions::insert_discussion(&conn, &room).unwrap();
    let start = Utc::now() - chrono::Duration::days(1);
    for i in 0..65 {
        let mut msg = sample_message(&format!("m{i}"), MessageRole::User);
        msg.timestamp = start + chrono::Duration::seconds(i);
        crate::db::discussions::insert_message(&conn, "d", &msg).unwrap();
    }
    let cursor = || crate::db::discussions::list_shared_sync_points(&conn, "peer").unwrap()[0].1;
    assert_eq!(cursor(), start.timestamp_millis() + 999);
    let mut future = sample_message("future", MessageRole::User);
    future.timestamp = Utc::now() + chrono::Duration::days(365);
    crate::db::discussions::insert_message(&conn, "d", &future).unwrap();
    assert_eq!(cursor(), start.timestamp_millis() + 999);
}

#[test]
fn shared_id_unique_index_rejects_duplicate_and_ensure_mirror_absorbs_it() {
    let conn = test_db();
    let mut d1 = sample_discussion("d1", None);
    d1.shared_id = Some("dup-shared".into());
    let mut d2 = sample_discussion("d2", None);
    d2.shared_id = Some("dup-shared".into());
    crate::db::discussions::insert_discussion(&conn, &d1).unwrap();
    // Migration 068's UNIQUE partial index forbids a second disc on the same
    // shared_id — the invariant find_discussion_by_shared_id relies on.
    let second = crate::db::discussions::insert_discussion(&conn, &d2);
    assert!(
        second.is_err(),
        "two discs with the same shared_id must violate the UNIQUE index"
    );
    // ensure_mirror_by_shared_id never trips it: it returns the existing disc.
    let id = crate::db::discussions::ensure_mirror_by_shared_id(
        &conn,
        "dup-shared",
        "T",
        "Peer",
        &crate::db::discussions::MirrorSettings::default(),
    )
    .unwrap();
    assert_eq!(
        id, "d1",
        "ensure_mirror returns the existing local disc, no duplicate"
    );
}

#[test]
fn projects_update_nonexistent_returns_false() {
    let conn = test_db();
    let updated =
        crate::db::projects::update_project_default_skills(&conn, "nonexistent", &["s1".into()])
            .unwrap();
    assert!(!updated, "Updating nonexistent project should return false");
}

#[test]
fn projects_briefing_notes_set_and_get() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    // Initially None
    let notes = crate::db::projects::get_project_briefing_notes(&conn, "p1").unwrap();
    assert!(notes.is_none(), "Briefing notes should be None initially");

    // Set notes
    let updated = crate::db::projects::update_project_briefing_notes(
        &conn,
        "p1",
        Some("This is a React app with a REST API backend"),
    )
    .unwrap();
    assert!(updated);

    let notes = crate::db::projects::get_project_briefing_notes(&conn, "p1").unwrap();
    assert_eq!(
        notes.as_deref(),
        Some("This is a React app with a REST API backend")
    );

    // Verify it's also returned in get_project
    let project = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert_eq!(
        project.briefing_notes.as_deref(),
        Some("This is a React app with a REST API backend")
    );
}

#[test]
fn projects_briefing_notes_clear() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "A")).unwrap();

    // Set then clear
    crate::db::projects::update_project_briefing_notes(&conn, "p1", Some("Some notes")).unwrap();
    crate::db::projects::update_project_briefing_notes(&conn, "p1", None).unwrap();

    let notes = crate::db::projects::get_project_briefing_notes(&conn, "p1").unwrap();
    assert!(
        notes.is_none(),
        "Briefing notes should be clearable to None"
    );
}

#[test]
fn projects_briefing_notes_nonexistent_project() {
    let conn = test_db();
    let updated =
        crate::db::projects::update_project_briefing_notes(&conn, "nonexistent", Some("notes"))
            .unwrap();
    assert!(
        !updated,
        "Updating briefing notes for nonexistent project should return false"
    );
}

#[test]
fn projects_briefing_notes_persisted_in_insert() {
    let conn = test_db();
    let mut p = sample_project("p1", "WithNotes");
    p.briefing_notes = Some("Pre-filled briefing".into());
    crate::db::projects::insert_project(&conn, &p).unwrap();

    let loaded = crate::db::projects::get_project(&conn, "p1")
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.briefing_notes.as_deref(),
        Some("Pre-filled briefing")
    );
}

#[test]
fn projects_briefing_notes_in_list() {
    let conn = test_db();
    let mut p = sample_project("p1", "A");
    p.briefing_notes = Some("Project A notes".into());
    crate::db::projects::insert_project(&conn, &p).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "B")).unwrap();

    let projects = crate::db::projects::list_projects(&conn).unwrap();
    let a = projects.iter().find(|p| p.id == "p1").unwrap();
    let b = projects.iter().find(|p| p.id == "p2").unwrap();
    assert_eq!(a.briefing_notes.as_deref(), Some("Project A notes"));
    assert!(b.briefing_notes.is_none());
}

// ═══════════════════════════════════════════════════════════════════════════
// Discussions CRUD
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn discussions_insert_and_list() {
    let conn = test_db();
    let disc = sample_discussion("d1", None);
    crate::db::discussions::insert_discussion(&conn, &disc).unwrap();

    let discussions = crate::db::discussions::list_discussions(&conn).unwrap();
    assert_eq!(discussions.len(), 1);
    assert_eq!(discussions[0].title, "Test Discussion");
}

#[test]
fn discussions_get_by_id() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();

    let found = crate::db::discussions::get_discussion(&conn, "d1").unwrap();
    assert!(found.is_some());

    let missing = crate::db::discussions::get_discussion(&conn, "d999").unwrap();
    assert!(missing.is_none());
}

#[test]
fn discussions_delete() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    let deleted = crate::db::discussions::delete_discussion(&conn, "d1").unwrap();
    assert!(deleted);

    let discussions = crate::db::discussions::list_discussions(&conn).unwrap();
    assert!(discussions.is_empty());
}

#[test]
fn discussions_with_project() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "Proj")).unwrap();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", Some("p1"))).unwrap();

    let disc = crate::db::discussions::get_discussion(&conn, "d1")
        .unwrap()
        .unwrap();
    assert_eq!(disc.project_id, Some("p1".into()));
}

// ═══════════════════════════════════════════════════════════════════════════
// Messages CRUD
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn messages_insert_and_list() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();

    let msg = sample_message("m1", MessageRole::User);
    crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();

    let messages = crate::db::discussions::list_messages(&conn, "d1").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "Message m1");
    assert!(matches!(messages[0].role, MessageRole::User));
}

#[test]
fn messages_sort_order() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();

    for i in 1..=5 {
        let msg = sample_message(&format!("m{}", i), MessageRole::User);
        crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();
    }

    let messages = crate::db::discussions::list_messages(&conn, "d1").unwrap();
    assert_eq!(messages.len(), 5);
    // Check ordering is preserved
    for (i, msg) in messages.iter().enumerate() {
        assert_eq!(msg.content, format!("Message m{}", i + 1));
    }
}

#[test]
fn messages_with_tokens_and_auth_mode() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();

    let mut msg = sample_message("m1", MessageRole::Agent);
    msg.tokens_used = 1500;
    msg.auth_mode = Some("override".into());
    msg.agent_type = Some(AgentType::ClaudeCode);
    crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();

    let messages = crate::db::discussions::list_messages(&conn, "d1").unwrap();
    assert_eq!(messages[0].tokens_used, 1500);
    assert_eq!(messages[0].auth_mode, Some("override".into()));
}

#[test]
fn messages_update_tokens() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m1", MessageRole::Agent))
        .unwrap();

    crate::db::discussions::update_message_tokens(&conn, "m1", 999, Some("local")).unwrap();

    let messages = crate::db::discussions::list_messages(&conn, "d1").unwrap();
    assert_eq!(messages[0].tokens_used, 999);
    assert_eq!(messages[0].auth_mode, Some("local".into()));
}

#[test]
fn discussions_loaded_with_messages() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m1", MessageRole::User))
        .unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m2", MessageRole::Agent))
        .unwrap();

    let disc = crate::db::discussions::get_discussion(&conn, "d1")
        .unwrap()
        .unwrap();
    assert_eq!(disc.messages.len(), 2);
}

// ═══════════════════════════════════════════════════════════════════════════
// MCP CRUD
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn mcp_server_upsert_and_list() {
    let conn = test_db();
    let server = McpServer {
        id: "test-server".into(),
        name: "Test".into(),
        description: "A test server".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "test-pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();

    let servers = crate::db::mcps::list_servers(&conn).unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "Test");

    // Upsert again (update)
    let updated = McpServer {
        name: "Updated Test".into(),
        ..server
    };
    crate::db::mcps::upsert_server(&conn, &updated).unwrap();

    let servers = crate::db::mcps::list_servers(&conn).unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "Updated Test");
}

#[test]
fn sync_registry_refreshes_api_spec_on_existing_rows_only() {
    // Regression for the GitHub case: a user configures a plugin BEFORE
    // the registry gains `api_spec` for it. The DB row sticks with the
    // old shape (api_spec: None) and the workflow wizard's plugin picker
    // silently filters it out. The startup sync must re-mirror the
    // registry's current api_spec onto every existing row, without
    // creating rows for plugins the user never configured.
    use crate::models::{
        ApiAuthKind, ApiEndpoint, ApiSpec, McpDefinition, McpServer, McpSource, McpTransport,
    };
    let conn = test_db();

    // Pre-existing row, no api_spec — mirrors the "configured before
    // registry enrichment" state.
    let stale = McpServer {
        id: "mcp-foo".into(),
        name: "Foo".into(),
        description: "old".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "foo".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &stale).unwrap();

    // Registry gained api_spec for this plugin + lists a brand-new
    // plugin the user has never configured.
    let registry = vec![
        McpDefinition {
            id: "mcp-foo".into(),
            name: "Foo".into(),
            description: "fresh".into(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "foo".into()],
            },
            env_keys: vec!["FOO_TOKEN".into()],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: "Test".into(),
            official: false,
            alt_packages: vec![],
            default_context: None,
            api_spec: Some(ApiSpec {
                base_url: "https://api.foo".into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "FOO_TOKEN".into(),
                },
                docs_url: None,
                config_keys: vec![],
                endpoints: vec![ApiEndpoint {
                    path: "/me".into(),
                    method: "GET".into(),
                    description: "x".into(),
                }],
                default_headers: vec![],
                test_endpoint: None,
            }),
        },
        // User never created a config for this one — sync must NOT
        // insert it (the user picks plugins explicitly in Settings).
        McpDefinition {
            id: "mcp-never-added".into(),
            name: "Never Added".into(),
            description: "x".into(),
            transport: McpTransport::Stdio {
                command: "x".into(),
                args: vec![],
            },
            env_keys: vec![],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: "Test".into(),
            official: false,
            alt_packages: vec![],
            default_context: None,
            api_spec: Some(ApiSpec {
                base_url: "https://api.never".into(),
                auth: ApiAuthKind::None,
                docs_url: None,
                config_keys: vec![],
                endpoints: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        },
    ];

    let updated = crate::db::mcps::sync_registry_servers_to_db(
        &conn,
        &registry,
        Some(&crate::core::crypto::generate_secret()),
        true,
    )
    .unwrap();
    assert_eq!(updated, 1, "only the existing row gets refreshed");

    let after = crate::db::mcps::list_servers(&conn).unwrap();
    assert_eq!(
        after.len(),
        1,
        "sync must NOT create rows for unconfigured plugins"
    );
    let foo = &after[0];
    assert!(foo.api_spec.is_some(), "stale row gets the new api_spec");
    assert_eq!(foo.api_spec.as_ref().unwrap().base_url, "https://api.foo");
    assert_eq!(foo.description, "fresh", "description also re-mirrored");
}

#[test]
fn mcp_config_insert_with_projects() {
    let conn = test_db();
    // Create server and projects first
    let server = McpServer {
        id: "srv1".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Sse {
            url: "http://localhost".into(),
        },
        source: McpSource::Manual,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "Proj1")).unwrap();

    let config = McpConfig {
        id: "cfg1".into(),
        server_id: "srv1".into(),
        label: "My Config".into(),
        env_keys: vec!["KEY1".into()],
        env_encrypted: "enc".into(),
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "hash1".into(),
        project_ids: vec!["p1".into()],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    let configs = crate::db::mcps::list_configs(&conn).unwrap();
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].project_ids, vec!["p1".to_string()]);
}

#[test]
fn mcp_configs_for_project_includes_global() {
    let conn = test_db();
    let server = McpServer {
        id: "srv1".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "test".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "P1")).unwrap();

    // Global config
    let global = McpConfig {
        id: "cfg-global".into(),
        server_id: "srv1".into(),
        label: "Global".into(),
        env_keys: vec![],
        env_encrypted: "".into(),
        args_override: None,
        is_global: true,
        include_general: true,
        config_hash: "h1".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &global).unwrap();

    // Project-specific config
    let specific = McpConfig {
        id: "cfg-proj".into(),
        server_id: "srv1".into(),
        label: "Proj".into(),
        env_keys: vec![],
        env_encrypted: "".into(),
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "h2".into(),
        project_ids: vec!["p1".into()],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &specific).unwrap();

    let for_p1 = crate::db::mcps::configs_for_project(&conn, "p1").unwrap();
    assert_eq!(for_p1.len(), 2); // Global + specific
}

#[test]
fn mcp_encrypt_decrypt_env() {
    let secret = crate::core::crypto::generate_secret();
    let mut env = std::collections::HashMap::new();
    env.insert("KEY1".into(), "value1".into());
    env.insert("KEY2".into(), "value2".into());

    let encrypted = crate::db::mcps::encrypt_env(&env, &secret).unwrap();
    assert!(!encrypted.is_empty());

    let decrypted = crate::db::mcps::decrypt_env(&encrypted, &secret).unwrap();
    assert_eq!(decrypted.get("KEY1").unwrap(), "value1");
    assert_eq!(decrypted.get("KEY2").unwrap(), "value2");
}

#[test]
fn mcp_encrypt_empty_env() {
    let secret = crate::core::crypto::generate_secret();
    let env = std::collections::HashMap::new();
    let encrypted = crate::db::mcps::encrypt_env(&env, &secret).unwrap();
    assert!(encrypted.is_empty());

    let decrypted = crate::db::mcps::decrypt_env(&encrypted, &secret).unwrap();
    assert!(decrypted.is_empty());
}

#[test]
fn mcp_config_hash_deterministic() {
    let server = McpServer {
        id: "srv".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    let mut env = std::collections::HashMap::new();
    env.insert("K".into(), "V".into());

    let h1 = crate::db::mcps::compute_config_hash(&server, &env, None, HASH_KEY);
    let h2 = crate::db::mcps::compute_config_hash(&server, &env, None, HASH_KEY);
    assert_eq!(h1, h2);
}

#[test]
fn mcp_config_hash_differs_on_env() {
    let server = McpServer {
        id: "srv".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    let mut env1 = std::collections::HashMap::new();
    env1.insert("K".into(), "V1".into());
    let mut env2 = std::collections::HashMap::new();
    env2.insert("K".into(), "V2".into());

    let h1 = crate::db::mcps::compute_config_hash(&server, &env1, None, HASH_KEY);
    let h2 = crate::db::mcps::compute_config_hash(&server, &env2, None, HASH_KEY);
    assert_ne!(h1, h2);
}

// ═══════════════════════════════════════════════════════════════════════════
// MCP Config Update & Sync
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn mcp_config_update_env_persists() {
    let conn = test_db();
    let secret = crate::core::crypto::generate_secret();

    let server = McpServer {
        id: "srv1".into(),
        name: "GitHub".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();

    let mut env = std::collections::HashMap::new();
    env.insert("TOKEN".into(), "old-value".into());
    let encrypted = crate::db::mcps::encrypt_env(&env, &secret).unwrap();

    let config = McpConfig {
        id: "cfg1".into(),
        server_id: "srv1".into(),
        label: "My GitHub".into(),
        env_keys: vec!["TOKEN".into()],
        env_encrypted: encrypted,
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "h1".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Update env with new value
    let mut new_env = std::collections::HashMap::new();
    new_env.insert("TOKEN".into(), "new-secret-value".into());
    let new_encrypted = crate::db::mcps::encrypt_env(&new_env, &secret).unwrap();
    let new_keys = vec!["TOKEN".to_string()];

    let updated = crate::db::mcps::update_config(
        &conn,
        "cfg1",
        None,
        Some(&new_encrypted),
        Some(&new_keys),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    assert!(updated, "update_config should return true");

    // Verify the stored encrypted value decrypts to the new value
    let loaded = crate::db::mcps::get_config(&conn, "cfg1").unwrap().unwrap();
    let decrypted = crate::db::mcps::decrypt_env(&loaded.env_encrypted, &secret).unwrap();
    assert_eq!(
        decrypted.get("TOKEN").unwrap(),
        "new-secret-value",
        "Updated env value must persist after update_config"
    );
}

#[test]
fn mcp_config_update_nonexistent_returns_false() {
    let conn = test_db();
    let result = crate::db::mcps::update_config(
        &conn,
        "nonexistent",
        Some("label"),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    assert!(!result, "Updating a nonexistent config should return false");
}

#[test]
fn mcp_decrypt_wrong_secret_fails() {
    let secret1 = crate::core::crypto::generate_secret();
    let secret2 = crate::core::crypto::generate_secret();

    let mut env = std::collections::HashMap::new();
    env.insert("KEY".into(), "secret-value".into());

    let encrypted = crate::db::mcps::encrypt_env(&env, &secret1).unwrap();
    let result = crate::db::mcps::decrypt_env(&encrypted, &secret2);
    assert!(result.is_err(), "Decrypting with wrong secret must fail");
}

#[test]
fn mcp_config_global_visible_to_all_projects() {
    let conn = test_db();
    let secret = crate::core::crypto::generate_secret();

    let server = McpServer {
        id: "srv1".into(),
        name: "Sentry".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "ProjectA")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "ProjectB")).unwrap();

    // Create a global config with encrypted env
    let mut env = std::collections::HashMap::new();
    env.insert("SENTRY_TOKEN".into(), "tok-123".into());
    let encrypted = crate::db::mcps::encrypt_env(&env, &secret).unwrap();

    let config = McpConfig {
        id: "cfg-global".into(),
        server_id: "srv1".into(),
        label: "Sentry Global".into(),
        env_keys: vec!["SENTRY_TOKEN".into()],
        env_encrypted: encrypted.clone(),
        args_override: None,
        is_global: true,
        include_general: true,
        config_hash: "h".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Both projects should see it
    let for_p1 = crate::db::mcps::configs_for_project(&conn, "p1").unwrap();
    let for_p2 = crate::db::mcps::configs_for_project(&conn, "p2").unwrap();
    assert_eq!(for_p1.len(), 1, "P1 should see global config");
    assert_eq!(for_p2.len(), 1, "P2 should see global config");

    // Now update the global config's env
    let mut new_env = std::collections::HashMap::new();
    new_env.insert("SENTRY_TOKEN".into(), "tok-456-updated".into());
    let new_encrypted = crate::db::mcps::encrypt_env(&new_env, &secret).unwrap();
    crate::db::mcps::update_config(
        &conn,
        "cfg-global",
        None,
        Some(&new_encrypted),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();

    // Both projects should see the UPDATED value
    let for_p1 = crate::db::mcps::configs_for_project(&conn, "p1").unwrap();
    let decrypted = crate::db::mcps::decrypt_env(&for_p1[0].env_encrypted, &secret).unwrap();
    assert_eq!(
        decrypted.get("SENTRY_TOKEN").unwrap(),
        "tok-456-updated",
        "Global config update must be visible to all projects immediately"
    );
}

#[test]
fn mcp_set_config_projects_relinks() {
    let conn = test_db();
    let server = McpServer {
        id: "srv1".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "test".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "P1")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "P2")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p3", "P3")).unwrap();

    let config = McpConfig {
        id: "cfg1".into(),
        server_id: "srv1".into(),
        label: "Test".into(),
        env_keys: vec![],
        env_encrypted: "".into(),
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "h".into(),
        project_ids: vec!["p1".into(), "p2".into()],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Verify initial state
    let loaded = crate::db::mcps::get_config(&conn, "cfg1").unwrap().unwrap();
    assert_eq!(loaded.project_ids.len(), 2);

    // Re-link to p2 and p3 (remove p1, add p3)
    crate::db::mcps::set_config_projects(&conn, "cfg1", &["p2".into(), "p3".into()]).unwrap();

    let reloaded = crate::db::mcps::get_config(&conn, "cfg1").unwrap().unwrap();
    assert!(
        !reloaded.project_ids.contains(&"p1".to_string()),
        "p1 should be unlinked"
    );
    assert!(
        reloaded.project_ids.contains(&"p2".to_string()),
        "p2 should remain"
    );
    assert!(
        reloaded.project_ids.contains(&"p3".to_string()),
        "p3 should be added"
    );

    // p1 should no longer see this config
    let for_p1 = crate::db::mcps::configs_for_project(&conn, "p1").unwrap();
    assert!(for_p1.is_empty(), "p1 should have no configs after re-link");
}

#[test]
fn mcp_delete_config_removes_project_links() {
    let conn = test_db();
    let server = McpServer {
        id: "srv1".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "test".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "P1")).unwrap();

    let config = McpConfig {
        id: "cfg1".into(),
        server_id: "srv1".into(),
        label: "Test".into(),
        env_keys: vec![],
        env_encrypted: "".into(),
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "h".into(),
        project_ids: vec!["p1".into()],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Delete the config
    let deleted = crate::db::mcps::delete_config(&conn, "cfg1").unwrap();
    assert!(deleted);

    // Project should have no configs
    let for_p1 = crate::db::mcps::configs_for_project(&conn, "p1").unwrap();
    assert!(
        for_p1.is_empty(),
        "Deleted config should not appear in project configs"
    );
}

#[test]
fn mcp_config_update_global_flag_changes_visibility() {
    let conn = test_db();
    let server = McpServer {
        id: "srv1".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "test".into(),
            args: vec![],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "P1")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "P2")).unwrap();

    // Create non-global config linked to p1 only
    let config = McpConfig {
        id: "cfg1".into(),
        server_id: "srv1".into(),
        label: "Test".into(),
        env_keys: vec![],
        env_encrypted: "".into(),
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "h".into(),
        project_ids: vec!["p1".into()],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // p2 should NOT see it
    let for_p2 = crate::db::mcps::configs_for_project(&conn, "p2").unwrap();
    assert!(
        for_p2.is_empty(),
        "Non-global config should not be visible to unlinked project"
    );

    // Promote to global
    crate::db::mcps::update_config(
        &conn,
        "cfg1",
        None,
        None,
        None,
        None,
        Some(true),
        None,
        None,
        None,
        None,
    )
    .unwrap();

    // Now p2 should see it
    let for_p2 = crate::db::mcps::configs_for_project(&conn, "p2").unwrap();
    assert_eq!(
        for_p2.len(),
        1,
        "Global config must be visible to all projects"
    );
}

#[test]
fn mcp_config_hash_changes_on_env_update() {
    let server = McpServer {
        id: "srv".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };

    let mut env_old = std::collections::HashMap::new();
    env_old.insert("TOKEN".into(), "old-value".into());
    let mut env_new = std::collections::HashMap::new();
    env_new.insert("TOKEN".into(), "new-value".into());

    let hash_old = crate::db::mcps::compute_config_hash(&server, &env_old, None, HASH_KEY);
    let hash_new = crate::db::mcps::compute_config_hash(&server, &env_new, None, HASH_KEY);

    assert_ne!(
        hash_old, hash_new,
        "Config hash must change when env values change (dedup detection)"
    );
}

#[test]
fn mcp_config_hash_changes_on_args_override() {
    let server = McpServer {
        id: "srv".into(),
        name: "S".into(),
        description: "".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    let env = std::collections::HashMap::new();

    let hash_default = crate::db::mcps::compute_config_hash(&server, &env, None, HASH_KEY);
    let hash_override = crate::db::mcps::compute_config_hash(
        &server,
        &env,
        Some(&vec!["--custom-flag".into()]),
        HASH_KEY,
    );

    assert_ne!(
        hash_default, hash_override,
        "Config hash must differ when args_override is set"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Workflows CRUD
// ═══════════════════════════════════════════════════════════════════════════

pub fn sample_workflow(id: &str) -> Workflow {
    let now = Utc::now();
    Workflow {
        refs: Default::default(),
        retention: None,
        project_scope: None,
        pinned: false,
        id: id.into(),
        name: "Test Workflow".into(),
        project_id: None,
        trigger: WorkflowTrigger::Manual,
        steps: vec![WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            quick_prompt_version: None,
            step_type: StepType::default(),
            output_format: StepOutputFormat::default(),
            description: None,
            name: "step1".into(),
            agent: AgentType::ClaudeCode,
            prompt_template: "Do something".into(),
            mode: StepMode::Normal,
            mcp_config_ids: vec![],
            agent_settings: None,
            on_result: vec![],
            on_timeout: None,
            stall_timeout_secs: None,
            max_duration_secs: None,
            retry: None,
            delay_after_secs: None,
            skill_ids: vec![],
            external_effect: false,
            shadows: Vec::new(),
            shadow_merge: None,
            profile_ids: vec![],
            directive_ids: vec![],
            batch_quick_prompt_id: None,
            batch_items_from: None,
            batch_wait_for_completion: None,
            batch_max_items: None,
            batch_workspace_mode: None,
            batch_chain_prompt_ids: vec![],
            batch_concurrent_limit: None,
            quick_api_id: None,
            notify_config: None,
            api_plugin_slug: None,
            api_config_id: None,
            api_endpoint_path: None,
            api_method: None,
            api_path_params: None,
            api_query: None,
            api_headers: None,
            api_body: None,
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: None,
            api_max_retries: None,
            api_output_var: None,
            api_response: None,
            gate_message: None,
            gate_request_changes_target: None,
            gate_request_changes_targets: Vec::new(),
            gate_notify_url: None,
            gate_checkpoint_before: None,
            gate_auto_approve_after_secs: None,
            exec_command: None,
            exec_args: vec![],
            exec_timeout_secs: None,
            exec_setup_command: None,
            exec_setup_args: vec![],
            exec_stdin: None,
            quick_prompt_id: None,
            quick_prompt_variables: std::collections::HashMap::new(),
            json_data_payload: None,
            collect_api_data: None,
            transform_data: None,
            page_publish: None,
            task_board: None,
            decide: None,
            sub_workflow_id: None,
            sub_workflow_foreach_file: None,
            multi_agent_review: None,
            room_id: None,
            read_only_repos: vec![],
            delegate_subtasks: None,
            exec_script_files: vec![],
            exec_unmodelled_args_approved: None,
            exec_agent_written: None,
            exec_agent_lines: vec![],
            sub_workflow_variables: std::collections::HashMap::new(),
        }],
        actions: vec![],
        safety: WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        },
        workspace_config: None,
        concurrency_limit: None,
        concurrency_key: None,
        guards: None,
        artifacts: ::std::collections::HashMap::new(),
        on_failure: vec![],
        exec_allowlist: vec![],
        variables: vec![],
        enabled: true,
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn workflows_insert_and_list() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    let workflows = crate::db::workflows::list_workflows(&conn).unwrap();
    assert_eq!(workflows.len(), 1);
    assert_eq!(workflows[0].name, "Test Workflow");
    assert!(workflows[0].enabled);
    assert_eq!(workflows[0].steps.len(), 1);
}

#[test]
fn workflows_get_by_id() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    let found = crate::db::workflows::get_workflow(&conn, "w1").unwrap();
    assert!(found.is_some());

    let missing = crate::db::workflows::get_workflow(&conn, "w999").unwrap();
    assert!(missing.is_none());
}

#[test]
fn workflows_update() {
    let conn = test_db();
    let mut wf = sample_workflow("w1");
    crate::db::workflows::insert_workflow(&conn, &wf).unwrap();

    wf.name = "Updated".into();
    wf.enabled = false;
    crate::db::workflows::update_workflow(&conn, &wf).unwrap();

    let updated = crate::db::workflows::get_workflow(&conn, "w1")
        .unwrap()
        .unwrap();
    assert_eq!(updated.name, "Updated");
    assert!(!updated.enabled);
}

#[test]
fn workflows_delete() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::delete_workflow(&conn, "w1").unwrap();

    let workflows = crate::db::workflows::list_workflows(&conn).unwrap();
    assert!(workflows.is_empty());
}

#[test]
fn workflows_pinned_roundtrip() {
    let conn = test_db();
    let mut wf = sample_workflow("w1");
    crate::db::workflows::insert_workflow(&conn, &wf).unwrap();
    assert!(
        !crate::db::workflows::get_workflow(&conn, "w1")
            .unwrap()
            .unwrap()
            .pinned
    );

    wf.pinned = true;
    crate::db::workflows::update_workflow(&conn, &wf).unwrap();
    assert!(
        crate::db::workflows::get_workflow(&conn, "w1")
            .unwrap()
            .unwrap()
            .pinned
    );
    assert!(crate::db::workflows::list_workflows(&conn).unwrap()[0].pinned);
}

// ─── Workflow Runs ───────────────────────────────────────────────────────

pub fn sample_run(id: &str, workflow_id: &str) -> WorkflowRun {
    let now = Utc::now();
    WorkflowRun {
        workflow_revision: None,
        outcome: None,
        id: id.into(),
        workflow_id: workflow_id.into(),
        status: RunStatus::Running,
        trigger_context: None,
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "linear".into(),
        batch_total: 0,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: None,
        parent_run_id: None,
        state: ::std::collections::HashMap::new(),
        produced_branches: vec![],
        concurrency_key: None,
        triggered_by_run_id: None,
        relaunched_from_run_id: None,
        relaunched_as_run_id: None,
        project_id: None,
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    }
}

fn result_with_output(name: &str, bytes: usize) -> StepResult {
    let output = "x".repeat(bytes);
    StepResult {
        step_name: name.into(),
        status: RunStatus::Success,
        output_bytes: Some(output.len() as u64),
        output_truncated: None,
        output_preview: None,
        output,
        tokens_used: Some(0),
        duration_ms: 0,
        started_at: None,
        condition_result: None,
        envelope_detected: None,
        step_kind: None,
        step_agent: None,
        step_model: None,
        step_api_plugin_slug: None,
        step_api_endpoint_path: None,
        is_rollback: false,
        child_run_id: None,
        agent_provenance: None,
        native_tool_calls: Box::default(),
        cached_prompt_tokens: None,
        cache_write_prompt_tokens: None,
        last_activity: None,
        quota_wait: None,
        terminal_stop: None,
    }
}

/// KT-2142 — a run that can no longer resume stores each step output cut to
/// its head and tail (`server.run_step_output_max_kib`, 256 KiB by default);
/// a running or interrupted one keeps it whole for its resume.
#[test]
fn a_finished_run_stores_bounded_step_outputs() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    let mut heavy = result_with_output("collect", 0);
    heavy.output = format!("START{}END", "x".repeat(2_000_000));
    heavy.output_bytes = None;
    let full = heavy.output.clone();
    run.step_results = vec![result_with_output("light", 10), heavy];
    let write = |run: &crate::models::WorkflowRun| {
        assert!(crate::db::workflows::update_run_progress(
            &conn,
            crate::db::workflows::RunProgressSnapshot::from_run(run)
        )
        .unwrap());
        crate::db::workflows::get_run(&conn, &run.id)
            .unwrap()
            .unwrap()
            .step_results
    };
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    assert_eq!(write(&run)[1].output, full, "a running run keeps it whole");
    let mut interrupted = run.clone();
    interrupted.id = "r2".into();
    crate::db::workflows::insert_run(&conn, &interrupted).unwrap();
    interrupted.status = RunStatus::Interrupted;
    assert_eq!(write(&interrupted)[1].output, full, "its resume replays it");

    run.status = RunStatus::Success;
    let steps = write(&run);
    assert_eq!(
        steps[0].output,
        "x".repeat(10),
        "a light output is untouched"
    );
    let capped = &steps[1].output;
    assert!(capped.len() < 270 * 1024, "{} bytes", capped.len());
    assert!(capped.starts_with("START") && capped.ends_with("END"));
    assert!(
        capped.contains("bytes left out by Kronn"),
        "the cut is noted"
    );
    assert_eq!(
        steps[1].output_bytes,
        Some(full.len() as u64),
        "the real size stays"
    );
    let summaries = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(
        summaries["w1"].heaviest_output_bytes,
        Some(full.len() as u64)
    );
}

/// KT-1525 — the run row keeps its heaviest step output (size and step), on
/// insert and on every progress write, and the workflow list reads it from the
/// last-run summary.
#[test]
fn the_heaviest_step_output_is_stored_and_listed() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    run.step_results = vec![
        result_with_output("light", 10),
        result_with_output("collect", 300_000),
    ];
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    let summaries = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(summaries["w1"].heaviest_output_bytes, Some(300_000));
    assert_eq!(
        summaries["w1"].heaviest_output_step.as_deref(),
        Some("collect")
    );

    run.step_results
        .push(result_with_output("publish", 400_000));
    assert!(crate::db::workflows::update_run_progress(
        &conn,
        crate::db::workflows::RunProgressSnapshot::from_run(&run)
    )
    .unwrap());
    let summaries = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(summaries["w1"].heaviest_output_bytes, Some(400_000));
    assert_eq!(
        summaries["w1"].heaviest_output_step.as_deref(),
        Some("publish")
    );

    // A run without any step result reports nothing rather than a step.
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w2")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r2", "w2")).unwrap();
    let summaries = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(summaries["w2"].heaviest_output_bytes, Some(0));
    assert_eq!(summaries["w2"].heaviest_output_step, None);
}

/// A result stored before the size was stamped falls back to its output.
#[test]
fn the_heaviest_output_falls_back_to_the_stored_output_length() {
    let mut legacy = result_with_output("legacy", 700);
    legacy.output_bytes = None;
    let (bytes, step) = crate::models::heaviest_output(&[result_with_output("small", 5), legacy]);
    assert_eq!((bytes, step.as_deref()), (700, Some("legacy")));
    assert_eq!(crate::models::heaviest_output(&[]), (0, None));
}

#[test]
fn workflow_runs_insert_and_list() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();

    let runs = crate::db::workflows::list_runs(&conn, "w1").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunStatus::Running);
}

#[test]
fn workflow_run_page_keeps_the_boundary_parent_group_complete() {
    use chrono::Duration;

    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("parent-wf")).unwrap();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("child-wf")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("parent-run", "parent-wf")).unwrap();

    let base = Utc::now() - Duration::hours(1);
    for index in 0..5 {
        let mut older = sample_run(&format!("older-{index}"), "child-wf");
        older.started_at = base - Duration::seconds(index);
        crate::db::workflows::insert_run(&conn, &older).unwrap();
    }
    for index in 0..17 {
        let mut child = sample_run(&format!("child-{index}"), "child-wf");
        child.started_at = base + Duration::minutes(1) + Duration::seconds(index);
        child.parent_run_id = Some("parent-run".into());
        crate::db::workflows::insert_run(&conn, &child).unwrap();
    }

    let first =
        crate::db::workflows::list_runs_page_complete_group(&conn, "child-wf", 10, 0).unwrap();
    assert_eq!(
        first.len(),
        17,
        "the initial 10-run page must include all 17 children from the latest invocation"
    );
    assert!(first
        .iter()
        .all(|run| run.parent_run_id.as_deref() == Some("parent-run")));

    let older =
        crate::db::workflows::list_runs_page_complete_group(&conn, "child-wf", 10, 17).unwrap();
    assert_eq!(older.len(), 5);
    assert!(older.iter().all(|run| run.parent_run_id.is_none()));
}

#[test]
fn reconcile_stale_runs_flips_only_old_running_pending_to_interrupted() {
    use chrono::Duration;
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    // Stale: Running, started 1h ago → should become Interrupted.
    let mut stale = sample_run("stale", "w1");
    stale.status = RunStatus::Running;
    stale.started_at = Utc::now() - Duration::hours(1);
    crate::db::workflows::insert_run(&conn, &stale).unwrap();

    // Stale pending too.
    let mut stale_pending = sample_run("stale-pending", "w1");
    stale_pending.status = RunStatus::Pending;
    stale_pending.started_at = Utc::now() - Duration::hours(1);
    crate::db::workflows::insert_run(&conn, &stale_pending).unwrap();

    // Fresh: Running, started now → must NOT be touched (< cutoff).
    let mut fresh = sample_run("fresh", "w1");
    fresh.status = RunStatus::Running;
    crate::db::workflows::insert_run(&conn, &fresh).unwrap();

    // Already terminal: Success, old → must NOT be touched.
    let mut done = sample_run("done", "w1");
    done.status = RunStatus::Success;
    done.started_at = Utc::now() - Duration::hours(2);
    crate::db::workflows::insert_run(&conn, &done).unwrap();

    let flipped = crate::db::workflows::reconcile_stale_runs(&conn, 30 * 60).unwrap();
    assert_eq!(
        flipped.len(),
        2,
        "the two stale in-flight runs are reconciled"
    );
    // The reconciler reports enough to webhook the dead runs.
    assert!(flipped
        .iter()
        .all(|r| !r.workflow_name.is_empty() && !r.started_at.is_empty()));

    let by_id = |id: &str| crate::db::workflows::get_run(&conn, id).unwrap().unwrap();
    assert_eq!(by_id("stale").status, RunStatus::Interrupted);
    assert!(
        by_id("stale").finished_at.is_some(),
        "Interrupted run gets a finished_at"
    );
    assert_eq!(by_id("stale-pending").status, RunStatus::Interrupted);
    assert_eq!(
        by_id("fresh").status,
        RunStatus::Running,
        "recent run untouched"
    );
    assert_eq!(
        by_id("done").status,
        RunStatus::Success,
        "terminal run untouched"
    );

    // Cutoff 0 = the BOOT call (Copilot, PR #114): at boot there is no runner,
    // so even a JUST-started zombie must flip — no 30-min lie window.
    let flipped0 = crate::db::workflows::reconcile_stale_runs(&conn, 0).unwrap();
    assert_eq!(
        flipped0.len(),
        1,
        "the fresh zombie is reconciled at cutoff 0"
    );
    assert_eq!(by_id("fresh").status, RunStatus::Interrupted);
}

#[test]
fn boot_reconcile_settles_the_shared_run_of_an_interrupted_workflow() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut zombie = sample_run("zombie", "w1");
    zombie.status = RunStatus::Running;
    crate::db::workflows::insert_run(&conn, &zombie).unwrap();
    let shared = |id: &str| {
        crate::db::shared_runs::lifecycle(&conn, id)
            .unwrap()
            .unwrap()
    };
    assert!(matches!(
        shared("zombie").status,
        crate::models::SharedRunStatus::Running
    ));

    crate::db::workflows::reconcile_stale_runs(&conn, 0).unwrap();

    assert!(
        matches!(
            shared("zombie").status,
            crate::models::SharedRunStatus::Failed
        ),
        "a Live Page launch reading this run must see it end"
    );
}

#[test]
fn boot_repair_resyncs_shared_runs_left_live_for_finished_runs() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut left_live = sample_run("left-live", "w1");
    left_live.status = RunStatus::Running;
    crate::db::workflows::insert_run(&conn, &left_live).unwrap();
    let mut still_running = sample_run("still-running", "w1");
    still_running.status = RunStatus::Running;
    crate::db::workflows::insert_run(&conn, &still_running).unwrap();
    // The state older builds left behind: the run was interrupted without
    // re-projecting its shared row.
    conn.execute(
        "UPDATE workflow_runs SET status = 'Interrupted' WHERE id = 'left-live'",
        [],
    )
    .unwrap();
    let shared = |id: &str| {
        crate::db::shared_runs::lifecycle(&conn, id)
            .unwrap()
            .unwrap()
    };
    assert!(matches!(
        shared("left-live").status,
        crate::models::SharedRunStatus::Running
    ));

    assert_eq!(
        crate::db::shared_runs::repair_stale_workflow_projections(&conn).unwrap(),
        1
    );
    assert!(matches!(
        shared("left-live").status,
        crate::models::SharedRunStatus::Failed
    ));
    assert!(
        matches!(
            shared("still-running").status,
            crate::models::SharedRunStatus::Running
        ),
        "a run still in flight keeps its live projection"
    );
    assert_eq!(
        crate::db::shared_runs::repair_stale_workflow_projections(&conn).unwrap(),
        0
    );
}

#[test]
fn active_child_dispatch_count_is_a_durable_workspace_refcount() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let parent = sample_run("parent-refcount", "w1");
    crate::db::workflows::insert_run(&conn, &parent).unwrap();
    let mut child = sample_run("batch-refcount", "w1");
    child.run_type = "batch".into();
    child.parent_run_id = Some(parent.id.clone());
    child.batch_total = 1;
    crate::db::workflows::insert_run(&conn, &child).unwrap();
    conn.execute(
        "INSERT INTO discussions (
             id, title, workflow_run_id, created_at, updated_at
         ) VALUES ('disc-refcount', 'Child', 'batch-refcount', 'now', 'now')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (
             id, discussion_id, role, content, timestamp, sort_order
         ) VALUES ('msg-refcount', 'disc-refcount', 'User', 'work', 'now', 0)",
        [],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue(
        &conn,
        crate::db::agent_dispatch::NewAgentDispatchJob {
            id: "job-refcount",
            discussion_id: "disc-refcount",
            trigger_message_id: "msg-refcount",
            trigger_sort_order: 0,
            dedupe_key: "refcount",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: Some("batch-refcount"),
            group_concurrency_limit: Some(1),
        },
    )
    .unwrap();

    assert_eq!(
        crate::db::workflows::active_child_dispatch_count(&conn, "parent-refcount").unwrap(),
        1
    );
    crate::db::agent_dispatch::cancel_for_discussion(&conn, "disc-refcount").unwrap();
    assert_eq!(
        crate::db::workflows::active_child_dispatch_count(&conn, "parent-refcount").unwrap(),
        0
    );
}

#[test]
fn terminal_workspace_cleanup_candidates_exclude_interrupted_and_owned_paths() {
    let conn = test_db();
    let mut workflow = sample_workflow("w-cleanup");
    workflow.project_id = Some("p1".into());
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p1', 'Cleanup', '/repo', 'now', 'now')",
        [],
    )
    .unwrap();
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();

    let mut done = sample_run("done-cleanup", "w-cleanup");
    done.status = RunStatus::Success;
    done.workspace_path = Some("/repo/.kronn/worktrees/done".into());
    crate::db::workflows::insert_run(&conn, &done).unwrap();
    let mut interrupted = sample_run("interrupted-cleanup", "w-cleanup");
    interrupted.status = RunStatus::Interrupted;
    interrupted.workspace_path = Some("/repo/.kronn/worktrees/evidence".into());
    crate::db::workflows::insert_run(&conn, &interrupted).unwrap();

    let mut owned = sample_run("owned-cleanup", "w-cleanup");
    owned.status = RunStatus::Failed;
    owned.workspace_path = Some("/repo/.kronn/worktrees/owned".into());
    crate::db::workflows::insert_run(&conn, &owned).unwrap();
    let mut owned_batch = sample_run("owned-batch", "w-cleanup");
    owned_batch.run_type = "batch".into();
    owned_batch.parent_run_id = Some(owned.id.clone());
    owned_batch.batch_total = 1;
    crate::db::workflows::insert_run(&conn, &owned_batch).unwrap();
    conn.execute(
        "INSERT INTO discussions (
             id, title, workflow_run_id, created_at, updated_at
         ) VALUES ('disc-owned-cleanup', 'Child', 'owned-batch', 'now', 'now')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (
             id, discussion_id, role, content, timestamp, sort_order
         ) VALUES ('msg-owned-cleanup', 'disc-owned-cleanup', 'User', 'work', 'now', 0)",
        [],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue(
        &conn,
        crate::db::agent_dispatch::NewAgentDispatchJob {
            id: "job-owned-cleanup",
            discussion_id: "disc-owned-cleanup",
            trigger_message_id: "msg-owned-cleanup",
            trigger_sort_order: 0,
            dedupe_key: "owned-cleanup",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: Some("owned-batch"),
            group_concurrency_limit: Some(1),
        },
    )
    .unwrap();

    let candidates = crate::db::workflows::terminal_workspace_cleanup_candidates(&conn).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].run_id, "done-cleanup");
    assert!(crate::db::workflows::mark_workspace_cleaned(
        &conn,
        "done-cleanup",
        "/repo/.kronn/worktrees/done"
    )
    .unwrap());
    assert!(crate::db::workflows::get_run(&conn, "done-cleanup")
        .unwrap()
        .unwrap()
        .workspace_path
        .is_none());
    assert_eq!(
        crate::db::workflows::get_run(&conn, "interrupted-cleanup")
            .unwrap()
            .unwrap()
            .workspace_path
            .as_deref(),
        Some("/repo/.kronn/worktrees/evidence")
    );
    assert_eq!(
        crate::db::workflows::get_run(&conn, "owned-cleanup")
            .unwrap()
            .unwrap()
            .workspace_path
            .as_deref(),
        Some("/repo/.kronn/worktrees/owned"),
        "an active child retains durable ownership of the checkout"
    );
}

#[test]
fn a_run_keeps_its_launch_project_and_cleanup_reads_it_for_a_global_workflow() {
    let conn = test_db();
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p-launch', 'Launch', '/repo-launch', 'now', 'now')",
        [],
    )
    .unwrap();
    // A global workflow: no project of its own.
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w-global")).unwrap();
    let mut done = sample_run("global-done", "w-global");
    done.status = RunStatus::Success;
    done.project_id = Some("p-launch".into());
    done.workspace_path = Some("/repo-launch/.kronn/worktrees/global".into());
    crate::db::workflows::insert_run(&conn, &done).unwrap();
    let mut stale = sample_run("global-stale", "w-global");
    stale.status = RunStatus::Interrupted;
    stale.project_id = Some("p-launch".into());
    stale.finished_at = Some(Utc::now() - chrono::Duration::days(30));
    stale.workspace_path = Some("/repo-launch/.kronn/worktrees/stale".into());
    crate::db::workflows::insert_run(&conn, &stale).unwrap();

    let loaded = crate::db::workflows::get_run(&conn, "global-done")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.project_id.as_deref(), Some("p-launch"));
    let listed = crate::db::workflows::list_runs(&conn, "w-global").unwrap();
    assert!(listed
        .iter()
        .all(|run| run.project_id.as_deref() == Some("p-launch")));

    let terminal = crate::db::workflows::terminal_workspace_cleanup_candidates(&conn).unwrap();
    assert_eq!(terminal.len(), 1, "{terminal:?}");
    assert_eq!(terminal[0].run_id, "global-done");
    assert_eq!(terminal[0].project_path, "/repo-launch");
    let interrupted = crate::db::workflows::stale_interrupted_workspace_candidates(
        &conn,
        Utc::now() - chrono::Duration::days(7),
    )
    .unwrap();
    assert_eq!(interrupted.len(), 1, "{interrupted:?}");
    assert_eq!(interrupted[0].project_path, "/repo-launch");
}

#[test]
fn a_run_without_a_launch_project_still_falls_back_to_its_workflow_project() {
    let conn = test_db();
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p-legacy', 'Legacy', '/repo-legacy', 'now', 'now')",
        [],
    )
    .unwrap();
    let mut workflow = sample_workflow("w-legacy");
    workflow.project_id = Some("p-legacy".into());
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();
    let mut done = sample_run("legacy-done", "w-legacy");
    done.status = RunStatus::Failed;
    done.workspace_path = Some("/repo-legacy/.kronn/worktrees/x".into());
    crate::db::workflows::insert_run(&conn, &done).unwrap();
    assert_eq!(
        crate::db::workflows::get_run(&conn, "legacy-done")
            .unwrap()
            .unwrap()
            .project_id,
        None
    );
    let terminal = crate::db::workflows::terminal_workspace_cleanup_candidates(&conn).unwrap();
    assert_eq!(terminal.len(), 1);
    assert_eq!(terminal[0].project_path, "/repo-legacy");
}

#[test]
fn a_finished_child_never_purges_the_worktree_its_resumable_parent_shares() {
    let conn = test_db();
    let mut workflow = sample_workflow("w-shared");
    workflow.project_id = Some("p-shared".into());
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p-shared', 'Shared', '/repo', 'now', 'now')",
        [],
    )
    .unwrap();
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();
    let shared = "/repo/.kronn/worktrees/parent";
    for (parent_status, parent_id) in [
        (RunStatus::Interrupted, "parent-interrupted"),
        (RunStatus::WaitingApproval, "parent-paused"),
    ] {
        let mut parent = sample_run(parent_id, "w-shared");
        parent.status = parent_status;
        parent.workspace_path = Some(format!("{shared}-{parent_id}"));
        crate::db::workflows::insert_run(&conn, &parent).unwrap();
        let mut child = sample_run(&format!("{parent_id}-child"), "w-shared");
        child.status = RunStatus::Success;
        child.parent_run_id = Some(parent_id.into());
        child.run_type = "subworkflow".into();
        child.workspace_path = parent.workspace_path.clone();
        crate::db::workflows::insert_run(&conn, &child).unwrap();
    }
    let mut finished = sample_run("parent-done", "w-shared");
    finished.status = RunStatus::Failed;
    finished.workspace_path = Some(format!("{shared}-done"));
    crate::db::workflows::insert_run(&conn, &finished).unwrap();
    let mut finished_child = sample_run("parent-done-child", "w-shared");
    finished_child.status = RunStatus::Success;
    finished_child.parent_run_id = Some("parent-done".into());
    finished_child.workspace_path = finished.workspace_path.clone();
    crate::db::workflows::insert_run(&conn, &finished_child).unwrap();

    let mut candidates: Vec<String> =
        crate::db::workflows::terminal_workspace_cleanup_candidates(&conn)
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.run_id)
            .collect();
    candidates.sort();
    assert_eq!(
        candidates,
        ["parent-done", "parent-done-child"],
        "only a worktree every sharer has finished with is purged"
    );
}

#[test]
fn stale_interrupted_candidates_follow_the_cutoff_and_name_the_owner() {
    let conn = test_db();
    let mut workflow = sample_workflow("w-stale");
    workflow.project_id = Some("p-stale".into());
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p-stale', 'Stale', '/repo', 'now', 'now')",
        [],
    )
    .unwrap();
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();
    let now = Utc::now();
    let interrupted = |id: &str, days: i64, path: &str| {
        let mut run = sample_run(id, "w-stale");
        run.status = RunStatus::Interrupted;
        run.finished_at = Some(now - chrono::Duration::days(days));
        run.workspace_path = Some(path.into());
        run
    };
    let old = interrupted("old-owner", 10, "/repo/.kronn/worktrees/old");
    crate::db::workflows::insert_run(&conn, &old).unwrap();
    let mut old_child = interrupted("old-child", 10, "/repo/.kronn/worktrees/old");
    old_child.parent_run_id = Some("old-owner".into());
    crate::db::workflows::insert_run(&conn, &old_child).unwrap();
    crate::db::workflows::insert_run(
        &conn,
        &interrupted("recent", 2, "/repo/.kronn/worktrees/recent"),
    )
    .unwrap();
    let mut unknown_age = interrupted("unknown-age", 10, "/repo/.kronn/worktrees/unknown");
    unknown_age.finished_at = None;
    crate::db::workflows::insert_run(&conn, &unknown_age).unwrap();

    let candidates = crate::db::workflows::stale_interrupted_workspace_candidates(
        &conn,
        now - chrono::Duration::days(7),
    )
    .unwrap();
    assert_eq!(
        candidates,
        vec![crate::db::workflows::InterruptedWorkspaceCandidate {
            run_id: "old-owner".into(),
            workflow_name: "Test Workflow".into(),
            project_path: "/repo".into(),
            workspace_path: "/repo/.kronn/worktrees/old".into(),
        }],
        "one candidate per path, attributed to the top-level run"
    );

    let branch = crate::models::ProducedBranch {
        branch_name: "kronn/Test-Workflow/old-owne".into(),
        head_sha: "abc123".into(),
        ahead: 2,
        pushed_upstream: false,
    };
    for _ in 0..2 {
        assert!(crate::db::workflows::record_reclaimed_interrupted_branch(
            &conn,
            "old-owner",
            "/repo/.kronn/worktrees/old",
            &branch,
        )
        .unwrap());
    }
    let stored = crate::db::workflows::get_run(&conn, "old-owner")
        .unwrap()
        .unwrap();
    assert_eq!(stored.produced_branches.len(), 1, "recorded once");
    assert!(
        !crate::db::workflows::record_reclaimed_interrupted_branch(
            &conn,
            "recent",
            "/repo/.kronn/worktrees/elsewhere",
            &branch,
        )
        .unwrap(),
        "a run that no longer owns that path is left alone"
    );
}

#[test]
fn set_run_state_key_merges_one_key_under_status_guard() {
    use crate::models::RunStatus::*;
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r-state-1", "w1");
    run.status = Running;
    run.state.insert("existing".into(), "kept".into());
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    // Merge lands while Running, without clobbering sibling keys.
    assert!(
        crate::db::workflows::set_run_state_key(&conn, "r-state-1", "k", "v1", &[Running]).unwrap()
    );
    let row = crate::db::workflows::get_run(&conn, "r-state-1")
        .unwrap()
        .unwrap();
    assert_eq!(row.state.get("k").map(String::as_str), Some("v1"));
    assert_eq!(
        row.state.get("existing").map(String::as_str),
        Some("kept"),
        "sibling keys untouched"
    );

    // Refused once the run changed hands (Interrupted), row unchanged.
    run.status = crate::models::RunStatus::Interrupted;
    let snap = crate::db::workflows::RunProgressSnapshot::from_run(&row);
    let mut snap = snap;
    snap.status = crate::models::RunStatus::Interrupted;
    assert!(crate::db::workflows::update_run_progress(&conn, snap).unwrap());
    assert!(
        !crate::db::workflows::set_run_state_key(&conn, "r-state-1", "k", "v2", &[Running])
            .unwrap()
    );
    let row = crate::db::workflows::get_run(&conn, "r-state-1")
        .unwrap()
        .unwrap();
    assert_eq!(
        row.state.get("k").map(String::as_str),
        Some("v1"),
        "guarded write must not land"
    );

    // Missing run → false.
    assert!(
        !crate::db::workflows::set_run_state_key(&conn, "r-ghost", "k", "v", &[Running]).unwrap()
    );
}

#[test]
fn append_foreach_done_builds_versioned_doc_and_freezes_off_running() {
    use crate::models::RunStatus::*;
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r-fd-1", "w1");
    run.status = Running;
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    for (idx, id) in [(0u32, "t-a"), (1u32, "t-b")] {
        assert!(crate::db::workflows::append_foreach_done(
            &conn,
            "r-fd-1",
            "fanout",
            serde_json::json!({"idx": idx, "id": id, "status": "Success", "child_run_id": "c"}),
        )
        .unwrap());
    }
    let row = crate::db::workflows::get_run(&conn, "r-fd-1")
        .unwrap()
        .unwrap();
    let doc: serde_json::Value =
        serde_json::from_str(row.state.get("__kronn.foreach_done.fanout").unwrap()).unwrap();
    assert_eq!(doc["v"], 1);
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["id"], "t-b");

    // Frozen once the parent left Running.
    let mut snap = crate::db::workflows::RunProgressSnapshot::from_run(&row);
    snap.status = Cancelled;
    assert!(crate::db::workflows::update_run_progress(&conn, snap).unwrap());
    assert!(
        !crate::db::workflows::append_foreach_done(
            &conn,
            "r-fd-1",
            "fanout",
            serde_json::json!({"idx": 2, "id": "t-late", "status": "Success", "child_run_id": "c"}),
        )
        .unwrap(),
        "late child must not extend a frozen done-set"
    );
}

#[test]
fn run_status_state_machine_is_locked_for_progress_snapshots() {
    // Property test (A1): update_run_progress may move a row ONLY when it is
    // Pending/Running, or when it rewrites the SAME status. Exhaustive over
    // every (from, to) pair so a future transition can't slip in untested.
    use crate::models::RunStatus::*;
    let all = [
        Pending,
        Running,
        Success,
        Failed,
        Cancelled,
        WaitingApproval,
        StoppedByGuard,
        Interrupted,
    ];
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    for (i, from) in all.iter().enumerate() {
        for (j, to) in all.iter().enumerate() {
            let id = format!("r-{i}-{j}");
            let mut run = sample_run(&id, "w1");
            run.status = from.clone();
            crate::db::workflows::insert_run(&conn, &run).unwrap();

            run.status = to.clone();
            let snap = crate::db::workflows::RunProgressSnapshot::from_run(&run);
            let allowed = crate::db::workflows::update_run_progress(&conn, snap).unwrap();

            let expected = from == to || matches!(from, Pending | Running);
            assert_eq!(allowed, expected, "snapshot {from:?} -> {to:?}");
            let row = crate::db::workflows::get_run(&conn, &id).unwrap().unwrap();
            let final_expected = if expected { to } else { from };
            assert_eq!(&row.status, final_expected, "row after {from:?} -> {to:?}");
        }
    }
}

#[test]
fn claim_run_status_requires_exact_from_and_single_winner() {
    use crate::models::RunStatus::*;
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    // Exact-from required: claiming Interrupted -> Running on a Running row fails.
    let mut run = sample_run("r-claim-1", "w1");
    run.status = Running;
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    assert!(
        !crate::db::workflows::claim_run_status(&conn, "r-claim-1", &Interrupted, &Running)
            .unwrap()
    );

    // Right from → wins once; the second identical claim loses (double-click).
    let mut run = sample_run("r-claim-2", "w1");
    run.status = Interrupted;
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    assert!(
        crate::db::workflows::claim_run_status(&conn, "r-claim-2", &Interrupted, &Running).unwrap()
    );
    assert!(
        !crate::db::workflows::claim_run_status(&conn, "r-claim-2", &Interrupted, &Running)
            .unwrap(),
        "second claim must lose"
    );
    let row = crate::db::workflows::get_run(&conn, "r-claim-2")
        .unwrap()
        .unwrap();
    assert_eq!(row.status, Running);

    // Wrapper keeps the gate contract.
    let mut run = sample_run("r-claim-3", "w1");
    run.status = WaitingApproval;
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    assert!(crate::db::workflows::claim_waiting_run(&conn, "r-claim-3", &Running).unwrap());
}

#[test]
fn batch_counters_and_final_status_freeze_off_running() {
    use crate::models::RunStatus::*;
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    for frozen in [Cancelled, Interrupted] {
        let id = format!("r-batch-{frozen:?}");
        let mut run = sample_run(&id, "w1");
        run.status = frozen.clone();
        run.run_type = "batch".into();
        run.batch_total = 2;
        run.batch_completed = 1;
        crate::db::workflows::insert_run(&conn, &run).unwrap();

        // A late child completion must not move counters nor status.
        let out = crate::db::workflows::increment_batch_progress(&conn, &id, true).unwrap();
        assert!(out.is_none(), "late child on a {frozen:?} batch is a no-op");
        let row = crate::db::workflows::get_run(&conn, &id).unwrap().unwrap();
        assert_eq!(row.batch_completed, 1, "counter frozen on {frozen:?}");
        assert_eq!(row.status, frozen, "status frozen");
    }

    // Sanity: a Running batch still counts up and finalizes.
    let mut run = sample_run("r-batch-live", "w1");
    run.status = Running;
    run.run_type = "batch".into();
    run.batch_total = 1;
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    let out = crate::db::workflows::increment_batch_progress(&conn, "r-batch-live", true)
        .unwrap()
        .unwrap();
    assert_eq!(out.status, Success);
}

#[test]
fn cancelled_status_is_sticky_in_update_run_progress() {
    // The user's forced cancel races the runner's own writes; the runner
    // used to win (Cancelled → Failed minutes after "stopped", or
    // Cancelled → Running in the gate-resume window). Only a Cancelled
    // write may touch a Cancelled row.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    run.status = RunStatus::Running;
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    // User cancels (what api cancel_run's forced UPDATE does).
    run.status = RunStatus::Cancelled;
    let snap = crate::db::workflows::RunProgressSnapshot::from_run(&run);
    assert!(crate::db::workflows::update_run_progress(&conn, snap).unwrap());

    // Runner's late terminal write must be BLOCKED…
    run.status = RunStatus::Failed;
    let snap = crate::db::workflows::RunProgressSnapshot::from_run(&run);
    assert!(
        !crate::db::workflows::update_run_progress(&conn, snap).unwrap(),
        "Failed-over-Cancelled must be rejected"
    );
    // …and so must the resume path's Running resurrection.
    run.status = RunStatus::Running;
    let snap = crate::db::workflows::RunProgressSnapshot::from_run(&run);
    assert!(
        !crate::db::workflows::update_run_progress(&conn, snap).unwrap(),
        "Running-over-Cancelled must be rejected"
    );

    let row = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(row.status, RunStatus::Cancelled, "row stays Cancelled");

    // Idempotent cancel re-write stays allowed.
    run.status = RunStatus::Cancelled;
    let snap = crate::db::workflows::RunProgressSnapshot::from_run(&run);
    assert!(crate::db::workflows::update_run_progress(&conn, snap).unwrap());
}

#[test]
fn list_runs_enriches_subworkflow_parent_provenance() {
    let conn = test_db();
    // A parent workflow with a run, and a child workflow whose run points at it.
    let mut parent_wf = sample_workflow("parent-wf");
    parent_wf.name = "Cron Parent".into();
    crate::db::workflows::insert_workflow(&conn, &parent_wf).unwrap();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("child-wf")).unwrap();

    let parent_run = sample_run("parent-run-1", "parent-wf");
    crate::db::workflows::insert_run(&conn, &parent_run).unwrap();

    let mut child = sample_run("child-run-1", "child-wf");
    child.run_type = "subworkflow".into();
    child.parent_run_id = Some("parent-run-1".into());
    crate::db::workflows::insert_run(&conn, &child).unwrap();

    let runs = crate::db::workflows::list_runs(&conn, "child-wf").unwrap();
    assert_eq!(runs.len(), 1);
    let r = &runs[0];
    assert_eq!(
        r.parent_workflow_id.as_deref(),
        Some("parent-wf"),
        "parent workflow id resolved"
    );
    assert_eq!(
        r.parent_workflow_name.as_deref(),
        Some("Cron Parent"),
        "parent workflow name resolved via JOIN"
    );
    assert_eq!(
        r.parent_run_started_at.map(|d| d.timestamp()),
        Some(parent_run.started_at.timestamp()),
        "parent run tick time carried"
    );

    // get_run enriches too.
    let one = crate::db::workflows::get_run(&conn, "child-run-1")
        .unwrap()
        .unwrap();
    assert_eq!(one.parent_workflow_name.as_deref(), Some("Cron Parent"));
}

/// KT-795 — the live activity is written beside the runner's own snapshots,
/// so it may land only on the result still in flight.
#[test]
fn in_flight_step_activity_lands_only_on_the_running_step_it_names() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let step = |name: &str, status: RunStatus| {
        let mut result: StepResult = serde_json::from_value(serde_json::json!({
            "step_name": name, "status": "Success", "output": "", "duration_ms": 0
        }))
        .unwrap();
        result.status = status;
        result
    };
    let mut run = sample_run("r1", "w1");
    run.step_results = vec![
        step("plan", RunStatus::Success),
        step("build", RunStatus::Running),
    ];
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    let activity = AgentActivity {
        category: crate::models::ActivityCategory::Edit,
        at: Utc::now(),
        calls: 1,
    };
    let set = |index: usize, name: &str| {
        crate::db::workflows::set_in_flight_step_activity(&conn, "r1", index, name, &activity)
            .unwrap()
    };

    assert!(!set(0, "plan"), "a finished step never gains an activity");
    assert!(!set(1, "plan"), "the index must still hold the named step");
    assert!(set(1, "build"));
    let stored = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(stored.step_results[0].last_activity, None);
    assert_eq!(
        stored.step_results[1].last_activity.as_ref(),
        Some(&activity)
    );

    // The runner's terminal snapshot replaces the in-flight row; a late write
    // then matches nothing and cannot put the activity back.
    run.step_results[1].status = RunStatus::Success;
    let snapshot = crate::db::workflows::RunProgressSnapshot::from_run(&run);
    assert!(crate::db::workflows::update_run_progress(&conn, snapshot).unwrap());
    assert!(!set(1, "build"));
    let finished = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(finished.step_results[1].last_activity, None);
}

/// An activity a run stored before 0.14.3 held the tool's name and target: a
/// read of the run drops them, so no route ever serves them again.
#[test]
fn a_legacy_in_flight_activity_is_served_without_its_name_and_target() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    let mut step: StepResult = serde_json::from_value(serde_json::json!({
        "step_name": "build", "status": "Success", "output": "", "duration_ms": 0
    }))
    .unwrap();
    step.status = RunStatus::Running;
    run.step_results = vec![step];
    crate::db::workflows::insert_run(&conn, &run).unwrap();
    let sentinel = crate::agents::activity::tests::SENTINEL;
    conn.execute(
        "UPDATE workflow_runs SET step_results_json = json_set(step_results_json,
            '$[0].last_activity', json(?1)) WHERE id = 'r1'",
        rusqlite::params![serde_json::json!({
            "tool": sentinel, "target": format!("cat {sentinel}"),
            "at": "2026-10-01T00:00:00Z", "calls": 2
        })
        .to_string()],
    )
    .unwrap();
    let stored = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    let served = serde_json::to_string(&stored).unwrap();
    assert!(
        !served.contains("SENTINEL") && !served.contains("hunter2"),
        "{served}"
    );
    assert_eq!(
        stored.step_results[0]
            .last_activity
            .as_ref()
            .map(|a| a.calls),
        Some(2)
    );
}

#[test]
fn listings_drop_step_outputs_but_keep_the_steps_themselves() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    let mut run = sample_run("r1", "w1");
    run.step_results = vec![
        StepResult {
            step_name: "build".into(),
            status: RunStatus::Success,
            output: "x".repeat(200_000),
            tokens_used: Some(42),
            duration_ms: 1234,
            started_at: None,
            condition_result: None,
            envelope_detected: None,
            step_kind: Some("Agent".into()),
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: None,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        StepResult {
            step_name: "deploy".into(),
            status: RunStatus::Failed,
            output: "y".repeat(200_000),
            tokens_used: None,
            duration_ms: 99,
            started_at: None,
            condition_result: None,
            envelope_detected: None,
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: None,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
    ];
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    let listed = crate::db::workflows::list_runs(&conn, "w1").unwrap();
    assert_eq!(listed.len(), 1);
    let listed = &listed[0];

    // The steps must survive: the run cards count them and name the current
    // one. Blanking `output` by removing the key would fail the decode and
    // hand back an empty vec — silently breaking those counters.
    assert_eq!(
        listed.step_results.len(),
        2,
        "a listing still carries every step"
    );
    assert_eq!(listed.step_results[0].step_name, "build");
    assert_eq!(listed.step_results[1].status, RunStatus::Failed);
    assert_eq!(listed.step_results[0].duration_ms, 1234);
    assert_eq!(listed.step_results[0].tokens_used, Some(42));
    assert_eq!(
        listed.step_results[1].tokens_used, None,
        "unknown usage must survive persistence as unknown, not zero"
    );
    assert_eq!(listed.step_results[0].step_kind.as_deref(), Some("Agent"));

    // ...but not their outputs, which are the entire weight of the column.
    assert!(
        listed.step_results.iter().all(|s| s.output.is_empty()),
        "a listing must not carry step outputs"
    );

    // An opened run still gets everything.
    let opened = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(opened.step_results[0].output.len(), 200_000);
    assert_eq!(opened.step_results[1].output.len(), 200_000);
}

#[test]
fn listings_tolerate_a_run_with_no_steps() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    // `[]` must survive the SQL projection — json_each over an empty array
    // yields no rows, and the aggregate has to stay a valid empty array.
    crate::db::workflows::insert_run(&conn, &sample_run("empty", "w1")).unwrap();

    let listed = crate::db::workflows::list_runs(&conn, "w1").unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].step_results.is_empty());
}

#[test]
fn runs_are_found_by_a_state_entry_newest_first() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let now = Utc::now();
    for (id, ticket, minutes_ago) in [
        ("old", "EW-1", 30),
        ("other", "EW-2", 20),
        ("new", "EW-1", 10),
    ] {
        let mut run = sample_run(id, "w1");
        run.started_at = now - chrono::Duration::minutes(minutes_ago);
        run.state.insert("ticketKey".into(), ticket.into());
        crate::db::workflows::insert_run(&conn, &run).unwrap();
    }
    crate::db::workflows::insert_run(&conn, &sample_run("unlabelled", "w1")).unwrap();
    let ids = |value: Option<&str>, limit: u32| {
        crate::db::workflows::list_runs_by_state(&conn, "w1", "ticketKey", value, limit, 0)
            .unwrap()
            .into_iter()
            .map(|run| run.id)
            .collect::<Vec<_>>()
    };

    assert_eq!(ids(Some("EW-1"), 1), ["new"]);
    assert_eq!(ids(Some("EW-1"), 10), ["new", "old"]);
    assert_eq!(ids(None, 10), ["new", "other", "old"]);
    assert!(ids(Some("EW-404"), 10).is_empty());
}

#[test]
fn list_runs_provenance_none_for_toplevel_run() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    // Top-level run: no parent_run_id → provenance stays None (the common case).
    crate::db::workflows::insert_run(&conn, &sample_run("top", "w1")).unwrap();

    let runs = crate::db::workflows::list_runs(&conn, "w1").unwrap();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].parent_workflow_name.is_none());
    assert!(runs[0].parent_workflow_id.is_none());
    assert!(runs[0].parent_run_started_at.is_none());
}

#[test]
fn list_runs_provenance_cleared_when_parent_deleted() {
    // FK `parent_run_id REFERENCES workflow_runs(id) ON DELETE SET NULL`:
    // deleting the parent run NULLs the child's link (no dangling pointer),
    // so provenance resolves to None rather than a stale name.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("parent-wf")).unwrap();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("child-wf")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("p1", "parent-wf")).unwrap();
    let mut child = sample_run("c1", "child-wf");
    child.run_type = "subworkflow".into();
    child.parent_run_id = Some("p1".into());
    crate::db::workflows::insert_run(&conn, &child).unwrap();

    crate::db::workflows::delete_run(&conn, "p1").unwrap();

    let runs = crate::db::workflows::list_runs(&conn, "child-wf").unwrap();
    assert_eq!(runs.len(), 1);
    assert!(
        runs[0].parent_workflow_name.is_none(),
        "parent gone → no stale provenance"
    );
}

#[test]
fn workflow_runs_update() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    run.status = RunStatus::Success;
    run.tokens_used = 500;
    run.finished_at = Some(Utc::now());
    run.step_results = vec![StepResult {
        step_name: "step1".into(),
        status: RunStatus::Success,
        output: "Done".into(),
        tokens_used: Some(500),
        duration_ms: 1234,
        started_at: None,
        condition_result: None,
        envelope_detected: None,
        step_kind: None,
        step_agent: None,
        step_model: None,
        step_api_plugin_slug: None,
        step_api_endpoint_path: None,
        is_rollback: false,
        child_run_id: None,
        agent_provenance: None,
        native_tool_calls: Box::default(),
        cached_prompt_tokens: None,
        cache_write_prompt_tokens: None,
        last_activity: None,
        quota_wait: None,
        terminal_stop: None,
        output_bytes: None,
        output_truncated: None,
        output_preview: None,
    }];
    crate::db::workflows::update_run(&conn, &run).unwrap();

    let updated = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(updated.status, RunStatus::Success);
    assert_eq!(updated.tokens_used, 500);
    assert!(updated.finished_at.is_some());
    assert_eq!(updated.step_results.len(), 1);
}

#[test]
fn workflow_runs_produced_branches_round_trip() {
    // Regression: 0.7.0 added the `produced_branches` column on
    // workflow_runs. Ensure it serialises on insert + parses back on
    // load — without this test, a JSON typo or column-index drift in
    // row_to_run would silently swallow the data.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    run.produced_branches = vec![
        crate::models::ProducedBranch {
            branch_name: "kronn/Autobot/abcdef12".into(),
            head_sha: "0123456789abcdef0123456789abcdef01234567".into(),
            ahead: 3,
            pushed_upstream: false,
        },
        crate::models::ProducedBranch {
            branch_name: "kronn/Autobot/abcdef12-fix".into(),
            head_sha: "fedcba9876543210fedcba9876543210fedcba98".into(),
            ahead: 1,
            pushed_upstream: true,
        },
    ];
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    let loaded = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(loaded.produced_branches.len(), 2);
    assert_eq!(
        loaded.produced_branches[0].branch_name,
        "kronn/Autobot/abcdef12"
    );
    assert_eq!(loaded.produced_branches[0].ahead, 3);
    assert!(!loaded.produced_branches[0].pushed_upstream);
    assert!(loaded.produced_branches[1].pushed_upstream);
}

// ─── claim_waiting_run (TOCTOU gate claim, audit P1) ────────────────────────
//
// The atomic claim is the guard against two concurrent gate decisions (a
// double-click, or a human racing the auto-approve timer) BOTH passing a
// read-then-check and spawning two `resume_run`s on the same run. The
// conditional `UPDATE ... WHERE status='WaitingApproval'` must let exactly one
// caller win. These tests pin that contract at the DB layer — the only place
// the atomicity actually lives.

/// Build a run already parked in `WaitingApproval` (a run sitting at a Gate).
fn waiting_run(id: &str, workflow_id: &str) -> WorkflowRun {
    let mut run = sample_run(id, workflow_id);
    run.status = RunStatus::WaitingApproval;
    run
}

#[test]
fn claim_waiting_run_first_caller_wins_second_loses() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &waiting_run("r1", "w1")).unwrap();

    // First claim (the human who clicked Approve first) flips it to Running.
    let won_first =
        crate::db::workflows::claim_waiting_run(&conn, "r1", &RunStatus::Running).unwrap();
    assert!(won_first, "first claimer must win");

    // Second claim (the racing auto-approve timer, or a double-click) sees the
    // run is no longer WaitingApproval and loses — NO second resume spawned.
    let won_second =
        crate::db::workflows::claim_waiting_run(&conn, "r1", &RunStatus::Cancelled).unwrap();
    assert!(
        !won_second,
        "second claimer must lose once the run left WaitingApproval"
    );

    // The winner's status sticks; the loser's Cancelled never applied.
    let run = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(
        run.status,
        RunStatus::Running,
        "first claim's status must persist"
    );
}

#[test]
fn claim_waiting_run_rejects_a_run_that_is_not_waiting() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    // sample_run defaults to Running — never sat at a Gate.
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();

    let claimed =
        crate::db::workflows::claim_waiting_run(&conn, "r1", &RunStatus::Cancelled).unwrap();
    assert!(
        !claimed,
        "a Running run is not claimable — only WaitingApproval is"
    );

    let run = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Running, "status must be untouched");
}

#[test]
fn claim_waiting_run_supports_the_reject_transition() {
    // The gate-reject path claims into Cancelled. Same atomic guard, different
    // target status — assert it transitions and is then no longer re-claimable.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &waiting_run("r1", "w1")).unwrap();

    let won = crate::db::workflows::claim_waiting_run(&conn, "r1", &RunStatus::Cancelled).unwrap();
    assert!(won);
    assert_eq!(
        crate::db::workflows::get_run(&conn, "r1")
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Cancelled,
    );

    // Re-claiming a cancelled run loses.
    let again = crate::db::workflows::claim_waiting_run(&conn, "r1", &RunStatus::Running).unwrap();
    assert!(!again);
}

#[test]
fn claim_waiting_run_on_unknown_id_is_false_not_error() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    // No run inserted — the UPDATE matches zero rows.
    let claimed =
        crate::db::workflows::claim_waiting_run(&conn, "ghost", &RunStatus::Running).unwrap();
    assert!(
        !claimed,
        "claiming a non-existent run is a clean false, not an error"
    );
}

#[test]
fn workflow_runs_legacy_row_has_empty_produced_branches() {
    // A run inserted with no preserved branches → loaded back as Vec::new(),
    // not a parse error. Documents the migration-compatibility contract.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let run = sample_run("r1", "w1");
    assert!(
        run.produced_branches.is_empty(),
        "sample_run starts with empty"
    );
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    let loaded = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert!(loaded.produced_branches.is_empty());
}

#[test]
fn workflow_runs_produced_branches_survive_update() {
    // After an `update_run` that doesn't touch the field, prior
    // `produced_branches` must still be present on reload — validates the
    // SET clause in update_run_progress includes the column.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut run = sample_run("r1", "w1");
    run.produced_branches = vec![crate::models::ProducedBranch {
        branch_name: "kronn/Autobot/persisted".into(),
        head_sha: "deadbeef".into(),
        ahead: 1,
        pushed_upstream: false,
    }];
    crate::db::workflows::insert_run(&conn, &run).unwrap();

    // Mutate something else and persist.
    run.status = RunStatus::Success;
    run.finished_at = Some(Utc::now());
    crate::db::workflows::update_run(&conn, &run).unwrap();

    let loaded = crate::db::workflows::get_run(&conn, "r1").unwrap().unwrap();
    assert_eq!(
        loaded.produced_branches.len(),
        1,
        "produced_branches must survive update"
    );
    assert_eq!(
        loaded.produced_branches[0].branch_name,
        "kronn/Autobot/persisted"
    );
}

#[test]
fn workflow_runs_count_active() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();

    let mut r2 = sample_run("r2", "w1");
    r2.status = RunStatus::Pending;
    crate::db::workflows::insert_run(&conn, &r2).unwrap();

    let mut r3 = sample_run("r3", "w1");
    r3.status = RunStatus::Success;
    crate::db::workflows::insert_run(&conn, &r3).unwrap();

    let count = crate::db::workflows::count_active_runs(&conn, "w1").unwrap();
    assert_eq!(count, 2); // Running + Pending
}

#[test]
fn a_paused_run_holds_its_concurrency_slot_and_a_resume_does_not_count_itself() {
    let conn = test_db();
    let mut workflow = sample_workflow("w-paused");
    workflow.concurrency_limit = Some(1);
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();
    let mut paused = sample_run("r-paused", "w-paused");
    paused.status = RunStatus::WaitingApproval;
    crate::db::workflows::insert_run(&conn, &paused).unwrap();
    let mut interrupted = sample_run("r-interrupted", "w-paused");
    interrupted.status = RunStatus::Interrupted;
    crate::db::workflows::insert_run(&conn, &interrupted).unwrap();

    assert_eq!(
        crate::db::workflows::count_active_runs(&conn, "w-paused").unwrap(),
        1
    );
    let new_run = sample_run("r-new", "w-paused");
    let refused =
        crate::workflows::concurrency::insert_run_within_limit(&conn, &workflow, &new_run).unwrap();
    assert!(refused.is_err(), "a paused run keeps the slot");

    assert_eq!(
        crate::workflows::concurrency::resume_within_limit(&conn, &workflow, &paused).unwrap(),
        Ok(()),
        "the paused run itself may resume"
    );
    assert!(
        crate::workflows::concurrency::resume_within_limit(&conn, &workflow, &interrupted)
            .unwrap()
            .is_err(),
        "an interrupted run may not resume over the paused one"
    );

    let mut keyed = workflow.clone();
    keyed.concurrency_key = Some("{{ticket}}".into());
    let mut other_key = sample_run("r-other-key", "w-paused");
    other_key.concurrency_key = Some("EW-2".into());
    assert_eq!(
        crate::workflows::concurrency::resume_within_limit(&conn, &keyed, &other_key).unwrap(),
        Ok(()),
        "another key has its own slot"
    );
}

#[test]
fn has_running_run_false_when_no_runs() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    assert!(!crate::db::workflows::has_running_run(&conn).unwrap());
}

#[test]
fn has_running_run_true_when_running() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();
    // sample_run defaults to Running status.
    assert!(crate::db::workflows::has_running_run(&conn).unwrap());
}

#[test]
fn has_running_run_true_when_pending() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let mut r = sample_run("r1", "w1");
    r.status = RunStatus::Pending;
    crate::db::workflows::insert_run(&conn, &r).unwrap();
    assert!(crate::db::workflows::has_running_run(&conn).unwrap());
}

#[test]
fn has_running_run_false_when_only_terminal() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    for (id, status) in [
        ("r1", RunStatus::Success),
        ("r2", RunStatus::Failed),
        ("r3", RunStatus::Cancelled),
    ] {
        let mut r = sample_run(id, "w1");
        r.status = status;
        crate::db::workflows::insert_run(&conn, &r).unwrap();
    }
    // Even with 3 finished runs, there's nothing to defer host-sync for.
    assert!(!crate::db::workflows::has_running_run(&conn).unwrap());
}

#[test]
fn workflow_runs_delete_all() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r2", "w1")).unwrap();

    crate::db::workflows::delete_all_runs(&conn, "w1").unwrap();
    let runs = crate::db::workflows::list_runs(&conn, "w1").unwrap();
    assert!(runs.is_empty());
}

// ─── Batch runs (Phase 1b) ───────────────────────────────────────────────

/// Build a sample batch run. Caller must insert the placeholder workflow
/// first (or use `insert_batch_run_with_placeholder` below).
fn sample_batch_run(id: &str, qp_id: &str, total: u32) -> WorkflowRun {
    let now = Utc::now();
    WorkflowRun {
        workflow_revision: None,
        outcome: None,
        id: id.into(),
        workflow_id: format!("qp:{}", qp_id),
        status: RunStatus::Running,
        trigger_context: None,
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "batch".into(),
        batch_total: total,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: Some(format!("Cadrage — {}", id)),
        parent_run_id: None,
        state: ::std::collections::HashMap::new(),
        produced_branches: vec![],
        concurrency_key: None,
        triggered_by_run_id: None,
        relaunched_from_run_id: None,
        relaunched_as_run_id: None,
        project_id: None,
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    }
}

/// Insert a batch run with its placeholder workflow in one shot.
fn insert_batch_run_with_placeholder(
    conn: &rusqlite::Connection,
    id: &str,
    qp_id: &str,
    total: u32,
) {
    crate::db::workflows::ensure_batch_placeholder_workflow(conn, qp_id, "TestQP", None).unwrap();
    let run = sample_batch_run(id, qp_id, total);
    crate::db::workflows::insert_run(conn, &run).unwrap();
}

#[test]
fn batch_run_persists_fields() {
    let conn = test_db();
    insert_batch_run_with_placeholder(&conn, "br1", "qp-br1", 5);
    let loaded = crate::db::workflows::get_run(&conn, "br1")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.run_type, "batch");
    assert_eq!(loaded.batch_total, 5);
    assert_eq!(loaded.batch_completed, 0);
    assert_eq!(loaded.batch_failed, 0);
    assert_eq!(loaded.batch_name.as_deref(), Some("Cadrage — br1"));
}

#[test]
fn batch_placeholder_workflow_is_hidden_from_list() {
    let conn = test_db();
    // Insert a real workflow AND a batch placeholder
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("real-wf")).unwrap();
    crate::db::workflows::ensure_batch_placeholder_workflow(&conn, "qp-test", "TestQP", None)
        .unwrap();
    // Placeholder is in the DB but filtered out of list_workflows
    let visible = crate::db::workflows::list_workflows(&conn).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, "real-wf");
    // But get_workflow can still fetch it by id if needed (placeholder row exists)
}

#[test]
fn batch_placeholder_is_idempotent() {
    let conn = test_db();
    crate::db::workflows::ensure_batch_placeholder_workflow(&conn, "qp-x", "X", None).unwrap();
    // Second call must not error — INSERT OR IGNORE
    crate::db::workflows::ensure_batch_placeholder_workflow(&conn, "qp-x", "X", None).unwrap();
}

#[test]
fn batch_progress_increments_success_counter() {
    let conn = test_db();
    insert_batch_run_with_placeholder(&conn, "br2", "qp-br2", 3);

    // First child succeeds — not final yet
    let updated = crate::db::workflows::increment_batch_progress(&conn, "br2", true).unwrap();
    let updated = updated.unwrap();
    assert_eq!(updated.batch_completed, 1);
    assert_eq!(updated.batch_failed, 0);
    assert_eq!(updated.status, RunStatus::Running);

    // Second child succeeds
    let updated = crate::db::workflows::increment_batch_progress(&conn, "br2", true)
        .unwrap()
        .unwrap();
    assert_eq!(updated.batch_completed, 2);
    assert_eq!(updated.status, RunStatus::Running);

    // Third (last) child succeeds → run is marked Success and finished
    let final_run = crate::db::workflows::increment_batch_progress(&conn, "br2", true)
        .unwrap()
        .unwrap();
    assert_eq!(final_run.batch_completed, 3);
    assert_eq!(final_run.status, RunStatus::Success);
    assert!(final_run.finished_at.is_some());
}

#[test]
fn batch_progress_marks_failed_if_all_children_fail() {
    let conn = test_db();
    insert_batch_run_with_placeholder(&conn, "br3", "qp-br3", 2);

    crate::db::workflows::increment_batch_progress(&conn, "br3", false).unwrap();
    let final_run = crate::db::workflows::increment_batch_progress(&conn, "br3", false)
        .unwrap()
        .unwrap();
    assert_eq!(final_run.batch_failed, 2);
    assert_eq!(final_run.batch_completed, 0);
    // At least one success is needed to mark Success — otherwise Failed
    assert_eq!(final_run.status, RunStatus::Failed);
    assert!(final_run.finished_at.is_some());
}

#[test]
fn batch_progress_marks_partial_when_successes_and_failures_mix() {
    let conn = test_db();
    insert_batch_run_with_placeholder(&conn, "br4", "qp-br4", 3);

    crate::db::workflows::increment_batch_progress(&conn, "br4", false).unwrap();
    crate::db::workflows::increment_batch_progress(&conn, "br4", true).unwrap();
    let final_run = crate::db::workflows::increment_batch_progress(&conn, "br4", false)
        .unwrap()
        .unwrap();
    assert_eq!(final_run.batch_completed, 1);
    assert_eq!(final_run.batch_failed, 2);
    assert_eq!(final_run.status, RunStatus::Partial);
}

#[test]
fn batch_progress_exposes_four_successes_one_error_and_one_missing_response() {
    use crate::db::workflows::{increment_batch_progress_with_outcome, BatchChildOutcome};

    let conn = test_db();
    insert_batch_run_with_placeholder(&conn, "br-4-1-1", "qp-br-4-1-1", 6);

    for _ in 0..4 {
        increment_batch_progress_with_outcome(&conn, "br-4-1-1", BatchChildOutcome::Success)
            .unwrap();
    }
    increment_batch_progress_with_outcome(&conn, "br-4-1-1", BatchChildOutcome::Failed).unwrap();
    let final_run =
        increment_batch_progress_with_outcome(&conn, "br-4-1-1", BatchChildOutcome::NoResponse)
            .unwrap()
            .unwrap();

    assert_eq!(final_run.status, RunStatus::Partial);
    assert_eq!(final_run.batch_completed, 4);
    assert_eq!(final_run.batch_failed, 2);
    assert_eq!(final_run.batch_no_response, 1);

    let summary = crate::db::workflows::list_batch_run_summaries(&conn)
        .unwrap()
        .into_iter()
        .find(|summary| summary.run_id == "br-4-1-1")
        .unwrap();
    assert_eq!(summary.status, RunStatus::Partial);
    assert_eq!(summary.batch_completed, 4);
    assert_eq!(summary.batch_failed, 2);
    assert_eq!(summary.batch_no_response, 1);
}

#[test]
fn batch_progress_ignores_linear_runs() {
    let conn = test_db();
    // A plain linear run — increment_batch_progress must be a no-op on it
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("lr1", "w1")).unwrap();
    let result = crate::db::workflows::increment_batch_progress(&conn, "lr1", true).unwrap();
    // The UPDATE is guarded on run_type = 'batch' so nothing was written,
    // and the helper returns None early once it loads the run and sees
    // it's not a batch. The caller treats None as "no-op, no broadcast".
    assert!(
        result.is_none(),
        "linear runs must be skipped by batch progress helper"
    );
    // Verify the linear run is untouched in DB
    let unchanged = crate::db::workflows::get_run(&conn, "lr1")
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.batch_completed, 0);
    assert_eq!(unchanged.status, RunStatus::Running);
}

#[test]
fn workflow_get_last_run() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r2", "w1")).unwrap();

    let last = crate::db::workflows::get_last_run(&conn, "w1").unwrap();
    assert!(last.is_some());
}

// ─── Tracker processed ──────────────────────────────────────────────────

#[test]
fn tracker_issue_processed() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();

    assert!(!crate::db::workflows::is_issue_processed(&conn, "w1", "issue-1").unwrap());

    crate::db::workflows::mark_issue_processed(&conn, "w1", "issue-1").unwrap();
    assert!(crate::db::workflows::is_issue_processed(&conn, "w1", "issue-1").unwrap());

    // Marking again should not fail (INSERT OR IGNORE)
    crate::db::workflows::mark_issue_processed(&conn, "w1", "issue-1").unwrap();
}

// ═══════════════════════════════════════════════════════════════════════════
// Batch / Performance functions
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn projects_get_names_batch() {
    let conn = test_db();
    crate::db::projects::insert_project(&conn, &sample_project("p1", "Alpha")).unwrap();
    crate::db::projects::insert_project(&conn, &sample_project("p2", "Beta")).unwrap();

    let names = crate::db::projects::get_project_names(&conn).unwrap();
    assert_eq!(names.len(), 2);
    assert_eq!(names.get("p1").unwrap(), "Alpha");
    assert_eq!(names.get("p2").unwrap(), "Beta");
}

#[test]
fn projects_get_names_empty() {
    let conn = test_db();
    let names = crate::db::projects::get_project_names(&conn).unwrap();
    assert!(names.is_empty());
}

#[test]
fn discussions_list_does_not_load_messages() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m1", MessageRole::User))
        .unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m2", MessageRole::Agent))
        .unwrap();

    let discussions = crate::db::discussions::list_discussions(&conn).unwrap();
    assert_eq!(discussions.len(), 1);
    assert_eq!(
        discussions[0].messages.len(),
        0,
        "list_discussions should not load messages"
    );
}

#[test]
fn discussions_list_with_messages_batch_loads() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d1", None)).unwrap();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("d2", None)).unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m1", MessageRole::User))
        .unwrap();
    crate::db::discussions::insert_message(&conn, "d1", &sample_message("m2", MessageRole::Agent))
        .unwrap();
    crate::db::discussions::insert_message(&conn, "d2", &sample_message("m3", MessageRole::User))
        .unwrap();

    let discussions = crate::db::discussions::list_discussions_with_messages(&conn).unwrap();
    assert_eq!(discussions.len(), 2);

    let d1 = discussions.iter().find(|d| d.id == "d1").unwrap();
    let d2 = discussions.iter().find(|d| d.id == "d2").unwrap();
    assert_eq!(d1.messages.len(), 2);
    assert_eq!(d2.messages.len(), 1);
}

#[test]
fn a_removed_worktree_is_forgotten_by_its_finished_sharers_only() {
    // KT-984 — a sub-workflow child shares its parent's worktree path.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let path = "/repo/.kronn/worktrees/gone-é";
    for (id, status) in [
        ("owner", RunStatus::Success),
        ("child", RunStatus::Failed),
        ("interrupted", RunStatus::Interrupted),
        ("waiting", RunStatus::WaitingApproval),
    ] {
        let mut run = sample_run(id, "w1");
        run.status = status;
        run.workspace_path = Some(path.into());
        crate::db::workflows::insert_run(&conn, &run).unwrap();
    }
    assert_eq!(
        crate::db::workflows::forget_removed_workspace(&conn, path).unwrap(),
        2
    );
    let kept = |id: &str| {
        crate::db::workflows::get_run(&conn, id)
            .unwrap()
            .unwrap()
            .workspace_path
            .is_some()
    };
    assert!(!kept("owner") && !kept("child"));
    assert!(kept("interrupted") && kept("waiting"));
}

#[test]
fn workflow_delete_is_blocked_by_live_paused_or_resumable_runs() {
    // WF-9 — the delete cascades to the run rows a runner or a worktree
    // still depends on.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let blocking = |conn: &Connection| {
        crate::db::workflows::runs_blocking_workflow_delete(conn, "w1").unwrap()
    };
    assert_eq!(blocking(&conn), 0);
    let mut finished = sample_run("done", "w1");
    finished.status = RunStatus::Success;
    finished.workspace_path = Some("/repo/.kronn/worktrees/done".into());
    crate::db::workflows::insert_run(&conn, &finished).unwrap();
    let mut interrupted_clean = sample_run("interrupted-clean", "w1");
    interrupted_clean.status = RunStatus::Interrupted;
    crate::db::workflows::insert_run(&conn, &interrupted_clean).unwrap();
    assert_eq!(
        blocking(&conn),
        0,
        "finished runs and clean interruptions do not block"
    );

    let worktree = std::env::temp_dir();
    for (id, status, workspace) in [
        ("running", RunStatus::Running, None),
        ("pending", RunStatus::Pending, None),
        ("waiting", RunStatus::WaitingApproval, None),
        (
            "interrupted",
            RunStatus::Interrupted,
            Some(worktree.display().to_string()),
        ),
        (
            "interrupted-gone",
            RunStatus::Interrupted,
            Some("/repo/.kronn/worktrees/removed-since".to_string()),
        ),
    ] {
        let mut run = sample_run(id, "w1");
        run.status = status;
        run.workspace_path = workspace;
        crate::db::workflows::insert_run(&conn, &run).unwrap();
    }
    // The interruption whose worktree is gone does not block.
    assert_eq!(blocking(&conn), 4);
}

#[test]
fn workflow_get_last_runs_all_batch() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w2")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r1", "w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r2", "w1")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("r3", "w2")).unwrap();

    let last_runs = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(last_runs.len(), 2);
    assert!(last_runs.contains_key("w1"));
    assert!(last_runs.contains_key("w2"));
    assert_eq!(last_runs.get("w2").unwrap().id, "r3");
}

#[test]
fn workflow_get_last_runs_all_empty() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("w1")).unwrap();
    let last_runs = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert!(last_runs.is_empty());
}

#[test]
fn workflow_latest_run_aggregation_does_not_read_run_payload_pages() {
    let conn = test_db();
    let mut statement = conn
        .prepare("EXPLAIN QUERY PLAN SELECT workflow_id, MAX(started_at) FROM workflow_runs GROUP BY workflow_id")
        .unwrap();
    let plan: Vec<String> = statement
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        plan.iter().any(|detail| detail.contains("USING COVERING INDEX")),
        "latest-run aggregation must stay on index pages rather than visiting every payload row: {plan:?}"
    );
    assert!(!plan.iter().any(|detail| detail.contains("TEMP B-TREE")));
}

#[test]
fn workflow_list_last_runs_never_read_run_payloads() {
    // KT-1019 — the list showed five scalars yet rebuilt every latest
    // step_results_json with json_each; all five sit after the payload.
    let conn = test_db();
    let plan = super::query_plan(&conn, crate::db::workflows::LAST_RUN_SUMMARIES_SQL);
    assert!(
        super::table_reads_outside_index(&plan, &["wr", "workflow_runs"]).is_empty(),
        "the last-run summaries must be answered from an index: {plan:?}"
    );
    assert!(
        plan.iter()
            .any(|line| line.contains("idx_workflow_runs_summary")),
        "{plan:?}"
    );
    assert!(!crate::db::workflows::LAST_RUN_SUMMARIES_SQL.contains("json_each"));
}

#[test]
fn bridge_visible_last_runs_use_the_project_index() {
    // KT-1050 — a bridge token's list filtered by project with no index on
    // project_id, so it walked every run, step payload included.
    let conn = test_db();
    let plan = super::query_plan(&conn, crate::db::workflows::LAST_RUN_SUMMARIES_VISIBLE_SQL);
    assert!(
        !plan
            .iter()
            .any(|line| line.starts_with("SCAN wr") || line.starts_with("SCAN workflow_runs")),
        "{plan:?}"
    );
    // Every read outside an index is the primary-key lookup of the caller's
    // own run: one row, never a walk.
    let outside = super::table_reads_outside_index(&plan, &["wr", "workflow_runs"]);
    assert!(
        outside
            .iter()
            .all(|line| line.contains("sqlite_autoindex_workflow_runs_1 (id=?)")),
        "{plan:?}"
    );
    assert_eq!(
        plan.iter()
            .filter(|line| line
                .contains("COVERING INDEX idx_workflow_runs_project_summary (project_id=?)"))
            .count(),
        2,
        "both the aggregate and the outer read use the covering index: {plan:?}"
    );
}

#[test]
fn table_reads_outside_index_flags_a_payload_walk() {
    // The guard above must be able to fail: a column outside every index.
    let conn = test_db();
    let plan = super::query_plan(
        &conn,
        "SELECT SUM(LENGTH(step_results_json)) FROM workflow_runs",
    );
    assert_eq!(
        super::table_reads_outside_index(&plan, &["workflow_runs"]).len(),
        1,
        "{plan:?}"
    );
}

#[test]
fn batch_run_listing_finds_batches_through_the_run_type_index() {
    // KT-983 — run_type sits after the large step payload; without this index
    // the listing walks every payload page (20-40 s on a 10 GB base).
    let conn = test_db();
    let mut statement = conn
        .prepare("EXPLAIN QUERY PLAN SELECT id FROM workflow_runs WHERE run_type = 'batch' ORDER BY started_at DESC")
        .unwrap();
    let plan: Vec<String> = statement
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("idx_workflow_runs_type_started")),
        "batch listing must use the run_type index: {plan:?}"
    );
    assert!(!plan.iter().any(|detail| detail.contains("TEMP B-TREE")));
}

#[test]
fn workflow_latest_run_index_upgrade_preserves_existing_runs_and_ties() {
    let conn = Connection::open_in_memory().unwrap();
    migrations::run_through(&conn, "189_artifact_message_origin").unwrap();
    let start = Utc.with_ymd_and_hms(2026, 9, 24, 8, 0, 0).unwrap();
    // Rows written with the 189 schema: today's insert helpers name later columns.
    for id in ["latest-wf", "without-runs", "qp:latest-batch"] {
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES (?1, ?1, '\"Manual\"', '[]', ?2, ?2)",
            rusqlite::params![id, start.to_rfc3339()],
        )
        .unwrap();
    }
    for (id, workflow_id, minute) in [
        ("earlier", "latest-wf", 0),
        ("latest-a", "latest-wf", 1),
        ("latest-b", "latest-wf", 1),
        ("batch", "qp:latest-batch", 0),
    ] {
        conn.execute(
            "INSERT INTO workflow_runs (id, workflow_id, status, step_results_json, tokens_used, started_at, run_type)
             VALUES (?1, ?2, 'Success', ?3, 123, ?4, 'linear')",
            rusqlite::params![
                id,
                workflow_id,
                format!(r#"[{{"step_name":"{id}","status":"Success","output":"kept","tokens_used":1,"duration_ms":1}}]"#),
                (start + chrono::Duration::minutes(minute)).to_rfc3339(),
            ],
        )
        .unwrap();
    }
    let saved = |conn: &Connection| -> Vec<(String, String)> {
        conn.prepare("SELECT id, step_results_json FROM workflow_runs ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let before = saved(&conn);
    migrations::run(&conn).unwrap();
    migrations::run(&conn).unwrap();
    assert_eq!(saved(&conn), before);
    let indexed: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'index' AND name = 'idx_workflow_runs_workflow_started')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(indexed, "the upgrade must create the latest-run index");
    let latest = crate::db::workflows::get_last_run_summaries(&conn).unwrap();
    assert_eq!(latest.len(), 2);
    assert!(!latest.contains_key("without-runs"));
    assert_eq!(latest["qp:latest-batch"].id, "batch");
    let retained = &latest["latest-wf"];
    assert!(matches!(retained.id.as_str(), "latest-a" | "latest-b"));
    assert_eq!(retained.started_at, start + chrono::Duration::minutes(1));
    assert_eq!(retained.tokens_used, 123);
}

// ═══════════════════════════════════════════════════════════════════════════
// Phase 2 — batch workflows chained from a linear workflow run
// ═══════════════════════════════════════════════════════════════════════════

/// Build a test QuickPrompt with a single `{{ticket}}` variable.
fn sample_qp_for_batch(id: &str) -> QuickPrompt {
    let now = Utc::now();
    QuickPrompt {
        id: id.into(),
        pinned: false,
        name: format!("BatchQP {}", id),
        icon: "🎯".into(),
        prompt_template: "Analyse le ticket {{ticket}} en profondeur".into(),
        variables: vec![crate::models::PromptVariable {
            name: "ticket".into(),
            label: "Ticket".into(),
            placeholder: "EW-123".into(),
            description: None,
            required: true,
            pattern: None,
            source: Default::default(),
            source_ref: None,
            allow_manual_override: false,
            control: None,
        }],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: crate::models::ModelTier::Default,
        agent_settings: None,
        description: "Test QP for batch chaining".into(),
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn create_batch_run_pure_fn_roundtrip_toplevel() {
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-pure-1");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-100".into(),

                    prompt: "Analyse le ticket EW-100 en profondeur".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-101".into(),

                    prompt: "Analyse le ticket EW-101 en profondeur".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-102".into(),

                    prompt: "Analyse le ticket EW-102 en profondeur".into(),

                    agent_override: None,
                },
            ],
            batch_name: Some("Cadrage hebdo".into()),
            project_id: None,
            parent_run_id: None, // top-level batch, no parent
            author_pseudo: Some("TestUser".into()),
            author_avatar_email: Some("test@example.com".into()),
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    assert_eq!(outcome.batch_total, 3);
    assert_eq!(outcome.discussion_ids.len(), 3);

    // Run is persisted with parent_run_id = None
    let run = crate::db::workflows::get_run(&conn, &outcome.run_id)
        .unwrap()
        .unwrap();
    assert_eq!(run.run_type, "batch");
    assert_eq!(run.batch_total, 3);
    assert_eq!(run.batch_name.as_deref(), Some("Cadrage hebdo"));
    assert_eq!(run.parent_run_id, None);
    assert_eq!(run.status, RunStatus::Running);
    assert_eq!(
        run.trigger_context
            .as_ref()
            .and_then(|value| value["quick_prompt_version"].as_u64()),
        Some(1)
    );

    // All three child discussions exist and link back via workflow_run_id
    for (i, disc_id) in outcome.discussion_ids.iter().enumerate() {
        let disc = crate::db::discussions::get_discussion(&conn, disc_id)
            .unwrap()
            .unwrap();
        assert_eq!(disc.workflow_run_id.as_ref(), Some(&outcome.run_id));
        assert_eq!(disc.title, format!("EW-{}", 100 + i));
        assert_eq!(disc.messages.len(), 1);
        assert_eq!(
            disc.messages[0].content,
            format!("Analyse le ticket EW-{} en profondeur", 100 + i)
        );
        assert_eq!(disc.messages[0].author_pseudo.as_deref(), Some("TestUser"));
        let dispatch = crate::db::agent_dispatch::find_active_for_discussion(&conn, disc_id)
            .unwrap()
            .expect("batch child owns a durable dispatch job");
        assert_eq!(dispatch.trigger_message_id, disc.messages[0].id);
        assert_eq!(dispatch.group_id.as_deref(), Some(outcome.run_id.as_str()));
        assert_eq!(
            dispatch.status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
        assert!(disc.awaiting_agent);
    }
}

#[test]
fn assigned_batch_identity_persists_template_without_resolved_secret() {
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-secret-template");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let discussion_id = "disc-secret-template".to_string();
    let outcome = crate::db::batch_launch::create_batch_run_with_identities(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "secret-safe".into(),
                prompt: "Analyse {{ticket}} en profondeur".into(),
                agent_override: None,
            }],
            batch_name: Some("secret-safe".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: vec![],
            base_branch: None,
            chain_batch_items: vec![],
            group_concurrency_limit: None,
        },
        Some("run-secret-template".into()),
        std::slice::from_ref(&discussion_id),
    )
    .unwrap();
    assert_eq!(outcome.run_id, "run-secret-template");
    assert_eq!(outcome.discussion_ids, vec![discussion_id.clone()]);
    let stored: String = conn
        .query_row(
            "SELECT content FROM messages WHERE discussion_id=?1 AND role='User'",
            [&discussion_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, "Analyse {{ticket}} en profondeur");
    assert!(!stored.contains("small-secret"));
}

/// A comparison target must not inherit an incompatible Quick Prompt connection.
#[test]
fn an_http_quick_prompt_compared_on_other_agents_sends_them_no_connection() {
    let conn = test_db();
    for (id, alias) in [("conn-openrouter", "router"), ("conn-litellm", "litellm")] {
        conn.execute(
            "INSERT INTO external_api_connections (
                id, display_name, mention_alias, endpoint, credential_slug, origin_preset,
                economy_model, default_model, reasoning_model
             ) VALUES (?1, ?2, ?2, 'https://example.test/api', ?1, 'open_router',
                       'eco', 'default', 'reasoning')",
            rusqlite::params![id, alias],
        )
        .unwrap();
    }
    let mut qp = sample_qp_for_batch("qp-http-compare");
    qp.agent = crate::models::AgentType::Custom;
    qp.connection_id = Some("conn-openrouter".into());
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let target = |agent: crate::models::AgentType, connection: Option<&str>| {
        crate::db::batch_launch::BatchAgentOverride {
            agent,
            tier: crate::models::ModelTier::Default,
            connection_id: connection.map(str::to_string),
            model: None,
        }
    };
    let item =
        |title: &str, agent_override: Option<crate::db::batch_launch::BatchAgentOverride>| {
            crate::db::batch_launch::BatchItemInput {
                title: title.into(),
                prompt: "same prompt".into(),
                agent_override,
            }
        };

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                item(
                    "OpenRouter",
                    Some(target(
                        crate::models::AgentType::Custom,
                        Some("conn-openrouter"),
                    )),
                ),
                item(
                    "Claude Code",
                    Some(target(crate::models::AgentType::ClaudeCode, None)),
                ),
                item(
                    "Ollama",
                    Some(target(crate::models::AgentType::Ollama, None)),
                ),
                item(
                    "Another connection",
                    Some(target(
                        crate::models::AgentType::Custom,
                        Some("conn-litellm"),
                    )),
                ),
                item("Classic batch", None),
            ],
            batch_name: Some("Compare".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    let expected = [
        Some("conn-openrouter"),
        None,
        None,
        Some("conn-litellm"),
        // No target of its own: the classic batch runs the QP's agent, so it
        // keeps the QP's connection.
        Some("conn-openrouter"),
    ];
    for (index, wanted) in expected.iter().enumerate() {
        let disc_id = &outcome.discussion_ids[index];
        let disc = crate::db::discussions::get_discussion(&conn, disc_id)
            .unwrap()
            .unwrap();
        assert_eq!(disc.connection_id.as_deref(), *wanted, "discussion {index}");
        let dispatch = crate::db::agent_dispatch::find_active_for_discussion(&conn, disc_id)
            .unwrap()
            .expect("a dispatch job");
        assert_eq!(
            dispatch.connection_id.as_deref(),
            *wanted,
            "dispatch of item {index} must carry the target's connection, not the QP's"
        );
    }
}

#[test]
fn the_target_decides_which_connection_a_batch_item_runs_through() {
    use crate::db::batch_launch::{connection_for_batch_item, BatchAgentOverride};
    use crate::models::{AgentType, ModelTier};
    let target = |agent: AgentType, connection: Option<&str>| BatchAgentOverride {
        agent,
        tier: ModelTier::Default,
        connection_id: connection.map(str::to_string),
        model: None,
    };
    let qp_agent = AgentType::Custom;
    let qp_connection = Some("conn-openrouter");

    // A classic batch runs the QP itself: it keeps the QP's connection.
    assert_eq!(
        connection_for_batch_item(&qp_agent, qp_connection, None).as_deref(),
        Some("conn-openrouter")
    );
    // A row naming its own connection uses it.
    assert_eq!(
        connection_for_batch_item(
            &qp_agent,
            qp_connection,
            Some(&target(AgentType::Custom, Some("conn-litellm")))
        )
        .as_deref(),
        Some("conn-litellm")
    );
    // A row on the QP's own agent with no connection of its own inherits it.
    assert_eq!(
        connection_for_batch_item(
            &qp_agent,
            qp_connection,
            Some(&target(AgentType::Custom, None))
        )
        .as_deref(),
        Some("conn-openrouter")
    );
    // A row on another agent gets none: this is what used to be refused.
    for agent in [AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama] {
        assert_eq!(
            connection_for_batch_item(&qp_agent, qp_connection, Some(&target(agent.clone(), None))),
            None,
            "{agent:?}"
        );
    }
}

#[test]
fn create_batch_run_persists_each_compare_target_tier() {
    let conn = test_db();
    let mut qp = sample_qp_for_batch("qp-compare-tier");
    qp.agent_settings = Some(crate::models::AgentSettings {
        fallback: None,
        tools: None,
        model: Some("claude-provider-only-model".into()),
        tier: Some(crate::models::ModelTier::Default),
        reasoning_effort: None,
        max_tokens: None,
        connection_id: None,
        owner_browser: None,
        edit_files: None,
    });
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let target = |tier: crate::models::ModelTier| crate::db::batch_launch::BatchAgentOverride {
        agent: crate::models::AgentType::Codex,
        tier,
        connection_id: None,
        model: Some(
            match tier {
                crate::models::ModelTier::Default => "gpt-default",
                crate::models::ModelTier::Reasoning => "gpt-reasoning",
                crate::models::ModelTier::Economy => "gpt-economy",
            }
            .into(),
        ),
    };

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "Codex default".into(),
                    prompt: "same prompt".into(),
                    agent_override: Some(target(crate::models::ModelTier::Default)),
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "Codex reasoning".into(),
                    prompt: "same prompt".into(),
                    agent_override: Some(target(crate::models::ModelTier::Reasoning)),
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "Classic QP batch".into(),
                    prompt: "classic prompt".into(),
                    agent_override: None,
                },
            ],
            batch_name: Some("Model comparison".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    let default_disc = crate::db::discussions::get_discussion(&conn, &outcome.discussion_ids[0])
        .unwrap()
        .unwrap();
    let reasoning_disc = crate::db::discussions::get_discussion(&conn, &outcome.discussion_ids[1])
        .unwrap()
        .unwrap();
    let classic_disc = crate::db::discussions::get_discussion(&conn, &outcome.discussion_ids[2])
        .unwrap()
        .unwrap();
    assert_eq!(default_disc.agent, crate::models::AgentType::Codex);
    assert_eq!(default_disc.tier, crate::models::ModelTier::Default);
    assert_eq!(default_disc.model.as_deref(), Some("gpt-default"));
    assert_eq!(reasoning_disc.agent, crate::models::AgentType::Codex);
    assert_eq!(reasoning_disc.tier, crate::models::ModelTier::Reasoning);
    assert_eq!(reasoning_disc.model.as_deref(), Some("gpt-reasoning"));
    let default_targets =
        crate::db::discussions::list_message_targets(&conn, &default_disc.messages[0].id).unwrap();
    assert_eq!(default_targets.len(), 1);
    assert_eq!(
        default_targets[0].agent_type,
        crate::models::AgentType::Codex
    );
    assert_eq!(
        default_targets[0].tier,
        Some(crate::models::ModelTier::Default)
    );
    assert_eq!(classic_disc.agent, crate::models::AgentType::ClaudeCode);
    assert_eq!(
        classic_disc.model.as_deref(),
        Some("claude-provider-only-model")
    );
}

#[test]
fn retry_batch_run_preserves_target_intent_but_resolves_the_current_http_model() {
    let conn = test_db();
    conn.execute(
        "INSERT INTO external_api_connections (
            id, display_name, mention_alias, endpoint, credential_slug, origin_preset,
            economy_model, default_model, reasoning_model
         ) VALUES (
            'router-retry', 'OpenRouter', 'openrouter-retry', 'https://openrouter.ai/api',
            'router-retry', 'open_router', 'eco-old', 'default-old', 'reasoning-old'
         )",
        [],
    )
    .unwrap();
    let qp = sample_qp_for_batch("qp-retry-targets");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let original = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "Translate · OpenRouter · reasoning".into(),
                prompt: "Translate this exact prompt".into(),
                agent_override: Some(crate::db::batch_launch::BatchAgentOverride {
                    agent: crate::models::AgentType::Custom,
                    tier: crate::models::ModelTier::Reasoning,
                    connection_id: Some("router-retry".into()),
                    model: Some("reasoning-old".into()),
                }),
            }],
            batch_name: Some("🤝 Original comparison".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    let original_discussion =
        crate::db::discussions::get_discussion(&conn, &original.discussion_ids[0])
            .unwrap()
            .unwrap();
    // Simulate a run created before message_targets persisted connections: the
    // completed dispatch job remains the historical routing authority.
    conn.execute(
        "DELETE FROM message_targets WHERE message_id = ?1",
        [&original_discussion.messages[0].id],
    )
    .unwrap();
    conn.execute(
        "UPDATE external_api_connections
         SET reasoning_model = 'reasoning-current'
         WHERE id = 'router-retry'",
        [],
    )
    .unwrap();

    let retried =
        crate::db::batch_launch::retry_batch_run(&conn, &original.run_id, None, None).unwrap();
    let retry_discussion =
        crate::db::discussions::get_discussion(&conn, &retried.discussion_ids[0])
            .unwrap()
            .unwrap();
    assert_eq!(retry_discussion.agent, crate::models::AgentType::Custom);
    assert_eq!(retry_discussion.tier, crate::models::ModelTier::Reasoning);
    assert_eq!(retry_discussion.model.as_deref(), Some("reasoning-current"));
    assert_eq!(
        retry_discussion.messages[0].content,
        "Translate this exact prompt"
    );
    let targets =
        crate::db::discussions::list_message_targets(&conn, &retry_discussion.messages[0].id)
            .unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].connection_id.as_deref(), Some("router-retry"));
    assert_eq!(targets[0].tier, Some(crate::models::ModelTier::Reasoning));
    let dispatch =
        crate::db::agent_dispatch::find_active_for_discussion(&conn, &retry_discussion.id)
            .unwrap()
            .unwrap();
    assert_eq!(dispatch.connection_id.as_deref(), Some("router-retry"));
}

#[test]
fn compare_human_and_ai_scores_are_persisted_independently() {
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-compare-quality");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "Codex".into(),
                prompt: "same prompt".into(),
                agent_override: Some(crate::db::batch_launch::BatchAgentOverride {
                    agent: crate::models::AgentType::Codex,
                    tier: crate::models::ModelTier::Default,
                    connection_id: None,
                    model: None,
                }),
            }],
            batch_name: Some("Quality comparison".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    let discussion_id = &outcome.discussion_ids[0];

    crate::db::compare::set_manual_score(&conn, &outcome.run_id, discussion_id, Some(5)).unwrap();
    assert!(!crate::db::compare::is_judge_discussion(&conn, discussion_id).unwrap());
    conn.execute(
        "INSERT INTO batch_compare_judge_runs
         (id, run_id, judge_discussion_id, judge_agent_json, judge_tier_json, rubric_version,
          labels_json, status, started_at)
         VALUES ('judge-1', ?1, ?2, '\"Codex\"', '\"reasoning\"',
                'compare-quality-v2', ?3, 'Running', ?4)",
        rusqlite::params![
            outcome.run_id,
            discussion_id,
            serde_json::to_string(&vec![crate::db::compare::CompareJudgeLabel {
                label: "A".into(),
                discussion_id: discussion_id.clone(),
            }])
            .unwrap(),
            chrono::Utc::now().to_rfc3339(),
        ],
    )
    .unwrap();
    assert!(crate::db::compare::is_judge_discussion(&conn, discussion_id).unwrap());
    crate::db::compare::finalize_judge_run(
        &conn,
        "judge-1",
        &[crate::db::compare::CompareAiVerdictInput {
            discussion_id: discussion_id.clone(),
            score: 2,
            confidence: 0.75,
            positives: vec!["factuel".into()],
            negatives: vec!["incomplet".into()],
            contract_violations: vec![],
        }],
        &crate::models::BatchComparePromptReview {
            worth_improving: true,
            strengths: vec!["cadré".into()],
            weaknesses: vec![crate::models::BatchComparePromptFinding {
                text: "format ambigu".into(),
                affects: crate::models::BatchComparePromptImpact::All,
            }],
            recommendations: vec![crate::models::BatchComparePromptFinding {
                text: "imposer le schéma".into(),
                affects: crate::models::BatchComparePromptImpact::All,
            }],
        },
        321,
        Some(1_250),
        Some("gpt-test"),
    )
    .unwrap();

    crate::db::compare::set_manual_score(&conn, &outcome.run_id, discussion_id, Some(4)).unwrap();
    let details = crate::db::compare::compare_details(&conn, &outcome.run_id).unwrap();
    assert_eq!(details.evaluations[0].manual_score, Some(4));
    let ai = details.evaluations[0].ai.as_ref().expect("AI score");
    assert_eq!(ai.score, 2);
    assert_eq!(ai.judge_tokens_used, Some(321));
    assert_eq!(ai.judge_model.as_deref(), Some("gpt-test"));
    assert!(details
        .latest_judge_run
        .and_then(|run| run.prompt_review)
        .is_some_and(|review| review.worth_improving));

    conn.execute(
        "UPDATE batch_compare_judge_runs
         SET rubric_version = 'compare-quality-v1', prompt_review_json = NULL
         WHERE id = 'judge-1'",
        [],
    )
    .unwrap();
    let legacy = crate::db::compare::compare_details(&conn, &outcome.run_id).unwrap();
    let legacy_judge = legacy
        .latest_judge_run
        .expect("legacy judge remains readable");
    assert_eq!(legacy_judge.rubric_version, "compare-quality-v1");
    assert!(legacy_judge.prompt_review.is_none());
}

#[test]
fn create_batch_run_chained_from_linear_parent() {
    let conn = test_db();

    // 1. Create a real linear workflow and run it (the would-be parent)
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("linear-wf")).unwrap();
    let parent = sample_run("parent-linear-1", "linear-wf");
    crate::db::workflows::insert_run(&conn, &parent).unwrap();

    // 2. Insert a QP and call create_batch_run with parent_run_id = Some(...)
    let qp = sample_qp_for_batch("qp-chained");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-200".into(),

                    prompt: "rendered prompt A".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-201".into(),

                    prompt: "rendered prompt B".into(),

                    agent_override: None,
                },
            ],
            batch_name: Some("Chained batch".into()),
            project_id: None,
            parent_run_id: Some("parent-linear-1".into()),
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    // 3. The child batch run persists parent_run_id back to the linear parent
    let child = crate::db::workflows::get_run(&conn, &outcome.run_id)
        .unwrap()
        .unwrap();
    assert_eq!(child.parent_run_id.as_deref(), Some("parent-linear-1"));
    assert_eq!(child.run_type, "batch");
    assert_eq!(child.batch_total, 2);

    // 4. The linear parent is untouched (still Running, no batch_total)
    let parent_reloaded = crate::db::workflows::get_run(&conn, "parent-linear-1")
        .unwrap()
        .unwrap();
    assert_eq!(parent_reloaded.run_type, "linear");
    assert_eq!(parent_reloaded.batch_total, 0);
    assert_eq!(parent_reloaded.parent_run_id, None);
}

#[test]
fn partial_response_set_then_recover_inserts_agent_message() {
    // Simulates: agent runs → checkpoints partial → backend dies →
    // boot scan calls recover_partial_responses → user sees a saved Agent
    // message with the "interrupted" footer.
    let conn = test_db();

    // Create a discussion with a user message
    let now = chrono::Utc::now();
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "disc-pr-1".into(),
        project_id: None,
        title: "Test".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        model: None,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::discussions::insert_discussion(&conn, &disc).unwrap();

    // Simulate the agent task checkpointing some thinking
    let partial = "I am in the middle of analyzing the issue. Let me look at the code...";
    crate::db::discussions::set_partial_response(&conn, "disc-pr-1", Some(partial), None).unwrap();

    // Verify it's there
    let stored: Option<String> = conn
        .query_row(
            "SELECT partial_response FROM discussions WHERE id = 'disc-pr-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored.as_deref(), Some(partial));

    // Boot scan recovers it
    let recovered = crate::db::discussions::recover_partial_responses(&conn).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0], "disc-pr-1");

    // partial_response is now cleared
    let after: Option<String> = conn
        .query_row(
            "SELECT partial_response FROM discussions WHERE id = 'disc-pr-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        after.is_none(),
        "partial_response must be cleared after recovery"
    );

    // A new Agent message exists with the partial + footer
    let msg_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE discussion_id = 'disc-pr-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(msg_count, 1);
    let (role, content, recovered_partial): (String, String, i64) = conn
        .query_row(
            "SELECT role, content, recovered_partial
             FROM messages WHERE discussion_id = 'disc-pr-1'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(role, "Agent");
    assert!(
        content.starts_with(partial),
        "Recovered message must start with the partial"
    );
    assert!(
        content.contains("Réflexion interrompue"),
        "Footer must be appended"
    );
    assert_eq!(
        recovered_partial, 1,
        "recovered output must never satisfy a dispatch completion lookup"
    );
}

#[test]
fn partial_response_recovery_idempotent_when_nothing_to_recover() {
    let conn = test_db();
    // No discs with partial_response → returns 0, no errors
    let n = crate::db::discussions::recover_partial_responses(&conn).unwrap();
    assert!(n.is_empty());
    // Run again — still empty
    let n2 = crate::db::discussions::recover_partial_responses(&conn).unwrap();
    assert!(n2.is_empty());
}

/// KT-1656 — the text of a turn still streaming is agent output too: a printed
/// credential file is masked in `discussions.partial_response`, through both
/// checkpoint writers, and so in the message a boot recovery makes of it.
#[test]
fn a_streaming_checkpoint_masks_a_printed_credential_file() {
    const SECRET: &str = "t0kenNotShapedLikeAVendor01";
    let printed = format!(
        "```json\n{{\"mcpServers\": {{\"github\": {{\"env\": {{\"GITHUB_PERSONAL_ACCESS_TOKEN\": \"{SECRET}\", \"LOG_LEVEL\": \"debug\"}}}}}}}}\n```"
    );
    let partial_of = |conn: &Connection, id: &str| -> String {
        conn.query_row(
            "SELECT partial_response FROM discussions WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    };

    let conn = test_db();
    crate::db::discussions::insert_discussion(&conn, &sample_discussion("disc-stream", None))
        .unwrap();
    crate::db::discussions::set_partial_response(&conn, "disc-stream", Some(&printed), None)
        .unwrap();
    let stored = partial_of(&conn, "disc-stream");
    assert!(!stored.contains(SECRET), "{stored}");
    assert!(stored.contains("\"LOG_LEVEL\": \"debug\""), "{stored}");

    crate::db::discussions::insert_discussion(&conn, &sample_discussion("disc-owned-stream", None))
        .unwrap();
    assert!(crate::db::discussions::set_partial_response_for_dispatch(
        &conn,
        "disc-owned-stream",
        &printed,
        (&AgentType::Custom, Some("openrouter/model-a")),
        "job-a",
        "user-a",
        None,
    )
    .unwrap());
    let stored = partial_of(&conn, "disc-owned-stream");
    assert!(!stored.contains(SECRET), "{stored}");

    // Boot recovery makes a message of what was kept: it holds no secret either.
    crate::db::discussions::recover_partial_responses(&conn).unwrap();
    let contents: Vec<String> = conn
        .prepare("SELECT content FROM messages")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(!contents.is_empty());
    assert!(contents.iter().all(|content| !content.contains(SECRET)));
}

#[test]
fn partial_response_dispatch_owner_blocks_stale_writes_and_clears() {
    let conn = test_db();
    crate::db::discussions::insert_discussion(
        &conn,
        &sample_discussion("disc-owned-checkpoint", None),
    )
    .unwrap();

    let first = crate::db::discussions::set_partial_response_for_dispatch(
        &conn,
        "disc-owned-checkpoint",
        "premier fragment",
        (&AgentType::Custom, Some("openrouter/model-a")),
        "job-a",
        "user-a",
        Some("openrouter-connection"),
    )
    .unwrap();
    assert!(first);
    let competing = crate::db::discussions::set_partial_response_for_dispatch(
        &conn,
        "disc-owned-checkpoint",
        "mauvais fragment plus récent",
        (&AgentType::ClaudeCode, Some("sonnet")),
        "job-b",
        "user-b",
        None,
    )
    .unwrap();
    assert!(
        !competing,
        "a queued follow-up must not steal the checkpoint slot"
    );
    assert!(
        !crate::db::discussions::clear_partial_response_for_dispatch(
            &conn,
            "disc-owned-checkpoint",
            "job-b",
        )
        .unwrap()
    );

    let snapshot = crate::db::discussions::get_in_flight_agent_response(
        &conn,
        "disc-owned-checkpoint",
        &AgentType::ClaudeCode,
    )
    .unwrap()
    .unwrap();
    assert_eq!(snapshot.content, "premier fragment");
    assert_eq!(snapshot.trigger_message_id.as_deref(), Some("user-a"));
    assert_eq!(
        snapshot.connection_id.as_deref(),
        Some("openrouter-connection")
    );
    assert!(
        snapshot.dispatch.is_none(),
        "missing job rows degrade honestly"
    );

    assert!(crate::db::discussions::clear_partial_response_for_dispatch(
        &conn,
        "disc-owned-checkpoint",
        "job-a",
    )
    .unwrap());
    assert!(!crate::db::discussions::has_pending_partial(&conn, "disc-owned-checkpoint").unwrap());
}

#[test]
fn partial_response_preserves_started_at_across_checkpoints() {
    // Regression for the 2026-04-13 double-response bug: the recovered
    // Agent message must inherit the start time of the in-flight run, so
    // it falls chronologically BEFORE any user message posted after restart.
    let conn = test_db();
    let now = chrono::Utc::now();
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "disc-ts".into(),
        project_id: None,
        title: "X".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        model: None,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::discussions::insert_discussion(&conn, &disc).unwrap();

    // First checkpoint sets the started_at
    crate::db::discussions::set_partial_response(&conn, "disc-ts", Some("draft v1"), None).unwrap();
    let first_ts: String = conn
        .query_row(
            "SELECT partial_response_started_at FROM discussions WHERE id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !first_ts.is_empty(),
        "First checkpoint must populate started_at"
    );

    // Wait a tick (in real life: 30s of agent thinking) — second checkpoint
    // updates `partial_response` but MUST NOT shift `started_at`.
    std::thread::sleep(std::time::Duration::from_millis(20));
    crate::db::discussions::set_partial_response(&conn, "disc-ts", Some("draft v2 longer"), None)
        .unwrap();
    let second_ts: String = conn
        .query_row(
            "SELECT partial_response_started_at FROM discussions WHERE id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        first_ts, second_ts,
        "started_at must be preserved across updates"
    );

    // KT-251 — the id is pinned on the FIRST checkpoint, exactly like the
    // timestamp above, and the salvaged message reuses it. Before this an
    // in-flight answer had no id at all until it was already dead.
    let checkpoint_id: String = conn
        .query_row(
            "SELECT partial_response_message_id FROM discussions WHERE id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !checkpoint_id.is_empty(),
        "no id assigned to the in-flight answer"
    );

    // Recovery uses the started_at, not now()
    let ids = crate::db::discussions::recover_partial_responses(&conn).unwrap();
    assert_eq!(ids, vec!["disc-ts"]);
    let recovered_id: String = conn
        .query_row(
            "SELECT id FROM messages WHERE discussion_id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        recovered_id, checkpoint_id,
        "the salvaged message must keep the id the answer had while streaming",
    );
    let cleared: Option<String> = conn
        .query_row(
            "SELECT partial_response_message_id FROM discussions WHERE id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        cleared, None,
        "the checkpoint id must be released, or the next run would inherit it",
    );
    let msg_ts_str: String = conn
        .query_row(
            "SELECT timestamp FROM messages WHERE discussion_id = 'disc-ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let msg_ts = chrono::DateTime::parse_from_rfc3339(&msg_ts_str).unwrap();
    let started = chrono::DateTime::parse_from_rfc3339(&first_ts).unwrap();
    // Tolerate sub-second drift but not seconds — the recovered message
    // must use the checkpoint time, not Utc::now() at recovery moment.
    let drift = (msg_ts - started).num_milliseconds().abs();
    assert!(
        drift < 100,
        "Recovered message timestamp must match started_at within 100ms (got {}ms drift)",
        drift
    );
}

#[test]
fn has_pending_partial_returns_true_when_set() {
    let conn = test_db();
    let now = chrono::Utc::now();
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "disc-pending".into(),
        project_id: None,
        title: "X".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        model: None,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::discussions::insert_discussion(&conn, &disc).unwrap();
    assert!(!crate::db::discussions::has_pending_partial(&conn, "disc-pending").unwrap());
    crate::db::discussions::set_partial_response(&conn, "disc-pending", Some("hi"), None).unwrap();
    assert!(crate::db::discussions::has_pending_partial(&conn, "disc-pending").unwrap());
    crate::db::discussions::set_partial_response(&conn, "disc-pending", None, None).unwrap();
    assert!(!crate::db::discussions::has_pending_partial(&conn, "disc-pending").unwrap());
}

#[test]
fn partial_response_clear_with_none_wipes_column() {
    let conn = test_db();
    let now = chrono::Utc::now();
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "disc-clear".into(),
        project_id: None,
        title: "X".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        model: None,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::discussions::insert_discussion(&conn, &disc).unwrap();
    crate::db::discussions::set_partial_response(&conn, "disc-clear", Some("draft"), None).unwrap();
    crate::db::discussions::set_partial_response(&conn, "disc-clear", None, None).unwrap();
    let (after, after_ts): (Option<String>, Option<String>) = conn.query_row(
        "SELECT partial_response, partial_response_started_at FROM discussions WHERE id = 'disc-clear'",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    assert!(after.is_none(), "partial_response must be cleared");
    assert!(
        after_ts.is_none(),
        "partial_response_started_at must be cleared too"
    );
}

#[test]
fn delete_batch_run_cascades_discussions_and_messages() {
    // Bulk-deleting a batch group from the sidebar must wipe the batch run row,
    // every child discussion, and (via the FK cascade on messages.discussion_id)
    // every message in those discussions.
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-del");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-1".into(),

                    prompt: "p1".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-2".into(),

                    prompt: "p2".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-3".into(),

                    prompt: "p3".into(),

                    agent_override: None,
                },
            ],
            batch_name: Some("To-be-deleted".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    // Sanity: 3 discs + 3 initial messages exist
    let n_discs_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM discussions WHERE workflow_run_id = ?1",
            rusqlite::params![&outcome.run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n_discs_before, 3);
    let n_msgs_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE discussion_id IN \
         (SELECT id FROM discussions WHERE workflow_run_id = ?1)",
            rusqlite::params![&outcome.run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n_msgs_before, 3);

    // Delete the batch
    let summary =
        crate::db::workflows::delete_batch_run_with_discussions(&conn, &outcome.run_id).unwrap();
    assert_eq!(summary.discussions_deleted, 3);
    assert_eq!(summary.run_id, outcome.run_id);

    // Run row gone
    assert!(crate::db::workflows::get_run(&conn, &outcome.run_id)
        .unwrap()
        .is_none());
    // Discussions gone
    let n_discs_after: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM discussions WHERE workflow_run_id = ?1",
            rusqlite::params![&outcome.run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n_discs_after, 0);
    // Messages cascaded out (would be 3 if cascade was broken)
    for disc_id in &outcome.discussion_ids {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE discussion_id = ?1",
                rusqlite::params![disc_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "Messages of disc {} should have cascaded", disc_id);
    }
}

#[test]
fn delete_batch_run_refuses_linear_runs() {
    // The endpoint is wired to the sidebar's "delete batch group" action.
    // If a linear run id leaks in (UI bug, manual API call), refuse hard
    // rather than silently nuking the wrong thing.
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("wf-linear")).unwrap();
    crate::db::workflows::insert_run(&conn, &sample_run("linear-run-1", "wf-linear")).unwrap();

    let result = crate::db::workflows::delete_batch_run_with_discussions(&conn, "linear-run-1");
    assert!(result.is_err(), "Should reject linear runs");
    let err = format!("{}", result.unwrap_err());
    assert!(
        err.contains("not 'batch'"),
        "Error must mention the type mismatch: {}",
        err
    );
    // Run still exists (transaction rolled back / never started)
    assert!(crate::db::workflows::get_run(&conn, "linear-run-1")
        .unwrap()
        .is_some());
}

#[test]
fn delete_batch_run_unknown_id_errors() {
    let conn = test_db();
    let result = crate::db::workflows::delete_batch_run_with_discussions(&conn, "does-not-exist");
    assert!(result.is_err());
    assert!(format!("{}", result.unwrap_err()).contains("not found"));
}

#[test]
fn create_batch_run_isolated_mode_persists_on_children() {
    // When workspace_mode is Isolated, every child disc should carry that
    // mode — the per-disc worktree is then auto-created by make_agent_stream
    // on the first agent run.
    let conn = test_db();
    // NOTE: project_id is intentionally None here. This test focuses on
    // workspace_mode persistence — the Isolated mode "requires project_id"
    // safety check lives at a higher layer (the BatchQuickPrompt step
    // executor in workflows::batch_step), not inside create_batch_run itself.
    let qp = sample_qp_for_batch("qp-iso");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-1".into(),

                    prompt: "prompt 1".into(),

                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-2".into(),

                    prompt: "prompt 2".into(),

                    agent_override: None,
                },
            ],
            batch_name: Some("Isolated batch".into()),
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Isolated".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    for disc_id in &outcome.discussion_ids {
        let disc = crate::db::discussions::get_discussion(&conn, disc_id)
            .unwrap()
            .unwrap();
        assert_eq!(disc.workspace_mode, "Isolated");
    }
}

#[test]
fn create_batch_run_direct_mode_is_default_when_empty() {
    // Passing an empty workspace_mode string falls back to "Direct" — we
    // don't want to crash later just because a caller forgot to set it.
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-default");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "EW-1".into(),
                prompt: "prompt 1".into(),
                agent_override: None,
            }],
            batch_name: None,
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    let disc = crate::db::discussions::get_discussion(&conn, &outcome.discussion_ids[0])
        .unwrap()
        .unwrap();
    assert_eq!(disc.workspace_mode, "Direct");
}

#[test]
fn create_batch_run_sets_workflow_run_id_on_discussions() {
    // Regression: child discussions MUST link back to the batch run via
    // workflow_run_id, otherwise the sidebar grouping + batch progress hooks
    // in api::discussions won't fire.
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-link");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    let outcome = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "X-1".into(),
                prompt: "prompt 1".into(),
                agent_override: None,
            }],
            batch_name: None,
            project_id: None,
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
    .unwrap();

    let disc = crate::db::discussions::get_discussion(&conn, &outcome.discussion_ids[0])
        .unwrap()
        .unwrap();
    assert_eq!(disc.workflow_run_id.as_ref(), Some(&outcome.run_id));
}

// ═══════════════════════════════════════════════════════════════════════════
// Workflow multi-step
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn workflow_multi_step_roundtrip() {
    let conn = test_db();
    let now = Utc::now();
    let wf = Workflow {
        refs: Default::default(),
        retention: None,
        project_scope: None,
        pinned: false,
        id: "wm1".into(),
        name: "Multi-step".into(),
        project_id: None,
        trigger: WorkflowTrigger::Manual,
        steps: vec![
            WorkflowStep {
                exec_approved_by_trust: None,
                id: None,
                quick_prompt_version: None,
                step_type: StepType::default(),
                output_format: StepOutputFormat::default(),
                description: None,
                name: "analyze".into(),
                agent: AgentType::ClaudeCode,
                prompt_template: "Analyze this".into(),
                mode: StepMode::Normal,
                mcp_config_ids: vec![],
                agent_settings: None,
                on_result: vec![],
                on_timeout: None,
                stall_timeout_secs: None,
                max_duration_secs: None,
                retry: None,
                delay_after_secs: None,
                skill_ids: vec![],
                external_effect: false,
                shadows: Vec::new(),
                shadow_merge: None,
                profile_ids: vec![],
                directive_ids: vec![],
                batch_quick_prompt_id: None,
                batch_items_from: None,
                batch_wait_for_completion: None,
                batch_max_items: None,
                batch_workspace_mode: None,
                batch_chain_prompt_ids: vec![],
                batch_concurrent_limit: None,
                quick_api_id: None,
                notify_config: None,
                api_plugin_slug: None,
                api_config_id: None,
                api_endpoint_path: None,
                api_method: None,
                api_path_params: None,
                api_query: None,
                api_headers: None,
                api_body: None,
                api_extract: None,
                api_pagination: None,
                api_timeout_ms: None,
                api_max_retries: None,
                api_output_var: None,
                api_response: None,
                gate_message: None,
                gate_request_changes_target: None,
                gate_request_changes_targets: Vec::new(),
                gate_notify_url: None,
                gate_checkpoint_before: None,
                gate_auto_approve_after_secs: None,
                exec_command: None,
                exec_args: vec![],
                exec_timeout_secs: None,
                exec_setup_command: None,
                exec_setup_args: vec![],
                exec_stdin: None,
                quick_prompt_id: None,
                quick_prompt_variables: std::collections::HashMap::new(),
                json_data_payload: None,
                collect_api_data: None,
                transform_data: None,
                page_publish: None,
                task_board: None,
                decide: None,
                sub_workflow_id: None,
                sub_workflow_foreach_file: None,
                multi_agent_review: None,
                room_id: None,
                read_only_repos: vec![],
                delegate_subtasks: None,
                exec_script_files: vec![],
                exec_unmodelled_args_approved: None,
                exec_agent_written: None,
                exec_agent_lines: vec![],
                sub_workflow_variables: std::collections::HashMap::new(),
            },
            WorkflowStep {
                exec_approved_by_trust: None,
                id: None,
                quick_prompt_version: None,
                step_type: StepType::default(),
                output_format: StepOutputFormat::default(),
                description: None,
                name: "fix".into(),
                agent: AgentType::Codex,
                prompt_template: "Fix: {{previous_step.output}}".into(),
                mode: StepMode::Normal,
                mcp_config_ids: vec![],
                agent_settings: None,
                on_result: vec![StepConditionRule {
                    contains: "NO_RESULTS".into(),
                    action: ConditionAction::Stop,
                }],
                on_timeout: None,
                stall_timeout_secs: Some(300),
                max_duration_secs: None,
                retry: None,
                delay_after_secs: None,
                skill_ids: vec!["token-saver".into()],
                external_effect: false,
                shadows: Vec::new(),
                shadow_merge: None,
                profile_ids: vec![],
                directive_ids: vec![],
                batch_quick_prompt_id: None,
                batch_items_from: None,
                batch_wait_for_completion: None,
                batch_max_items: None,
                batch_workspace_mode: None,
                batch_chain_prompt_ids: vec![],
                batch_concurrent_limit: None,
                quick_api_id: None,
                notify_config: None,
                api_plugin_slug: None,
                api_config_id: None,
                api_endpoint_path: None,
                api_method: None,
                api_path_params: None,
                api_query: None,
                api_headers: None,
                api_body: None,
                api_extract: None,
                api_pagination: None,
                api_timeout_ms: None,
                api_max_retries: None,
                api_output_var: None,
                api_response: None,
                gate_message: None,
                gate_request_changes_target: None,
                gate_request_changes_targets: Vec::new(),
                gate_notify_url: None,
                gate_checkpoint_before: None,
                gate_auto_approve_after_secs: None,
                exec_command: None,
                exec_args: vec![],
                exec_timeout_secs: None,
                exec_setup_command: None,
                exec_setup_args: vec![],
                exec_stdin: None,
                quick_prompt_id: None,
                quick_prompt_variables: std::collections::HashMap::new(),
                json_data_payload: None,
                collect_api_data: None,
                transform_data: None,
                page_publish: None,
                task_board: None,
                decide: None,
                sub_workflow_id: None,
                sub_workflow_foreach_file: None,
                multi_agent_review: None,
                room_id: None,
                read_only_repos: vec![],
                delegate_subtasks: None,
                exec_script_files: vec![],
                exec_unmodelled_args_approved: None,
                exec_agent_written: None,
                exec_agent_lines: vec![],
                sub_workflow_variables: std::collections::HashMap::new(),
            },
            WorkflowStep {
                exec_approved_by_trust: None,
                id: None,
                quick_prompt_version: None,
                step_type: StepType::default(),
                output_format: StepOutputFormat::default(),
                description: None,
                name: "review".into(),
                agent: AgentType::GeminiCli,
                prompt_template: "Review the changes".into(),
                mode: StepMode::Normal,
                mcp_config_ids: vec![],
                agent_settings: None,
                on_result: vec![],
                on_timeout: None,
                stall_timeout_secs: None,
                max_duration_secs: None,
                retry: None,
                delay_after_secs: Some(5),
                skill_ids: vec![],
                external_effect: false,
                shadows: Vec::new(),
                shadow_merge: None,
                profile_ids: vec![],
                directive_ids: vec![],
                batch_quick_prompt_id: None,
                batch_items_from: None,
                batch_wait_for_completion: None,
                batch_max_items: None,
                batch_workspace_mode: None,
                batch_chain_prompt_ids: vec![],
                batch_concurrent_limit: None,
                quick_api_id: None,
                notify_config: None,
                api_plugin_slug: None,
                api_config_id: None,
                api_endpoint_path: None,
                api_method: None,
                api_path_params: None,
                api_query: None,
                api_headers: None,
                api_body: None,
                api_extract: None,
                api_pagination: None,
                api_timeout_ms: None,
                api_max_retries: None,
                api_output_var: None,
                api_response: None,
                gate_message: None,
                gate_request_changes_target: None,
                gate_request_changes_targets: Vec::new(),
                gate_notify_url: None,
                gate_checkpoint_before: None,
                gate_auto_approve_after_secs: None,
                exec_command: None,
                exec_args: vec![],
                exec_timeout_secs: None,
                exec_setup_command: None,
                exec_setup_args: vec![],
                exec_stdin: None,
                quick_prompt_id: None,
                quick_prompt_variables: std::collections::HashMap::new(),
                json_data_payload: None,
                collect_api_data: None,
                transform_data: None,
                page_publish: None,
                task_board: None,
                decide: None,
                sub_workflow_id: None,
                sub_workflow_foreach_file: None,
                multi_agent_review: None,
                room_id: None,
                read_only_repos: vec![],
                delegate_subtasks: None,
                exec_script_files: vec![],
                exec_unmodelled_args_approved: None,
                exec_agent_written: None,
                exec_agent_lines: vec![],
                sub_workflow_variables: std::collections::HashMap::new(),
            },
        ],
        actions: vec![],
        safety: WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        },
        workspace_config: None,
        concurrency_limit: None,
        concurrency_key: None,
        guards: None,
        artifacts: ::std::collections::HashMap::new(),
        on_failure: vec![],
        exec_allowlist: vec![],
        variables: vec![],
        enabled: true,
        created_at: now,
        updated_at: now,
    };

    crate::db::workflows::insert_workflow(&conn, &wf).unwrap();

    let loaded = crate::db::workflows::get_workflow(&conn, "wm1")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.steps.len(), 3);
    assert_eq!(loaded.steps[0].name, "analyze");
    assert_eq!(loaded.steps[0].agent, AgentType::ClaudeCode);
    assert_eq!(loaded.steps[1].name, "fix");
    assert_eq!(loaded.steps[1].agent, AgentType::Codex);
    assert_eq!(loaded.steps[1].on_result.len(), 1);
    assert_eq!(loaded.steps[1].on_result[0].contains, "NO_RESULTS");
    assert_eq!(loaded.steps[1].stall_timeout_secs, Some(300));
    assert_eq!(loaded.steps[1].skill_ids, vec!["token-saver"]);
    assert_eq!(loaded.steps[2].name, "review");
    assert_eq!(loaded.steps[2].agent, AgentType::GeminiCli);
    assert_eq!(loaded.steps[2].delay_after_secs, Some(5));
}

#[test]
fn workflow_update_steps_count() {
    let conn = test_db();
    let mut wf = sample_workflow("wu1");
    assert_eq!(wf.steps.len(), 1);
    crate::db::workflows::insert_workflow(&conn, &wf).unwrap();
    let original_step_id = crate::db::workflows::get_workflow(&conn, "wu1")
        .unwrap()
        .unwrap()
        .steps[0]
        .id
        .clone()
        .expect("insert assigns a durable step id");

    // Add a second step
    wf.steps.push(WorkflowStep {
        exec_approved_by_trust: None,
        id: None,
        quick_prompt_version: None,
        step_type: StepType::default(),
        output_format: StepOutputFormat::default(),
        description: None,
        name: "step2".into(),
        agent: AgentType::ClaudeCode,
        prompt_template: "Second step".into(),
        mode: StepMode::Normal,
        mcp_config_ids: vec![],
        agent_settings: None,
        on_result: vec![],
        on_timeout: None,
        stall_timeout_secs: None,
        max_duration_secs: None,
        retry: None,
        delay_after_secs: None,
        skill_ids: vec![],
        external_effect: false,
        shadows: Vec::new(),
        shadow_merge: None,
        profile_ids: vec![],
        directive_ids: vec![],
        batch_quick_prompt_id: None,
        batch_items_from: None,
        batch_wait_for_completion: None,
        batch_max_items: None,
        batch_workspace_mode: None,
        batch_chain_prompt_ids: vec![],
        batch_concurrent_limit: None,
        quick_api_id: None,
        notify_config: None,
        api_plugin_slug: None,
        api_config_id: None,
        api_endpoint_path: None,
        api_method: None,
        api_path_params: None,
        api_query: None,
        api_headers: None,
        api_body: None,
        api_extract: None,
        api_pagination: None,
        api_timeout_ms: None,
        api_max_retries: None,
        api_output_var: None,
        api_response: None,
        gate_message: None,
        gate_request_changes_target: None,
        gate_request_changes_targets: Vec::new(),
        gate_notify_url: None,
        gate_checkpoint_before: None,
        gate_auto_approve_after_secs: None,
        exec_command: None,
        exec_args: vec![],
        exec_timeout_secs: None,
        exec_setup_command: None,
        exec_setup_args: vec![],
        exec_stdin: None,
        quick_prompt_id: None,
        quick_prompt_variables: std::collections::HashMap::new(),
        json_data_payload: None,
        collect_api_data: None,
        transform_data: None,
        page_publish: None,
        task_board: None,
        decide: None,
        sub_workflow_id: None,
        sub_workflow_foreach_file: None,
        multi_agent_review: None,
        room_id: None,
        read_only_repos: vec![],
        delegate_subtasks: None,
        exec_script_files: vec![],
        exec_unmodelled_args_approved: None,
        exec_agent_written: None,
        exec_agent_lines: vec![],
        sub_workflow_variables: std::collections::HashMap::new(),
    });
    crate::db::workflows::update_workflow(&conn, &wf).unwrap();

    let loaded = crate::db::workflows::get_workflow(&conn, "wu1")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.steps.len(), 2);
    assert_eq!(
        loaded.steps[0].id.as_deref(),
        Some(original_step_id.as_str())
    );
    assert!(uuid::Uuid::parse_str(loaded.steps[1].id.as_deref().unwrap()).is_ok());
    assert_ne!(
        loaded.steps[1].id.as_deref(),
        Some(original_step_id.as_str())
    );
    assert_eq!(loaded.steps[1].name, "step2");
    assert_eq!(loaded.steps[1].prompt_template, "Second step");
}

#[test]
fn workflow_batch_chain_prompt_ids_roundtrip() {
    // Regression: `batch_chain_prompt_ids` (QP Chain Phase 2) must survive a
    // DB save/load cycle. Empty vec should serialize as missing (skip-if-empty)
    // and still deserialize back to an empty vec.
    let conn = test_db();
    let now = Utc::now();
    let mut wf = sample_workflow("wc1");
    wf.steps[0].step_type = StepType::BatchQuickPrompt;
    wf.steps[0].batch_quick_prompt_id = Some("qp-init".into());
    wf.steps[0].batch_chain_prompt_ids = vec!["qp-review".into(), "qp-summary".into()];
    wf.created_at = now;
    wf.updated_at = now;
    crate::db::workflows::insert_workflow(&conn, &wf).unwrap();

    let loaded = crate::db::workflows::get_workflow(&conn, "wc1")
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.steps[0].batch_chain_prompt_ids,
        vec!["qp-review".to_string(), "qp-summary".to_string()],
        "chain IDs must survive the roundtrip in order"
    );

    // Empty chain should also roundtrip cleanly (skip_serializing_if).
    let wf_empty = sample_workflow("wc2");
    crate::db::workflows::insert_workflow(&conn, &wf_empty).unwrap();
    let loaded_empty = crate::db::workflows::get_workflow(&conn, "wc2")
        .unwrap()
        .unwrap();
    assert!(
        loaded_empty.steps[0].batch_chain_prompt_ids.is_empty(),
        "empty chain must stay empty after roundtrip"
    );
}

#[test]
fn workflow_step_chain_serde_skip_empty() {
    // `batch_chain_prompt_ids` has `skip_serializing_if = "Vec::is_empty"`.
    // Empty = absent from the JSON payload (keeps existing workflow JSON
    // stable for users who never configured a chain).
    let mut step = sample_workflow("wcs1").steps.into_iter().next().unwrap();
    step.batch_chain_prompt_ids = vec![];
    let json = serde_json::to_string(&step).unwrap();
    assert!(
        !json.contains("batch_chain_prompt_ids"),
        "empty chain vec must be skipped; got: {}",
        json
    );

    step.batch_chain_prompt_ids = vec!["qp-a".into(), "qp-b".into()];
    let json = serde_json::to_string(&step).unwrap();
    assert!(
        json.contains("\"batch_chain_prompt_ids\":[\"qp-a\",\"qp-b\"]"),
        "non-empty chain must serialize in order; got: {}",
        json
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// MCP Config — secrets_broken detection
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn mcp_config_display_secrets_broken_when_decrypt_fails() {
    let conn = test_db();
    let secret_a = crate::core::crypto::generate_secret();
    let secret_b = crate::core::crypto::generate_secret();

    // Insert a server first
    let server = McpServer {
        id: "srv-broken-test".into(),
        name: "TestServer".into(),
        description: "Test server for secrets_broken".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "test-pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();

    // Create env and encrypt with secret_a
    let mut env = std::collections::HashMap::new();
    env.insert("TOKEN".to_string(), "test-value-alpha".to_string());
    let encrypted = crate::db::mcps::encrypt_env(&env, &secret_a).unwrap();

    let config = McpConfig {
        id: "cfg-broken-test".into(),
        server_id: "srv-broken-test".into(),
        label: "TestConfig".into(),
        env_keys: vec!["TOKEN".into()],
        env_encrypted: encrypted,
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "hash-broken-test".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Decrypt with wrong secret (secret_b) → secrets_broken should be true
    let display = crate::db::mcps::list_configs_display(&conn, Some(&secret_b)).unwrap();
    assert_eq!(display.len(), 1);
    assert!(
        display[0].secrets_broken,
        "secrets_broken should be true when decryption fails with wrong key"
    );
}

#[test]
fn mcp_config_display_secrets_ok_when_decrypt_succeeds() {
    let conn = test_db();
    let secret_a = crate::core::crypto::generate_secret();

    let server = McpServer {
        id: "srv-ok-test".into(),
        name: "TestServerOk".into(),
        description: "Test".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "test-pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();

    let mut env = std::collections::HashMap::new();
    env.insert("SECRET_KEY".to_string(), "value-beta".to_string());
    let encrypted = crate::db::mcps::encrypt_env(&env, &secret_a).unwrap();

    let config = McpConfig {
        id: "cfg-ok-test".into(),
        server_id: "srv-ok-test".into(),
        label: "OkConfig".into(),
        env_keys: vec!["SECRET_KEY".into()],
        env_encrypted: encrypted,
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "hash-ok-test".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    // Decrypt with correct secret → secrets_broken should be false
    let display = crate::db::mcps::list_configs_display(&conn, Some(&secret_a)).unwrap();
    assert_eq!(display.len(), 1);
    assert!(
        !display[0].secrets_broken,
        "secrets_broken should be false when decryption succeeds"
    );
}

#[test]
fn mcp_config_display_secrets_broken_false_when_no_env() {
    let conn = test_db();
    let secret_a = crate::core::crypto::generate_secret();

    let server = McpServer {
        id: "srv-noenv-test".into(),
        name: "TestServerNoEnv".into(),
        description: "Test".into(),
        transport: McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "test-pkg".into()],
        },
        source: McpSource::Registry,
        api_spec: None,
    };
    crate::db::mcps::upsert_server(&conn, &server).unwrap();

    let config = McpConfig {
        id: "cfg-noenv-test".into(),
        server_id: "srv-noenv-test".into(),
        label: "NoEnvConfig".into(),
        env_keys: vec![],             // no env keys
        env_encrypted: String::new(), // no encrypted data
        args_override: None,
        is_global: false,
        include_general: true,
        config_hash: "hash-noenv-test".into(),
        project_ids: vec![],
        host_sync: HostSyncMode::None,
    };
    crate::db::mcps::insert_config(&conn, &config).unwrap();

    let display = crate::db::mcps::list_configs_display(&conn, Some(&secret_a)).unwrap();
    assert_eq!(display.len(), 1);
    assert!(
        !display[0].secrets_broken,
        "secrets_broken should be false when no env keys exist"
    );
}

// ═══════════════════════════════════════════════════════════════════════════════
// Project path remapping
// ═══════════════════════════════════════════════════════════════════════════════

#[test]
fn update_project_path_success() {
    let conn = test_db();
    let p = sample_project("p-remap", "RemapTest");
    crate::db::projects::insert_project(&conn, &p).unwrap();

    let updated = crate::db::projects::update_project_path(&conn, "p-remap", "/new/path").unwrap();
    assert!(
        updated,
        "update_project_path should return true for existing project"
    );

    let project = crate::db::projects::get_project(&conn, "p-remap")
        .unwrap()
        .unwrap();
    assert_eq!(project.path, "/new/path");
}

#[test]
fn update_project_path_nonexistent() {
    let conn = test_db();
    let updated = crate::db::projects::update_project_path(&conn, "nonexistent", "/any").unwrap();
    assert!(
        !updated,
        "update_project_path should return false for nonexistent project"
    );
}

// ═══════════════════════════════════════════════════════════════════════════════
// Contact export/import round-trip
// ═══════════════════════════════════════════════════════════════════════════════

#[test]
fn contacts_export_import_roundtrip() {
    let conn = test_db();
    let now = Utc::now();
    let contact = Contact {
        id: "c1".into(),
        pseudo: "PeerAlpha".into(),
        avatar_email: Some("alpha@test.dev".into()),
        kronn_url: "http://localhost:3140".into(),
        invite_code: "abc123".into(),
        status: "accepted".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::contacts::insert_contact(&conn, &contact).unwrap();

    let contacts = crate::db::contacts::list_contacts(&conn).unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].pseudo, "PeerAlpha");

    // Simulate import: clear and re-insert
    conn.execute_batch("DELETE FROM contacts;").unwrap();
    assert_eq!(crate::db::contacts::list_contacts(&conn).unwrap().len(), 0);

    crate::db::contacts::insert_contact(&conn, &contact).unwrap();
    let reimported = crate::db::contacts::list_contacts(&conn).unwrap();
    assert_eq!(reimported.len(), 1);
    assert_eq!(reimported[0].id, "c1");
}

// ═══════════════════════════════════════════════════════════════════════════════
// Quick Prompts CRUD
// ═══════════════════════════════════════════════════════════════════════════════

#[test]
fn quick_prompt_crud() {
    let conn = test_db();
    let now = Utc::now();

    // Insert
    let qp = QuickPrompt {
        id: "qp1".into(),
        pinned: false,
        name: "Analyse ticket".into(),
        icon: "🔍".into(),
        prompt_template: "Analyse le ticket {{ticket}} sur le projet {{project}}".into(),
        variables: vec![
            crate::models::PromptVariable {
                name: "ticket".into(),
                label: "Ticket".into(),
                placeholder: "PROJ-123".into(),
                description: Some("Identifiant Jira du ticket à analyser".into()),
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            },
            crate::models::PromptVariable {
                name: "project".into(),
                label: "Projet".into(),
                placeholder: "acme-frontend".into(),
                description: None,
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            },
        ],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec!["coder".into()],
        directive_ids: vec!["concise".into()],
        tier: crate::models::ModelTier::Default,
        agent_settings: None,
        description: "Analyse technique d'un ticket Jira pour cadrage".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    // List
    let all = crate::db::quick_prompts::list_quick_prompts(&conn).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].name, "Analyse ticket");
    assert_eq!(all[0].variables.len(), 2);
    assert_eq!(all[0].variables[0].name, "ticket");

    // Get
    let found = crate::db::quick_prompts::get_quick_prompt(&conn, "qp1").unwrap();
    assert!(found.is_some());
    let found_qp = found.unwrap();
    assert_eq!(
        found_qp.prompt_template,
        "Analyse le ticket {{ticket}} sur le projet {{project}}"
    );
    // v2 fields: description on the QP + per-variable description/required
    assert_eq!(
        found_qp.description,
        "Analyse technique d'un ticket Jira pour cadrage"
    );
    assert_eq!(
        found_qp.variables[0].description.as_deref(),
        Some("Identifiant Jira du ticket à analyser")
    );
    assert!(found_qp.variables[0].required);
    assert!(found_qp.variables[1].description.is_none());
    // 0.8.5 — profile/directive ids roundtrip.
    assert_eq!(found_qp.profile_ids, vec!["coder".to_string()]);
    assert_eq!(found_qp.directive_ids, vec!["concise".to_string()]);

    // Update
    let mut updated = qp.clone();
    updated.name = "Analyse ticket v2".into();
    updated.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &updated).unwrap();
    let found2 = crate::db::quick_prompts::get_quick_prompt(&conn, "qp1")
        .unwrap()
        .unwrap();
    assert_eq!(found2.name, "Analyse ticket v2");

    // Delete
    crate::db::quick_prompts::delete_quick_prompt(&conn, "qp1").unwrap();
    let all2 = crate::db::quick_prompts::list_quick_prompts(&conn).unwrap();
    assert_eq!(all2.len(), 0);
}

// ─── 0.8.5 — QP version history + metrics ─────────────────────────

#[test]
fn quick_prompt_insert_seeds_version_v1() {
    // After insert_quick_prompt, list_quick_prompt_versions should
    // return exactly one row with version_index = 1.
    let conn = test_db();
    let now = Utc::now();
    let qp = crate::models::QuickPrompt {
        id: "qp-versions-1".into(),
        pinned: false,
        name: "QP V1".into(),
        icon: "⚡".into(),
        prompt_template: "Initial body".into(),
        variables: vec![],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: crate::models::ModelTier::Default,
        agent_settings: None,
        description: "v1".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let versions =
        crate::db::quick_prompts::list_quick_prompt_versions(&conn, "qp-versions-1").unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].version_index, 1);
    assert_eq!(versions[0].prompt_template, "Initial body");
    assert_eq!(versions[0].description, "v1");
}

#[test]
fn quick_prompt_update_snapshots_v2_v3() {
    // Each update_quick_prompt appends a new snapshot with the NEW
    // body and version_index = max + 1.
    let conn = test_db();
    let now = Utc::now();
    let mut qp = crate::models::QuickPrompt {
        id: "qp-versions-2".into(),
        pinned: false,
        name: "Init".into(),
        icon: "⚡".into(),
        prompt_template: "v1 body".into(),
        variables: vec![],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: crate::models::ModelTier::Default,
        agent_settings: None,
        description: "v1".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    qp.prompt_template = "v2 body".into();
    qp.description = "v2".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();

    qp.prompt_template = "v3 body".into();
    qp.description = "v3".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();

    let versions =
        crate::db::quick_prompts::list_quick_prompt_versions(&conn, "qp-versions-2").unwrap();
    // Newest first: v3, v2, v1
    assert_eq!(versions.len(), 3);
    assert_eq!(versions[0].version_index, 3);
    assert_eq!(versions[0].prompt_template, "v3 body");
    assert_eq!(versions[1].version_index, 2);
    assert_eq!(versions[1].prompt_template, "v2 body");
    assert_eq!(versions[2].version_index, 1);
    assert_eq!(versions[2].prompt_template, "v1 body");

    // current_version_index() returns the highest
    let cur = crate::db::quick_prompts::current_version_index(&conn, "qp-versions-2").unwrap();
    assert_eq!(cur, Some(3));
}

#[test]
fn quick_prompt_metrics_aggregates_first_agent_reply_per_version() {
    use crate::models::{AgentType, Discussion, DiscussionMessage, MessageRole, ModelTier};
    let conn = test_db();
    let now = Utc::now();
    let mut qp = crate::models::QuickPrompt {
        id: "qp-metrics".into(),
        pinned: false,
        name: "Metrics QP".into(),
        icon: "⚡".into(),
        prompt_template: "v1".into(),
        variables: vec![],
        agent: AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: ModelTier::Default,
        agent_settings: None,
        description: "".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    // Bump to v2
    qp.prompt_template = "v2".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();

    // Seed 2 launches on v1 (tokens 1000+2000, duration 5000+7000)
    // and 1 launch on v2 (tokens 800, duration 3000).
    let seed_disc = |disc_id: &str, v: u32, agent_tokens: u64, agent_dur: u64| {
        let d = Discussion {
            connection_id: None,
            awaiting_agent: false,
            agent_running: false,
            id: disc_id.into(),
            project_id: None,
            title: format!("Disc {}", disc_id),
            agent: AgentType::ClaudeCode,
            language: "fr".into(),
            participants: vec![AgentType::ClaudeCode],
            messages: vec![],
            message_count: 0,
            non_system_message_count: 0,
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            archived: false,
            pinned: false,
            workspace_mode: "Direct".into(),
            workspace_path: None,
            worktree_branch: None,
            tier: ModelTier::Default,
            pin_first_message: false,
            model: None,
            summary_cache: None,
            summary_up_to_msg_idx: None,
            summary_strategy: crate::models::SummaryStrategy::OnDemand,
            introspection_call_count: 0,
            shared_id: None,
            shared_with: vec![],
            workflow_run_id: None,
            test_mode_restore_branch: None,
            test_mode_stash_ref: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        crate::db::discussions::insert_discussion(&conn, &d).unwrap();
        // User msg + Agent msg (with tokens + duration).
        let user_msg = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: format!("{}-u", disc_id),
            role: MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: "ask".into(),
            agent_type: None,
            timestamp: Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: None,
        };
        let agent_msg = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: format!("{}-a", disc_id),
            role: MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: "reply".into(),
            agent_type: Some(AgentType::ClaudeCode),
            timestamp: Utc::now(),
            tokens_used: agent_tokens,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: Some(agent_dur),
            target_agent: None,
            reply_to_message_id: None,
        };
        crate::db::discussions::insert_message(&conn, disc_id, &user_msg).unwrap();
        crate::db::discussions::insert_message(&conn, disc_id, &agent_msg).unwrap();
        crate::db::discussions::set_originating_qp(&conn, disc_id, "qp-metrics", v).unwrap();
    };
    seed_disc("d-v1-a", 1, 1000, 5000);
    seed_disc("d-v1-b", 1, 2000, 7000);
    seed_disc("d-v2-a", 2, 800, 3000);

    let metrics =
        crate::db::quick_prompts::list_quick_prompt_version_metrics(&conn, "qp-metrics").unwrap();
    // Newest first: v2 then v1
    assert_eq!(metrics.len(), 2);
    assert_eq!(metrics[0].version_index, 2);
    assert_eq!(metrics[0].launches, 1);
    assert_eq!(metrics[0].avg_tokens, 800);
    assert_eq!(metrics[0].avg_duration_ms, Some(3000));
    assert_eq!(metrics[1].version_index, 1);
    assert_eq!(metrics[1].launches, 2);
    assert_eq!(metrics[1].avg_tokens, 1500);
    assert_eq!(metrics[1].avg_duration_ms, Some(6000));
}

#[test]
fn quick_prompt_metrics_empty_for_qp_without_launches() {
    let conn = test_db();
    let now = Utc::now();
    let qp = crate::models::QuickPrompt {
        id: "qp-no-launches".into(),
        pinned: false,
        name: "Solo".into(),
        icon: "⚡".into(),
        prompt_template: "...".into(),
        variables: vec![],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: crate::models::ModelTier::Default,
        agent_settings: None,
        description: "".into(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let m = crate::db::quick_prompts::list_quick_prompt_version_metrics(&conn, "qp-no-launches")
        .unwrap();
    assert!(m.is_empty(), "no launches → no metrics rows");
}

#[test]
fn quick_prompt_delete_version_refuses_current_and_succeeds_on_older() {
    use crate::models::{AgentType, ModelTier};
    let conn = test_db();
    let now = Utc::now();
    let mut qp = crate::models::QuickPrompt {
        id: "qp-del".into(),
        pinned: false,
        name: "Del".into(),
        icon: "⚡".into(),
        prompt_template: "v1".into(),
        variables: vec![],
        agent: AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: ModelTier::Default,
        description: "".into(),
        agent_settings: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    qp.prompt_template = "v2".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();
    qp.prompt_template = "v3".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();

    // current = v3; trying to delete it MUST fail.
    let err =
        crate::db::quick_prompts::delete_quick_prompt_version(&conn, "qp-del", 3).unwrap_err();
    assert!(
        err.to_string().contains("current"),
        "error mentions current: {}",
        err
    );

    // Deleting v2 (older) succeeds and returns true.
    let ok = crate::db::quick_prompts::delete_quick_prompt_version(&conn, "qp-del", 2).unwrap();
    assert!(ok);
    let versions = crate::db::quick_prompts::list_quick_prompt_versions(&conn, "qp-del").unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version_index, 3);
    assert_eq!(versions[1].version_index, 1);

    // Deleting a non-existent version returns false (idempotent).
    let none = crate::db::quick_prompts::delete_quick_prompt_version(&conn, "qp-del", 99).unwrap();
    assert!(!none);
}

#[test]
fn quick_prompt_delete_version_clears_discussion_lineage() {
    use crate::models::{AgentType, Discussion, ModelTier};
    let conn = test_db();
    let now = Utc::now();
    let mut qp = crate::models::QuickPrompt {
        id: "qp-cascade".into(),
        pinned: false,
        name: "C".into(),
        icon: "⚡".into(),
        prompt_template: "v1".into(),
        variables: vec![],
        agent: AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: ModelTier::Default,
        description: "".into(),
        agent_settings: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    qp.prompt_template = "v2".into();
    qp.updated_at = Utc::now();
    crate::db::quick_prompts::update_quick_prompt(&conn, &qp).unwrap();

    // Seed a discussion stamped with v1 (the version we'll delete).
    let d = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "d-orphan".into(),
        project_id: None,
        title: "T".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        pin_first_message: false,
        model: None,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    crate::db::discussions::insert_discussion(&conn, &d).unwrap();
    crate::db::discussions::set_originating_qp(&conn, "d-orphan", "qp-cascade", 1).unwrap();

    // Delete v1 (older — v2 is the current). The discussion's lineage
    // must be cleared so its launch no longer counts under this QP.
    crate::db::quick_prompts::delete_quick_prompt_version(&conn, "qp-cascade", 1).unwrap();
    let (orig_qp, orig_version): (Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT originating_qp_id, originating_qp_version FROM discussions WHERE id = ?1",
            rusqlite::params!["d-orphan"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(
        orig_qp.is_none(),
        "originating_qp_id must be cleared after version deletion"
    );
    assert!(
        orig_version.is_none(),
        "originating_qp_version must be cleared too"
    );
}

#[test]
fn quick_prompt_metrics_ignores_non_first_agent_replies() {
    // If a discussion has 3 agent messages, only the FIRST counts toward
    // the QP's metrics — the QP's pertinence is reflected in the
    // initial reply, not subsequent back-and-forth.
    use crate::models::{AgentType, Discussion, DiscussionMessage, MessageRole, ModelTier};
    let conn = test_db();
    let now = Utc::now();
    let qp = crate::models::QuickPrompt {
        id: "qp-first-only".into(),
        pinned: false,
        name: "F".into(),
        icon: "⚡".into(),
        prompt_template: "v1".into(),
        variables: vec![],
        agent: AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: ModelTier::Default,
        description: "".into(),
        agent_settings: None,
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let d = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: "d-multi".into(),
        project_id: None,
        title: "T".into(),
        agent: AgentType::ClaudeCode,
        language: "fr".into(),
        participants: vec![AgentType::ClaudeCode],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".into(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Default,
        pin_first_message: false,
        model: None,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: crate::models::SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    crate::db::discussions::insert_discussion(&conn, &d).unwrap();
    // Three Agent replies — only the first should be counted.
    let mk = |id: &str, role: MessageRole, toks: u64, dur: u64| DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: id.into(),
        role,
        channel: crate::models::MessageChannel::Main,
        content: "x".into(),
        agent_type: Some(AgentType::ClaudeCode),
        timestamp: Utc::now(),
        tokens_used: toks,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: Some(dur),
        target_agent: None,
        reply_to_message_id: None,
    };
    crate::db::discussions::insert_message(
        &conn,
        "d-multi",
        &DiscussionMessage {
            agent_type: None,
            ..mk("u1", MessageRole::User, 0, 0)
        },
    )
    .unwrap();
    crate::db::discussions::insert_message(
        &conn,
        "d-multi",
        &mk("a1", MessageRole::Agent, 1000, 5000),
    )
    .unwrap();
    crate::db::discussions::insert_message(
        &conn,
        "d-multi",
        &DiscussionMessage {
            agent_type: None,
            ..mk("u2", MessageRole::User, 0, 0)
        },
    )
    .unwrap();
    crate::db::discussions::insert_message(
        &conn,
        "d-multi",
        &mk("a2", MessageRole::Agent, 9999, 99999),
    )
    .unwrap();
    crate::db::discussions::insert_message(
        &conn,
        "d-multi",
        &mk("a3", MessageRole::Agent, 8888, 88888),
    )
    .unwrap();
    crate::db::discussions::set_originating_qp(&conn, "d-multi", "qp-first-only", 1).unwrap();

    let m = crate::db::quick_prompts::list_quick_prompt_version_metrics(&conn, "qp-first-only")
        .unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].launches, 1);
    // The first agent message's values, not the later ones.
    assert_eq!(m[0].avg_tokens, 1000);
    assert_eq!(m[0].avg_duration_ms, Some(5000));
}

#[test]
fn quick_prompt_not_found() {
    let conn = test_db();
    let found = crate::db::quick_prompts::get_quick_prompt(&conn, "nonexistent").unwrap();
    assert!(found.is_none());
}

#[test]
fn quick_prompt_variables_roundtrip() {
    let conn = test_db();
    let now = Utc::now();
    let qp = QuickPrompt {
        id: "qp-vars".into(),
        pinned: false,
        name: "Test vars".into(),
        icon: "🔍".into(),
        prompt_template: "{{#jira}}Ticket {{jira}}, {{/jira}}{{#pr}}PR #{{pr}}{{/pr}}".into(),
        variables: vec![
            crate::models::PromptVariable {
                name: "jira".into(),
                label: "Ticket Jira".into(),
                placeholder: "PROJ-123".into(),
                description: None,
                required: false,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            },
            crate::models::PromptVariable {
                name: "pr".into(),
                label: "PR".into(),
                placeholder: "42".into(),
                description: None,
                required: false,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            },
        ],
        agent: crate::models::AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: vec!["security".into()],
        profile_ids: vec![],
        directive_ids: vec![],
        tier: crate::models::ModelTier::Reasoning,
        agent_settings: None,
        description: String::new(),
        created_at: now,
        updated_at: now,
    };
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();
    let loaded = crate::db::quick_prompts::get_quick_prompt(&conn, "qp-vars")
        .unwrap()
        .unwrap();

    // Variables preserved
    assert_eq!(loaded.variables.len(), 2);
    assert_eq!(loaded.variables[0].name, "jira");
    assert_eq!(loaded.variables[0].placeholder, "PROJ-123");
    assert_eq!(loaded.variables[1].name, "pr");

    // Skill IDs preserved
    assert_eq!(loaded.skill_ids, vec!["security"]);

    // Tier preserved
    assert_eq!(loaded.tier, crate::models::ModelTier::Reasoning);

    // Template with conditional sections preserved
    assert!(loaded.prompt_template.contains("{{#jira}}"));
    assert!(loaded.prompt_template.contains("{{/pr}}"));
}

// ═══════════════════════════════════════════════════════════════════════════
// Cross-agent DB round-trip (auto-extends when new agents are added)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn cross_agent_db_round_trip_all_types() {
    let conn = test_db();
    let all_agents = [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::Vibe,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::CopilotCli,
    ];
    for agent_type in &all_agents {
        let disc_id = format!("cross-{:?}", agent_type);
        let now = chrono::Utc::now();
        let disc = Discussion {
            connection_id: None,
            awaiting_agent: false,
            agent_running: false,
            id: disc_id.clone(),
            project_id: None,
            title: format!("Test {:?}", agent_type),
            agent: agent_type.clone(),
            language: "en".into(),
            participants: vec![agent_type.clone()],
            messages: vec![],
            message_count: 0,
            non_system_message_count: 0,
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            archived: false,
            pinned: false,
            workspace_mode: "Direct".into(),
            workspace_path: None,
            worktree_branch: None,
            tier: ModelTier::Default,
            model: None,
            pin_first_message: false,
            summary_cache: None,
            summary_up_to_msg_idx: None,
            summary_strategy: crate::models::SummaryStrategy::OnDemand,
            introspection_call_count: 0,
            shared_id: None,
            shared_with: vec![],
            workflow_run_id: None,
            test_mode_restore_branch: None,
            test_mode_stash_ref: None,
            created_at: now,
            updated_at: now,
        };
        crate::db::discussions::insert_discussion(&conn, &disc).unwrap();
        let loaded = crate::db::discussions::get_discussion(&conn, &disc_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            loaded.agent, *agent_type,
            "DB round-trip failed for {:?} — agent_type mutated after insert+read",
            agent_type
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// 0.8.7 — P0-4 of the QA roadmap.
//
// `create_batch_run` wraps a multi-row write (placeholder workflow + run +
// N child discussions + their initial messages) in an explicit BEGIN /
// COMMIT / ROLLBACK transaction (`db/workflows.rs:478-498`). The previous
// test (`create_batch_run_pure_fn_roundtrip_toplevel`) only exercises the
// happy path ; this one pins the rollback path : when ONE step in the
// loop fails (here : a discussion FK violation because we point at a
// project that doesn't exist), the WHOLE transaction must unwind — no
// orphaned workflow row, no orphaned run, no orphaned discussion or
// message.
//
// Without this guarantee, a crash mid-batch would leave half-committed
// state that corrupts the runs list + the workflow registry forever.
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn create_batch_run_rolls_back_on_discussion_fk_violation() {
    let conn = test_db();
    let qp = sample_qp_for_batch("qp-rollback-fk");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    // Sanity : capture row counts BEFORE the call so we can assert
    // "nothing changed" after rollback.
    let workflows_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM workflows", [], |r| r.get(0))
        .unwrap();
    let runs_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM workflow_runs", [], |r| r.get(0))
        .unwrap();
    let discs_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM discussions", [], |r| r.get(0))
        .unwrap();
    let msgs_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();

    // Inject the failure : route the batch at a parent_run_id that does
    // NOT exist in workflow_runs. `workflow_runs.parent_run_id` carries an
    // FK (migration 030_workflow_run_parent.sql) — `insert_run` raises a
    // SQLITE_CONSTRAINT_FOREIGNKEY when the parent doesn't exist. The
    // failure fires AFTER `ensure_batch_placeholder_workflow` has
    // already inserted the placeholder workflow row, so the rollback
    // has real work to undo.
    let result = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-rollback-1".into(),
                    prompt: "x".into(),
                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-rollback-2".into(),
                    prompt: "y".into(),
                    agent_override: None,
                },
                crate::db::batch_launch::BatchItemInput {
                    title: "EW-rollback-3".into(),
                    prompt: "z".into(),
                    agent_override: None,
                },
            ],
            batch_name: Some("Rollback test".into()),
            project_id: None,
            parent_run_id: Some("run-that-does-not-exist".into()),
            author_pseudo: Some("TestUser".into()),
            author_avatar_email: Some("test@example.com".into()),
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    );

    let err_msg = match result {
        Ok(_) => panic!("create_batch_run must return Err when a child discussion FK violates"),
        Err(e) => format!("{}", e).to_lowercase(),
    };
    assert!(
        err_msg.contains("foreign") || err_msg.contains("constraint"),
        "expected FK / constraint error, got: {err_msg}"
    );

    // The whole transaction must be unwound. Counts after the failed
    // call MUST match counts before — no orphaned rows anywhere.
    let workflows_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM workflows", [], |r| r.get(0))
        .unwrap();
    let runs_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM workflow_runs", [], |r| r.get(0))
        .unwrap();
    let discs_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM discussions", [], |r| r.get(0))
        .unwrap();
    let msgs_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();

    assert_eq!(
        workflows_after, workflows_before,
        "placeholder workflow leaked despite rollback (INSERT OR IGNORE survived)"
    );
    assert_eq!(
        runs_after, runs_before,
        "workflow_run row leaked despite rollback"
    );
    assert_eq!(
        discs_after, discs_before,
        "discussion row leaked despite rollback"
    );
    assert_eq!(
        msgs_after, msgs_before,
        "message row leaked despite rollback"
    );
}

#[test]
fn create_batch_run_subsequent_call_after_rollback_succeeds_cleanly() {
    // Companion to the rollback test : after the failed call rolls back,
    // a SECOND call with a clean (existing) project_id MUST succeed.
    // Regression guard against "rollback leaves the connection in a bad
    // transactional state" (a known SQLite footgun if BEGIN/ROLLBACK
    // pairing is mishandled).
    let conn = test_db();
    let project = sample_project("p-clean", "CleanProject");
    crate::db::projects::insert_project(&conn, &project).unwrap();
    let qp = sample_qp_for_batch("qp-after-rollback");
    crate::db::quick_prompts::insert_quick_prompt(&conn, &qp).unwrap();

    // 1st call — fails on bogus parent_run_id (FK on workflow_runs.id).
    let bad = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "EW-bad".into(),
                prompt: "x".into(),
                agent_override: None,
            }],
            batch_name: None,
            project_id: None,
            parent_run_id: Some("run-that-does-not-exist".into()),
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    );
    assert!(bad.is_err());

    // 2nd call — points at a real project, must succeed.
    let good = crate::db::batch_launch::create_batch_run(
        &conn,
        crate::db::batch_launch::CreateBatchRunInput {
            quick_prompt: &qp,
            items: vec![crate::db::batch_launch::BatchItemInput {
                title: "EW-good".into(),
                prompt: "y".into(),
                agent_override: None,
            }],
            batch_name: None,
            project_id: Some("p-clean".into()),
            parent_run_id: None,
            author_pseudo: None,
            author_avatar_email: None,
            language: "fr".into(),
            workspace_mode: "Direct".into(),
            chain_prompt_ids: Vec::new(),
            base_branch: None,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    );
    assert!(good.is_ok(), "subsequent call after rollback must succeed");
    let out = good.unwrap();
    assert_eq!(out.batch_total, 1);
    assert_eq!(out.discussion_ids.len(), 1);
}

// ── foreach per-sub-run metrics backfill (read-time) ────────────────────────

/// Minimal StepResult carrying a foreach envelope — serde defaults fill the
/// many optional snapshot fields so the test isn't a fragile 15-field literal.
fn foreach_step_result(output: String) -> StepResult {
    serde_json::from_value(serde_json::json!({
        "step_name": "fanout",
        "status": "Success",
        "output": output,
        "tokens_used": 0,
        "duration_ms": 0,
    }))
    .expect("minimal StepResult")
}

fn foreach_envelope(items: serde_json::Value) -> String {
    let data = serde_json::json!({
        "mode": "foreach", "total": 2, "succeeded": 2, "failed": 0,
        // last_output embeds a nested ---END_STEP_OUTPUT--- (run-15 shape) so
        // every test exercises the "slice on the LAST end marker" path.
        "last_output": "child done\n---STEP_OUTPUT---\n{\"data\":{},\"status\":\"OK\"}\n---END_STEP_OUTPUT---",
        "child_run_id": "child-b",
        "items": items,
    });
    crate::workflows::step_output_format::format_step_output(data, "OK", "sum", None, &["OK"])
}

#[test]
fn backfill_foreach_output_fills_missing_metrics_and_preserves_markers() {
    let output = foreach_envelope(serde_json::json!([
        {"item": 0, "id": "pr-1", "status": "Success", "child_run_id": "child-a"},
        {"item": 1, "id": "pr-2", "status": "MechanicalApplied", "child_run_id": null},
    ]));
    let mut metrics = std::collections::HashMap::new();
    metrics.insert("child-a".to_string(), (1500u64, Some(45200u64)));

    let patched = crate::db::workflows::backfill_foreach_output(&output, &metrics)
        .expect("child-a item enriched");

    // Wrapper is untouched: markers, signal, and the nested last_output survive.
    assert!(patched.contains("---STEP_OUTPUT---"));
    assert!(patched.ends_with("[SIGNAL: OK]"));
    let env = crate::workflows::step_output_format::parse_envelope_for_test(&patched);
    assert!(env["data"]["last_output"]
        .as_str()
        .unwrap()
        .contains("---END_STEP_OUTPUT---"));

    let items = env["data"]["items"].as_array().unwrap();
    assert_eq!(items[0]["tokens"], 1500);
    assert_eq!(items[0]["duration_ms"], 45200);
    // MechanicalApplied item has no child run → left as "—" (no tokens key).
    assert!(items[1].get("tokens").is_none());
}

#[test]
fn backfill_foreach_output_leaves_already_stamped_items_untouched() {
    // A NEW-run envelope: the writer already embedded authoritative values.
    let output = foreach_envelope(serde_json::json!([
        {"item": 0, "id": "pr-1", "status": "Success", "child_run_id": "child-a", "tokens": 42, "duration_ms": 1000},
        {"item": 1, "id": "pr-2", "status": "Success", "child_run_id": "child-b", "tokens": 7, "duration_ms": 500},
    ]));
    let mut metrics = std::collections::HashMap::new();
    metrics.insert("child-a".to_string(), (9999u64, Some(9999u64)));
    // Nothing missing → no rewrite, and the writer value is never overridden.
    assert!(crate::db::workflows::backfill_foreach_output(&output, &metrics).is_none());
}

#[test]
fn backfill_foreach_output_fills_only_the_missing_field() {
    // Partial item: has `tokens` but NOT `duration_ms` → the duration must still
    // be backfilled, and the existing tokens must not be overridden (per-field
    // contract; matches the fn's docstring).
    let output = foreach_envelope(serde_json::json!([
        {"item": 0, "id": "pr-1", "status": "Success", "child_run_id": "child-a", "tokens": 111},
    ]));
    let mut metrics = std::collections::HashMap::new();
    metrics.insert("child-a".to_string(), (999u64, Some(45200u64)));

    let patched = crate::db::workflows::backfill_foreach_output(&output, &metrics)
        .expect("missing duration_ms is backfilled even though tokens is present");
    let env = crate::workflows::step_output_format::parse_envelope_for_test(&patched);
    let it = &env["data"]["items"][0];
    assert_eq!(it["tokens"], 111, "existing tokens must not be overridden");
    assert_eq!(
        it["duration_ms"], 45200,
        "missing duration backfilled from child metrics"
    );
}

#[test]
fn backfill_foreach_output_ignores_non_foreach_and_junk() {
    let m: std::collections::HashMap<String, (u64, Option<u64>)> = std::collections::HashMap::new();
    let single = crate::workflows::step_output_format::format_step_output(
        serde_json::json!({"child_run_id": "x", "child_status": "Success"}),
        "OK",
        "s",
        None,
        &["OK"],
    );
    assert!(
        crate::db::workflows::backfill_foreach_output(&single, &m).is_none(),
        "non-foreach envelope"
    );
    assert!(
        crate::db::workflows::backfill_foreach_output("free text", &m).is_none(),
        "no markers"
    );
    assert!(
        crate::db::workflows::backfill_foreach_output(
            "---STEP_OUTPUT---\n{not json\n---END_STEP_OUTPUT---",
            &m
        )
        .is_none(),
        "unparseable inner JSON"
    );
}

#[test]
fn get_run_backfills_foreach_child_metrics_from_child_rows() {
    let conn = test_db();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("parent-wf")).unwrap();
    crate::db::workflows::insert_workflow(&conn, &sample_workflow("child-wf")).unwrap();

    // Parent run with a foreach step whose items lack tokens/duration
    // (a run produced before the writer embedded them).
    let output = foreach_envelope(serde_json::json!([
        {"item": 0, "id": "pr-1", "status": "Success", "child_run_id": "child-a"},
        {"item": 1, "id": "pr-2", "status": "Success", "child_run_id": "child-b"},
    ]));
    let mut parent = sample_run("parent-run-1", "parent-wf");
    parent.step_results = vec![foreach_step_result(output)];
    crate::db::workflows::insert_run(&conn, &parent).unwrap();

    let mk_child = |id: &str, tokens: u64, dur_ms: i64| {
        let mut c = sample_run(id, "child-wf");
        c.run_type = "subworkflow".into();
        c.parent_run_id = Some("parent-run-1".into());
        c.status = RunStatus::Success;
        c.tokens_used = tokens;
        c.finished_at = Some(c.started_at + chrono::Duration::milliseconds(dur_ms));
        c
    };
    crate::db::workflows::insert_run(&conn, &mk_child("child-a", 1500, 45200)).unwrap();
    crate::db::workflows::insert_run(&conn, &mk_child("child-b", 900, 12000)).unwrap();

    let run = crate::db::workflows::get_run(&conn, "parent-run-1")
        .unwrap()
        .unwrap();
    let env =
        crate::workflows::step_output_format::parse_envelope_for_test(&run.step_results[0].output);
    let items = env["data"]["items"].as_array().unwrap();
    assert_eq!(
        items[0]["tokens"], 1500,
        "child-a tokens joined from its run row"
    );
    assert_eq!(
        items[0]["duration_ms"], 45200,
        "child-a duration = finished - started"
    );
    assert_eq!(items[1]["tokens"], 900);
    assert_eq!(items[1]["duration_ms"], 12000);
}

// ─── KT-842 (KT-819/3) — audit run survives the backend that launched it ──

#[tokio::test]
async fn restarting_kronn_interrupts_an_orphaned_audit_run_and_keeps_it_resumable() {
    // A real restart, not just a call to the reconcile function: drop the
    // `Database` (no `cancel_audit`, no clean shutdown — exactly what a
    // crash or `kill -9` leaves behind) and reopen the SAME file, which is
    // what `main.rs` does on the next boot via `Database::open`.
    let tmp = tempfile::TempDir::new().unwrap();
    let db_path = tmp.path().join("kt842-restart.db");

    {
        let db = crate::db::Database::open_path(&db_path).unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-kt842', 'KT842', '/tmp/kt842', datetime('now'), datetime('now'))",
                [],
            )?;
            crate::db::audit_runs::insert_running(
                conn,
                "run-kt842",
                "p-kt842",
                "Full",
                "ClaudeCode",
                Utc::now(),
            )?;
            crate::db::audit_runs::update_last_completed_step(conn, "run-kt842", 4)
        })
        .await
        .unwrap();
        // `db` dropped here with the row still `Running` — the orphan a
        // real crash leaves behind.
    }

    // "Restart Kronn": `open_path` runs the exact same boot-time reconcile
    // as `open_path_for_backend_boot` (the audit_runs reconcile isn't
    // gated on `recover_commit_leases`).
    let db2 = crate::db::Database::open_path(&db_path).unwrap();
    let resumable = db2
        .with_conn(|conn| crate::db::audit_runs::latest_resumable(conn, "p-kt842"))
        .await
        .unwrap()
        .expect("the orphaned run must be resumable after a restart");
    assert_eq!(resumable.id, "run-kt842");
    assert_eq!(resumable.status, "Interrupted");
    assert_eq!(
        resumable.last_completed_step, 4,
        "progress must survive the restart so resume picks up at step 5"
    );
}

#[test]
fn batch_summaries_name_the_parent_workflow_and_count_its_runs_from_the_oldest() {
    // KT-983 — the parent lookup was rewritten to stay cheap on a large base;
    // the label it produces must not change.
    let conn = test_db();
    let mut workflow = sample_workflow("wf-cron");
    workflow.name = "Framing — analyse".into();
    crate::db::workflows::insert_workflow(&conn, &workflow).unwrap();
    let base = Utc::now() - chrono::Duration::hours(3);
    for (index, id) in ["run-1", "run-2", "run-3"].iter().enumerate() {
        let mut run = sample_run(id, "wf-cron");
        run.started_at = base + chrono::Duration::minutes(index as i64);
        crate::db::workflows::insert_run(&conn, &run).unwrap();
    }
    crate::db::workflows::ensure_batch_placeholder_workflow(&conn, "qp-s", "TestQP", None).unwrap();
    for (id, parent) in [
        ("b-2", Some("run-2")),
        ("b-3", Some("run-3")),
        ("b-manual", None),
    ] {
        let mut batch = sample_batch_run(id, "qp-s", 1);
        batch.parent_run_id = parent.map(str::to_string);
        crate::db::workflows::insert_run(&conn, &batch).unwrap();
    }

    let summaries = crate::db::workflows::list_batch_run_summaries(&conn).unwrap();
    let summary = |id: &str| summaries.iter().find(|s| s.run_id == id).unwrap();
    assert_eq!(
        summary("b-2").parent_workflow_id.as_deref(),
        Some("wf-cron")
    );
    assert_eq!(
        summary("b-2").parent_workflow_name.as_deref(),
        Some("Framing — analyse")
    );
    assert_eq!(summary("b-2").parent_run_sequence, Some(2));
    assert_eq!(summary("b-3").parent_run_sequence, Some(3));
    assert_eq!(
        summary("b-manual").parent_workflow_id,
        None,
        "a manual batch has no parent"
    );
    assert_eq!(summary("b-manual").parent_run_sequence, None);
}

#[tokio::test]
async fn a_dedicated_read_holds_neither_shared_connection() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db = std::sync::Arc::new(
        crate::db::Database::open_path(&tmp.path().join("dedicated.db")).unwrap(),
    );
    if !read_companion_available(&db) {
        return;
    }
    let (inside_tx, inside_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let db_r = db.clone();
    let reader = tokio::spawn(async move {
        db_r.with_dedicated_read_conn(move |conn| {
            let _ = inside_tx.send(());
            let _ = release_rx.recv_timeout(std::time::Duration::from_secs(20));
            conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get::<_, i64>(0))
                .map_err(Into::into)
        })
        .await
    });
    inside_rx.await.unwrap();

    let limit = std::time::Duration::from_secs(10);
    let wrote = tokio::time::timeout(
        limit,
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-dr', 'DR', '/tmp/dr', datetime('now'), datetime('now'))",
                [],
            )
            .map_err(Into::into)
        }),
    )
    .await;
    let read = tokio::time::timeout(
        limit,
        db.with_read_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get::<_, i64>(0))
                .map_err(Into::into)
        }),
    )
    .await;
    let _ = release_tx.send(());
    assert!(wrote.is_ok(), "the writer waited for the dedicated read");
    assert!(
        read.is_ok(),
        "the read companion waited for the dedicated read"
    );
    assert_eq!(
        reader.await.unwrap().unwrap(),
        1,
        "it reads the committed write"
    );
}

// ─── KT-1122 — the validation repair runs when the backend boots ─────────

/// a PHP site's shape, written into a database FILE, then reopened the
/// way the backend boots (`open_path_for_backend_boot`): the repair must have
/// run by itself — no caller invokes `audit_validation::repair`.
#[tokio::test]
async fn booting_the_backend_repairs_stale_validations_idempotently() {
    const PROMPT: &str =
        "Validez.\n\n## Sortie\némettez la phrase exacte : \"KRONN:VALIDATION_COMPLETE\".";
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("kronn.db");

    let before_boot = crate::db::Database::open_path(&path).unwrap();
    before_boot
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p1', 'P', '/tmp/p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            for (id, created, archived) in [
                ("linked", "2026-08-28T20:00:00+00:00", 1),
                ("april", "2026-04-02T10:00:00+00:00", 0),
            ] {
                conn.execute(
                    "INSERT INTO discussions
                     (id, project_id, title, agent, language, created_at, updated_at, archived)
                     VALUES (?1, 'p1', 'Validation audit AI', 'ClaudeCode', 'fr', ?2, ?2, ?3)",
                    rusqlite::params![id, created, archived],
                )?;
            }
            let messages = [
                ("l0", "linked", 0, "User", PROMPT),
                (
                    "l1",
                    "linked",
                    1,
                    "Agent",
                    "Fin.\nKRONN:VALIDATION_COMPLETE",
                ),
                ("l2", "linked", 2, "Agent", "Commit pushed for PR #34"),
                ("a0", "april", 0, "User", PROMPT),
            ];
            for (id, disc, order, role, content) in messages {
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, tokens_used)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
                    rusqlite::params![
                        id,
                        disc,
                        role,
                        content,
                        format!("2026-08-28T21:{order:02}:00+00:00"),
                        order
                    ],
                )?;
            }
            let started = Utc
                .with_ymd_and_hms(2026, 8, 28, 19, 0, 0)
                .single()
                .ok_or_else(|| anyhow::anyhow!("date"))?;
            crate::db::audit_runs::insert_running(conn, "r1", "p1", "Full", "ClaudeCode", started)?;
            crate::db::audit_runs::complete(
                conn,
                "r1",
                started,
                "Completed",
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                100,
                None,
                None,
            )?;
            crate::db::audit_runs::set_validation_discussion(conn, "r1", "linked")?;
            Ok(())
        })
        .await
        .unwrap();
    // Seeded as a past backend left it: nothing recognised, nothing archived.
    let untouched = before_boot
        .with_read_conn(|conn| {
            let record = crate::db::audit_validation::record(conn, "r1")?;
            let april: bool = conn.query_row(
                "SELECT archived FROM discussions WHERE id='april'",
                [],
                |r| r.get(0),
            )?;
            Ok((record.completed_at, april))
        })
        .await
        .unwrap();
    assert_eq!(untouched, (None, false));
    drop(before_boot);

    for boot in 0..2 {
        let booted = crate::db::Database::open_path_for_backend_boot(&path).unwrap();
        let (completed_message, april_archived, linked_archived) = booted
            .with_read_conn(|conn| {
                let record = crate::db::audit_validation::record(conn, "r1")?;
                let archived = |id: &str| -> rusqlite::Result<bool> {
                    conn.query_row(
                        "SELECT archived FROM discussions WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )
                };
                Ok((
                    record.completed_message_id,
                    archived("april")?,
                    archived("linked")?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(
            completed_message.as_deref(),
            Some("l1"),
            "boot {boot}: the earliest clean signal is the completion"
        );
        assert!(
            april_archived,
            "boot {boot}: the stale validation is archived"
        );
        assert!(linked_archived, "boot {boot}: the linked one is untouched");
    }
}
