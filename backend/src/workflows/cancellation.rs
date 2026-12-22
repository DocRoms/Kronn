//! Shared workflow-run cancellation.
//!
//! A workflow may be stopped by the HTTP operator action, by the global
//! workflow guard, or by a BatchQuickPrompt active-time budget. All paths must
//! cancel the same process tokens and settle the same durable dispatch rows.

use anyhow::{Context, Result};

use crate::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancellationScope {
    /// Cancel the addressed run as well as its child batches.
    RunTree,
    /// Keep the addressed linear run owned by its runner, but stop and settle
    /// every child batch. Used when the runner will persist its own terminal
    /// `StoppedByGuard`/`Cancelled` state immediately afterwards.
    DescendantsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancellationOutcome {
    pub run_cancelled: bool,
    pub child_discs_cancelled: u32,
    pub child_dispatches_settled: u32,
}

/// Every run below `?1`, however deep (sub-workflow children of children,
/// batch runs launched by a child).
const DESCENDANTS_CTE: &str = "WITH RECURSIVE descendants(id) AS (
         SELECT id FROM workflow_runs WHERE parent_run_id = ?1
         UNION
         SELECT wr.id FROM workflow_runs wr JOIN descendants d ON wr.parent_run_id = d.id
     )";

pub async fn cancel_run_tree(
    state: &AppState,
    run_id: &str,
    scope: CancellationScope,
    reason: &str,
) -> Result<CancellationOutcome> {
    // KT-2209 — the rows are settled first, the tokens taken after. A dispatch
    // registers its token, then checks under its start lock that its row is
    // still Running: one that registered before the take has its token
    // signalled here, and one that registers after it finds its row already
    // Cancelled. Taking the tokens first left a window where a dispatch
    // registered after the take, read its row still Running, and started an
    // agent whose token nobody cancelled.
    let mut tokens = SignalOnDrop::default();

    let lookup_id = run_id.to_string();
    let found = state
        .db
        .with_conn(move |conn| {
            let mut runs =
                conn.prepare(&format!("{DESCENDANTS_CTE} SELECT id FROM descendants"))?;
            let descendant_run_ids = runs
                .query_map([&lookup_id], |row| row.get::<_, String>(0))?
                .filter_map(|row| row.ok())
                .collect::<Vec<_>>();
            let mut stmt = conn.prepare(&format!(
                "{DESCENDANTS_CTE} SELECT d.id FROM discussions d
                 WHERE d.workflow_run_id = ?1
                    OR d.workflow_run_id IN (SELECT id FROM descendants)"
            ))?;
            let rows = stmt.query_map([&lookup_id], |row| row.get::<_, String>(0))?;
            let discussion_ids = rows.filter_map(|row| row.ok()).collect::<Vec<_>>();
            // KT-2209 — every active dispatch of a child is stopped, the
            // running one and each pending one that registered its token, not
            // the first active one alone.
            let mut active = conn.prepare(
                "SELECT id FROM agent_dispatch_jobs
                  WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')
                  ORDER BY id",
            )?;
            let mut dispatch_ids = Vec::new();
            for discussion_id in &discussion_ids {
                dispatch_ids.extend(
                    active
                        .query_map([discussion_id], |row| row.get::<_, String>(0))?
                        .filter_map(|row| row.ok()),
                );
            }
            Ok((descendant_run_ids, discussion_ids, dispatch_ids))
        })
        .await
        .context("find child discussions for workflow cancellation");
    let (descendant_run_ids, child_disc_ids, child_dispatch_ids) = match found {
        Ok(found) => found,
        Err(error) => {
            // Nothing could be settled, but the run itself still stops: its
            // token and its step shadows are signalled as `tokens` drops.
            if scope == CancellationScope::RunTree {
                take_registered_token(state, run_id, &mut tokens.0)?;
            }
            signal_step_shadows(state, run_id, &[], &mut tokens.0)?;
            return Err(error);
        }
    };

    let settle_ids = child_disc_ids.clone();
    let settle_run_id = run_id.to_string();
    let settle_reason = reason.to_string();
    let settled = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let now = chrono::Utc::now().to_rfc3339();
            let mut settled = 0u32;
            // The dispatches this settles: one that became active since the
            // lookup has its token taken too.
            let mut settled_dispatch_ids = Vec::new();
            let mut active = transaction.prepare(&format!(
                "{DESCENDANTS_CTE} SELECT id FROM agent_dispatch_jobs
                  WHERE status IN ('Pending', 'Running')
                    AND discussion_id IN (
                        SELECT d.id FROM discussions d
                        WHERE d.workflow_run_id = ?1
                           OR d.workflow_run_id IN (SELECT id FROM descendants))"
            ))?;
            settled_dispatch_ids.extend(
                active
                    .query_map([&settle_run_id], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            );
            drop(active);
            for discussion_id in &settle_ids {
                settled = settled.saturating_add(transaction.execute(
                    "UPDATE agent_dispatch_jobs
                     SET status = 'Cancelled', completed_at = ?2,
                         updated_at = ?2, last_error = ?3
                     WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')",
                    rusqlite::params![discussion_id, now, settle_reason],
                )? as u32);
                crate::db::discussions::set_awaiting_agent(&transaction, discussion_id, false)?;
            }

            let forced_parent = if scope == CancellationScope::RunTree {
                transaction.execute(
                    "UPDATE workflow_runs
                     SET status = 'Cancelled', finished_at = ?2
                     WHERE id = ?1
                       AND status IN ('Running', 'Pending', 'WaitingApproval', 'WaitingQuota')",
                    rusqlite::params![settle_run_id, now],
                )?
            } else {
                0
            };
            // The whole subtree, and the dispatches of discussions that
            // appeared since the lookup, in this one transaction.
            transaction.execute(
                &format!(
                    "{DESCENDANTS_CTE} UPDATE agent_dispatch_jobs
                     SET status = 'Cancelled', completed_at = ?2,
                         updated_at = ?2, last_error = ?3
                     WHERE status IN ('Pending', 'Running')
                       AND discussion_id IN (
                           SELECT d.id FROM discussions d
                           WHERE d.workflow_run_id IN (SELECT id FROM descendants))"
                ),
                rusqlite::params![settle_run_id, now, settle_reason],
            )?;
            transaction.execute(
                &format!(
                    "{DESCENDANTS_CTE} UPDATE workflow_runs
                     SET status = 'Cancelled', finished_at = ?2
                     WHERE id IN (SELECT id FROM descendants)
                       AND status IN ('Running', 'Pending', 'WaitingApproval', 'WaitingQuota')"
                ),
                rusqlite::params![settle_run_id, now],
            )?;
            transaction.commit()?;
            Ok((forced_parent, settled, settled_dispatch_ids))
        })
        .await
        .context("settle workflow cancellation");

    // A failed settlement still stops the run: the tokens are taken and
    // signalled all the same.
    let mut without_runner = Vec::new();
    let run_cancelled_in_memory = if scope == CancellationScope::RunTree {
        let taken = take_registered_token(state, run_id, &mut tokens.0)?;
        if !taken {
            without_runner.push(run_id.to_string());
        }
        taken
    } else {
        false
    };
    // Descendant runners are stopped with the rest, their rows settled above.
    for descendant in &descendant_run_ids {
        if !take_registered_token(state, descendant, &mut tokens.0)? {
            without_runner.push(descendant.clone());
        }
    }
    // The step shadows of the run and of its descendants run detached from the
    // runners: they stop here, or they would go on spending and writing.
    signal_step_shadows(state, run_id, &descendant_run_ids, &mut tokens.0)?;
    let mut child_discs_cancelled = 0u32;
    for discussion_id in &child_disc_ids {
        child_discs_cancelled +=
            u32::from(take_registered_token(state, discussion_id, &mut tokens.0)?);
    }
    let mut dispatch_ids = child_dispatch_ids;
    if let Ok((_, _, settled_ids)) = &settled {
        dispatch_ids.extend(settled_ids.iter().cloned());
    }
    dispatch_ids.sort();
    dispatch_ids.dedup();
    for dispatch_id in &dispatch_ids {
        child_discs_cancelled +=
            u32::from(take_registered_token(state, dispatch_id, &mut tokens.0)?);
    }
    #[cfg(any(test, feature = "test-support"))]
    {
        let hook = AFTER_TOKENS_TAKEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(run_id);
        if let Some(hook) = hook {
            hook().await;
        }
    }
    drop(tokens);
    if !without_runner.is_empty() {
        // Off this call: a shadow may take a moment to close its checkout.
        tokio::spawn(remove_directories(state.clone(), without_runner));
    }
    let (forced_parent, child_dispatches_settled, _) = settled?;
    state.agent_dispatch_notify.notify_waiters();
    Ok(CancellationOutcome {
        run_cancelled: run_cancelled_in_memory || forced_parent > 0,
        child_discs_cancelled,
        child_dispatches_settled,
    })
}

