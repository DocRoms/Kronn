use crate::db::assistant_conversations::*;
use crate::db::Database;
use crate::models::{AgentType, Discussion, ModelTier};
use chrono::Utc;
use rusqlite::params;

fn discussion(id: &str) -> Discussion {
    let now = Utc::now();
    Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: id.into(),
        project_id: None,
        title: format!("Assistant {id}"),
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

fn custom_api(id: &str, target: Option<&str>) -> NewLink {
    NewLink {
        discussion_id: id.into(),
        kind: Some(AssistantKind::CustomApi),
        target_id: target.map(str::to_string),
        target_label: "Insider".into(),
        ..NewLink::default()
    }
}

#[tokio::test]
async fn link_lists_by_target_and_survives_relinking() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        for id in ["a", "b", "c"] {
            crate::db::discussions::insert_discussion(conn, &discussion(id))?;
        }
        assert!(link(conn, &custom_api("a", Some("srv-1")))?);
        assert!(link(conn, &custom_api("b", None))?);
        assert!(link(
            conn,
            &NewLink {
                discussion_id: "c".into(),
                kind: Some(AssistantKind::ApiCallStep),
                target_id: Some("wf-1".into()),
                target_step: Some("fetch".into()),
                plugin_id: Some("srv-1".into()),
                target_label: "fetch".into(),
            }
        )?);
        assert!(!link(conn, &custom_api("missing", None))?);

        let plugin = list(
            conn,
            &ListFilter {
                kind: Some(AssistantKind::CustomApi),
                target_id: Some("srv-1".into()),
                ..ListFilter::default()
            },
        )?;
        assert_eq!(plugin.len(), 1);
        assert_eq!(plugin[0].discussion_id, "a");
        assert_eq!(plugin[0].agent, AgentType::ClaudeCode);

        let unattached = list(
            conn,
            &ListFilter {
                kind: Some(AssistantKind::CustomApi),
                unattached: true,
                ..ListFilter::default()
            },
        )?;
        assert_eq!(unattached.len(), 1);
        assert_eq!(unattached[0].discussion_id, "b");

        let step = list(
            conn,
            &ListFilter {
                kind: Some(AssistantKind::ApiCallStep),
                target_id: Some("wf-1".into()),
                target_step: Some("fetch".into()),
                ..ListFilter::default()
            },
        )?;
        assert_eq!(step.len(), 1);
        assert_eq!(list(conn, &ListFilter::default())?.len(), 3);

        // A re-link never changes the kind nor erases a known target.
        link(
            conn,
            &NewLink {
                kind: Some(AssistantKind::ApiCallStep),
                ..custom_api("a", None)
            },
        )?;
        let a = get(conn, "a")?.unwrap();
        assert_eq!(a.kind, AssistantKind::CustomApi);
        assert_eq!(a.target_id.as_deref(), Some("srv-1"));
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn update_attaches_and_records_the_applied_proposal() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        crate::db::discussions::insert_discussion(conn, &discussion("a"))?;
        link(conn, &custom_api("a", None))?;
        assert!(update(
            conn,
            "a",
            &LinkPatch {
                last_proposal_signature: Some("sig-1".into()),
                ..LinkPatch::default()
            }
        )?);
        let pending = get(conn, "a")?.unwrap();
        assert_eq!(pending.last_proposal_signature.as_deref(), Some("sig-1"));
        assert!(pending.last_applied_signature.is_none());
        assert!(pending.last_applied_at.is_none());

        update(
            conn,
            "a",
            &LinkPatch {
                target_id: Some("srv-9".into()),
                last_applied_signature: Some("sig-1".into()),
                ..LinkPatch::default()
            },
        )?;
        let applied = get(conn, "a")?.unwrap();
        assert_eq!(applied.target_id.as_deref(), Some("srv-9"));
        assert_eq!(applied.last_applied_signature.as_deref(), Some("sig-1"));
        assert!(applied.last_applied_at.is_some());
        assert!(!update(conn, "nope", &LinkPatch::default())?);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn deleting_the_discussion_drops_the_link() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        crate::db::discussions::insert_discussion(conn, &discussion("a"))?;
        link(conn, &custom_api("a", Some("srv-1")))?;
        assert!(crate::db::discussions::delete_discussion(conn, "a")?);
        let left: i64 =
            conn.query_row("SELECT COUNT(*) FROM assistant_conversations", [], |row| {
                row.get(0)
            })?;
        assert_eq!(left, 0);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn one_turn_ending_keeps_the_other_turns_values() {
    let db = Database::open_in_memory().unwrap();
    let guard = db.assistant_guard().clone();
    guard.begin_turn(
        "job-a",
        "d",
        &TransientSecrets::from(vec!["alpha-Secret-1".into()]),
    );
    guard.begin_turn(
        "job-b",
        "d",
        &TransientSecrets::from(vec!["bravo-Secret-2".into()]),
    );
    guard.begin_turn(
        "job-c",
        "other",
        &TransientSecrets::from(vec!["charlie-Secret-3".into()]),
    );
    guard.end_turn("job-a");
    let masked = db
        .with_conn(|conn| {
            mask_for_discussion(conn, "d", "alpha-Secret-1 bravo-Secret-2 charlie-Secret-3")
        })
        .await
        .unwrap();
    // Ended turn: no longer masked; live turn of this discussion: masked;
    // another discussion's turn never applies here.
    assert_eq!(masked, "alpha-Secret-1 *** charlie-Secret-3");

    // Turns begun and ended concurrently never drop each other.
    let threads: Vec<_> = (0..16)
        .map(|n| {
            let guard = guard.clone();
            std::thread::spawn(move || {
                let id = format!("job-{n}");
                guard.begin_turn(
                    &id,
                    "d",
                    &TransientSecrets::from(vec![format!("value-{n}-xxxxxxxx")]),
                );
                if n % 2 == 0 {
                    guard.end_turn(&id);
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(guard.live_turns(), 2 + 8);
    let masked = db
        .with_conn(|conn| mask_for_discussion(conn, "d", "value-1-xxxxxxxx value-2-xxxxxxxx"))
        .await
        .unwrap();
    assert_eq!(masked, "*** value-2-xxxxxxxx");
    assert_eq!(format!("{guard:?}"), "AssistantGuard(redacted)");
}

#[tokio::test]
async fn a_saved_step_lists_its_own_and_its_drafts_unattached_conversations() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        for id in ["saved", "draft", "other-step", "other-wf"] {
            crate::db::discussions::insert_discussion(conn, &discussion(id))?;
        }
        for (id, target, step) in [
            ("saved", Some("wf-1"), "step-uuid-1"),
            ("draft", None, "fetch"),
            ("other-step", None, "reshape"),
            ("other-wf", Some("wf-2"), "step-uuid-1"),
        ] {
            link(
                conn,
                &NewLink {
                    discussion_id: id.into(),
                    kind: Some(AssistantKind::ApiCallStep),
                    target_id: target.map(str::to_string),
                    target_step: Some(step.into()),
                    plugin_id: Some("srv".into()),
                    target_label: step.into(),
                },
            )?;
        }
        // The step was renamed after its conversation: its durable id
        // still finds it, and a draft of its current name is offered too.
        let mut found: Vec<String> = list(
            conn,
            &ListFilter {
                kind: Some(AssistantKind::ApiCallStep),
                target_id: Some("wf-1".into()),
                include_unattached: true,
                target_step: Some("step-uuid-1".into()),
                unattached_step: Some("fetch".into()),
                plugin_id: Some("srv".into()),
                ..ListFilter::default()
            },
        )?
        .into_iter()
        .map(|row| row.discussion_id)
        .collect();
        found.sort();
        assert_eq!(found, vec!["draft".to_string(), "saved".to_string()]);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_owed_conversation_is_found_by_id_whatever_its_label() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        for (id, label) in [("owed", ""), ("stranger", "FinalAPI")] {
            crate::db::discussions::insert_discussion(conn, &discussion(id))?;
            link(
                conn,
                &NewLink {
                    discussion_id: id.into(),
                    kind: Some(AssistantKind::CustomApi),
                    target_label: label.into(),
                    ..NewLink::default()
                },
            )?;
        }
        let found = list(
            conn,
            &ListFilter {
                kind: Some(AssistantKind::CustomApi),
                target_id: Some("custom-created".into()),
                include_unattached: true,
                pending_ids: vec!["owed".into()],
                ..ListFilter::default()
            },
        )?;
        // The label proves nothing: only the id this client owes counts.
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].discussion_id, "owed");
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_old_turn_keeps_masking_while_its_dispatch_is_active() {
    let db = Database::open_in_memory().unwrap();
    let guard = db.assistant_guard().clone();
    db.with_conn(|conn| {
        crate::db::discussions::insert_discussion(conn, &discussion("d"))?;
        for (id, status) in [("job-live", "Running"), ("job-done", "Completed")] {
            // The trigger message is not what this test is about.
            conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
            conn.execute(
                "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
                     trigger_sort_order, dedupe_key, status, available_at, created_at, updated_at)
                 VALUES (?1, 'd', 'm', 0, ?1, ?2, '2026-10-09T00:00:00Z',
                     '2026-10-09T00:00:00Z', '2026-10-09T00:00:00Z')",
                params![id, status],
            )?;
            conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        }
        Ok(())
    })
    .await
    .unwrap();
    guard.begin_turn(
        "job-live",
        "d",
        &TransientSecrets::from(vec!["live-Secret-1234".into()]),
    );
    guard.begin_turn(
        "job-done",
        "d",
        &TransientSecrets::from(vec!["done-Secret-5678".into()]),
    );
    guard.begin_turn(
        "job-gone",
        "d",
        &TransientSecrets::from(vec!["gone-Secret-9012".into()]),
    );
    let three_hours = std::time::Duration::from_secs(3 * 60 * 60);
    for id in ["job-live", "job-done", "job-gone"] {
        guard.age_turn(id, three_hours);
    }
    let masked = db
        .with_conn(|conn| {
            mask_for_discussion(
                conn,
                "d",
                "live-Secret-1234 done-Secret-5678 gone-Secret-9012",
            )
        })
        .await
        .unwrap();
    // Still running past the two hours: masked; terminal or missing: released.
    assert_eq!(masked, "*** done-Secret-5678 gone-Secret-9012");
    assert_eq!(guard.live_turns(), 1);
}
