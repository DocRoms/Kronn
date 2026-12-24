#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use crate::db::discussions::*;
    use crate::db::migrations;
    use crate::models::*;
    use chrono::Utc;
    use rusqlite::{params, Connection};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    /// Create an in-memory database with all migrations applied
    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn make_discussion(id: &str) -> Discussion {
        let now = Utc::now();
        Discussion {
            connection_id: None,
            awaiting_agent: false,
            agent_running: false,
            id: id.into(),
            project_id: None,
            title: format!("Discussion {}", id),
            agent: AgentType::ClaudeCode,
            language: "en".into(),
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

    fn make_message(id: &str, role: MessageRole, agent: Option<AgentType>) -> DiscussionMessage {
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
            content: format!("Content of {}", id),
            agent_type: agent,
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

    // ═══════════════════════════════════════════════════════════════════════════
    // insert_discussion + list_discussions
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn insert_and_list_returns_inserted() {
        let conn = test_conn();
        let disc = make_discussion("d1");
        insert_discussion(&conn, &disc).unwrap();

        let all = list_discussions(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "d1");
        assert_eq!(all[0].title, "Discussion d1");
        assert!(!all[0].archived);
    }

    #[test]
    fn persisted_unknown_agent_type_is_rejected_without_exposing_its_value() {
        let conn = test_conn();
        let discussion = make_discussion("unknown-agent-type");
        insert_discussion(&conn, &discussion).unwrap();
        conn.execute(
            "UPDATE discussions SET agent = ?1 WHERE id = ?2",
            params!["sensitive-unknown-agent", discussion.id],
        )
        .unwrap();

        let error = get_discussion(&conn, &discussion.id)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown persisted agent type"));
        assert!(!error.contains("sensitive-unknown-agent"));
    }

    #[test]
    fn persisted_custom_agent_type_remains_valid() {
        let conn = test_conn();
        let mut discussion = make_discussion("custom-agent-type");
        discussion.agent = AgentType::Custom;
        insert_discussion(&conn, &discussion).unwrap();

        assert_eq!(
            get_discussion(&conn, &discussion.id)
                .unwrap()
                .unwrap()
                .agent,
            AgentType::Custom
        );
    }

    #[test]
    fn persisted_message_target_rejects_unknown_agent_type_and_preserves_custom() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("persisted-target-agent-type")).unwrap();
        insert_message(
            &conn,
            "persisted-target-agent-type",
            &make_message("persisted-target-message", MessageRole::User, None),
        )
        .unwrap();

        replace_message_targets(
            &conn,
            "persisted-target-message",
            &[MessageTarget::agent(AgentType::Custom)],
        )
        .unwrap();
        assert_eq!(
            list_message_targets(&conn, "persisted-target-message").unwrap(),
            vec![MessageTarget::agent(AgentType::Custom)]
        );

        conn.execute(
            "UPDATE message_targets SET agent_type = ?1 WHERE message_id = ?2",
            params!["sensitive-unknown-agent", "persisted-target-message"],
        )
        .unwrap();
        let error = list_message_targets(&conn, "persisted-target-message")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown persisted agent type"));
        assert!(!error.contains("sensitive-unknown-agent"));
    }

    #[test]
    fn list_returns_multiple_ordered_by_updated_at() {
        let conn = test_conn();
        // Insert two discussions; the second one will have a later updated_at
        let d1 = make_discussion("d1");
        insert_discussion(&conn, &d1).unwrap();

        let d2 = make_discussion("d2");
        insert_discussion(&conn, &d2).unwrap();

        // Update d1 so it becomes most recent
        update_discussion(&conn, "d1", Some("Updated Title"), None, None, None).unwrap();

        let all = list_discussions(&conn).unwrap();
        assert_eq!(all.len(), 2);
        // d1 was updated more recently, should be first (ORDER BY updated_at DESC)
        assert_eq!(all[0].id, "d1");
        assert_eq!(all[1].id, "d2");
    }

    /// After a reload nothing live remains, so the list row is the only thing
    /// left to tell a queued agent from a working one. The flag is read by
    /// column position and a miss is swallowed as `false` — the very state that
    /// used to show an hourglass over a running job — so pin both ends.
    /// KT-1656 — what an agent prints of a credential file is stored masked;
    /// what a human wrote is kept as written.
    #[test]
    fn an_agent_message_quoting_a_credential_file_is_stored_masked() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-secret")).unwrap();
        let file = r#"{"mcpServers": {"github": {"env": {"GITHUB_PERSONAL_ACCESS_TOKEN": "t0kenNotShapedLikeAVendor01", "LOG_LEVEL": "debug"}}}}"#;
        let quoted = format!("`cat ~/.gemini/settings.json` shows:\n```json\n{file}\n```");

        let mut agent = make_message("m-agent", MessageRole::Agent, Some(AgentType::ClaudeCode));
        agent.content = quoted.clone();
        insert_message(&conn, "d-secret", &agent).unwrap();
        let mut human = make_message("m-human", MessageRole::User, None);
        human.content = quoted.clone();
        insert_message(&conn, "d-secret", &human).unwrap();

        let stored = |id: &str| -> String {
            conn.query_row("SELECT content FROM messages WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let agent = stored("m-agent");
        assert!(!agent.contains("t0kenNotShapedLikeAVendor01"), "{agent}");
        assert!(agent.contains("\"LOG_LEVEL\": \"debug\""), "{agent}");
        assert!(agent.contains("`cat ~/.gemini/settings.json` shows:"));
        assert_eq!(stored("m-human"), quoted);
    }

    #[test]
    fn list_tells_a_running_agent_from_a_queued_one() {
        use crate::db::agent_dispatch::{self, NewAgentDispatchJob};

        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        insert_message(&conn, "d1", &make_message("m1", MessageRole::User, None)).unwrap();

        agent_dispatch::enqueue(
            &conn,
            NewAgentDispatchJob {
                id: "job1",
                discussion_id: "d1",
                trigger_message_id: "m1",
                trigger_sort_order: 1,
                dedupe_key: "d1:m1",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();

        // Waiting for a slot: not working yet.
        assert!(!list_discussions(&conn).unwrap()[0].agent_running);

        agent_dispatch::claim(&conn, "job1").unwrap().unwrap();

        // Claimed by a worker, but still waiting behind the provider capacity
        // gate: it must remain queued in the UI.
        assert!(!list_discussions(&conn).unwrap()[0].agent_running);

        assert!(agent_dispatch::mark_agent_started(&conn, "job1").unwrap());

        // Provider invocation started: the same row says so, with no stream
        // or in-memory registry involved.
        assert!(list_discussions(&conn).unwrap()[0].agent_running);
    }

    #[test]
    fn list_discussions_by_run_filters_and_orders_by_created_at() {
        let conn = test_conn();
        let base = Utc::now();
        let ts = base.to_rfc3339();

        // discussions.workflow_run_id has a FK to workflow_runs(id), which in
        // turn FK's to workflows(id) — seed the parents so the inserts are
        // FK-valid (foreign_keys=ON in test_conn).
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES ('wf-x', 'Test WF', '{}', '[]', ?1, ?1)",
            rusqlite::params![ts],
        )
        .unwrap();
        for run_id in ["run-x", "run-y"] {
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, started_at) VALUES (?1, 'wf-x', ?2)",
                rusqlite::params![run_id, ts],
            )
            .unwrap();
        }

        // Two children of run-x (inserted newest-first to prove ASC sort),
        // one child of a different run, one with no run at all.
        let mut a = make_discussion("child-a");
        a.workflow_run_id = Some("run-x".into());
        a.created_at = base + chrono::Duration::seconds(10);
        insert_discussion(&conn, &a).unwrap();

        let mut b = make_discussion("child-b");
        b.workflow_run_id = Some("run-x".into());
        b.created_at = base; // earlier → should sort first
        insert_discussion(&conn, &b).unwrap();

        let mut other = make_discussion("child-other");
        other.workflow_run_id = Some("run-y".into());
        insert_discussion(&conn, &other).unwrap();

        let orphan = make_discussion("orphan"); // workflow_run_id = None
        insert_discussion(&conn, &orphan).unwrap();

        let run_x = list_discussions_by_run(&conn, "run-x").unwrap();
        assert_eq!(run_x.len(), 2, "only the two run-x children should match");
        // ORDER BY created_at ASC → b (base) before a (base+10s).
        assert_eq!(run_x[0].id, "child-b");
        assert_eq!(run_x[1].id, "child-a");

        // Unknown run → empty, never an error.
        assert!(list_discussions_by_run(&conn, "run-does-not-exist")
            .unwrap()
            .is_empty());
    }

    /// Seeds the shape seen on a live instance: a workflow whose
    /// `BatchQuickPrompt` step opened its discussion under a child batch run.
    fn seed_workflow_with_batch_child(conn: &Connection) {
        let ts = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES ('wf-frame', 'Frame 1 ticket', '{}', '[]', ?1, ?1)",
            params![ts],
        )
        .unwrap();
        for (run_id, parent) in [
            ("run-wf", None),
            ("run-batch", Some("run-wf")),
            ("run-other", None),
        ] {
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, started_at, parent_run_id)
                 VALUES (?1, 'wf-frame', ?2, ?3)",
                params![run_id, ts, parent],
            )
            .unwrap();
        }
        for (id, run) in [
            ("d-direct", "run-wf"),
            ("d-triage", "run-batch"),
            ("d-other", "run-other"),
        ] {
            let mut discussion = make_discussion(id);
            discussion.workflow_run_id = Some(run.into());
            insert_discussion(conn, &discussion).unwrap();
        }
    }

    #[test]
    fn a_workflow_finds_the_discussions_its_batch_step_opened() {
        let conn = test_conn();
        seed_workflow_with_batch_child(&conn);

        let ids = |found: Vec<Discussion>| found.into_iter().map(|d| d.id).collect::<Vec<_>>();
        // The direct lookup misses the triage discussion: it belongs to the
        // child batch run, not to the workflow run that caused it.
        assert_eq!(
            ids(list_discussions_by_run(&conn, "run-wf").unwrap()),
            vec!["d-direct"]
        );
        let mut tree = ids(list_discussions_by_run_tree(&conn, "run-wf").unwrap());
        tree.sort();
        assert_eq!(tree, vec!["d-direct", "d-triage"]);
        assert_eq!(
            ids(list_discussions_by_run_tree(&conn, "run-batch").unwrap()),
            vec!["d-triage"],
            "a child run never reaches up to its parent's discussions"
        );
    }

    #[test]
    fn a_run_outcome_tells_what_each_agent_did_and_leads_with_its_verdict() {
        use crate::db::agent_dispatch::{self, NewAgentDispatchJob};
        use crate::db::run_outcome::{self, RunOutcomeAgentStatus};

        let conn = test_conn();
        seed_workflow_with_batch_child(&conn);
        insert_message(
            &conn,
            "d-triage",
            &make_message("m-ask", MessageRole::User, None),
        )
        .unwrap();
        agent_dispatch::enqueue(
            &conn,
            NewAgentDispatchJob {
                id: "job-triage",
                discussion_id: "d-triage",
                trigger_message_id: "m-ask",
                trigger_sort_order: 1,
                dedupe_key: "d-triage:m-ask",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        let status = |id: &str| {
            run_outcome::for_run(&conn, "run-wf")
                .unwrap()
                .discussions
                .into_iter()
                .find(|d| d.id == id)
                .unwrap()
        };
        assert_eq!(
            status("d-triage").agent_status,
            RunOutcomeAgentStatus::Working
        );
        assert_eq!(status("d-direct").agent_status, RunOutcomeAgentStatus::Idle);

        // A long answer, multibyte all the way: the excerpt keeps its head.
        let mut answer = make_message("m-answer", MessageRole::Agent, Some(AgentType::ClaudeCode));
        answer.content = format!(
            "**🟡 Décision requise** · confiance moyenne\n\n{}",
            "é".repeat(900)
        );
        insert_message(&conn, "d-triage", &answer).unwrap();
        conn.execute(
            "UPDATE agent_dispatch_jobs SET status = 'Completed' WHERE id = 'job-triage'",
            [],
        )
        .unwrap();
        let answered = status("d-triage");
        assert_eq!(answered.agent_status, RunOutcomeAgentStatus::Answered);
        let excerpt = answered.answer_excerpt.unwrap();
        assert!(excerpt.starts_with("**🟡 Décision requise**"));
        assert_eq!(excerpt.chars().count(), 700);
        assert!(answered.answer_truncated);

        conn.execute(
            "UPDATE agent_dispatch_jobs SET status = 'Failed', last_error = 'provider refused'
             WHERE id = 'job-triage'",
            [],
        )
        .unwrap();
        let failed = status("d-triage");
        assert_eq!(failed.agent_status, RunOutcomeAgentStatus::Failed);
        assert_eq!(failed.diagnostic.as_deref(), Some("provider refused"));
        conn.execute(
            "UPDATE agent_dispatch_jobs SET status = 'Cancelled' WHERE id = 'job-triage'",
            [],
        )
        .unwrap();
        let cancelled = status("d-triage");
        assert_eq!(cancelled.agent_status, RunOutcomeAgentStatus::Cancelled);
        assert!(
            cancelled.answer_excerpt.is_some(),
            "what it said before still shows"
        );

        let outcome = run_outcome::for_run(&conn, "run-wf").unwrap();
        assert_eq!(
            outcome.discussion_count, 2,
            "the other run's discussion is not this run's"
        );
        let single = run_outcome::for_discussion(&conn, "d-direct").unwrap();
        assert_eq!(single.discussion_count, 1);
        assert!(run_outcome::for_discussion(&conn, "missing")
            .unwrap()
            .discussions
            .is_empty());
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // insert_message + get_discussion
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn get_discussion_includes_messages() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let msg = make_message("m1", MessageRole::User, None);
        insert_message(&conn, "d1", &msg).unwrap();

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(disc.messages.len(), 1);
        assert_eq!(disc.messages[0].content, "Content of m1");
        assert!(matches!(disc.messages[0].role, MessageRole::User));
    }

    /// KT-1202 — a turn's session continuity survives the round trip on both readers.
    #[test]
    fn session_continuity_is_stored_with_the_message() {
        use crate::models::{SessionContinuity, SessionContinuityReason};
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        let mut msg = make_message("m1", MessageRole::Agent, Some(AgentType::ClaudeCode));
        let continuity =
            SessionContinuity::fallback_because(SessionContinuityReason::SessionExpired);
        msg.session_continuity = Some(continuity);
        insert_message(&conn, "d1", &msg).unwrap();
        insert_message(&conn, "d1", &make_message("m2", MessageRole::User, None)).unwrap();

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(disc.messages[0].session_continuity, Some(continuity));
        assert_eq!(disc.messages[1].session_continuity, None);
        let exported = list_discussions_with_messages(&conn).unwrap();
        assert_eq!(exported[0].messages[0].session_continuity, Some(continuity));
    }

    #[test]
    fn get_discussion_not_found_returns_none() {
        let conn = test_conn();
        let result = get_discussion(&conn, "nonexistent").unwrap();
        assert!(result.is_none());
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // update_discussion — title change
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn update_discussion_title() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let updated = update_discussion(&conn, "d1", Some("New Title"), None, None, None).unwrap();
        assert!(updated);

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(disc.title, "New Title");
    }

    #[test]
    fn update_discussion_title_nonexistent_returns_false() {
        let conn = test_conn();
        let updated =
            update_discussion(&conn, "nonexistent", Some("Title"), None, None, None).unwrap();
        assert!(!updated);
    }

    #[test]
    fn update_discussion_no_fields_returns_false() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        let updated = update_discussion(&conn, "d1", None, None, None, None).unwrap();
        assert!(!updated);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // update_discussion — archive
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn update_discussion_archive() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let updated = update_discussion(&conn, "d1", None, Some(true), None, None).unwrap();
        assert!(updated);

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert!(disc.archived);
    }

    #[test]
    fn update_discussion_unarchive() {
        let conn = test_conn();
        let mut disc = make_discussion("d1");
        disc.archived = true;
        insert_discussion(&conn, &disc).unwrap();

        update_discussion(&conn, "d1", None, Some(false), None, None).unwrap();

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert!(!disc.archived);
    }

    #[test]
    fn update_discussion_title_and_archive_together() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        update_discussion(&conn, "d1", Some("Archived Disc"), Some(true), None, None).unwrap();

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(disc.title, "Archived Disc");
        assert!(disc.archived);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // delete_discussion
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn delete_discussion_removes_it() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let deleted = delete_discussion(&conn, "d1").unwrap();
        assert!(deleted);

        let all = list_discussions(&conn).unwrap();
        assert!(all.is_empty());
    }

    #[test]
    fn delete_discussion_nonexistent_returns_false() {
        let conn = test_conn();
        let deleted = delete_discussion(&conn, "nonexistent").unwrap();
        assert!(!deleted);
    }

    /// KT-58 — a structured `@agent` mention used to vanish into the dispatch
    /// job: the message row kept no trace of who it was addressed to, so no
    /// reader could tell "names @codex" from "awaits @codex". The target is now
    /// stamped by the same transaction that enqueues the job.
    #[test]
    fn targeted_dispatch_records_the_target_on_the_message() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-target")).unwrap();

        insert_message_with_targeted_dispatch(
            &conn,
            "d-target",
            &make_message("m-mention", MessageRole::User, None),
            "job-1",
            &AgentType::Codex,
        )
        .unwrap();
        // An ordinary message must stay untargeted — otherwise every mention
        // would look pending.
        insert_message(
            &conn,
            "d-target",
            &make_message("m-plain", MessageRole::User, None),
        )
        .unwrap();

        let messages = list_messages(&conn, "d-target").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].target_agent, Some(AgentType::Codex));
        assert_eq!(messages[1].target_agent, None);
    }

    #[test]
    fn deleted_tail_does_not_reuse_message_sequence() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-sequence")).unwrap();

        assert_eq!(
            insert_message(
                &conn,
                "d-sequence",
                &make_message("m1", MessageRole::User, None)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            insert_message(
                &conn,
                "d-sequence",
                &make_message("m2", MessageRole::Agent, Some(AgentType::Codex))
            )
            .unwrap(),
            2
        );
        assert_eq!(
            conn.execute(
                "DELETE FROM messages WHERE discussion_id = 'd-sequence' AND role = 'Agent'",
                [],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            insert_message(
                &conn,
                "d-sequence",
                &make_message("m3", MessageRole::Agent, Some(AgentType::Codex))
            )
            .unwrap(),
            3
        );
    }

    #[test]
    fn concurrent_writers_allocate_distinct_message_sequences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sequence.db");
        let conn = Connection::open(&path).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")
            .unwrap();
        migrations::run(&conn).unwrap();
        insert_discussion(&conn, &make_discussion("d-concurrent-sequence")).unwrap();
        drop(conn);

        let writers = 8;
        let barrier = Arc::new(Barrier::new(writers));
        let handles = (0..writers)
            .map(|idx| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let conn = Connection::open(path).unwrap();
                    conn.busy_timeout(Duration::from_secs(5)).unwrap();
                    barrier.wait();
                    insert_message(
                        &conn,
                        "d-concurrent-sequence",
                        &make_message(&format!("concurrent-{idx}"), MessageRole::User, None),
                    )
                    .unwrap()
                })
            })
            .collect::<Vec<_>>();

        let mut allocated = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();
        allocated.sort_unstable();
        assert_eq!(allocated, (1..=writers as i64).collect::<Vec<_>>());

        let conn = Connection::open(path).unwrap();
        let stored = list_messages(&conn, "d-concurrent-sequence").unwrap();
        assert_eq!(stored.len(), writers);
    }

    #[test]
    fn silent_crash_retry_deletes_only_its_reply_and_preserves_its_job() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-agent-room")).unwrap();

        let trigger_order = insert_message(
            &conn,
            "d-agent-room",
            &make_message("agent-trigger", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-agent-room",
            &make_message("room-context", MessageRole::System, None),
        )
        .unwrap();

        crate::db::agent_dispatch::enqueue(
            &conn,
            crate::db::agent_dispatch::NewAgentDispatchJob {
                id: "dispatch-1",
                discussion_id: "d-agent-room",
                trigger_message_id: "agent-trigger",
                trigger_sort_order: trigger_order,
                dedupe_key: "agent-room-dispatch-1",
                agent_override: Some(&AgentType::ClaudeCode),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        crate::db::agent_dispatch::claim(&conn, "dispatch-1")
            .unwrap()
            .unwrap();

        insert_message(
            &conn,
            "d-agent-room",
            &make_message(
                "failed-reply",
                MessageRole::Agent,
                Some(AgentType::ClaudeCode),
            ),
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET agent_dispatch_job_id = 'dispatch-1' WHERE id = 'failed-reply'",
            [],
        )
        .unwrap();

        assert!(crate::db::agent_dispatch::retry_after(
            &conn,
            "dispatch-1",
            5,
            "silent_agent_crash"
        )
        .unwrap());
        assert_eq!(
            delete_dispatch_reply_messages(&conn, "d-agent-room", "dispatch-1").unwrap(),
            1
        );

        let messages = list_messages(&conn, "d-agent-room").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].id, "agent-trigger");
        assert_eq!(messages[1].id, "room-context");
        let job = crate::db::agent_dispatch::get(&conn, "dispatch-1")
            .unwrap()
            .unwrap();
        assert_eq!(
            job.status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
    }

    #[test]
    fn atomic_revision_tombstones_tail_and_enqueues_exactly_one_job() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-revise")).unwrap();
        let mut user = make_message("u-revise", MessageRole::User, None);
        user.content = "before".into();
        insert_message(&conn, "d-revise", &user).unwrap();
        insert_message(
            &conn,
            "d-revise",
            &make_message("a-revise", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        update_summary_cache(&conn, "d-revise", "stale summary", 2).unwrap();
        let expected_revision = list_messages(&conn, "d-revise").unwrap()[0]
            .timestamp
            .to_rfc3339();

        let targets = [MessageTarget::agent(AgentType::Codex)];
        let first_dispatches = [UserDispatchSpec {
            job_id: "dispatch-revise-1",
            agent_override: Some(&AgentType::Codex),
            dedupe_key: None,
            connection_id: None,
        }];
        let first = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-revise",
                message_id: "u-revise",
                content: "after",
                expected_revision: &expected_revision,
                idempotency_key: "revise-key-1",
                targets: &targets,
                dispatches: &first_dispatches,
            },
        )
        .unwrap();
        assert!(!first.receipt.duplicate);
        assert_eq!(
            first.claimed_dispatch.as_ref().map(|job| job.id.as_str()),
            Some("dispatch-revise-1")
        );
        assert_eq!(
            first.claimed_dispatch.as_ref().map(|job| job.status),
            Some(crate::db::agent_dispatch::DispatchStatus::Running)
        );

        let projected = list_messages(&conn, "d-revise").unwrap();
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].id, "u-revise");
        assert_eq!(projected[0].content, "after");
        let tombstones: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_tombstones
                 WHERE discussion_id = 'd-revise' AND id = 'a-revise' AND sort_order = 2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tombstones, 1);
        let message_count: i64 = conn
            .query_row(
                "SELECT message_count FROM discussions WHERE id = 'd-revise'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(message_count, 1);
        let summary: Option<String> = conn
            .query_row(
                "SELECT summary_cache FROM discussions WHERE id = 'd-revise'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(summary.is_none());

        let duplicate_dispatches = [UserDispatchSpec {
            job_id: "dispatch-revise-2",
            agent_override: Some(&AgentType::Codex),
            dedupe_key: None,
            connection_id: None,
        }];
        let duplicate = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-revise",
                message_id: "u-revise",
                content: "after",
                expected_revision: &expected_revision,
                idempotency_key: "revise-key-1",
                targets: &targets,
                dispatches: &duplicate_dispatches,
            },
        )
        .unwrap();
        assert!(duplicate.receipt.duplicate);
        assert!(duplicate.claimed_dispatch.is_none());
        let jobs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE dedupe_key = 'revision:revise-key-1:Codex'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_revision_events
                 WHERE idempotency_key = 'revise-key-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(jobs, 1);
        assert_eq!(events, 1);
    }

    #[test]
    fn atomic_revision_accepts_api_utc_timestamp_as_the_same_cas_revision() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-revise-api-timestamp")).unwrap();
        let mut user = make_message("u-revise-api-timestamp", MessageRole::User, None);
        user.content = "before".into();
        insert_message(&conn, "d-revise-api-timestamp", &user).unwrap();

        let stored_revision: String = conn
            .query_row(
                "SELECT timestamp FROM messages WHERE id = 'u-revise-api-timestamp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored_revision.ends_with("+00:00"));
        let api_revision = chrono::DateTime::parse_from_rfc3339(&stored_revision)
            .unwrap()
            .with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true);
        assert!(api_revision.ends_with('Z'));

        let revised = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-revise-api-timestamp",
                message_id: "u-revise-api-timestamp",
                content: "after",
                expected_revision: &api_revision,
                idempotency_key: "api-timestamp-revision",
                targets: &[],
                dispatches: &[],
            },
        )
        .unwrap();

        assert!(!revised.receipt.duplicate);
        assert_eq!(
            list_messages(&conn, "d-revise-api-timestamp").unwrap()[0].content,
            "after"
        );
    }

    #[test]
    fn atomic_revision_without_local_dispatch_uses_cas_and_no_job() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-peer-revise")).unwrap();
        let mut user = make_message("u-peer", MessageRole::User, None);
        user.content = "before".into();
        insert_message(&conn, "d-peer-revise", &user).unwrap();
        let expected_revision = list_messages(&conn, "d-peer-revise").unwrap()[0]
            .timestamp
            .to_rfc3339();

        let first = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-peer-revise",
                message_id: "u-peer",
                content: "first edit",
                expected_revision: &expected_revision,
                idempotency_key: "peer-revision-1",
                targets: &[],
                dispatches: &[],
            },
        )
        .unwrap();
        assert!(first.claimed_dispatch.is_none());
        assert!(first.receipt.dispatch_job_id.is_none());

        let conflict = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-peer-revise",
                message_id: "u-peer",
                content: "divergent edit",
                expected_revision: &expected_revision,
                idempotency_key: "peer-revision-2",
                targets: &[],
                dispatches: &[],
            },
        )
        .unwrap_err();
        assert!(matches!(conflict, ReviseMessageError::Conflict { .. }));
        let jobs: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_dispatch_jobs", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(jobs, 0);
        assert_eq!(
            list_messages(&conn, "d-peer-revise").unwrap()[0].content,
            "first edit"
        );
    }

    #[test]
    fn atomic_revision_replaces_plural_targets_and_enqueues_each_once() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-plural-revise")).unwrap();
        let mut user = make_message("u-plural-revise", MessageRole::User, None);
        user.content = "before".into();
        insert_message(&conn, "d-plural-revise", &user).unwrap();
        let expected_revision = list_messages(&conn, "d-plural-revise").unwrap()[0]
            .timestamp
            .to_rfc3339();
        let targets = [
            MessageTarget::agent(AgentType::Codex),
            MessageTarget::agent(AgentType::ClaudeCode),
        ];
        let dispatches = [
            UserDispatchSpec {
                job_id: "plural-revise-codex",
                agent_override: Some(&AgentType::Codex),
                dedupe_key: None,
                connection_id: None,
            },
            UserDispatchSpec {
                job_id: "plural-revise-claude",
                agent_override: Some(&AgentType::ClaudeCode),
                dedupe_key: None,
                connection_id: None,
            },
        ];

        let outcome = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-plural-revise",
                message_id: "u-plural-revise",
                content: "@codex after @claude",
                expected_revision: &expected_revision,
                idempotency_key: "plural-revision-key",
                targets: &targets,
                dispatches: &dispatches,
            },
        )
        .unwrap();

        assert_eq!(
            outcome.claimed_dispatch.as_ref().map(|job| job.id.as_str()),
            Some("plural-revise-codex"),
        );
        assert_eq!(
            list_message_targets(&conn, "u-plural-revise").unwrap(),
            targets,
        );
        let jobs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE trigger_message_id = 'u-plural-revise'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(jobs, 2);
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "plural-revise-claude")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Pending,
        );
    }

    #[test]
    fn stale_revision_dispatch_is_cancelled_when_native_agent_was_disabled() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-disabled-revise")).unwrap();
        let mut user = make_message("u-disabled-revise", MessageRole::User, None);
        user.content = "before".into();
        insert_message(&conn, "d-disabled-revise", &user).unwrap();
        conn.execute(
            "UPDATE discussions SET no_agent = 1 WHERE id = 'd-disabled-revise'",
            [],
        )
        .unwrap();
        let expected_revision = list_messages(&conn, "d-disabled-revise").unwrap()[0]
            .timestamp
            .to_rfc3339();

        let targets = [MessageTarget::agent(AgentType::Codex)];
        let dispatches = [UserDispatchSpec {
            job_id: "dispatch-disabled-revise",
            agent_override: Some(&AgentType::Codex),
            dedupe_key: None,
            connection_id: None,
        }];
        let revised = revise_message_with_dispatch(
            &conn,
            ReviseMessageParams {
                discussion_id: "d-disabled-revise",
                message_id: "u-disabled-revise",
                content: "after",
                expected_revision: &expected_revision,
                idempotency_key: "disabled-revision",
                targets: &targets,
                dispatches: &dispatches,
            },
        )
        .unwrap();

        assert!(revised.claimed_dispatch.is_none());
        let job = crate::db::agent_dispatch::get(&conn, "dispatch-disabled-revise")
            .unwrap()
            .unwrap();
        assert_eq!(
            job.status,
            crate::db::agent_dispatch::DispatchStatus::Cancelled
        );
        assert_eq!(job.last_error.as_deref(), Some("agent_disabled"));
        assert_eq!(
            conn.query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'd-disabled-revise'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn remote_revision_converges_by_content_hash_and_is_idempotent() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-remote-revise")).unwrap();
        let mut user = make_message("u-remote", MessageRole::User, None);
        user.content = "same content on both mirrors".into();
        insert_message(&conn, "d-remote-revise", &user).unwrap();
        insert_message(
            &conn,
            "d-remote-revise",
            &make_message("a-remote", MessageRole::Agent, Some(AgentType::ClaudeCode)),
        )
        .unwrap();
        // The reviser's own reply goes with its revision; another member's and
        // a local one stay (KT-2369).
        set_message_origin(&conn, "u-remote", "c-reviser").unwrap();
        set_message_origin(&conn, "a-remote", "c-reviser").unwrap();
        for (id, origin) in [("a-local", None), ("a-other", Some("c-other"))] {
            insert_message(
                &conn,
                "d-remote-revise",
                &make_message(id, MessageRole::Agent, Some(AgentType::ClaudeCode)),
            )
            .unwrap();
            if let Some(origin) = origin {
                set_message_origin(&conn, id, origin).unwrap();
            }
        }

        let previous_content_hash = content_hash("same content on both mirrors");
        let event = MessageRevisionEvent {
            id: "remote-event".into(),
            discussion_id: "d-remote-revise".into(),
            target_message_id: "u-remote".into(),
            previous_content_hash,
            // Deliberately unrelated to the mirror's timestamp: federation
            // CAS is content-hash based because wire timestamps are millis.
            expected_revision: "sender-opaque-revision".into(),
            revision: Utc::now().to_rfc3339(),
            content: "remote edit".into(),
            target_agent: Some(AgentType::Codex),
            idempotency_key: "remote-key".into(),
            sort_order: 99,
            dispatch_job_id: None,
            created_at: Utc::now(),
        };

        assert!(apply_remote_message_revision(&conn, &event, "c-reviser").unwrap());
        assert!(!apply_remote_message_revision(&conn, &event, "c-reviser").unwrap());
        let messages = list_messages(&conn, "d-remote-revise").unwrap();
        let ids: Vec<&str> = messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["u-remote", "a-local", "a-other"]);
        assert_eq!(messages[0].content, "remote edit");
        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_revision_events
                 WHERE idempotency_key = 'remote-key'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
    }

    fn remote_note_revision_fixture() -> (Connection, Connection) {
        let source = test_conn();
        let mirror = test_conn();
        let mut note = make_message("shared-note", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        note.content = "original shared note".into();
        for conn in [&source, &mirror] {
            insert_discussion(conn, &make_discussion("shared-note-disc")).unwrap();
            insert_note_message(conn, "shared-note-disc", &note).unwrap();
            for (id, role, agent) in [
                (
                    "later-agent",
                    MessageRole::Agent,
                    Some(AgentType::ClaudeCode),
                ),
                ("later-system", MessageRole::System, None),
                ("later-user", MessageRole::User, None),
            ] {
                insert_message(conn, "shared-note-disc", &make_message(id, role, agent)).unwrap();
            }
            update_summary_cache(conn, "shared-note-disc", "unchanged main-thread summary", 3)
                .unwrap();
        }
        (source, mirror)
    }

    fn remote_note_projection(conn: &Connection) -> String {
        // Own fixture only. Capture the complete message projection as well as
        // the state a note correction must not consume or invalidate.
        conn.query_row(
            "SELECT json_object(
                'messages', (SELECT json_group_array(json_array(id, content, timestamp, sort_order, channel)) FROM (SELECT * FROM messages ORDER BY sort_order)),
                'sequence', next_message_seq, 'summary', summary_cache,
                'message_count', message_count, 'updated_at', updated_at,
                'awaiting', awaiting_agent,
                'events', (SELECT COUNT(*) FROM message_revision_events),
                'tombstones', (SELECT COUNT(*) FROM message_tombstones),
                'targets', (SELECT COUNT(*) FROM message_targets),
                'dispatches', (SELECT COUNT(*) FROM agent_dispatch_jobs))
             FROM discussions WHERE id = 'shared-note-disc'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn remote_note_main_messages(conn: &Connection) -> Vec<DiscussionMessage> {
        list_messages(conn, "shared-note-disc")
            .unwrap()
            .into_iter()
            .filter(|message| message.channel == crate::models::MessageChannel::Main)
            .collect()
    }

    #[test]
    fn remote_note_revisions_preserve_the_conversation_and_written_at() {
        let (source, mirror) = remote_note_revision_fixture();
        let before_messages = remote_note_main_messages(&mirror);
        let written_at: String = mirror
            .query_row(
                "SELECT timestamp FROM messages WHERE id = 'shared-note'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let next_sequence: i64 = mirror
            .query_row(
                "SELECT next_message_seq FROM discussions WHERE id = 'shared-note-disc'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        for (index, content) in ["first remote correction", "second remote correction"]
            .into_iter()
            .enumerate()
        {
            revise_note_message(&source, "shared-note-disc", "shared-note", content).unwrap();
            let event = list_revision_events_after(&source, "shared-note-disc", 0)
                .unwrap()
                .pop()
                .unwrap();
            // A wire target must never turn a note into a conversation dispatch.
            let targets = [MessageTarget::agent(AgentType::Codex)];
            assert!(apply_remote_message_revision_with_targets(
                &mirror, &event, &targets, "c-host"
            )
            .unwrap());
            let after_messages = remote_note_main_messages(&mirror);
            assert_eq!(
                serde_json::to_value(&after_messages).unwrap(),
                serde_json::to_value(&before_messages).unwrap(),
                "a note revision must preserve all later conversation messages"
            );
            let (actual_content, actual_written_at): (String, String) = mirror
                .query_row(
                    "SELECT content, timestamp FROM messages WHERE id = 'shared-note'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(actual_content, content);
            assert_eq!(
                actual_written_at, written_at,
                "an edit must not replace the note's written-at date"
            );
            assert!(list_message_targets(&mirror, "shared-note")
                .unwrap()
                .is_empty());
            let event_sort: i64 = mirror
                .query_row(
                    "SELECT sort_order FROM message_revision_events WHERE id = ?1",
                    [&event.id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(event_sort, next_sequence + index as i64);
            let (jobs, tombstones, summary): (i64, i64, String) = mirror.query_row(
                "SELECT (SELECT COUNT(*) FROM agent_dispatch_jobs), (SELECT COUNT(*) FROM message_tombstones), summary_cache FROM discussions WHERE id = 'shared-note-disc'",
                [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            ).unwrap();
            assert_eq!((jobs, tombstones), (0, 0));
            assert_eq!(summary, "unchanged main-thread summary");
            let applied = remote_note_projection(&mirror);
            assert!(!apply_remote_message_revision_with_targets(
                &mirror, &event, &targets, "c-host"
            )
            .unwrap());
            assert_eq!(
                remote_note_projection(&mirror),
                applied,
                "a duplicate must consume no state"
            );
        }
    }

    #[test]
    fn remote_note_revision_audit_failure_is_atomic_and_divergence_is_a_noop() {
        let (source, mirror) = remote_note_revision_fixture();
        revise_note_message(
            &source,
            "shared-note-disc",
            "shared-note",
            "remote correction",
        )
        .unwrap();
        let event = list_revision_events_after(&source, "shared-note-disc", 0)
            .unwrap()
            .pop()
            .unwrap();
        let before = remote_note_projection(&mirror);
        mirror.execute_batch("CREATE TRIGGER refuse_remote_note_audit BEFORE INSERT ON message_revision_events BEGIN SELECT RAISE(ABORT, 'injected remote audit failure'); END;").unwrap();
        let error = apply_remote_message_revision(&mirror, &event, "c-host").unwrap_err();
        assert!(error.to_string().contains("injected remote audit failure"));
        assert_eq!(remote_note_projection(&mirror), before);
        mirror
            .execute_batch("DROP TRIGGER refuse_remote_note_audit;")
            .unwrap();
        let mut divergent = event.clone();
        divergent.previous_content_hash = content_hash("a different local revision");
        assert!(!apply_remote_message_revision(&mirror, &divergent, "c-host").unwrap());
        assert_eq!(remote_note_projection(&mirror), before);
        assert!(apply_remote_message_revision(&mirror, &event, "c-host").unwrap());
        assert_eq!(
            remote_note_main_messages(&mirror).len(),
            3,
            "retrying the same event must preserve the conversation too"
        );
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // update_message_tokens
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn update_message_tokens_sets_values() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        insert_message(
            &conn,
            "d1",
            &make_message("m1", MessageRole::Agent, Some(AgentType::ClaudeCode)),
        )
        .unwrap();

        update_message_tokens(&conn, "m1", 2500, Some("override")).unwrap();

        let messages = list_messages(&conn, "d1").unwrap();
        assert_eq!(messages[0].tokens_used, 2500);
        assert_eq!(messages[0].auth_mode, Some("override".into()));
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // update_discussion_participants
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn update_participants() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let new_participants = vec![AgentType::ClaudeCode, AgentType::Codex];
        update_discussion_participants(&conn, "d1", &new_participants).unwrap();

        let disc = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(disc.participants.len(), 2);
        assert_eq!(disc.participants[0], AgentType::ClaudeCode);
        assert_eq!(disc.participants[1], AgentType::Codex);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Message ordering
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn messages_maintain_insertion_order() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        for i in 1..=10 {
            let msg = make_message(&format!("m{}", i), MessageRole::User, None);
            insert_message(&conn, "d1", &msg).unwrap();
        }

        let messages = list_messages(&conn, "d1").unwrap();
        assert_eq!(messages.len(), 10);
        for (i, msg) in messages.iter().enumerate() {
            assert_eq!(msg.id, format!("m{}", i + 1));
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Agent type round-trip
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn agent_type_round_trips_through_db() {
        let conn = test_conn();

        for agent in &[
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::OpenCode,
            AgentType::Vibe,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
        ] {
            let id = format!("d-{:?}", agent);
            let mut disc = make_discussion(&id);
            disc.agent = agent.clone();
            insert_discussion(&conn, &disc).unwrap();

            let loaded = get_discussion(&conn, &id).unwrap().unwrap();
            assert_eq!(loaded.agent, *agent);
        }
    }

    #[test]
    fn agent_type_db_string_format_is_stable() {
        // Ensure the DB string representation never changes (would break existing data)
        let conn = test_conn();
        let mut disc = make_discussion("d-format-check");
        disc.agent = AgentType::CopilotCli;
        insert_discussion(&conn, &disc).unwrap();

        // Read raw string from DB to verify format
        let raw: String = conn
            .query_row(
                "SELECT agent FROM discussions WHERE id = 'd-format-check'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            raw, "CopilotCli",
            "DB string for CopilotCli must be 'CopilotCli'"
        );
    }

    #[test]
    fn unknown_agent_type_in_db_is_rejected_and_custom_remains_valid() {
        let conn = test_conn();
        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, participants_json, created_at, updated_at)
             VALUES ('d-unknown', 'test', 'sensitive-unknown-agent', 'en', '[]', datetime('now'), datetime('now'))",
            [],
        )
        .unwrap();
        let error = get_discussion(&conn, "d-unknown").unwrap_err().to_string();
        assert!(error.contains("unknown persisted agent type"));
        assert!(!error.contains("sensitive-unknown-agent"));

        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, participants_json, created_at, updated_at)
             VALUES ('d-custom', 'test', 'Custom', 'en', '[]', datetime('now'), datetime('now'))",
            [],
        )
        .unwrap();
        let loaded = get_discussion(&conn, "d-custom").unwrap().unwrap();
        assert_eq!(
            loaded.agent,
            AgentType::Custom,
            "The explicit Custom identity should remain valid"
        );
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // skill_ids persistence
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn insert_discussion_with_skill_ids() {
        let conn = test_conn();
        let mut disc = make_discussion("d1");
        disc.skill_ids = vec!["token-saver".into(), "rust-dev".into()];
        insert_discussion(&conn, &disc).unwrap();

        let loaded = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(loaded.skill_ids, vec!["token-saver", "rust-dev"]);
    }

    #[test]
    fn insert_discussion_empty_skill_ids() {
        let conn = test_conn();
        let disc = make_discussion("d1");
        insert_discussion(&conn, &disc).unwrap();

        let loaded = get_discussion(&conn, "d1").unwrap().unwrap();
        assert!(loaded.skill_ids.is_empty());
    }

    #[test]
    fn update_skill_ids_sets_values() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();

        let updated =
            update_discussion_skill_ids(&conn, "d1", &["security-auditor".into()]).unwrap();
        assert!(updated);

        let loaded = get_discussion(&conn, "d1").unwrap().unwrap();
        assert_eq!(loaded.skill_ids, vec!["security-auditor"]);
    }

    #[test]
    fn update_skill_ids_to_empty() {
        let conn = test_conn();
        let mut disc = make_discussion("d1");
        disc.skill_ids = vec!["token-saver".into()];
        insert_discussion(&conn, &disc).unwrap();

        update_discussion_skill_ids(&conn, "d1", &[]).unwrap();

        let loaded = get_discussion(&conn, "d1").unwrap().unwrap();
        assert!(loaded.skill_ids.is_empty());
    }

    #[test]
    fn list_discussions_includes_skill_ids() {
        let conn = test_conn();
        let mut disc = make_discussion("d1");
        disc.skill_ids = vec!["rust-dev".into()];
        insert_discussion(&conn, &disc).unwrap();

        let all = list_discussions(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].skill_ids, vec!["rust-dev"]);
    }

    #[test]
    fn update_discussion_agent_changes_primary_agent() {
        let conn = test_conn();
        let disc = make_discussion("agent-switch");
        insert_discussion(&conn, &disc).unwrap();

        // Verify initial agent
        let before = get_discussion(&conn, "agent-switch").unwrap().unwrap();
        assert!(matches!(before.agent, AgentType::ClaudeCode));

        // Switch to GeminiCli
        let updated =
            update_discussion_agent(&conn, "agent-switch", &AgentType::GeminiCli).unwrap();
        assert!(updated);

        let after = get_discussion(&conn, "agent-switch").unwrap().unwrap();
        assert!(matches!(after.agent, AgentType::GeminiCli));
        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["agent-switch"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending.as_deref(), Some("ClaudeCode"));
        assert!(
            after.messages.is_empty(),
            "switching must not create a message"
        );
    }

    #[test]
    fn update_discussion_agent_nonexistent_returns_false() {
        let conn = test_conn();
        let updated = update_discussion_agent(&conn, "nonexistent", &AgentType::Vibe).unwrap();
        assert!(!updated);
    }

    #[test]
    fn update_discussion_connection_round_trips_through_get() {
        let conn = test_conn();
        let disc = make_discussion("conn-switch");
        insert_discussion(&conn, &disc).unwrap();
        conn.execute(
            "INSERT INTO external_api_connections
             (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
             VALUES ('conn-groq', 'Groq', 'groq', 'https://api.groq.com', 'conn-groq', 'other')",
            [],
        )
        .unwrap();
        assert_eq!(
            get_discussion_connection_id(&conn, "conn-switch").unwrap(),
            None
        );

        let updated =
            update_discussion_connection(&conn, "conn-switch", Some("conn-groq")).unwrap();
        assert!(updated);
        assert_eq!(
            get_discussion_connection_id(&conn, "conn-switch").unwrap(),
            Some("conn-groq".to_string())
        );
        assert_eq!(
            get_discussion(&conn, "conn-switch")
                .unwrap()
                .unwrap()
                .connection_id
                .as_deref(),
            Some("conn-groq")
        );

        let cleared = update_discussion_connection(&conn, "conn-switch", None).unwrap();
        assert!(cleared);
        assert_eq!(
            get_discussion_connection_id(&conn, "conn-switch").unwrap(),
            None
        );
    }

    #[test]
    fn update_discussion_connection_nonexistent_returns_false() {
        let conn = test_conn();
        let updated = update_discussion_connection(&conn, "nonexistent", Some("x")).unwrap();
        assert!(!updated);
    }

    #[test]
    fn agent_switch_invalidates_summary_cache() {
        let conn = test_conn();
        let disc = make_discussion("switch-summary");
        insert_discussion(&conn, &disc).unwrap();

        // Set a summary cache
        update_summary_cache(&conn, "switch-summary", "Previous summary text", 5).unwrap();
        let before = get_discussion(&conn, "switch-summary").unwrap().unwrap();
        assert!(before.summary_cache.is_some());

        // Switch agent — caller is responsible for invalidating summary
        update_discussion_agent(&conn, "switch-summary", &AgentType::Kiro).unwrap();
        invalidate_summary_cache(&conn, "switch-summary").unwrap();

        let after = get_discussion(&conn, "switch-summary").unwrap().unwrap();
        assert!(matches!(after.agent, AgentType::Kiro));
        assert!(
            after.summary_cache.is_none(),
            "Summary should be invalidated after agent switch"
        );
    }

    #[test]
    fn successive_agent_switches_collapse_and_switching_back_cancels_handoff() {
        let conn = test_conn();
        let disc = make_discussion("switch-msg");
        insert_discussion(&conn, &disc).unwrap();

        update_discussion_agent(&conn, "switch-msg", &AgentType::Codex).unwrap();
        update_discussion_agent(&conn, "switch-msg", &AgentType::Kiro).unwrap();
        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["switch-msg"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending.as_deref(), Some("ClaudeCode"));

        update_discussion_agent(&conn, "switch-msg", &AgentType::ClaudeCode).unwrap();
        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["switch-msg"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, None);
    }

    #[test]
    fn first_user_message_consumes_pending_agent_handoff() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("handoff-msg")).unwrap();
        update_discussion_agent(&conn, "handoff-msg", &AgentType::Codex).unwrap();

        let msg = make_message("handoff-user", MessageRole::User, None);
        let stored =
            match insert_user_message_with_agent_handoff(&conn, "handoff-msg", &msg).unwrap() {
                InsertUserMessageOutcome::Inserted { message, .. } => message,
                other => panic!("expected inserted message, got {other:?}"),
            };
        assert!(stored
            .content
            .starts_with("<!-- KRONN_AGENT_HANDOFF: ClaudeCode -> Codex."));
        assert!(stored.content.ends_with("Content of handoff-user"));

        let loaded = get_discussion(&conn, "handoff-msg").unwrap().unwrap();
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].content, stored.content);
        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["handoff-msg"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, None);

        let second = make_message("handoff-user-2", MessageRole::User, None);
        let stored_second =
            match insert_user_message_with_agent_handoff(&conn, "handoff-msg", &second).unwrap() {
                InsertUserMessageOutcome::Inserted { message, .. } => message,
                other => panic!("expected inserted message, got {other:?}"),
            };
        assert_eq!(stored_second.content, "Content of handoff-user-2");
    }

    #[test]
    fn duplicate_user_message_is_idempotent_and_does_not_consume_handoff() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("dedupe-msg")).unwrap();
        let msg = make_message("stable-client-id", MessageRole::User, None);

        let first = insert_user_message_with_agent_handoff(&conn, "dedupe-msg", &msg).unwrap();
        assert!(matches!(
            first,
            InsertUserMessageOutcome::Inserted { sort_order: 1, .. }
        ));

        update_discussion_agent(&conn, "dedupe-msg", &AgentType::Codex).unwrap();
        let duplicate = insert_user_message_with_agent_handoff(&conn, "dedupe-msg", &msg).unwrap();
        assert!(matches!(
            duplicate,
            InsertUserMessageOutcome::Duplicate { sort_order: 1 }
        ));
        assert_eq!(list_messages(&conn, "dedupe-msg").unwrap().len(), 1);

        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["dedupe-msg"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending.as_deref(), Some("ClaudeCode"));
    }

    /// KT-580 — a deleted note leaves a tombstone in the timeline, where a gap
    /// has to be explained. A list of notes is not a timeline: showing the
    /// marker there would be listing something its author removed. The agent
    /// tool reads the same function, so it stops seeing it too.
    #[test]
    fn a_deleted_note_leaves_the_notes_list() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-gone")).unwrap();

        for (id, content) in [("keep", "celle-ci reste"), ("drop", "celle-ci part")] {
            let mut note = make_message(id, MessageRole::User, None);
            note.channel = crate::models::MessageChannel::Note;
            note.content = content.into();
            insert_note_message(&conn, "note-gone", &note).unwrap();
        }
        assert_eq!(count_notes(&conn, "note-gone").unwrap(), 2);

        tombstone_message(&conn, "note-gone", "drop").unwrap();

        let notes = list_notes(&conn, "note-gone", 0, 10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].1.content, "celle-ci reste");
        // The count must agree with the list, or it promises rows nobody gets.
        assert_eq!(count_notes(&conn, "note-gone").unwrap(), 1);
    }

    /// KT-580 — a note is worth correcting where it sits, which is often a
    /// hundred messages back. The turn revision refuses anything but the last
    /// User message; applying that rule here would make every note but the
    /// newest uneditable.
    #[test]
    fn a_note_can_be_rewritten_even_with_later_messages_after_it() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-edit")).unwrap();

        let mut note = make_message("note-1", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        note.content = "première rédaction".into();
        insert_note_message(&conn, "note-edit", &note).unwrap();

        // Everything the turn revision would refuse on: a later User turn.
        let later = make_message("turn-later", MessageRole::User, None);
        insert_message(&conn, "note-edit", &later).unwrap();

        let revision = revise_note_message(&conn, "note-edit", "note-1", "rédaction corrigée")
            .expect("a note behind later messages is still editable");
        assert!(revision.ends_with('Z') || revision.contains('+'));

        let notes = list_notes(&conn, "note-edit", 0, 10).unwrap();
        assert_eq!(notes[0].1.content, "rédaction corrigée");
    }

    /// The edit is recorded, so the note can say it was edited and the previous
    /// wording stays recoverable — the tombstone-and-trail rule, not a silent
    /// overwrite.
    #[test]
    fn rewriting_a_note_leaves_a_revision_trail_and_keeps_its_written_at() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-trail")).unwrap();

        let mut note = make_message("note-2", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        note.content = "avant".into();
        insert_note_message(&conn, "note-trail", &note).unwrap();
        let written_at: String = conn
            .query_row(
                "SELECT timestamp FROM messages WHERE id = 'note-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();

        revise_note_message(&conn, "note-trail", "note-2", "après").unwrap();

        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_revision_events WHERE target_message_id = 'note-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 1, "the edit must be recorded");

        // When it was written does not change because it was corrected.
        let after: String = conn
            .query_row(
                "SELECT timestamp FROM messages WHERE id = 'note-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after, written_at);
    }

    #[test]
    fn note_revisions_repeat_across_notes_and_share_the_discussion_sequence() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-repeat")).unwrap();
        for id in ["note-a", "note-b"] {
            let mut note = make_message(id, MessageRole::User, None);
            note.channel = crate::models::MessageChannel::Note;
            note.content = "original".into();
            insert_note_message(&conn, "note-repeat", &note).unwrap();
        }
        let mut previous_a = "original".to_string();
        let mut previous_b = "original".to_string();
        for (index, id) in ["note-a", "note-a", "note-b", "note-a", "note-b"]
            .into_iter()
            .enumerate()
        {
            let next = format!("revision-{index}");
            let previous = if id == "note-a" {
                &mut previous_a
            } else {
                &mut previous_b
            };
            let revision = revise_note_message(&conn, "note-repeat", id, &next)
                .expect("every correction in the same discussion must succeed");
            let (hash, content, at): (String, String, String) = conn.query_row(
                "SELECT previous_content_hash, content, revision FROM message_revision_events WHERE target_message_id = ?1 ORDER BY sort_order DESC LIMIT 1",
                [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            ).unwrap();
            assert_eq!(hash, content_hash(previous));
            assert_eq!(content, next);
            assert_eq!(at, revision);
            chrono::DateTime::parse_from_rfc3339(&at).unwrap();
            *previous = next;
        }
        let events: Vec<i64> = conn.prepare("SELECT sort_order FROM message_revision_events WHERE discussion_id = 'note-repeat' ORDER BY sort_order").unwrap()
            .query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(events, vec![3, 4, 5, 6, 7]);
        let turn = make_message("after-edits", MessageRole::User, None);
        insert_message(&conn, "note-repeat", &turn).unwrap();
        let sort: i64 = conn
            .query_row(
                "SELECT sort_order FROM messages WHERE id = 'after-edits'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sort, 8);
        let jobs: i64 = conn
            .query_row(
                "SELECT count(*) FROM agent_dispatch_jobs WHERE discussion_id = 'note-repeat'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(jobs, 0, "editing a note must never wake an agent");
    }

    #[test]
    fn note_revision_audit_failure_rolls_back_content_and_sequence() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-atomic")).unwrap();
        let mut note = make_message("atomic-note", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        note.content = "keep me".into();
        insert_note_message(&conn, "note-atomic", &note).unwrap();
        let before: (String, String, i64) = conn.query_row(
            "SELECT m.content, m.timestamp, d.next_message_seq FROM messages m JOIN discussions d ON m.discussion_id = d.id WHERE m.id = 'atomic-note'", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        ).unwrap();
        conn.execute_batch("CREATE TRIGGER refuse_note_audit BEFORE INSERT ON message_revision_events BEGIN SELECT RAISE(ABORT, 'injected audit failure'); END;").unwrap();
        let error =
            revise_note_message(&conn, "note-atomic", "atomic-note", "must roll back").unwrap_err();
        assert!(error.to_string().contains("injected audit failure"));
        let after: (String, String, i64) = conn.query_row(
            "SELECT m.content, m.timestamp, d.next_message_seq FROM messages m JOIN discussions d ON m.discussion_id = d.id WHERE m.id = 'atomic-note'", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        ).unwrap();
        assert_eq!(
            after, before,
            "an audit failure must leave the note and sequence unchanged"
        );
        let count: i64 = conn
            .query_row("SELECT count(*) FROM message_revision_events", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        conn.execute_batch("DROP TRIGGER refuse_note_audit;")
            .unwrap();
        revise_note_message(&conn, "note-atomic", "atomic-note", "retry succeeds").unwrap();
    }

    /// The endpoint rewrites notes; pointing it at a conversation turn must not
    /// bypass the rules that turn has.
    #[test]
    fn rewriting_refuses_anything_that_is_not_a_note() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-guard")).unwrap();
        let turn = make_message("turn-1", MessageRole::User, None);
        insert_message(&conn, "note-guard", &turn).unwrap();

        revise_note_message(&conn, "note-guard", "turn-1", "réécrit")
            .expect_err("a conversation turn is not a note");
    }

    #[test]
    fn note_is_idempotent_visible_and_never_consumes_or_dispatches() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("note-msg")).unwrap();
        update_discussion_agent(&conn, "note-msg", &AgentType::Codex).unwrap();

        let mut note = make_message("stable-note-id", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        note.content = "Décision hors contexte".into();

        let inserted = insert_note_message(&conn, "note-msg", &note).unwrap();
        assert!(matches!(
            inserted,
            InsertUserMessageOutcome::Inserted {
                sort_order: 1,
                dispatch_job: None,
                ..
            }
        ));
        let duplicate = insert_note_message(&conn, "note-msg", &note).unwrap();
        assert!(matches!(
            duplicate,
            InsertUserMessageOutcome::Duplicate { sort_order: 1 }
        ));

        assert_eq!(count_notes(&conn, "note-msg").unwrap(), 1);
        let notes = list_notes(&conn, "note-msg", 0, 10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, 1);
        assert_eq!(notes[0].1.content, "Décision hors contexte");
        assert!(matches!(
            notes[0].1.channel,
            crate::models::MessageChannel::Note
        ));
        assert_eq!(list_messages(&conn, "note-msg").unwrap().len(), 1);

        let pending: Option<String> = conn
            .query_row(
                "SELECT pending_agent_handoff_from FROM discussions WHERE id = ?1",
                ["note-msg"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending.as_deref(), Some("ClaudeCode"));
        let (awaiting_agent, dispatch_count): (bool, i64) = (
            conn.query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'note-msg'",
                [],
                |row| row.get(0),
            )
            .unwrap(),
            conn.query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = 'note-msg'",
                [],
                |row| row.get(0),
            )
            .unwrap(),
        );
        assert!(!awaiting_agent);
        assert_eq!(dispatch_count, 0);
    }

    #[test]
    fn interactive_dispatch_limits_queue_sends_and_revisions_until_a_slot_opens() {
        use crate::db::agent_dispatch::{claim_with_limits, get, mark_completed, DispatchStatus};
        let conn = test_conn();
        for id in ["first", "second", "edited"] {
            insert_discussion(&conn, &make_discussion(id)).unwrap();
        }
        let limits = r#"{"Ollama":1,"__local_global":5}"#;
        let targets = [MessageTarget::agent(AgentType::Ollama)];
        let job = |id| UserDispatchSpec {
            job_id: id,
            agent_override: Some(&AgentType::Ollama),
            dedupe_key: None,
            connection_id: None,
        };
        for (room, id) in [("first", "j1"), ("second", "j2")] {
            let msg = make_message(&format!("msg-{room}"), MessageRole::User, None);
            let accepted = insert_user_message_with_dispatch_limits(
                &conn,
                room,
                &msg,
                &targets,
                &[job(id)],
                false,
                limits,
            )
            .unwrap();
            let InsertUserMessageOutcome::Inserted { dispatch_job, .. } = accepted else {
                panic!("turn dropped")
            };
            assert_eq!(dispatch_job.is_some(), id == "j1");
            assert_eq!(list_messages(&conn, room).unwrap().len(), 1);
        }
        let mut msg = make_message("edit-id", MessageRole::User, None);
        msg.content = "before".into();
        insert_message(&conn, "edited", &msg).unwrap();
        let stamp = list_messages(&conn, "edited").unwrap()[0]
            .timestamp
            .to_rfc3339();
        let edit = revise_message_with_dispatch_limits(
            &conn,
            ReviseMessageParams {
                discussion_id: "edited",
                message_id: "edit-id",
                content: "after",
                expected_revision: &stamp,
                idempotency_key: "edited-once",
                targets: &targets,
                dispatches: &[job("j3")],
            },
            Some(limits),
        )
        .unwrap();
        assert!(edit.claimed_dispatch.is_none());
        assert_eq!(list_messages(&conn, "edited").unwrap()[0].content, "after");
        for (previous, next) in [("j1", "j2"), ("j2", "j3")] {
            assert_eq!(
                get(&conn, next).unwrap().unwrap().status,
                DispatchStatus::Pending
            );
            assert!(claim_with_limits(&conn, next, Some(limits))
                .unwrap()
                .is_none());
            assert!(mark_completed(&conn, previous).unwrap());
            assert!(claim_with_limits(&conn, next, Some(limits))
                .unwrap()
                .is_some());
        }
    }

    #[test]
    fn user_message_and_dispatch_job_commit_atomically() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("dispatch-msg")).unwrap();
        let msg = make_message("dispatch-user", MessageRole::User, None);

        let outcome = insert_user_message_with_dispatch(
            &conn,
            "dispatch-msg",
            &msg,
            "dispatch-job",
            Some(&AgentType::Codex),
        )
        .unwrap();
        let claimed = match outcome {
            InsertUserMessageOutcome::Inserted {
                sort_order: 1,
                dispatch_job: Some(job),
                ..
            } => job,
            other => panic!("expected atomically claimed dispatch, got {other:?}"),
        };
        assert_eq!(claimed.id, "dispatch-job");

        let job = crate::db::agent_dispatch::get(&conn, "dispatch-job")
            .unwrap()
            .expect("dispatch job");
        assert_eq!(job.trigger_message_id, "dispatch-user");
        assert_eq!(job.trigger_sort_order, 1);
        assert_eq!(job.agent_override, Some(AgentType::Codex));
        assert_eq!(
            job.status,
            crate::db::agent_dispatch::DispatchStatus::Running
        );
        let awaiting: i64 = conn
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'dispatch-msg'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(awaiting, 1);

        let queued = insert_user_message_with_dispatch(
            &conn,
            "dispatch-msg",
            &make_message("dispatch-user-2", MessageRole::User, None),
            "dispatch-job-2",
            None,
        )
        .unwrap();
        assert!(matches!(
            queued,
            InsertUserMessageOutcome::Inserted {
                dispatch_job: None,
                sort_order: 2,
                ..
            }
        ));
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "dispatch-job-2")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
    }

    #[test]
    fn dispatch_insert_failure_rolls_back_the_user_message() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("dispatch-source")).unwrap();
        insert_discussion(&conn, &make_discussion("dispatch-target")).unwrap();
        insert_user_message_with_dispatch(
            &conn,
            "dispatch-source",
            &make_message("dispatch-source-user", MessageRole::User, None),
            "shared-job-id",
            None,
        )
        .unwrap();

        let error = insert_user_message_with_dispatch(
            &conn,
            "dispatch-target",
            &make_message("must-rollback", MessageRole::User, None),
            "shared-job-id",
            None,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("UNIQUE constraint failed: agent_dispatch_jobs.id"));
        assert!(
            list_messages(&conn, "dispatch-target").unwrap().is_empty(),
            "the accepted message must roll back with its dispatch obligation"
        );
    }

    #[test]
    fn reused_message_id_outside_same_discussion_user_is_rejected() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("collision-a")).unwrap();
        insert_discussion(&conn, &make_discussion("collision-b")).unwrap();

        let cross_disc = make_message("cross-disc-id", MessageRole::User, None);
        insert_message(&conn, "collision-a", &cross_disc).unwrap();
        let err =
            insert_user_message_with_agent_handoff(&conn, "collision-b", &cross_disc).unwrap_err();
        assert!(err.to_string().contains("already belongs"));

        let role_collision = make_message(
            "role-collision-id",
            MessageRole::Agent,
            Some(AgentType::Codex),
        );
        insert_message(&conn, "collision-a", &role_collision).unwrap();
        let user_with_same_id = make_message("role-collision-id", MessageRole::User, None);
        let err = insert_user_message_with_agent_handoff(&conn, "collision-a", &user_with_same_id)
            .unwrap_err();
        assert!(err.to_string().contains("already belongs"));
    }

    #[test]
    fn pending_partial_rejects_new_message_without_consuming_sequence() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("partial-msg")).unwrap();
        set_partial_response(&conn, "partial-msg", Some("recover me"), None).unwrap();

        let outcome = insert_user_message_with_agent_handoff(
            &conn,
            "partial-msg",
            &make_message("blocked-user", MessageRole::User, None),
        )
        .unwrap();
        assert!(matches!(outcome, InsertUserMessageOutcome::PartialPending));
        assert!(list_messages(&conn, "partial-msg").unwrap().is_empty());

        set_partial_response(&conn, "partial-msg", None, None).unwrap();
        let inserted = insert_user_message_with_agent_handoff(
            &conn,
            "partial-msg",
            &make_message("accepted-user", MessageRole::User, None),
        )
        .unwrap();
        assert!(matches!(
            inserted,
            InsertUserMessageOutcome::Inserted { sort_order: 1, .. }
        ));
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Context files CRUD
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn insert_and_list_context_files() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-ctx")).unwrap();

        insert_context_file(
            &conn,
            "cf1",
            "d-ctx",
            "notes.txt",
            "text/plain",
            100,
            "Hello world",
            None,
        )
        .unwrap();
        insert_context_file(
            &conn, "cf2", "d-ctx", "data.csv", "text/csv", 200, "a,b\n1,2", None,
        )
        .unwrap();

        let files = list_context_files(&conn, "d-ctx").unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].filename, "notes.txt");
        assert_eq!(files[1].filename, "data.csv");
        assert_eq!(files[0].original_size, 100);
        assert_eq!(files[1].extracted_size, 7); // "a,b\n1,2".len()
        assert!(files.iter().all(|file| file.ai_generation.is_none()));
    }

    #[test]
    fn completed_media_job_attests_context_file_ai_provenance() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-ai-asset")).unwrap();
        insert_context_file(
            &conn,
            "cf-ai",
            "d-ai-asset",
            "generated.mp4",
            "video/mp4",
            4096,
            "",
            Some("/tmp/generated.mp4"),
        )
        .unwrap();
        conn.execute(
            "UPDATE context_files SET message_id = 'm-ai' WHERE id = 'cf-ai'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_jobs
                (id, modality, status, connection_id, model, prompt, params_json,
                 discussion_id, message_id, context_file_id, attempts,
                 rendered_duration_ms, cost_usd, is_byok,
                 scheduled_at, deadline_at, completed_at, created_at, updated_at)
             VALUES
                ('job-ai', 'video', 'completed', 'openrouter-main',
                 'provider/video-model', 'A quiet sunrise over the ocean', '{}',
                 'd-ai-asset', 'm-ai', 'cf-ai', 1,
                 5042, 0.0708932, 0,
                 '2026-09-01T08:00:00Z', '2026-09-01T08:10:00Z',
                 '2026-09-01T08:02:00Z', '2026-09-01T08:00:00Z',
                 '2026-09-01T08:02:00Z')",
            [],
        )
        .unwrap();

        let listed = list_context_files(&conn, "d-ai-asset").unwrap();
        assert_eq!(listed.len(), 1);
        let provenance = listed[0].ai_generation.as_ref().unwrap();
        assert_eq!(provenance.model, "provider/video-model");
        assert_eq!(provenance.prompt, "A quiet sunrise over the ocean");
        // What the editor totals: the measured length and the declared price.
        assert_eq!(provenance.duration_ms, Some(5042));
        assert_eq!(provenance.cost_usd, Some(0.0708932));
        assert!(!provenance.is_byok);

        let fetched = get_context_file(&conn, "cf-ai").unwrap().unwrap();
        assert_eq!(
            fetched.ai_generation.as_ref().unwrap().model,
            provenance.model
        );
        let per_message = list_context_files_for_message(&conn, "m-ai").unwrap();
        assert_eq!(per_message.len(), 1);
        assert_eq!(
            per_message[0].ai_generation.as_ref().unwrap().prompt,
            provenance.prompt
        );
    }

    #[test]
    fn a_generation_with_no_declared_price_has_no_price() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-unpriced")).unwrap();
        insert_context_file(
            &conn,
            "cf-unpriced",
            "d-unpriced",
            "clip.mp4",
            "video/mp4",
            4096,
            "",
            Some("/tmp/clip.mp4"),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_jobs
                (id, modality, status, connection_id, model, prompt, params_json,
                 discussion_id, context_file_id, attempts, is_byok,
                 scheduled_at, deadline_at, completed_at, created_at, updated_at)
             VALUES
                ('job-unpriced', 'video', 'completed', 'openrouter-main',
                 'provider/video-model', 'A clip', '{}', 'd-unpriced', 'cf-unpriced', 1, 1,
                 '2026-09-01T08:00:00Z', '2026-09-01T08:10:00Z',
                 '2026-09-01T08:02:00Z', '2026-09-01T08:00:00Z',
                 '2026-09-01T08:02:00Z')",
            [],
        )
        .unwrap();

        let file = get_context_file(&conn, "cf-unpriced").unwrap().unwrap();
        let provenance = file.ai_generation.unwrap();
        // Absent, not zero: a total must not count it as free.
        assert_eq!(provenance.cost_usd, None);
        assert_eq!(provenance.duration_ms, None);
        assert!(provenance.is_byok);
    }

    #[test]
    fn count_context_files_accuracy() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-count")).unwrap();

        assert_eq!(count_context_files(&conn, "d-count").unwrap(), 0);
        assert_eq!(count_pending_context_files(&conn, "d-count").unwrap(), 0);

        insert_context_file(
            &conn,
            "cf1",
            "d-count",
            "a.txt",
            "text/plain",
            10,
            "A",
            None,
        )
        .unwrap();
        assert_eq!(count_context_files(&conn, "d-count").unwrap(), 1);
        assert_eq!(count_pending_context_files(&conn, "d-count").unwrap(), 1);

        insert_context_file(
            &conn,
            "cf2",
            "d-count",
            "b.txt",
            "text/plain",
            10,
            "B",
            None,
        )
        .unwrap();
        assert_eq!(count_context_files(&conn, "d-count").unwrap(), 2);
        assert_eq!(count_pending_context_files(&conn, "d-count").unwrap(), 2);

        insert_message(
            &conn,
            "d-count",
            &make_message("m-count", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        assert_eq!(
            link_pending_context_files_to_message(&conn, "d-count", "m-count").unwrap(),
            2
        );

        // Historical message attachments remain durable and count toward the
        // discussion inventory, but no longer occupy the composer staging cap.
        assert_eq!(count_context_files(&conn, "d-count").unwrap(), 2);
        assert_eq!(count_pending_context_files(&conn, "d-count").unwrap(), 0);
    }

    #[test]
    fn delete_context_file_removes_it() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-del")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-del",
            "test.txt",
            "text/plain",
            50,
            "Test",
            None,
        )
        .unwrap();

        let deleted = delete_context_file(&conn, "d-del", "cf1").unwrap();
        assert!(deleted, "Should return true when file existed");

        let files = list_context_files(&conn, "d-del").unwrap();
        assert!(files.is_empty());
    }

    #[test]
    fn delete_context_file_wrong_discussion_returns_false() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-a")).unwrap();
        insert_discussion(&conn, &make_discussion("d-b")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-a",
            "test.txt",
            "text/plain",
            50,
            "Test",
            None,
        )
        .unwrap();

        // Try deleting from wrong discussion
        let deleted = delete_context_file(&conn, "d-b", "cf1").unwrap();
        assert!(
            !deleted,
            "Should return false when file doesn't belong to discussion"
        );

        // File should still exist in d-a
        assert_eq!(count_context_files(&conn, "d-a").unwrap(), 1);
    }

    #[test]
    fn tombstone_message_preserves_history_and_removes_payload_metadata() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-tombstone")).unwrap();
        let mut message = make_message("m-tombstone", MessageRole::User, None);
        message.content = "Contenu privé à retirer".into();
        message.tokens_used = 42;
        message.cost_usd = Some(1.5);
        insert_message(&conn, "d-tombstone", &message).unwrap();
        insert_context_file(
            &conn,
            "cf-tombstone",
            "d-tombstone",
            "secret.txt",
            "text/plain",
            10,
            "secret",
            Some("/tmp/kronn-tombstone-secret.txt"),
        )
        .unwrap();
        link_pending_context_files_to_message(&conn, "d-tombstone", "m-tombstone").unwrap();
        replace_message_targets(
            &conn,
            "m-tombstone",
            &[MessageTarget::agent(AgentType::Codex)],
        )
        .unwrap();

        let disk_paths = tombstone_message(&conn, "d-tombstone", "m-tombstone").unwrap();

        assert_eq!(disk_paths, vec!["/tmp/kronn-tombstone-secret.txt"]);
        let messages = list_messages(&conn, "d-tombstone").unwrap();
        assert_eq!(messages.len(), 1, "the timeline position must remain");
        assert_eq!(messages[0].id, "m-tombstone");
        assert_eq!(messages[0].content, DELETED_MESSAGE_CONTENT);
        assert_eq!(messages[0].tokens_used, 0);
        assert_eq!(messages[0].cost_usd, None);
        assert!(list_context_files_for_message(&conn, "m-tombstone")
            .unwrap()
            .is_empty());
        assert!(list_message_targets(&conn, "m-tombstone")
            .unwrap()
            .is_empty());
        assert_eq!(
            get_discussion(&conn, "d-tombstone")
                .unwrap()
                .unwrap()
                .message_count,
            1
        );

        assert!(
            tombstone_message(&conn, "d-tombstone", "m-tombstone")
                .unwrap()
                .is_empty(),
            "repeated deletion must be idempotent"
        );
    }

    #[test]
    fn tombstone_message_refuses_an_active_trigger() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-active-tombstone")).unwrap();
        let message = make_message("m-active-tombstone", MessageRole::User, None);
        insert_message_with_dispatch(
            &conn,
            "d-active-tombstone",
            &message,
            "dispatch-active-tombstone",
        )
        .unwrap();

        let error =
            tombstone_message(&conn, "d-active-tombstone", "m-active-tombstone").unwrap_err();

        assert!(matches!(error, TombstoneMessageError::DispatchInProgress));
        assert_eq!(
            list_messages(&conn, "d-active-tombstone").unwrap()[0].content,
            "Content of m-active-tombstone",
        );
    }

    #[test]
    fn tombstone_message_refuses_an_immutable_execution_context_card() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-exec-ctx")).unwrap();
        let mut card = make_message("m-exec-ctx", MessageRole::System, None);
        card.content = "execution_context:{\"snapshot_id\":\"s1\"}".into();
        insert_message(&conn, "d-exec-ctx", &card).unwrap();

        let error = tombstone_message(&conn, "d-exec-ctx", "m-exec-ctx").unwrap_err();

        assert!(matches!(error, TombstoneMessageError::Immutable));
        assert!(list_messages(&conn, "d-exec-ctx").unwrap()[0]
            .content
            .starts_with("execution_context:"));
    }

    #[test]
    fn get_context_files_for_prompt_text_only() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-prompt")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-prompt",
            "code.rs",
            "text/plain",
            100,
            "fn main() {}",
            None,
        )
        .unwrap();
        insert_context_file(
            &conn,
            "cf2",
            "d-prompt",
            "data.sql",
            "text/plain",
            50,
            "SELECT 1",
            None,
        )
        .unwrap();

        let entries = get_context_files_for_prompt(&conn, "d-prompt").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].filename, "code.rs");
        assert_eq!(entries[0].text, "fn main() {}");
        assert!(entries[0].disk_path.is_none());
        assert_eq!(entries[1].filename, "data.sql");
    }

    #[test]
    fn get_context_files_for_prompt_with_image() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-img")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-img",
            "screenshot.png",
            "image/png",
            5000,
            "[Image: screenshot.png]",
            Some("/tmp/screenshot.png"),
        )
        .unwrap();

        let entries = get_context_files_for_prompt(&conn, "d-img").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].filename, "screenshot.png");
        assert_eq!(
            entries[0].disk_path,
            Some("/tmp/screenshot.png".to_string())
        );
    }

    // KT-2086 — a message of another discussion addressed to its CLI sessions kept a
    // room from being deleted. Two sessions of one agent: each keeps its own trace.
    #[test]
    fn a_room_whose_cli_sessions_are_addressed_elsewhere_can_be_deleted() {
        let conn = test_conn();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for id in ["d-room", "d-sub"] {
            insert_discussion(&conn, &make_discussion(id)).unwrap();
        }
        let targets: Vec<MessageTarget> = ["s-1", "s-2"]
            .into_iter()
            .map(|session| {
                let id = crate::db::discussion_sessions::create_session(
                    &conn,
                    "d-room",
                    "ClaudeCode",
                    Some(session),
                    "peer",
                )
                .unwrap();
                MessageTarget::cli(AgentType::ClaudeCode, id)
            })
            .collect();
        insert_message(
            &conn,
            "d-sub",
            &make_message("m-sub", MessageRole::User, None),
        )
        .unwrap();
        replace_message_targets(&conn, "m-sub", &targets).unwrap();

        assert!(delete_discussion(&conn, "d-room").unwrap());
        assert_eq!(list_message_targets(&conn, "m-sub").unwrap(), targets);
    }

    #[test]
    fn context_files_cascade_on_discussion_delete() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-cascade")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-cascade",
            "file.txt",
            "text/plain",
            10,
            "X",
            None,
        )
        .unwrap();

        // Delete the discussion
        conn.execute("DELETE FROM discussions WHERE id = 'd-cascade'", [])
            .unwrap();

        // Context files should be gone (CASCADE)
        assert_eq!(count_context_files(&conn, "d-cascade").unwrap(), 0);
    }

    #[test]
    fn context_file_with_disk_path() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-disk")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-disk",
            "chart.png",
            "image/png",
            50000,
            "[Image]",
            Some("/project/.kronn/context-files/abc_chart.png"),
        )
        .unwrap();

        let files = list_context_files(&conn, "d-disk").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].disk_path,
            Some("/project/.kronn/context-files/abc_chart.png".to_string())
        );
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // 0.8.8 — per-message attachments. A freshly uploaded file is "pending"
    // (message_id NULL); send_message pins every pending file of the disc to
    // the new user message so it renders in that bubble instead of the input.
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn freshly_inserted_context_file_is_pending() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-pend")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-pend",
            "shot.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/shot.png"),
        )
        .unwrap();

        // Uploaded but not yet sent → no message_id.
        let files = list_context_files(&conn, "d-pend").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].message_id, None,
            "an upload is pending until a message is sent"
        );
    }

    #[test]
    fn link_pending_pins_only_unattached_files_and_returns_count() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-link")).unwrap();
        // Two pending uploads + one already attached to an older message.
        insert_context_file(
            &conn,
            "cf1",
            "d-link",
            "a.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/a.png"),
        )
        .unwrap();
        insert_context_file(
            &conn,
            "cf2",
            "d-link",
            "b.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/b.png"),
        )
        .unwrap();
        insert_context_file(
            &conn,
            "cf3",
            "d-link",
            "old.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/old.png"),
        )
        .unwrap();
        link_pending_context_files_to_message(&conn, "d-link", "msg-old").unwrap();

        // Two MORE pending uploads arrive, then the user sends a new message.
        insert_context_file(
            &conn,
            "cf4",
            "d-link",
            "c.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/c.png"),
        )
        .unwrap();
        insert_context_file(
            &conn,
            "cf5",
            "d-link",
            "d.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/d.png"),
        )
        .unwrap();
        let n = link_pending_context_files_to_message(&conn, "d-link", "msg-new").unwrap();

        assert_eq!(
            n, 2,
            "only the two still-pending files get pinned to the new message"
        );
        let on_new = list_context_files_for_message(&conn, "msg-new").unwrap();
        assert_eq!(
            on_new.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            vec!["cf4", "cf5"]
        );
        // The earlier batch stays on its original message — never re-pinned.
        let on_old = list_context_files_for_message(&conn, "msg-old").unwrap();
        assert_eq!(on_old.len(), 3);
    }

    #[test]
    fn link_pending_is_a_no_op_when_nothing_is_pending() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-noop")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-noop",
            "a.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/a.png"),
        )
        .unwrap();
        link_pending_context_files_to_message(&conn, "d-noop", "msg-1").unwrap();

        // A second send with no new uploads links nothing.
        let n = link_pending_context_files_to_message(&conn, "d-noop", "msg-2").unwrap();
        assert_eq!(n, 0);
        assert!(list_context_files_for_message(&conn, "msg-2")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn link_pending_is_scoped_to_one_discussion() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-x")).unwrap();
        insert_discussion(&conn, &make_discussion("d-y")).unwrap();
        insert_context_file(
            &conn,
            "cfx",
            "d-x",
            "x.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/x.png"),
        )
        .unwrap();
        insert_context_file(
            &conn,
            "cfy",
            "d-y",
            "y.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/y.png"),
        )
        .unwrap();

        let n = link_pending_context_files_to_message(&conn, "d-x", "msg-x").unwrap();
        assert_eq!(n, 1, "a send in d-x must not touch pending files of d-y");
        // d-y's file is still pending.
        let y = list_context_files(&conn, "d-y").unwrap();
        assert_eq!(y[0].message_id, None);
    }

    #[test]
    fn migration_067_backfill_separates_legacy_files_from_pending() {
        // Reproduce a pre-0.8.8 state: files uploaded before message_id existed
        // (so they're NULL = would be "pending") alongside one already pinned.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-legacy")).unwrap();
        insert_context_file(
            &conn,
            "old1",
            "d-legacy",
            "spec.pdf",
            "application/pdf",
            10,
            "ref",
            None,
        )
        .unwrap();
        insert_context_file(
            &conn, "old2", "d-legacy", "data.csv", "text/csv", 10, "a,b", None,
        )
        .unwrap();
        insert_context_file(
            &conn,
            "pinned",
            "d-legacy",
            "shot.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/s.png"),
        )
        .unwrap();
        link_pending_context_files_to_message(&conn, "d-legacy", "msg-real").unwrap(); // pins old1, old2, pinned

        // Re-create the "uploaded before the column" case: two fresh NULL rows.
        insert_context_file(
            &conn,
            "legacyA",
            "d-legacy",
            "a.txt",
            "text/plain",
            1,
            "A",
            None,
        )
        .unwrap();
        insert_context_file(
            &conn,
            "legacyB",
            "d-legacy",
            "b.txt",
            "text/plain",
            1,
            "B",
            None,
        )
        .unwrap();

        // Apply the exact backfill migration SQL.
        conn.execute_batch(include_str!("sql/067_context_files_backfill_legacy.sql"))
            .unwrap();

        // The NULL rows are now the inert sentinel — NOT pending.
        let a: Option<String> = conn
            .query_row(
                "SELECT message_id FROM context_files WHERE id='legacyA'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let b: Option<String> = conn
            .query_row(
                "SELECT message_id FROM context_files WHERE id='legacyB'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a.as_deref(), Some("__legacy_disc_wide__"));
        assert_eq!(b.as_deref(), Some("__legacy_disc_wide__"));
        // The already-pinned files keep their real message id.
        let p: Option<String> = conn
            .query_row(
                "SELECT message_id FROM context_files WHERE id='old1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(p.as_deref(), Some("msg-real"));

        // Crucially: a later send links NOTHING — legacy files are no longer
        // pending, so they can't be vacuumed into a new message.
        let n = link_pending_context_files_to_message(&conn, "d-legacy", "msg-next").unwrap();
        assert_eq!(
            n, 0,
            "backfilled legacy files must not attach to the next message"
        );
        assert!(list_context_files_for_message(&conn, "msg-next")
            .unwrap()
            .is_empty());
        // ...and they stay disc-wide context (still listed for the discussion).
        assert_eq!(list_context_files(&conn, "d-legacy").unwrap().len(), 5);
    }

    #[test]
    fn list_for_message_returns_message_id_on_each_row() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-roundtrip")).unwrap();
        insert_context_file(
            &conn,
            "cf1",
            "d-roundtrip",
            "a.png",
            "image/png",
            10,
            "[Image]",
            Some("/tmp/a.png"),
        )
        .unwrap();
        link_pending_context_files_to_message(&conn, "d-roundtrip", "msg-rt").unwrap();

        let per_msg = list_context_files_for_message(&conn, "msg-rt").unwrap();
        assert_eq!(per_msg.len(), 1);
        assert_eq!(per_msg[0].message_id, Some("msg-rt".to_string()));
        // The disc-wide listing now also reflects the link.
        let all = list_context_files(&conn, "d-roundtrip").unwrap();
        assert_eq!(all[0].message_id, Some("msg-rt".to_string()));
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // 0.8.7 — non_system_message_count: the unread-badge basis.
    //
    // The streaming layer persists every tool call + every cached-summary
    // breadcrumb as its own `MessageRole::System` message, which inflates
    // `message_count`. The user-facing "messages à lire" badge tracks
    // `non_system_message_count` instead. These tests pin that contract.
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn non_system_message_count_excludes_system_rows() {
        let conn = test_conn();
        let disc = make_discussion("d-mix");
        insert_discussion(&conn, &disc).unwrap();

        // Two real exchanges (User → Agent) + six System breadcrumbs
        // (simulates a workflow run with 6 tool / summary lines per reply).
        insert_message(&conn, "d-mix", &make_message("u1", MessageRole::User, None)).unwrap();
        insert_message(
            &conn,
            "d-mix",
            &make_message("a1", MessageRole::Agent, Some(AgentType::ClaudeCode)),
        )
        .unwrap();
        for i in 0..6 {
            insert_message(
                &conn,
                "d-mix",
                &make_message(&format!("s{i}"), MessageRole::System, None),
            )
            .unwrap();
        }

        let listed = list_discussions(&conn).unwrap();
        let d = listed.iter().find(|d| d.id == "d-mix").unwrap();
        assert_eq!(d.message_count, 8, "total includes System rows");
        assert_eq!(
            d.non_system_message_count, 2,
            "the badge basis must exclude System rows (1 User + 1 Agent = 2)"
        );

        // get_discussion path populates the field from the loaded messages
        // array (not the SQL subquery) — both code paths must agree.
        let got = get_discussion(&conn, "d-mix").unwrap().unwrap();
        assert_eq!(got.message_count, 8);
        assert_eq!(got.non_system_message_count, 2);
    }

    #[test]
    fn non_system_message_count_is_zero_for_empty_discussion() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-empty")).unwrap();
        let listed = list_discussions(&conn).unwrap();
        let d = listed.iter().find(|d| d.id == "d-empty").unwrap();
        assert_eq!(d.message_count, 0);
        assert_eq!(d.non_system_message_count, 0);
    }

    #[test]
    fn non_system_message_count_equals_message_count_when_no_system_rows() {
        // Sanity guard: a disc with only User+Agent rows must report both
        // counts equal (otherwise the badge would under-count real replies).
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-clean")).unwrap();
        insert_message(
            &conn,
            "d-clean",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-clean",
            &make_message("a1", MessageRole::Agent, Some(AgentType::ClaudeCode)),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-clean",
            &make_message("u2", MessageRole::User, None),
        )
        .unwrap();

        let listed = list_discussions(&conn).unwrap();
        let d = listed.iter().find(|d| d.id == "d-clean").unwrap();
        assert_eq!(d.message_count, 3);
        assert_eq!(d.non_system_message_count, 3);
    }

    #[test]
    fn pacing_anchors_use_the_reception_clock_not_the_authored_timestamp() {
        // Copilot + Codex reviews (PR 118): a federated message arriving
        // stamped 3h in the past must STILL reset the ramp / renew the
        // lease — the contract is about reception on THIS instance
        // (`received_at`, 072), not the author's clock.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-anchor")).unwrap();

        let mut stale_stamped = make_message("m-stale", MessageRole::User, None);
        stale_stamped.timestamp = Utc::now() - chrono::Duration::hours(3);
        insert_message(&conn, "d-anchor", &stale_stamped).unwrap();

        let recent = Utc::now() - chrono::Duration::seconds(60);
        let any = last_message_at(&conn, "d-anchor").unwrap().unwrap();
        assert!(
            any > recent,
            "anchor must be reception time (~now), got {any}"
        );
        let user = last_user_message_at(&conn, "d-anchor").unwrap().unwrap();
        assert!(
            user > recent,
            "lease anchor must renew on reception, got {user}"
        );
    }

    #[test]
    fn pacing_anchors_follow_the_newest_row_by_sort_order() {
        // The ordering axis is sort_order (the event log), never a MAX()
        // over clocks — received_at values are skewed by hand to prove it.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-order")).unwrap();
        insert_message(
            &conn,
            "d-order",
            &make_message("m1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-order",
            &make_message("m2", MessageRole::User, None),
        )
        .unwrap();

        let older = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        conn.execute(
            "UPDATE messages SET received_at = ?1 WHERE id = 'm2'",
            rusqlite::params![older],
        )
        .unwrap();

        // m1 has the LARGER received_at, but m2 is the newest event.
        let any = last_message_at(&conn, "d-order").unwrap().unwrap();
        assert_eq!(
            any.to_rfc3339(),
            older,
            "anchor follows sort_order, not MAX(received_at)"
        );
    }

    #[test]
    fn last_user_message_at_skips_agent_rows_and_empty_discs() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-roles")).unwrap();
        assert!(last_message_at(&conn, "d-roles").unwrap().is_none());
        assert!(last_user_message_at(&conn, "d-roles").unwrap().is_none());

        insert_message(
            &conn,
            "d-roles",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-roles",
            &make_message("a1", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        let user_received = (Utc::now() - chrono::Duration::minutes(10)).to_rfc3339();
        conn.execute(
            "UPDATE messages SET received_at = ?1 WHERE id = 'u1'",
            rusqlite::params![user_received],
        )
        .unwrap();

        // The User lease anchor stays on the User row even though an Agent
        // row is newer; the any-role anchor follows the Agent row.
        let user_anchor = last_user_message_at(&conn, "d-roles").unwrap().unwrap();
        assert_eq!(user_anchor.to_rfc3339(), user_received);
        let any_anchor = last_message_at(&conn, "d-roles").unwrap().unwrap();
        assert!(
            any_anchor > user_anchor,
            "any-role anchor follows the newest (Agent) row"
        );
    }

    // ── reconcile_awaiting_agents (boot recovery of owed runs) ──

    #[test]
    fn reconcile_marks_a_queued_owed_disc_and_clears_the_flag() {
        // A batch child (or a human msg) that was owed an agent which never
        // started: last message is the User prompt, no partial. Reconcile
        // appends an interrupted notice, clears the flag, returns the id.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-owed")).unwrap();
        insert_message(
            &conn,
            "d-owed",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        set_awaiting_agent(&conn, "d-owed", true).unwrap();

        let marked = reconcile_awaiting_agents(&conn).unwrap();
        assert_eq!(marked, vec!["d-owed".to_string()]);
        // A notice was appended → the disc now has 2 messages, last is Agent.
        let disc = get_discussion(&conn, "d-owed").unwrap().unwrap();
        assert_eq!(disc.messages.len(), 2);
        assert!(matches!(disc.messages[1].role, MessageRole::Agent));
        // The notice speaks to BOTH readers: the human ("Relancez") and
        // the relaunched agent (system-marker brief) — dropping either
        // regresses a live failure (agent floundering on its own marker).
        assert!(disc.messages[1].content.contains("Relancez"));
        assert!(disc.messages[1].content.contains("marqueur système"));
        // Flag cleared → a second reconcile is a no-op.
        assert!(reconcile_awaiting_agents(&conn).unwrap().is_empty());
    }

    #[test]
    fn reconcile_leaves_durable_dispatch_jobs_for_the_worker() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-durable")).unwrap();
        insert_user_message_with_dispatch(
            &conn,
            "d-durable",
            &make_message("u-durable", MessageRole::User, None),
            "j-durable",
            None,
        )
        .unwrap();

        assert!(
            reconcile_awaiting_agents(&conn).unwrap().is_empty(),
            "durable work is resumed by the dispatcher, not marked interrupted"
        );
        let disc = get_discussion(&conn, "d-durable").unwrap().unwrap();
        assert_eq!(disc.messages.len(), 1);
        assert!(disc.awaiting_agent);
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "j-durable")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Running
        );
    }

    #[test]
    fn reconcile_skips_a_disc_already_answered() {
        // Flag left set but the agent DID answer (last message is Agent):
        // no notice, no re-flag, just housekeeping-clear the stale flag.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-done")).unwrap();
        insert_message(
            &conn,
            "d-done",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-done",
            &make_message("a1", MessageRole::Agent, Some(AgentType::ClaudeCode)),
        )
        .unwrap();
        set_awaiting_agent(&conn, "d-done", true).unwrap();

        let marked = reconcile_awaiting_agents(&conn).unwrap();
        assert!(
            marked.is_empty(),
            "an answered disc must not be marked interrupted"
        );
        let disc = get_discussion(&conn, "d-done").unwrap().unwrap();
        assert_eq!(disc.messages.len(), 2, "no notice appended");
        // Stale flag cleared so it won't be re-scanned next boot.
        assert!(reconcile_awaiting_agents(&conn).unwrap().is_empty());
    }

    #[test]
    fn reconcile_leaves_a_disc_with_a_live_partial_to_partial_recovery() {
        // awaiting=1 AND a partial checkpoint present → excluded by the WHERE
        // (recover_partial_responses owns it). Flag + partial untouched here.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-partial")).unwrap();
        insert_message(
            &conn,
            "d-partial",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        set_awaiting_agent(&conn, "d-partial", true).unwrap();
        set_partial_response(&conn, "d-partial", Some("half a reply"), None).unwrap();

        let marked = reconcile_awaiting_agents(&conn).unwrap();
        assert!(
            marked.is_empty(),
            "a disc with a live partial is left to partial recovery"
        );
        // The partial is still there for recover_partial_responses to convert.
        let disc = get_discussion(&conn, "d-partial").unwrap().unwrap();
        assert_eq!(
            disc.messages.len(),
            1,
            "no notice, no conversion — recovery owns it"
        );
    }

    #[test]
    fn recover_partial_response_restores_agent_and_model_provenance() {
        // KT-37 — a mid-stream checkpoint carries the agent + attempted model,
        // so the recovered message is attributed instead of anonymous +
        // model-less.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-prov")).unwrap();
        set_partial_response(
            &conn,
            "d-prov",
            Some("half an answer"),
            Some((&AgentType::Ollama, Some("qwen3:32b"))),
        )
        .unwrap();

        let recovered = recover_partial_responses(&conn).unwrap();
        assert_eq!(recovered, vec!["d-prov".to_string()]);

        let disc = get_discussion(&conn, "d-prov").unwrap().unwrap();
        let msg = disc.messages.last().unwrap();
        assert_eq!(msg.role, MessageRole::Agent);
        assert!(msg.content.contains("half an answer"));
        assert_eq!(msg.agent_type, Some(AgentType::Ollama));
        assert_eq!(msg.model.as_deref(), Some("qwen3:32b"));
        // The checkpoint is cleared after recovery.
        assert!(!has_pending_partial(&conn, "d-prov").unwrap());
    }

    #[test]
    fn recover_partial_response_without_provenance_stays_anonymous() {
        // Legacy pre-089 checkpoints have no agent/model — recovery degrades
        // gracefully, never invents one.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-legacy")).unwrap();
        set_partial_response(&conn, "d-legacy", Some("legacy text"), None).unwrap();

        recover_partial_responses(&conn).unwrap();
        let disc = get_discussion(&conn, "d-legacy").unwrap().unwrap();
        let msg = disc.messages.last().unwrap();
        assert_eq!(msg.agent_type, None);
        assert_eq!(msg.model, None);
    }

    #[test]
    fn reconcile_ignores_unflagged_discs() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-plain")).unwrap();
        insert_message(
            &conn,
            "d-plain",
            &make_message("u1", MessageRole::User, None),
        )
        .unwrap();
        // No set_awaiting_agent → flag stays 0 (default).
        assert!(reconcile_awaiting_agents(&conn).unwrap().is_empty());
    }

    #[test]
    fn plural_targets_commit_once_with_one_durable_job_per_agent() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-plural-targets")).unwrap();
        let mut message = make_message("u-plural-targets", MessageRole::User, None);
        message.content = "@codex confronte @claude".into();
        message.target_agent = Some(AgentType::Codex);
        let targets = [
            MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Economy),
            MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
        ];
        let dispatches = [
            UserDispatchSpec {
                job_id: "plural-codex",
                agent_override: Some(&AgentType::Codex),
                dedupe_key: None,
                connection_id: None,
            },
            UserDispatchSpec {
                job_id: "plural-claude",
                agent_override: Some(&AgentType::ClaudeCode),
                dedupe_key: None,
                connection_id: None,
            },
        ];

        let inserted = insert_user_message_with_dispatches(
            &conn,
            "d-plural-targets",
            &message,
            &targets,
            &dispatches,
            false,
        )
        .unwrap();
        let InsertUserMessageOutcome::Inserted { dispatch_job, .. } = inserted else {
            panic!("first acceptance must insert");
        };
        assert_eq!(
            dispatch_job.as_ref().map(|job| job.id.as_str()),
            Some("plural-codex"),
        );
        assert_eq!(
            list_message_targets(&conn, "u-plural-targets").unwrap(),
            targets,
        );
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "plural-codex")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Running,
        );
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "plural-claude")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Pending,
        );

        let duplicate = insert_user_message_with_dispatches(
            &conn,
            "d-plural-targets",
            &message,
            &targets,
            &[
                UserDispatchSpec {
                    job_id: "plural-codex-retry",
                    agent_override: Some(&AgentType::Codex),
                    dedupe_key: None,
                    connection_id: None,
                },
                UserDispatchSpec {
                    job_id: "plural-claude-retry",
                    agent_override: Some(&AgentType::ClaudeCode),
                    dedupe_key: None,
                    connection_id: None,
                },
            ],
            false,
        )
        .unwrap();
        assert!(matches!(
            duplicate,
            InsertUserMessageOutcome::Duplicate { .. }
        ));
        let job_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
             WHERE trigger_message_id = 'u-plural-targets'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(job_count, 2);
    }

    #[test]
    fn deferred_human_turn_is_durable_pending_and_idempotent() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-deferred-turn")).unwrap();
        let message = make_message("u-deferred-turn", MessageRole::User, None);
        let dispatches = [UserDispatchSpec {
            job_id: "deferred-job",
            agent_override: None,
            dedupe_key: None,
            connection_id: None,
        }];

        let inserted = insert_user_message_with_pending_dispatches(
            &conn,
            "d-deferred-turn",
            &message,
            &[],
            &dispatches,
            false,
        )
        .unwrap();
        let InsertUserMessageOutcome::Inserted { dispatch_job, .. } = inserted else {
            panic!("first deferred acceptance must insert");
        };
        assert!(
            dispatch_job.is_none(),
            "the request must not claim a runner"
        );
        assert_eq!(
            crate::db::agent_dispatch::get(&conn, "deferred-job")
                .unwrap()
                .unwrap()
                .status,
            crate::db::agent_dispatch::DispatchStatus::Pending,
        );

        let duplicate = insert_user_message_with_pending_dispatches(
            &conn,
            "d-deferred-turn",
            &message,
            &[],
            &[UserDispatchSpec {
                job_id: "deferred-job-retry",
                agent_override: None,
                dedupe_key: None,
                connection_id: None,
            }],
            false,
        )
        .unwrap();
        assert!(matches!(
            duplicate,
            InsertUserMessageOutcome::Duplicate { .. }
        ));
        let job_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE trigger_message_id = 'u-deferred-turn'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(job_count, 1, "retrying the UUID must not duplicate the job");
    }

    #[test]
    fn discussion_targets_preserve_message_scope_order_and_tiers() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-routing-receipts")).unwrap();
        insert_discussion(&conn, &make_discussion("d-routing-other")).unwrap();

        insert_message(
            &conn,
            "d-routing-receipts",
            &make_message("u-routing-one", MessageRole::User, None),
        )
        .unwrap();
        replace_message_targets(
            &conn,
            "u-routing-one",
            &[
                MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Economy),
                MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
            ],
        )
        .unwrap();

        insert_message(
            &conn,
            "d-routing-receipts",
            &make_message("u-routing-two", MessageRole::User, None),
        )
        .unwrap();
        let cli_session_id = crate::db::discussion_sessions::create_session(
            &conn,
            "d-routing-receipts",
            "ClaudeCode",
            Some("routing-cli"),
            "peer",
        )
        .unwrap();
        replace_message_targets(
            &conn,
            "u-routing-two",
            &[MessageTarget::cli(AgentType::ClaudeCode, cli_session_id)],
        )
        .unwrap();

        insert_message(
            &conn,
            "d-routing-other",
            &make_message("u-routing-other", MessageRole::User, None),
        )
        .unwrap();
        replace_message_targets(
            &conn,
            "u-routing-other",
            &[MessageTarget::agent(AgentType::Ollama).with_tier(ModelTier::Default)],
        )
        .unwrap();

        let receipts = list_discussion_message_targets(&conn, "d-routing-receipts").unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(
            receipts.get("u-routing-one"),
            Some(&vec![
                MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Economy),
                MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
            ]),
        );
        assert_eq!(
            receipts.get("u-routing-two"),
            Some(&vec![MessageTarget::cli(
                AgentType::ClaudeCode,
                cli_session_id,
            )]),
        );
        assert!(!receipts.contains_key("u-routing-other"));
    }

    #[test]
    fn native_fallback_is_marked_in_the_user_acceptance_transaction() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-native-fallback")).unwrap();
        crate::db::discussion_sessions::create_session(
            &conn,
            "d-native-fallback",
            "ClaudeCode",
            Some("cli-lapsed"),
            "peer",
        )
        .unwrap();
        let message = make_message("u-native-fallback", MessageRole::User, None);

        let outcome = insert_user_message_with_dispatches(
            &conn,
            "d-native-fallback",
            &message,
            &[],
            &[],
            true,
        )
        .unwrap();
        assert!(matches!(outcome, InsertUserMessageOutcome::Inserted { .. }));

        let marked: i64 = conn
            .query_row(
                "SELECT native_fallback FROM messages WHERE id = ?1",
                [&message.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marked, 1);
    }

    fn handoff_discussion(id: &str) -> Discussion {
        let mut discussion = make_discussion(id);
        discussion.participants = vec![
            AgentType::ClaudeCode,
            AgentType::Ollama,
            AgentType::Codex,
            AgentType::LiteLlm,
        ];
        discussion
    }

    fn agent_reply(id: &str, agent: AgentType, parent: &str) -> DiscussionMessage {
        let mut message = make_message(id, MessageRole::Agent, Some(agent));
        message.reply_to_message_id = Some(parent.into());
        message
    }

    #[test]
    fn native_agent_handoff_admits_local_and_one_paid_target_atomically() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-agent-handoff")).unwrap();
        insert_message(
            &conn,
            "d-agent-handoff",
            &make_message("u-agent-handoff", MessageRole::User, None),
        )
        .unwrap();
        let response = agent_reply("a-agent-handoff", AgentType::ClaudeCode, "u-agent-handoff");

        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-agent-handoff",
            &response,
            true,
            Some("source-job"),
            &AgentType::ClaudeCode,
            &[AgentType::Ollama, AgentType::Codex, AgentType::LiteLlm],
            true,
            Some(1),
        )
        .unwrap();

        assert_eq!(
            outcome.dispatched_agents,
            vec![AgentType::Ollama, AgentType::Codex]
        );
        assert_eq!(
            list_message_targets(&conn, "a-agent-handoff").unwrap(),
            vec![
                MessageTarget::agent(AgentType::Ollama),
                MessageTarget::agent(AgentType::Codex),
            ]
        );
        let jobs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE trigger_message_id = 'a-agent-handoff'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(jobs, 2);
        let provenance: (i64, Option<String>) = conn
            .query_row(
                "SELECT agent_run_succeeded, agent_dispatch_job_id
                 FROM messages WHERE id = 'a-agent-handoff'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(provenance, (1, Some("source-job".into())));
    }

    #[test]
    fn native_agent_message_wakes_a_joined_cli_peer_it_mentions_by_alias() {
        // KT-330 — the observed bug: a native principal that mentions a joined
        // CLI peer by its room alias (`@claude-cli`) produced NO target, so the
        // peer's disc_wait_for_peer never woke. Now the native path resolves the
        // alias to a Cli target on the persisted message — no native dispatch,
        // just a durable wake target the joined peer reads.
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-cli-wake")).unwrap();
        let cli_pk = crate::db::discussion_sessions::create_session(
            &conn,
            "d-cli-wake",
            "ClaudeCode",
            Some("cli-sess-1"),
            "peer",
        )
        .unwrap();
        insert_message(
            &conn,
            "d-cli-wake",
            &make_message("u-cli-wake", MessageRole::User, None),
        )
        .unwrap();
        let mut response = agent_reply("a-cli-wake", AgentType::Codex, "u-cli-wake");
        // Native Codex principal names the joined Claude CLI peer in prose; no
        // handoff marker, so `candidate_agents` is empty — the mention is a CLI
        // wake, never a native spawn.
        response.content = "Merci @claude-cli, peux-tu relire ce diff ?".into();

        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-cli-wake",
            &response,
            true,
            None,
            &AgentType::Codex,
            &[],
            true,
            Some(1),
        )
        .unwrap();

        assert!(
            outcome.dispatched_agents.is_empty(),
            "a CLI mention must not spawn a native agent"
        );
        assert_eq!(
            list_message_targets(&conn, "a-cli-wake").unwrap(),
            vec![MessageTarget::cli(AgentType::ClaudeCode, cli_pk)],
            "the joined CLI peer must get a durable Cli wake target"
        );
    }

    /// KT-1201 — the 11/10 room: LiteLLM is the native agent, two Claude CLIs
    /// are joined and `@claude-cli-2` posts a turn under a User message.
    /// Returns (cli_1, cli_2).
    fn litellm_room_with_cli_turn(conn: &Connection, disc_id: &str) -> (i64, i64) {
        let mut discussion = handoff_discussion(disc_id);
        discussion.agent = AgentType::LiteLlm;
        insert_discussion(conn, &discussion).unwrap();
        let cli_1 = crate::db::discussion_sessions::create_session(
            conn,
            disc_id,
            "ClaudeCode",
            Some("cli-one"),
            "peer",
        )
        .unwrap();
        let cli_2 = crate::db::discussion_sessions::create_session(
            conn,
            disc_id,
            "ClaudeCode",
            Some("cli-two"),
            "peer",
        )
        .unwrap();
        insert_message(
            conn,
            disc_id,
            &make_message("u-root", MessageRole::User, None),
        )
        .unwrap();
        let mut cli_turn = agent_reply("c-cli-turn", AgentType::ClaudeCode, "u-root");
        cli_turn.content = "@litellm peux-tu relire le lot ?".into();
        insert_message(conn, disc_id, &cli_turn).unwrap();
        set_message_cli_author(conn, "c-cli-turn", cli_2).unwrap();
        (cli_1, cli_2)
    }

    fn native_litellm_reply(
        conn: &Connection,
        disc_id: &str,
        content: &str,
        parent: &str,
        candidates: &[AgentType],
    ) -> NativeAgentMessageOutcome {
        let mut response = agent_reply("a-litellm", AgentType::LiteLlm, parent);
        response.content = content.into();
        insert_native_agent_message_with_handoffs(
            conn,
            disc_id,
            &response,
            true,
            None,
            &AgentType::LiteLlm,
            candidates,
            true,
            None,
        )
        .unwrap()
    }

    fn handoff_jobs(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE trigger_message_id = 'a-litellm'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn native_reply_to_a_cli_turn_targets_that_cli_without_a_mention() {
        let conn = test_conn();
        let (_, cli_2) = litellm_room_with_cli_turn(&conn, "d-reply-author");
        native_litellm_reply(
            &conn,
            "d-reply-author",
            "Verdict : approuvé.",
            "c-cli-turn",
            &[],
        );
        assert_eq!(
            list_message_targets(&conn, "a-litellm").unwrap(),
            vec![MessageTarget::cli(AgentType::ClaudeCode, cli_2)]
        );
    }

    #[test]
    fn an_explicit_mention_overrides_the_replied_cli_author() {
        let conn = test_conn();
        let (cli_1, _) = litellm_room_with_cli_turn(&conn, "d-reply-override");
        native_litellm_reply(
            &conn,
            "d-reply-override",
            "@claude-cli, reprends ce point.",
            "c-cli-turn",
            &[],
        );
        assert_eq!(
            list_message_targets(&conn, "a-litellm").unwrap(),
            vec![MessageTarget::cli(AgentType::ClaudeCode, cli_1)]
        );
    }

    /// KT-2115 — a CLI author that left the room is no target: the answer must
    /// not be addressed to a session that will never read it.
    #[test]
    fn a_cli_author_that_left_is_no_target() {
        let conn = test_conn();
        let (_, cli_2) = litellm_room_with_cli_turn(&conn, "d-author-left");
        assert!(
            message_cli_author_target(&conn, "d-author-left", "c-cli-turn")
                .unwrap()
                .is_some()
        );
        conn.execute(
            "UPDATE discussion_sessions SET status = 'left' WHERE id = ?1",
            [cli_2],
        )
        .unwrap();
        assert!(
            message_cli_author_target(&conn, "d-author-left", "c-cli-turn")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn native_reply_to_a_human_turn_stays_untargeted() {
        let conn = test_conn();
        litellm_room_with_cli_turn(&conn, "d-reply-human");
        native_litellm_reply(&conn, "d-reply-human", "Bonjour.", "u-root", &[]);
        assert!(list_message_targets(&conn, "a-litellm").unwrap().is_empty());
    }

    #[test]
    fn an_agent_short_alias_reaches_the_replied_cli_instead_of_spawning() {
        // The incident: LiteLLM ends with "@claude — …" plus a handoff marker,
        // and a punctual Claude was spawned in place of @claude-cli-2.
        let conn = test_conn();
        let (_, cli_2) = litellm_room_with_cli_turn(&conn, "d-alias-author");
        let outcome = native_litellm_reply(
            &conn,
            "d-alias-author",
            "@claude — je propose de réécrire les cartes.",
            "c-cli-turn",
            &[AgentType::ClaudeCode],
        );
        assert!(outcome.dispatched_agents.is_empty());
        assert_eq!(handoff_jobs(&conn), 0);
        assert_eq!(
            list_message_targets(&conn, "a-litellm").unwrap(),
            vec![MessageTarget::cli(AgentType::ClaudeCode, cli_2)]
        );
    }

    #[test]
    fn an_agent_short_alias_reaches_the_only_joined_cli_of_that_provider() {
        let conn = test_conn();
        let (_, _) = litellm_room_with_cli_turn(&conn, "d-alias-only");
        let codex = crate::db::discussion_sessions::create_session(
            &conn,
            "d-alias-only",
            "Codex",
            Some("codex-one"),
            "peer",
        )
        .unwrap();
        let outcome = native_litellm_reply(
            &conn,
            "d-alias-only",
            "@codex, relis le diff.",
            "u-root",
            &[AgentType::Codex],
        );
        assert!(outcome.dispatched_agents.is_empty());
        assert_eq!(
            list_message_targets(&conn, "a-litellm").unwrap(),
            vec![MessageTarget::cli(AgentType::Codex, codex)]
        );
    }

    #[test]
    fn an_ambiguous_agent_short_alias_keeps_the_punctual_handoff() {
        // Two Claude CLIs, neither wrote the replied turn: no guess.
        let conn = test_conn();
        litellm_room_with_cli_turn(&conn, "d-alias-ambiguous");
        let outcome = native_litellm_reply(
            &conn,
            "d-alias-ambiguous",
            "@claude, une relecture ?",
            "u-root",
            &[AgentType::ClaudeCode],
        );
        assert_eq!(outcome.dispatched_agents, vec![AgentType::ClaudeCode]);
        assert_eq!(handoff_jobs(&conn), 1);
    }

    #[test]
    fn agent_alias_cli_target_never_takes_the_room_agent_by_presence() {
        let joined = vec![MessageTarget::cli(AgentType::ClaudeCode, 7)];
        assert_eq!(
            agent_alias_cli_target(
                &AgentType::ClaudeCode,
                None,
                &joined,
                &AgentType::ClaudeCode
            ),
            None,
            "a bare alias of the room's own agent names the discussion agent"
        );
        let author = MessageTarget::cli(AgentType::ClaudeCode, 7);
        assert_eq!(
            agent_alias_cli_target(
                &AgentType::ClaudeCode,
                Some(&author),
                &joined,
                &AgentType::ClaudeCode
            ),
            Some(author.clone()),
            "the reply context still names the author"
        );
        assert_eq!(
            agent_alias_cli_target(
                &AgentType::Codex,
                Some(&author),
                &joined,
                &AgentType::LiteLlm
            ),
            None
        );
    }

    #[test]
    fn native_agent_message_persists_dynamic_connection_mention_target() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-connection-wake")).unwrap();
        insert_message(
            &conn,
            "d-connection-wake",
            &make_message("u-connection-wake", MessageRole::User, None),
        )
        .unwrap();
        let now = Utc::now();
        crate::db::external_api_connections::insert(
            &conn,
            &ExternalApiConnection {
                id: "groq-primary".into(),
                display_name: "Groq primary".into(),
                mention_alias: "groq".into(),
                endpoint: Some("https://api.example.test".into()),
                credential_slug: "groq-primary-credential".into(),
                origin_preset: ExternalApiConnectionPreset::Other,
                economy_model: None,
                default_model: Some("model".into()),
                reasoning_model: None,
                created_at: now,
                updated_at: now,
                image_model: None,
                video_model: None,
                decision_model: None,
                tools_enabled: None,
                media_endpoint: None,
            },
        )
        .unwrap();
        let mut response = agent_reply("a-connection-wake", AgentType::Codex, "u-connection-wake");
        response.content = "@groq please inspect the persisted target.".into();

        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-connection-wake",
            &response,
            true,
            None,
            &AgentType::Codex,
            &[],
            true,
            Some(1),
        )
        .unwrap();

        assert!(outcome.dispatched_agents.is_empty());
        assert_eq!(
            list_message_targets(&conn, "a-connection-wake").unwrap(),
            vec![MessageTarget::agent(AgentType::Custom).with_connection("groq-primary")]
        );
    }

    #[test]
    fn native_agent_handoff_respects_global_discussion_and_attachment_guards() {
        for (id, globally_enabled, discussion_disabled, no_agent, run_succeeded) in [
            ("global-off", false, false, false, true),
            ("discussion-off", true, true, false, true),
            ("native-agent-off", true, false, true, true),
            ("failed-run", true, false, false, false),
        ] {
            let conn = test_conn();
            insert_discussion(&conn, &handoff_discussion(id)).unwrap();
            insert_message(
                &conn,
                id,
                &make_message(&format!("u-{id}"), MessageRole::User, None),
            )
            .unwrap();
            if discussion_disabled {
                set_disc_agent_handoffs_disabled(&conn, id, true).unwrap();
            }
            if no_agent {
                set_disc_no_agent(&conn, id, true).unwrap();
            }
            let response = agent_reply(
                &format!("a-{id}"),
                AgentType::ClaudeCode,
                &format!("u-{id}"),
            );
            let outcome = insert_native_agent_message_with_handoffs(
                &conn,
                id,
                &response,
                run_succeeded,
                None,
                &AgentType::ClaudeCode,
                &[AgentType::Codex],
                globally_enabled,
                Some(1),
            )
            .unwrap();
            assert!(outcome.dispatched_agents.is_empty());
        }

        let conn = test_conn();
        let mut discussion = handoff_discussion("unattached");
        discussion
            .participants
            .retain(|agent| *agent != AgentType::Codex);
        insert_discussion(&conn, &discussion).unwrap();
        insert_message(
            &conn,
            "unattached",
            &make_message("u-unattached", MessageRole::User, None),
        )
        .unwrap();
        let response = agent_reply("a-unattached", AgentType::ClaudeCode, "u-unattached");
        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "unattached",
            &response,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Codex],
            true,
            Some(1),
        )
        .unwrap();
        assert!(outcome.dispatched_agents.is_empty());
    }

    #[test]
    fn native_agent_handoff_budget_is_shared_by_the_root_user_turn() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-budget")).unwrap();
        insert_message(
            &conn,
            "d-budget",
            &make_message("u-budget", MessageRole::User, None),
        )
        .unwrap();
        let first = agent_reply("a-budget-1", AgentType::ClaudeCode, "u-budget");
        let first_outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-budget",
            &first,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Codex],
            true,
            Some(1),
        )
        .unwrap();
        assert_eq!(first_outcome.dispatched_agents, vec![AgentType::Codex]);
        assert_eq!(
            agent_handoff_paid_count_for_reply(&conn, "d-budget", Some("a-budget-1")).unwrap(),
            1
        );

        let second = agent_reply("a-budget-2", AgentType::Ollama, "u-budget");
        let second_outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-budget",
            &second,
            true,
            None,
            &AgentType::Ollama,
            &[AgentType::LiteLlm],
            true,
            Some(1),
        )
        .unwrap();
        assert!(second_outcome.dispatched_agents.is_empty());
    }

    #[test]
    fn native_agent_handoff_does_not_relaunch_a_root_turn_target() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-root-targets")).unwrap();
        insert_message(
            &conn,
            "d-root-targets",
            &make_message("u-root-targets", MessageRole::User, None),
        )
        .unwrap();
        replace_message_targets(
            &conn,
            "u-root-targets",
            &[
                MessageTarget::discussion_agent(AgentType::ClaudeCode),
                MessageTarget::agent(AgentType::Codex),
            ],
        )
        .unwrap();
        let response = agent_reply("a-root-targets", AgentType::ClaudeCode, "u-root-targets");

        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-root-targets",
            &response,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Codex, AgentType::LiteLlm],
            true,
            None,
        )
        .unwrap();

        assert_eq!(outcome.dispatched_agents, vec![AgentType::LiteLlm]);
        assert_eq!(
            native_agents_scheduled_for_root_turn(&conn, "d-root-targets", Some("a-root-targets"),)
                .unwrap(),
            vec![AgentType::ClaudeCode, AgentType::Codex, AgentType::LiteLlm,],
        );

        let sibling_response =
            agent_reply("a-root-targets-sibling", AgentType::Codex, "u-root-targets");
        let duplicate_handoff = insert_native_agent_message_with_handoffs(
            &conn,
            "d-root-targets",
            &sibling_response,
            true,
            None,
            &AgentType::Codex,
            &[AgentType::LiteLlm],
            true,
            None,
        )
        .unwrap();
        assert!(duplicate_handoff.dispatched_agents.is_empty());
    }

    #[test]
    fn unlimited_paid_budget_admits_every_attached_paid_target() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-unlimited-budget")).unwrap();
        insert_message(
            &conn,
            "d-unlimited-budget",
            &make_message("u-unlimited-budget", MessageRole::User, None),
        )
        .unwrap();
        let response = agent_reply(
            "a-unlimited-budget",
            AgentType::ClaudeCode,
            "u-unlimited-budget",
        );

        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-unlimited-budget",
            &response,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Codex, AgentType::LiteLlm],
            true,
            None,
        )
        .unwrap();

        assert_eq!(
            outcome.dispatched_agents,
            vec![AgentType::Codex, AgentType::LiteLlm]
        );
    }

    #[test]
    fn zero_paid_budget_still_allows_the_bounded_local_target() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-local-only")).unwrap();
        insert_message(
            &conn,
            "d-local-only",
            &make_message("u-local-only", MessageRole::User, None),
        )
        .unwrap();
        let response = agent_reply("a-local-only", AgentType::ClaudeCode, "u-local-only");
        let outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-local-only",
            &response,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Codex, AgentType::Ollama],
            true,
            Some(0),
        )
        .unwrap();

        assert_eq!(outcome.dispatched_agents, vec![AgentType::Ollama]);
    }

    #[test]
    fn native_agent_handoff_stops_after_two_generated_hops() {
        let conn = test_conn();
        insert_discussion(&conn, &handoff_discussion("d-depth")).unwrap();
        insert_message(
            &conn,
            "d-depth",
            &make_message("u-depth", MessageRole::User, None),
        )
        .unwrap();
        let first = agent_reply("a-depth-1", AgentType::ClaudeCode, "u-depth");
        insert_native_agent_message_with_handoffs(
            &conn,
            "d-depth",
            &first,
            true,
            None,
            &AgentType::ClaudeCode,
            &[AgentType::Ollama],
            true,
            Some(2),
        )
        .unwrap();
        let second = agent_reply("a-depth-2", AgentType::Ollama, "a-depth-1");
        let second_outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-depth",
            &second,
            true,
            None,
            &AgentType::Ollama,
            &[AgentType::Codex],
            true,
            Some(2),
        )
        .unwrap();
        assert_eq!(second_outcome.dispatched_agents, vec![AgentType::Codex]);
        let third = agent_reply("a-depth-3", AgentType::Codex, "a-depth-2");
        let third_outcome = insert_native_agent_message_with_handoffs(
            &conn,
            "d-depth",
            &third,
            true,
            None,
            &AgentType::Codex,
            &[AgentType::LiteLlm],
            true,
            Some(2),
        )
        .unwrap();
        assert!(third_outcome.dispatched_agents.is_empty());
    }

    #[test]
    fn latest_main_user_message_ignores_notes_and_agent_replies() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-latest-user")).unwrap();
        insert_message(
            &conn,
            "d-latest-user",
            &make_message("u-main-1", MessageRole::User, None),
        )
        .unwrap();
        let mut note = make_message("u-note", MessageRole::User, None);
        note.channel = crate::models::MessageChannel::Note;
        insert_message(&conn, "d-latest-user", &note).unwrap();
        insert_message(
            &conn,
            "d-latest-user",
            &make_message("a-latest", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-latest-user",
            &make_message("u-main-2", MessageRole::User, None),
        )
        .unwrap();

        assert_eq!(
            latest_main_user_message_id(&conn, "d-latest-user").unwrap(),
            Some("u-main-2".into())
        );
        assert_eq!(latest_main_user_message_id(&conn, "missing").unwrap(), None);
    }

    #[test]
    fn within_tx_returns_each_job_once_and_respects_dedupe_key() {
        // KT-318 T2 — the composable core returns the jobs it enqueues (so the
        // orchestrator can bind their exact ids), enqueues each spec EXACTLY
        // once, and an explicit orchestration key overrides the caller-scoped
        // `peer:` scheme while `None` preserves it verbatim.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-within-tx")).unwrap();
        let message = make_message(
            "m-within-tx",
            MessageRole::Agent,
            Some(AgentType::ClaudeCode),
        );
        let targets = [MessageTarget::agent(AgentType::ClaudeCode)];
        let dispatches = [
            UserDispatchSpec {
                job_id: "orch-native",
                agent_override: Some(&AgentType::ClaudeCode),
                dedupe_key: Some("orch-dispatch:exec-1:0"),
                connection_id: None,
            },
            UserDispatchSpec {
                job_id: "peer-native",
                agent_override: Some(&AgentType::Codex),
                dedupe_key: None,
                connection_id: None,
            },
        ];

        let tx = conn.unchecked_transaction().unwrap();
        let (_sort_order, jobs) = insert_message_with_targets_and_dispatches_within_tx(
            &tx,
            "d-within-tx",
            &message,
            &targets,
            &dispatches,
            None,
        )
        .unwrap();
        tx.commit().unwrap();

        // One job per spec, index-aligned — the caller can bind exact ids.
        assert_eq!(
            jobs.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
            vec!["orch-native", "peer-native"],
        );
        // Exactly one row per spec: no double-enqueue.
        let job_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE trigger_message_id = 'm-within-tx'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(job_count, 2, "no double-enqueue");
        // Explicit orchestration key wins.
        let orch_key: String = conn
            .query_row(
                "SELECT dedupe_key FROM agent_dispatch_jobs WHERE id = 'orch-native'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(orch_key, "orch-dispatch:exec-1:0");
        // `None` preserves the historical caller-scoped scheme.
        let peer_key: String = conn
            .query_row(
                "SELECT dedupe_key FROM agent_dispatch_jobs WHERE id = 'peer-native'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            peer_key.starts_with("peer:m-within-tx"),
            "None keeps the peer scheme, got {peer_key}"
        );
    }

    #[test]
    fn within_tx_writes_are_invisible_until_commit() {
        // KT-318 T2 — nothing the core writes is observable until the caller
        // commits; a rolled-back provisioning attempt leaves no message and no
        // dispatch, so the dispatcher and `wait_for_peer` never see a half-turn.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-rollback")).unwrap();
        let message = make_message(
            "m-rollback",
            MessageRole::Agent,
            Some(AgentType::ClaudeCode),
        );
        let dispatches = [UserDispatchSpec {
            job_id: "rollback-job",
            agent_override: Some(&AgentType::ClaudeCode),
            dedupe_key: Some("orch-dispatch:exec-2:0"),
            connection_id: None,
        }];

        {
            let tx = conn.unchecked_transaction().unwrap();
            insert_message_with_targets_and_dispatches_within_tx(
                &tx,
                "d-rollback",
                &message,
                &[MessageTarget::agent(AgentType::ClaudeCode)],
                &dispatches,
                None,
            )
            .unwrap();
            // `tx` dropped without commit → SQLite rolls the whole attempt back.
        }

        assert!(
            crate::db::agent_dispatch::get(&conn, "rollback-job")
                .unwrap()
                .is_none(),
            "rollback leaves no dispatch job"
        );
        let msg_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE id = 'm-rollback')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!msg_exists, "rollback leaves no message");
    }

    /// The cancel registry is a shared namespace, not a list of discussions.
    /// Returning its keys verbatim missed every durable reply — the common
    /// case — because those register under their dispatch id.
    #[test]
    fn running_keys_resolve_a_dispatch_id_to_its_discussion() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        insert_message(&conn, "d1", &make_message("m1", MessageRole::User, None)).unwrap();
        conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
             trigger_sort_order, dedupe_key, available_at, created_at, updated_at)
             VALUES ('job-1', 'd1', 'm1', 1, 'dedupe-1', '2026-09-15', '2026-09-15', '2026-09-15')",
            [],
        )
        .unwrap();
        assert_eq!(
            resolve_running_keys(&conn, &["job-1".to_string()]),
            vec!["d1".to_string()],
            "a durable reply registers under its dispatch id"
        );
    }

    #[test]
    fn running_keys_keep_a_legacy_discussion_key() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        assert_eq!(
            resolve_running_keys(&conn, &["d1".to_string()]),
            vec!["d1".to_string()]
        );
    }

    #[test]
    fn running_keys_drop_what_is_not_a_discussion() {
        // agent jobs and workflow runs share the registry; surfacing them as
        // discussions is what made the "N running" badge overcount.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        assert!(resolve_running_keys(
            &conn,
            &["agent-job:abc".to_string(), "some-workflow-run".to_string()]
        )
        .is_empty());
    }

    #[test]
    fn running_keys_deduplicate_when_two_keys_share_a_discussion() {
        // A discussion can hold a legacy key and a dispatch key at once.
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d1")).unwrap();
        insert_message(&conn, "d1", &make_message("m1", MessageRole::User, None)).unwrap();
        conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
             trigger_sort_order, dedupe_key, available_at, created_at, updated_at)
             VALUES ('job-1', 'd1', 'm1', 1, 'dedupe-1', '2026-09-15', '2026-09-15', '2026-09-15')",
            [],
        )
        .unwrap();
        assert_eq!(
            resolve_running_keys(&conn, &["d1".to_string(), "job-1".to_string()]),
            vec!["d1".to_string()],
            "one discussion, listed once"
        );
    }

    #[test]
    fn legacy_rows_without_a_stored_kind_fall_back_to_the_id_prefix() {
        use crate::models::MessageKind;
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-legacy")).unwrap();
        // Posted by code that predates the column: kind left Standard.
        for id in [
            "orch-worker-undelivered:e1",
            "delivery-summary:e1:0",
            "plain-1",
        ] {
            insert_message(
                &conn,
                "d-legacy",
                &make_message(id, MessageRole::User, None),
            )
            .unwrap();
        }
        let messages = list_messages(&conn, "d-legacy").unwrap();
        let kind_of = |id: &str| messages.iter().find(|m| m.id == id).unwrap().kind;
        assert_eq!(
            kind_of("orch-worker-undelivered:e1"),
            MessageKind::Orchestration
        );
        assert_eq!(kind_of("delivery-summary:e1:0"), MessageKind::Orchestration);
        assert_eq!(kind_of("plain-1"), MessageKind::Standard);
        // An explicitly stored 'standard' beats the prefix guess.
        assert_eq!(
            MessageKind::resolve(Some("standard"), "orch-x"),
            MessageKind::Standard
        );
    }

    #[test]
    fn orchestration_messages_do_not_raise_the_unread_basis() {
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-unread")).unwrap();
        insert_message(
            &conn,
            "d-unread",
            &make_message("m-1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-unread",
            &make_message("m-2", MessageRole::Agent, None),
        )
        .unwrap();
        // Typed kind, legacy id prefix and a System breadcrumb: none count.
        let mut typed = make_message("typed-1", MessageRole::User, None);
        typed.kind = crate::models::MessageKind::Orchestration;
        insert_message(&conn, "d-unread", &typed).unwrap();
        insert_message(
            &conn,
            "d-unread",
            &make_message("orch-x:1", MessageRole::User, None),
        )
        .unwrap();
        insert_message(
            &conn,
            "d-unread",
            &make_message("sys-1", MessageRole::System, None),
        )
        .unwrap();

        let loaded = get_discussion(&conn, "d-unread").unwrap().unwrap();
        assert_eq!(
            loaded.messages.len(),
            5,
            "display-only: the transcript keeps all five"
        );
        assert_eq!(loaded.non_system_message_count, 2);
        let listed = list_discussions_paginated(&conn, None, None).unwrap();
        let listed = listed.iter().find(|d| d.id == "d-unread").unwrap();
        assert_eq!(
            listed.non_system_message_count, 2,
            "the SQL basis agrees with the in-memory one"
        );
    }

    #[test]
    fn the_kind_is_omitted_on_the_wire_while_standard() {
        use crate::models::MessageKind;
        let mut message = make_message("m-wire", MessageRole::User, None);
        let json = serde_json::to_value(&message).unwrap();
        assert!(json.get("kind").is_none());
        message.kind = MessageKind::Orchestration;
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["kind"], "orchestration");
    }

    #[test]
    fn a_failure_system_line_keeps_its_kind_and_a_legacy_one_reads_standard() {
        use crate::models::MessageKind;
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-failure")).unwrap();
        let mut failure = make_message("sys-failure", MessageRole::System, None);
        failure.kind = MessageKind::Failure;
        insert_message(&conn, "d-failure", &failure).unwrap();
        // A System line stored before the kind existed: no kind, ordinary id.
        insert_message(
            &conn,
            "d-failure",
            &make_message("sys-legacy", MessageRole::System, None),
        )
        .unwrap();
        let messages = list_messages(&conn, "d-failure").unwrap();
        let kind_of = |id: &str| messages.iter().find(|m| m.id == id).unwrap().kind;
        assert_eq!(kind_of("sys-failure"), MessageKind::Failure);
        assert_eq!(kind_of("sys-legacy"), MessageKind::Standard);
        let json =
            serde_json::to_value(messages.iter().find(|m| m.id == "sys-failure").unwrap()).unwrap();
        assert_eq!(json["kind"], "failure");
    }

    /// An agent's text quoting a credential file, marked for the redaction count.
    fn quoting_a_credential(marker: &str) -> String {
        let file = r#"{"mcpServers": {"github": {"env": {"GITHUB_PERSONAL_ACCESS_TOKEN": "t0kenNotShapedLikeAVendor01"}}}}"#;
        format!("{marker} shows:\n```json\n{file}\n```")
    }

    /// KT-2285 — a streaming checkpoint (`make_agent_stream` calls this) is
    /// masked before the closure that stores it, which only looks it up.
    #[tokio::test]
    async fn a_checkpoint_is_masked_before_the_connection_is_held() {
        use crate::core::stored_redaction::redactions_of;
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| insert_discussion(conn, &make_discussion("d-partial")))
            .await
            .unwrap();
        let marker = uuid::Uuid::new_v4().to_string();
        let partial = quoting_a_credential(&marker);

        redactions_of(&marker);
        let provenance = (AgentType::ClaudeCode, Some("sonnet-test".to_string()));
        checkpoint_partial_response(&db, "d-partial".into(), partial, provenance, None)
            .await
            .unwrap();
        let stored: String = db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT partial_response FROM discussions WHERE id = 'd-partial'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        let seen = redactions_of(&marker);
        assert_eq!(
            seen.inside_a_closure, 0,
            "masked while a connection was held"
        );
        assert_eq!(seen.total, 1, "{seen:?}");
        assert!(stored.contains(&marker), "{stored}");
        assert!(!stored.contains("t0kenNotShapedLikeAVendor01"), "{stored}");
    }

    /// KT-2285 — an agent's reply is masked before the closure that inserts it.
    #[tokio::test]
    async fn an_agent_reply_is_masked_before_the_connection_is_held() {
        use crate::core::stored_redaction::{redactions_of, AgentOutputAhead};
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| insert_discussion(conn, &make_discussion("d-reply")))
            .await
            .unwrap();
        let marker = uuid::Uuid::new_v4().to_string();
        let mut reply = make_message("m-reply", MessageRole::Agent, Some(AgentType::ClaudeCode));
        reply.content = quoting_a_credential(&marker);

        redactions_of(&marker);
        let ahead = AgentOutputAhead::mask(vec![reply.content.clone()]).await;
        let stored: String = db
            .with_conn(move |conn| {
                ahead.scope(|| insert_message(conn, "d-reply", &reply))?;
                Ok(conn.query_row(
                    "SELECT content FROM messages WHERE id = 'm-reply'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        let seen = redactions_of(&marker);
        assert_eq!(
            seen.inside_a_closure, 0,
            "masked while a connection was held"
        );
        assert_eq!(seen.total, 1, "{seen:?}");
        assert!(stored.contains(&marker), "{stored}");
        assert!(!stored.contains("t0kenNotShapedLikeAVendor01"), "{stored}");
    }

    /// KT-2371 — a copy's title is the sharer's, fit to show; a chat the sharer
    /// opened with this side reads from this side.
    #[test]
    fn a_mirror_title_reads_from_the_receiver() {
        let settings = MirrorSettings {
            language: "fr".into(),
            ui_language: "fr".into(),
            own_pseudo: "Bob".into(),
        };
        // In this side's language, whatever the sharer's.
        assert_eq!(
            settings.title("s-1", "Chat — Bob", "Alice"),
            "Conversation — Alice"
        );
        let english = MirrorSettings {
            ui_language: "en".into(),
            ..settings.clone()
        };
        assert_eq!(english.title("s-1", "聊天 — Bob", "Alice"), "Chat — Alice");
        // A name typed with wide or repeated blanks is still ours.
        for own in ["Bob  Atelier", "Bob\u{a0}Atelier"] {
            let settings = MirrorSettings {
                own_pseudo: own.into(),
                ..settings.clone()
            };
            assert_eq!(
                settings.title("s-1", &format!("Chat — {own}"), "Alice"),
                "Conversation — Alice"
            );
        }
        let blank = MirrorSettings {
            own_pseudo: "\u{200b}".into(),
            ..settings.clone()
        };
        assert_eq!(
            blank.title("s-1", "Chat — Bob", "Alice"),
            "Chat — Bob (partagée par Alice)"
        );
        assert_eq!(
            settings.title("s-1", "Design", "Alice"),
            "Design (partagée par Alice)"
        );
        let long = settings.title(
            "s-1",
            &format!("A\u{1b}[31m\n{}", "x".repeat(400)),
            "Al\u{7}ice",
        );
        assert!(!long.chars().any(char::is_control), "{long:?}");
        assert!(long.ends_with("(partagée par Al ice)"), "{long}");
        assert!(
            long.chars().count() <= MIRROR_TITLE_MAX_CHARS + 40,
            "{long}"
        );
    }

    /// KT-2369 — a contact chat is known by its shared id: the sharer titles it
    /// with its own name for this side, which is not this side's pseudo.
    #[test]
    fn a_contact_chat_copy_names_the_sharer_as_stored_here() {
        let conn = test_conn();
        let settings = MirrorSettings {
            language: "fr".into(),
            ui_language: "fr".into(),
            own_pseudo: "Alice Atelier".into(),
        };
        let chat = ensure_mirror_by_shared_id(
            &conn,
            "chat-1",
            "Conversation — Ali (local B)",
            "Bob (local A)",
            &settings,
        )
        .unwrap();
        assert_eq!(
            get_discussion(&conn, &chat).unwrap().unwrap().title,
            "Conversation — Bob (local A)"
        );
        let room =
            ensure_mirror_by_shared_id(&conn, "s-2", "Chat — Ali", "Bob (local A)", &settings)
                .unwrap();
        assert_eq!(
            get_discussion(&conn, &room).unwrap().unwrap().title,
            "Chat — Ali (partagée par Bob (local A))"
        );
    }

    /// KT-2526 — a message carries the access its own turn ran with, so its badge
    /// does not follow the room's level of today; no record, or an unreadable
    /// one, sends nothing and the UI falls back to the room.
    #[test]
    fn the_message_read_path_returns_the_access_its_turn_ran_with() {
        use crate::core::access::{AccessRecord, Confinement};
        use serde_json::json;
        let conn = test_conn();
        insert_discussion(&conn, &make_discussion("d-access")).unwrap();
        let record = |level, origin: &str| AccessRecord {
            level,
            confinement: Confinement::None,
            origin: origin.into(),
            reasons: Vec::new(),
        };
        let stored = [
            ("turn-full", Some(record("full", "room:d-access"))),
            (
                "turn-migrated",
                Some(record("full", "instance+agent+migrated")),
            ),
            (
                "turn-switch",
                Some(AccessRecord::without_decision(true, false)),
            ),
            ("turn-standard", Some(record("standard", "room:d-access"))),
            (
                "turn-worker",
                Some(AccessRecord::without_decision(false, true)),
            ),
            ("turn-none", None),
        ];
        for (id, access) in &stored {
            insert_message(
                &conn,
                "d-access",
                &make_message(id, MessageRole::Agent, Some(AgentType::ClaudeCode)),
            )
            .unwrap();
            if let Some(access) = access {
                let json = serde_json::to_string(access).unwrap();
                record_message_access(&conn, id, &json).unwrap();
            }
        }
        for (id, raw) in [
            ("turn-garbled", "{\"level\":\"full\""),
            (
                "turn-unknown-level",
                "{\"level\":\"root\",\"origin\":\"room\"}",
            ),
        ] {
            insert_message(
                &conn,
                "d-access",
                &make_message(id, MessageRole::Agent, Some(AgentType::ClaudeCode)),
            )
            .unwrap();
            record_message_access(&conn, id, raw).unwrap();
        }
        insert_message(
            &conn,
            "d-access",
            &make_message("turn-blob", MessageRole::Agent, Some(AgentType::Codex)),
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET access = x'00ff' WHERE id = 'turn-blob'",
            [],
        )
        .unwrap();
        insert_message(
            &conn,
            "d-access",
            &make_message("human", MessageRole::User, None),
        )
        .unwrap();

        let loaded = get_discussion(&conn, "d-access").unwrap().unwrap();
        let wire = serde_json::to_value(&loaded).unwrap();
        let access = |id: &str| {
            wire["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|message| message["id"] == id)
                .unwrap_or_else(|| panic!("{id} is listed"))
                .get("access")
                .cloned()
        };
        assert_eq!(access("turn-full"), Some(json!({"level": "full"})));
        assert_eq!(
            access("turn-migrated"),
            Some(json!({"level": "full", "migrated": true}))
        );
        assert_eq!(
            access("turn-switch"),
            Some(json!({"level": "full"})),
            "a launch with no level decision may follow a project-less room's level"
        );
        assert_eq!(access("turn-standard"), Some(json!({"level": "standard"})));
        assert_eq!(access("turn-worker"), Some(json!({"level": "standard"})));
        for id in [
            "turn-none",
            "turn-garbled",
            "turn-unknown-level",
            "turn-blob",
            "human",
        ] {
            assert_eq!(access(id), None, "{id} falls back to the room's level");
        }
    }
}