/// KT-2209 — test hook run by [`cancel_run_tree`] of run `id` once it has
/// taken the registered tokens, before it signals them.
#[cfg(any(test, feature = "test-support"))]
pub type CancelRunTreeHook = Box<dyn FnOnce() -> futures::future::BoxFuture<'static, ()> + Send>;
#[cfg(any(test, feature = "test-support"))]
pub static AFTER_TOKENS_TAKEN: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, CancelRunTreeHook>>,
> = std::sync::LazyLock::new(Default::default);

/// Tokens taken out of the registry. They are signalled when this goes out of
/// scope, on every exit: a lookup that fails early must not drop them unsignalled.
#[derive(Default)]
struct SignalOnDrop(Vec<tokio_util::sync::CancellationToken>);

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        for token in &self.0 {
            token.cancel();
        }
    }
}

/// KT-2572 — a cancelled run nobody executes (paused at a Gate, waiting for a
/// quota) has no exit that removes its directories: they go here, once its
/// shadows have ended. A run that still executes removes its own.
async fn remove_directories(state: AppState, run_ids: Vec<String>) {
    for run_id in run_ids {
        let lookup = run_id.clone();
        let stored = state
            .db
            .with_read_conn(move |conn| crate::db::workflows::get_run(conn, &lookup))
            .await;
        // Only what this cancellation ended: a Failed run may still resume.
        if matches!(stored, Ok(Some(run)) if run.status == crate::models::RunStatus::Cancelled) {
            super::shadow::stop_run_shadows(&state, &run_id).await;
            super::run_artifacts::remove(&run_id);
        }
    }
}

/// Collects every step shadow token of `run_id` and of `descendants`. Their
/// entries stay: a shadow leaves the registry when its task has ended, which
/// is what the end of its run waits for.
fn signal_step_shadows(
    state: &AppState,
    run_id: &str,
    descendants: &[String],
    out: &mut Vec<tokio_util::sync::CancellationToken>,
) -> Result<()> {
    let prefixes: Vec<String> = std::iter::once(run_id)
        .chain(descendants.iter().map(String::as_str))
        .map(super::shadow::registry_prefix)
        .collect();
    let signalled: Vec<_> = {
        let registry = state
            .cancel_registry
            .lock()
            .map_err(|_| anyhow::anyhow!("cancel registry poisoned"))?;
        registry
            .iter()
            .filter(|(key, _)| prefixes.iter().any(|prefix| key.starts_with(prefix)))
            .map(|(_, token)| token.clone())
            .collect()
    };
    out.extend(signalled);
    Ok(())
}

fn take_registered_token(
    state: &AppState,
    key: &str,
    out: &mut Vec<tokio_util::sync::CancellationToken>,
) -> Result<bool> {
    let token = state
        .cancel_registry
        .lock()
        .map_err(|_| anyhow::anyhow!("cancel registry poisoned"))?
        .remove(key);
    Ok(match token {
        Some(token) => {
            out.push(token);
            true
        }
        None => false,
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// KT-2115 review — a lookup that fails after the run's token left the
    /// registry still signals it: a retried cancel finds nothing to signal.
    #[tokio::test]
    async fn a_failed_lookup_still_signals_the_tokens_it_took() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let state = AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let token = tokio_util::sync::CancellationToken::new();
        state
            .cancel_registry
            .lock()
            .unwrap()
            .insert("run-lookup".into(), token.clone());
        db.with_conn(|conn| {
            conn.execute_batch("ALTER TABLE discussions RENAME COLUMN workflow_run_id TO moved;")?;
            Ok(())
        })
        .await
        .unwrap();

        let outcome =
            cancel_run_tree(&state, "run-lookup", CancellationScope::RunTree, "stop").await;

        assert!(outcome.is_err(), "the lookup fails");
        assert!(token.is_cancelled());
    }

    #[tokio::test]
    async fn cancelling_batch_settles_all_eight_children_and_stops_live_tokens() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let state = AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let run_id = "batch-eight";
        let now = chrono::Utc::now();
        let run_id_for_seed = run_id.to_string();
        state
            .db
            .with_conn(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO workflows
                     (id, name, trigger_json, steps_json, created_at, updated_at)
                     VALUES ('wf-cancel-eight', 'Cancel eight', '{}', '[]', ?1, ?1)",
                    [now.to_rfc3339()],
                )?;
                conn.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, run_type, status, started_at, batch_total)
                     VALUES (?1, 'wf-cancel-eight', 'batch', 'Running', ?2, 8)",
                    rusqlite::params![run_id_for_seed, now.to_rfc3339()],
                )?;
                for index in 0..8 {
                    let discussion_id = format!("cancel-child-{index}");
                    let message_id = format!("cancel-trigger-{index}");
                    conn.execute(
                        "INSERT INTO discussions
                         (id, title, agent, participants_json, workflow_run_id,
                          awaiting_agent, created_at, updated_at,
                          message_count, next_message_seq)
                         VALUES (?1, ?2, 'ClaudeCode', '[\"ClaudeCode\"]', ?3,
                                 1, ?4, ?4, 1, 1)",
                        rusqlite::params![
                            discussion_id,
                            format!("Child {index}"),
                            run_id_for_seed,
                            now.to_rfc3339(),
                        ],
                    )?;
                    conn.execute(
                        "INSERT INTO messages
                         (id, discussion_id, role, channel, content, timestamp, sort_order)
                         VALUES (?1, ?2, 'User', 'main', 'work', ?3, 0)",
                        rusqlite::params![message_id, discussion_id, now.to_rfc3339()],
                    )?;
                    crate::db::agent_dispatch::enqueue(
                        conn,
                        crate::db::agent_dispatch::NewAgentDispatchJob {
                            id: &format!("cancel-job-{index}"),
                            discussion_id: &discussion_id,
                            trigger_message_id: &message_id,
                            trigger_sort_order: 0,
                            dedupe_key: &format!("cancel-eight-{index}"),
                            agent_override: None,
                            chain_prompt_ids: &[],
                            batch_item: None,
                            group_id: Some(&run_id_for_seed),
                            group_concurrency_limit: Some(8),
                        },
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();

        let mut live_tokens = Vec::new();
        {
            let mut registry = state.cancel_registry.lock().unwrap();
            for index in 0..4 {
                let token = tokio_util::sync::CancellationToken::new();
                registry.insert(format!("cancel-job-{index}"), token.clone());
                live_tokens.push(token);
            }
        }

        let outcome = cancel_run_tree(
            &state,
            run_id,
            CancellationScope::RunTree,
            "LATENCY_BUDGET_EXCEEDED",
        )
        .await
        .unwrap();

        assert_eq!(outcome.child_discs_cancelled, 4);
        assert_eq!(outcome.child_dispatches_settled, 8);
        assert!(outcome.run_cancelled);
        assert!(live_tokens.iter().all(|token| token.is_cancelled()));

        state
            .db
            .with_conn(|conn| -> anyhow::Result<()> {
                let active: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM agent_dispatch_jobs
                     WHERE group_id = 'batch-eight' AND status IN ('Pending', 'Running')",
                    [],
                    |row| row.get(0),
                )?;
                let cancelled: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM agent_dispatch_jobs
                     WHERE group_id = 'batch-eight'
                       AND status = 'Cancelled'
                       AND completed_at IS NOT NULL
                       AND last_error = 'LATENCY_BUDGET_EXCEEDED'",
                    [],
                    |row| row.get(0),
                )?;
                let awaiting: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM discussions
                     WHERE workflow_run_id = 'batch-eight' AND awaiting_agent = 1",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(active, 0, "no child may continue consuming");
                assert_eq!(cancelled, 8, "every obligation is durably settled");
                assert_eq!(awaiting, 0, "no child remains visually pending");
                Ok(())
            })
            .await
            .unwrap();
    }
}
